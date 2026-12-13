//! Recon: WHOIS over raw TCP/43, system-resolver DNS, threaded subdomain
//! enumeration. This replaces the Python scripts for the common path; no
//! external Python runtime is required.

use serde::Serialize;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

#[derive(Serialize, Clone, Debug, Default)]
pub struct ReconResult {
    pub target: String,
    pub whois: String,
    pub addresses: Vec<String>,
    pub dns: String,
    pub subdomains: Vec<String>,
}

const WORDS: &[&str] = &[
    "www", "mail", "remote", "blog", "webmail", "server", "ns1", "ns2", "smtp", "secure",
    "vpn", "admin", "portal", "api", "dev", "staging", "test", "demo", "app", "m", "mobile",
    "shop", "store", "support", "help", "docs", "wiki", "git", "gitlab", "jenkins", "ci",
    "cdn", "static", "assets", "img", "media", "download", "uploads", "files", "ftp", "sftp",
    "ssh", "db", "database", "mysql", "postgres", "redis", "mongo", "elastic", "kibana",
    "grafana", "prometheus", "monitor", "status", "health", "internal", "intranet", "corp",
    "office", "owa", "autodiscover", "exchange", "lyncdiscover", "sip", "meet", "chat",
    "auth", "login", "sso", "id", "accounts", "billing", "pay", "payments", "checkout",
    "crm", "erp", "hr", "jobs", "careers", "news", "events", "forum", "community", "beta",
    "sandbox", "qa", "uat", "prod", "prod1", "backup", "old", "legacy", "v2", "v1",
];

fn whois_server(server: &str, query: &str) -> Option<String> {
    let addr = (server, 43).to_socket_addrs().ok()?.next()?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(8)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
    stream
        .write_all(format!("{query}\r\n").as_bytes())
        .ok()?;

    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            // Keep everything received so far on a timeout instead of throwing
            // the whole response away.
            Err(_) => break,
        }
    }
    if buf.is_empty() {
        return None;
    }
    Some(String::from_utf8_lossy(&buf).to_string())
}

/// Query IANA, follow a single referral. Returns the raw WHOIS text.
pub fn whois(target: &str) -> String {
    let mut text = match whois_server("whois.iana.org", target) {
        Some(t) => t,
        None => return "whois: no response from whois.iana.org".to_string(),
    };

    let referral = text.lines().find_map(|line| {
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("refer:") {
            line.split_once(':').map(|(_, v)| v.trim().to_string())
        } else if lower.starts_with("referralserver:") {
            line.split_once(':')
                .map(|(_, v)| v.trim().trim_start_matches("whois://").to_string())
        } else {
            None
        }
    });

    if let Some(server) = referral {
        if !server.is_empty() && server != "whois.iana.org" {
            if let Some(more) = whois_server(&server, target) {
                text.push_str(&format!("\n\n--- referral: {server} ---\n\n"));
                text.push_str(&more);
            }
        }
    }
    text
}

fn resolve_blocking(host: &str) -> Vec<String> {
    match (host, 0u16).to_socket_addrs() {
        Ok(addrs) => {
            let mut ips: Vec<String> = addrs.map(|a| a.ip().to_string()).collect();
            ips.sort();
            ips.dedup();
            ips
        }
        Err(_) => Vec::new(),
    }
}

/// Resolve with a hard timeout. The lookup itself runs on a detached thread;
/// the caller stops waiting after three seconds so a dead resolver cannot stall
/// the whole sweep. Returns `(addresses, timed_out)`.
fn resolve(host: &str) -> (Vec<String>, bool) {
    let host = host.to_string();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(resolve_blocking(&host));
    });
    match rx.recv_timeout(Duration::from_secs(3)) {
        Ok(ips) => (ips, false),
        Err(_) => (Vec::new(), true),
    }
}

fn render_output(output: std::process::Output) -> String {
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        String::from_utf8_lossy(&output.stderr).trim().to_string()
    } else {
        lines.join("\n")
    }
}

fn lookup_type(target: &str, kind: &str) -> String {
    if let Ok(output) = std::process::Command::new("nslookup")
        .args(["-type=".to_string() + kind, target.to_string()])
        .output()
    {
        return render_output(output);
    }

    // nslookup is not present on every Linux install. Fall back to dig, then host.
    if let Ok(output) = std::process::Command::new("dig")
        .args(["+short", "-t", kind, target])
        .output()
    {
        return render_output(output);
    }

    match std::process::Command::new("host")
        .args(["-t", kind, target])
        .output()
    {
        Ok(output) => render_output(output),
        Err(e) => format!("no DNS lookup tool available ({e})"),
    }
}

pub fn enumerate_subdomains(target: &str) -> Vec<String> {
    let base = target.trim_end_matches('.');
    let (tx, rx) = mpsc::channel::<(String, Vec<String>)>();
    let timeouts = Arc::new(AtomicUsize::new(0));
    let aborted = Arc::new(AtomicBool::new(false));

    std::thread::scope(|scope| {
        let workers = 12;
        for chunk in WORDS.chunks(WORDS.len().div_ceil(workers)) {
            let tx = tx.clone();
            let base = base.to_string();
            let timeouts = Arc::clone(&timeouts);
            let aborted = Arc::clone(&aborted);
            scope.spawn(move || {
                for word in chunk {
                    if aborted.load(Ordering::Relaxed) {
                        break;
                    }
                    let host = format!("{word}.{base}");
                    let (ips, timed_out) = resolve(&host);
                    if timed_out {
                        // A resolver that times out on several lookups is dead
                        // or blackholed. Stop instead of leaking a thread per
                        // word for the rest of the list.
                        if timeouts.fetch_add(1, Ordering::SeqCst) + 1 >= 5 {
                            aborted.store(true, Ordering::SeqCst);
                        }
                        continue;
                    }
                    if !ips.is_empty() {
                        let _ = tx.send((host, ips));
                    }
                }
            });
        }
        drop(tx);
    });

    let mut found: Vec<(String, Vec<String>)> = rx.into_iter().collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out: Vec<String> = found
        .into_iter()
        .map(|(host, ips)| format!("{host} -> {}", ips.join(", ")))
        .collect();
    if aborted.load(Ordering::Relaxed) {
        out.push("(sweep aborted: resolver timed out)".to_string());
    }
    out
}

pub fn run_all(target: &str) -> ReconResult {
    let target = target.trim();
    let (addresses, _) = resolve(target);
    let mx = lookup_type(target, "MX");
    let txt = lookup_type(target, "TXT");
    let ns = lookup_type(target, "NS");

    ReconResult {
        target: target.to_string(),
        whois: whois(target),
        addresses,
        dns: format!("--- NS ---\n{ns}\n\n--- MX ---\n{mx}\n\n--- TXT ---\n{txt}"),
        subdomains: enumerate_subdomains(target),
    }
}

pub fn format(r: &ReconResult) -> String {
    let mut out = String::new();
    out.push_str(&format!("target     {}\n", r.target));
    out.push_str(&format!(
        "addresses  {}\n\n",
        if r.addresses.is_empty() {
            "(none resolved)".to_string()
        } else {
            r.addresses.join(", ")
        }
    ));

    out.push_str("== WHOIS ==\n");
    let whois: String = r.whois.chars().take(4000).collect();
    out.push_str(&whois);
    if r.whois.len() > 4000 {
        out.push_str("\n[truncated]\n");
    }
    out.push('\n');

    out.push_str("== DNS ==\n");
    out.push_str(&r.dns);
    out.push_str("\n\n== SUBDOMAINS ==\n");
    if r.subdomains.is_empty() {
        out.push_str("(none found)\n");
    } else {
        for s in &r.subdomains {
            out.push_str(s);
            out.push('\n');
        }
    }
    out
}
