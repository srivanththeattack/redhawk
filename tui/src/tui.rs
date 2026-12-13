//! Terminal UI. Single pane, no split views, no themes, no kill-chain bar.

use crate::{c2, exfil, nmap, payload, portscan, recon, services, store, webscan};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Text};
use ratatui::widgets::{Block, Borders, Paragraph, Tabs, Wrap};
use ratatui::Frame;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;

const TABS: &[&str] = &[
    "Recon", "Ports", "Scan", "Web", "Payload", "Exfil", "C2", "Help",
];
const MAX_LOG: usize = 5000;

enum Msg {
    Log(String),
    Done,
}

struct App {
    tab: usize,
    inputs: Vec<String>,
    input: String,
    editing: bool,
    log: Vec<String>,
    scroll: u16,
    busy: bool,
    profile: usize,
    c2: Option<c2::C2Server>,
    c2_rx: Option<Receiver<String>>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    quit: bool,
    quit_armed: bool,
}

impl App {
    fn new() -> Self {
        let (tx, rx) = channel();
        let mut app = Self {
            tab: 0,
            inputs: vec![String::new(); TABS.len()],
            input: String::new(),
            editing: false,
            log: Vec::new(),
            scroll: u16::MAX,
            busy: false,
            profile: 2,
            c2: None,
            c2_rx: None,
            tx,
            rx,
            quit: false,
            quit_armed: false,
        };
        app.push_log("redhawk - terminal red teaming suite".to_string());
        app.push_log("i: edit   tab: switch panel   enter: run   esc: leave input   q: quit".to_string());
        app.push_log("".to_string());
        app.push_log("Panels: Recon (target) | Ports (target [top]) | Scan (target) | Web (url [dirs=wordlist]) | Payload (kind lhost lport [out]) | Exfil (dir) | C2 (port, then command)".to_string());
        app.push_log(format!("data dir: {}", store::data_dir().map(|p| p.display().to_string()).unwrap_or_else(|_| "unavailable".into())));
        app
    }

    fn push_log(&mut self, line: String) {
        for l in line.lines() {
            self.log.push(l.to_string());
        }
        if line.is_empty() {
            self.log.push(String::new());
        }
        if self.log.len() > MAX_LOG {
            let cut = self.log.len() - MAX_LOG;
            self.log.drain(0..cut);
        }
        self.scroll = u16::MAX;
    }

    fn save_input(&mut self) {
        self.inputs[self.tab] = self.input.clone();
    }

    fn next_tab(&mut self, delta: isize) {
        self.save_input();
        let n = TABS.len() as isize;
        self.tab = (self.tab as isize + delta).rem_euclid(n) as usize;
        self.input = self.inputs[self.tab].clone();
        self.scroll = u16::MAX;
    }

    fn run_current(&mut self) {
        let input = self.input.trim().to_string();
        match self.tab {
            0 => self.run_recon(input),
            1 => self.run_ports(input),
            2 => self.run_scan(input),
            3 => self.run_web(input),
            4 => self.run_payload(input),
            5 => self.run_exfil(input),
            6 => self.c2_action(input),
            _ => self.push_log("help is static; no action".to_string()),
        }
    }

    fn run_ports(&mut self, input: String) {
        let mut parts = input.split_whitespace();
        let Some(target) = parts.next() else {
            self.push_log("ports: enter a target, optionally followed by the top-N count".to_string());
            return;
        };
        let top = parts.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(1000);
        if top == 0 || top > 65535 {
            self.push_log("ports: top-N must be 1-65535".to_string());
            return;
        }
        if self.busy {
            self.push_log("busy: wait for the current job".to_string());
            return;
        }
        self.busy = true;
        let target = target.to_string();
        self.push_log(format!("[ports] {target} top-{top} (native connect scan)"));
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let ports = services::top_ports(top, "tcp");
            let out = portscan::scan(&target, &ports, 256, Duration::from_millis(500));
            match out {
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
            let _ = tx.send(Msg::Done);
        });
    }

    fn run_web(&mut self, input: String) {
        let mut parts = input.split_whitespace();
        let Some(url) = parts.next() else {
            self.push_log("web: enter a url (http:// or https://), optional dirs=wordlist".to_string());
            return;
        };
        let wordlist = parts
            .find_map(|p| p.strip_prefix("dirs=").map(str::to_string));
        if self.busy {
            self.push_log("busy: wait for the current job".to_string());
            return;
        }
        self.busy = true;
        let url = url.to_string();
        self.push_log(format!(
            "[web] {url}{}",
            wordlist
                .as_deref()
                .map(|w| format!(" dirs={w}"))
                .unwrap_or_default()
        ));
        let tx = self.tx.clone();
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
                        &format!("{} findings / {} checks", report.findings.len(), report.checked),
                    );
                    let _ = tx.send(Msg::Log(webscan::format(&report)));
                }
                Err(e) => {
                    let _ = tx.send(Msg::Log(format!("web scan failed: {e:#}")));
                }
            }
            let _ = tx.send(Msg::Done);
        });
    }

    fn run_recon(&mut self, target: String) {
        if target.is_empty() {
            self.push_log("recon: enter a target (domain or IP)".to_string());
            return;
        }
        if self.busy {
            self.push_log("busy: wait for the current job".to_string());
            return;
        }
        self.busy = true;
        self.push_log(format!("[recon] {target}"));
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = recon::run_all(&target);
            let text = recon::format(&result);
            store::append_history("recon", &target, &format!("{} addresses, {} subdomains", result.addresses.len(), result.subdomains.len()));
            let _ = tx.send(Msg::Log(text));
            let _ = tx.send(Msg::Done);
        });
    }

    fn run_scan(&mut self, target: String) {
        if target.is_empty() {
            self.push_log("scan: enter a target (domain or IP)".to_string());
            return;
        }
        if self.busy {
            self.push_log("busy: wait for the current job".to_string());
            return;
        }
        let profile = nmap::profiles()[self.profile];
        self.busy = true;
        self.push_log(format!("[scan] {target} profile={}", profile.id));
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let out = nmap::run(&target, &profile)
                .and_then(|xml| nmap::parse_all(&xml))
                .map(|rs| {
                    let text = nmap::format_all(&rs);
                    let summary = rs
                        .iter()
                        .map(|r| r.summary.clone())
                        .collect::<Vec<_>>()
                        .join("; ");
                    store::append_history("scan", &target, &summary);
                    text
                });
            match out {
                Ok(text) => {
                    let _ = tx.send(Msg::Log(text));
                }
                Err(e) => {
                    let _ = tx.send(Msg::Log(format!("scan failed: {e:#}")));
                }
            }
            let _ = tx.send(Msg::Done);
        });
    }

    fn run_payload(&mut self, input: String) {
        let parts: Vec<&str> = input.split_whitespace().collect();
        if parts.len() < 3 {
            self.push_log("payload: kind lhost lport [outfile]".to_string());
            self.push_log(format!("kinds: {}", payload::KINDS.join(", ")));
            return;
        }
        let kind = parts[0];
        let lhost = parts[1];
        let Ok(lport) = parts[2].parse::<u16>() else {
            self.push_log("payload: lport must be a number".to_string());
            return;
        };

        match payload::generate(kind, lhost, lport) {
            Ok(text) => {
                self.push_log(format!("[payload] {kind} -> {lhost}:{lport}"));
                if let Some(out) = parts.get(3) {
                    match std::fs::write(out, &text) {
                        Ok(_) => self.push_log(format!("wrote {out}")),
                        Err(e) => self.push_log(format!("write failed: {e}")),
                    }
                } else {
                    self.push_log(text);
                }
                store::append_history("payload", lhost, kind);
            }
            Err(e) => self.push_log(format!("payload failed: {e:#}")),
        }
    }

    fn run_exfil(&mut self, dir: String) {
        if dir.is_empty() {
            self.push_log("exfil: enter a directory to package".to_string());
            return;
        }
        if self.busy {
            self.push_log("busy: wait for the current job".to_string());
            return;
        }
        self.busy = true;
        self.push_log(format!("[exfil] packaging {dir}"));
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            match exfil::package_dir(&dir, None) {
                Ok(path) => {
                    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                    store::append_history("exfil", &dir, &path.display().to_string());
                    let _ = tx.send(Msg::Log(format!(
                        "archive: {} ({} bytes, gzip + AES-256-GCM)",
                        path.display(),
                        size
                    )));
                }
                Err(e) => {
                    let _ = tx.send(Msg::Log(format!("exfil failed: {e:#}")));
                }
            }
            let _ = tx.send(Msg::Done);
        });
    }

    fn c2_action(&mut self, input: String) {
        if self.c2.is_none() {
            self.start_c2(&input);
            return;
        }
        if input.is_empty() {
            self.push_log("c2: enter a command to broadcast, or x to stop".to_string());
            return;
        }

        // "agent-prefix command" targets one agent; anything else broadcasts.
        if let Some((head, cmd)) = input.split_once(' ') {
            if !head.is_empty() && !cmd.trim().is_empty() {
                let target = self
                    .c2
                    .as_ref()
                    .and_then(|s| s.agents().into_iter().find(|a| a.id.starts_with(head)));
                if let Some(agent) = target {
                    let queued = self.c2.as_ref().and_then(|s| s.queue(&agent.id, cmd.trim()));
                    match queued {
                        Some(id) => self.push_log(format!("c2: queued {id} on {}", agent.id)),
                        None => self.push_log("c2: queue failed".to_string()),
                    }
                    return;
                }
            }
        }

        let sent = self.c2.as_ref().map(|s| s.broadcast(&input)).unwrap_or(0);
        self.push_log(format!("c2: queued on {sent} agent(s): {input}"));
    }

    fn start_c2(&mut self, spec: &str) {
        if self.c2.is_some() {
            self.push_log("c2: already running".to_string());
            return;
        }
        let spec = spec.trim();
        let (host, port) = if spec.is_empty() {
            ("127.0.0.1".to_string(), 8080u16)
        } else if let Some((h, p)) = spec.rsplit_once(':') {
            let host = if h.is_empty() {
                "127.0.0.1".to_string()
            } else {
                h.to_string()
            };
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
                self.push_log(format!("c2: listening on {host}:{port}"));
                self.push_log(format!("c2: token {token}"));
                self.push_log("c2: agents must send X-RedHawk-Token on every request".to_string());
                store::append_history("c2", &format!("{host}:{port}"), "listener started");
            }
            Err(e) => self.push_log(format!("c2 failed: {e:#}")),
        }
    }

    fn stop_c2(&mut self) {
        if let Some(mut server) = self.c2.take() {
            server.stop();
            self.push_log("c2: stopped".to_string());
        } else {
            self.push_log("c2: not running".to_string());
        }
        self.c2_rx = None;
    }

    fn poll(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Log(text) => self.push_log(text),
                Msg::Done => self.busy = false,
            }
        }
        if self.c2_rx.is_some() {
            let lines: Vec<String> = match &self.c2_rx {
                Some(rx) => std::iter::from_fn(|| rx.try_recv().ok()).collect(),
                None => Vec::new(),
            };
            for line in lines {
                self.push_log(format!("[c2] {line}"));
            }
        }
    }

    fn handle_key(&mut self, key: KeyEvent) {
        if key.kind != KeyEventKind::Press {
            return;
        }

        if self.editing {
            match key.code {
                KeyCode::Esc => self.editing = false,
                KeyCode::Enter => {
                    self.editing = false;
                    self.save_input();
                    self.run_current();
                }
                KeyCode::Backspace => {
                    self.input.pop();
                }
                KeyCode::Char(c) => self.input.push(c),
                _ => {}
            }
            return;
        }

        match key.code {
            KeyCode::Char('q') => {
                if self.busy && !self.quit_armed {
                    self.quit_armed = true;
                    self.push_log("busy: press q again to quit and abandon the running job".to_string());
                } else {
                    self.quit = true;
                }
            }
            KeyCode::Tab => self.next_tab(1),
            KeyCode::BackTab => self.next_tab(-1),
            KeyCode::Char('i') | KeyCode::Char('/') => self.editing = true,
            KeyCode::Char('s') if self.tab == 6 => {
                let spec = self.input.clone();
                self.start_c2(&spec);
            }
            KeyCode::Char('x') if self.tab == 6 => self.stop_c2(),
            KeyCode::Char('p') if self.tab == 2 => {
                self.profile = (self.profile + 1) % nmap::profiles().len();
            }
            KeyCode::Up => self.scroll = self.scroll.saturating_sub(1),
            KeyCode::Down => self.scroll = self.scroll.saturating_add(1),
            KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(12),
            KeyCode::PageDown => self.scroll = self.scroll.saturating_add(12),
            KeyCode::Char('c') => self.log.clear(),
            _ => {}
        }
    }

    fn body_text(&self) -> Text<'static> {
        if self.tab == 7 {
            return Text::from(
                HELP.lines()
                    .map(|l| Line::from(l.to_string()))
                    .collect::<Vec<_>>(),
            );
        }
        let mut lines: Vec<Line> = Vec::new();
        if self.tab == 6 {
            if let Some(server) = &self.c2 {
                let agents = server.agents();
                lines.push(Line::from("AGENTS"));
                if agents.is_empty() {
                    lines.push(Line::from("  (none checked in)"));
                }
                for a in &agents {
                    lines.push(Line::from(format!(
                        "  {}  {}@{}  {}  {}  last {}",
                        a.id, a.username, a.hostname, a.ip, a.status, a.last_checkin
                    )));
                }
                lines.push(Line::from(""));
                lines.push(Line::from("TASKS (newest first)"));
                let tasks = server.tasks(None, 10);
                if tasks.is_empty() {
                    lines.push(Line::from("  (none)"));
                }
                for t in &tasks {
                    lines.push(Line::from(format!(
                        "  {}  {}  [{}]  {}",
                        t.id, t.agent_id, t.status, t.command
                    )));
                    if let Some(result) = &t.result {
                        let flat = result.replace(['\r', '\n'], " ");
                        let mut shown: String = flat.chars().take(300).collect();
                        if flat.chars().count() > 300 {
                            shown.push_str(" ...");
                        }
                        lines.push(Line::from(format!("    -> {shown}")));
                    }
                }
                lines.push(Line::from(""));
            }
        }
        lines.extend(self.log.iter().map(|l| Line::from(l.clone())));
        Text::from(lines)
    }
}

const HELP: &str = "\
redhawk - terminal red teaming suite

NAVIGATION
  Tab / Shift+Tab   switch panel
  i or /            enter input mode
  Esc               leave input mode
  Enter             run the panel action
  q                 quit (outside input mode)
  Up/Down/PgUp/PgDn scroll output
  c                 clear output

PANELS
  Recon     target domain or IP. WHOIS, DNS, threaded subdomain sweep.
  Ports     target [top-N]. Native TCP connect scan over nmap's
            top-ports frequency table. Default 1000 ports.
  Scan      target domain or IP. p cycles the nmap profile.
            Profiles: quick, service, default, full, udp, vuln,
            discovery, stealth, os.
  Web       url [dirs=wordlist]. Nikto-style checks; with dirs= it
            brute-forces the wordlist instead.
  Payload   kind lhost lport [outfile]
            kinds: ps1, ps1-enc, python, bash, perl, csharp, shellcode,
            msf, msf-handler
  Exfil     directory. Bundles files to JSON, gzip, AES-256-GCM.
            Key: REDHAWK_EXFIL_KEY (64 hex chars) or the generated
            exfil.key in the data directory.
  C2        type a port or host:port and press s to start, x to stop.
            Enter a command to broadcast to every online agent, or
            agentid command to target one agent.
            Listener requires X-RedHawk-Token.

NON-INTERACTIVE
  redhawk scan <target> [--profile quick] [--json]
  redhawk portscan <target> [--top 1000] [--ports 22,80] [--json]
  redhawk services <port|name>
  redhawk web <url> [--dirs wordlist] [--json]
  redhawk recon <target> [--json]
  redhawk payload <kind> --lhost <ip> --lport <port> [--out file]
  redhawk msfvenom --lhost <ip> --lport <port> [--payload <name>]
  redhawk listener --lhost <ip> --lport <port> [--payload <name>]
  redhawk exfil <dir> [--out file] [--decrypt file]
  redhawk c2 [--host 127.0.0.1] [--port 8080] [--token <token>]
  redhawk profiles
";

fn ui(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    let chunks = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(5),
        Constraint::Length(1),
        Constraint::Length(3),
    ])
    .split(area);

    let tabs = Tabs::new(TABS.to_vec())
        .select(app.tab)
        .block(Block::default().borders(Borders::ALL).title(" redhawk "))
        .style(Style::default().fg(Color::Gray))
        .highlight_style(
            Style::default()
                .fg(Color::Red)
                .add_modifier(Modifier::BOLD),
        );
    frame.render_widget(tabs, chunks[0]);

    let body = app.body_text();
    let body_height = chunks[1].height.saturating_sub(2) as usize;
    let max_scroll = body.lines.len().saturating_sub(body_height).min(u16::MAX as usize) as u16;
    if app.scroll == u16::MAX {
        app.scroll = max_scroll;
    } else {
        app.scroll = app.scroll.min(max_scroll);
    }

    let title = if app.tab == 7 {
        " help ".to_string()
    } else {
        format!(" output - {} ", TABS[app.tab].to_lowercase())
    };
    let body = Paragraph::new(body)
        .block(Block::default().borders(Borders::ALL).title(title))
        .wrap(Wrap { trim: false })
        .scroll((app.scroll, 0));
    frame.render_widget(body, chunks[1]);

    let c2_status = match &app.c2 {
        Some(s) => format!(
            "c2:auth agents:{} online:{} queued:{}",
            s.agents().len(),
            s.agents().iter().filter(|a| a.status == "online").count(),
            s.task_count("queued")
        ),
        None => "c2:off".to_string(),
    };
    let status = format!(
        " {} | {} | profile: {} | {} | {} lines",
        if app.editing { "INPUT" } else { "NAV" },
        TABS[app.tab].to_lowercase(),
        nmap::profiles()[app.profile].id,
        c2_status,
        app.log.len()
    );
    let status_line = Paragraph::new(status).style(Style::default().fg(Color::DarkGray));
    frame.render_widget(status_line, chunks[2]);

    let input_title = if app.busy { " input (busy) " } else { " input " };
    let input = Paragraph::new(format!("> {}", app.input))
        .block(Block::default().borders(Borders::ALL).title(input_title))
        .style(Style::default().fg(Color::White));
    frame.render_widget(input, chunks[3]);

    if app.editing {
        let x = chunks[3].x + 1 + 2 + app.input.chars().count() as u16;
        let y = chunks[3].y + 1;
        let max_x = chunks[3].x + chunks[3].width.saturating_sub(2);
        frame.set_cursor_position((x.min(max_x), y));
    }
}

pub fn run() -> anyhow::Result<()> {
    let mut terminal = ratatui::init();
    let result = (|| -> anyhow::Result<()> {
        let mut app = App::new();
        while !app.quit {
            app.poll();
            terminal.draw(|frame| ui(frame, &mut app))?;
            if event::poll(Duration::from_millis(100))? {
                if let Event::Key(key) = event::read()? {
                    app.handle_key(key);
                }
            }
        }
        Ok(())
    })();
    ratatui::restore();
    result
}
