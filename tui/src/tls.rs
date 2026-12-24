//! TLS audit: protocol/cipher/certificate details. Uses `openssl` when
//! installed (certificate chain, protocol probes) and falls back to curl for
//! reachability/ALPN so the command still works on a bare Windows box.

use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::io::Write;
use std::process::{Command, Stdio};

#[derive(Serialize, Clone, Debug, Default)]
pub struct ChainLink {
    pub subject: String,
    pub issuer: String,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Certificate {
    pub subject: String,
    pub issuer: String,
    pub not_before: String,
    pub not_after: String,
    pub days_left: Option<i64>,
    pub san: Vec<String>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct TlsReport {
    pub target: String,
    pub host: String,
    pub port: u16,
    pub protocol: Option<String>,
    pub cipher: Option<String>,
    pub alpn: Option<String>,
    pub tls10: Option<bool>,
    pub tls11: Option<bool>,
    pub tls12: Option<bool>,
    pub tls13: Option<bool>,
    pub certificate: Option<Certificate>,
    pub chain: Vec<ChainLink>,
    pub note: Option<String>,
}

/// Split `host[:port]`, accepting `[ipv6]:port`.
pub fn parse_target(target: &str) -> Result<(String, u16)> {
    let t = target.trim();
    if t.is_empty() {
        bail!("usage: redhawk tls <host[:port]>");
    }
    if let Some(rest) = t.strip_prefix('[') {
        let Some((host, tail)) = rest.split_once(']') else {
            bail!("missing `]` in IPv6 target {target:?}");
        };
        let port = match tail.strip_prefix(':') {
            Some(p) => p.parse().context("port must be 1-65535")?,
            None if tail.is_empty() => 443,
            None => bail!("unexpected text after `]` in {target:?}"),
        };
        return Ok((host.to_string(), port));
    }
    match t.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => {
            Ok((host.to_string(), port.parse().context("port must be 1-65535")?))
        }
        _ => Ok((t.to_string(), 443)),
    }
}

fn openssl_available() -> bool {
    Command::new("openssl")
        .arg("version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn run_openssl(host: &str, port: u16, extra: &[&str]) -> Option<(bool, String)> {
    let addr = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let mut cmd = Command::new("openssl");
    cmd.arg("s_client").args(["-connect", &addr]);
    if host.parse::<std::net::IpAddr>().is_err() {
        cmd.args(["-servername", host]);
    }
    let out = cmd
        .args(["-timeout", "5"])
        .args(extra)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    Some((
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).to_string(),
    ))
}

fn probe(host: &str, port: u16, flag: &str) -> Option<bool> {
    let (ok, text) = run_openssl(host, port, &[flag])?;
    if text.trim().is_empty()
        || text.contains("connect:errno")
        || text.contains("Connection refused")
        || text.contains("Connection timed out")
        || text.contains("getaddrinfo")
        || text.contains("Name or service not known")
    {
        return None;
    }
    if ok && text.contains("Cipher is ") && !text.contains("Cipher is (NONE)") {
        return Some(true);
    }
    if text.contains("Cipher is (NONE)")
        || text.contains("handshake failure")
        || text.contains("wrong version number")
        || text.contains("unsupported protocol")
        || text.contains("alert protocol version")
        || text.contains("TLSV1_ALERT_PROTOCOL_VERSION")
    {
        return Some(false);
    }
    None
}

fn parse_chain(text: &str) -> Vec<ChainLink> {
    let mut links = Vec::new();
    let mut current: Option<ChainLink> = None;
    for line in text.lines() {
        let t = line.trim();
        let rest = if t.starts_with("s:") || t.starts_with("i:") {
            t
        } else if let Some((_, r)) = t.split_once(char::is_whitespace) {
            r.trim_start()
        } else {
            continue;
        };
        if let Some(subject) = rest.strip_prefix("s:") {
            if let Some(link) = current.take() {
                links.push(link);
            }
            current = Some(ChainLink {
                subject: subject.trim().to_string(),
                issuer: String::new(),
            });
        } else if let Some(issuer) = rest.strip_prefix("i:") {
            if let Some(link) = current.as_mut() {
                link.issuer = issuer.trim().to_string();
            }
        }
    }
    if let Some(link) = current {
        links.push(link);
    }
    links
}

fn first_pem(text: &str) -> Option<&str> {
    let start = text.find("-----BEGIN CERTIFICATE-----")?;
    let end = text[start..].find("-----END CERTIFICATE-----")? + start + "-----END CERTIFICATE-----".len();
    Some(&text[start..end])
}

fn x509_field(pem: &str, args: &[&str]) -> Option<String> {
    let mut child = Command::new("openssl")
        .arg("x509")
        .args(["-noout"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    child.stdin.as_mut()?.write_all(pem.as_bytes()).ok()?;
    let out = child.wait_with_output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn parse_openssl_dates(dates: &str) -> (String, String, Option<i64>) {
    let mut before = String::new();
    let mut after = String::new();
    for line in dates.lines() {
        if let Some(v) = line.strip_prefix("notBefore=") {
            before = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("notAfter=") {
            after = v.trim().to_string();
        }
    }
    let days = chrono::NaiveDateTime::parse_from_str(&after, "%b %d %H:%M:%S %Y GMT")
        .ok()
        .map(|dt| (dt - chrono::Utc::now().naive_utc()).num_days());
    (before, after, days)
}

fn parse_sans(ext: &str) -> Vec<String> {
    let mut lines = ext
        .lines()
        .skip_while(|l| !l.trim_start().starts_with("X509v3 Subject Alternative Name"))
        .skip(1);
    let mut raw = String::new();
    while let Some(line) = lines.next() {
        if line.trim().is_empty() {
            break;
        }
        if !raw.is_empty() {
            raw.push(',');
        }
        raw.push_str(line.trim());
        match lines.clone().next() {
            Some(next) if !next.trim().is_empty() && next.starts_with(char::is_whitespace) => {}
            _ => break,
        }
    }
    raw.split(',')
        .filter_map(|s| {
            let s = s.trim();
            s.strip_prefix("DNS:")
                .or_else(|| s.strip_prefix("IP Address:"))
                .map(|v| v.trim().to_string())
        })
        .filter(|s| !s.is_empty())
        .collect()
}

fn parse_cert_fields(pem: &str) -> Option<Certificate> {
    let subject = x509_field(pem, &["-subject", "-nameopt", "RFC2253"])?
        .trim_start_matches("subject=")
        .to_string();
    let issuer = x509_field(pem, &["-issuer", "-nameopt", "RFC2253"])?
        .trim_start_matches("issuer=")
        .to_string();
    let dates = x509_field(pem, &["-dates"])?;
    let (not_before, not_after, days_left) = parse_openssl_dates(&dates);
    let san = x509_field(pem, &["-ext", "subjectAltName"]).map(|e| parse_sans(&e)).unwrap_or_default();
    Some(Certificate {
        subject,
        issuer,
        not_before,
        not_after,
        days_left,
        san,
    })
}

fn curl_error(text: &str) -> String {
    text.lines()
        .rev()
        .find(|l| {
            let l = l.to_ascii_lowercase();
            l.contains("certificate problem") || l.contains("certificate verify") || l.starts_with("curl: (")
        })
        .or_else(|| text.lines().rev().find(|l| !l.trim().is_empty()))
        .unwrap_or("connection failed")
        .trim()
        .to_string()
}

fn curl_fallback(host: &str, port: u16, report: &mut TlsReport) {
    let hostpart = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_string()
    };
    let url = if port == 443 {
        format!("https://{hostpart}/")
    } else {
        format!("https://{hostpart}:{port}/")
    };
    let run = |insecure: bool| {
        let mut cmd = Command::new("curl");
        cmd.args(["-sS", "-g", "-v", "--max-time", "10"]);
        if insecure {
            cmd.arg("-k");
        }
        cmd.arg(&url).stdout(Stdio::null()).output()
    };
    match run(false) {
        Ok(o) => {
            let text = String::from_utf8_lossy(&o.stderr);
            parse_curl_output(&text, report);
            if !o.status.success() {
                let err = curl_error(&text);
                let lower = err.to_ascii_lowercase();
                if lower.contains("certificate") {
                    // Report the verification failure, then retry without
                    // verification so protocol/cert fields are still filled.
                    report.note = Some(format!("certificate verification failed: {err}"));
                    if let Ok(o) = run(true) {
                        parse_curl_output(&String::from_utf8_lossy(&o.stderr), report);
                    }
                } else if report.alpn.is_none() && report.certificate.is_none() {
                    report.note = Some(format!("curl probe failed: {err}"));
                }
            }
        }
        Err(_) => report.note = Some("curl not found".to_string()),
    }
}

fn parse_curl_output(text: &str, report: &mut TlsReport) {
    let mut cert: Option<Certificate> = None;
    for line in text.lines() {
        if let Some(v) = line.split("server accepted ").nth(1) {
            report.alpn = Some(v.trim().to_string());
        }
        let t = line.trim().trim_start_matches('*').trim();
        if let Some(v) = t.strip_prefix("SSL connection using ") {
            if let Some((proto, cipher)) = v.split_once(" / ") {
                report.protocol = Some(proto.trim().to_string());
                report.cipher = Some(cipher.trim().to_string());
            }
        }
        if let Some(v) = t.strip_prefix("subject:") {
            cert.get_or_insert_with(Certificate::default).subject = v.trim().to_string();
        } else if let Some(v) = t.strip_prefix("issuer:") {
            cert.get_or_insert_with(Certificate::default).issuer = v.trim().to_string();
        } else if let Some(v) = t.strip_prefix("start date:") {
            cert.get_or_insert_with(Certificate::default).not_before = v.trim().to_string();
        } else if let Some(v) = t.strip_prefix("expire date:") {
            cert.get_or_insert_with(Certificate::default).not_after = v.trim().to_string();
        }
    }
    report.certificate = cert;
}

pub fn audit(target: &str) -> Result<TlsReport> {
    let (host, port) = parse_target(target)?;
    let mut report = TlsReport {
        target: target.to_string(),
        host: host.clone(),
        port,
        ..TlsReport::default()
    };

    if !openssl_available() {
        report.note = Some("openssl not found: certificate and protocol probe results unavailable".to_string());
        curl_fallback(&host, port, &mut report);
        return Ok(report);
    }

    let Some((ok, text)) = run_openssl(&host, port, &[]) else {
        bail!("failed to run openssl s_client for {host}:{port}");
    };
    if text.trim().is_empty()
        || text.contains("connect:errno")
        || (!ok && (text.contains("SSL_connect:error") || text.contains("Cipher is (NONE)")))
    {
        let err = text
            .lines()
            .find(|l| l.contains("connect:errno") || l.contains("SSL_connect:error"))
            .unwrap_or("TLS handshake failed");
        bail!("TLS connection to {host}:{port} failed: {}", err.trim().trim_start_matches("* "));
    }
    for line in text.lines() {
        let t = line.trim();
        if let Some(v) = t.strip_prefix("Protocol") {
            if let Some(p) = v.trim().trim_start_matches(':').split_whitespace().next() {
                report.protocol = Some(p.to_string());
            }
        } else if let Some(v) = t.strip_prefix("Cipher") {
            let c = v
                .trim()
                .trim_start_matches(':')
                .split_whitespace()
                .next()
                .unwrap_or("");
            if !c.is_empty() && c != "(NONE)" {
                report.cipher = Some(c.to_string());
            }
        }
    }
    report.chain = parse_chain(&text);
    if let Some(pem) = first_pem(&text) {
        report.certificate = parse_cert_fields(pem);
    }
    report.tls10 = probe(&host, port, "-tls1");
    report.tls11 = probe(&host, port, "-tls1_1");
    report.tls12 = probe(&host, port, "-tls1_2");
    report.tls13 = probe(&host, port, "-tls1_3");

    // ALPN via curl (openssl s_client output does not always print it).
    curl_fallback(&host, port, &mut report);
    Ok(report)
}

fn proto_label(v: Option<bool>) -> &'static str {
    match v {
        Some(true) => "supported",
        Some(false) => "no",
        None => "unknown",
    }
}

pub fn format(r: &TlsReport) -> String {
    let mut out = format!("target     {}:{} ({})\n", r.host, r.port, r.target);
    if let Some(note) = &r.note {
        out.push_str(&format!("note       {note}\n"));
    }
    out.push_str(&format!(
        "protocol   {}\ncipher     {}\nalpn       {}\n",
        r.protocol.as_deref().unwrap_or("unknown"),
        r.cipher.as_deref().unwrap_or("unknown"),
        r.alpn.as_deref().unwrap_or("(none/unknown)")
    ));
    out.push_str(&format!(
        "versions   tls1.0={} tls1.1={} tls1.2={} tls1.3={}\n",
        proto_label(r.tls10),
        proto_label(r.tls11),
        proto_label(r.tls12),
        proto_label(r.tls13)
    ));
    if let Some(c) = &r.certificate {
        out.push_str(&format!(
            "subject    {}\nissuer     {}\nvalid      {} -> {}{}\n",
            c.subject,
            c.issuer,
            c.not_before,
            c.not_after,
            c.days_left
                .map(|d| format!(" ({d} days left)"))
                .unwrap_or_default()
        ));
        if !c.san.is_empty() {
            out.push_str(&format!("san        {}\n", c.san.join(", ")));
        }
    }
    if !r.chain.is_empty() {
        out.push_str("chain\n");
        for (i, link) in r.chain.iter().enumerate() {
            out.push_str(&format!("  {i} s: {}\n    i: {}\n", link.subject, link.issuer));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_targets() {
        assert_eq!(parse_target("example.com").unwrap(), ("example.com".into(), 443));
        assert_eq!(parse_target("example.com:8443").unwrap(), ("example.com".into(), 8443));
        assert_eq!(parse_target("[2001:db8::1]:443").unwrap(), ("2001:db8::1".into(), 443));
        assert_eq!(parse_target("[2001:db8::1]").unwrap(), ("2001:db8::1".into(), 443));
        assert_eq!(parse_target("2001:db8::1").unwrap(), ("2001:db8::1".into(), 443));
        assert!(parse_target("host:bad").is_err());
    }

    #[test]
    fn parses_openssl_output() {
        let chain = " 0 s:CN = example.com\n   i:C = US, O = DigiCert\n 1 s:C = US, O = DigiCert\n   i:C = US, O = Root\n";
        let links = parse_chain(chain);
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].subject, "CN = example.com");
        assert_eq!(links[1].issuer, "C = US, O = Root");
        let ext = "X509v3 Subject Alternative Name: \n    DNS:example.com, DNS:*.example.com,\n    IP Address:1.2.3.4, email:a@example.com, URI:https://example.com\nX509v3 Basic Constraints: critical\n    CA:FALSE\n";
        assert_eq!(parse_sans(ext), vec!["example.com", "*.example.com", "1.2.3.4"]);
    }

    #[test]
    fn parses_openssl_dates_with_double_space_day() {
        let (_, after, days) = parse_openssl_dates("notBefore=Jan  1 00:00:00 2026 GMT\nnotAfter=Jan  1 00:00:00 2036 GMT\n");
        assert_eq!(after, "Jan  1 00:00:00 2036 GMT");
        assert!(days.is_some());
    }

    #[test]
    fn parses_curl_fallback_output() {
        let text = "* ALPN: server accepted h2\n* Server certificate:\n*  subject: CN = example.com\n*  start date: Jan  1 00:00:00 2026 GMT\n*  expire date: Apr  1 23:59:59 2026 GMT\n*  issuer: C = US; O = Example CA\n* SSL connection using TLSv1.3 / TLS_AES_256_GCM_SHA384\n";
        let mut report = TlsReport::default();
        parse_curl_output(text, &mut report);
        assert_eq!(report.alpn.as_deref(), Some("h2"));
        assert_eq!(report.protocol.as_deref(), Some("TLSv1.3"));
        assert_eq!(report.cipher.as_deref(), Some("TLS_AES_256_GCM_SHA384"));
        let cert = report.certificate.unwrap();
        assert_eq!(cert.subject, "CN = example.com");
        assert_eq!(cert.issuer, "C = US; O = Example CA");
        assert_eq!(cert.not_before, "Jan  1 00:00:00 2026 GMT");
        assert_eq!(cert.not_after, "Apr  1 23:59:59 2026 GMT");
    }
}
