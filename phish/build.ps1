# Build RedHawk Phish: Rust hot-path library (phishcore), then the Go binary
# linked against it with cgo. Requires Rust (GNU toolchain), Go and MinGW gcc.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Push-Location $root
try {
    $cc = if (Get-Command gcc -ErrorAction SilentlyContinue) { 'gcc' }
          elseif (Get-Command x86_64-w64-mingw32-gcc -ErrorAction SilentlyContinue) { 'x86_64-w64-mingw32-gcc' }
          else { throw 'gcc (MinGW-w64) not found in PATH (needed to build redhawk-phish)' }
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { throw 'cargo not found in PATH' }
    if (-not (Get-Command go -ErrorAction SilentlyContinue)) { throw 'go not found in PATH' }
    $toolchain = 'stable-x86_64-pc-windows-gnu'
    if (-not ((& rustup toolchain list 2>$null) -match $toolchain)) {
        throw "Rust toolchain $toolchain is required for the cgo link; install with: rustup toolchain install $toolchain"
    }
    Write-Host 'Building phishcore (Rust)...'
    cargo +$toolchain build --release --manifest-path rust/Cargo.toml
    if ($LASTEXITCODE -ne 0) { throw 'phishcore build failed' }

    Write-Host 'Building redhawk-phish (Go + cgo)...'
    $env:CGO_ENABLED = '1'
    $env:CC = $cc
    $env:GOTMPDIR = Join-Path $root 'build\tmp'
    New-Item -ItemType Directory -Force -Path $env:GOTMPDIR | Out-Null
    New-Item -ItemType Directory -Force -Path (Join-Path $root 'build') | Out-Null
    go build -o build/redhawk-phish.exe .
    if ($LASTEXITCODE -ne 0) { throw 'go build failed' }
    Write-Host "Built: $(Join-Path $root 'build\redhawk-phish.exe')"
}
finally {
    Pop-Location
}
