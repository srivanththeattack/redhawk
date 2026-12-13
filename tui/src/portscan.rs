//! Native TCP connect scanner.
//!
//! nmap is still used for version detection, NSE, OS fingerprinting and raw
//! SYN/UDP work. For the common case — "which of the top N ports are open" —
//! spawning nmap costs more than the scan itself. This runs the same port list
//! from `nmap-services` with a thread pool and `connect_timeout`, so a top-1000
//! sweep finishes in seconds without a child process.

use crate::services;
use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize)]
pub struct PortResult {
    pub port: u16,
    pub proto: String,
    pub service: String,
    pub open: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub banner: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScanReport {
    pub host: String,
    pub address: String,
    pub scanned: usize,
    pub open: Vec<PortResult>,
    pub duration_ms: u128,
}

pub fn scan(host: &str, ports: &[u16], threads: usize, timeout: Duration) -> Result<ScanReport> {
    if ports.is_empty() {
        anyhow::bail!("no ports to scan");
    }
    let started = Instant::now();
    let addr = (host, 0u16)
        .to_socket_addrs()
        .with_context(|| format!("could not resolve {host}"))?
        .next()
        .with_context(|| format!("{host} resolved to no addresses"))?;
    let ip = addr.ip().to_string();

    let threads = threads.clamp(1, 1024).min(ports.len());
    let queue = Mutex::new(ports.iter().copied().collect::<VecDeque<u16>>());
    let found: Mutex<Vec<PortResult>> = Mutex::new(Vec::new());

    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                let port = {
                    let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
                    match q.pop_front() {
                        Some(p) => p,
                        None => break,
                    }
                };
                let sock_addr = SocketAddr::new(addr.ip(), port);
                let Ok(mut stream) = TcpStream::connect_timeout(&sock_addr, timeout) else {
                    continue;
                };
                let banner = grab_banner(&mut stream, port, timeout);
                let service = services::name_for(port, "tcp")
                    .unwrap_or("unknown")
                    .to_string();
                let mut out = found.lock().unwrap_or_else(|e| e.into_inner());
                out.push(PortResult {
                    port,
                    proto: "tcp".to_string(),
                    service,
                    open: true,
                    banner,
                });
            });
        }
    });

    let mut open = found.into_inner().unwrap_or_else(|e| e.into_inner());
    open.sort_by_key(|p| p.port);

    Ok(ScanReport {
        host: host.to_string(),
        address: ip,
        scanned: ports.len(),
        open,
        duration_ms: started.elapsed().as_millis(),
    })
}

/// Many services announce themselves unprompted. HTTP(S) needs a request.
fn grab_banner(stream: &mut TcpStream, port: u16, timeout: Duration) -> Option<String> {
    let _ = stream.set_read_timeout(Some(timeout.min(Duration::from_millis(750))));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));

    if matches!(
        port,
        80 | 81 | 443 | 591 | 8000 | 8008 | 8080 | 8081 | 8443 | 8888 | 9000
    ) {
        let req = "HEAD / HTTP/1.0\r\nHost: localhost\r\nUser-Agent: redhawk\r\n\r\n";
        if stream.write_all(req.as_bytes()).is_err() {
            return None;
        }
    }

    let mut buf = [0u8; 512];
    let n = stream.read(&mut buf).ok()?;
    if n == 0 {
        return None;
    }
    let text = String::from_utf8_lossy(&buf[..n]);
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if line.is_empty() {
        None
    } else {
        Some(line.chars().take(200).collect())
    }
}

/// Parse `22,80,443` and `1-1024` into a sorted, de-duplicated port list.
pub fn parse_ports(spec: &str) -> Result<Vec<u16>> {
    let mut ports: Vec<u16> = Vec::new();
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((lo, hi)) = part.split_once('-') {
            let lo: u16 = lo.trim().parse().context("bad port range start")?;
            let hi: u16 = hi.trim().parse().context("bad port range end")?;
            if lo == 0 || hi < lo {
                bail!("invalid port range: {part}");
            }
            ports.extend(lo..=hi);
        } else {
            let port: u16 = part.parse().with_context(|| format!("bad port: {part}"))?;
            if port == 0 {
                bail!("invalid port: {part}");
            }
            ports.push(port);
        }
    }
    ports.sort_unstable();
    ports.dedup();
    if ports.is_empty() {
        bail!("no ports given");
    }
    Ok(ports)
}

pub fn format(report: &ScanReport) -> String {
    let mut out = format!(
        "{} ({}) - {} ports in {} ms, {} open\n",
        report.host,
        report.address,
        report.scanned,
        report.duration_ms,
        report.open.len()
    );
    if report.open.is_empty() {
        out.push_str("no open ports\n");
        return out;
    }
    out.push_str(&format!("{:<6} {:<10} {}\n", "PORT", "SERVICE", "BANNER"));
    for p in &report.open {
        out.push_str(&format!(
            "{:<6} {:<10} {}\n",
            p.port,
            p.service,
            p.banner.as_deref().unwrap_or("")
        ));
    }
    out
}
