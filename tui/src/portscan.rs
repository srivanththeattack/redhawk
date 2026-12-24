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
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Upper bound on the banner phase: silent open services would otherwise each
/// hold a socket for the full read timeout.
const BANNER_TIMEOUT: Duration = Duration::from_millis(300);
const BANNER_THREADS: usize = 256;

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

/// `progress(done, total)` is called after each port connect attempt, from the
/// worker threads; callers throttle their own output.
pub fn scan(
    host: &str,
    ports: &[u16],
    threads: usize,
    timeout: Duration,
    progress: Option<&(dyn Fn(usize, usize) + Sync)>,
) -> Result<ScanReport> {
    if ports.is_empty() {
        anyhow::bail!("no ports to scan");
    }
    let started = Instant::now();
    let addr = (host, 0u16)
        .to_socket_addrs()
        .with_context(|| format!("could not resolve {host}"))?
        .next()
        .with_context(|| format!("{host} resolved to no addresses"))?;
    let ip = addr.ip();

    // Phase 1: connect sweep. Nothing but the connect happens on these threads,
    // so a silent open port cannot stall the scan for the banner timeout.
    let threads = threads.clamp(1, 4096).min(ports.len());
    let queue = Mutex::new(ports.iter().copied().collect::<VecDeque<u16>>());
    let found: Mutex<Vec<u16>> = Mutex::new(Vec::new());
    let total = ports.len();
    let done = AtomicUsize::new(0);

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
                if TcpStream::connect_timeout(&SocketAddr::new(ip, port), timeout).is_ok() {
                    found.lock().unwrap_or_else(|e| e.into_inner()).push(port);
                }
                let finished = done.fetch_add(1, Ordering::Relaxed) + 1;
                if let Some(cb) = progress {
                    cb(finished, total);
                }
            });
        }
    });

    let mut open_ports = found.into_inner().unwrap_or_else(|e| e.into_inner());
    open_ports.sort_unstable();

    // Phase 2: banners, in parallel and time-boxed. Reconnecting avoids holding
    // one descriptor per open port across a full-range scan.
    let banners: Mutex<Vec<Option<String>>> = Mutex::new(vec![None; open_ports.len()]);
    let jobs = Mutex::new(
        open_ports
            .iter()
            .enumerate()
            .map(|(i, &port)| (i, port))
            .collect::<VecDeque<(usize, u16)>>(),
    );
    let workers = open_ports.len().min(BANNER_THREADS);
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let job = {
                    let mut q = jobs.lock().unwrap_or_else(|e| e.into_inner());
                    match q.pop_front() {
                        Some(j) => j,
                        None => break,
                    }
                };
                let (i, port) = job;
                let banner = TcpStream::connect_timeout(&SocketAddr::new(ip, port), timeout)
                    .ok()
                    .and_then(|mut stream| grab_banner(&mut stream, port));
                banners.lock().unwrap_or_else(|e| e.into_inner())[i] = banner;
            });
        }
    });

    let banners = banners.into_inner().unwrap_or_else(|e| e.into_inner());
    let open = open_ports
        .into_iter()
        .zip(banners)
        .map(|(port, banner)| PortResult {
            port,
            proto: "tcp".to_string(),
            service: services::name_for(port, "tcp")
                .unwrap_or("unknown")
                .to_string(),
            open: true,
            banner,
        })
        .collect();

    Ok(ScanReport {
        host: host.to_string(),
        address: ip.to_string(),
        scanned: ports.len(),
        open,
        duration_ms: started.elapsed().as_millis(),
    })
}

/// Many services announce themselves unprompted. HTTP(S) needs a request.
fn grab_banner(stream: &mut TcpStream, port: u16) -> Option<String> {
    let _ = stream.set_read_timeout(Some(BANNER_TIMEOUT));
    let _ = stream.set_write_timeout(Some(BANNER_TIMEOUT));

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
