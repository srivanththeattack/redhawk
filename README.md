# RedHawk

Offensive red teaming suite for the terminal. One Rust binary: recon, nmap
scanning, TLS audit, certificate transparency lookup, payload generation,
encrypted exfiltration packaging, and a token-gated C2 listener.

No Electron renderer, no Python runtime, no split panes, no themes, no
kill-chain bar, no team hub.

## Install

Requires Rust and nmap. Recon also uses `nslookup`, `dig`, or `host` when
present. `web`, `ct` and `tls` use `curl`; `tls` uses `openssl` when installed
for certificate/chain/protocol probes and falls back to curl otherwise. On
Windows a linker is required: MSVC Build Tools or the GNU toolchain. The
install scripts build in release mode, place the binary on your PATH, and expose
the `redhawk` command.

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

One grammar, nmap's spelling: `redhawk <command> [options] <target...>`.
Single-dash switches, values glued or separate (`-p22,80`, `-p 22,80`, `-T4`),
`--long` aliases for every option.

```text
redhawk                                  interactive console (prints banner)
redhawk banner                           print the RedHawk banner
redhawk <target>                         native TCP scan, top 1000 ports
redhawk -sV -p 1-1024 <target>           nmap-backed scan (engine switch)
redhawk ports <target> [-p 22,80] [--top N] [-T 0-5]
redhawk scan <target> [-sV -sC -O -sU] [-p SPEC] [--profile X] [--args "..."]
redhawk recon <target>                   WHOIS + DNS + subdomain sweep (--ct adds crt.sh)
redhawk web <url> [-r wordlist]          nikto-style checks / tech fingerprint / dir brute-force
redhawk tls <host[:port]>                TLS protocol/cipher/certificate/chain/ALPN audit
redhawk ct <domain>                      certificate transparency subdomains (crt.sh)
redhawk payload <kind> -l IP -P PORT [-o FILE] [--obfuscate base64|reverse]
redhawk msfvenom [-l IP] [-P PORT] [-p PAYLOAD] [-F FORMAT] [-e ENCODER] [-o FILE] [options]
redhawk msfvenom -L                     list supported/unsupported payloads
redhawk listener -l IP -P PORT [-p PAYLOAD] [-o FILE]
redhawk exfil <dir|archive> [-d] [-o FILE]
redhawk services <port|name>             nmap-services lookup
redhawk profiles                         list nmap profiles
redhawk c2 [host:port] [-l host] [-P port] [-k token]
redhawk run <file.rh>                    run commands from a script file
redhawk config [<key> <value>]           view/set defaults: threads, timeout, timing, top
redhawk completions <bash|zsh|fish|powershell>
redhawk phish [flags]                     RedHawk Phish (evilginx2 fork)
redhawk handler [-p payload] -l <lhost> -P <lport>   native reverse-shell handler
```

Target options: `-p <spec>` (`22,80` · `1-1024` · `-` for all 65535),
`--top <n>`, `-T <0-5>` (thread/timeout template), `-t <threads>`,
`-w <timeout-ms>`, `-r <wordlist>`. Output: `-j/--json`, `-o <file>`.

Scan switches mapped straight to nmap: `-sT -sS -sV -sU -sC -A -O -Pn -sn -f
-n`, plus `--script <category>`, `--profile <id>`, `--args "<raw flags>"`.
`-p` means the **payload name** for `payload`, `msfvenom`, `listener` and
`handler`, matching msfvenom's own flag.

Payload kinds: `ps1`, `ps1-enc`, `python`, `bash`, `perl`, `csharp`,
`shellcode` (msfvenom), `msf` (native C array of the default Windows x64
reverse shell), `msf-handler` (resource script).

## Interactive console

`redhawk` opens an msfconsole-style line console: a `redhawk > ` prompt that
reads one line at a time, no alternate screen and no raw mode, so it also works
over pipes. The console parses the **same grammar as the binary**, so anything
you can run from the shell works as a typed line.

```text
10.0.0.5                            bare target -> native top-1000 scan
-sV -p 1-1024 10.0.0.5              nmap engine switch -> nmap scan
ports 10.0.0.5 -p- -T5              all ports, fastest timing
scan -sV -sC --top 500 10.0.0.5
recon example.com
recon --ct example.com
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
help                                command reference
banner | clear | quit
```

Commands run in the foreground; `c2` listener events print as `[c2] ...` lines
while the prompt waits. `quit` or EOF (Ctrl-Z / Ctrl-D) exits.

### RedHawk Phish

`phish/` is a fork of evilginx2 3.3.0 rebuilt for the suite. `redhawk phish`
(installed binary `redhawk-phish`) launches its console with the same flags,
phishlets and config format; config defaults to `~/.redhawk-phish`, phishlets are looked up
next to the binary, in `$XDG_DATA_HOME/redhawk-phish` (default
`~/.local/share/redhawk-phish`) and in `/usr/share/redhawk-phish`. Upstream ads are gone, TLS leaf certs use ECDSA P-256
instead of RSA-1024, and the per-request hot paths (`patchUrls` body rewriting
and `<script>` injection) are implemented in Rust via cgo: ~29x faster on a
14 KB body, with a fix for `$` expansion in injected scripts. Requires Go and
gcc to build; the installer skips it if either is missing. Details in
`phish/README.md`.

### Metasploit replacement

`msf/` (`redhawk-msf`) ports Metasploit payload generation and a reverse
handler to Rust. A generated catalog covers all 325 upstream
`modules/payloads/singles/*` payloads: **137 are supported natively** and
verified byte-for-byte against Kali `msfvenom` 6.5.9 runs (685 oracle vector
comparisons), and 188 are listed as unsupported with a reason. Supported
payloads include shell reverse/bind/find payloads across Linux, BSD, macOS,
Solaris, Windows, AIX and mainframe, `exec`/`loadlibrary`, `chmod`, `vibrate`,
`say`, `format_all_drives`, and the `cmd/unix`, `cmd/windows`, `firefox`,
`nodejs` and `r` text payloads. `redhawk msfvenom -L` prints the full supported
and unsupported list.

`redhawk msfvenom` accepts `-p <payload>`, `-F <format>`, `-l <lhost>`,
`-P <lport>`, positional `<lhost> <lport>` (or lone `<lport>` for bind
payloads), and payload options `--cmd`, `--exitfunc`, `--tag`, `--shell`,
`--argv0`, `--shellpath`, `--rhost`, `--ahost`, `--cport`, `--scopeid` and
`--dll`. Options the chosen payload does not read are rejected. Formats:
`raw`, `elf`, `exe`, `exe-service`, `dll`, `c`, `csharp`, `python`, `bash`,
`hex`, `base64`; binary formats take `-o <file>`. `exe`, `exe-service` and
`dll` cover both `windows/x64` and 32-bit `windows` payloads using embedded
MinGW loader stubs with an 8 KiB shellcode slot (`exe-service` is a
service-aware host that also runs directly outside the SCM; `dll` runs the
shellcode from a thread on `DLL_PROCESS_ATTACH`). Default format is `exe` for
`windows/x64`, `elf` for Linux x64/x86, `raw` otherwise.

Two Linux staged payloads are supported natively:
`linux/x64/shell/reverse_tcp` and `linux/x86/shell/reverse_tcp`. Their stager
bytes match the Metasploit 6.5.9 layout, and `redhawk handler -p <payload> -l
<lhost> -P <lport>` sends the matching stage to each connection before
bridging the session. The handler is a native listener; `listener` still
prints a Metasploit resource script for meterpreter.

`-e/--encoder` accepts `xor:<byte>` or `rc4:<passphrase>` for `raw` and text
formats. It is a byte transform only: no decoder stub is prepended, binary
containers reject it, and it is not an AV evasion feature. Use it to encode
raw output for a custom loader. Payload templates and loader data come from
[rapid7/metasploit-framework](https://github.com/rapid7/metasploit-framework)
(BSD-3-Clause, `msf/LICENSE.msf`). Details, defaults and caveats in
`msf/README.md`.

### Ports and web checks

The port scanner uses `nmap-services`' frequency ranking, which is exactly what
nmap uses to pick `--top-ports`, so it probes the same ports nmap would. It
runs in-process: a connect sweep with a thread pool, then a separate parallel,
time-boxed banner pass so a silent open service never stalls the sweep. Timing
templates set threads and connect timeout: `-T4` (default) is 1024 threads /
400 ms, `-T5` is 2048 / 150 ms. Multiple targets scan side by side on a shared
thread budget. Use `scan` when you need version detection, NSE, OS
fingerprinting or UDP.

`web` maps to the useful half of nikto: exposed VCS/env/backup paths, missing
security headers, cookie flags and version banners. The report also includes a
technology fingerprint from server/`X-Powered-By` headers, cookie names and
common body markers. `--dirs`/`-r` switches to a threaded directory
brute-force.

### TLS, CT and recon depth

`redhawk tls <host[:port]>` reports negotiated protocol and cipher, certificate
subject/issuer/dates/days-left/SANs, the presented chain, ALPN, and probes for
TLS 1.0/1.1/1.2/1.3 support when `openssl` is installed. Without `openssl` it
falls back to `curl` and reports what curl can see, with a note explaining the
gap. A certificate verification failure in the curl path is reported, then
retried without verification so protocol and certificate fields are still
filled. `redhawk ct <domain>` and `redhawk recon --ct <domain>` query crt.sh for
subdomains from certificate transparency logs; failures are reported, not
hidden.

### Scripts, config and completions

`redhawk run <file.rh>` executes one command per line with `#` comments.
`run`, `quit`, `clear` and `phish` are rejected inside scripts. `redhawk config`
reads or writes `threads`, `timeout` (ms), `timing` (0-5) and `top` defaults in
the data-directory `config` file; explicit flags always win and config values
only apply to commands that accept the option. `redhawk completions
<bash|zsh|fish|powershell>` prints a completion script for the command, option
and shell names. Single-target port scans print throttled progress to stderr
when stderr is a terminal (suppressed for JSON and redirected output).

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

- **Metasploit Framework** — payload templates, offset layouts, script command
  strings, ELF loader templates and option defaults derived from
  [rapid7/metasploit-framework](https://github.com/rapid7/metasploit-framework),
  Copyright Rapid7, Inc., BSD-3-Clause (`msf/LICENSE.msf`). The generated
  catalog in `msf/src/catalog.rs` is produced from and verified against those
  modules. Meterpreter, stagers, stages, adapters, encoders and NOP generators
  are not ported.
- **evilginx2** — `phish/` is a fork of
  [kgretzky/evilginx2](https://github.com/kgretzky/evilginx2) 3.3.0,
  Copyright Kuba Gretzky, BSD-3-Clause (`phish/LICENSE`). Upstream README kept
  as `phish/README.upstream.md`.
- **Nmap** — `tui/src/data/nmap-services.tsv` is derived from nmap's
  `nmap-services` (GPL-2.0-or-later). `redhawk scan` invokes nmap when
  installed and uses its NSE categories; `ports` shares nmap-services' ranking.
- **nikto** — web checks are modelled on nikto's database; no code is copied.
- Payload naming follows Metasploit's payload scheme.

## Legacy Electron backend

`electron/`, `src/`, and `python/` are retained as the porting source. The
Electron GUI is retired and `src/App.tsx` points at the terminal app. The CLI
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
