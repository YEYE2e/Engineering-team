<#
.SYNOPSIS
    Reproducible AgentOS v0.1.1 & OMP benchmark suite (startup, RSS/peak memory, CPU, child processes,
    loaded tools, initial context tokens, installed footprint, median & p95 across multiple runs).
.PARAMETER Runs
    Number of repetitions per measurement (default: 5).
#>
[CmdletBinding()]
param(
    [int]$Runs = 5
)

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
$agentosBin = Join-Path $repoRoot 'target\release\agentos.exe'
$ompBin = (Get-Command omp -ErrorAction Stop).Source
$minCfg = Join-Path $repoRoot 'adapters\omp\minimal-config.yml'

function Get-Percentile([double[]]$Values, [double]$Percent) {
    $sorted = $Values | Sort-Object
    if ($sorted.Count -eq 0) { return 0 }
    $idx = [math]::Ceiling(($Percent / 100.0) * $sorted.Count) - 1
    $idx = [math]::Max(0, [math]::Min($sorted.Count - 1, $idx))
    return [math]::Round($sorted[$idx], 1)
}

function Measure-Cmd([string]$Label, [scriptblock]$Block, [int]$Count) {
    $times = @()
    for ($i = 0; $i -lt $Count; $i++) {
        $sw = [System.Diagnostics.Stopwatch]::StartNew()
        & $Block | Out-Null
        $sw.Stop()
        $times += [double]$sw.ElapsedMilliseconds
    }
    $min = [math]::Round(($times | Measure-Object -Minimum).Minimum, 1)
    $med = Get-Percentile $times 50
    $p95 = Get-Percentile $times 95
    $max = [math]::Round(($times | Measure-Object -Maximum).Maximum, 1)
    Write-Output ("{0,-34} n={1} min={2,5}ms  med={3,5}ms  p95={4,5}ms  max={5,5}ms" -f $Label, $Count, $min, $med, $p95, $max)
}

function Measure-OmpRpc([string]$Label, [string[]]$ExtraArgs, [int]$Count) {
    $readyTimes = @()
    $taskTimes = @()
    $idleRss = @()
    $activeRss = @()
    $peakRss = @()
    $cpuMsList = @()
    $childCounts = @()
    $toolsCount = 0
    $initTokens = 0
    $ctxWindow = 0

    for ($i = 0; $i -lt $Count; $i++) {
        $psi = [System.Diagnostics.ProcessStartInfo]::new($ompBin)
        $psi.Arguments = (@('--mode', 'rpc', '--no-ui') + $ExtraArgs) -join ' '
        $psi.UseShellExecute = $false
        $psi.RedirectStandardInput = $true
        $psi.RedirectStandardOutput = $true
        $psi.RedirectStandardError = $false
        $psi.CreateNoWindow = $true

        $sw = [System.Diagnostics.Stopwatch]::StartNew()
        $proc = [System.Diagnostics.Process]::Start($psi)
        $readyLine = $proc.StandardOutput.ReadLine()
        $sw.Stop()
        $readyTimes += [double]$sw.ElapsedMilliseconds

        $proc.Refresh()
        $idleRss += [double]($proc.WorkingSet64 / 1MB)

        # Measure equivalent local RPC control-plane task: get_state + get_available_models + negotiate v2
        $taskSw = [System.Diagnostics.Stopwatch]::StartNew()
        $proc.StandardInput.WriteLine('{"id":"s1","type":"get_state"}')
        $proc.StandardInput.WriteLine('{"id":"m1","type":"get_available_models"}')
        $proc.StandardInput.WriteLine('{"id":"n1","type":"negotiate_protocol","protocolVersion":2}')
        $proc.StandardInput.Flush()

        $gotState = $false
        $gotModels = $false
        $gotNeg = $false
        $guard = 0
        while ((-not $gotState -or -not $gotModels -or -not $gotNeg) -and $guard -lt 20) {
            $guard++
            $line = $proc.StandardOutput.ReadLine()
            if ($null -eq $line) { break }
            if ($line -match '"id":"s1"') {
                $gotState = $true
                try {
                    $st = $line | ConvertFrom-Json
                    if ($st.data.dumpTools) { $toolsCount = $st.data.dumpTools.Count }
                    elseif ($st.data.tools) { $toolsCount = $st.data.tools.Count }
                    if ($st.data.contextUsage) {
                        $initTokens = $st.data.contextUsage.tokens
                        $ctxWindow = $st.data.contextUsage.contextWindow
                    }
                } catch {}
            } elseif ($line -match '"id":"m1"') {
                $gotModels = $true
            } elseif ($line -match '"id":"n1"') {
                $gotNeg = $true
            }
        }
        $taskSw.Stop()
        $taskTimes += [double]$taskSw.ElapsedMilliseconds

        $proc.Refresh()
        $activeRss += [double]($proc.WorkingSet64 / 1MB)
        $peakRss += [double]($proc.PeakWorkingSet64 / 1MB)
        $cpuMsList += [double]$proc.TotalProcessorTime.TotalMilliseconds

        $children = Get-CimInstance Win32_Process -Filter "ParentProcessId=$($proc.Id)" -ErrorAction SilentlyContinue
        $childCounts += ($children | Measure-Object).Count

        $proc.StandardInput.Close()
        if (-not $proc.WaitForExit(3000)) { $proc.Kill() }
    }

    Write-Output ("--- {0} (n={1}) ---" -f $Label, $Count)
    Write-Output ("  RPC Ready Latency   : min={0}ms  med={1}ms  p95={2}ms  max={3}ms" -f `
        ([math]::Round(($readyTimes | Measure-Object -Minimum).Minimum, 1)), `
        (Get-Percentile $readyTimes 50), (Get-Percentile $readyTimes 95), `
        ([math]::Round(($readyTimes | Measure-Object -Maximum).Maximum, 1)))
    Write-Output ("  RPC Control Task    : med={0}ms  p95={1}ms (negotiate+get_state+models)" -f `
        (Get-Percentile $taskTimes 50), (Get-Percentile $taskTimes 95))
    Write-Output ("  Memory (RSS MiB)    : idle_med={0}  active_med={1}  peak_med={2}" -f `
        (Get-Percentile $idleRss 50), (Get-Percentile $activeRss 50), (Get-Percentile $peakRss 50))
    Write-Output ("  CPU Time (ms)       : med={0}ms  p95={1}ms" -f `
        (Get-Percentile $cpuMsList 50), (Get-Percentile $cpuMsList 95))
    Write-Output ("  Child Processes     : max={0}" -f (($childCounts | Measure-Object -Maximum).Maximum))
    Write-Output ("  Loaded Tools        : {0}" -f $toolsCount)
    Write-Output ("  Initial Context     : {0} tokens / {1} window" -f $initTokens, $ctxWindow)
}

Write-Output "=== Environment ==="
Write-Output ("Timestamp   : {0}" -f (Get-Date -Format 'yyyy-MM-ddTHH:mm:ssK'))
Write-Output ("OS          : {0}" -f [System.Environment]::OSVersion.VersionString)
Write-Output ("Arch        : {0}" -f $env:PROCESSOR_ARCHITECTURE)
Write-Output ("Rustc       : {0}" -f (& rustc --version))
if (Test-Path $agentosBin) {
    Write-Output ("AgentOS     : {0}" -f (& $agentosBin --version))
}
Write-Output ("OMP         : {0}" -f (& $ompBin --version))

Write-Output "`n=== Installed Footprint (Single Binaries vs Total System) ==="
$bins = @(
    @{ Name = 'agentos.exe'; Path = $agentosBin },
    @{ Name = 'omp.exe'; Path = $ompBin },
    @{ Name = 'codex.exe'; Path = (Get-Command codex -ErrorAction SilentlyContinue).Source },
    @{ Name = 'rtk.exe'; Path = (Get-Command rtk -ErrorAction SilentlyContinue).Source },
    @{ Name = 'rg.exe'; Path = (Get-Command rg -ErrorAction SilentlyContinue).Source }
)
$totalBytes = 0L
foreach ($b in $bins) {
    if ($b.Path -and (Test-Path $b.Path)) {
        $sz = (Get-Item $b.Path).Length
        $totalBytes += $sz
        Write-Output ("{0,-16} : {1,12:N0} bytes ({2,6:N2} MiB)" -f $b.Name, $sz, ($sz / 1MB))
    }
}
Write-Output ("{0,-16} : {1,12:N0} bytes ({2,6:N2} MiB)" -f 'Combined bin sum', $totalBytes, ($totalBytes / 1MB))

$instBytes = (Get-Item (Join-Path $repoRoot 'instructions\global.md')).Length
Write-Output ("Initial global.md: {0} bytes" -f $instBytes)

Write-Output "`n=== CLI Startup Latency (n=$Runs) ==="
if (Test-Path $agentosBin) {
    Measure-Cmd "agentos --version" { & $agentosBin --version } $Runs
    Measure-Cmd "agentos status --json" { & $agentosBin --repo $repoRoot status --json } $Runs
}
Measure-Cmd "omp --version" { & $ompBin --version } $Runs

Write-Output "`n=== OMP RPC Benchmark (Standard vs Minimal Overlay, n=$Runs) ==="
Measure-OmpRpc "omp rpc (standard)" @('--no-session') $Runs
Measure-OmpRpc "omp rpc (minimal overlay)" @('--no-session', '--config', $minCfg, '--no-lsp', '--no-extensions', '--no-rules', '--no-title') $Runs
