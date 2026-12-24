//! Local state: data directory and an append-only JSONL activity history.

use anyhow::{Context, Result};
use serde_json::json;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

static HISTORY_LOCK: Mutex<()> = Mutex::new(());

pub fn data_dir() -> Result<PathBuf> {
    let base = dirs::data_dir().context("could not resolve the user data directory")?;
    let dir = base.join("RedHawk");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

pub fn exfil_dir() -> Result<PathBuf> {
    let dir = data_dir()?.join("exfil");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

pub fn history_path() -> Result<PathBuf> {
    Ok(data_dir()?.join("history.jsonl"))
}

/// Key=value settings file: threads, timeout, timing, top.
pub fn config_path() -> Result<PathBuf> {
    Ok(data_dir()?.join("config"))
}

pub fn load_config() -> Result<Vec<(String, String)>> {
    let path = config_path()?;
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
    };
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Skip malformed lines instead of bricking every command; the next
        // `config <key> <value>` rewrites the file without them.
        if let Some((k, v)) = line.split_once('=') {
            out.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    Ok(out)
}

pub fn set_config(key: &str, value: &str) -> Result<PathBuf> {
    let path = config_path()?;
    let mut entries = load_config()?;
    entries.retain(|(k, _)| k != key);
    entries.push((key.to_string(), value.to_string()));
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut text = String::new();
    for (k, v) in entries {
        text.push_str(&format!("{k}={v}\n"));
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, &text).with_context(|| format!("write {}", tmp.display()))?;
    std::fs::rename(&tmp, &path).with_context(|| format!("replace {}", path.display()))?;
    Ok(path)
}

pub fn append_history(kind: &str, target: &str, detail: &str) {
    let Ok(path) = history_path() else {
        return;
    };
    let line = json!({
        "at": chrono::Utc::now().to_rfc3339(),
        "kind": kind,
        "target": target,
        "detail": detail,
    });
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _guard = HISTORY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _ = writeln!(f, "{line}");
    }
}
