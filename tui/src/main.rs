//! RedHawk - terminal red teaming suite.
//!
//! One nmap-style grammar for both entry points: `redhawk <command> [options]
//! <target...>` from the shell, and the same line typed into the console.

mod c2;
mod cli;
mod console;
mod exfil;
mod nmap;
mod payload;
mod portscan;
mod recon;
mod services;
mod store;
mod tls;
mod webscan;

use anyhow::Result;
use std::io::Write;

fn main() -> Result<()> {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match argv.first().map(String::as_str) {
        None => console::run(),
        Some("-h" | "--help") => print_text(cli::HELP),
        Some("-V" | "--version") => print_text(&format!("redhawk {}", env!("CARGO_PKG_VERSION"))),
        Some("phish") => match run_phish(&argv[1..]) {
            Ok(code) if code != 0 => std::process::exit(code),
            Ok(_) => Ok(()),
            Err(e) => Err(e),
        },
        Some(_) => {
            let text = cli::dispatch(&argv)?;
            print_text(&text)
        }
    }
}

/// Run the bundled RedHawk Phish binary (evilginx2 fork) next to this one,
/// passing args straight through with inherited stdio. Returns its exit code.
pub(crate) fn run_phish(args: &[String]) -> Result<i32> {
    let name = if cfg!(windows) {
        "redhawk-phish.exe"
    } else {
        "redhawk-phish"
    };
    let exe = std::env::current_exe()?
        .parent()
        .map(|d| d.join(name))
        .unwrap_or_else(|| name.into());
    if !exe.exists() {
        anyhow::bail!(
            "redhawk-phish not found at {}; build phish/ or rerun the installer",
            exe.display()
        );
    }
    let status = std::process::Command::new(&exe).args(args).status()?;
    Ok(status.code().unwrap_or(1))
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
