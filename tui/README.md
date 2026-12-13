# RedHawk (terminal)

Rust rewrite of the RedHawk red-teaming suite. Single binary, no Electron, no
Node, no Python runtime. Runs as an interactive TUI or as subcommands.

## Install

Windows:

```powershell
cd tui
.\install.ps1
```

macOS / Linux:

```sh
cd tui
./install.sh
```

Both scripts build in release mode, install the binary, and add it to the user
PATH. Open a new terminal afterwards and run `redhawk`.

Alternative, if your Cargo bin directory is already on PATH:

```sh
cargo install --path tui --force
```

Windows note: if the MSVC linker is missing, `install.ps1` installs
`stable-x86_64-pc-windows-gnu` if needed and builds with it. You can force that
toolchain directly:

```powershell
cargo +stable-x86_64-pc-windows-gnu build --release
```

## Commands

```text
redhawk                              interactive TUI
redhawk portscan <target> [--top 1000] [--ports 22,80,443] [--json]
redhawk services <port|name>
redhawk web <url> [--dirs WORDLIST] [--json]
redhawk scan <target> [--profile X]  one nmap scan, text or --json
redhawk recon <target> [--json]      WHOIS + DNS + subdomain sweep
redhawk profiles                     list nmap profiles
redhawk payload <kind> --lhost IP --lport PORT [--out FILE] [--obfuscate base64|reverse]
redhawk msfvenom --lhost IP --lport PORT [--payload P] [--format F] [--out FILE]
redhawk listener --lhost IP --lport PORT [--payload P] [--out FILE]
redhawk exfil <dir> [--out FILE]     bundle, gzip, AES-256-GCM
redhawk exfil <archive> --decrypt [--out FILE]
redhawk c2 [--host H] [--port P] [--token T]
```

Payload kinds: `ps1`, `ps1-enc`, `python`, `bash`, `perl`, `csharp`,
`shellcode` (msfvenom), `msf`, `msf-handler`.

## Interactive console

`redhawk` is a single-pane console in the msfconsole style: output above, one
prompt below. Commands are typed, not selected from panels, so there is no
input mode to switch in or out of.

```text
recon <target>                      whois, DNS, subdomain sweep
ports <target> [top-N]              native connect scan, default 1000
scan <target> [profile]             nmap scan, default `quick`
profiles                            list nmap profiles
web <url> [dirs=wordlist]           nikto-style checks or dir brute-force
payload <kind> <lhost> <lport> [out]
msfvenom <lhost> <lport> [payload] [format] [out]
listener <lhost> <lport> [payload]
exfil <dir> [out]                   gzip + AES-256-GCM bundle
decrypt <archive> [out]
services <port|name>
c2 start [host:port] | stop | status | agents | tasks
c2 run <agent|all> <command>
clear                               clear output
quit                                exit
```

Keys: `Enter` run, `Tab` complete, `Up`/`Down` history, `PgUp`/`PgDn` scroll,
`Esc` clear line, `Ctrl-C` quit, `Ctrl-L` clear output. Long jobs run in a
background thread; the status bar reads `busy` until they finish.

## How the pieces work

- **Recon** — raw WHOIS over TCP/43 with referral following, system-resolver
  A/AAAA records, NS/MX/TXT via `nslookup`, and a 12-thread subdomain sweep
  against a built-in wordlist.
- **Ports** — native threaded connect scan over the `nmap-services` top-ports
  table (same ranking nmap uses). In-process, no child process; banner grab on
  open ports.
- **Scan** — nmap profiles mirroring nmap's own flag sets and NSE categories
  (`default`, `vuln`, `discovery`). XML is parsed with `roxmltree`; multi-host
  reports (CIDR discovery) are all parsed. Scans have a wall-clock timeout
  (`REDHAWK_SCAN_TIMEOUT`, default 1800s). On Windows, if nmap is only present
  in WSL, the scanner falls back to `wsl -e timeout N nmap`.
- **Web** — nikto-derived checks: exposed VCS/env/backup paths, missing
  security headers, cookie flags, version banners. `dirs=wordlist` switches to
  a threaded directory brute-force. Uses the platform `curl`.
- **Payload** — reverse shells, msfvenom command output, and a Metasploit
  `multi/handler` resource script.
- **Exfil** — walks a directory, SHA-256 hashes each file, bundles to JSON,
  gzips, encrypts with AES-256-GCM, writes a `RHX1` container. Key comes from
  `REDHAWK_EXFIL_KEY` (64 hex chars) or `exfil.key` in the data directory.
- **C2** — HTTP listener with mandatory token auth when started from the
  console. `POST /c2/checkin`, `/c2/result`, `/c2/upload`, `GET /api/status`,
  `GET /api/agents`, `GET /api/tasks`, `POST /api/task`. Agent tasks and their
  results are rendered by `c2 tasks`. Upload filenames are reduced to their
  basename and stripped of stream separators before touching disk.

## Data

`%APPDATA%\RedHawk` on Windows, `~/.local/share/RedHawk` on Linux,
`~/Library/Application Support/RedHawk` on macOS. Holds `history.jsonl`,
`exfil.key`, and C2 uploads.

## Why Rust

The slow paths are native now: XML parsing, hashing, compression, encryption,
subdomain resolution, and the C2 listener. No interpreter startup, no IPC
bridge, no renderer process.
