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

fn main() -> Result<()> {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match argv.first().map(String::as_str) {
        None => return tui::run(),
        Some("-h" | "--help") => println!("{}", cli::HELP),
        Some("-V" | "--version") => println!("redhawk {}", env!("CARGO_PKG_VERSION")),
        Some(_) => {
            let (command, _) = cli::route(&argv);
            if command == "tui" {
                return tui::run();
            }
            let text = cli::dispatch(&argv)?;
            if text.ends_with('\n') {
                print!("{text}");
            } else if !text.is_empty() {
                println!("{text}");
            }
        }
    }
    Ok(())
}
