# RedHawk

Offensive red teaming suite for the terminal. One Rust binary: recon, nmap
scanning, payload generation, encrypted exfiltration packaging, and a
token-gated C2 listener.

No Electron renderer, no Python runtime, no split panes, no themes, no
kill-chain bar, no team hub.

## Install

Requires Rust and nmap. Recon also uses `nslookup`, `dig`, or `host` when
present. On Windows a linker is required: MSVC Build Tools or the GNU
toolchain. The install scripts build in release mode, place the binary on your
PATH, and expose the `redhawk` command.

### Windows

```powershell
git clone https://github.com/srivanththeattack/redhawk.git
cd redhawk\tui
.\install.ps1
```

If the MSVC linker is unavailable, the script installs the GNU toolchain
(`stable-x86_64-pc-windows-gnu`) if needed and builds with it. That toolchain
links through MinGW-w64, so `gcc` must be on PATH (e.g. `scoop install mingw`).

### macOS / Linux

```sh
git clone https://github.com/srivanththeattack/redhawk.git
cd redhawk/tui
./install.sh
```

Or, if `~/.cargo/bin` is already on PATH:

```sh
cargo install --path tui --force
```

Open a new terminal after installing. Verify:

```sh
redhawk --version
redhawk profiles
```

## Commands

```text
redhawk                              interactive TUI
redhawk portscan <target> [--top 1000] [--ports 22,80,443] [--json]
redhawk services <port|name>         nmap-services lookup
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
`shellcode` (msfvenom), `msf` (msfvenom command), `msf-handler` (resource
script).

## Interactive console

`redhawk` opens a single-pane console modelled on msfconsole: one scrolling
output area and one prompt. Every action is a typed command, so there is no
mode switch and no panel state.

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
services <port|name>                nmap-services lookup
c2 start [host:port] | stop | status | agents | tasks
c2 run <agent|all> <command>
clear                               clear output
quit                                exit
```

Keys: `Enter` run, `Tab` complete, `Up`/`Down` history, `PgUp`/`PgDn` scroll,
`Esc` clear the line, `Ctrl-C` quit, `Ctrl-L` clear. Long jobs run in the
background; the status bar shows `busy` until they finish.

Everything the console does is also a subcommand (`redhawk scan ...`), so the
same operations work from scripts.

### Ports and web checks

The port scanner uses `nmap-services`' frequency ranking, which is exactly what
nmap uses to pick `--top-ports`, so it probes the same ports nmap would. It
runs in-process with a thread pool and `connect_timeout`; use it when you want
the open-port list and nothing else. Use `scan` when you need version
detection, NSE, OS fingerprinting or UDP.

`web` maps to the useful half of nikto: exposed VCS/env/backup paths, missing
security headers, cookie flags and version banners. `--dirs` switches to a
threaded directory brute-force.

### Nmap profiles

`quick`, `service`, `default`, `full`, `udp`, `vuln`, `discovery`, `stealth`,
`os`. `default`, `vuln`, and `discovery` map to nmap's own NSE categories, so
the bundled scripts are used directly.

On Windows, SYN and fragment flags are always downgraded to a connect scan.
The `udp` and `os` profiles still need Npcap and an elevated shell. If nmap is
not installed natively, the scan falls back to `wsl -e nmap`.

## Security notes

- C2 started from the console always requires `X-RedHawk-Token`. The token is
  generated per listener and printed. The `redhawk c2` subcommand binds
  `127.0.0.1` by default; it refuses a non-loopback address unless `--token` is
  supplied.
- C2 upload filenames are reduced to a basename and stripped of path/stream
  separators before writing.
- C2 results are accepted only when the task id exists, belongs to the agent
  that reports it, and is still in the `sent` state. Agents authenticate with
  the shared listener token, so this binds a result to the task it names but
  does not distinguish one token-holding agent from another.
- Exfil key: `REDHAWK_EXFIL_KEY` (64 hex chars) or `exfil.key` in the data
  directory. The key is never printed.
- Data directory: `%APPDATA%\RedHawk` (Windows), `~/.local/share/RedHawk`
  (Linux), `~/Library/Application Support/RedHawk` (macOS).

## Attribution

`tui/src/data/nmap-services.tsv` is derived from nmap's `nmap-services`
(GPL-2.0-or-later). Web checks are modelled on nikto's database and payload
naming on Metasploit's payload scheme; no code is copied from either.

## Legacy Electron backend

`electron/`, `src/`, and `python/` are retained as the porting source. The
Electron GUI is retired and `src/App.tsx` points at the terminal app. The TUI
implements the core terminal subset; the remaining Electron panels (MSF,
phishing, evasion, privesc, ops dashboard, terminal, report export) are not
ported and stay in `legacy/renderer/` as reference. `package.json` still builds
an Electron shell, but it is a stub and not the product.

Backend fixes applied there: platform type mismatch, C2 upload traversal and
destination, C2 token redaction and locked config, result ownership, request
body cap, management-API CORS, task-ID fallback, version strings.
Team/collab wiring and the GUI panels were removed.

## Development

```sh
cd tui
cargo build            # debug
cargo build --release  # release
cargo clippy
```

## Legal

RedHawk is a red teaming tool for authorized security testing only. You must
have explicit written permission before using it against any system or
network. Unauthorized access is illegal in most jurisdictions. The author
assumes no liability for misuse or damage.

## License

[GPLv3](LICENSE). If you improve it, share it back.
