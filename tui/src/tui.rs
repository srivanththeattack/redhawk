//! Console UI, msfconsole-style: one scrolling output pane, one prompt.
//!
//! Every action is a typed command, so there is no input mode to get stuck in
//! and no panel state to keep in sync.

use crate::{c2, exfil, nmap, payload, portscan, recon, services, store, webscan};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Text};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui::Frame;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;

const MAX_LOG: usize = 5000;

enum Msg {
    Log(String),
    Done,
}

/// Clears the busy flag on drop so a panicking job cannot wedge the console.
struct JobDone(Sender<Msg>);

impl Drop for JobDone {
    fn drop(&mut self) {
        let _ = self.0.send(Msg::Done);
    }
}

struct App {
    log: Vec<String>,
    input: String,
    history: Vec<String>,
    hist_pos: usize,
    scroll_up: u16,
    busy: bool,
    c2: Option<c2::C2Server>,
    c2_rx: Option<Receiver<String>>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    quit: bool,
}

impl App {
    fn new() -> Self {
        let (tx, rx) = channel();
        let mut app = Self {
            log: Vec::new(),
            input: String::new(),
            history: Vec::new(),
            hist_pos: 0,
            scroll_up: 0,
            busy: false,
            c2: None,
            c2_rx: None,
            tx,
            rx,
            quit: false,
        };
        app.push_log("redhawk 0.3.0 - terminal red teaming suite".to_string());
        app.push_log("type `help` for commands; Tab completes; Ctrl-C quits".to_string());
        app.push_log(String::new());
        app
    }

    fn push_log(&mut self, text: String) {
        for line in text.lines() {
            self.log.push(line.to_string());
        }
        if text.is_empty() {
            self.log.push(String::new());
        }
        if self.log.len() > MAX_LOG {
            let cut = self.log.len() - MAX_LOG;
            self.log.drain(0..cut);
        }
    }

    fn poll(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Log(t) => self.push_log(t),
                Msg::Done => self.busy = false,
            }
        }
        if let Some(rx) = &self.c2_rx {
            let lines: Vec<String> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
            for line in lines {
                self.push_log(format!("[c2] {line}"));
            }
        }
    }

    fn handle_key(&mut self, key: KeyEvent) {
        if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
            return;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('c') | KeyCode::Char('d') => self.quit = true,
                KeyCode::Char('l') => self.log.clear(),
                _ => {}
            }
            return;
        }

        match key.code {
            KeyCode::Enter => self.submit(),
            KeyCode::Backspace => {
                self.input.pop();
            }
            KeyCode::Esc => {
                self.input.clear();
                self.hist_pos = self.history.len();
            }
            KeyCode::Tab => self.complete(),
            KeyCode::Up => self.history_prev(),
            KeyCode::Down => self.history_next(),
            KeyCode::PageUp => self.scroll_up = self.scroll_up.saturating_add(12),
            KeyCode::PageDown => self.scroll_up = self.scroll_up.saturating_sub(12),
            KeyCode::Char(c) => {
                self.input.push(c);
                self.hist_pos = self.history.len();
            }
            _ => {}
        }
    }

    fn complete(&mut self) {
        const COMMANDS: &[&str] = &[
            "help", "?", "scan", "ports", "recon", "web", "payload", "msfvenom", "listener",
            "exfil", "decrypt", "services", "profiles", "c2", "clear", "quit", "exit",
        ];
        let first = self.input.split_whitespace().next().unwrap_or("");
        if self.input.contains(' ') || first.is_empty() {
            return;
        }
        let matches: Vec<&str> = COMMANDS.iter().copied().filter(|c| c.starts_with(first)).collect();
        match matches.as_slice() {
            [one] => self.input = format!("{one} "),
            [] => {}
            many => self.push_log(format!("matches: {}", many.join(" "))),
        }
    }

    fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        self.hist_pos = self.hist_pos.saturating_sub(1);
        self.input = self.history[self.hist_pos].clone();
    }

    fn history_next(&mut self) {
        if self.hist_pos + 1 >= self.history.len() {
            self.hist_pos = self.history.len();
            self.input.clear();
            return;
        }
        self.hist_pos += 1;
        self.input = self.history[self.hist_pos].clone();
    }

    fn submit(&mut self) {
        let line = self.input.trim().to_string();
        self.input.clear();
        if line.is_empty() {
            self.hist_pos = self.history.len();
            return;
        }
        if self.history.last() != Some(&line) {
            self.history.push(line.clone());
        }
        self.hist_pos = self.history.len();
        self.scroll_up = 0;
        self.push_log(format!("redhawk > {line}"));
        self.dispatch(&line);
    }

    fn dispatch(&mut self, line: &str) {
        let mut parts = line.split_whitespace();
        let Some(cmd) = parts.next() else { return };
        let rest: Vec<String> = parts.map(str::to_string).collect();

        match cmd {
            "help" | "?" => self.push_log(HELP.to_string()),
            "clear" => self.log.clear(),
            "quit" | "exit" => self.quit = true,
            "profiles" => {
                let mut out = String::new();
                for p in nmap::profiles() {
                    out.push_str(&format!("{:<12} {:<38} {}\n", p.id, p.args, p.description));
                }
                self.push_log(out.trim_end().to_string());
            }
            "services" => {
                let query = rest.join(" ");
                if query.is_empty() {
                    self.push_log("usage: services <port|name>".to_string());
                    return;
                }
                self.push_log(services::format(&services::lookup(&query)).trim_end().to_string());
            }
            "recon" => {
                let Some(target) = rest.first().cloned() else {
                    self.push_log("usage: recon <domain|ip>".to_string());
                    return;
                };
                if !self.begin_busy() {
                    return;
                }
                let tx = self.tx.clone();
                let _done = JobDone(tx.clone());
                std::thread::spawn(move || {
                    let result = recon::run_all(&target);
                    store::append_history(
                        "recon",
                        &target,
                        &format!(
                            "{} addresses, {} subdomains",
                            result.addresses.len(),
                            result.subdomains.len()
                        ),
                    );
                    let _ = tx.send(Msg::Log(recon::format(&result)));
                });
            }
            "ports" => {
                let Some(target) = rest.first().cloned() else {
                    self.push_log("usage: ports <target> [top-N]".to_string());
                    return;
                };
                let top = match rest.get(1) {
                    None => 1000,
                    Some(s) => match s.parse::<usize>() {
                        Ok(n) => n,
                        Err(_) => {
                            self.push_log("ports: top-N must be a number".to_string());
                            return;
                        }
                    },
                };
                if top == 0 || top > 65535 {
                    self.push_log("ports: top-N must be 1-65535".to_string());
                    return;
                }
                if !self.begin_busy() {
                    return;
                }
                self.push_log(format!("[ports] {target} top-{top}"));
                let tx = self.tx.clone();
                let _done = JobDone(tx.clone());
                std::thread::spawn(move || {
                    let list = services::top_ports(top, "tcp");
                    match portscan::scan(&target, &list, 256, Duration::from_millis(500)) {
                        Ok(report) => {
                            store::append_history(
                                "portscan",
                                &target,
                                &format!("{} open / {} scanned", report.open.len(), report.scanned),
                            );
                            let _ = tx.send(Msg::Log(portscan::format(&report)));
                        }
                        Err(e) => {
                            let _ = tx.send(Msg::Log(format!("port scan failed: {e:#}")));
                        }
                    }
                });
            }
            "scan" => {
                let Some(target) = rest.first().cloned() else {
                    self.push_log("usage: scan <target> [profile]".to_string());
                    return;
                };
                let id = rest.get(1).map(String::as_str).unwrap_or("quick");
                let Some(profile) = nmap::profile(id) else {
                    self.push_log(format!("unknown profile: {id} (try `profiles`)"));
                    return;
                };
                if !self.begin_busy() {
                    return;
                }
                self.push_log(format!("[scan] {target} profile={}", profile.id));
                let tx = self.tx.clone();
                let _done = JobDone(tx.clone());
                std::thread::spawn(move || {
                    let out = nmap::run(&target, &profile).and_then(|xml| nmap::parse_all(&xml));
                    match out {
                        Ok(results) => {
                            let summary = results
                                .iter()
                                .map(|r| r.summary.clone())
                                .collect::<Vec<_>>()
                                .join("; ");
                            store::append_history("scan", &target, &summary);
                            let _ = tx.send(Msg::Log(nmap::format_all(&results)));
                        }
                        Err(e) => {
                            let _ = tx.send(Msg::Log(format!("scan failed: {e:#}")));
                        }
                    }
                });
            }
            "web" => {
                let Some(url) = rest.first().cloned() else {
                    self.push_log("usage: web <url> [dirs=wordlist]".to_string());
                    return;
                };
                let wordlist = match rest.iter().find_map(|p| p.strip_prefix("dirs=").map(str::to_string)) {
                    Some(w) if w.is_empty() => {
                        self.push_log("web: dirs= needs a wordlist path".to_string());
                        return;
                    }
                    other => other,
                };
                if !self.begin_busy() {
                    return;
                }
                self.push_log(format!("[web] {url}"));
                let tx = self.tx.clone();
                let _done = JobDone(tx.clone());
                std::thread::spawn(move || {
                    let out = match wordlist {
                        Some(w) => webscan::brute(&url, &w, 16),
                        None => webscan::check(&url),
                    };
                    match out {
                        Ok(report) => {
                            store::append_history(
                                "web",
                                &url,
                                &format!(
                                    "{} findings / {} checks",
                                    report.findings.len(),
                                    report.checked
                                ),
                            );
                            let _ = tx.send(Msg::Log(webscan::format(&report)));
                        }
                        Err(e) => {
                            let _ = tx.send(Msg::Log(format!("web scan failed: {e:#}")));
                        }
                    }
                });
            }
            "payload" => {
                if rest.len() < 3 {
                    self.push_log(format!(
                        "usage: payload <kind> <lhost> <lport> [out]\nkinds: {}",
                        payload::KINDS.join(", ")
                    ));
                    return;
                }
                let Ok(port) = rest[2].parse::<u16>() else {
                    self.push_log("payload: lport must be a number".to_string());
                    return;
                };
                if rest[0] == "shellcode" {
                    // msfvenom (via wsl on Windows) blocks for an unbounded
                    // time; run it off the UI thread or Ctrl-C dies with it.
                    if !self.begin_busy() {
                        return;
                    }
                    let kind = rest[0].clone();
                    let lhost = rest[1].clone();
                    let tx = self.tx.clone();
                    let _done = JobDone(tx.clone());
                    self.push_log(format!("[payload] {kind} {lhost}:{port}"));
                    std::thread::spawn(move || {
                        match payload::generate(&kind, &lhost, port) {
                            Ok(text) => {
                                let _ = tx.send(Msg::Log(text));
                            }
                            Err(e) => {
                                let _ = tx.send(Msg::Log(format!("payload failed: {e:#}")));
                            }
                        }
                    });
                    return;
                }
                match payload::generate(&rest[0], &rest[1], port) {
                    Ok(text) => {
                        store::append_history("payload", &rest[1], &rest[0]);
                        match rest.get(3) {
                            Some(out) => match std::fs::write(out, &text) {
                                Ok(_) => self.push_log(format!("wrote {out}")),
                                Err(e) => self.push_log(format!("write failed: {e}")),
                            },
                            None => self.push_log(text),
                        }
                    }
                    Err(e) => self.push_log(format!("payload failed: {e:#}")),
                }
            }
            "msfvenom" => {
                if rest.len() < 2 {
                    self.push_log(
                        "usage: msfvenom <lhost> <lport> [payload] [format] [out]".to_string(),
                    );
                    return;
                }
                let Ok(port) = rest[1].parse::<u16>() else {
                    self.push_log("msfvenom: lport must be a number".to_string());
                    return;
                };
                let name = rest.get(2).map(String::as_str).unwrap_or(payload::DEFAULT_MSF_PAYLOAD);
                let format = rest.get(3).map(String::as_str).unwrap_or("exe");
                let out = rest.get(4).map(String::as_str).unwrap_or("payload.exe");
                match payload::msfvenom_command(name, &rest[0], port, format, out) {
                    Ok(cmd) => self.push_log(cmd),
                    Err(e) => self.push_log(format!("msfvenom: {e:#}")),
                }
            }
            "listener" => {
                if rest.len() < 2 {
                    self.push_log("usage: listener <lhost> <lport> [payload]".to_string());
                    return;
                }
                let Ok(port) = rest[1].parse::<u16>() else {
                    self.push_log("listener: lport must be a number".to_string());
                    return;
                };
                let name = rest.get(2).map(String::as_str).unwrap_or(payload::DEFAULT_MSF_PAYLOAD);
                match payload::msf_handler(name, &rest[0], port) {
                    Ok(script) => self.push_log(script),
                    Err(e) => self.push_log(format!("listener: {e:#}")),
                }
            }
            "exfil" => {
                let Some(dir) = rest.first().cloned() else {
                    self.push_log("usage: exfil <dir> [out]".to_string());
                    return;
                };
                if !self.begin_busy() {
                    return;
                }
                let out = rest.get(1).cloned();
                let tx = self.tx.clone();
                let _done = JobDone(tx.clone());
                std::thread::spawn(move || {
                    match exfil::package_dir(&dir, out.as_deref()) {
                        Ok(path) => {
                            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                            store::append_history("exfil", &dir, &path.display().to_string());
                            let _ = tx.send(Msg::Log(format!(
                                "archive: {} ({} bytes)",
                                path.display(),
                                size
                            )));
                        }
                        Err(e) => {
                            let _ = tx.send(Msg::Log(format!("exfil failed: {e:#}")));
                        }
                    }
                });
            }
            "decrypt" => {
                let Some(path) = rest.first().cloned() else {
                    self.push_log("usage: decrypt <archive> [out]".to_string());
                    return;
                };
                match exfil::decrypt(&path, rest.get(1).map(String::as_str)) {
                    Ok(out) => self.push_log(format!("wrote {}", out.display())),
                    Err(e) => self.push_log(format!("decrypt failed: {e:#}")),
                }
            }
            "c2" => self.c2_command(&rest),
            other => self.push_log(format!("unknown command: {other} (try `help`)")),
        }
    }

    fn begin_busy(&mut self) -> bool {
        if self.busy {
            self.push_log("busy: wait for the current job".to_string());
            return false;
        }
        self.busy = true;
        true
    }

    fn c2_command(&mut self, args: &[String]) {
        match args.first().map(String::as_str) {
            None | Some("status") => match &self.c2 {
                Some(server) => {
                    let agents = server.agents();
                    self.push_log(format!(
                        "c2 running: {} agents, {} online, {} queued",
                        agents.len(),
                        agents.iter().filter(|a| a.status == "online").count(),
                        server.task_count("queued")
                    ));
                }
                None => self.push_log("c2 stopped".to_string()),
            },
            Some("start") => self.start_c2(args.get(1).map(String::as_str).unwrap_or("")),
            Some("stop") => {
                if let Some(mut server) = self.c2.take() {
                    server.stop();
                    self.push_log("c2 stopped".to_string());
                } else {
                    self.push_log("c2 not running".to_string());
                }
                self.c2_rx = None;
            }
            Some("agents") => match &self.c2 {
                Some(server) => {
                    let agents = server.agents();
                    if agents.is_empty() {
                        self.push_log("no agents checked in".to_string());
                        return;
                    }
                    for a in agents {
                        self.push_log(format!(
                            "{}  {}@{}  {}  {}  last {}",
                            a.id, a.username, a.hostname, a.ip, a.status, a.last_checkin
                        ));
                    }
                }
                None => self.push_log("c2 not running".to_string()),
            },
            Some("tasks") => match &self.c2 {
                Some(server) => {
                    let tasks = server.tasks(None, 20);
                    if tasks.is_empty() {
                        self.push_log("no tasks".to_string());
                        return;
                    }
                    for t in tasks {
                        self.push_log(format!("{}  {}  [{}]  {}", t.id, t.agent_id, t.status, t.command));
                        if let Some(result) = t.result {
                            let flat = result.replace(['\r', '\n'], " ");
                            let count = flat.chars().count();
                            let mut shown: String = flat.chars().take(300).collect();
                            if count > 300 {
                                shown.push_str(" ...");
                            }
                            self.push_log(format!("    -> {shown}"));
                        }
                    }
                }
                None => self.push_log("c2 not running".to_string()),
            },
            Some("run") => {
                if args.len() < 3 {
                    self.push_log("usage: c2 run <agent|all> <command>".to_string());
                    return;
                }
                let target = &args[1];
                let command = strip_quotes(&args[2..].join(" "));
                let Some(server) = &self.c2 else {
                    self.push_log("c2 not running".to_string());
                    return;
                };
                if target == "all" {
                    let n = server.broadcast(&command);
                    self.push_log(format!("queued on {n} agent(s)"));
                } else {
                    let matches: Vec<_> = server
                        .agents()
                        .into_iter()
                        .filter(|a| a.id.starts_with(target.as_str()))
                        .collect();
                    match matches.as_slice() {
                        [a] => match server.queue(&a.id, &command) {
                            Some(id) => self.push_log(format!("queued {id} on {}", a.id)),
                            None => self.push_log("queue failed".to_string()),
                        },
                        [] => self.push_log(format!("no agent matches {target}")),
                        many => self.push_log(format!(
                            "ambiguous prefix {target}: {}",
                            many.iter().map(|a| a.id.as_str()).collect::<Vec<_>>().join(" ")
                        )),
                    }
                }
            }
            Some(other) => self.push_log(format!(
                "c2: unknown subcommand {other} (start|stop|status|agents|tasks|run)"
            )),
        }
    }

    fn start_c2(&mut self, spec: &str) {
        if self.c2.is_some() {
            self.push_log("c2 already running".to_string());
            return;
        }
        let spec = spec.trim();
        let (host, port) = if spec.is_empty() {
            ("127.0.0.1".to_string(), 8080u16)
        } else if let Some((h, p)) = spec.rsplit_once(':') {
            let host = if h.is_empty() { "127.0.0.1".to_string() } else { h.to_string() };
            let Ok(port) = p.parse::<u16>() else {
                self.push_log(format!("c2: invalid port in {spec:?}"));
                return;
            };
            (host, port)
        } else {
            let Ok(port) = spec.parse::<u16>() else {
                self.push_log(format!("c2: invalid port {spec:?} (use PORT or HOST:PORT)"));
                return;
            };
            ("127.0.0.1".to_string(), port)
        };
        let host = host.trim_start_matches('[').trim_end_matches(']').to_string();
        if port == 0 {
            self.push_log("c2: port must be 1-65535".to_string());
            return;
        }
        let token = c2::generate_token();
        let (ctx, crx) = channel::<String>();
        match c2::C2Server::start(&host, port, Some(token.clone()), ctx) {
            Ok(server) => {
                self.c2 = Some(server);
                self.c2_rx = Some(crx);
                self.push_log(format!("c2 listening on {host}:{port}"));
                self.push_log(format!("token: {token}"));
                self.push_log("agents must send X-RedHawk-Token on every request".to_string());
                store::append_history("c2", &format!("{host}:{port}"), "listener started");
            }
            Err(e) => self.push_log(format!("c2 failed: {e:#}")),
        }
    }
}

/// Drop one matching pair of surrounding quotes from a command line.
fn strip_quotes(s: &str) -> String {
    let t = s.trim();
    for q in ['"', '\''] {
        if t.len() >= 2 && t.starts_with(q) && t.ends_with(q) {
            return t[1..t.len() - 1].to_string();
        }
    }
    t.to_string()
}

const HELP: &str = "\
COMMANDS
  recon <target>                    whois, DNS, subdomain sweep
  ports <target> [top-N]            native connect scan, default 1000
  scan <target> [profile]           nmap scan, default `quick`
  profiles                          list nmap profiles
  web <url> [dirs=wordlist]         nikto-style checks or dir brute-force
  payload <kind> <lhost> <lport> [out]
  msfvenom <lhost> <lport> [payload] [format] [out]
  listener <lhost> <lport> [payload]
  exfil <dir> [out]                 gzip + AES-256-GCM bundle
  decrypt <archive> [out]           restore a bundle
  services <port|name>              nmap-services lookup
  c2 start [host:port] | stop | status | agents | tasks
  c2 run <agent|all> <command>
  clear                             clear output
  quit                              exit

KEYS
  Enter run   Tab complete   Up/Down history   PgUp/PgDn scroll
  Ctrl-C quit   Ctrl-L clear   Esc clear line";

fn ui(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    let chunks = Layout::vertical([
        Constraint::Min(3),
        Constraint::Length(3),
        Constraint::Length(1),
    ])
    .split(area);

    let body_height = chunks[0].height.saturating_sub(2) as usize;
    let body = Text::from(
        app.log
            .iter()
            .map(|l| Line::from(l.as_str()))
            .collect::<Vec<_>>(),
    );
    let output = Paragraph::new(body)
        .block(Block::default().borders(Borders::ALL).title(" output "))
        .wrap(Wrap { trim: false });
    // Paragraph scrolls wrapped rows, so the scroll limit must be the wrapped
    // height, not the number of log strings.
    let total = output.line_count(chunks[0].width);
    let max_scroll = total.saturating_sub(body_height).min(u16::MAX as usize) as u16;
    let offset = max_scroll.saturating_sub(app.scroll_up.min(max_scroll));
    let output = output.scroll((offset, 0));
    frame.render_widget(output, chunks[0]);

    let prompt = Paragraph::new(format!("redhawk > {}", app.input))
        .block(Block::default().borders(Borders::ALL).title(" command "))
        .style(Style::default().fg(Color::White));
    frame.render_widget(prompt, chunks[1]);

    let c2_status = match &app.c2 {
        Some(s) => format!("c2:on {} agents", s.agents().len()),
        None => "c2:off".to_string(),
    };
    let status = if app.busy { "busy" } else { "idle" };
    let line = Paragraph::new(format!(" {status} | {c2_status} | {} lines", app.log.len()))
        .style(Style::default().fg(Color::DarkGray));
    frame.render_widget(line, chunks[2]);

    let x = chunks[1].x + 1 + 10 + app.input.chars().count() as u16;
    let y = chunks[1].y + 1;
    let max_x = chunks[1].x + chunks[1].width.saturating_sub(2);
    frame.set_cursor_position((x.min(max_x), y));
}

pub fn run() -> anyhow::Result<()> {
    let mut terminal = ratatui::init();
    let result = (|| -> anyhow::Result<()> {
        let mut app = App::new();
        while !app.quit {
            app.poll();
            terminal.draw(|frame| ui(frame, &mut app))?;
            if event::poll(Duration::from_millis(100))? {
                match event::read()? {
                    Event::Key(key) => app.handle_key(key),
                    Event::Paste(text) => app.input.push_str(&text),
                    _ => {}
                }
            }
        }
        Ok(())
    })();
    ratatui::restore();
    result
}
