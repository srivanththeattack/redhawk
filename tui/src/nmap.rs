//! Nmap engine: scan profiles, execution, XML parsing, formatting.
//!
//! Profiles mirror the flag sets and NSE categories documented in nmap's own
//! repository (`nmap-service-probes`, `scripts/`, and the man page). The
//! `vuln`, `default` and `discovery` profiles map directly to the `vuln`,
//! `default` and `discovery` script categories shipped with nmap, so the
//! bundled NSE scripts are used without vendoring them.

use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::io::Read;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Serialize)]
pub struct Profile {
    pub id: &'static str,
    pub args: &'static str,
    pub description: &'static str,
}

pub const PROFILES: &[Profile] = &[
    Profile {
        id: "quick",
        args: "-sS -T4 --top-ports 1000",
        description: "Top 1000 TCP ports, SYN scan",
    },
    Profile {
        id: "service",
        args: "-sV -T4 --top-ports 1000 --version-intensity 5",
        description: "Service/version detection on top 1000",
    },
    Profile {
        id: "default",
        args: "-sS -sV -sC -T4 --top-ports 1000",
        description: "Version + default NSE scripts",
    },
    Profile {
        id: "full",
        args: "-sS -sV -sC -p- -T4 --min-rate 1000",
        description: "All 65535 TCP ports, version + default scripts",
    },
    Profile {
        id: "udp",
        args: "-sU --top-ports 200 -T4",
        description: "Top 200 UDP ports",
    },
    Profile {
        id: "vuln",
        args: "-sV -T4 --script vuln --script-timeout 120s",
        description: "NSE vuln category against detected services",
    },
    Profile {
        id: "discovery",
        args: "-sn -T4",
        description: "Host discovery only (no port scan)",
    },
    Profile {
        id: "stealth",
        args: "-sS -T2 -f --data-length 24 --top-ports 100",
        description: "Slow fragmented SYN scan, top 100 ports",
    },
    Profile {
        id: "os",
        args: "-sS -O -sV -T4 --top-ports 500",
        description: "OS fingerprint + service detection",
    },
];

pub fn profiles() -> &'static [Profile] {
    PROFILES
}

pub fn profile(id: &str) -> Option<Profile> {
    PROFILES.iter().find(|p| p.id == id).copied()
}

/// Windows cannot do raw SYN scans without Npcap, and `-f` needs raw sockets.
/// Fall back to a connect scan instead of failing outright.
pub fn effective_args(p: &Profile) -> String {
    let mut args = p.args.to_string();
    if cfg!(windows) {
        args = args.replace("-sS", "-sT").replace(" -f", "");
    }
    args
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct NmapResult {
    pub target: String,
    pub scanner: String,
    pub args: String,
    pub start_time: String,
    pub host: Host,
    pub ports: Vec<Port>,
    pub port_count: usize,
    pub open_port_count: usize,
    pub summary: String,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Host {
    pub ip: String,
    pub hostname: Option<String>,
    pub status: String,
    pub os: Option<String>,
    pub os_accuracy: Option<u8>,
}

#[derive(Serialize, Clone, Debug)]
pub struct Port {
    pub portid: u16,
    pub protocol: String,
    pub state: String,
    pub service: String,
    pub product: Option<String>,
    pub version: Option<String>,
}

/// Output and input-list flags are managed by the caller, and a local script
/// path or random-target generator would escape the validated target list, so
/// all are refused in passthrough args.
fn validate_extra(args: &[String]) -> Result<()> {
    for (i, a) in args.iter().enumerate() {
        if a.starts_with("-o") && a != "-oX" {
            bail!("--args may not set an output format ({a}); use --output");
        }
        if a == "-oX" || a.starts_with("-i") {
            bail!("--args may not override {a}");
        }
        if a == "--script" || a.starts_with("--script-args") {
            if let Some(value) = args.get(i + 1) {
                if value.contains(['/', '\\']) || value.ends_with(".nse") {
                    bail!("--args may not load a local script ({value}); pass a category with --script");
                }
            }
        }
    }
    Ok(())
}

pub fn run_many(
    targets: &[String],
    p: &Profile,
    extra: &[String],
    timeout: Option<Duration>,
) -> Result<String> {
    if targets.is_empty() {
        bail!("no targets");
    }
    for target in targets {
        let target = target.trim();
        if target.is_empty() {
            bail!("target is empty");
        }
        // nmap parses a leading dash as an option (`-iL`, `-oN`). Refuse it
        // rather than letting input turn into extra flags.
        if target.starts_with('-') {
            bail!("invalid target: {target:?}");
        }
    }
    validate_extra(extra)?;

    let args = effective_args(p);
    let mut scan_args: Vec<String> = args.split_whitespace().map(str::to_string).collect();
    scan_args.extend(extra.iter().cloned());
    scan_args.push("-oX".to_string());
    scan_args.push("-".to_string());
    scan_args.extend(targets.iter().map(|t| t.trim().to_string()));
    let timeout = timeout.unwrap_or_else(scan_timeout);

    let output = match execute("nmap", &scan_args, timeout) {
        Ok(o) => o,
        // Windows often has nmap only inside WSL. Fall back before giving up.
        // Wrap it in coreutils `timeout`: killing wsl.exe on timeout leaves the
        // in-VM nmap process running otherwise.
        Err(e) if cfg!(windows) && is_not_found(&e) => {
            let mut wsl_args = vec![
                "-e".to_string(),
                "timeout".to_string(),
                timeout.as_secs().to_string(),
                "nmap".to_string(),
            ];
            wsl_args.extend(scan_args.iter().cloned());
            execute("wsl", &wsl_args, timeout)
                .context("nmap not found natively or in WSL; install nmap or run `wsl sudo apt install nmap`")?
        }
        Err(e) => return Err(e).context("failed to launch nmap (is it installed and on PATH?)"),
    };

    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        bail!("nmap exited with {}: {}", output.status, err.trim());
    }

    let xml = String::from_utf8_lossy(&output.stdout).to_string();
    if !xml.contains("<nmaprun") {
        bail!("nmap produced no XML output");
    }
    Ok(xml)
}

fn scan_timeout() -> Duration {
    let secs = std::env::var("REDHAWK_SCAN_TIMEOUT")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|s| *s > 0)
        .unwrap_or(1800);
    Duration::from_secs(secs)
}

fn is_not_found(err: &anyhow::Error) -> bool {
    err.chain()
        .any(|c| matches!(c.downcast_ref::<std::io::Error>(), Some(e) if e.kind() == std::io::ErrorKind::NotFound))
}

/// Run a child process with a wall-clock timeout. Stdout and stderr are drained
/// on separate threads so a large XML report cannot deadlock against the pipe
/// buffer while the timeout loop waits.
fn execute(program: &str, args: &[String], timeout: Duration) -> Result<Output> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let mut stdout = child.stdout.take().context("no stdout pipe")?;
    let mut stderr = child.stderr.take().context("no stderr pipe")?;
    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf);
        buf
    });

    let started = Instant::now();
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                bail!(
                    "{program} exceeded the {}s scan timeout (set REDHAWK_SCAN_TIMEOUT to change)",
                    timeout.as_secs()
                );
            }
            None => std::thread::sleep(Duration::from_millis(200)),
        }
    };

    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

/// Parse every `<host>` in the report. Discovery scans over a CIDR return many.
pub fn parse_all(xml: &str) -> Result<Vec<NmapResult>> {
    let opts = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let doc = roxmltree::Document::parse_with_options(xml, opts)
        .context("invalid nmap XML")?;
    let root = doc.root_element();

    let mut results = Vec::new();
    for host in root
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "host")
    {
        results.push(parse_host(root, host));
    }
    // A discovery scan with nothing up returns zero hosts; that is a result,
    // not a parse failure.
    Ok(results)
}

fn parse_host<'a, 'input>(
    root: roxmltree::Node<'a, 'input>,
    host: roxmltree::Node<'a, 'input>,
) -> NmapResult {
    let mut result = NmapResult {
        scanner: root.attribute("version").unwrap_or("nmap").to_string(),
        args: root.attribute("args").unwrap_or("").to_string(),
        start_time: root.attribute("startstr").unwrap_or("").to_string(),
        ..Default::default()
    };

    result.host.status = host
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "status")
        .and_then(|n| n.attribute("state"))
        .unwrap_or("unknown")
        .to_string();

    result.host.ip = host
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "address")
        .and_then(|n| n.attribute("addr"))
        .unwrap_or("")
        .to_string();

    if let Some(hostnames) = host
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "hostnames")
    {
        result.host.hostname = hostnames
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "hostname")
            .and_then(|n| n.attribute("name"))
            .map(str::to_string);
    }

    if let Some(os) = host
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "os")
    {
        if let Some(m) = os
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "osmatch")
        {
            result.host.os = m.attribute("name").map(str::to_string);
            result.host.os_accuracy = m.attribute("accuracy").and_then(|a| a.parse().ok());
        }
    }

    if let Some(ports) = host
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "ports")
    {
        for p in ports
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "port")
        {
            let state = p
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "state")
                .and_then(|n| n.attribute("state"))
                .unwrap_or("unknown");
            let svc = p
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "service");

            result.ports.push(Port {
                portid: p.attribute("portid").and_then(|v| v.parse().ok()).unwrap_or(0),
                protocol: p.attribute("protocol").unwrap_or("tcp").to_string(),
                state: state.to_string(),
                service: svc
                    .and_then(|s| s.attribute("name"))
                    .unwrap_or("unknown")
                    .to_string(),
                product: svc.and_then(|s| s.attribute("product")).map(str::to_string),
                version: svc.and_then(|s| s.attribute("version")).map(str::to_string),
            });
        }
    }

    result.port_count = result.ports.len();
    result.open_port_count = result.ports.iter().filter(|p| p.state == "open").count();
    result.ports.sort_by_key(|p| p.portid);
    result.target = result
        .host
        .hostname
        .clone()
        .unwrap_or_else(|| result.host.ip.clone());
    result.summary = summarize(&result);
    result
}

fn summarize(r: &NmapResult) -> String {
    let name = r.host.hostname.as_deref().unwrap_or(&r.host.ip);
    if r.host.status != "up" {
        return format!("{name}: host is {}", r.host.status);
    }
    if r.port_count == 0 {
        return format!("{name}: up, no ports reported");
    }
    format!(
        "{name}: up, {} open of {} scanned",
        r.open_port_count, r.port_count
    )
}

pub fn format_all(results: &[NmapResult]) -> String {
    if results.len() <= 1 {
        return results.first().map(format).unwrap_or_default();
    }
    let mut out = format!("{} hosts\n\n", results.len());
    for r in results {
        out.push_str(&format(r));
        out.push('\n');
    }
    out
}

pub fn format(r: &NmapResult) -> String {
    let mut out = String::new();
    out.push_str(&format!("target     {}\n", r.target));
    out.push_str(&format!("scanner    {}\n", r.scanner));
    out.push_str(&format!("args       {}\n", r.args));
    if !r.start_time.is_empty() {
        out.push_str(&format!("started    {}\n", r.start_time));
    }
    out.push('\n');

    let name = r.host.hostname.as_deref().unwrap_or("(no hostname)");
    out.push_str(&format!("host       {} [{}] {}\n", r.host.ip, name, r.host.status));
    if let Some(os) = &r.host.os {
        match r.host.os_accuracy {
            Some(a) => out.push_str(&format!("os         {os} ({a}%)\n")),
            None => out.push_str(&format!("os         {os}\n")),
        }
    }
    out.push('\n');

    if r.ports.is_empty() {
        out.push_str("no ports reported\n");
    } else {
        out.push_str(&format!(
            "{:<7} {:<6} {:<10} {:<16} {}\n",
            "PORT", "PROTO", "STATE", "SERVICE", "VERSION"
        ));
        for p in &r.ports {
            let version = match (&p.product, &p.version) {
                (Some(prod), Some(ver)) => format!("{prod} {ver}"),
                (Some(prod), None) => prod.clone(),
                _ => String::new(),
            };
            out.push_str(&format!(
                "{:<7} {:<6} {:<10} {:<16} {}\n",
                p.portid, p.protocol, p.state, p.service, version
            ));
        }
    }
    out.push('\n');
    out.push_str(&r.summary);
    out.push('\n');
    out
}
