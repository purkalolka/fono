// SPDX-License-Identifier: GPL-3.0-only

use std::io::Write;
use std::path::Path;
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use regex::Regex;
use serde::Deserialize;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use super::profile::{Material, MaterialKind, Section, MAX_MATERIAL_TEXT};

pub(super) const MAX_FILE_BYTES: usize = 8 * 1024 * 1024;
const MAX_DIRECTORY_PATHS: usize = 10_000;

pub(super) fn contains_secret(text: &str) -> bool {
    static SECRET: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?im)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----|\bAIza[0-9A-Za-z_-]{35}\b|\b(?:gh[pousr]_|github_pat_)[a-z0-9_]{20,}|\b(?:sk-live-|sk-proj-|sk-ant-|gsk_|xox[baprs]-)[a-z0-9_-]{16,}|(?:^|[\s{;,])\s*["']?(?:[a-z0-9]+[_-])?(?:api[_-]?key|password|secret|access[_-]?token)["']?\s*[:=]\s*["']?[a-z0-9_+./=-]{12,}"#).expect("fixed secret pattern")
    });
    SECRET.is_match(text)
}

fn path_allowed(path: &str) -> bool {
    path.len() <= 512
        && !path.contains(['\\', ':'])
        && !path.chars().any(char::is_control)
        && !contains_secret(path)
        && path.split('/').all(|part| {
            let part = part.to_ascii_lowercase();
            !part.is_empty()
                && !part.starts_with('.')
                && !["target", "build", "node_modules", "vendor", "dist", "credentials", "secrets"]
                    .contains(&part.as_str())
                && !part.contains("credential")
                && !part.contains("secret")
                && !part.contains("api_key")
                && !part.contains("apikey")
                && !part.starts_with("id_rsa")
                && !part.starts_with("id_ed25519")
        })
}

pub(super) fn material_kind(path: &str) -> Result<MaterialKind> {
    if !path_allowed(path) {
        bail!("Исключён скрытый или потенциально конфиденциальный путь.");
    }
    let extension = Path::new(path).extension().and_then(|v| v.to_str()).unwrap_or_default();
    match extension.to_ascii_lowercase().as_str() {
        "cpp" | "c" | "h" | "hpp" | "asm" | "s" | "rs" | "py" | "java" => Ok(MaterialKind::Code),
        "pdf" | "docx" | "txt" | "md" | "json" | "toml" | "yaml" | "yml" => {
            Ok(MaterialKind::Theory)
        }
        _ => bail!("Формат файла не поддерживается."),
    }
}

fn decode_text(bytes: &[u8]) -> Result<String> {
    let (encoding, skip) = encoding_rs::Encoding::for_bom(bytes).unwrap_or((encoding_rs::UTF_8, 0));
    let bytes = &bytes[skip..];
    let text = encoding
        .decode_without_bom_handling_and_without_replacement(bytes)
        .or_else(|| {
            if skip == 0 {
                encoding_rs::WINDOWS_1251.decode_without_bom_handling_and_without_replacement(bytes)
            } else {
                None
            }
        })
        .context("Не удалось определить кодировку текста.")?;
    if text.chars().any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n' | '\x0c')) {
        bail!("Файл содержит бинарные данные.");
    }
    Ok(text.into_owned())
}

async fn limited_output(mut cmd: Command, limit: u64) -> Result<Vec<u8>> {
    let mut child = cmd
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    tokio::time::timeout(Duration::from_secs(8), async {
        let mut bytes = Vec::new();
        child
            .stdout
            .take()
            .context("Дочерний процесс не открыл stdout.")?
            .take(limit + 1)
            .read_to_end(&mut bytes)
            .await?;
        if bytes.len() as u64 > limit {
            bail!("Извлечённые данные превышают лимит.");
        }
        if !child.wait().await?.success() {
            bail!("Утилита завершилась с ошибкой. Проверьте формат и целостность файла.");
        }
        Ok(bytes)
    })
    .await
    .context("Превышено время обработки документа.")?
}

async fn pdf_sections(file: &Path) -> Result<Vec<Section>> {
    let mut cmd = Command::new("pdftotext");
    cmd.args(["-enc", "UTF-8", "-layout"]).arg(file).arg("-");
    let text = String::from_utf8(
        limited_output(cmd, MAX_MATERIAL_TEXT as u64)
            .await
            .context("Извлечение PDF (требуется pdftotext)")?,
    )?;
    let mut pages: Vec<_> = text.split('\x0c').collect();
    if pages.last() == Some(&"") {
        pages.pop();
    }
    if pages.iter().all(|page| page.trim().is_empty()) {
        bail!("В PDF нет извлекаемого текста. Для скана нужен OCR.");
    }
    Ok(pages
        .into_iter()
        .enumerate()
        .map(|(index, page)| Section {
            label: format!("Страница {}", index + 1),
            text: if page.trim().is_empty() {
                "[нет извлекаемого текста]".into()
            } else {
                page.into()
            },
        })
        .collect())
}

async fn docx_sections(xml: Vec<u8>) -> Result<Vec<Section>> {
    // Only UTF-8 OOXML without DTDs is passed to the transformation. This
    // disallows external entities and leaves only the embedded stylesheet.
    let xml = String::from_utf8(xml).context("XML в DOCX должен быть в UTF-8.")?;
    if xml.contains("<!DOCTYPE") || xml.contains('\0') {
        bail!("Документ содержит неподдерживаемый DOCTYPE или бинарные данные.");
    }
    let mut document = tempfile::NamedTempFile::new()?;
    document.write_all(xml.as_bytes())?;
    let mut style = tempfile::NamedTempFile::new()?;
    style.write_all(include_bytes!("document.xsl"))?;
    let mut cmd = Command::new("xsltproc");
    cmd.args(["--nonet", "--novalid", "--nowrite", "--nomkdir"])
        .arg(style.path())
        .arg(document.path());
    let text = String::from_utf8(
        limited_output(cmd, MAX_MATERIAL_TEXT as u64)
            .await
            .context("Чтение XML в DOCX (требуется xsltproc)")?,
    )?;
    if text.trim().is_empty() {
        bail!("В DOCX нет извлекаемого текста.");
    }
    Ok(vec![Section { label: String::new(), text }])
}

pub(super) async fn extract(path: String, data: Vec<u8>) -> Result<Material> {
    let kind = material_kind(&path)?;
    if data.is_empty() || data.len() > MAX_FILE_BYTES {
        bail!("Файл пуст или превышает лимит 8 МиБ.");
    }
    let ext = path.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase()).unwrap_or_default();
    let sections = match ext.as_str() {
        "pdf" | "docx" => {
            let mut temp = tempfile::NamedTempFile::new()?;
            temp.write_all(&data)?;
            if ext == "pdf" {
                pdf_sections(temp.path()).await?
            } else {
                let mut cmd = Command::new("bsdtar");
                // Only stream the requested ZIP entry. Never extract paths to disk.
                cmd.arg("-xOf").arg(temp.path()).arg("--").arg("word/document.xml");
                let xml = limited_output(cmd, 4 * MAX_MATERIAL_TEXT as u64)
                    .await
                    .context("Извлечение DOCX (требуется bsdtar)")?;
                docx_sections(xml).await?
            }
        }
        _ => vec![Section { label: String::new(), text: decode_text(&data)? }],
    };
    if sections.iter().any(|s| contains_secret(&s.text) || contains_secret(&s.label)) {
        bail!("В файле обнаружен возможный секрет.");
    }
    Ok(Material { path, kind, sections })
}

#[derive(Deserialize)]
pub(super) struct IgnoreFile {
    pub path: String,
    pub text: String,
}

// Evaluate .gitignore with Git's own precedence, anchoring and negation rules.
// This creates only rule files in an empty temporary repository.
pub(super) fn directory_selection(
    paths: Vec<String>,
    rules: Vec<IgnoreFile>,
) -> Result<Vec<String>> {
    if paths.len() > MAX_DIRECTORY_PATHS || rules.len() > MAX_DIRECTORY_PATHS {
        bail!("В выбранной папке слишком много файлов.");
    }
    let mut candidates: Vec<_> = paths.into_iter().filter(|p| material_kind(p).is_ok()).collect();
    candidates.sort_unstable();
    candidates.dedup();
    if rules.is_empty() || candidates.is_empty() {
        return Ok(candidates);
    }
    let repo = tempfile::tempdir()?;
    let git = |args: &[&str]| {
        let mut git = std::process::Command::new("git");
        git.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .current_dir(repo.path())
            .args(args);
        git
    };
    if !git(&["init", "--quiet", "--template="])
        .status()
        .context("Для правил .gitignore требуется Git")?
        .success()
    {
        bail!("Не удалось подготовить проверку .gitignore.");
    }
    for rule in rules {
        if rule.text.len() > 64 * 1024 {
            bail!("Файл правил превышает 64 КиБ.");
        }
        match rule.path.rsplit_once('/') {
            Some((parent, ".gitignore")) if path_allowed(parent) => {
                std::fs::create_dir_all(repo.path().join(parent))?;
            }
            None if rule.path == ".gitignore" => {}
            _ => continue,
        }
        std::fs::write(repo.path().join(&rule.path), rule.text)?;
    }
    let mut input = tempfile::tempfile()?;
    for path in &candidates {
        write!(input, "{path}\0")?;
    }
    std::io::Seek::rewind(&mut input)?;
    let out =
        git(&["-c", "core.excludesFile=/dev/null", "check-ignore", "--no-index", "-z", "--stdin"])
            .stdin(input)
            .output()?;
    if !matches!(out.status.code(), Some(0 | 1)) {
        bail!("Не удалось применить правила .gitignore.");
    }
    let ignored =
        std::str::from_utf8(&out.stdout)?.split('\0').collect::<std::collections::HashSet<_>>();
    candidates.retain(|p| !ignored.contains(p.as_str()));
    Ok(candidates)
}
