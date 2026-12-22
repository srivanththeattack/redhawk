# Changelog

All notable changes to RedHawk are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

---

## [0.5.0] — 2026-12-22

### Added
- **Native Metasploit subset** (`msf/`, `redhawk-msf`): payload generation and
  reverse handler in Rust, no Ruby/Metasploit install and no subprocess.
  - `redhawk msfvenom` now generates shellcode/ELF/EXE itself for eight
    Metasploit payload names (`linux/x64|x86/shell_reverse_tcp|bind_tcp`,
    `windows/x64|/shell_reverse_tcp|bind_tcp`). Formats: `raw`, `elf`, `exe`
    (windows/x64), `c`, `csharp`, `python`, `bash`, `hex`, `base64`.
    Default: `windows/x64/shell_reverse_tcp`, format `exe` for `windows/x64`
    payloads, `raw` for 32-bit Windows payloads (no exe wrapper for those),
    `elf` for Linux ones. Binary formats (`raw`, `elf`, `exe`) require
    `-o <file>`; bind payloads do not need `-l`.
  - `redhawk handler -l <lhost> -P <lport>`: native reverse-shell listener,
    bridges sessions to the terminal; `-l` must be a local IP (`0.0.0.0` for
    all interfaces). `listener` still prints the Metasploit resource script
    for meterpreter users.
- Payload byte templates ported verbatim from rapid7/metasploit-framework
  (BSD-3-Clause, `msf/LICENSE.msf`); ELF loader templates from its
  `data/templates/`. EXITFUNC is patched to upstream's default (`process` →
  `ExitProcess`). EXE output uses a MinGW-built 8 KiB-slot loader stub.
- `msf/README.md` documents coverage, formats and the meterpreter exclusion.

### Changed
- `payload msf` now emits a C array of the default Windows x64 reverse shell
  instead of a command to run elsewhere.

### Verified
- Generated Windows x64 EXE connects back to a local listener and spawns
  `cmd.exe`; `redhawk handler` bridged the session both directions.
- 8 crate tests plus the 13 RedHawk tests pass; clippy clean.

---

## [0.4.0] — 2026-12-20

### Added
- **RedHawk Phish** (`redhawk phish`, `phish/`): fork of evilginx2 3.3.0 in the
  suite. Same phishlets, console and config; config dir is `~/.redhawk-phish`,
  upsell banners removed, module path `github.com/srivanththeattack/redhawk/phish`.
- Rust `phishcore` staticlib (cgo) replaces the proxy hot paths:
  `patchUrls` (both URL passes over response bodies, query values and POST
  fields) and `injectJavascriptIntoBody`. URL patterns compiled once per
  process. Benchmark: 0.29 ms vs 8.3 ms on a 14 KB body (Go heap allocs 4 vs 837).
- Installers build and install `redhawk-phish` plus phishlets/redirectors when
  Go and gcc are present.

### Fixed / Improved (phish fork)
- Injected scripts and OpenGraph meta tags are inserted literally; upstream's
  `ReplaceAllString` expanded `$1`, `$name` and `${name}` in them (JS `$el`
  vanished, `Win $100` became the match).
- Per-request regex compiles removed: `/s/` routes, JSON/form content-type
  checks, OpenGraph `<head>` injection, and cached phishlet `sub_filters` /
  lure user-agent filters.
- TLS leaf certificates use ECDSA P-256 instead of RSA-1024 (faster to mint,
  stronger); existing RSA CA still signs them. `tlsCache` is now mutex-guarded
  (concurrent first-time handshakes could crash the map).
- `core/rustbridge_test.go` checks the Rust rewriter against the original Go
  implementation and the injector against the old regex behavior.

---

## [0.3.1] — 2026-12-20

### Changed
- **TUI removed.** `redhawk` with no arguments now opens a plain line console
  (`redhawk > ` prompt, stdin loop) instead of a full-screen ratatui interface.
  `ratatui` and `crossterm` are gone; the `tui` command no longer exists.
  `clear`, `help`, `quit`, EOF and the stateful `c2` subcommands still work;
  C2 listener events print as `[c2] ...` lines from a background thread.
- **Faster native port scan.** The connect sweep no longer grabs banners
  inline: banners run in a second phase, in parallel, with a 300 ms cap, so a
  silent open port cannot hold a worker thread for the read timeout. Timing
  templates raised: `-T4` is 1024 threads / 400 ms (was 256 / 500), `-T5` is
  2048 / 150 ms (was 512 / 200), `-T3` is 256 / 500 ms, `-T2` is 64 / 1000 ms.
  Multiple targets scan in parallel on a shared thread budget.
  Loopback top-1000: ~0.77 s at default (was ~2.1 s), ~0.53 s at `-T5`;
  `-p-` full range: ~8 s at `-T5` (was ~27 s).

---

## [0.3.0] — 2026-12-13

### Added
- **Native port scanner** (`redhawk ports`, or a bare `redhawk <target>`). Uses the frequency ranking from nmap's `nmap-services` so it probes the same `--top-ports` set, but runs in-process with a thread pool and `connect_timeout`. No nmap spawn, no XML round-trip. Banners are grabbed on open ports.
- `redhawk services <port|name>`: lookup against the embedded `nmap-services` table (27k port/protocol rows).
- **Web checks** (`redhawk web`): nikto-derived exposed-path, header, cookie and version-banner checks, threaded; `-r wordlist` for directory brute-force.
- **Metasploit helpers**: `redhawk msfvenom` prints the `msfvenom` invocation; `redhawk listener` writes a `multi/handler` resource script; payload kinds `msf` and `msf-handler`.
- Scan switches mapped to nmap (`-sV`, `-sU`, `-sC`, `-O`, `-A`, `-Pn`, `-sn`, `--script`) so `redhawk -sV -p 1-1024 <host>` needs no profile.
- `-p-` scans all 65535 ports; `-T 0-5` sets threads and connect timeout.

### Changed
- **nmap-style grammar.** `redhawk <command> [options] <target...]` with
  single-dash switches (`-p`, `-T`, `-sV`, `-Pn`), glued values (`-p22,80`,
  `-p-`, `-T4`) and `--long` aliases. A bare target defaults to the native
  port scan; any nmap engine switch routes to the nmap-backed scan. The
  console parses the same grammar instead of its own argument order.
- **Console interface.** The tabbed TUI is replaced by an msfconsole-style
  single prompt: type `recon`, `ports`, `scan`, `web`, `payload`, `exfil`, `c2`
  directly. No input mode to enter or leave, Tab completes commands, Up/Down
  recall history. Same operations remain available as subcommands.
- `clap` removed; the parser is ~200 lines of `cli.rs` shared by both entry
  points, so console and shell can no longer drift apart.
- Top-1000 loopback sweep: ~1.9s in-process (was an nmap process plus parsing).

### Fixed
- Installers check for Rust first and fail with an actionable message; `install.ps1` verifies a MinGW linker before choosing the GNU toolchain, broadcasts the PATH change so new terminals see it, and keeps `REG_EXPAND_SZ`.
- Electron C2 refuses a non-loopback bind without a token, compares tokens in constant time, drops the `taskId:"0"` fallback, and never overwrites same-millisecond uploads.
- Exfil: symlinked directory cycles are skipped instead of aborting the bundle; key creation is `create_new` on every platform; default output names get a numeric suffix instead of overwriting.
- nmap WSL fallback runs under `timeout`, so a killed wrapper no longer leaves nmap running inside WSL.
- TUI C2 result preview marks truncated output.
- Console: scroll limit uses wrapped rows (long lines no longer push output out of reach); `shellcode` generation runs off the UI thread; the busy flag clears via RAII even if a job panics; command history no longer skips entries after `Esc`; `c2 run` refuses ambiguous prefixes, strips surrounding quotes and accepts `[::1]`; `ports` rejects a non-numeric top-N; `listener`/`msfvenom` reject whitespace in payload/format/output.
- Long engine switches (`--service`, `--udp`, `--discovery`, `--profile`, `--args`, ...) route to the nmap scan like their short forms instead of being dropped by the native scanner; options a command does not read (`ports -l`, `ports -d`) are errors rather than silent no-ops.
- `scan` keeps a default scan type (`-sT` on Windows, `-sS` elsewhere) and `-T4` once any flag is supplied, and applies the Windows raw-socket rewrite to `--profile` args again.
- A discovery scan that finds nothing returns `no hosts up` instead of exiting 1.
- Multi-target `ports` keeps completed reports when one target fails to resolve (JSON mode still refuses partial output).
- Console `c2` parses flags: `c2 start -l host -P port -k token` works, and `c2 ::1` is rejected instead of parsed as port 1.
- `lhost` is validated (hostname/IP characters only) before it reaches msfvenom lines, handler scripts or shell payloads.
- `--args` also rejects `-iR`/input flags and local `.nse` script paths.
- Console scroll resets on new output and on `Ctrl-L`; Tab completes aliases and options; job busy guard is held by the worker thread, so jobs no longer overlap.
- `redhawk quit`/`clear` exit 0; piping to `head` no longer panics on a closed stdout.

---

## [0.2.0] — 2026-12-08

### Changed
- **Terminal rewrite.** RedHawk is now a Rust TUI and CLI (`tui/`). Single binary; no Electron renderer, Node, or Python runtime for the core paths.
- Native implementations for nmap XML parsing, WHOIS (TCP/43 with referrals), threaded subdomain enumeration, payload generation, exfil packaging (gzip + AES-256-GCM), and the C2 listener.
- Install scripts (`install.ps1`, `install.sh`) build, install, and add `redhawk` to PATH.
- Electron GUI retired; `src/App.tsx` now points at the terminal app. GUI components moved to `legacy/renderer/`.
- The TUI implements the core five-panel subset. MSF, phishing, evasion, privesc, ops dashboard, terminal, and report export are not ported; they remain under `legacy/renderer/` as reference.

### Removed
- Team/collaboration hub, IPC handlers, preload methods, and declarations.
- Split panes, settings panel, theme picker, kill-chain bar, and their state.
- Collab REST routes from the C2 server.

### Fixed
- `getMetasploitSearchPaths` return type mismatch (`path` vs `p`) that broke `npm run typecheck`.
- C2 results are now readable from the TUI: added `GET /api/tasks`, and the panel renders agents, tasks, and results.
- C2 result spoofing: a result must match both the task and its owning agent, and is only accepted while the task is `sent`.
- C2 listener: connection cap, write timeout, bounded task log, offline-agent reaping, poison-tolerant locking, and a length-hiding token comparison.
- C2 uploads: basename sanitisation plus NTFS stream and reserved-name handling; no absolute path in the response.
- C2 refuses a non-loopback bind without a token.
- nmap: all `<host>` elements are parsed (CIDR discovery no longer truncated), targets beginning with `-` are rejected, and scans have a wall-clock timeout (`REDHAWK_SCAN_TIMEOUT`).
- Recon: partial WHOIS responses are kept on timeout; subdomain lookups have a timeout and abort after repeated resolver failures.
- Exfil: symlinked files are followed, bundle size is capped, and decryption no longer overwrites the previous bundle.
- Payload: `ps1` now emits the plain script; `ps1-enc` the encoded command. Broken `xor`/`split` obfuscation removed.
- Electron C2: the token is never serialized, auth/listener settings are locked while running, `/api/*` no longer sends wildcard CORS, results require task ownership, request bodies are capped, uploads go to `userData`, and `completedAt` is set on completion only.
- Electron `c2-start` returns the redacted config; the dead `c2-event` channel and stale `runGoogleDork` declaration are gone.
- Install: `install.sh` writes the correct rc file for bash/zsh/fish and appends once; `install.ps1` installs the GNU toolchain when needed and preserves PATH as `REG_EXPAND_SZ`.
- Version drift: `package.json` and the op report both resolve 0.2.0 (`app.getVersion()`).
- `tui/target/` is ignored by git.
- `dependency.ts` passed a boolean to `execSync`'s `shell` option, which broke
  `npm run build:electron`; the option is removed (Node uses the platform shell
  by default).

---

## [0.1.6] — 2026-07-15

### Added

#### Full Dependency Auto-Installer (6 tools)
- **Nmap** — silent installer download from nmap.org
- **Python 3** — embedded runtime via download script
- **Node.js** — winget → Chocolatey → download page fallback
- **Evilginx2** — WSL-aware installer script
- **Metasploit** — standard path detection + installer script
- **WSL** — `wsl --install` with automatic detection

#### Live Dependency Health in StatusBar
- New dependency indicator in the footer — green dot when all tools present, pulsing amber dot when missing
- Click the indicator to auto-install all missing dependencies
- Shows count of missing tools at a glance

#### NSIS Installer Dependency Check
- During Windows installation, prompts user: *"Check and install missing tools now?"*
- Runs full dependency check in silent mode as part of setup
- Feedback shown in the installer's detail log

### Changed
- **install-deps.ps1** completely rewritten — now covers all 6 tools with admin detection, per-tool confirmation, and winget/choco/fallback chains
- **DependencyChecker.installAll()** now installs node.js and WSL in addition to existing tools
- **package.json** version bumped to 0.1.6

---

## [0.1.5] — 2026-07-14

### Added

#### Team Collaboration Hub
- **New Team tab** with 4 sub-tabs: Live Feed, Findings, Notes, Target Coordination
- Shared activity feed — scans, exploits, payloads, C2 actions broadcast in real-time to all connected members
- Shared findings with severity (Low → Critical) and status (Open → In Progress → Confirmed) workflow
- Per-target notes visible to the entire team with filtering
- Target coordination pool — check-out targets to claim them, release when done, set status
- Members auto-assigned colors from an 8-color palette; stale members (5min timeout) filtered out
- Dual-mode connection: use local IPC (same machine) or remote HTTP (team members connect via C2 server URL)
- C2 URL auto-detection when local server is running — click to connect
- Connection status indicator (green/red dot)
- Helpful tips in every empty sub-tab explaining the workflow
- All data persisted to disk (`userData/collab/*.json`)

#### Malleable C2 Profiles
- 4 built-in profiles: **default**, **cs-like** (fake Apache/PHP headers, `/jquery-3.6.0.min.js` check-in), **minimal** (single `/api` endpoint, `curl` UA), **onedrive** (O365 Graph API mimic)
- Profile selector + JSON editor in C2Panel — edit URIs, response headers, status codes, user-agent
- Profile CRUD via IPC (list, get, save, save as new)
- C2 server dynamically routes agent callbacks to profile-defined endpoints
- Beacon generator post-processes all 10 agent types to use profile URIs instead of hardcoded paths
- Custom HTTP response headers + status codes from profile definition

#### Beacon Generator Rewrite
- All 10 agent types (Python, PowerShell, PS-AMSI, Batch, Bash, SH, C#, VBA, Nim, Rust) rewritten with:
  - Configurable sleep interval, random jitter, kill date
  - Proper task ID tracking (no more hardcoded `"taskId":"0"`)
  - Profile URI injection via post-processing

#### 10 New Phishlet Templates
- dropbox, adobe, outlook, yahoo, whatsapp, telegram, reddit, paypal, stackoverflow — plus the existing set

#### Custom Payload & Phishlet Import
- **Import Payload** button in PayloadPanel — opens file dialog for `.ps1/.py/.cs/.txt`, displays content in output area
- **Import Phishlet** button in PhishingPanel — imports `.yaml/.yml/.txt` files, copies to phishlets directory, auto-refreshes list

#### 3 New Recon Scans
- **IP Geolocation** — resolves domain, queries ip-api.com for location data
- **Reverse DNS** — Node.js `dns.reverse` lookup
- **Port Health** — TCP connectivity test with 5s timeout via Node.js `net` module

#### Dependency Checker Enhancements
- All check methods return `DepDetail` objects (`installed`, `version?`, `path?`, `detail?`)
- **msfRunning** TCP connectivity test (`127.0.0.1:55553`, 3s timeout)
- **WSL distro detection** — lists available distros, warns if none found
- **Evilginx WSL-aware check** — tries Ubuntu/Debian/kali-linux explicitly before default

#### HTTPS C2 Support
- SSL cert/key file picker in C2Panel using native OS file dialog
- `dialog-open-file` IPC handler for generic file picking
- Full HTTPS listener support in C2 server

#### Keyboard Shortcut
- **Ctrl+Tab / Ctrl+Shift+Tab** to cycle tabs — respects custom tab order from Settings

### Fixed

#### Tab Order Migration — New Tabs No Longer Invisible
- Both `App.tsx` and `SettingsPanel.tsx` now merge missing tab IDs into saved `redhawk_tab_order` instead of replacing it
- Previously, a saved tab order from an older version would permanently hide newly added tabs (like `team`)

#### Exfil Panel Collection Type Selector
- Was using an invisible state variable — replaced with a proper `<select>` dropdown offering 4 collection types
- Selected type controls which config fields are visible
- DNS type prompts for exfiltration domain

#### UI Polish
- **No more emoji icons** — every tab icon, button icon, and UI element uses clean SVG icons (2px stroke, `currentColor`, 16px)
- **Active tab text** is now white on red background (was invisible red-on-red)
- **All `<select>` elements** no longer clip text — removed fixed `h-8`/`h-9` constraints, use `py-1.5`, explicit `text-gray-100` on `<option>` elements
- **Custom RedHawk logo** — Canva-designed hawk icon in taskbar, title bar, installer, and desktop shortcut

### Changed

- **SettingsPanel** tab order now handles drag-and-drop with arrow key fallback
- **StatusBar** enhanced with operation context, C2 health dot (polled 5s), scan progress bar, target hostname
- **Compact Mode**, **Split Panes**, **Status Bar** toggles all affect UI immediately (not just localStorage)
- **Live Output** toggle removed (user deemed it redundant)
- Collab hub integrated into C2 server — REST API available at `/api/collab/*` on C2 port; no separate process

---

## [0.1.3] — 2026-07-13

### Added

#### First-Run Quick Start Guide
- New users see a dismissable welcome guide in the Recon tab with 3 steps: enter a target, hit Launch Scan, explore tabs
- Target is pre-filled with `example.com` on first launch so users can immediately scan
- Guide auto-dismisses after the first scan, with a "Got it" button
- First-run state persisted in localStorage (`redhawk_first_run`)

#### Proper README
- Complete rewrite with badges, feature table, install instructions, quick start guide, and legal disclaimer
- Covers all 5 tabs, split panes, kill chain, operations, themes, and scan modes

### Fixed

#### Evilginx2 Check No Longer Freezes the UI
- Replaced `execSync` with async `exec` in `evilginxManager.checkAvailability()`
- Previously, the synchronous `execSync('wsl which evilginx2', { timeout: 5000 })` blocked Electron's main process for up to 5 seconds, making the entire app unresponsive during the availability check
- Tab switching and all other UI interactions now work while the check runs in the background

#### Kill Chain — Removed "Dorking" Phase
- Removed the `dorking` entry from the kill chain — the chain now shows: Reconnaissance → Exploitation → Phishing → C2 → Exfiltration
- Updated `KillChainPhaseId` type, default state, and kill chain bar UI

### Changed
- Added `author` field to `package.json` (fixes electron-builder warning)

---

## [0.1.1] — 2026-07-12

### Added

#### Operations System
- **Operations** as a project grouping layer — targets, scans, and activity are all associated with an active operation
- Full CRUD: create, switch, archive, and delete operations
- Auto-association: scanning a target automatically links it to the current operation
- **Comprehensive Operation Report**: one-click HTML export covering all targets, scan results, and activity across the whole op
- Operations persisted to `redhawk-operations.json` in the user data directory

#### Multi-Windowing (Split Panes)
- Side-by-side pane splitting — hover a tab and click `>` to open it in a second pane
- Draggable dividers with resize handles between panes
- Tab cycle button (`↻`) rotates tabs in-place within a pane
- Collapse button returns to single-pane view
- Layout state persisted to `localStorage` (key: `redhawk_split_layout`)
- `ReconContent` extracted as its own component so each pane gets independent scroll state and section tracking

#### Theme System
- 5 themes: Dark, Light, Dracula, Nord, Monokai
- Theme picker in the header with color swatches
- Themes applied at runtime via CSS variables — no rebuild required
- Theme preference persisted in `localStorage`

#### Kill Chain
- Kill chain bar now tracks real phase status across all tabs
- Phases: Reconnaissance → Dorking → Exploitation → Phishing → C2 → Exfiltration
- `recon` phase auto-completes on scan finish; active tab's phase marked as `active`
- Progress bar updates dynamically as phases complete
- State managed through Zustand store (`KillChainState`) exposed via `useScan` hook

#### Stealth & Hyper Scan Modes
- **Stealth Scan** (`-sS -T2 -f`): slower, less detectable port scan
- **Hyper Scan** (`-T5 -A`): aggressive full OS detection + traceroute + service versioning
- Dedicated buttons alongside the existing Quick and Full scans

#### Cross-Tab Activity Logging
- Centralized activity log in `TargetStore.activityLog` with `addActivity`, `getActivity`, `clearActivity` APIs
- C2 Panel logs agent check-ins, command sends, and session events
- Phishing Panel logs campaign starts, target additions, credential captures
- MSF Panel logs exploit searches, payload generations, and session management
- Exfil Panel log file collections, screenshot captures, and package exports
- Activity entries display in the sidebar history panel per tab

#### Help Banner
- Searchable documentation component (`HelpBanner`) accessible from the header
- Per-tab explanations, parameter descriptions, and troubleshooting sections
- Inline search filters topics as you type

#### History Sidebar
- Tab-aware history panel in the sidebar
- Recon tab shows scan history; C2/Phish/MSF/Exfil tabs show activity log entries
- **Clear button** with confirmation dialog to wipe history for the active tab
- Backend IPC handlers (`clear-scan-history`, `clearActivity`) fully wired

#### Disclaimer Persistence
- Disclaimer acceptance stored in `localStorage` under key `redhawk_disclaimer_accepted`
- Once accepted, the disclaimer dialog is skipped on subsequent launches

#### ReportExporter
- Rewritten to cover all 11 scan types: SSL, WAF, Technology, Directory Bruteforce, Service Scan, Vulnerability Scan, HTTP Headers — plus the original WHOIS, DNS, Subdomain, Email OSINT
- Only renders sections that were actually run (no "Not scanned" placeholders)
- Supports operation-wide reports via the "Save Operation Report" button

### Changed
- **Menu bar removed**: `Menu.setApplicationMenu(null)` — no more File/Edit/View/Window/Help clutter
- **Footer cleaned**: "Ctrl+Enter to scan" text removed from the status bar
- `.gitignore` now tracks `package.json`, `package-lock.json`, `tsconfig.json`, `tsconfig.node.json` (previously blocked by the `*.json` rule)

---

## [0.1.0] — 2026-07-12

### Added

#### Recon Tab
- WHOIS lookup via embedded Python script
- DNS enumeration (A, AAAA, MX, NS, TXT, CNAME, SOA records)
- Subdomain enumeration with wordlist-based brute forcing
- Email OSINT (email format discovery, breach checks)
- **Nmap integration** with auto-install and path detection
  - Quick Scan (`-T4 -F`)
  - Full Scan (`-sS -sV -sC -O -T4`)
  - Service Scan (`-sV`)
  - Vulnerability Scan (`--script vuln`)
  - SSL/TLS analysis (`--script ssl-enum-ciphers`)
  - WAF detection (`--script http-waf-detect`)
  - Technology detection (`--script http-technologies-detect`)
  - Directory brute force (`--script http-enum`)
  - HTTP headers fetch (`--script http-headers`)
- Collapsible per-section results display
- JSON result export

#### Exploit Tab
- Metasploit RPC integration via `msfrpc`
  - Connect/disconnect with host, port, and password
  - Module search and info display
  - Payload generation (Windows reverse TCP, Linux reverse TCP, macOS reverse TCP)
  - Session management — list, interact, background, kill
- Console output display with clear functionality

#### Phish Tab
- Evilginx2 integration for phishing campaign management
  - Start/stop phishlet server
  - Load phishlets from the phishlet directory
  - Set lure and redirect URLs
  - View captured credentials in real-time
- Phishlet directory browser with `.yaml` file loading

#### C2 Tab
- Built-in HTTP command & control server (embedded in the app)
  - Start/stop server on configurable host:port
  - Agent generation — PowerShell, Python, VBScript payloads
  - Task system — send commands to agents, view output
  - Real-time agent check-in monitoring
- Agent payloads with AES-256 encrypted C2 communication
- Task queuing and result retrieval

#### Exfil Tab
- File collection from target (recursive directory walk)
- Screenshot capture
- Browser data extraction (Chrome saved passwords, cookies, history via Python)
- AES-256 encrypted payload packaging
- Output to configurable directory with auto-cleanup

#### General
- Disclaimer dialog on first launch
- Target input with Enter-to-scan flow
- Results panel with tabbed output (console, Nmap, raw)
- Scan progress tracking with cancel support
- Dependency management panel (auto-install Nmap, Python, Evilginx2, Metasploit)
- Updates checker with GitHub releases integration
- Zustand-based state management with TypeScript throughout
- Installer built with electron-builder (NSIS)
- Desktop shortcut creator script

### Technical
- **Frontend**: React 18, TypeScript, Tailwind CSS, Zustand, Vite
- **Backend**: Electron 31 main process with IPC bridge
- **Python**: Embedded Python 3.12 runtime for scripting tasks
- **Database**: JSON file-based persistence per scan
- **Packaging**: electron-builder with NSIS installer
- **Scripts**: PowerShell automation for dependency installation

---

[0.1.6]: https://github.com/srivanththeattack/redhawk/releases/tag/v0.1.6
[0.1.5]: https://github.com/srivanththeattack/redhawk/releases/tag/v0.1.5
[0.1.4]: https://github.com/srivanththeattack/redhawk/releases/tag/v0.1.4
[0.1.3]: https://github.com/srivanththeattack/redhawk/releases/tag/v0.1.3
[0.1.2]: https://github.com/srivanththeattack/redhawk/releases/tag/v0.1.2
[0.1.1]: https://github.com/srivanththeattack/redhawk/releases/tag/v0.1.1
[0.1.0]: https://github.com/srivanththeattack/redhawk/releases/tag/v0.1.0
