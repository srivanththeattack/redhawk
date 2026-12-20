# RedHawk Phish

Fork of [evilginx2](https://github.com/kgretzky/evilginx2) 3.3.0, rebuilt for the
RedHawk suite. Same phishlets, same console commands, same config layout; the
per-request hot paths now live in Rust.

Run it through RedHawk:

```text
redhawk phish [evilginx flags]
```

or directly with `redhawk-phish`. Defaults: phishlets from `./phishlets` next to
the binary (or `../share/redhawk-phish/phishlets`), config in
`~/.redhawk-phish`.

## What changed from upstream

- **Rust body rewriter (`rust/`, cgo).** `patchUrls` and
  `injectJavascriptIntoBody` run in Rust (`regex` crate, patterns compiled once
  per process) instead of recompiling Go regexes and scanning every response
  body, query value and POST field in Go. The two large URL patterns are copied
  verbatim from upstream into `rust/src/*.regex`. Benchmark (14 KB HTML body,
  one host pair): ~0.29 ms vs ~8.3 ms, 4 allocs vs 837.
- **Script/OG injection bug fixed.** The old Go replacement expanded `$name`,
  `$1` and `${name}` inside injected scripts and OpenGraph meta tags (JS `$el`
  disappeared); Rust inserts the script bytes literally and OG tags use
  `ReplaceAllStringFunc`.
- **Regexes precompiled/cached.** `/s/` redirect and JS routes, JSON/form content
  type checks, OpenGraph `<head>` injection and phishlet `sub_filters` no longer
  compile a regex per request (`cachedRegexp` memoizes pattern-based ones).
- **TLS leaf certs use ECDSA P-256.** Upstream minted RSA-1024 keys per host
  (slow, and weak). The CA stays RSA-2048 and can still sign ECDSA leaves.
  TLS 1.2 clients limited to RSA key exchange can no longer negotiate (ECDSA
  needs ECDHE). `tlsCache` is mutex-guarded, fixing a concurrent-map crash on
  parallel first-time handshakes.
- **Rebranded / de-advertised.** Evilginx Pro and training upsells removed,
  banner and version string say RedHawk Phish, config dir is `~/.redhawk-phish`.
  Module path is `github.com/srivanththeattack/redhawk/phish`.
- **Host lookup fixes.** Duplicate `proxy_hosts` mappings are last-wins like
  upstream, and `redhawk-phish` also searches `$XDG_DATA_HOME/redhawk-phish`
  (where `install.sh` puts phishlets).
- Upstream source stays BSD-3-Clause (`LICENSE`); original README kept as
  `README.upstream.md`.

## Build

Requires Rust >= 1.78 (GNU toolchain on Windows), Go and a C compiler (cgo).
The cgo link flags carry the `-L` path, so plain `go build` / `go test` work
once `phishcore` has been built.

Windows:

```powershell
.\build.ps1
```

Linux/macOS:

```sh
./build.sh
```

`make build` / `make test` work too. Output: `build/redhawk-phish(.exe)`.
On Windows, `build.ps1` needs `stable-x86_64-pc-windows-gnu` and MinGW gcc;
`install.ps1` installs the toolchain if missing.

## Notes

Windows Defender flags `redhawk-phish.exe` as a potentially unwanted program
(it is an evilginx fork, so that is expected). If you trust the build, exclude
the install directory, e.g. `Add-MpPreference -ExclusionPath "$env:LOCALAPPDATA\RedHawk\bin"`.

## Test

```sh
cargo test --manifest-path rust/Cargo.toml
cargo build --release --manifest-path rust/Cargo.toml   # staticlib for cgo
go test ./core/
```

`core/rustbridge_test.go` checks the Rust rewriter against the original Go
implementation on URL, JSON, script and case variants, and the injector against
the old regex behaviour (plus the literal-`$` fix).
