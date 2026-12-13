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
