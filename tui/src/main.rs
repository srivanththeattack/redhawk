//! RedHawk - terminal red teaming suite.
//!
//! One nmap-style grammar for both entry points: `redhawk <command> [options]
//! <target...>` from the shell, and the same line typed into the console.

mod c2;
mod cli;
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
use std::io::Write;

fn main() -> Result<()> {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match argv.first().map(String::as_str) {
        None => tui::run(),
        Some("-h" | "--help") => print_text(cli::HELP),
        Some("-V" | "--version") => print_text(&format!("redhawk {}", env!("CARGO_PKG_VERSION"))),
        Some(_) => {
            let (command, _) = cli::route(&argv);
            if command == "tui" {
                return tui::run();
            }
            let text = cli::dispatch(&argv)?;
            print_text(&text)
        }
    }
}

/// Write to stdout, treating a closed pipe (`| head`) as success rather than
/// panicking the way `println!` does.
fn print_text(text: &str) -> Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    let mut out = std::io::stdout().lock();
    let written = if text.ends_with('\n') {
        out.write_all(text.as_bytes())
    } else {
        writeln!(out, "{text}")
    };
    match written {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        Err(e) => Err(e.into()),
    }
}
