<#
.SYNOPSIS
    AgentOS Bootstrap Installer for Windows.
.DESCRIPTION
    Detects platform/architecture, locates or builds the `agentos` release binary,
    runs `agentos doctor` and `agentos sync --dry-run`. Pass `-Apply` to apply sync.
#>
[CmdletBinding()]
param(
    [switch]$Apply,
    [switch]$BuildFromSource
)

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
$arch = $env:PROCESSOR_ARCHITECTURE

Write-Output "AgentOS Bootstrap (Windows / $arch)"
Write-Output "Repo root: $repoRoot"

$releaseBin = Join-Path $repoRoot 'target\release\agentos.exe'
$bin = $null

if (-not $BuildFromSource -and (Test-Path $releaseBin)) {
    $bin = $releaseBin
} elseif (Get-Command agentos -ErrorAction SilentlyContinue) {
    if (-not $BuildFromSource) {
        $bin = (Get-Command agentos).Source
    }
}

if (-not $bin) {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        $cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
        if (Test-Path (Join-Path $cargoBin 'cargo.exe')) {
            $env:PATH = "$cargoBin;$env:PATH"
        } else {
            throw "Neither prebuilt target/release/agentos.exe nor cargo was found. Install Rustup or provide a release binary."
        }
    }
    Write-Output "Building agentos from source (cargo build --release --locked)..."
    Push-Location $repoRoot
    try {
        & cargo build --release --locked
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed with exit code $LASTEXITCODE" }
    } finally {
        Pop-Location
    }
    $bin = $releaseBin
}

Write-Output "Using binary: $bin"
& $bin --repo $repoRoot install
if ($LASTEXITCODE -ne 0) { throw "agentos install failed with exit code $LASTEXITCODE" }

& $bin --repo $repoRoot doctor
$doctorCode = $LASTEXITCODE
if ($doctorCode -ne 0) {
    Write-Warning "agentos doctor exited with code $doctorCode (review unconfigured/degraded items above before applying)."
}

if ($Apply) {
    & $bin --repo $repoRoot sync --apply
    if ($LASTEXITCODE -ne 0) { throw "agentos sync --apply failed with exit code $LASTEXITCODE" }
} else {
    & $bin --repo $repoRoot sync --dry-run
    if ($LASTEXITCODE -eq 5) {
        Write-Warning "Sync conflicts detected (exit 5). Inspect diffs before deciding how to resolve them."
    } elseif ($LASTEXITCODE -ne 0) {
        throw "agentos sync --dry-run failed with exit code $LASTEXITCODE"
    }
    Write-Output "Dry-run complete. Re-run with -Apply to synchronize skills and instructions."
}
