# redhawk-msf

Native Rust replacement for the Metasploit pieces RedHawk used to shell out to:
`msfvenom` payload generation and a `multi/handler`-style reverse shell
listener. No Ruby, no Metasploit install, no subprocess.

Payload byte templates are ported verbatim from
[rapid7/metasploit-framework](https://github.com/rapid7/metasploit-framework)
`modules/payloads/singles/...` (BSD-3-Clause, see `LICENSE.msf`). The ELF
loader templates come from `data/templates/`. Everything else (field patching,
ELF/EXE wrapping, output formats, handler) is Rust in this crate.

## Payloads

| payload | notes |
| --- | --- |
| `linux/x64/shell_reverse_tcp` | inline template |
| `linux/x64/shell_bind_tcp` | inline template |
| `linux/x86/shell_reverse_tcp` | generated from upstream's assembly logic |
| `linux/x86/shell_bind_tcp` | inline template |
| `windows/x64/shell_reverse_tcp` | inline template |
| `windows/x64/shell_bind_tcp` | inline template |
| `windows/shell_reverse_tcp` | inline template (x86) |
| `windows/shell_bind_tcp` | inline template (x86) |

`EXITFUNC` is patched to Metasploit's default (`process` → `ExitProcess`).
Meterpreter and staged payloads are not implemented: they need external stage
blobs and the TLV protocol, so `msfvenom` refuses them with the supported list.

## Formats

`raw`, `elf` (linux x64/x86), `exe` (windows/x64 only), `c`, `csharp`,
`python`, `bash`, `hex`, `base64`. Defaults: `exe` for `windows/x64`
payloads, `raw` for the two 32-bit Windows payloads, `elf` for Linux. The
binary formats need `-o <file>` in the CLI; the library just returns bytes.

ELF wrapping patches upstream's 120-byte (x64) / 84-byte (x86) loader
templates: `p_filesz`/`p_memsz` are set to the full image size and execution
starts at the appended payload. EXE wrapping uses `src/stub_x64.exe`, a
MinGW-built loader (`stub/stub_x64.c`) with an 8 KiB NOP slot; the generator
overwrites the slot with the shellcode.

## Handler

`redhawk handler -l <lhost> -P <lport>` binds the listener, accepts sessions
and bridges the socket to the terminal. `-l` must be a local IP address
(`0.0.0.0` for all interfaces), never a hostname. One stdin reader is shared
across sessions, so closing a session does not leave a second reader behind;
writes use a 5 s timeout and happen outside the session lock. The handler is
blocking: Ctrl+C stops it, and stdin EOF ends it after the current session
closes.

## Test

```sh
cargo test
```

Tests cover LHOST/LPORT/EXITFUNC patching for every template, default formats,
the generated x86 payload, ELF header/size patching, EXE marker replacement,
text formats and error paths. The generated Windows EXE was verified
end-to-end: it connects back and spawns `cmd.exe`.
