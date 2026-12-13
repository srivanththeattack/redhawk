//! RedHawk - terminal red teaming suite.
//!
//! The interactive console is the default entry point. Every console command is
//! also exposed as a non-interactive subcommand so it works from scripts and CI.

mod c2;
mod exfil;
mod nmap;
mod payload;
mod portscan;
mod recon;
mod services;
mod store;
mod tui;
mod webscan;

use anyhow::Result;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "redhawk",
    version,
    about = "RedHawk - offensive red teaming suite (terminal)"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Launch the interactive terminal UI
    Tui,
    /// Run a single nmap scan profile against a target
    Scan {
        target: String,
        #[arg(short, long, default_value = "quick")]
        profile: String,
        #[arg(long)]
        json: bool,
    },
    /// Run recon: whois, DNS, subdomain enumeration
    Recon {
        target: String,
        #[arg(long)]
        json: bool,
    },
    /// List the available nmap scan profiles
    Profiles,
    /// Generate a reverse-shell payload
    Payload {
        /// ps1 | ps1-enc | python | bash | perl | csharp
        kind: String,
        #[arg(long)]
        lhost: String,
        #[arg(long)]
        lport: u16,
        #[arg(short, long)]
        out: Option<String>,
        /// Obfuscate the output: base64 | reverse
        #[arg(long)]
        obfuscate: Option<String>,
    },
    /// Package and encrypt a directory for exfil staging
    Exfil {
        /// Directory to package, or archive path when --decrypt is set
        dir: String,
        #[arg(short, long)]
        out: Option<String>,
        /// Decrypt an archive back to its JSON bundle
        #[arg(long)]
        decrypt: bool,
    },
    /// Start the C2 listener headless
    C2 {
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, default_value_t = 8080)]
        port: u16,
        /// Require this token in the X-RedHawk-Token header
        #[arg(long)]
        token: Option<String>,
    },
    /// Native TCP connect scan using nmap's top-ports frequency table
    Portscan {
        target: String,
        /// Number of top ports from nmap-services
        #[arg(long, default_value_t = 1000)]
        top: usize,
        /// Explicit ports, e.g. 22,80,443 or 1-1024 (overrides --top)
        #[arg(long)]
        ports: Option<String>,
        #[arg(long, default_value_t = 256)]
        threads: usize,
        #[arg(long, default_value_t = 500)]
        timeout_ms: u64,
        #[arg(long)]
        json: bool,
    },
    /// Look up a port or service name in the nmap-services table
    Services {
        query: String,
    },
    /// Nikto-style web checks plus a threaded directory brute-forcer
    Web {
        url: String,
        /// Wordlist for directory brute-forcing (one path per line)
        #[arg(long)]
        dirs: Option<String>,
        #[arg(long, default_value_t = 16)]
        threads: usize,
        #[arg(long)]
        json: bool,
    },
    /// Emit a Metasploit multi/handler resource script
    Listener {
        #[arg(long)]
        lhost: String,
        #[arg(long)]
        lport: u16,
        #[arg(long, default_value = payload::DEFAULT_MSF_PAYLOAD)]
        payload: String,
        #[arg(short, long)]
        out: Option<String>,
    },
    /// Emit the msfvenom command for a payload without running it
    Msfvenom {
        #[arg(long, default_value = payload::DEFAULT_MSF_PAYLOAD)]
        payload: String,
        #[arg(long)]
        lhost: String,
        #[arg(long)]
        lport: u16,
        #[arg(long, default_value = "exe")]
        format: String,
        #[arg(short, long, default_value = "payload.exe")]
        out: String,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        None | Some(Command::Tui) => tui::run(),
        Some(Command::Scan {
            target,
            profile,
            json,
        }) => {
            let p = nmap::profile(&profile)
                .ok_or_else(|| anyhow::anyhow!("unknown profile: {profile} (try `redhawk profiles`)"))?;
            let xml = nmap::run(&target, &p)?;
            let results = nmap::parse_all(&xml)?;
            if json {
                if results.len() == 1 {
                    println!("{}", serde_json::to_string_pretty(&results[0])?);
                } else {
                    println!("{}", serde_json::to_string_pretty(&results)?);
                }
            } else {
                println!("{}", nmap::format_all(&results));
            }
            Ok(())
        }
        Some(Command::Recon { target, json }) => {
            let r = recon::run_all(&target);
            if json {
                println!("{}", serde_json::to_string_pretty(&r)?);
            } else {
                println!("{}", recon::format(&r));
            }
            Ok(())
        }
        Some(Command::Profiles) => {
            for p in nmap::profiles() {
                println!("{:<12} {:<34} {}", p.id, p.args, p.description);
            }
            Ok(())
        }
        Some(Command::Payload {
            kind,
            lhost,
            lport,
            out,
            obfuscate,
        }) => {
            let mut p = payload::generate(&kind, &lhost, lport)?;
            if let Some(method) = obfuscate {
                p = payload::obfuscate(&p, &method)?;
            }
            match out {
                Some(path) => {
                    std::fs::write(&path, &p)?;
                    println!("wrote {path}");
                }
                None => println!("{p}"),
            }
            Ok(())
        }
        Some(Command::Exfil { dir, out, decrypt }) => {
            let path = if decrypt {
                exfil::decrypt(&dir, out.as_deref())?
            } else {
                exfil::package_dir(&dir, out.as_deref())?
            };
            println!("{}", path.display());
            Ok(())
        }
        Some(Command::C2 { host, port, token }) => c2::run_blocking(&host, port, token),
        Some(Command::Portscan {
            target,
            top,
            ports,
            threads,
            timeout_ms,
            json,
        }) => {
            let ports = match ports {
                Some(spec) => portscan::parse_ports(&spec)?,
                None => services::top_ports(top, "tcp"),
            };
            let report = portscan::scan(
                &target,
                &ports,
                threads,
                std::time::Duration::from_millis(timeout_ms.max(50)),
            )?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                print!("{}", portscan::format(&report));
            }
            Ok(())
        }
        Some(Command::Services { query }) => {
            let found = services::lookup(&query);
            print!("{}", services::format(&found));
            Ok(())
        }
        Some(Command::Web {
            url,
            dirs,
            threads,
            json,
        }) => {
            let report = match dirs {
                Some(wordlist) => webscan::brute(&url, &wordlist, threads)?,
                None => webscan::check(&url)?,
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                print!("{}", webscan::format(&report));
            }
            Ok(())
        }
        Some(Command::Listener {
            lhost,
            lport,
            payload,
            out,
        }) => {
            let script = payload::msf_handler(&payload, &lhost, lport)?;
            match out {
                Some(path) => {
                    std::fs::write(&path, &script)?;
                    println!("wrote {path}");
                }
                None => print!("{script}"),
            }
            Ok(())
        }
        Some(Command::Msfvenom {
            payload: name,
            lhost,
            lport,
            format,
            out,
        }) => {
            println!("{}", payload::msfvenom_command(&name, &lhost, lport, &format, &out)?);
            Ok(())
        }
    }
}
