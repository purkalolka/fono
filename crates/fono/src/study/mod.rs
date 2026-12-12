// SPDX-License-Identifier: GPL-3.0-only

mod audio;
mod import;
mod profile;
mod session;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::{anyhow, bail, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::Mutex;

use fono_assistant::history::ChatTurn;
use fono_core::paths::Paths;
use fono_core::provider_catalog::GEMINI_LIVE_MODELS;

use self::profile::{
    build_context, load, new_id, profile_path, save, timestamp, Profile, Settings,
};
use self::session::{Command, Running, Status};

pub struct Study {
    root: PathBuf,
    secrets: PathBuf,
    store: Mutex<()>,
    runtime: Mutex<Option<Running>>,
    stopping: AtomicBool,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    List,
    View { id: String },
    Create,
    Duplicate { id: String },
    Delete { id: String },
    Save { id: String, settings: Settings },
    ImportMaterial { id: String, path: String, data: String },
    RemoveMaterial { id: String, path: String },
    FilterDirectory { paths: Vec<String>, rules: Vec<import::IgnoreFile> },
    ImportProfile { profile: Profile },
    ExportProfile { id: String },
    Devices,
    TestMicrophone { id: String },
    TestOutput { id: String },
    TestConnection { id: String },
    Start { id: String, confirmed_files: Vec<String> },
    Stop,
    Pause,
    Resume,
    CancelReply,
    Status,
    GetTranscript { id: String },
    ClearTranscript { id: String },
}

impl Study {
    pub(crate) fn new(paths: &Paths) -> Self {
        Self {
            root: paths.data_dir.join("study"),
            secrets: paths.secrets_file(),
            store: Mutex::new(()),
            runtime: Mutex::new(None),
            stopping: AtomicBool::new(false),
        }
    }

    pub(crate) fn hook(self: &Arc<Self>) -> fono_net::web_settings::StudyFn {
        let study = self.clone();
        Arc::new(move |value| {
            let study = study.clone();
            Box::pin(async move {
                let request = serde_json::from_value(value)
                    .map_err(|e| format!("Некорректный запрос Study Copilot: {e}"))?;
                study.request(request).await.map_err(|e| format!("{e:#}"))
            })
        })
    }

    pub(crate) async fn shutdown(&self) {
        self.stopping.store(true, Ordering::Relaxed);
        let session = self.runtime.lock().await.take();
        if let Some(session) = session {
            session.stop().await;
        }
    }

    async fn request(&self, request: Request) -> Result<Value> {
        match request {
            Request::Devices => Ok(serde_json::to_value(audio::devices().await?)?),
            Request::TestConnection { id } => {
                session::probe(&load(&self.root, &id)?, &self.secrets).await?;
                Ok(json!({"ok":true}))
            }
            Request::TestOutput { id } => {
                let runtime = self.runtime.lock().await;
                if runtime.as_ref().is_some_and(Running::active) {
                    bail!("Остановите сессию перед проверкой звука.");
                }
                let settings = load(&self.root, &id)?.settings;
                let (_, output) =
                    audio::devices().await?.select(&settings.microphone, &settings.output)?;
                let mut sink = output.play(24_000, f32::from(settings.volume) / 100.0)?;
                let pcm: Vec<_> = (0..7200)
                    .map(|i| (i as f32 * std::f32::consts::TAU * 523.25 / 24_000.0).sin() * 0.1)
                    .collect();
                sink.push(&pcm).await?;
                sink.finish();
                tokio::time::timeout(std::time::Duration::from_secs(3), async {
                    while !sink.done()? {
                        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
                    }
                    Ok::<_, anyhow::Error>(())
                })
                .await??;
                drop(sink);
                drop(runtime);
                Ok(json!({"ok":true}))
            }
            Request::TestMicrophone { id } => {
                let runtime = self.runtime.lock().await;
                if runtime.as_ref().is_some_and(Running::active) {
                    bail!("Остановите сессию перед проверкой микрофона.");
                }
                let settings = load(&self.root, &id)?.settings;
                let (input, _) =
                    audio::devices().await?.select(&settings.microphone, &settings.output)?;
                let (capture, mut frames) = audio::capture(input)?;
                let mut peak = 0.0_f32;
                let until = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
                while let Ok(Some(frame)) = tokio::time::timeout_at(until, frames.recv()).await {
                    peak = frame.into_iter().fold(peak, |max, sample| max.max(sample.abs()));
                }
                drop(capture);
                drop(runtime);
                Ok(json!({"peak": peak}))
            }
            Request::FilterDirectory { paths, rules } => Ok(
                json!({"paths": tokio::task::spawn_blocking(move || import::directory_selection(paths, rules)).await??}),
            ),
            Request::ImportMaterial { id, path, data } => {
                if data.len() > import::MAX_FILE_BYTES.div_ceil(3) * 4 {
                    bail!("Лимит файла — 8 МиБ.");
                }
                let material = import::extract(path, STANDARD.decode(data)?).await?;
                let _guard = self.store.lock().await;
                let mut profile = load(&self.root, &id)?;
                profile.materials.retain(|m| m.path != material.path);
                profile.materials.push(material);
                self.update(profile)
            }
            Request::Start { id, confirmed_files } => self.start(id, confirmed_files).await,
            Request::Status => {
                let state = self
                    .runtime
                    .lock()
                    .await
                    .as_ref()
                    .map_or_else(Status::default, |s| s.status(true));
                Ok(serde_json::to_value(state)?)
            }
            Request::Stop => self.control(Command::Stop).await,
            Request::Pause => self.control(Command::Pause).await,
            Request::Resume => self.control(Command::Resume).await,
            Request::CancelReply => self.control(Command::CancelReply).await,
            request => self.profiles(request).await,
        }
    }

    async fn start(&self, id: String, confirmed_files: Vec<String>) -> Result<Value> {
        let _guard = self.store.lock().await;
        let mut runtime = self.runtime.lock().await;
        if self.stopping.load(Ordering::Relaxed) {
            bail!("Fono завершает работу.");
        }
        if runtime.as_ref().is_some_and(Running::active) {
            bail!("Учебная сессия уже запущена.");
        }
        let profile = load(&self.root, &id)?;
        profile.validate()?;
        if !profile.materials.iter().map(|m| &m.path).eq(confirmed_files.iter()) {
            bail!("Список материалов изменился. Обновите профиль и проверьте список файлов.");
        }
        *runtime = Some(Running::spawn(profile, &self.secrets, self.root.clone())?);
        drop(runtime);
        Ok(json!({"ok":true}))
    }

    async fn control(&self, command: Command) -> Result<Value> {
        if let Some(session) = self.runtime.lock().await.as_ref().filter(|s| s.active()) {
            session.send(command)?;
        }
        Ok(json!({"ok":true}))
    }

    fn update(&self, mut profile: Profile) -> Result<Value> {
        profile.updated = timestamp();
        save(&self.root, &profile)?;
        Ok(view(&profile))
    }

    async fn profiles(&self, request: Request) -> Result<Value> {
        let _guard = self.store.lock().await;
        match request {
            Request::List => self.list(),
            Request::View { id } => Ok(view(&load(&self.root, &id)?)),
            Request::Create => self.update(Profile::new(new_id()?)),
            Request::Duplicate { id } => {
                let mut profile = load(&self.root, &id)?;
                profile.id = new_id()?;
                profile.created = timestamp();
                profile.settings.name = format!(
                    "{} — копия",
                    profile.settings.name.chars().take(110).collect::<String>()
                );
                self.update(profile)
            }
            Request::Delete { id } => {
                self.assert_inactive(&id).await?;
                remove_if_present(transcript_path(&self.root, &id)?)?;
                std::fs::remove_file(profile_path(&self.root, &id)?)?;
                Ok(json!({"ok":true}))
            }
            Request::Save { id, settings } => {
                let mut profile = load(&self.root, &id)?;
                profile.settings = settings;
                self.update(profile)
            }
            Request::RemoveMaterial { id, path } => {
                let mut profile = load(&self.root, &id)?;
                profile.materials.retain(|material| material.path != path);
                self.update(profile)
            }
            Request::ImportProfile { mut profile } => {
                profile.id = new_id()?;
                profile.created = timestamp();
                self.update(profile)
            }
            Request::ExportProfile { id } => {
                let profile = load(&self.root, &id)?;
                profile.validate()?;
                Ok(serde_json::to_value(profile)?)
            }
            Request::GetTranscript { id } => {
                let path = transcript_path(&self.root, &id)?;
                match std::fs::read(path) {
                    Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!([])),
                    Err(e) => Err(e.into()),
                }
            }
            Request::ClearTranscript { id } => {
                self.assert_inactive(&id).await?;
                remove_if_present(transcript_path(&self.root, &id)?)?;
                Ok(json!({"ok":true}))
            }
            _ => Err(anyhow!("Неизвестный запрос профиля.")),
        }
    }

    async fn assert_inactive(&self, id: &str) -> Result<()> {
        if self
            .runtime
            .lock()
            .await
            .as_ref()
            .is_some_and(|s| s.active() && s.status(false).profile == id)
        {
            bail!("Остановите сессию этого профиля.");
        }
        Ok(())
    }

    fn list(&self) -> Result<Value> {
        std::fs::create_dir_all(&self.root)?;
        let mut profiles = Vec::new();
        for entry in std::fs::read_dir(&self.root)? {
            let entry = entry?;
            let path = entry.path();
            let stem = path.file_stem().and_then(|v| v.to_str()).unwrap_or_default();
            if path.extension().is_some_and(|ext| ext == "json")
                && profile_path(&self.root, stem).is_ok()
            {
                let profile = load(&self.root, stem)?;
                profiles.push(json!({"id": profile.id, "name": profile.settings.name, "updated": profile.updated}));
            }
        }
        profiles.sort_by_key(|value| std::cmp::Reverse(value["updated"].as_u64()));
        Ok(
            json!({"profiles":profiles,"models":GEMINI_LIVE_MODELS,"default_prompt": profile::default_prompt()}),
        )
    }
}

fn view(profile: &Profile) -> Value {
    json!({"profile":profile,"context":build_context(profile).size})
}

fn transcript_path(directory: &Path, id: &str) -> Result<PathBuf> {
    let path = profile_path(directory, id)?;
    Ok(path.with_extension("transcript.json"))
}

fn remove_if_present(path: PathBuf) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn save_transcript(directory: &Path, id: &str, history: &[ChatTurn]) -> Result<()> {
    if history.is_empty() {
        return Ok(());
    }
    let transcript: Vec<_> =
        history.iter().map(|turn| json!({"role":turn.role.as_str(),"text":turn.content})).collect();
    let mut tmp = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer(&mut tmp, &transcript)?;
    tmp.flush()?;
    tmp.as_file().sync_all()?;
    tmp.persist(transcript_path(directory, id)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn profiles_and_context_keep_code_links_and_russian_theory() {
        let root = tempfile::tempdir().unwrap();
        let mut profile = Profile::new(new_id().unwrap());
        profile.settings.focus = "Array::operator=".into();
        profile.materials.push(
            import::extract(
                "include/Array.h".into(),
                b"class Array {\n  int* data; // owned memory\n};".to_vec(),
            )
            .await
            .unwrap(),
        );
        profile.materials.push(
            import::extract("notes.txt".into(), vec![0xc0, 0xe7, 0xfb, 0x20, 0xce, 0xce, 0xcf])
                .await
                .unwrap(),
        );
        profile
            .materials
            .push(import::extract("loop.asm".into(), b"mov ax, bx".to_vec()).await.unwrap());
        save(root.path(), &profile).unwrap();
        let decoded = load(root.path(), &profile.id).unwrap();
        let context = build_context(&decoded);
        assert_eq!(context.size.files, 3);
        assert!(context.size.estimated_tokens > 0);
        for fragment in [
            "include/Array.h",
            "   2 |   int* data; // owned memory",
            "Азы ООП",
            "Array::operator=",
            "mov ax, bx",
        ] {
            assert!(context.materials.contains(fragment), "missing {fragment}");
        }
        assert!(context.system.contains("русский"));
        assert!(profile_path(root.path(), "../bad").is_err());
        let mut export = serde_json::to_value(decoded).unwrap();
        export["schema_version"] = json!(999);
        assert!(serde_json::from_value::<Profile>(export).unwrap().validate().is_err());
    }

    #[tokio::test]
    async fn rejects_secrets_and_corrupt_materials() {
        let key = format!("AIza{}", "A".repeat(35));
        assert!(import::extract("notes.txt".into(), key.into_bytes()).await.is_err());
        assert!(import::extract("project/.env/txt.txt".into(), b"hidden".to_vec()).await.is_err());
        assert!(import::extract("document.docx".into(), b"invalid archive".to_vec())
            .await
            .is_err());
        assert!(import::extract("lecture.pdf".into(), b"invalid PDF".to_vec()).await.is_err());
        assert!(import::extract("main.cpp".into(), b"binary\x00file".to_vec()).await.is_err());
    }

    #[tokio::test]
    async fn imports_pdf_pages_and_docx_headings_and_tables() {
        let pdf = import::extract(
            "pages.pdf".into(),
            include_bytes!("../../tests/fixtures/study/pages.pdf").to_vec(),
        )
        .await
        .unwrap();
        assert_eq!(pdf.sections.len(), 2);
        assert_eq!(pdf.sections[1].label, "Страница 2");
        assert!(pdf.sections[1].text.contains("Second page"));
        let doc = import::extract(
            "headings.docx".into(),
            include_bytes!("../../tests/fixtures/study/headings.docx").to_vec(),
        )
        .await
        .unwrap();
        let text = &doc.sections[0].text;
        assert!(text.contains("## Заголовок"));
        assert!(text.contains("Текст & смысл"));
        assert!(text.contains("Класс  | Массив"));
    }

    #[test]
    fn directory_import_respects_nested_gitignore_and_negations() {
        let paths = [
            "main.cpp",
            "build/lib.cpp",
            "generated.cpp",
            "notes/.env",
            "notes/data.txt",
            "notes/keep.txt",
            "keys/private.pem",
            "notes/unknown.exe",
        ];
        let rules = [
            import::IgnoreFile {
                path: ".gitignore".into(),
                text: "generated.cpp\nnotes/*.txt\n".into(),
            },
            import::IgnoreFile { path: "notes/.gitignore".into(), text: "!keep.txt\n".into() },
        ];
        let result =
            import::directory_selection(paths.map(String::from).to_vec(), rules.into()).unwrap();
        assert_eq!(result, ["main.cpp", "notes/keep.txt"]);
    }
}
