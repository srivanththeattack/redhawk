//! Interactive console: a plain msfconsole-style line REPL.
//!
//! No alternate screen, no raw mode. Each line is parsed by [`crate::cli`], the
//! same grammar the binary uses. Only `c2` is handled here because it owns
//! in-process listener state; everything else goes through `cli::dispatch`.

use crate::{c2, cli, store};
use std::io::{BufRead, Write};
use std::sync::mpsc::{channel, Receiver};

struct Console {
    c2: Option<c2::C2Server>,
}

pub fn run() -> anyhow::Result<()> {
    let mut con = Console { c2: None };
    print_out(&format!(
        "redhawk {} - type `help` for commands, `quit` to exit",
        env!("CARGO_PKG_VERSION")
    ));
    let stdin = std::io::stdin();
    let mut line = String::new();
    loop {
        print!("redhawk > ");
        let _ = std::io::stdout().flush();
        line.clear();
        if stdin.lock().read_line(&mut line)? == 0 {
            println!();
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !con.dispatch(trimmed) {
            break;
        }
    }
    if let Some(mut server) = con.c2.take() {
        server.stop();
    }
    Ok(())
}

fn print_out(text: &str) {
    if text.is_empty() {
        return;
    }
    let mut out = std::io::stdout().lock();
    let _ = if text.ends_with('\n') {
        out.write_all(text.as_bytes())
    } else {
        writeln!(out, "{text}")
    };
}

impl Console {
    /// Returns false when the console should exit.
    fn dispatch(&mut self, line: &str) -> bool {
        let tokens = match cli::split(line) {
            Ok(t) => t,
            Err(e) => {
                print_out(&format!("{e}"));
                return true;
            }
        };
        if tokens.first().map(String::as_str) == Some("phish") {
            match crate::run_phish(&tokens[1..]) {
                Ok(0) => {}
                Ok(code) => print_out(&format!("redhawk-phish exited with status {code}")),
                Err(e) => print_out(&format!("{e:#}")),
            }
            return true;
        }
        let (command, _) = cli::route(&tokens);
        match command {
            "quit" => return false,
            "clear" => {
                print!("\x1b[2J\x1b[H");
                let _ = std::io::stdout().flush();
                return true;
            }
            "help" => {
                print_out(cli::HELP);
                return true;
            }
            "c2" => {
                self.c2_command(&tokens[1..]);
                return true;
            }
            _ => {}
        }
        match cli::dispatch(&tokens) {
            Ok(text) => print_out(&text),
            Err(e) => print_out(&format!("{e:#}")),
        }
        true
    }

    fn c2_command(&mut self, tokens: &[String]) {
        let opts = match cli::parse("c2", tokens) {
            Ok(o) => o,
            Err(e) => {
                print_out(&format!("c2: {e}"));
                return;
            }
        };
        match opts.args.first().map(String::as_str) {
            None | Some("status") => match &self.c2 {
                Some(server) => {
                    let agents = server.agents();
                    print_out(&format!(
                        "c2 running: {} agents, {} online, {} queued",
                        agents.len(),
                        agents.iter().filter(|a| a.status == "online").count(),
                        server.task_count("queued")
                    ));
                }
                None => print_out("c2 stopped"),
            },
            Some("start") => self.start_c2(
                opts.lhost.as_deref(),
                opts.lport,
                opts.token.clone(),
                opts.args.get(1).map(String::as_str),
            ),
            Some("stop") => {
                if let Some(mut server) = self.c2.take() {
                    server.stop();
                    print_out("c2 stopped");
                } else {
                    print_out("c2 not running");
                }
            }
            Some("agents") => match &self.c2 {
                Some(server) => {
                    let agents = server.agents();
                    if agents.is_empty() {
                        print_out("no agents checked in");
                        return;
                    }
                    for a in agents {
                        print_out(&format!(
                            "{}  {}@{}  {}  {}  last {}",
                            a.id, a.username, a.hostname, a.ip, a.status, a.last_checkin
                        ));
                    }
                }
                None => print_out("c2 not running"),
            },
            Some("tasks") => match &self.c2 {
                Some(server) => {
                    let tasks = server.tasks(None, 20);
                    if tasks.is_empty() {
                        print_out("no tasks");
                        return;
                    }
                    for t in tasks {
                        print_out(&format!("{}  {}  [{}]  {}", t.id, t.agent_id, t.status, t.command));
                        if let Some(result) = t.result {
                            let flat = result.replace(['\r', '\n'], " ");
                            let count = flat.chars().count();
                            let mut shown: String = flat.chars().take(300).collect();
                            if count > 300 {
                                shown.push_str(" ...");
                            }
                            print_out(&format!("    -> {shown}"));
                        }
                    }
                }
                None => print_out("c2 not running"),
            },
            Some("run") => {
                if opts.args.len() < 3 {
                    print_out("usage: c2 run <agent|all> <command>");
                    return;
                }
                let target = &opts.args[1];
                let command = opts.args[2..].join(" ");
                let Some(server) = &self.c2 else {
                    print_out("c2 not running");
                    return;
                };
                if target == "all" {
                    let n = server.broadcast(&command);
                    print_out(&format!("queued on {n} agent(s)"));
                } else {
                    let matches: Vec<_> = server
                        .agents()
                        .into_iter()
                        .filter(|a| a.id.starts_with(target.as_str()))
                        .collect();
                    match matches.as_slice() {
                        [a] => match server.queue(&a.id, &command) {
                            Some(id) => print_out(&format!("queued {id} on {}", a.id)),
                            None => print_out("queue failed"),
                        },
                        [] => print_out(&format!("no agent matches {target}")),
                        many => print_out(&format!(
                            "ambiguous prefix {target}: {}",
                            many.iter().map(|a| a.id.as_str()).collect::<Vec<_>>().join(" ")
                        )),
                    }
                }
            }
            Some(other) => print_out(&format!(
                "c2: unknown subcommand {other} (start|stop|status|agents|tasks|run)"
            )),
        }
    }

    fn start_c2(
        &mut self,
        host: Option<&str>,
        port: Option<u16>,
        token: Option<String>,
        spec: Option<&str>,
    ) {
        if self.c2.is_some() {
            print_out("c2 already running");
            return;
        }
        let (spec_host, spec_port) = match spec {
            Some(spec) => match cli::split_hostport(spec) {
                Some(v) => v,
                None => {
                    print_out(&format!(
                        "c2: bad address {spec:?} (use PORT, HOST:PORT or [v6]:PORT)"
                    ));
                    return;
                }
            },
            None => ("127.0.0.1".to_string(), 8080),
        };
        let host = host.map(str::to_string).unwrap_or(spec_host);
        let port = port.unwrap_or(spec_port);
        if port == 0 {
            print_out("c2: port must be 1-65535");
            return;
        }
        let generated = token.is_none();
        let token = token.unwrap_or_else(c2::generate_token);
        let (ctx, crx) = channel::<String>();
        match c2::C2Server::start(&host, port, Some(token.clone()), ctx) {
            Ok(server) => {
                self.c2 = Some(server);
                spawn_log_printer(crx);
                print_out(&format!("c2 listening on {host}:{port}"));
                if generated {
                    print_out(&format!("token: {token}"));
                }
                print_out("agents must send X-RedHawk-Token on every request");
                store::append_history("c2", &format!("{host}:{port}"), "listener started");
            }
            Err(e) => print_out(&format!("c2 failed: {e:#}")),
        }
    }
}

/// Prints `[c2]` events from the listener thread until the server is stopped.
fn spawn_log_printer(rx: Receiver<String>) {
    std::thread::spawn(move || {
        for line in rx {
            print_out(&format!("[c2] {line}"));
        }
    });
}
