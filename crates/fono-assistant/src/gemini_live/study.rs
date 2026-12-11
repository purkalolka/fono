// SPDX-License-Identifier: GPL-3.0-only

use std::fmt;

use base64::Engine as _;
use serde::Deserialize;
use serde_json::Value;
use tokio::net::TcpStream;
use tokio_tungstenite::{
    tungstenite::{protocol::WebSocketConfig, Error as WsError},
    MaybeTlsStream, WebSocketStream,
};

use super::{
    build_client_content_json, build_setup_json, encode_audio_chunk, json, parse_rate,
    s16le_bytes_to_f32, ChatTurn, Duration, GeminiLive, IntoClientRequest, Message, SinkExt,
    StreamExt, BASE64, SETUP_TIMEOUT,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveError {
    Connection,
    Timeout,
    Authorization,
    Quota,
    Rejected,
}

impl LiveError {
    pub const fn retryable(self) -> bool {
        matches!(self, Self::Connection | Self::Timeout)
    }
}

impl fmt::Display for LiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Connection => "Соединение с Gemini Live прервано.",
            Self::Timeout => "Gemini Live не ответил вовремя.",
            Self::Authorization => "Gemini Live отклонил API-ключ. Проверьте ключ в настройках Fono.",
            Self::Quota => "Исчерпана квота Gemini Live. Повторите позже или выберите другую модель.",
            Self::Rejected => "Gemini Live отклонил запрос. Проверьте доступность выбранной модели и её параметры.",
        })
    }
}

impl std::error::Error for LiveError {}

fn status_error(code: u16) -> LiveError {
    match code {
        401 | 403 => LiveError::Authorization,
        429 => LiveError::Quota,
        400 | 404 | 422 => LiveError::Rejected,
        _ => LiveError::Connection,
    }
}

fn socket_error(error: &WsError) -> LiveError {
    if let WsError::Http(response) = error {
        return status_error(response.status().as_u16());
    }
    LiveError::Connection
}

fn error_reason(reason: &str) -> Option<LiveError> {
    let reason = reason.to_ascii_lowercase();
    if ["quota", "resource_exhausted", "rate limit"].iter().any(|key| reason.contains(key)) {
        return Some(LiveError::Quota);
    }
    if ["api key", "permission_denied", "unauthenticated"].iter().any(|key| reason.contains(key)) {
        return Some(LiveError::Authorization);
    }
    None
}

pub struct StudySetup<'a> {
    pub system: &'a str,
    pub history: &'a [ChatTurn],
    pub handle: Option<&'a str>,
    pub thinking: &'a str,
    pub stream_transcript: bool,
}

fn study_setup(client: &GeminiLive, options: &StudySetup<'_>) -> Value {
    let seed = options.handle.is_none() && !options.history.is_empty();
    let mut setup = build_setup_json(&client.model, options.system, &client.voice, seed, false);
    let body = setup["setup"].as_object_mut().expect("setup message is an object");
    body.insert(
        "sessionResumption".into(),
        options.handle.map_or_else(|| json!({}), |handle| json!({"handle":handle})),
    );
    // Keep initial study materials and bounded conversation history separate
    // from the system prompt. The documented sliding window truncates old turns.
    body.insert(
        "contextWindowCompression".into(),
        json!({"slidingWindow":{"targetTokens":"81920"},"triggerTokens":"110000"}),
    );
    body.insert(
        "realtimeInputConfig".into(),
        json!({
            "automaticActivityDetection": {"disabled":true},
            "activityHandling":"START_OF_ACTIVITY_INTERRUPTS",
        }),
    );
    if !options.stream_transcript {
        body.remove("inputAudioTranscription");
        body.remove("outputAudioTranscription");
    }
    let model = client.model.strip_prefix("models/").unwrap_or(&client.model);
    if matches!(model, "gemini-4-live" | "gemini-3.1-flash-live-preview") {
        body.get_mut("generationConfig").expect("generation configuration")["thinkingConfig"] =
            json!({"thinkingLevel":options.thinking});
    }
    setup
}

pub enum StudyEvent {
    Audio { pcm: Vec<f32>, rate: u32 },
    InputTranscript(String),
    OutputTranscript(String),
    Resumption(String),
    GoAway,
    Interrupted,
    TurnComplete,
    Pending,
    InvalidAudio,
}

pub struct StudyConnection {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    input_rate: u32,
    output_rate: u32,
}

impl GeminiLive {
    pub async fn open_study(&self, options: StudySetup<'_>) -> Result<StudyConnection, LiveError> {
        let url = format!("{}?key={}", self.ws_url, self.api_key);
        let request = url.into_client_request().map_err(|_| LiveError::Rejected)?;
        let limits = WebSocketConfig {
            max_message_size: Some(1024 * 1024),
            max_frame_size: Some(1024 * 1024),
            ..WebSocketConfig::default()
        };
        let handshake = tokio_tungstenite::connect_async_with_config(request, Some(limits), false);
        let socket = tokio::time::timeout(SETUP_TIMEOUT, handshake)
            .await
            .map_err(|_| LiveError::Timeout)?
            .map_err(|e| socket_error(&e))?
            .0;
        let mut connection =
            StudyConnection { socket, input_rate: self.input_rate, output_rate: self.output_rate };
        connection.send(study_setup(self, &options)).await?;
        tokio::time::timeout(SETUP_TIMEOUT, async {
            loop {
                if connection
                    .receive()
                    .await?
                    .is_some_and(|frame| frame.get("setupComplete").is_some())
                {
                    return Ok(());
                }
            }
        })
        .await
        .map_err(|_| LiveError::Timeout)??;
        if options.handle.is_none() && !options.history.is_empty() {
            connection.send(build_client_content_json(options.history)).await?;
        }
        Ok(connection)
    }
}

impl StudyConnection {
    async fn transmit(&mut self, message: Message) -> Result<(), LiveError> {
        tokio::time::timeout(Duration::from_secs(3), self.socket.send(message))
            .await
            .map_err(|_| LiveError::Timeout)?
            .map_err(|e| socket_error(&e))
    }

    async fn send(&mut self, value: Value) -> Result<(), LiveError> {
        self.transmit(Message::Text(value.to_string())).await
    }

    pub async fn audio(&mut self, pcm: &[f32]) -> Result<(), LiveError> {
        self.send(encode_audio_chunk(pcm, self.input_rate)).await
    }

    pub async fn activity(&mut self, starting: bool) -> Result<(), LiveError> {
        let message = if starting {
            json!({"realtimeInput":{"activityStart":{}}})
        } else {
            json!({"realtimeInput":{"activityEnd":{}}})
        };
        self.send(message).await
    }

    pub async fn ping(&mut self) -> Result<(), LiveError> {
        self.transmit(Message::Ping(Vec::new())).await
    }

    pub async fn close(mut self) {
        let _ = self.transmit(Message::Close(None)).await;
    }

    async fn receive(&mut self) -> Result<Option<Value>, LiveError> {
        let msg =
            self.socket.next().await.ok_or(LiveError::Connection)?.map_err(|e| socket_error(&e))?;
        let value: Value = match msg {
            Message::Text(s) => serde_json::from_str(&s).unwrap_or(Value::Null),
            Message::Binary(bytes) => serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            Message::Ping(_) => {
                tokio::time::timeout(Duration::from_secs(3), self.socket.flush())
                    .await
                    .map_err(|_| LiveError::Timeout)?
                    .map_err(|e| socket_error(&e))?;
                return Ok(None);
            }
            Message::Close(frame) => {
                let error = frame.map_or(LiveError::Connection, |frame| {
                    error_reason(&frame.reason).unwrap_or_else(|| match u16::from(frame.code) {
                        1007 | 1008 => LiveError::Rejected,
                        _ => LiveError::Connection,
                    })
                });
                return Err(error);
            }
            _ => return Ok(None),
        };
        if let Some(error) = value.get("error") {
            let code = error["code"].as_u64().unwrap_or_default() as u16;
            return Err(error_reason(error["status"].as_str().unwrap_or_default())
                .unwrap_or_else(|| status_error(code)));
        }
        Ok(Some(value))
    }

    pub async fn events(&mut self) -> Result<Vec<StudyEvent>, LiveError> {
        let Some(value) = self.receive().await? else { return Ok(Vec::new()) };
        Ok(decode_events(&value, self.output_rate))
    }
}

fn decode_events(value: &Value, output_rate: u32) -> Vec<StudyEvent> {
    let mut events = Vec::new();
    if value.get("goAway").is_some() {
        events.push(StudyEvent::GoAway);
    }
    let resumption = &value["sessionResumptionUpdate"];
    if resumption["resumable"] == true {
        if let Some(handle) = resumption["newHandle"].as_str().filter(|s| !s.is_empty()) {
            events.push(StudyEvent::Resumption(handle.to_owned()));
        }
    }
    let Some(content) = value.get("serverContent") else { return events };
    let Ok(content) = super::ServerContent::deserialize(content) else { return events };
    if content.interrupted {
        events.push(StudyEvent::Interrupted);
    }
    if let Some(input) = content.input_transcription {
        events.push(StudyEvent::InputTranscript(input.text));
    }
    if let Some(output) = content.output_transcription {
        events.push(StudyEvent::OutputTranscript(output.text));
    }
    if let Some(turn) = content.model_turn {
        for part in turn.parts {
            if let Some(audio) =
                part.inline_data.filter(|p| p.mime_type.split(';').next() == Some("audio/pcm"))
            {
                let rate = parse_rate(&audio.mime_type, output_rate);
                match BASE64.decode(&audio.data) {
                    Ok(bytes)
                        if !bytes.is_empty()
                            && bytes.len().is_multiple_of(2)
                            && (8_000..=48_000).contains(&rate) =>
                    {
                        events.push(StudyEvent::Audio { pcm: s16le_bytes_to_f32(&bytes), rate });
                    }
                    _ => events.push(StudyEvent::InvalidAudio),
                }
            }
        }
    }
    if content.turn_complete {
        events.push(if content.interaction_status == "IN_PROGRESS" {
            StudyEvent::Pending
        } else {
            StudyEvent::TurnComplete
        });
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::ChatRole;
    use tokio::net::TcpListener;
    use tokio_tungstenite::{accept_async, tungstenite::protocol::frame::coding::CloseCode};

    fn options<'a>(history: &'a [ChatTurn], handle: Option<&'a str>) -> StudySetup<'a> {
        StudySetup {
            system: "Изучаем C++",
            history,
            handle,
            thinking: "MINIMAL",
            stream_transcript: true,
        }
    }

    #[test]
    fn study_options_follow_model_capabilities() {
        for model in fono_core::provider_catalog::GEMINI_LIVE_MODELS {
            let client = GeminiLive::new("test", *model, "ws://localhost", "Kore", 16_000, 24_000);
            let setup = study_setup(&client, &options(&[], None));
            let setup = &setup["setup"];
            assert_eq!(setup["model"], format!("models/{model}"));
            assert_eq!(setup["generationConfig"]["responseModalities"], json!(["AUDIO"]));
            assert_eq!(
                setup["realtimeInputConfig"]["automaticActivityDetection"]["disabled"],
                true
            );
            assert_eq!(setup["systemInstruction"]["parts"][0]["text"], "Изучаем C++");
            assert!(setup.get("tools").is_none());
            assert_eq!(
                setup["generationConfig"].get("thinkingConfig").is_some(),
                *model != "gemini-3.8-live"
            );
        }
    }

    #[tokio::test]
    async fn sends_history_once_and_resumes_with_handle() {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/live", server.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let mut socket = accept_async(server.accept().await.unwrap().0).await.unwrap();
            let setup: Value =
                serde_json::from_slice(&socket.next().await.unwrap().unwrap().into_data()).unwrap();
            assert_eq!(setup["setup"]["historyConfig"]["initialHistoryInClientContent"], true);
            socket.send(Message::Binary(br#"{"setupComplete":{}}"#.to_vec())).await.unwrap();
            let seed: Value =
                serde_json::from_slice(&socket.next().await.unwrap().unwrap().into_data()).unwrap();
            assert_eq!(seed["clientContent"]["turns"][0]["parts"][0]["text"], "class Array {};");
            for field in ["activityStart", "audio", "activityEnd"] {
                let request: Value =
                    serde_json::from_slice(&socket.next().await.unwrap().unwrap().into_data())
                        .unwrap();
                assert!(request["realtimeInput"].get(field).is_some());
                if field == "audio" {
                    assert_eq!(
                        request["realtimeInput"]["audio"]["mimeType"],
                        "audio/pcm;rate=16000"
                    );
                }
            }
            let response = json!({"serverContent":{
                "interrupted":true,
                "modelTurn":{"parts":[{"inlineData":{"mimeType":"audio/pcm;rate=24000","data":"AAAAAA=="}},{"inlineData":{"mimeType":"audio/pcm","data":"invalid!*"}}]},
                "turnComplete":true,
            }});
            socket.send(Message::Text(response.to_string())).await.unwrap();
            socket
                .send(Message::Text(
                    json!({"sessionResumptionUpdate":{"resumable":true,"newHandle":"live-handle"}})
                        .to_string(),
                ))
                .await
                .unwrap();
            socket
                .send(Message::Text(json!({"goAway":{"timeLeft":"10s"}}).to_string()))
                .await
                .unwrap();
            drop(socket);
            let mut socket = accept_async(server.accept().await.unwrap().0).await.unwrap();
            let setup: Value =
                serde_json::from_slice(&socket.next().await.unwrap().unwrap().into_data()).unwrap();
            assert_eq!(setup["setup"]["sessionResumption"]["handle"], "live-handle");
            assert!(setup["setup"].get("historyConfig").is_none());
            socket.send(Message::Text(json!({"setupComplete":{}}).to_string())).await.unwrap();
            let next: Value =
                serde_json::from_slice(&socket.next().await.unwrap().unwrap().into_data()).unwrap();
            assert!(next["realtimeInput"].get("activityStart").is_some());
        });
        let client = GeminiLive::new("test", "gemini-4-live", url, "Kore", 16_000, 24_000);
        let history = [ChatTurn {
            role: ChatRole::User,
            content: "class Array {};".into(),
            at: std::time::Instant::now(),
            tool_calls: Vec::new(),
            tool_call_id: None,
        }];
        let mut connection = client.open_study(options(&history, None)).await.unwrap();
        connection.activity(true).await.unwrap();
        connection.audio(&[0.0, 0.1]).await.unwrap();
        connection.activity(false).await.unwrap();
        let events = connection.events().await.unwrap();
        assert!(matches!(
            events.as_slice(),
            [
                StudyEvent::Interrupted,
                StudyEvent::Audio { rate: 24_000, .. },
                StudyEvent::InvalidAudio,
                StudyEvent::TurnComplete
            ]
        ));
        let mut events = connection.events().await.unwrap();
        let Some(StudyEvent::Resumption(handle)) = events.pop() else {
            panic!("expected a handle");
        };
        assert!(matches!(connection.events().await.unwrap().as_slice(), [StudyEvent::GoAway]));
        assert!(matches!(connection.events().await, Err(LiveError::Connection)));
        client
            .open_study(options(&history, Some(&handle)))
            .await
            .unwrap()
            .activity(true)
            .await
            .unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires GEMINI_API_KEY and an authorized Free Tier project"]
    async fn live_models_accept_study_setup() {
        let key = std::env::var("GEMINI_API_KEY").expect("authorized test key missing");
        let selected = std::env::var("FONO_STUDY_LIVE_MODELS")
            .unwrap_or_else(|_| "gemini-4-live,gemini-3.8-live".into());
        let history = [ChatTurn {
            role: ChatRole::User,
            content: "Лабораторная: класс Array".into(),
            at: std::time::Instant::now(),
            tool_calls: Vec::new(),
            tool_call_id: None,
        }];
        for model in selected.split(',').map(str::trim) {
            let profile = fono_core::provider_catalog::gemini_live_profile(model)
                .expect("unsupported study model selected");
            let client = GeminiLive::new(
                &key,
                model,
                profile.ws_url,
                "Kore",
                profile.input_sample_rate,
                profile.output_sample_rate,
            );
            let mut socket = client
                .open_study(options(&history, None))
                .await
                .expect("Gemini Live did not accept the setup");
            socket.ping().await.unwrap();
            let _ = tokio::time::timeout(Duration::from_secs(10), socket.events())
                .await
                .expect("no ping response")
                .expect("connection closed after seeding history");
            socket.close().await;
        }
    }

    #[tokio::test]
    async fn setup_errors_are_bounded_and_classified() {
        use tokio_tungstenite::tungstenite::protocol::CloseFrame;
        for (frame, expected) in [
            (Message::Text(json!({"error":{"code":429}}).to_string()), LiveError::Quota),
            (
                Message::Close(Some(CloseFrame {
                    code: CloseCode::Policy,
                    reason: "API key invalid".into(),
                })),
                LiveError::Authorization,
            ),
        ] {
            let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let client = GeminiLive::new(
                "test",
                "gemini-4-live",
                format!("ws://{}/live", server.local_addr().unwrap()),
                "Kore",
                16_000,
                24_000,
            );
            let server = tokio::spawn(async move {
                let mut socket = accept_async(server.accept().await.unwrap().0).await.unwrap();
                assert!(socket.next().await.is_some());
                socket.send(frame).await.unwrap();
            });
            assert_eq!(client.open_study(options(&[], None)).await.err(), Some(expected));
            server.await.unwrap();
        }
    }
}
