# RedHawk (terminal)

Rust rewrite of the RedHawk red-teaming suite. Single binary, no Electron, no
Node, no Python runtime. Runs as an interactive line console or as subcommands.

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

One nmap-style grammar for the binary and the console:
`redhawk <command> [options] <target...>`. Values glue or separate
(`-p22,80` = `-p 22,80`), `-p-` means all 65535 ports, and every option has a
`--long` alias.

```text
redhawk                                  interactive console (prints banner)
redhawk banner                           print the RedHawk banner
redhawk <target>                         native TCP scan, top 1000 ports
redhawk -sV -p 1-1024 <target>           nmap-backed scan
redhawk ports <target> [-p 22,80] [--top N] [-T 0-5]
redhawk scan <target> [-sV -sC -O -sU] [-p SPEC] [--profile X] [--args "..."]
redhawk recon <target> [--ct]
redhawk web <url> [-r wordlist]
redhawk tls <host[:port]>
redhawk ct <domain>
redhawk payload <kind> -l IP -P PORT [-o FILE] [--obfuscate base64|reverse]
redhawk msfvenom [-l IP] [-P PORT] [-p PAYLOAD] [-F FORMAT] [-e ENCODER] [-o FILE] [options]
redhawk msfvenom -L                    list supported/unsupported payloads
redhawk listener -l IP -P PORT [-p PAYLOAD] [-o FILE]
redhawk exfil <dir|archive> [-d] [-o FILE]
redhawk services <port|name>
redhawk profiles
redhawk c2 [host:port] [-l host] [-P port] [-k token]
redhawk run <file.rh>
redhawk config [<key> <value>]
redhawk completions <bash|zsh|fish|powershell>
redhawk phish [flags]                    RedHawk Phish (evilginx2 fork)
redhawk handler [-p payload] -l <lhost> -P <lport>   native reverse-shell handler
```

`redhawk phish` execs `redhawk-phish` from the same directory (see
`../phish/README.md`).

Target options: `-p`, `--top`, `-T` (thread/timeout template), `-t` threads,
`-w` timeout-ms, `-r` wordlist. Output: `-j/--json`, `-o <file>`.
Scan switches go straight to nmap: `-sT -sS -sV -sU -sC -A -O -Pn -sn -f -n`,
`--script`, `--profile`, `--args`. `-p` is the payload name for `payload`,
`msfvenom`, `listener` and `handler`, as in msfvenom itself.

Payload kinds: `ps1`, `ps1-enc`, `python`, `bash`, `perl`, `csharp`,
`shellcode` (msfvenom), `msf` (native C array), `msf-handler`.

`msfvenom` covers 137 of 325 upstream singles payloads plus 2 Linux staged
shell payloads; `-L` lists supported, staged and unsupported entries with
reasons. Payload options: `--cmd`, `--exitfunc`, `--tag`, `--shell`, `--argv0`,
`--shellpath`, `--rhost`, `--ahost`, `--cport`, `--scopeid`, `--dll`,
`-e/--encoder xor:<byte>|rc4:<passphrase>` (byte transform for raw/text
formats only; no decoder stub, not AV evasion). Options the chosen payload does
not read are rejected. Binary formats (`raw`, `elf`, `exe`, `exe-service`,
`dll`) require `-o`; `exe`/`exe-service`/`dll` support windows/x64 and 32-bit
windows; `-l`/`-P` are omitted when the payload does not need them (bind
payloads, constants). Default format: `exe` for `windows/x64`, `elf` for Linux
x64/x86, `raw` otherwise. `handler -p linux/x64/shell/reverse_tcp` (or x86)
sends the matching stage on connect. Details in `../msf/README.md`.

## Interactive console

`redhawk` opens an msfconsole-style line console: a `redhawk > ` prompt reading
one line at a time, no alternate screen. It parses the same grammar as the
binary.

```text
10.0.0.5                            bare target -> native top-1000 scan
-sV -p 1-1024 10.0.0.5              nmap engine switch -> nmap scan
ports 10.0.0.5 -p- -T5              all ports, fastest timing
scan -sV -sC --top 500 10.0.0.5
recon example.com
web https://lab.local -r words.txt
tls example.com
ct example.com
payload bash -l 10.0.0.5 -P 4444
exfil C:\loot -o loot.enc
services 445
run recon.rh
config threads 512
c2 start 127.0.0.1:8080 | stop | status | agents | tasks
c2 run <agent|all> <command>
help | clear | quit
```

Commands run in the foreground; `c2` listener events print as `[c2] ...` lines
while the prompt waits. `quit` or EOF exits.

## How the pieces work

- **Recon** — raw WHOIS over TCP/43 with referral following, system-resolver
  A/AAAA records, NS/MX/TXT via `nslookup`, and a 12-thread subdomain sweep
  against a built-in wordlist. `--ct` / `ct` adds crt.sh certificate
  transparency subdomains via `curl`.
- **TLS** — `tls` uses `openssl s_client`/`x509` for protocol probes, cipher,
  certificate fields, SANs, chain and ALPN; without `openssl` it falls back to
  curl and reports the reduced result with a note.
- **Ports** — native threaded connect scan over the `nmap-services` top-ports
  table (same ranking nmap uses). In-process, no child process; sweep and
  banner grab are separate phases, banners run in parallel with a 300 ms cap,
  and multiple targets share the thread budget. Single-target terminal runs
  print throttled progress to stderr (suppressed for JSON or redirected output).
- **Scripts/config** — `run <file.rh>` executes one command per line with `#`
  comments. `config` stores `threads`, `timeout`, `timing`, `top` in the data
  directory; explicit flags override config, and config only applies to
  commands that accept the option. `completions` prints scripts for bash, zsh,
  fish or PowerShell.
- **Scan** — one nmap invocation built from the switches you pass (`-sV`,
  `-sU`, `-p`, `-T`), or from a named profile. XML is parsed with `roxmltree`;
  multi-host reports (CIDR discovery) are all parsed. Scans have a wall-clock
  timeout (`REDHAWK_SCAN_TIMEOUT`, default 1800s). On Windows, if nmap is only
  present in WSL, the scanner falls back to `wsl -e timeout N nmap`.
- **Web** — nikto-derived checks: exposed VCS/env/backup paths, missing
  security headers, cookie flags, version banners, and a technology
  fingerprint (server, `X-Powered-By`, cookies, body markers). `-r wordlist`
  switches to a threaded directory brute-force. Uses the platform `curl`.
- **Payload** — reverse shells, native `msfvenom` replacement (shellcode,
  ELF/EXE, text formats), a native reverse handler, and a Metasploit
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
`config`, `exfil.key`, and C2 uploads.

## Why Rust

The slow paths are native now: XML parsing, hashing, compression, encryption,
subdomain resolution, and the C2 listener. No interpreter startup, no IPC
bridge, no renderer process.
