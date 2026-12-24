//! Native web checks derived from nikto's database plus a threaded directory
//! brute-forcer. Uses the platform `curl` (present on Windows 10+, macOS and
//! most Linux images) instead of adding a TLS stack.

use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::collections::VecDeque;
use std::process::Command;
use std::sync::Mutex;
use std::time::Instant;

/// Paths nikto checks by default, reduced to the ones that still hit real
/// deployments.
const CHECKS: &[&str] = &[
    "/.git/HEAD",
    "/.svn/entries",
    "/.env",
    "/.DS_Store",
    "/server-status",
    "/server-info",
    "/phpinfo.php",
    "/info.php",
    "/admin/",
    "/wp-login.php",
    "/wp-config.php.bak",
    "/web.config",
    "/crossdomain.xml",
    "/robots.txt",
    "/sitemap.xml",
    "/.well-known/security.txt",
    "/actuator/env",
    "/console",
    "/backup.zip",
    "/db.sql",
];

/// Headers whose absence is worth reporting (`None` = any protocol).
const SECURITY_HEADERS: &[(&str, bool)] = &[
    ("x-frame-options", false),
    ("x-content-type-options", false),
    ("content-security-policy", false),
    ("referrer-policy", false),
    ("strict-transport-security", true),
];

#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub path: String,
    pub status: u16,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct WebReport {
    pub url: String,
    pub server: String,
    pub tech: Vec<String>,
    pub findings: Vec<Finding>,
    pub checked: usize,
    pub duration_ms: u128,
}

struct Response {
    status: u16,
    headers: Vec<(String, String)>,
    body_len: usize,
    body: String,
}

impl Response {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn headers_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.headers
            .iter()
            .filter(move |(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

fn split_http(text: &str) -> (&str, &str) {
    match (text.find("\r\n\r\n"), text.find("\n\n")) {
        (Some(a), Some(b)) if b < a => (&text[..b], &text[b + 2..]),
        (Some(a), _) => (&text[..a], &text[a + 4..]),
        (None, Some(b)) => (&text[..b], &text[b + 2..]),
        (None, None) => (text, ""),
    }
}

fn curl(url: &str) -> Result<Response> {
    // -i prints the status line and headers, then the body.
    let out = Command::new("curl")
        .args([
            "-sS",
            "-g",
            "-k",
            "-i",
            "-m",
            "10",
            "-A",
            "Mozilla/5.0 (RedHawk)",
            "-H",
            "Accept: */*",
            url,
        ])
        .output()
        .context("curl not found; install curl")?;
    if !out.status.success() && out.stdout.is_empty() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (head, body) = split_http(text.as_ref());
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    Ok(Response {
        status,
        headers,
        body_len: body.len(),
        body: body.chars().take(65536).collect(),
    })
}

fn add_tech(out: &mut Vec<String>, label: &str) {
    if !out.iter().any(|t| t.eq_ignore_ascii_case(label)) {
        out.push(label.to_string());
    }
}

fn fingerprint(r: &Response) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(server) = r.header("server") {
        add_tech(&mut out, &format!("server: {server}"));
    }
    if let Some(powered) = r.header("x-powered-by") {
        add_tech(&mut out, &format!("x-powered-by: {powered}"));
    }
    for cookie in r.headers_named("set-cookie") {
        let lower = cookie.to_ascii_lowercase();
        for (needle, label) in [
            ("phpsessid", "PHP session"),
            ("jsessionid", "Java session"),
            ("asp.net_sessionid", "ASP.NET session"),
            ("csrftoken", "Django"),
            ("_rails", "Ruby on Rails"),
            ("laravel_session", "Laravel"),
            ("wordpress_", "WordPress"),
        ] {
            if lower.contains(needle) {
                add_tech(&mut out, label);
            }
        }
    }
    let body = r.body.to_ascii_lowercase();
    for (needle, label) in [
        ("wp-content/", "WordPress"),
        ("wp-includes/", "WordPress"),
        ("/_next/static", "Next.js"),
        ("__next_data__", "Next.js"),
        ("ng-version=\"", "Angular"),
        ("data-reactroot", "React"),
        ("drupal.settings", "Drupal"),
        ("sites/default/files", "Drupal"),
        ("/media/jui/", "Joomla"),
        ("laravel_session", "Laravel"),
        ("jquery.min.js", "jQuery"),
        ("jquery-", "jQuery"),
        ("/graphql\"", "GraphQL"),
        ("graphiql", "GraphQL"),
    ] {
        if body.contains(needle) {
            add_tech(&mut out, label);
        }
    }
    out
}

pub fn check(url: &str) -> Result<WebReport> {
    let started = Instant::now();
    let base = url.trim_end_matches('/');
    if !base.starts_with("http://") && !base.starts_with("https://") {
        bail!("url must start with http:// or https://");
    }
    let secure = base.starts_with("https://");

    let root = curl(base).with_context(|| format!("request to {base} failed"))?;
    let server = root.header("server").unwrap_or("unknown").to_string();
    let tech = fingerprint(&root);
    let mut findings = Vec::new();

    if let Some(banner) = root.header("server") {
        if banner.chars().any(|c| c.is_ascii_digit()) {
            findings.push(Finding {
                path: "/".to_string(),
                status: root.status,
                detail: format!("server version disclosed: {banner}"),
            });
        }
    }
    for (name, https_only) in SECURITY_HEADERS {
        if *https_only && !secure {
            continue;
        }
        if root.header(name).is_none() {
            findings.push(Finding {
                path: "/".to_string(),
                status: root.status,
                detail: format!("missing header: {name}"),
            });
        }
    }
    for cookie in root.headers_named("set-cookie") {
        let lower = cookie.to_ascii_lowercase();
        if !lower.contains("httponly") {
            findings.push(Finding {
                path: "/".to_string(),
                status: root.status,
                detail: "cookie without HttpOnly".to_string(),
            });
        }
        if secure && !lower.contains("secure") {
            findings.push(Finding {
                path: "/".to_string(),
                status: root.status,
                detail: "cookie without Secure".to_string(),
            });
        }
    }

    let queue: Mutex<VecDeque<String>> = Mutex::new(CHECKS.iter().map(|s| s.to_string()).collect());
    let hits: Mutex<Vec<Finding>> = Mutex::new(Vec::new());
    let base_ref = &base;
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| loop {
                let path = {
                    let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
                    match q.pop_front() {
                        Some(p) => p,
                        None => break,
                    }
                };
                let target = format!("{base_ref}{path}");
                let Ok(r) = curl(&target) else { continue };
                // 404/403/429 are noise; 200/301/302/500 with content are not.
                if matches!(r.status, 200 | 204 | 301 | 302 | 401 | 500) && (r.status != 200 || r.body_len > 0) {
                    hits.lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(Finding {
                            path,
                            status: r.status,
                            detail: format!("{} bytes", r.body_len),
                        });
                }
            });
        }
    });
    let mut hits = hits.into_inner().unwrap_or_else(|e| e.into_inner());
    hits.sort_by(|a, b| a.path.cmp(&b.path));
    findings.extend(hits);

    Ok(WebReport {
        url: base.to_string(),
        server,
        tech,
        checked: CHECKS.len() + 1,
        findings,
        duration_ms: started.elapsed().as_millis(),
    })
}

/// Threaded directory brute-force over a wordlist (one path per line).
pub fn brute(url: &str, wordlist: &str, threads: usize) -> Result<WebReport> {
    let started = Instant::now();
    let base = url.trim_end_matches('/');
    if !base.starts_with("http://") && !base.starts_with("https://") {
        bail!("url must start with http:// or https://");
    }
    let text = std::fs::read_to_string(wordlist)
        .with_context(|| format!("could not read wordlist {wordlist}"))?;
    let paths: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|l| {
            !l.is_empty() && !l.starts_with('#') && !l.chars().any(|c| c.is_whitespace() || c.is_control())
        })
        .map(|l| format!("/{}", l.trim_start_matches('/')))
        .collect();
    if paths.is_empty() {
        bail!("wordlist {wordlist} has no usable lines");
    }
    let checked = paths.len();

    let queue: Mutex<VecDeque<String>> = Mutex::new(paths.into());
    let hits: Mutex<Vec<Finding>> = Mutex::new(Vec::new());
    let base_ref = &base;
    std::thread::scope(|s| {
        for _ in 0..threads.clamp(1, 128) {
            s.spawn(|| loop {
                let path = {
                    let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
                    match q.pop_front() {
                        Some(p) => p,
                        None => break,
                    }
                };
                let Ok(r) = curl(&format!("{base_ref}{path}")) else {
                    continue;
                };
                if r.status != 404 && r.status != 400 {
                    hits.lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(Finding {
                            path,
                            status: r.status,
                            detail: format!("{} bytes", r.body_len),
                        });
                }
            });
        }
    });
    let mut findings = hits.into_inner().unwrap_or_else(|e| e.into_inner());
    findings.sort_by(|a, b| a.path.cmp(&b.path));

    Ok(WebReport {
        url: base.to_string(),
        server: String::new(),
        tech: Vec::new(),
        findings,
        checked,
        duration_ms: started.elapsed().as_millis(),
    })
}

pub fn format(report: &WebReport) -> String {
    let mut out = format!(
        "{} - {} checks in {} ms, {} findings\n",
        report.url,
        report.checked,
        report.duration_ms,
        report.findings.len()
    );
    if !report.server.is_empty() {
        out.push_str(&format!("server: {}\n", report.server));
    }
    if !report.tech.is_empty() {
        out.push_str(&format!("tech: {}\n", report.tech.join(", ")));
    }
    for f in &report.findings {
        out.push_str(&format!("{:<6} {:<32} {}\n", f.status, f.path, f.detail));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_lf_only_responses() {
        let (head, body) = split_http("HTTP/1.1 200 OK\nServer: nginx\n\nhello");
        assert_eq!(head, "HTTP/1.1 200 OK\nServer: nginx");
        assert_eq!(body, "hello");
    }
}
