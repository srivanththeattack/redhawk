//! One nmap-style command grammar, shared by the binary and the console.
//!
//! `redhawk <command> [options] <target...>` with nmap's option spelling:
//! single-dash switches (`-sV`, `-Pn`), values glued or separate
//! (`-p22,80`, `-p 22,80`, `-p-`, `-T4`). Every option also has a `--long`
//! alias. A bare target defaults to the native port scan; any nmap engine
//! switch switches the default to the nmap-backed scan.

use crate::{c2, exfil, nmap, payload, portscan, recon, services, store, webscan};
use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use std::time::Duration;

pub const COMMANDS: &[&str] = &[
    "ports", "scan", "recon", "web", "payload", "msfvenom", "listener", "exfil", "services",
    "profiles", "c2", "help", "version", "clear", "quit",
];

/// Options accepted alongside any command.
#[derive(Debug, Default)]
pub struct Opts {
    pub json: bool,
    pub decrypt: bool,
    pub output: Option<String>,
    pub ports: Option<String>,
    pub top: Option<usize>,
    pub timing: Option<u8>,
    pub threads: Option<usize>,
    pub timeout_ms: Option<u64>,
    pub nmap_args: Vec<String>,
    pub profile: Option<String>,
    pub dirs: Option<String>,
    pub lhost: Option<String>,
    pub lport: Option<u16>,
    pub payload: Option<String>,
    pub format: Option<String>,
    pub token: Option<String>,
    pub obfuscate: Option<String>,
    /// Positional arguments: targets, or the trailing fields of `payload`.
    pub args: Vec<String>,
}

/// Value-less switches passed straight to nmap. `-sT` and `-Pn` also work on
/// the native scanner, where they are no-ops (it is always a connect scan).
const NMAP_SWITCHES: &[(&str, &str)] = &[
    ("sT", "-sT"),
    ("sS", "-sS"),
    ("sV", "-sV"),
    ("sU", "-sU"),
    ("sC", "-sC"),
    ("A", "-A"),
    ("O", "-O"),
    ("Pn", "-Pn"),
    ("sn", "-sn"),
    ("n", "-n"),
    ("f", "-f"),
];

/// Timing templates: thread count and connect timeout.
fn threads_for(t: Option<u8>) -> usize {
    match t.unwrap_or(4) {
        0 => 8,
        1 => 16,
        2 => 48,
        3 => 128,
        5 => 512,
        _ => 256,
    }
}

fn timeout_ms_for(t: Option<u8>) -> u64 {
    match t.unwrap_or(4) {
        0 => 3000,
        1 => 2000,
        2 => 1000,
        5 => 200,
        _ => 500,
    }
}

pub fn canonical(name: &str) -> &str {
    match name {
        "portscan" | "ps" | "sT" => "ports",
        "nmap" => "scan",
        "whois" => "recon",
        "nikto" => "web",
        "shell" => "payload",
        "handler" => "listener",
        "svc" => "services",
        "exit" | "q" => "quit",
        "?" => "help",
        other => other,
    }
}

/// Split `redhawk <command> ...` into a canonical command and its arguments.
/// An explicit command word wins; otherwise a bare target defaults to the
/// native `ports` scanner, and any nmap engine switch makes it `scan`.
pub fn route(tokens: &[String]) -> (&'static str, &[String]) {
    let Some(first) = tokens.first() else {
        return ("tui", &[]);
    };
    if !first.starts_with('-') {
        let cmd = canonical(first);
        if let Some(fixed) = fixed_command(cmd) {
            return (fixed, &tokens[1..]);
        }
    }
    if engine(tokens) {
        ("scan", tokens)
    } else {
        ("ports", tokens)
    }
}

fn fixed_command(name: &str) -> Option<&'static str> {
    Some(match name {
        "ports" => "ports",
        "scan" => "scan",
        "recon" => "recon",
        "web" => "web",
        "payload" => "payload",
        "msfvenom" => "msfvenom",
        "listener" => "listener",
        "exfil" => "exfil",
        "services" => "services",
        "profiles" => "profiles",
        "c2" => "c2",
        "help" => "help",
        "version" => "version",
        "clear" => "clear",
        "quit" => "quit",
        "tui" | "interactive" => "tui",
        _ => return None,
    })
}

/// True when the line asks for something only nmap can do. `-sT` and `-Pn`
/// describe what the native connect scanner already does, so they do not
/// promote the line to the nmap engine.
fn engine(tokens: &[String]) -> bool {
    tokens.iter().any(|arg| {
        let flag = arg.trim_start_matches('-');
        let flag = flag.split('=').next().unwrap_or(flag);
        flag == "script"
            || NMAP_SWITCHES
                .iter()
                .any(|(k, _)| *k == flag && *k != "sT" && *k != "Pn")
    })
}

pub fn parse(command: &str, tokens: &[String]) -> Result<Opts> {
    // `-p` is nmap's port spec everywhere except the Metasploit helpers,
    // where it keeps msfvenom's meaning: payload name.
    let payload_p = matches!(command, "payload" | "msfvenom" | "listener");
    let mut o = Opts::default();
    let mut literal = false;
    let mut i = 0;

    while i < tokens.len() {
        let token = tokens[i].clone();
        i += 1;

        if literal || token == "-" || !token.starts_with('-') {
            o.args.push(token);
            continue;
        }
        if token == "--" {
            literal = true;
            continue;
        }

        if let Some(long) = token.strip_prefix("--") {
            let (name, inline) = match long.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (long, None),
            };
            let mut value = |what: &str| -> Result<String> {
                if let Some(v) = inline.clone() {
                    return Ok(v);
                }
                if i < tokens.len() {
                    let v = tokens[i].clone();
                    i += 1;
                    Ok(v)
                } else {
                    bail!("--{what} needs a value")
                }
            };
            match name {
                "json" => o.json = true,
                "decrypt" => o.decrypt = true,
                "ports" => o.ports = Some(value("ports")?),
                "top" | "top-ports" => o.top = Some(value("top")?.parse().context("--top")?),
                "timing" => o.timing = Some(value("timing")?.parse().context("--timing")?),
                "threads" => o.threads = Some(value("threads")?.parse().context("--threads")?),
                "timeout" => o.timeout_ms = Some(value("timeout")?.parse().context("--timeout")?),
                "output" => o.output = Some(value("output")?),
                "dirs" => o.dirs = Some(value("dirs")?),
                "lhost" | "host" => o.lhost = Some(value("lhost")?),
                "lport" | "port" => o.lport = Some(value("lport")?.parse().context("--lport")?),
                "payload" => o.payload = Some(value("payload")?),
                "format" => o.format = Some(value("format")?),
                "token" => o.token = Some(value("token")?),
                "obfuscate" => o.obfuscate = Some(value("obfuscate")?),
                "profile" => o.profile = Some(value("profile")?),
                "script" => {
                    o.nmap_args.push("--script".to_string());
                    o.nmap_args.push(value("script")?);
                }
                "args" => o
                    .nmap_args
                    .extend(value("args")?.split_whitespace().map(str::to_string)),
                "no-ping" => o.nmap_args.push("-Pn".to_string()),
                "syn" | "connect" | "service" | "udp" | "scripts" | "aggressive" | "os"
                | "discovery" | "fragment" | "no-dns" => {
                    let short = match name {
                        "syn" => "sS",
                        "connect" => "sT",
                        "service" => "sV",
                        "udp" => "sU",
                        "scripts" => "sC",
                        "aggressive" => "A",
                        "os" => "O",
                        "discovery" => "sn",
                        "fragment" => "f",
                        _ => "n",
                    };
                    o.nmap_args.push(format!("-{short}"));
                }
                other => bail!("unknown option --{other}"),
            }
            continue;
        }

        let body = &token[1..];
        if let Some((_, flag)) = NMAP_SWITCHES.iter().find(|(k, _)| *k == body) {
            o.nmap_args.push((*flag).to_string());
            continue;
        }
        if body.chars().all(|c| c == 'j' || c == 'd') {
            for c in body.chars() {
                if c == 'j' {
                    o.json = true;
                } else {
                    o.decrypt = true;
                }
            }
            continue;
        }

        let mut chars = body.chars();
        let key = chars.next().ok_or_else(|| anyhow!("empty option"))?;
        let glued: String = chars.collect();
        let mut value = |what: char| -> Result<String> {
            if !glued.is_empty() {
                return Ok(glued.clone());
            }
            if i < tokens.len() {
                let v = tokens[i].clone();
                i += 1;
                Ok(v)
            } else {
                bail!("-{what} needs a value")
            }
        };
        match key {
            'p' => {
                let v = value('p')?;
                if payload_p {
                    o.payload = Some(v);
                } else {
                    o.ports = Some(v);
                }
            }
            'P' => o.lport = Some(value('P')?.parse().context("-P lport")?),
            'l' => o.lhost = Some(value('l')?),
            'T' => {
                let timing: u8 = value('T')?.parse().context("-T timing")?;
                if timing > 5 {
                    bail!("-T must be 0-5");
                }
                o.timing = Some(timing);
            }
            't' => o.threads = Some(value('t')?.parse().context("-t threads")?),
            'w' => o.timeout_ms = Some(value('w')?.parse().context("-w timeout")?),
            'o' => o.output = Some(value('o')?),
            'r' => o.dirs = Some(value('r')?),
            'F' => o.format = Some(value('F')?),
            'k' => o.token = Some(value('k')?),
            'j' => o.json = true,
            'd' => o.decrypt = true,
            other => bail!("unknown option -{other}"),
        }
    }

    Ok(o)
}

pub fn dispatch(tokens: &[String]) -> Result<String> {
    let (command, rest) = route(tokens);
    let mut opts = parse(command, rest)?;

    match command {
        "help" => Ok(HELP.to_string()),
        "version" => Ok(format!("redhawk {}", env!("CARGO_PKG_VERSION"))),
        "profiles" => {
            let mut out = String::new();
            for p in nmap::profiles() {
                out.push_str(&format!("{:<12} {:<36} {}\n", p.id, p.args, p.description));
            }
            Ok(out.trim_end().to_string())
        }
        "services" => {
            let query = if !opts.args.is_empty() {
                opts.args.join(" ")
            } else {
                opts.ports.clone().unwrap_or_default()
            };
            if query.trim().is_empty() {
                bail!("usage: redhawk services <port|name>");
            }
            Ok(services::format(&services::lookup(&query)).trim_end().to_string())
        }
        "ports" => ports(&opts),
        "scan" => scan(&opts),
        "recon" => recon(&opts),
        "web" => web(&opts),
        "payload" => payload_cmd(&mut opts),
        "msfvenom" => msfvenom(&mut opts),
        "listener" => listener(&mut opts),
        "exfil" => exfil_cmd(&opts),
        "c2" => c2_cmd(&opts),
        "tui" | "interactive" => bail!("`redhawk` with no command opens the console"),
        other => bail!("unknown command: {other} (try `redhawk help`)"),
    }
}

fn emit(opts: &Opts, text: String) -> Result<String> {
    match &opts.output {
        Some(path) => {
            std::fs::write(path, &text).with_context(|| format!("write {path}"))?;
            Ok(format!("wrote {path}"))
        }
        None => Ok(text),
    }
}

fn as_json<T: Serialize>(value: &T) -> Result<String> {
    Ok(serde_json::to_string_pretty(value)?)
}

fn ports(opts: &Opts) -> Result<String> {
    if opts.args.is_empty() {
        bail!("usage: redhawk ports [options] <target...>   (-p <spec> | --top N)");
    }
    let selected: Vec<u16> = match opts.ports.as_deref() {
        Some("-") | Some("all") => (1..=65535).collect(),
        Some(spec) => portscan::parse_ports(spec)?,
        None => {
            let top = opts.top.unwrap_or(1000);
            if top == 0 || top > 65535 {
                bail!("--top must be 1-65535");
            }
            services::top_ports(top, "tcp")
        }
    };
    if selected.is_empty() {
        bail!("no ports selected");
    }
    let threads = opts.threads.unwrap_or_else(|| threads_for(opts.timing)).max(1);
    let timeout = Duration::from_millis(opts.timeout_ms.unwrap_or_else(|| timeout_ms_for(opts.timing)).max(50));

    let mut reports = Vec::new();
    for target in &opts.args {
        reports.push(portscan::scan(target, &selected, threads, timeout)?);
    }
    store::append_history(
        "ports",
        &opts.args.join(","),
        &format!("{} ports, {} open", selected.len(), reports.iter().map(|r| r.open.len()).sum::<usize>()),
    );
    let text = if opts.json {
        if reports.len() == 1 {
            as_json(&reports[0])?
        } else {
            as_json(&reports)?
        }
    } else {
        reports.iter().map(portscan::format).collect()
    };
    emit(opts, text)
}

/// Remove `name` and its following value (or a glued `nameVALUE`) from args.
fn strip_option(args: &mut Vec<String>, names: &[&str]) {
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if names.iter().any(|n| a == n) {
            args.remove(i);
            if i < args.len() {
                args.remove(i);
            }
        } else if names.iter().any(|n| a.starts_with(n) && a.len() > n.len()) {
            args.remove(i);
        } else {
            i += 1;
        }
    }
}

fn scan(opts: &Opts) -> Result<String> {
    if opts.args.is_empty() {
        bail!("usage: redhawk scan [options] <target...>   (-sV -sC -p 1-1024 -T4)");
    }
    let mut args: Vec<String> = match &opts.profile {
        Some(id) => nmap::profile(id)
            .ok_or_else(|| anyhow!("unknown profile: {id} (try `redhawk profiles`)"))?
            .args
            .split_whitespace()
            .map(str::to_string)
            .collect(),
        None => Vec::new(),
    };
    let mut explicit = opts.nmap_args.clone();
    if let Some(spec) = &opts.ports {
        strip_option(&mut args, &["--top-ports", "-p"]);
        explicit.push("-p".to_string());
        explicit.push(if spec == "all" { "-".to_string() } else { spec.clone() });
    }
    if let Some(t) = opts.timing {
        strip_option(&mut args, &["-T"]);
        explicit.push(format!("-T{t}"));
    }
    args.extend(explicit);

    let has_ports = args
        .iter()
        .any(|a| a == "-p" || a.starts_with("-p") || a == "--top-ports");
    let discovery = args.iter().any(|a| a == "-sn");
    if args.is_empty() {
        args = ["-sS", "-T4"].iter().map(|s| s.to_string()).collect();
    }
    if !has_ports && !discovery {
        args.push("--top-ports".to_string());
        args.push(opts.top.unwrap_or(1000).to_string());
    }

    let base = nmap::Profile {
        id: "custom",
        args: "",
        description: "",
    };
    let xml = nmap::run_many(&opts.args, &base, &args, None)?;
    let results = nmap::parse_all(&xml)?;
    store::append_history(
        "scan",
        &opts.args.join(","),
        &format!("{} host(s), {} open port(s)", results.len(), results.iter().map(|r| r.open_port_count).sum::<usize>()),
    );
    let text = if opts.json {
        if results.len() == 1 {
            as_json(&results[0])?
        } else {
            as_json(&results)?
        }
    } else {
        nmap::format_all(&results)
    };
    emit(opts, text)
}

fn recon(opts: &Opts) -> Result<String> {
    let target = opts
        .args
        .first()
        .ok_or_else(|| anyhow!("usage: redhawk recon <domain|ip>"))?;
    if opts.args.len() > 1 {
        bail!("recon takes one target");
    }
    let result = recon::run_all(target);
    store::append_history(
        "recon",
        target,
        &format!("{} addresses, {} subdomains", result.addresses.len(), result.subdomains.len()),
    );
    let text = if opts.json {
        as_json(&result)?
    } else {
        recon::format(&result)
    };
    emit(opts, text)
}

fn web(opts: &Opts) -> Result<String> {
    let url = opts
        .args
        .first()
        .ok_or_else(|| anyhow!("usage: redhawk web [options] <url>   (-r wordlist)"))?;
    if opts.args.len() > 1 {
        bail!("web takes one URL");
    }
    let threads = opts.threads.unwrap_or(16).max(1);
    let report = match &opts.dirs {
        Some(wordlist) => webscan::brute(url, wordlist, threads)?,
        None => webscan::check(url)?,
    };
    store::append_history(
        "web",
        url,
        &format!("{} findings / {} checks", report.findings.len(), report.checked),
    );
    let text = if opts.json {
        as_json(&report)?
    } else {
        webscan::format(&report)
    };
    emit(opts, text)
}

/// Take `lhost`/`lport` from flags, falling back to trailing positionals so
/// `redhawk payload bash 10.0.0.5 4444` keeps working.
fn shell_target(opts: &mut Opts, usage: &str) -> Result<(String, u16)> {
    let lhost = match opts.lhost.clone() {
        Some(h) => h,
        None if !opts.args.is_empty() => opts.args.remove(0),
        None => bail!("{usage}"),
    };
    let lport = match opts.lport {
        Some(p) => p,
        None if !opts.args.is_empty() => {
            opts.args.remove(0).parse().context("lport must be a number")?
        }
        None => bail!("{usage}"),
    };
    if lport == 0 {
        bail!("lport must be 1-65535");
    }
    Ok((lhost, lport))
}

fn payload_cmd(opts: &mut Opts) -> Result<String> {
    let usage = "usage: redhawk payload <kind> -l <lhost> -P <lport> [-o file] [--obfuscate base64|reverse]";
    let kind = match opts.payload.clone() {
        Some(k) => k,
        None if !opts.args.is_empty() => opts.args.remove(0),
        None => bail!("{usage}\nkinds: {}", payload::KINDS.join(", ")),
    };
    let (lhost, lport) = shell_target(opts, usage)?;
    let mut text = payload::generate(&kind, &lhost, lport)?;
    if let Some(method) = &opts.obfuscate {
        text = payload::obfuscate(&text, method)?;
    }
    store::append_history("payload", &lhost, &kind);
    emit(opts, text)
}

fn msfvenom(opts: &mut Opts) -> Result<String> {
    let usage = "usage: redhawk msfvenom -l <lhost> -P <lport> [-p payload] [-F format] [-o file]";
    let (lhost, lport) = shell_target(opts, usage)?;
    let name = opts.payload.as_deref().unwrap_or(payload::DEFAULT_MSF_PAYLOAD);
    let format = opts.format.as_deref().unwrap_or("exe");
    let out = opts.output.clone().unwrap_or_else(|| "payload.exe".to_string());
    let cmd = payload::msfvenom_command(name, &lhost, lport, format, &out)?;
    // -o names the file inside the printed command, so the report is the
    // command itself rather than a write.
    Ok(cmd)
}

fn listener(opts: &mut Opts) -> Result<String> {
    let usage = "usage: redhawk listener -l <lhost> -P <lport> [-p payload] [-o file.rc]";
    let (lhost, lport) = shell_target(opts, usage)?;
    let name = opts.payload.as_deref().unwrap_or(payload::DEFAULT_MSF_PAYLOAD);
    let script = payload::msf_handler(name, &lhost, lport)?;
    emit(opts, script)
}

fn exfil_cmd(opts: &Opts) -> Result<String> {
    let path = opts
        .args
        .first()
        .ok_or_else(|| anyhow!("usage: redhawk exfil <dir|archive> [-d] [-o file]"))?;
    let out = if opts.decrypt {
        exfil::decrypt(path, opts.output.as_deref())?
    } else {
        exfil::package_dir(path, opts.output.as_deref())?
    };
    let size = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
    store::append_history("exfil", path, &format!("{} ({} bytes)", out.display(), size));
    Ok(format!("{} ({} bytes)", out.display(), size))
}

fn c2_cmd(opts: &Opts) -> Result<String> {
    let (host, port) = match opts.args.first().and_then(|s| s.rsplit_once(':')) {
        Some((h, p)) => (
            if h.is_empty() { "127.0.0.1" } else { h },
            p.parse::<u16>().context("c2 port")?,
        ),
        None => match opts.args.first() {
            Some(port) => ("127.0.0.1", port.parse::<u16>().context("c2 port")?),
            None => (opts.lhost.as_deref().unwrap_or("127.0.0.1"), opts.lport.unwrap_or(8080)),
        },
    };
    let host = host.trim_start_matches('[').trim_end_matches(']').to_string();
    c2::run_blocking(&host, port, opts.token.clone())?;
    Ok("c2 stopped".to_string())
}

/// Split a console line into tokens, honouring single and double quotes.
pub fn split(line: &str) -> Result<Vec<String>> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    for ch in line.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => current.push(ch),
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                started = true;
            }
            None if ch.is_whitespace() => {
                if started || !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            None => current.push(ch),
        }
    }
    if quote.is_some() {
        bail!("unbalanced quote");
    }
    if started || !current.is_empty() {
        tokens.push(current);
    }
    Ok(tokens)
}

pub const HELP: &str = "\
USAGE
  redhawk                          interactive console
  redhawk <command> [options] <target...>

COMMANDS
  ports      native TCP connect scan, in-process (default for a bare target)
  scan       nmap-backed scan: version, scripts, OS, UDP
  recon      whois + DNS + subdomain sweep
  web        nikto-style checks, optional directory brute-force
  payload    reverse shells
  msfvenom   print an msfvenom command
  listener   print a Metasploit multi/handler script
  exfil      gzip + AES-256-GCM bundle
  services   nmap-services lookup
  profiles   list nmap scan profiles
  c2         token-gated HTTP listener

TARGET OPTIONS
  -p <spec>     ports: 22,80 · 1-1024 · - (all)        ports, scan
  --top <n>     nmap top-ports count (default 1000)     ports, scan
  -T <0-5>      timing template: threads + timeout
  -t <n>        threads                                 ports, web
  -w <ms>       connect timeout                         ports
  -r <file>     wordlist for directory brute-force      web

SCAN SWITCHES (nmap engine)
  -sT  -sS  -sV  -sU  -sC  -A  -O  -Pn  -sn  -f  -n
  --script <category>   --profile <id>   --args \"<raw nmap flags>\"

OUTPUT
  -j, --json    JSON
  -o <file>     write the report to a file

PAYLOADS AND C2
  payload <kind> -l <lhost> -P <lport> [-o file] [--obfuscate base64|reverse]
  msfvenom -l <lhost> -P <lport> [-p payload] [-F format] [-o file]
  listener -l <lhost> -P <lport> [-p payload] [-o file.rc]
  c2 [host:port] [-l host] [-P port] [-k token]

EXAMPLES
  redhawk 10.0.0.5
  redhawk -sV -p 1-1024 10.0.0.5
  redhawk ports -p- -T5 10.0.0.5
  redhawk scan -sV -sC --top 500 10.0.0.5
  redhawk web -r words.txt https://lab.local
  redhawk payload bash -l 10.0.0.5 -P 4444

  Every option has a --long form; `?` and `help` print this text.

KEYS (console)
  Enter run   Tab complete   Up/Down history   PgUp/PgDn scroll
  Ctrl-C quit   Ctrl-L clear   Esc clear line";

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(line: &str) -> Vec<String> {
        split(line).unwrap()
    }

    fn command(line: &str) -> &'static str {
        let tokens = toks(line);
        route(&tokens).0
    }

    #[test]
    fn bare_target_defaults_to_the_native_scanner() {
        assert_eq!(command("10.0.0.5"), "ports");
        assert_eq!(command("-p 22,80 10.0.0.5"), "ports");
        assert_eq!(command("-p- -T5 10.0.0.5"), "ports");
    }

    #[test]
    fn nmap_switches_default_to_the_nmap_engine() {
        assert_eq!(command("-sV 10.0.0.5"), "scan");
        assert_eq!(command("-sU -p 53 10.0.0.5"), "scan");
        assert_eq!(command("--script vuln 10.0.0.5"), "scan");
        assert_eq!(command("nmap 10.0.0.5"), "scan");
        assert_eq!(command("portscan 10.0.0.5"), "ports");
        // A flag after the target still promotes the line.
        assert_eq!(command("10.0.0.5 -sV"), "scan");
        assert_eq!(command("10.0.0.5 -Pn"), "ports");
    }

    #[test]
    fn glued_and_separate_values_parse_alike() {
        let a = parse("ports", &toks("-p22,80 -T5 -j 10.0.0.5")).unwrap();
        let b = parse("ports", &toks("-p 22,80 -T5 -j 10.0.0.5")).unwrap();
        assert_eq!(a.ports, b.ports);
        assert_eq!(a.ports.as_deref(), Some("22,80"));
        assert_eq!(a.timing, Some(5));
        assert!(a.json);
        assert_eq!(a.args, vec!["10.0.0.5"]);
        assert_eq!(a.lport, None);
    }

    #[test]
    fn dash_p_is_the_payload_name_for_msf_helpers() {
        let o = parse("msfvenom", &toks("-p linux/x64/shell_reverse_tcp -P 4444 -l 10.0.0.5")).unwrap();
        assert_eq!(o.payload.as_deref(), Some("linux/x64/shell_reverse_tcp"));
        assert_eq!(o.lport, Some(4444));
        assert_eq!(o.lhost.as_deref(), Some("10.0.0.5"));
        let o = parse("ports", &toks("-p 22 10.0.0.5")).unwrap();
        assert_eq!(o.ports.as_deref(), Some("22"));
    }

    #[test]
    fn unknown_options_are_rejected() {
        assert!(parse("ports", &toks("-Z 10.0.0.5")).is_err());
        assert!(parse("ports", &toks("-T9 10.0.0.5")).is_err());
        assert!(parse("ports", &toks("-P 10.0.0.5")).is_err());
    }

    #[test]
    fn quotes_group_a_command_line() {
        assert_eq!(
            split("c2 run all \"whoami /all\"").unwrap(),
            vec!["c2", "run", "all", "whoami /all"]
        );
        assert!(split("web \"unbalanced").is_err());
    }
}
