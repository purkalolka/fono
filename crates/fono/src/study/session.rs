// SPDX-License-Identifier: GPL-3.0-only

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use serde::Serialize;
use tokio::sync::mpsc;

use fono_assistant::gemini_live::study::{LiveError, StudyConnection, StudyEvent, StudySetup};
use fono_assistant::gemini_live::GeminiLive;
use fono_assistant::history::{ChatRole, ChatTurn, ConversationHistory};
use fono_core::provider_catalog::gemini_live_profile;
use fono_core::secrets::Secrets;

use super::audio::{self, Activity, Frame, OutputDevice, Playback};
use super::profile::{self, Profile, StudyContext};

const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_RECENT_TURNS: usize = 12;

type SharedStatus = Arc<Mutex<Status>>;

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Phase {
    #[default]
    Idle,
    Preparing,
    Connecting,
    Listening,
    Processing,
    Speaking,
    Paused,
    Reconnecting,
    Error,
}

#[derive(Clone, Default, Serialize)]
pub(super) struct Status {
    pub phase: Phase,
    pub profile: String,
    pub microphone_active: bool,
    pub message: String,
    pub metrics: Metrics,
}

#[derive(Clone, Default, Serialize)]
pub(super) struct Metrics {
    first_audio_ms: Vec<u64>,
    first_write_ms: Vec<u64>,
    response_ms: Vec<u64>,
    interruptions: u32,
    reconnections: u32,
    playback_errors: u32,
}

fn record(samples: &mut Vec<u64>, ms: u64) {
    if samples.len() == 100 {
        samples.remove(0);
    }
    samples.push(ms);
}

#[derive(Clone, Copy)]
pub(super) enum Command {
    Pause,
    Resume,
    Stop,
    CancelReply,
}

pub(super) struct Running {
    tx: mpsc::Sender<Command>,
    heartbeat: Arc<Mutex<Instant>>,
    status: SharedStatus,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Running {
    pub fn spawn(profile: Profile, secrets: &Path, directory: std::path::PathBuf) -> Result<Self> {
        let client = client(&profile, secrets)?;
        let (tx, rx) = mpsc::channel(8);
        let status = Arc::new(Mutex::new(Status {
            phase: Phase::Preparing,
            profile: profile.id.clone(),
            ..Status::default()
        }));
        let heartbeat = Arc::new(Mutex::new(Instant::now()));
        let engine_status = status.clone();
        let engine_heartbeat = heartbeat.clone();
        let task = tokio::spawn(async move {
            let result =
                run(profile, client, &engine_status, engine_heartbeat, rx, &directory).await;
            match result {
                Ok(()) => set_phase(&engine_status, Phase::Idle, false, ""),
                Err(error) => set_phase(&engine_status, Phase::Error, false, &format!("{error:#}")),
            }
        });
        Ok(Self { tx, heartbeat, status, task })
    }

    pub fn status(&self, refresh: bool) -> Status {
        if refresh {
            *self.heartbeat.lock().expect("study heartbeat") = Instant::now();
        }
        self.status.lock().expect("study status").clone()
    }

    pub fn active(&self) -> bool {
        !self.task.is_finished()
    }

    pub fn send(&self, command: Command) -> Result<()> {
        self.tx.try_send(command).map_err(|_| anyhow!("Сессия не принимает команды."))
    }

    pub async fn stop(mut self) {
        let _ = self.tx.send(Command::Stop).await;
        let _ = (&mut self.task).await;
    }
}

fn set_phase(status: &SharedStatus, phase: Phase, mic: bool, message: &str) {
    let mut status = status.lock().expect("study status");
    status.phase = phase;
    status.microphone_active = mic;
    status.message = message.into();
}

fn client(profile: &Profile, secrets: &Path) -> Result<GeminiLive> {
    let model = gemini_live_profile(&profile.settings.model)
        .ok_or_else(|| anyhow!("Неизвестная модель Gemini Live."))?;
    let key = Secrets::load(secrets)?
        .resolve("GEMINI_API_KEY")
        .ok_or_else(|| anyhow!("Добавьте GEMINI_API_KEY в настройках Gemini в Fono."))?;
    Ok(GeminiLive::new(
        key,
        model.model,
        model.ws_url,
        &profile.settings.voice,
        model.input_sample_rate,
        model.output_sample_rate,
    ))
}

pub(super) async fn probe(profile: &Profile, secrets: &Path) -> Result<()> {
    let client = client(profile, secrets)?;
    client
        .open_study(StudySetup {
            system: "",
            history: &[],
            handle: None,
            thinking: &profile.settings.thinking,
            stream_transcript: false,
        })
        .await?
        .close()
        .await;
    Ok(())
}

struct State {
    context: StudyContext,
    status: SharedStatus,
    activity: Activity,
    handle: Option<String>,
    history: ConversationHistory,
    user_text: String,
    reply_text: String,
    question_end: Option<Instant>,
    reply: Reply,
    interrupted_turn: bool,
    go_away: bool,
    playback: Option<Playback>,
    pinned_devices: Option<(String, String)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reply {
    Idle,
    Waiting { received_audio: bool },
    Muted,
}

impl Reply {
    const fn waiting(self) -> bool {
        matches!(self, Self::Waiting { .. })
    }
}

impl State {
    fn new(context: StudyContext, status: SharedStatus) -> Self {
        Self {
            context,
            status,
            activity: Activity::default(),
            handle: None,
            history: ConversationHistory::new(Duration::from_secs(1800), MAX_RECENT_TURNS),
            user_text: String::new(),
            reply_text: String::new(),
            question_end: None,
            reply: Reply::Idle,
            interrupted_turn: false,
            go_away: false,
            playback: None,
            pinned_devices: None,
        }
    }

    fn initial_history(&mut self) -> Vec<ChatTurn> {
        let mut history = self.history.snapshot();
        history.insert(
            0,
            ChatTurn {
                role: ChatRole::User,
                content: self.context.materials.clone(),
                at: Instant::now(),
                tool_calls: Vec::new(),
                tool_call_id: None,
            },
        );
        history
    }

    fn interrupt(&mut self) {
        if self.playback.take().is_some() || self.reply.waiting() {
            self.status.lock().expect("study status").metrics.interruptions += 1;
        }
        self.reply = Reply::Muted;
        self.reply_text.clear();
    }

    fn reset_connection(&mut self) {
        self.activity = Activity::default();
        self.playback = None;
        self.user_text.clear();
        self.reply_text.clear();
        self.reply = Reply::Idle;
        self.interrupted_turn = false;
        self.go_away = false;
        self.question_end = None;
    }

    fn clear_playback(&mut self) -> Result<()> {
        if let Some(player) = &mut self.playback {
            match player.done() {
                Ok(true) => {
                    self.playback = None;
                }
                Ok(false) => {}
                Err(error) => {
                    self.status.lock().expect("study status").metrics.playback_errors += 1;
                    return Err(error);
                }
            }
        }
        if self.playback.is_none() && !self.reply.waiting() {
            set_phase(&self.status, Phase::Listening, true, "");
        }
        Ok(())
    }

    async fn mic(&mut self, socket: &mut StudyConnection, frame: Vec<f32>) -> Result<()> {
        match self.activity.feed(frame)? {
            Frame::Start(lead) => {
                self.interrupt();
                self.user_text.clear();
                set_phase(&self.status, Phase::Listening, true, "");
                socket.activity(true).await?;
                for frame in lead {
                    socket.audio(&frame).await?;
                }
            }
            Frame::Audio(pcm) => socket.audio(&pcm).await?,
            Frame::End => {
                // The gate waits for a pause to decide where speech ends.
                self.question_end = Instant::now().checked_sub(Duration::from_millis(440));
                self.reply = Reply::Waiting { received_audio: false };
                socket.activity(false).await?;
                set_phase(&self.status, Phase::Processing, true, "");
            }
            Frame::Wait => {}
        }
        Ok(())
    }

    fn finish_turn(&mut self) {
        if let Some(playback) = &mut self.playback {
            playback.finish();
        }
        if self.reply != Reply::Muted {
            self.reply = Reply::Idle;
            if let Some(end) = self.question_end.take() {
                record(
                    &mut self.status.lock().expect("study status").metrics.response_ms,
                    end.elapsed().as_millis() as u64,
                );
            }
            if !self.user_text.trim().is_empty() {
                self.history.push_user(std::mem::take(&mut self.user_text));
            }
            if !self.reply_text.trim().is_empty() {
                self.history.push_assistant(std::mem::take(&mut self.reply_text));
            }
        }
    }

    async fn play(
        &mut self,
        pcm: &[f32],
        rate: u32,
        output: &OutputDevice,
        volume: f32,
    ) -> Result<()> {
        let started = Instant::now();
        let first = matches!(self.reply, Reply::Waiting { received_audio: false });
        if self.playback.as_ref().is_some_and(|p| p.rate != rate) {
            self.playback = None;
        }
        if self.playback.is_none() {
            self.playback = Some(output.play(rate, volume)?);
        }
        self.playback.as_mut().expect("playback started").push(pcm).await?;
        if first {
            self.reply = Reply::Waiting { received_audio: true };
        }
        if let (true, Some(end)) = (first, self.question_end) {
            let mut s = self.status.lock().expect("study status");
            record(
                &mut s.metrics.first_audio_ms,
                started.saturating_duration_since(end).as_millis() as u64,
            );
            record(&mut s.metrics.first_write_ms, end.elapsed().as_millis() as u64);
        }
        set_phase(&self.status, Phase::Speaking, true, "");
        Ok(())
    }

    async fn event(&mut self, event: StudyEvent, output: &OutputDevice, volume: f32) -> Result<()> {
        match event {
            StudyEvent::Resumption(handle) => self.handle = Some(handle),
            StudyEvent::GoAway => self.go_away = true,
            StudyEvent::Interrupted => {
                self.playback = None;
                self.interrupted_turn = true;
            }
            StudyEvent::TurnComplete => {
                // The server acknowledges the interrupted reply with a
                // completion that can arrive during the next question.
                if !std::mem::take(&mut self.interrupted_turn) && !self.activity.active {
                    self.finish_turn();
                }
            }
            StudyEvent::InputTranscript(text) => append_bounded(&mut self.user_text, &text),
            StudyEvent::OutputTranscript(text) => append_bounded(&mut self.reply_text, &text),
            StudyEvent::Audio { pcm, rate } if self.reply != Reply::Muted => {
                if let Err(error) = self.play(&pcm, rate, output, volume).await {
                    self.status.lock().expect("study status").metrics.playback_errors += 1;
                    return Err(error);
                }
            }
            StudyEvent::InvalidAudio => {
                self.status.lock().expect("study status").metrics.playback_errors += 1;
            }
            StudyEvent::Audio { .. } | StudyEvent::Pending => {}
        }
        Ok(())
    }
}

fn append_bounded(target: &mut String, text: &str) {
    let remaining = 4096_usize.saturating_sub(target.len());
    let mut end = text.len().min(remaining);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    target.push_str(&text[..end]);
}

async fn open(
    client: &GeminiLive,
    profile: &Profile,
    state: &mut State,
) -> Result<StudyConnection, LiveError> {
    let history = if state.handle.is_some() { Vec::new() } else { state.initial_history() };
    client
        .open_study(StudySetup {
            system: &state.context.system,
            history: &history,
            handle: state.handle.as_deref(),
            thinking: &profile.settings.thinking,
            // Transcripts are bounded and held in memory for reconnect. Only an
            // explicit opt-in permits persisting them to the session history.
            stream_transcript: true,
        })
        .await
}

async fn run(
    profile: Profile,
    client: GeminiLive,
    status: &SharedStatus,
    heartbeat: Arc<Mutex<Instant>>,
    mut commands: mpsc::Receiver<Command>,
    directory: &Path,
) -> Result<()> {
    let context = profile::build_context(&profile);
    if context.size.estimated_tokens > context.size.material_budget {
        bail!("Материалы превышают бюджет контекста. Удалите ненужные файлы или выберите разделы для отдельного профиля.");
    }
    let mut state = State::new(context, status.clone());
    let mut attempts = 0;
    let result = loop {
        let phase = if attempts == 0 { Phase::Connecting } else { Phase::Reconnecting };
        set_phase(status, phase, false, "");
        if attempts > 0 {
            tokio::select! {
                () = tokio::time::sleep(Duration::from_secs(1 << (attempts - 1))) => {}
                command = commands.recv() => {
                    if !handle_without_socket(command, &mut commands, status, &heartbeat).await { break Ok(()); }
                    continue;
                }
            }
        }
        let opened = tokio::select! {
            result = open(&client, &profile, &mut state) => result,
            command = commands.recv() => {
                if !handle_without_socket(command, &mut commands, status, &heartbeat).await { break Ok(()); }
                continue;
            }
        };
        let socket = match opened {
            Ok(socket) => socket,
            Err(error) => {
                let had_handle = state.handle.take().is_some();
                if attempts < 3 && (error.retryable() || had_handle && error == LiveError::Rejected)
                {
                    attempts += 1;
                    continue;
                }
                break Err(error.into());
            }
        };
        let connected = Instant::now();
        let outcome = connected_loop(socket, &profile, &mut state, &mut commands, &heartbeat).await;
        state.reset_connection();
        match outcome {
            Ok(Next::Stop) => break Ok(()),
            Ok(Next::Pause) => {
                if !handle_without_socket(Some(Command::Pause), &mut commands, status, &heartbeat)
                    .await
                {
                    break Ok(());
                }
                attempts = 0;
            }
            Ok(Next::Reconnect) => {
                if attempts >= 3 && connected.elapsed() < Duration::from_secs(30) {
                    break Err(LiveError::Connection.into());
                }
                attempts =
                    if connected.elapsed() < Duration::from_secs(30) { attempts + 1 } else { 1 };
            }
            Err(error) => {
                if connected.elapsed() > Duration::from_secs(30) {
                    attempts = 0;
                }
                if attempts >= 3
                    || !error.downcast_ref::<LiveError>().is_some_and(|e| e.retryable())
                {
                    break Err(error);
                }
                attempts += 1;
            }
        }
        if attempts > 0 {
            status.lock().expect("study status").metrics.reconnections += 1;
        }
    };
    if profile.settings.keep_transcript {
        super::save_transcript(directory, &profile.id, &state.history.snapshot())?;
    }
    result
}

async fn handle_without_socket(
    command: Option<Command>,
    commands: &mut mpsc::Receiver<Command>,
    status: &SharedStatus,
    heartbeat: &Mutex<Instant>,
) -> bool {
    match command {
        Some(Command::Pause) => {
            set_phase(status, Phase::Paused, false, "");
            loop {
                match tokio::time::timeout(HEARTBEAT_TIMEOUT, commands.recv()).await {
                    Ok(Some(Command::Resume)) => return true,
                    Ok(Some(Command::Stop) | None) => return false,
                    Err(_)
                        if heartbeat.lock().expect("study heartbeat").elapsed()
                            > HEARTBEAT_TIMEOUT =>
                    {
                        return false
                    }
                    _ => {}
                }
            }
        }
        Some(Command::Resume | Command::CancelReply) => true,
        Some(Command::Stop) | None => false,
    }
}

enum Next {
    Pause,
    Reconnect,
    Stop,
}

async fn connected_loop(
    mut socket: StudyConnection,
    profile: &Profile,
    state: &mut State,
    commands: &mut mpsc::Receiver<Command>,
    heartbeat: &Mutex<Instant>,
) -> Result<Next> {
    let settings = &profile.settings;
    let (input_id, output_id) = state
        .pinned_devices
        .as_ref()
        .map_or((&settings.microphone, &settings.output), |(input, output)| (input, output));
    let (source, output) = audio::devices().await?.select(input_id, output_id)?;
    state.pinned_devices = Some((source.clone(), output.id.clone()));
    let (_capture, mut frames) = audio::capture(source.clone())?;
    let device_health = audio::watch_devices(&source, &output.id);
    tokio::pin!(device_health);
    set_phase(&state.status, Phase::Listening, true, "");
    let mut watch = tokio::time::interval(Duration::from_millis(150));
    let mut last_input = Instant::now();
    let mut last_network = Instant::now();
    let mut last_ping = Instant::now();
    loop {
        tokio::select! {
            command = commands.recv() => match command {
                Some(Command::Pause) => return Ok(Next::Pause),
                Some(Command::Stop) | None => return Ok(Next::Stop),
                Some(Command::CancelReply) => state.interrupt(),
                Some(Command::Resume) => {}
            },
            frame = frames.recv() => {
                let pcm = frame.ok_or_else(|| anyhow!("Микрофон отключён или недоступен."))?;
                last_input = Instant::now();
                if settings.barge_in || state.playback.is_none() { state.mic(&mut socket, pcm).await?; }
            }
            events = socket.events() => {
                last_network = Instant::now();
                for event in events? { state.event(event, &output, f32::from(settings.volume) / 100.0).await?; }
            }
            error = &mut device_health => return Err(error),
            _ = watch.tick() => {
                state.clear_playback()?;
                if heartbeat.lock().expect("study heartbeat").elapsed() > HEARTBEAT_TIMEOUT { return Ok(Next::Stop); }
                if last_input.elapsed() > Duration::from_secs(3) { bail!("Нет сигнала от выбранного микрофона."); }
                if matches!(state.reply, Reply::Waiting { received_audio: false })
                    && state.question_end.is_some_and(|instant| instant.elapsed() > RESPONSE_TIMEOUT) {
                    return Err(LiveError::Timeout.into());
                }
                if state.go_away && state.playback.is_none() && !state.reply.waiting() && !state.activity.active {
                    return Ok(Next::Reconnect);
                }
                if last_network.elapsed() > Duration::from_secs(35) { return Err(LiveError::Timeout.into()); }
                if last_ping.elapsed() > Duration::from_secs(12) {
                    socket.ping().await?;
                    last_ping = Instant::now();
                }

            }
        }
    }
}
