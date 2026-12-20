# RedHawk requires PowerShell 5+ and a Rust toolchain.
# Usage:
#   .\install.ps1
#   .\install.ps1 -Uninstall
param(
    [switch]$Uninstall
)

$ErrorActionPreference = 'Stop'
$installDir = Join-Path $env:LOCALAPPDATA 'RedHawk\bin'
$exePath = Join-Path $installDir 'redhawk.exe'

function Get-UserPath {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment')
    if (-not $key) { return '' }
    try {
        return [string]$key.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    } finally {
        $key.Dispose()
    }
}

function Set-UserPath([string]$value) {
    $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
    try {
        # ExpandString keeps existing %USERPROFILE%-style entries expandable.
        $key.SetValue('Path', $value, [Microsoft.Win32.RegistryValueKind]::ExpandString)
    } finally {
        $key.Dispose()
    }
    # Registry writes are invisible to already-running Explorer, so a new
    # terminal started from the Start menu would keep the old PATH. Broadcast
    # the environment change the same way setx does.
    if (-not ('RedHawk.NativeMethods' -as [type])) {
        Add-Type -Namespace RedHawk -Name NativeMethods -MemberDefinition @'
[DllImport("user32.dll", SetLastError = true, CharSet = CharSet.Auto)]
public static extern IntPtr SendMessageTimeout(IntPtr hWnd, uint Msg, UIntPtr wParam, string lParam, uint fuFlags, uint uTimeout, out UIntPtr lpdwResult);
'@
    }
    $result = [UIntPtr]::Zero
    [void][RedHawk.NativeMethods]::SendMessageTimeout(
        [IntPtr]0xffff, 0x1A, [UIntPtr]::Zero, 'Environment', 2, 5000, [ref]$result)
}

function Ensure-GnuToolchain {
    $listed = & rustup toolchain list 2>$null
    if ($LASTEXITCODE -ne 0) {
        throw "rustup not found. Install Rust from https://rustup.rs and re-run."
    }
    if (-not ($listed -match 'stable-x86_64-pc-windows-gnu')) {
        Write-Host "Installing the GNU Rust toolchain..."
        rustup toolchain install stable-x86_64-pc-windows-gnu --profile minimal
        if ($LASTEXITCODE -ne 0) { throw "could not install stable-x86_64-pc-windows-gnu" }
    }
    # The GNU target links through MinGW, which rustup does not provide.
    if (-not (Get-Command x86_64-w64-mingw32-gcc -ErrorAction SilentlyContinue) -and
        -not (Get-Command gcc -ErrorAction SilentlyContinue)) {
        throw "The GNU Rust toolchain needs a MinGW-w64 linker. Install it (scoop install mingw, or https://www.mingw-w64.org) and re-run."
    }
}

function Get-UserPathKind {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment')
    if (-not $key) { return '' }
    try {
        return [string]$key.GetValueKind('Path')
    } finally {
        $key.Dispose()
    }
}

function Remove-FromUserPath([string]$entry) {
    $userPath = Get-UserPath
    if (-not $userPath) { return }
    $parts = $userPath -split ';' | Where-Object { $_ -and ($_.TrimEnd('\') -ne $entry.TrimEnd('\')) }
    Set-UserPath ($parts -join ';')
}

if ($Uninstall) {
    try {
        if (Test-Path $exePath) { Remove-Item $exePath -Force }
        Remove-FromUserPath $installDir
        $root = Join-Path $env:LOCALAPPDATA 'RedHawk'
        if (Test-Path $root) { Remove-Item $root -Recurse -Force }
        Write-Host "Removed RedHawk from $root and the user PATH."
    } catch {
        Write-Host "Uninstall incomplete (is redhawk still running?): $($_.Exception.Message)"
    }
    Write-Host "Left in place: $env:USERPROFILE\.redhawk-phish (phish config, CA key, certs) and $env:APPDATA\RedHawk. Delete them manually if you want them gone."
    exit 0
}

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw "Rust not found. Install it from https://rustup.rs and re-run."
}

$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Push-Location $root
try {
    Write-Host "Building RedHawk (release)..."
    $vswhere = $null
    if (${env:ProgramFiles(x86)}) {
        $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    }
    $hasMsvc = [bool](Get-Command link.exe -ErrorAction SilentlyContinue)
    if (-not $hasMsvc -and $vswhere -and (Test-Path $vswhere)) {
        $vcPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath 2>$null
        if ($vcPath) { $hasMsvc = $true }
    }

    if ($hasMsvc) {
        cargo build --release
        if ($LASTEXITCODE -ne 0) {
            Write-Host "MSVC build failed. Retrying with the GNU toolchain..."
            Ensure-GnuToolchain
            cargo +stable-x86_64-pc-windows-gnu build --release
            if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
        }
    } else {
        Write-Host "MSVC linker not detected; using the GNU toolchain."
        Ensure-GnuToolchain
        cargo +stable-x86_64-pc-windows-gnu build --release
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
    }

    $built = Join-Path $root 'target\release\redhawk.exe'
    if (-not (Test-Path $built)) { throw "build output not found at $built" }

    New-Item -ItemType Directory -Force -Path $installDir | Out-Null
    Copy-Item $built $exePath -Force

    # RedHawk Phish (evilginx2 fork): optional, needs Go and gcc for the Rust/cgo link.
    $phishRoot = Join-Path (Split-Path -Parent $root) 'phish'
    $phishExe = Join-Path $installDir 'redhawk-phish.exe'
    if ((Test-Path $phishRoot) -and (Get-Command go -ErrorAction SilentlyContinue) -and
        ((Get-Command gcc -ErrorAction SilentlyContinue) -or (Get-Command x86_64-w64-mingw32-gcc -ErrorAction SilentlyContinue))) {
        Write-Host "Building RedHawk Phish (release)..."
        try {
            Ensure-GnuToolchain
            & (Join-Path $phishRoot 'build.ps1') | Out-Null
            $phishBuilt = Join-Path $phishRoot 'build\redhawk-phish.exe'
            if (-not (Test-Path $phishBuilt)) { throw 'build output not found' }
            Copy-Item $phishBuilt $phishExe -Force
            Copy-Item (Join-Path $phishRoot 'phishlets') (Join-Path $installDir 'phishlets') -Recurse -Force
            Copy-Item (Join-Path $phishRoot 'redirectors') (Join-Path $installDir 'redirectors') -Recurse -Force
            Write-Host "Installed: $phishExe"
        } catch {
            Write-Host "Skipping redhawk-phish: $($_.Exception.Message)"
        }
    } else {
        Write-Host "Skipping redhawk-phish (needs Go and gcc)."
    }

    $userPath = Get-UserPath
    $already = $userPath -split ';' | Where-Object { $_.TrimEnd('\') -eq $installDir.TrimEnd('\') }
    if (-not $already) {
        $newPath = if ($userPath.Trim()) { "$userPath;$installDir" } else { $installDir }
        Set-UserPath $newPath
    } elseif ((Get-UserPathKind) -ne 'ExpandString') {
        # Older installs wrote REG_SZ, which stops %VAR% entries expanding.
        Set-UserPath $userPath
    }

    Write-Host ""
    Write-Host "Installed: $exePath"
    Write-Host "The install directory was added to your user PATH."
    Write-Host "Open a new terminal, then run:"
    Write-Host "  redhawk"
    Write-Host ""
    Write-Host "Verify with:"
    Write-Host "  redhawk --version"
    Write-Host "  redhawk profiles"
}
finally {
    Pop-Location
}
