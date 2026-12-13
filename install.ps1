<#
.SYNOPSIS
  fastsh (Vortex Arge build) installer.

.DESCRIPTION
  1. Builds fastsh.exe from the source code in this folder, once per machine.
  2. Registers that exe as an MCP server inside ONE project folder and writes the
     usage rule for the given agent.

  It never downloads a prebuilt fastsh binary, never pulls repository updates and
  never rebuilds an exe that already exists.
  When several installs start at once on one machine, one builds and the others
  wait for it and reuse its exe.

.EXAMPLE
  powershell -NoProfile -ExecutionPolicy Bypass -File C:/vortex/fastsh/install.ps1 -Project "D:/work/game" -Agent claude-code
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$Project,

    # claude-code, cursor, vscode, codex, gemini-cli, antigravity (comma-separated for several).
    # When empty, fastsh guesses the calling agent from the environment.
    [string]$Agent = ''
)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$exe = Join-Path $root 'bin\fastsh.exe'

function Say([string]$Message) {
    Write-Host "[fastsh] $Message"
}

function Stop-Install([string]$Message) {
    Write-Host "[fastsh] ERROR: $Message"
    exit 1
}

function Enter-BuildLock {
    # Several agents may start the first install on this machine at the same moment.
    # Only one of them may build; the others wait here and then reuse its exe.
    $lockPath = Join-Path $root '.install.lock'
    $deadline = (Get-Date).AddMinutes(45)
    $announced = $false
    while ($true) {
        try {
            return [IO.File]::Open($lockPath, [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
        } catch {
            $inner = $_.Exception
            while ($inner.InnerException) { $inner = $inner.InnerException }
            $code = $inner.HResult -band 0xFFFF
            # 32 = sharing violation, 33 = lock violation: another install holds the lock.
            if (($inner -isnot [IO.IOException]) -or ($code -ne 32 -and $code -ne 33)) {
                Stop-Install "Cannot take the build lock $lockPath ($($inner.Message))"
            }
            if ((Get-Date) -gt $deadline) {
                Stop-Install 'Another install has been building fastsh for more than 45 minutes. Check that install, then run this script again.'
            }
            if (-not $announced) {
                Say 'Another install is building fastsh on this machine. Waiting for it to finish ...'
                $announced = $true
            }
            Start-Sleep -Seconds 2
        }
    }
}

function Import-RustEnvironment {
    # A shell that was started before Rust was installed does not see these variables yet.
    foreach ($name in 'RUSTUP_HOME', 'CARGO_HOME') {
        if (-not [Environment]::GetEnvironmentVariable($name, 'Process')) {
            $value = [Environment]::GetEnvironmentVariable($name, 'User')
            if (-not $value) { $value = [Environment]::GetEnvironmentVariable($name, 'Machine') }
            if ($value) { [Environment]::SetEnvironmentVariable($name, $value, 'Process') }
        }
    }
}

function Find-Cargo {
    $candidates = @()
    if ($env:CARGO_HOME) { $candidates += (Join-Path $env:CARGO_HOME 'bin\cargo.exe') }
    $candidates += (Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe')
    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate) { return $candidate }
    }
    $onPath = Get-Command cargo.exe -ErrorAction SilentlyContinue
    if ($onPath) { return $onPath.Source }
    return $null
}

function Install-Rust {
    Say 'Rust is not installed. Installing it with the official installer from https://win.rustup.rs ...'
    $tmp = Join-Path ([IO.Path]::GetTempPath()) ('fastsh-rustup-' + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        $init = Join-Path $tmp 'rustup-init.exe'
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        $ProgressPreference = 'SilentlyContinue'
        Invoke-WebRequest -Uri 'https://win.rustup.rs/x86_64' -OutFile $init -UseBasicParsing
        & $init -y --profile minimal --default-toolchain none --no-modify-path
        if ($LASTEXITCODE -ne 0) { Stop-Install "rustup-init failed (exit code $LASTEXITCODE)." }
    } finally {
        Remove-Item -Recurse -Force -LiteralPath $tmp -ErrorAction SilentlyContinue
    }
}

function Test-MsvcTools {
    $programFiles = ${env:ProgramFiles(x86)}
    if (-not $programFiles) { return $false }
    $vswhere = Join-Path $programFiles 'Microsoft Visual Studio\Installer\vswhere.exe'
    if (-not (Test-Path -LiteralPath $vswhere)) { return $false }
    $found = & $vswhere -latest -prerelease -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    return [bool]$found
}

function Install-MsvcTools {
    $manual = 'Install "Visual Studio Build Tools" with the "Desktop development with C++" workload, then run this script again.'
    Say 'Visual Studio C++ Build Tools are missing. Installing them with winget (large download; Windows may ask for administrator approval) ...'
    $winget = Get-Command winget.exe -ErrorAction SilentlyContinue
    if (-not $winget) { Stop-Install "winget is not available. $manual" }
    & $winget.Source install --id Microsoft.VisualStudio.2022.BuildTools --exact --silent --accept-package-agreements --accept-source-agreements --override '--quiet --wait --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended'
    if (-not (Test-MsvcTools)) { Stop-Install "The C++ Build Tools could not be installed automatically. $manual" }
}

function Build-Fastsh {
    Import-RustEnvironment
    $cargo = Find-Cargo
    if (-not $cargo) {
        Install-Rust
        $cargo = Find-Cargo
        if (-not $cargo) { Stop-Install 'Rust was installed but cargo.exe could not be found.' }
    }
    if (-not (Test-MsvcTools)) { Install-MsvcTools }

    Say 'Building fastsh from source. The first build takes a few minutes ...'
    $code = 1
    Push-Location -LiteralPath $root
    try {
        # --locked: build exactly the dependency versions pinned in Cargo.lock.
        & $cargo build --release --locked
        $code = $LASTEXITCODE
    } finally {
        Pop-Location
    }
    if ($code -ne 0) { Stop-Install "cargo build failed (exit code $code)." }

    $built = Join-Path $root 'target\release\fastsh.exe'
    if (-not (Test-Path -LiteralPath $built)) { Stop-Install "The build finished but $built is missing." }
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $exe) | Out-Null
    # Copy under a temporary name, then rename: a parallel install never sees a half-written exe.
    $staged = "$exe.new"
    Copy-Item -LiteralPath $built -Destination $staged -Force
    Move-Item -LiteralPath $staged -Destination $exe -Force
    # The build cache is large and not needed again: an existing exe is never rebuilt.
    Remove-Item -Recurse -Force -LiteralPath (Join-Path $root 'target') -ErrorAction SilentlyContinue
    Say "Built $exe"
}

if (-not (Test-Path -LiteralPath $Project -PathType Container)) {
    Stop-Install "Project folder not found: $Project"
}
$Project = (Resolve-Path -LiteralPath $Project).ProviderPath

if (Test-Path -LiteralPath $exe) {
    Say "Using the existing build: $exe"
} else {
    $lock = Enter-BuildLock
    try {
        if (Test-Path -LiteralPath $exe) {
            Say "Using the build another install just finished: $exe"
        } else {
            Build-Fastsh
        }
    } finally {
        $lock.Dispose()
        Remove-Item -LiteralPath (Join-Path $root '.install.lock') -Force -ErrorAction SilentlyContinue
    }
}

$arguments = @('install', '--project', $Project)
if ($Agent) { $arguments += @('--agent', $Agent) }
& $exe @arguments
exit $LASTEXITCODE
