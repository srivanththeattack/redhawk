//! Token-gated HTTP C2 listener.
//!
//! Endpoints:
//!   POST /c2/checkin   agent registration + task pickup
//!   POST /c2/result    task result
//!   POST /c2/upload    file upload (basename-sanitised)
//!   GET  /api/status   listener summary
//!   GET  /api/agents   agent list
//!   GET  /api/tasks    task list, newest first; ?agentId=... filters
//!   POST /api/task     queue a command: {"agentId":"...","command":"..."}
//!
//! Every route except `/` requires `X-RedHawk-Token` when a token is set.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

const MAX_BODY: usize = 8 * 1024 * 1024;
const MAX_CONNECTIONS: usize = 64;
const MAX_TASKS: usize = 2000;
const AGENT_OFFLINE_AFTER_SECS: i64 = 120;

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Agent {
    pub id: String,
    pub hostname: String,
    pub username: String,
    pub os: String,
    pub ip: String,
    pub first_seen: String,
    pub last_checkin: String,
    pub status: String,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub agent_id: String,
    pub command: String,
    pub status: String,
    pub result: Option<String>,
}

#[derive(Default)]
pub struct State {
    pub agents: HashMap<String, Agent>,
    pub tasks: Vec<Task>,
    seq: u64,
}

impl State {
    fn next_id(&mut self) -> String {
        self.seq += 1;
        format!("task_{}", self.seq)
    }

    /// Mark agents that have not checked in recently as offline, so broadcast
    /// stops queueing work onto dead clients.
    fn reap_offline(&mut self) {
        let now = chrono::Utc::now();
        for agent in self.agents.values_mut() {
            if agent.status != "online" {
                continue;
            }
            let Ok(seen) = chrono::DateTime::parse_from_rfc3339(&agent.last_checkin) else {
                continue;
            };
            if (now - seen.with_timezone(&chrono::Utc)).num_seconds() > AGENT_OFFLINE_AFTER_SECS {
                agent.status = "offline".to_string();
            }
        }
    }

    /// Keep the task log bounded. Completed and failed tasks are dropped first.
    fn prune_tasks(&mut self) {
        if self.tasks.len() <= MAX_TASKS {
            return;
        }
        let excess = self.tasks.len() - MAX_TASKS;
        let mut removed = 0;
        self.tasks.retain(|t| {
            if removed < excess && (t.status == "completed" || t.status == "failed") {
                removed += 1;
                false
            } else {
                true
            }
        });
        if self.tasks.len() > MAX_TASKS {
            let cut = self.tasks.len() - MAX_TASKS;
            self.tasks.drain(0..cut);
        }
    }
}

/// Lock the shared state, recovering from a poisoned mutex instead of
/// panicking every later request in its own thread.
fn lock_state(state: &Arc<Mutex<State>>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]")
}

pub struct C2Server {
    pub state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl C2Server {
    /// Bind and start the listener. Binding happens synchronously so port
    /// conflicts surface immediately.
    pub fn start(
        host: &str,
        port: u16,
        token: Option<String>,
        log: Sender<String>,
    ) -> Result<Self> {
        if token.is_none() && !is_loopback(host) {
            bail!(
                "refusing to bind {host}:{port} without a token; pass --token or bind 127.0.0.1"
            );
        }
        if let Some(t) = &token {
            if t.len() < 16 {
                bail!("token must be at least 16 characters");
            }
        }
        let listener = TcpListener::bind((host, port))
            .with_context(|| format!("cannot bind {host}:{port}"))?;
        listener.set_nonblocking(true)?;

        let state = Arc::new(Mutex::new(State::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let active = Arc::new(AtomicUsize::new(0));
        let auth = token.clone();

        let state_thread = Arc::clone(&state);
        let stop_thread = Arc::clone(&stop);
        let active_thread = Arc::clone(&active);
        let log_thread = log.clone();
        let host_thread = host.to_string();

        let handle = std::thread::spawn(move || {
            let _ = log_thread.send(format!("listening on {host_thread}:{port}"));
            while !stop_thread.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, peer)) => {
                        if active_thread.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                            active_thread.fetch_sub(1, Ordering::SeqCst);
                            let mut stream = stream;
                            let _ = respond(&mut stream, 503, "{\"error\":\"busy\"}");
                            continue;
                        }
                        let state = Arc::clone(&state_thread);
                        let auth = auth.clone();
                        let log = log_thread.clone();
                        let active = Arc::clone(&active_thread);
                        std::thread::spawn(move || {
                            let _ = handle_conn(stream, peer.ip().to_string(), state, auth, log);
                            active.fetch_sub(1, Ordering::SeqCst);
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    Err(e) => {
                        let _ = log_thread.send(format!("accept error: {e}"));
                        std::thread::sleep(Duration::from_millis(250));
                    }
                }
            }
            let _ = log_thread.send("listener stopped".to_string());
        });

        Ok(Self {
            state,
            stop,
            handle: Some(handle),
        })
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }

    pub fn queue(&self, agent_id: &str, command: &str) -> Option<String> {
        let mut st = self.state.lock().ok()?;
        if !st.agents.contains_key(agent_id) {
            return None;
        }
        let id = st.next_id();
        st.tasks.push(Task {
            id: id.clone(),
            agent_id: agent_id.to_string(),
            command: command.to_string(),
            status: "queued".to_string(),
            result: None,
        });
        st.prune_tasks();
        Some(id)
    }

    pub fn broadcast(&self, command: &str) -> usize {
        let mut st = match self.state.lock() {
            Ok(s) => s,
            Err(_) => return 0,
        };
        st.reap_offline();
        let ids: Vec<String> = st
            .agents
            .values()
            .filter(|a| a.status == "online")
            .map(|a| a.id.clone())
            .collect();
        for id in &ids {
            let task_id = st.next_id();
            st.tasks.push(Task {
                id: task_id,
                agent_id: id.clone(),
                command: command.to_string(),
                status: "queued".to_string(),
                result: None,
            });
        }
        st.prune_tasks();
        ids.len()
    }

    pub fn agents(&self) -> Vec<Agent> {
        match self.state.lock() {
            Ok(mut st) => {
                st.reap_offline();
                let mut v: Vec<Agent> = st.agents.values().cloned().collect();
                v.sort_by(|a, b| b.last_checkin.cmp(&a.last_checkin));
                v
            }
            Err(_) => Vec::new(),
        }
    }

    /// Newest-first snapshot of tasks, optionally filtered to one agent.
    /// Results are capped so a render loop or API call cannot clone megabytes
    /// per task.
    pub fn tasks(&self, agent_id: Option<&str>, limit: usize) -> Vec<Task> {
        const MAX_RESULT_CHARS: usize = 64 * 1024;
        match self.state.lock() {
            Ok(st) => st
                .tasks
                .iter()
                .rev()
                .filter(|t| agent_id.map(|id| t.agent_id == id).unwrap_or(true))
                .take(limit)
                .map(|t| {
                    let mut t = t.clone();
                    if let Some(result) = &mut t.result {
                        // Byte length is an upper bound on character count, so
                        // only scan when truncation is possible.
                        if result.len() > MAX_RESULT_CHARS {
                            *result = result.chars().take(MAX_RESULT_CHARS).collect();
                        }
                    }
                    t
                })
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    pub fn task_count(&self, status: &str) -> usize {
        match self.state.lock() {
            Ok(st) => st.tasks.iter().filter(|t| t.status == status).count(),
            Err(_) => 0,
        }
    }
}

impl Drop for C2Server {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Request {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn parse_query(raw: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for pair in raw.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            out.insert(
                percent_decode(k),
                percent_decode(v),
            );
        }
    }
    out
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn read_request(stream: &mut TcpStream) -> Result<Request> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end;

    loop {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            anyhow::bail!("connection closed before headers");
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = find(&buf, b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
        if buf.len() > 64 * 1024 {
            anyhow::bail!("header block too large");
        }
    }

    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().context("empty request")?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let target = parts.next().unwrap_or("/").to_string();
    let (raw_path, raw_query) = match target.split_once('?') {
        Some((p, q)) => (p, q),
        None => (target.as_str(), ""),
    };
    let path = raw_path.to_string();
    let query = parse_query(raw_query);

    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let content_length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if content_length > MAX_BODY {
        anyhow::bail!("body too large");
    }
    if headers
        .get("transfer-encoding")
        .map(|v| v.to_ascii_lowercase().contains("chunked"))
        .unwrap_or(false)
    {
        anyhow::bail!("chunked transfer encoding is not supported");
    }

    let mut body = buf[header_end..].to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_length);

    Ok(Request {
        method,
        path,
        query,
        headers,
        body,
    })
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn respond(stream: &mut TcpStream, status: u16, body: &str) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        411 => "Length Required",
        413 => "Payload Too Large",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "OK",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    stream.flush()
}

fn json(status: u16, value: serde_json::Value) -> (u16, String) {
    (status, value.to_string())
}

fn ct_eq(a: &str, b: &str) -> bool {
    // Hash both sides first so the comparison is fixed-width and does not leak
    // the expected token's length through an early return.
    let ha = Sha256::digest(a.as_bytes());
    let hb = Sha256::digest(b.as_bytes());
    let mut diff = 0u8;
    for i in 0..ha.len() {
        diff |= ha[i] ^ hb[i];
    }
    diff == 0
}

fn handle_conn(
    mut stream: TcpStream,
    peer: String,
    state: Arc<Mutex<State>>,
    token: Option<String>,
    log: Sender<String>,
) -> Result<()> {
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let req = match read_request(&mut stream) {
        Ok(r) => r,
        Err(e) => {
            let _ = respond(&mut stream, 400, &format!("{{\"error\":\"{e}\"}}"));
            return Ok(());
        }
    };

    // With auth disabled the listener only exists on loopback. Reject a Host
    // that is not loopback so DNS rebinding from a web page cannot reach it.
    if token.is_none() {
        let host = req
            .headers
            .get("host")
            .map(|h| h.rsplit_once(':').map(|(name, _)| name).unwrap_or(h))
            .map(|h| h.trim_start_matches('[').trim_end_matches(']'))
            .unwrap_or("");
        if !matches!(host, "127.0.0.1" | "localhost" | "::1") {
            let _ = respond(&mut stream, 403, "{\"error\":\"bad host\"}");
            return Ok(());
        }
    }

    if req.path == "/" {
        let _ = respond(&mut stream, 200, "{\"status\":\"ok\"}");
        return Ok(());
    }

    if let Some(expected) = &token {
        let supplied = req.headers.get("x-redhawk-token").map(String::as_str).unwrap_or("");
        if !ct_eq(expected, supplied) {
            let _ = respond(&mut stream, 401, "{\"error\":\"unauthorized\"}");
            return Ok(());
        }
    }

    let (status, body) = match (req.method.as_str(), req.path.as_str()) {
        ("POST", "/c2/checkin") => handle_checkin(&req.body, &state, &peer, &log),
        ("POST", "/c2/result") => handle_result(&req.body, &state, &log),
        ("POST", "/c2/upload") => handle_upload(&req.body, &log),
        ("GET", "/api/status") => {
            let mut st = lock_state(&state);
            st.reap_offline();
            json(
                200,
                serde_json::json!({
                    "agents": st.agents.len(),
                    "online": st.agents.values().filter(|a| a.status == "online").count(),
                    "tasks": st.tasks.len(),
                    "queued": st.tasks.iter().filter(|t| t.status == "queued").count(),
                    "sent": st.tasks.iter().filter(|t| t.status == "sent").count(),
                    "completed": st.tasks.iter().filter(|t| t.status == "completed").count(),
                    "failed": st.tasks.iter().filter(|t| t.status == "failed").count(),
                }),
            )
        }
        ("GET", "/api/agents") => {
            let mut st = lock_state(&state);
            st.reap_offline();
            let mut agents: Vec<&Agent> = st.agents.values().collect();
            agents.sort_by(|a, b| b.last_checkin.cmp(&a.last_checkin));
            json(200, serde_json::to_value(agents).unwrap_or_default())
        }
        ("GET", "/api/tasks") => {
            let st = lock_state(&state);
            let agent = req.query.get("agentId").map(String::as_str);
            let limit = req
                .query
                .get("limit")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(100)
                .min(MAX_TASKS);
            let tasks: Vec<&Task> = st
                .tasks
                .iter()
                .rev()
                .filter(|t| agent.map(|id| t.agent_id == id).unwrap_or(true))
                .take(limit)
                .collect();
            json(200, serde_json::to_value(tasks).unwrap_or_default())
        }
        ("POST", "/api/task") => handle_queue(&req.body, &state),
        _ => json(404, serde_json::json!({"error": "not found"})),
    };

    let _ = respond(&mut stream, status, &body);
    Ok(())
}

fn handle_checkin(
    body: &[u8],
    state: &Arc<Mutex<State>>,
    peer: &str,
    log: &Sender<String>,
) -> (u16, String) {
    #[derive(Deserialize)]
    struct Checkin {
        id: String,
        #[serde(default)]
        hostname: String,
        #[serde(default)]
        username: String,
        #[serde(default)]
        os: String,
    }

    let mut data: Checkin = match serde_json::from_slice(body) {
        Ok(d) => d,
        Err(e) => return json(400, serde_json::json!({"error": format!("bad json: {e}")})),
    };
    // Trust-boundary caps: an agent controls these strings.
    data.id = data.id.chars().take(128).collect();
    data.hostname = data.hostname.chars().take(256).collect();
    data.username = data.username.chars().take(128).collect();
    data.os = data.os.chars().take(128).collect();
    if data.id.is_empty() {
        return json(400, serde_json::json!({"error": "missing agent id"}));
    }

    let now = chrono::Utc::now().to_rfc3339();
    let mut st = lock_state(state);
    let is_new = !st.agents.contains_key(&data.id);

    if is_new {
        st.agents.insert(
            data.id.clone(),
            Agent {
                id: data.id.clone(),
                hostname: if data.hostname.is_empty() {
                    "unknown".into()
                } else {
                    data.hostname.clone()
                },
                username: if data.username.is_empty() {
                    "unknown".into()
                } else {
                    data.username.clone()
                },
                os: if data.os.is_empty() {
                    "unknown".into()
                } else {
                    data.os.clone()
                },
                ip: peer.to_string(),
                first_seen: now.clone(),
                last_checkin: now,
                status: "online".to_string(),
            },
        );
    } else if let Some(agent) = st.agents.get_mut(&data.id) {
        agent.last_checkin = now;
        agent.status = "online".to_string();
        agent.ip = peer.to_string();
        if !data.hostname.is_empty() {
            agent.hostname = data.hostname;
        }
        if !data.username.is_empty() {
            agent.username = data.username;
        }
        if !data.os.is_empty() {
            agent.os = data.os;
        }
    }

    let mut response = serde_json::json!({"status": "ok", "agentId": data.id});
    if let Some(task) = st
        .tasks
        .iter_mut()
        .find(|t| t.agent_id == data.id && t.status == "queued")
    {
        task.status = "sent".to_string();
        response["task"] = serde_json::json!({"id": task.id, "command": task.command});
        let _ = log.send(format!("task {} sent to {}", task.id, data.id));
    }
    if is_new {
        let _ = log.send(format!("new agent {} from {peer}", data.id));
    }
    st.prune_tasks();
    json(200, response)
}

fn handle_result(body: &[u8], state: &Arc<Mutex<State>>, log: &Sender<String>) -> (u16, String) {
    #[derive(Deserialize)]
    struct ResultBody {
        #[serde(rename = "taskId")]
        task_id: String,
        #[serde(rename = "agentId")]
        agent_id: String,
        #[serde(default)]
        output: String,
        #[serde(default)]
        status: String,
    }

    let data: ResultBody = match serde_json::from_slice(body) {
        Ok(d) => d,
        Err(e) => return json(400, serde_json::json!({"error": format!("bad json: {e}")})),
    };

    let new_status = if data.status.is_empty() {
        "completed"
    } else {
        data.status.as_str()
    };
    if !matches!(new_status, "completed" | "failed") {
        return json(
            400,
            serde_json::json!({"error": "status must be completed or failed"}),
        );
    }

    let mut st = lock_state(state);
    // A result must name the agent that owns the task and the task must be in
    // the `sent` state. Without both checks any client could overwrite another
    // agent's task by guessing or replaying a task id.
    let Some(task) = st
        .tasks
        .iter_mut()
        .find(|t| t.id == data.task_id && t.agent_id == data.agent_id)
    else {
        let _ = log.send(format!(
            "rejected result for {} from {} (unknown task or agent mismatch)",
            data.task_id, data.agent_id
        ));
        return json(404, serde_json::json!({"error": "unknown task for that agent"}));
    };
    if task.status != "sent" {
        return json(
            409,
            serde_json::json!({"error": format!("task is {}", task.status)}),
        );
    }
    task.status = new_status.to_string();
    let mut output = data.output;
    // Bound retained output so the in-memory task log cannot grow without
    // limit. 1 MiB is far above any normal command result.
    const MAX_STORED_OUTPUT: usize = 1024 * 1024;
    if output.len() > MAX_STORED_OUTPUT {
        output = output.chars().take(MAX_STORED_OUTPUT).collect();
    }
    task.result = Some(output);
    st.prune_tasks();
    let _ = log.send(format!("result for {} from {}", data.task_id, data.agent_id));
    json(200, serde_json::json!({"status": "ok"}))
}

fn handle_upload(body: &[u8], log: &Sender<String>) -> (u16, String) {
    #[derive(Deserialize)]
    struct Upload {
        filename: String,
        content: String,
    }

    let data: Upload = match serde_json::from_slice(body) {
        Ok(d) => d,
        Err(e) => return json(400, serde_json::json!({"error": format!("bad json: {e}")})),
    };

    // Strip any path component. This is the fix for the traversal bug in the
    // Electron implementation, which joined the raw filename.
    let Some(safe) = Path::new(&data.filename).file_name() else {
        return json(400, serde_json::json!({"error": "invalid filename"}));
    };
    let mut safe = safe.to_string_lossy().to_string();
    // A colon creates an NTFS alternate data stream on Windows, which makes the
    // file invisible to a normal directory listing. Reserved device names fail
    // the write outright. Normalise both.
    safe = safe.replace([':', '\\', '/', '\0'], "_");
    safe = safe.trim_matches('.').to_string();
    let stem = safe.split('.').next().unwrap_or("").to_ascii_uppercase();
    const RESERVED: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6",
        "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6",
        "LPT7", "LPT8", "LPT9",
    ];
    if RESERVED.contains(&stem.as_str()) {
        safe = format!("_{safe}");
    }
    if safe.is_empty() {
        return json(400, serde_json::json!({"error": "invalid filename"}));
    }

    let content = match base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        data.content.as_bytes(),
    ) {
        Ok(c) => c,
        Err(e) => return json(400, serde_json::json!({"error": format!("bad base64: {e}")})),
    };

    let dir = match crate::store::data_dir() {
        Ok(d) => d.join("uploads"),
        Err(e) => return json(500, serde_json::json!({"error": e.to_string()})),
    };
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return json(500, serde_json::json!({"error": e.to_string()}));
    }
    // Millisecond stamp plus a collision suffix, so two uploads of the same
    // name in the same second do not silently overwrite each other.
    let stamp = chrono::Utc::now().timestamp_millis();
    let mut path = dir.join(format!("{stamp}_{safe}"));
    let mut n = 1;
    while path.exists() {
        path = dir.join(format!("{stamp}_{n}_{safe}"));
        n += 1;
        if n > 1000 {
            return json(500, serde_json::json!({"error": "could not allocate upload name"}));
        }
    }
    if let Err(e) = std::fs::write(&path, &content) {
        return json(500, serde_json::json!({"error": e.to_string()}));
    }

    let saved = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or(safe);
    let _ = log.send(format!("upload {} ({} bytes)", saved, content.len()));
    json(200, serde_json::json!({"status": "ok", "saved": saved}))
}

fn handle_queue(body: &[u8], state: &Arc<Mutex<State>>) -> (u16, String) {
    #[derive(Deserialize)]
    struct Queue {
        #[serde(rename = "agentId")]
        agent_id: String,
        command: String,
    }

    let data: Queue = match serde_json::from_slice(body) {
        Ok(d) => d,
        Err(e) => return json(400, serde_json::json!({"error": format!("bad json: {e}")})),
    };

    let mut st = lock_state(state);
    if !st.agents.contains_key(&data.agent_id) {
        return json(404, serde_json::json!({"error": "agent not found"}));
    }
    let id = st.next_id();
    st.tasks.push(Task {
        id: id.clone(),
        agent_id: data.agent_id,
        command: data.command,
        status: "queued".to_string(),
        result: None,
    });
    st.prune_tasks();
    json(202, serde_json::json!({"status": "queued", "taskId": id}))
}

/// Blocking listener for the `redhawk c2` subcommand.
pub fn run_blocking(host: &str, port: u16, token: Option<String>) -> Result<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    let _server = C2Server::start(host, port, token.clone(), tx)?;

    println!("redhawk c2 on {host}:{port}");
    match &token {
        Some(_) => println!("token auth: required (X-RedHawk-Token)"),
        None => println!("token auth: DISABLED - pass --token to enable"),
    }
    println!("endpoints: POST /c2/checkin /c2/result /c2/upload, GET /api/status /api/agents /api/tasks, POST /api/task");
    println!("ctrl-c to stop");

    // The accept thread owns a sender clone, so this blocks until the process
    // is interrupted. Ctrl-C terminates the process and `_server` drops.
    for line in rx {
        println!("[c2] {line}");
    }
    Ok(())
}

/// Generate a 32-byte hex token (64 characters).
pub fn generate_token() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
