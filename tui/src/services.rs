//! Port/service table derived from nmap's `nmap-services`.
//!
//! The upstream file ranks ports by observed frequency, which is what
//! `nmap --top-ports` uses. Keeping the same table here means the native
//! scanner picks the same ports nmap would, without spawning nmap.

use serde::Serialize;
use std::collections::HashMap;
use std::sync::OnceLock;

/// `name\tport/proto\tfrequency` rows, header lines start with `#`.
const RAW: &str = include_str!("data/nmap-services.tsv");

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Service {
    pub name: &'static str,
    pub port: u16,
    pub proto: &'static str,
    pub frequency: f64,
}

struct Table {
    rows: Vec<Service>,
    by_port: HashMap<(u16, &'static str), usize>,
    top_tcp: Vec<u16>,
    top_udp: Vec<u16>,
}

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(build)
}

fn build() -> Table {
    let mut rows: Vec<Service> = Vec::with_capacity(28_000);
    let mut by_port: HashMap<(u16, &'static str), usize> = HashMap::new();

    for line in RAW.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split('\t');
        let (Some(name), Some(port_proto), Some(freq)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Some((port, proto)) = port_proto.split_once('/') else {
            continue;
        };
        let (Ok(port), Ok(frequency)) = (port.parse::<u16>(), freq.parse::<f64>()) else {
            continue;
        };
        let proto: &'static str = match proto {
            "tcp" => "tcp",
            "udp" => "udp",
            _ => continue,
        };
        // First row wins for a port/proto pair; later aliases add entries but
        // the primary name is what nmap reports first.
        by_port.entry((port, proto)).or_insert(rows.len());
        rows.push(Service {
            name,
            port,
            proto,
            frequency,
        });
    }

    // Frequency order per protocol, highest first, unique ports only.
    let mut top: Vec<(u16, &'static str, f64)> = Vec::new();
    let mut seen: HashMap<(u16, &'static str), f64> = HashMap::new();
    for s in &rows {
        let slot = seen.entry((s.port, s.proto)).or_insert(0.0);
        if s.frequency > *slot {
            *slot = s.frequency;
        }
    }
    for ((port, proto), freq) in seen {
        top.push((port, proto, freq));
    }
    top.sort_by(|a, b| b.2.total_cmp(&a.2));
    let top_tcp = top
        .iter()
        .filter(|(_, p, _)| *p == "tcp")
        .map(|(port, _, _)| *port)
        .collect();
    let top_udp = top
        .iter()
        .filter(|(_, p, _)| *p == "udp")
        .map(|(port, _, _)| *port)
        .collect();

    Table {
        rows,
        by_port,
        top_tcp,
        top_udp,
    }
}

/// Primary service name for a port/protocol, if the table knows it.
pub fn name_for(port: u16, proto: &str) -> Option<&'static str> {
    let t = table();
    let proto: &'static str = if proto.eq_ignore_ascii_case("udp") { "udp" } else { "tcp" };
    t.by_port.get(&(port, proto)).map(|&i| t.rows[i].name)
}

/// Resolve `tcp`/`udp` into the static protocol string used by the table.
pub fn normalize_proto(proto: &str) -> &'static str {
    if proto.eq_ignore_ascii_case("udp") {
        "udp"
    } else {
        "tcp"
    }
}

/// Highest-frequency ports for a protocol, as `nmap --top-ports N` selects them.
pub fn top_ports(count: usize, proto: &str) -> Vec<u16> {
    let t = table();
    let list = if normalize_proto(proto) == "udp" {
        &t.top_udp
    } else {
        &t.top_tcp
    };
    list.iter().copied().take(count).collect()
}

/// Search by port number or service-name substring. Exact port matches first.
pub fn lookup(query: &str) -> Vec<&'static Service> {
    let t = table();
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    if let Ok(port) = q.parse::<u16>() {
        return t
            .rows
            .iter()
            .filter(|s| s.port == port)
            .collect();
    }
    // Prefix matches before substring matches so "ssh" beats "net-ssh".
    let mut prefix: Vec<&Service> = Vec::new();
    let mut contains: Vec<&Service> = Vec::new();
    for s in &t.rows {
        let name = s.name.to_ascii_lowercase();
        if name == q {
            prefix.insert(0, s);
        } else if name.starts_with(&q) {
            prefix.push(s);
        } else if name.contains(&q) {
            contains.push(s);
        }
    }
    prefix.extend(contains);
    prefix
}

pub fn format(services: &[&Service]) -> String {
    if services.is_empty() {
        return "no matching service".to_string();
    }
    let mut out = String::new();
    for s in services {
        out.push_str(&format!(
            "{:<5} {:<4} {:<22} {:.6}\n",
            s.port, s.proto, s.name, s.frequency
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_loads_and_ranks_ports() {
        assert_eq!(name_for(22, "tcp"), Some("ssh"));
        assert_eq!(name_for(443, "tcp"), Some("https"));
        let top = top_ports(5, "tcp");
        assert_eq!(top.len(), 5);
        // 80/443/22 dominate nmap's frequency table.
        assert!(top.contains(&80));
    }

    #[test]
    fn lookup_by_name_and_port() {
        assert!(lookup("ssh").iter().any(|s| s.port == 22));
        assert!(lookup("22").iter().any(|s| s.proto == "tcp"));
        assert!(lookup("").is_empty());
    }
}
