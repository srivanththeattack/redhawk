# redhawk-msf

Native Rust replacement for the Metasploit pieces RedHawk used to shell out to:
`msfvenom` payload generation and a `multi/handler`-style reverse shell
listener. No Ruby, no Metasploit install, no subprocess.

Payload byte templates, offset layouts, script commands and loader templates
are derived from
[rapid7/metasploit-framework](https://github.com/rapid7/metasploit-framework)
(BSD-3-Clause, see `LICENSE.msf`), using the Kali `msfvenom` 6.5.9 oracle for
metadata and byte verification. Everything else (field patching, ELF/EXE
wrapping, output formats, handler) is Rust in this crate.

## Coverage

The catalog (`src/catalog.rs`, generated) tracks all 325 upstream
`modules/payloads/singles/*` payloads:

- **137 supported**:
  - 57 offset templates (`Payload['Offsets']` driven): shell reverse/bind/find
    payloads for bsd, bsdi, linux aarch64/armle/loongarch64/ppc/ppc64/x64/x86,
    osx, solaris, windows (x86/x64/aarch64), aix, mainframe; `windows/exec` and
    `windows/loadlibrary`; `generic/debug_trap` and `generic/tight_loop`.
  - 32 fixed generated/constant payloads: aix ppc and linux mips/riscv/x64
    shell payloads, `linux/*/chmod`, `linux/*/reboot`, `shell_find_port`,
    `shell_bind_tcp_random_port`, `osx/armle/vibrate`, `osx/x64/say`,
    `windows/format_all_drives`, `cmd/mainframe/*`, `linux/x86/chmod`.
  - 47 text payloads: `cmd/unix/*`, `cmd/windows/*`, `firefox/exec`,
    `nodejs/shell_*`, `r/shell_*`.
  - 1 generated builtin: `linux/x86/shell_reverse_tcp`.
- **188 unsupported**, listed by `redhawk msfvenom -L` with a reason:
  meterpreter and other staged/TLV payloads, PowerShell, Python/Ruby/PHP/Java
  generators, Windows download/messagebox/adduser generators, SPARC and
  architectures whose generator is not ported, and payloads whose oracle
  generation failed.

- **2 staged Linux shell payloads** (`linux/x64/shell/reverse_tcp`,
  `linux/x86/shell/reverse_tcp`): deterministic stager bytes matching the
  Metasploit 6.5.9 layout, with LPORT/LHOST patched in place. The native
  handler sends the matching stage after a connection when given the payload
  name. Windows staged stagers are still unsupported because their bytes vary
  per generation/host.

Out of scope: Windows/meterpreter stagers and stages, adapters, NOP generators
and full encoder chains. `xor`/`rc4` are byte transforms only (see Formats).
The `listener` command still prints a Metasploit resource script for
meterpreter users.

### Verification

`tools/gen_catalog.py` reads the 5-vector `msfvenom` oracle
(`tests/vectors.json`, one vector per option combination), extracts or derives
the spec, and verifies the spec reproduces all 5 oracle runs byte-for-byte
before emitting it. Any spec that fails verification is downgraded to
`Unsupported`. The integration test `tests/catalog_vectors.rs` runs the Rust
engine against every recorded vector (685 comparisons across 137 payloads).

Defaults worth knowing:

- `linux/x86/shell_reverse_tcp` is generated in Rust from upstream's assembly
  logic; all other supported payloads are data driven from the catalog.
- `SCOPEID` defaults to 0 (upstream module default); the oracle vectors pass 7
  for payloads that expose it.
- `EXITFUNC` defaults to `process` with the current upstream hashes
  (`0x689f64cd`; `windows/shell_bind_tcp_xpfw` uses its own `0x73e2d87e`
  table).
- `--cmd` is required for `windows/exec`, `windows/x64/exec`,
  `cmd/unix/generic` and `cmd/windows/generic`; payloads with a module CMD
  default (`firefox/exec`, `shell_find_tag`, ...) use that default.
- `--shellpath` defaults to the module's `/bin/sh`; `SHELL` defaults to
  `/bin/sh` and `ARGV0` to `sh`.
- `shell_find_port` payloads use the CPORT default recorded at extraction
  (e.g. 36247 for `linux/x64`, 9015 for `aix/ppc`); upstream randomizes this
  per `msfvenom` run, RedHawk uses the recorded deterministic default.
  `shell_find_tag` TAG defaults are the recorded 4-byte values (`fA2C`,
  `61Cf`, `NEMO`); upstream picks a random tag by default.
- Fixed/default-only payloads bake their upstream module defaults:
  `aix/ppc/shell_interact` (AIX version), `cmd/mainframe/*` (ACTNUM, JOBNAME),
  `linux/*/chmod` (FILE, MODE), `osx/x64/say` (TEXT),
  `windows/format_all_drives` (VOLUMELABEL). `osx/x64/shell_find_tag` always
  uses `/bin/sh` as CMD. Options the chosen payload does not read are rejected
  at the engine boundary rather than ignored.

## Options

`Options` (and `redhawk msfvenom` long flags): `lhost`/`-l`, `lport`/`-P`,
`rhost`, `ahost`, `cport`, `cmd`, `exitfunc` (`process|thread|seh|none`),
`tag`, `shell`, `argv0`, `dll`, `scopeid`, `shellpath`, `encoder`. For the CLI,
`-l` and `-P` are omitted when the payload does not need them; positional
targets are `<lhost> <lport>` or a lone `<lport>` for bind payloads. Pass
`-p <name>` and `-F <format>`; `-L`/`--list` prints supported, staged and
unsupported payloads with reasons. Every explicit option not read by the
chosen payload is an error.

`rhost` is the optional bind address (defaults to `0.0.0.0`); `ahost` feeds
allow-list slots such as `windows/shell_hidden_bind_tcp`. `SHELL` and `ARGV0`
are 16-byte zero-padded slots and reject values of 16 bytes or longer.

## Formats

`raw`, `elf` (Linux x64/x86 payloads), `exe`, `exe-service`, `dll`, `c`,
`csharp`, `python`, `bash`, `hex`, `base64`. Defaults: `exe` for
`windows/x64` payloads, `elf` for Linux x64/x86 payloads, `raw` otherwise.
Binary formats need `-o <file>` in the CLI; the library returns bytes.
Staged Linux shell payloads default to `elf` as well.

ELF wrapping patches upstream's 120-byte (x64) / 84-byte (x86) loader
templates: `p_filesz`/`p_memsz` are set to the full image size and execution
starts at the appended payload.

PE wrapping uses embedded MinGW-built loader stubs with an 8 KiB NOP slot and
a 16-byte `RHSC0001MARKER!!` sentinel at slot start; the generator overwrites
the slot with shellcode.

- `exe`: `stub_x64.exe` / `stub_x86.exe` (`stub/stub_x86.c`): allocates
  RWX memory, copies the slot, calls it.
- `dll`: `stub_dll_x64.dll` / `stub_dll_x86.dll` (`stub/stub_dll.c`): on
  `DLL_PROCESS_ATTACH` spawns a thread that runs the slot.
- `exe-service`: `stub_service_x64.exe` / `stub_service_x86.exe`
  (`stub/stub_service.c`): registers under whatever service name the Service
  Control Manager started it as (e.g. `sc create RedHawkService ...`); when
  launched directly outside the SCM it runs the slot immediately.

The stub binaries in `src/` are rebuilt with `stub/build.sh` (MinGW-w64
cross compilers); the slot is a single 8192-byte `volatile` array so GCC
cannot duplicate the marker into a constant pool.

`exe`, `exe-service` and `dll` accept `windows/x64/*` and 32-bit `windows/*`
payloads and reject non-Windows payloads. The slot size is 8192 bytes.

## Encoders

`-e/--encoder` / `Options.encoder` accepts two byte transforms:

- `xor:<byte>` (`0-255` or `0x00-0xff`)
- `rc4:<passphrase>` (non-empty)

Neither prepends a decoder stub and neither is AV evasion. Binary containers
(`elf`, `exe`, `exe-service`, `dll`) reject encoders; use them on `raw` or text
formats for a custom loader.

## Handler

`redhawk handler -l <lhost> -P <lport>` binds the listener, accepts sessions
and bridges the socket to the terminal. `-l` must be a local IP address
(`0.0.0.0` for all interfaces), never a hostname. With `-p
linux/x64/shell/reverse_tcp` (or the x86 variant) each accepted connection is
first sent the 38-byte x64 / 36-byte x86 stage, then bridged. One stdin reader is shared
across sessions, so closing a session does not leave a second reader behind;
writes use a 5 s timeout and happen outside the session lock. The handler is
blocking: Ctrl+C stops it, and stdin EOF ends it after the current session
closes.

## Test

```sh
cargo test        # 13 unit tests + oracle vector test (685 byte comparisons)
```

Tests cover the full oracle vector set, default formats, generated x86
payload, ELF header/size patching, EXE/DLL/service marker replacement for x86
and x64, staged stager layout and stage bytes, encoders, text formats,
CPORT/SCOPEID/SHELL/ARGV0/SHELLPATH defaults, CMD requirements, rejected
options and error paths. The generated Windows x64 EXE was verified
end-to-end: it connects back and spawns `cmd.exe`. Patched loader stubs were
also loaded and executed with a returning test shellcode (x86/x64 EXE,
x64 service, x64 DLL) to confirm the patched slot is the one the loader runs.
