// SPDX-License-Identifier: GPL-3.0-only

use std::process::Stdio;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::Serialize;
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::mpsc;

use fono_audio::{
    AudioCapture, CaptureConfig, CaptureStreamHandle, Vad, VadDecision, WebRtcVadStub,
};

pub(super) const INPUT_RATE: u32 = 16_000;

#[derive(Default, Serialize)]
pub(super) struct Devices {
    pub inputs: Vec<Device>,
    pub outputs: Vec<Device>,
    pub default_input: String,
    pub default_output: String,
    #[serde(skip)]
    pipewire: bool,
}

#[derive(Serialize)]
pub(super) struct Device {
    pub id: String,
    pub name: String,
}

async fn pactl(args: &[&str]) -> Result<String> {
    let mut command = Command::new("pactl");
    let result = tokio::time::timeout(
        Duration::from_secs(2),
        command.args(args).kill_on_drop(true).output(),
    )
    .await
    .context("Сервер аудио не ответил вовремя.")?
    .context("Не найден pactl")?;
    if !result.status.success() {
        bail!("Нет соединения с сервером аудио PipeWire/PulseAudio.");
    }
    Ok(String::from_utf8(result.stdout)?)
}

async fn list(kind: &str) -> Result<Vec<Device>> {
    let json: Vec<serde_json::Value> =
        serde_json::from_str(&pactl(&["--format=json", "list", kind]).await?)?;
    Ok(json
        .into_iter()
        .filter_map(|value| {
            let id = value["name"].as_str()?;
            if id.ends_with(".monitor")
                || value["monitor_of_sink"].as_str().is_some_and(|s| s != "n/a" && !s.is_empty())
            {
                return None;
            }
            Some(Device { id: id.into(), name: value["description"].as_str().unwrap_or(id).into() })
        })
        .collect())
}

pub(super) async fn devices() -> Result<Devices> {
    let (inputs, outputs, default_input, default_output, info) = tokio::try_join!(
        list("sources"),
        list("sinks"),
        pactl(&["get-default-source"]),
        pactl(&["get-default-sink"]),
        pactl(&["info"]),
    )?;
    Ok(Devices {
        inputs,
        outputs,
        default_input: default_input.trim().into(),
        default_output: default_output.trim().into(),
        pipewire: info.contains("PipeWire"),
    })
}

impl Devices {
    pub(super) fn select(&self, input: &str, output: &str) -> Result<(String, OutputDevice)> {
        let input = if input.is_empty() { &self.default_input } else { input };
        let output = if output.is_empty() { &self.default_output } else { output };
        if !self.inputs.iter().any(|d| d.id == input) {
            bail!("Выбранный микрофон недоступен.");
        }
        if !self.outputs.iter().any(|d| d.id == output) {
            bail!("Выбранное устройство вывода недоступно.");
        }
        Ok((input.to_owned(), OutputDevice { id: output.into(), pipewire: self.pipewire }))
    }
}

pub(super) fn capture(source: String) -> Result<(CaptureStreamHandle, mpsc::Receiver<Vec<f32>>)> {
    let audio =
        AudioCapture::new(CaptureConfig { target_sample_rate: INPUT_RATE, source: Some(source) });
    let (tx, rx) = mpsc::channel(24);
    // Capture callbacks never wait for the socket. Keep each block at 20 ms.
    let mut frame = Vec::with_capacity(320);
    let handle = audio.start_with_forwarder(move |pcm| {
        for &sample in pcm {
            frame.push(sample);
            if frame.len() == 320 {
                let _ = tx.try_send(std::mem::replace(&mut frame, Vec::with_capacity(320)));
            }
        }
    })?;
    Ok((handle, rx))
}

#[derive(Clone)]
pub(super) struct OutputDevice {
    pub id: String,
    pipewire: bool,
}

pub(super) struct Playback {
    child: Child,
    stdin: Option<ChildStdin>,
    pub rate: u32,
}

impl OutputDevice {
    pub(super) fn play(&self, rate: u32, volume: f32) -> Result<Playback> {
        let mut cmd = Command::new(if self.pipewire { "pw-play" } else { "paplay" });
        cmd.args(["--raw", "--channels=1"]).arg(format!("--rate={rate}"));
        if self.pipewire {
            cmd.args([
                "--format=s16",
                "--latency=30ms",
                "-P",
                "{node.dont-reconnect=true node.dont-fallback=true}",
            ])
            .arg(format!("--target={}", self.id))
            .arg(format!("--volume={volume}"))
            .arg("-");
        } else {
            cmd.args(["--format=s16le", "--latency-msec=30", "--stream-name=Fono Study Copilot"])
                .arg(format!("--device={}", self.id))
                .arg(format!("--volume={}", (volume * 65_536.0).round() as u32));
        }
        let mut child = cmd
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stderr(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .context("Не удалось запустить воспроизведение.")?;
        let stdin = child.stdin.take();
        Ok(Playback { child, stdin, rate })
    }
}

impl Playback {
    pub(super) async fn push(&mut self, pcm: &[f32]) -> Result<()> {
        let bytes: Vec<_> = pcm
            .iter()
            .flat_map(|x| ((x.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())
            .collect();
        let stdin = self.stdin.as_mut().context("Поток воспроизведения закрыт.")?;
        tokio::time::timeout(Duration::from_secs(2), stdin.write_all(&bytes))
            .await
            .context("Устройство вывода перестало принимать аудио.")??;
        Ok(())
    }

    pub(super) fn finish(&mut self) {
        self.stdin.take();
    }

    pub(super) fn done(&mut self) -> Result<bool> {
        match self.child.try_wait()? {
            None => Ok(false),
            Some(status) if status.success() && self.stdin.is_none() => Ok(true),
            Some(_) => bail!("Воспроизведение прервано. Проверьте устройство вывода."),
        }
    }
}

#[derive(Default)]
pub(super) struct Activity {
    vad: WebRtcVadStub,
    pub active: bool,
    quiet_frames: u8,
    loud_frames: u8,
    lead: std::collections::VecDeque<Vec<f32>>,
}

pub(super) enum Frame {
    Start(Vec<Vec<f32>>),
    Audio(Vec<f32>),
    End,
    Wait,
}

impl Activity {
    pub(super) fn feed(&mut self, pcm: Vec<f32>) -> Result<Frame> {
        let voice = self.vad.classify(&pcm)? == VadDecision::Speech;
        if self.active {
            self.quiet_frames = if voice { 0 } else { self.quiet_frames + 1 };
            if self.quiet_frames == 22 {
                *self = Self::default();
                return Ok(Frame::End);
            }
            return Ok(Frame::Audio(pcm));
        }
        self.loud_frames = if voice { self.loud_frames + 1 } else { 0 };
        if self.lead.len() >= 8 {
            self.lead.pop_front();
        }
        self.lead.push_back(pcm);
        if self.loud_frames == 3 {
            self.active = true;
            return Ok(Frame::Start(self.lead.drain(..).collect()));
        }
        Ok(Frame::Wait)
    }
}

pub(super) async fn watch_devices(source: &str, output: &str) -> anyhow::Error {
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let devices = tokio::try_join!(list("sources"), list("sinks"));
        match devices {
            Ok((inputs, outputs))
                if inputs.iter().any(|d| d.id == source)
                    && outputs.iter().any(|d| d.id == output) => {}
            Ok(_) | Err(_) => {
                return anyhow::anyhow!(
                    "Аудиоустройство отключено. Выберите устройство и запустите новую сессию."
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_vad_keeps_lead_in_and_ends_on_a_pause() {
        let mut activity = Activity::default();
        for _ in 0..10 {
            assert!(matches!(activity.feed(vec![0.0; 320]).unwrap(), Frame::Wait));
        }
        for _ in 0..2 {
            assert!(matches!(activity.feed(vec![0.12; 320]).unwrap(), Frame::Wait));
        }
        assert!(
            matches!(activity.feed(vec![0.12; 320]).unwrap(), Frame::Start(lead) if lead.len() == 8)
        );
        for _ in 0..21 {
            assert!(matches!(activity.feed(vec![0.0; 320]).unwrap(), Frame::Audio(_)));
        }
        assert!(matches!(activity.feed(vec![0.0; 320]).unwrap(), Frame::End));
        assert!(!activity.active);
    }
}
