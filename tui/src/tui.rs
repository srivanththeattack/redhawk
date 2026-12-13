//! Console UI, msfconsole-style: one scrolling output pane, one prompt.
//!
//! Commands are parsed by [`crate::cli`], the same grammar the binary uses, so
//! the console and the shell accept identical flags. Only `c2` is handled here
//! because it owns in-process listener state.

use crate::{c2, cli, store};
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
        app.push_log(format!("redhawk {} - terminal red teaming suite", env!("CARGO_PKG_VERSION")));
        app.push_log("type `help` for the command reference; Tab completes".to_string());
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
        let first = self.input.split_whitespace().next().unwrap_or("");
        if self.input.contains(' ') || first.is_empty() {
            return;
        }
        let matches: Vec<&str> = cli::COMMANDS
            .iter()
            .copied()
            .filter(|c| c.starts_with(first))
            .collect();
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
        let tokens = match cli::split(line) {
            Ok(t) => t,
            Err(e) => {
                self.push_log(format!("{e}"));
                return;
            }
        };
        let (command, _) = cli::route(&tokens);
        match command {
            "quit" => {
                self.quit = true;
                return;
            }
            "clear" => {
                self.log.clear();
                return;
            }
            "help" => {
                self.push_log(cli::HELP.to_string());
                return;
            }
            "c2" => {
                self.c2_command(&tokens[1..]);
                return;
            }
            "tui" => {
                self.push_log("already in the console".to_string());
                return;
            }
            _ => {}
        }

        // Local lookups answer instantly; anything that touches the network
        // runs on a worker so keystrokes stay responsive.
        if matches!(command, "services" | "profiles" | "version") {
            match cli::dispatch(&tokens) {
                Ok(text) => self.push_log(text),
                Err(e) => self.push_log(format!("{e:#}")),
            }
            return;
        }
        if !self.begin_busy() {
            return;
        }
        let tx = self.tx.clone();
        let _done = JobDone(tx.clone());
        std::thread::spawn(move || match cli::dispatch(&tokens) {
            Ok(text) => {
                let _ = tx.send(Msg::Log(text));
            }
            Err(e) => {
                let _ = tx.send(Msg::Log(format!("{e:#}")));
            }
        });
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
                let command = args[2..].join(" ");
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
