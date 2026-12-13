//! Exfiltration packaging: collect files, hash them, bundle to JSON, gzip,
//! then AES-256-GCM encrypt. Key is read from `REDHAWK_EXFIL_KEY` (hex) or
//! generated once into the user data directory.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use flate2::write::GzEncoder;
use flate2::Compression;
use rand::RngCore;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 4] = b"RHX1";
const NONCE_LEN: usize = 12;
const MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
const MAX_DEPTH: usize = 32;

#[derive(Serialize)]
struct FileEntry {
    path: String,
    size: u64,
    sha256: String,
    content: String,
}

#[derive(Serialize)]
struct Bundle {
    created_at: String,
    root: String,
    file_count: usize,
    total_bytes: u64,
    files: Vec<FileEntry>,
}

fn walk(root: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let mut visited = std::collections::HashSet::new();
    walk_inner(root, out, 0, &mut visited)
}

fn walk_inner(
    root: &Path,
    out: &mut Vec<PathBuf>,
    depth: usize,
    visited: &mut std::collections::HashSet<PathBuf>,
) -> Result<()> {
    if depth > MAX_DEPTH {
        return Ok(());
    }
    // A symlinked ancestor would otherwise recurse until the depth cap. Visit
    // each real directory once.
    if let Ok(real) = root.canonicalize() {
        if !visited.insert(real) {
            return Ok(());
        }
    }
    for entry in fs::read_dir(root).with_context(|| format!("cannot read {}", root.display()))? {
        let entry = entry?;
        let path = entry.path();
        // metadata() follows symlinks, so a symlinked file is included rather
        // than silently skipped. The visited set breaks directory cycles.
        let meta = match fs::metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.is_dir() {
            walk_inner(&path, out, depth + 1, visited)?;
        } else if meta.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

fn key_bytes(create: bool) -> Result<[u8; 32]> {
    if let Ok(hex) = std::env::var("REDHAWK_EXFIL_KEY") {
        let hex = hex.trim();
        if hex.len() != 64 {
            bail!("REDHAWK_EXFIL_KEY must be 64 hex characters (32 bytes)");
        }
        let mut key = [0u8; 32];
        for i in 0..32 {
            key[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16)
                .context("REDHAWK_EXFIL_KEY is not valid hex")?;
        }
        return Ok(key);
    }

    let path = crate::store::data_dir()?.join("exfil.key");
    if path.exists() {
        let raw = fs::read(&path)?;
        if raw.len() != 32 {
            bail!("{} is corrupt (expected 32 bytes)", path.display());
        }
        let mut key = [0u8; 32];
        key.copy_from_slice(&raw);
        return Ok(key);
    }
    if !create {
        bail!(
            "no exfil key at {}; set REDHAWK_EXFIL_KEY or package something first",
            path.display()
        );
    }

    let mut key = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut key);
    #[cfg(unix)]
    {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        f.write_all(&key)?;
    }
    #[cfg(not(unix))]
    {
        // create_new so two concurrent first runs cannot both "win" and leave
        // one archive under a key that was overwritten.
        use std::io::Write as _;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        f.write_all(&key)?;
    }
    Ok(key)
}

/// Package a directory into an encrypted `.enc` archive.
pub fn package_dir(dir: &str, out: Option<&str>) -> Result<PathBuf> {
    let root = Path::new(dir);
    if !root.is_dir() {
        bail!("not a directory: {dir}");
    }

    let mut files = Vec::new();
    walk(root, &mut files)?;
    if files.is_empty() {
        bail!("no files found under {dir}");
    }

    let mut entries = Vec::with_capacity(files.len());
    let mut total_bytes = 0u64;
    for path in &files {
        // Never bundle the exfil key itself.
        if path.file_name().and_then(|n| n.to_str()) == Some("exfil.key") {
            continue;
        }
        // Check before reading so a single huge file cannot exhaust memory.
        let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if total_bytes.saturating_add(size) > MAX_TOTAL_BYTES {
            bail!(
                "bundle exceeds {} MiB; package a smaller directory",
                MAX_TOTAL_BYTES / (1024 * 1024)
            );
        }
        let content = fs::read(path)?;
        total_bytes += content.len() as u64;
        entries.push(FileEntry {
            path: path.to_string_lossy().to_string(),
            size: content.len() as u64,
            sha256: hex(&Sha256::digest(&content)),
            content: STANDARD.encode(&content),
        });
    }

    let bundle = Bundle {
        created_at: chrono::Utc::now().to_rfc3339(),
        root: root.to_string_lossy().to_string(),
        file_count: entries.len(),
        total_bytes,
        files: entries,
    };
    let json = serde_json::to_vec(&bundle)?;

    let mut gz = GzEncoder::new(Vec::new(), Compression::new(9));
    gz.write_all(&json)?;
    let compressed = gz.finish()?;

    let key = key_bytes(true)?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut nonce = [0u8; NONCE_LEN];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&nonce), compressed.as_ref())
        .map_err(|e| anyhow::anyhow!("encryption failed: {e}"))?;

    let mut payload = Vec::with_capacity(4 + NONCE_LEN + ciphertext.len());
    payload.extend_from_slice(MAGIC);
    payload.extend_from_slice(&nonce);
    payload.extend_from_slice(&ciphertext);

    let path = match out {
        Some(p) => PathBuf::from(p),
        None => {
            let stamp = chrono::Utc::now().format("%Y%m%d_%H%M%S");
            fresh_path(&crate::store::exfil_dir()?, &format!("redhawk_exfil_{stamp}"), "enc")
        }
    };
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(&path, payload)?;
    Ok(path)
}

/// Decrypt an archive back to its JSON bundle. Used by `redhawk exfil --decrypt`.
pub fn decrypt(path: &str, out: Option<&str>) -> Result<PathBuf> {
    let raw = fs::read(path).with_context(|| format!("cannot read {path}"))?;
    if raw.len() < 4 + NONCE_LEN || &raw[..4] != MAGIC {
        bail!("not a RedHawk exfil archive");
    }
    let nonce = Nonce::from_slice(&raw[4..4 + NONCE_LEN]);
    let key = key_bytes(false)?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| anyhow::anyhow!("{e}"))?;
    let plain = cipher
        .decrypt(nonce, &raw[4 + NONCE_LEN..])
        .map_err(|_| anyhow::anyhow!("decryption failed: wrong key or corrupt archive"))?;

    let mut gz = flate2::read::GzDecoder::new(plain.as_slice());
    let mut json = Vec::new();
    std::io::Read::read_to_end(&mut gz, &mut json)?;

    let path = match out {
        Some(p) => PathBuf::from(p),
        None => {
            let stamp = chrono::Utc::now().format("%Y%m%d_%H%M%S");
            fresh_path(&crate::store::exfil_dir()?, &format!("decrypted_bundle_{stamp}"), "json")
        }
    };
    fs::write(&path, json)?;
    Ok(path)
}

/// First free `dir/stem.ext`, then `stem_1.ext`, `stem_2.ext`, ...
fn fresh_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut candidate = dir.join(format!("{stem}.{ext}"));
    let mut n = 1;
    while candidate.exists() {
        candidate = dir.join(format!("{stem}_{n}.{ext}"));
        n += 1;
    }
    candidate
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
    }
    s
}
