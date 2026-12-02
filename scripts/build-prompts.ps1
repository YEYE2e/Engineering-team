<#
.SYNOPSIS
    Compiles DRY bot definitions (bots/*.md + referenced shared/*.md) into standalone,
    copy-paste-ready prompts for Orca Bots under dist/*.md.

.EXAMPLE
    .\scripts\build-prompts.ps1
    Compiles all bots into dist/*.md.

.EXAMPLE
    .\scripts\build-prompts.ps1 -Bot atlas -Copy
    Compiles atlas.md into dist/atlas.md and copies it directly to the Windows clipboard.
#>
[CmdletBinding()]
param(
    [string]$Bot,
    [switch]$Copy
)

$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
$botsDir  = Join-Path $repoRoot 'bots'
$distDir  = Join-Path $repoRoot 'dist'

if (-not (Test-Path $distDir)) {
    New-Item -ItemType Directory -Path $distDir -Force | Out-Null
}

$botFiles = if ($Bot) {
    $target = Join-Path $botsDir "$Bot.md"
    if (-not (Test-Path $target)) {
        throw "Bot file not found: $target"
    }
    @(Get-Item $target)
} else {
    Get-ChildItem -Path $botsDir -Filter '*.md' | Sort-Object Name
}

$utf8NoBom = [System.Text.UTF8Encoding]::new($false)

foreach ($file in $botFiles) {
    $raw = [System.IO.File]::ReadAllText($file.FullName, $utf8NoBom)

    # Extract referenced shared/*.md paths from the Shared Policies section
    $sharedMatches = [regex]::Matches($raw, '(?m)^-\s+`(shared/[^`]+\.md)`\s*$')
    $sharedPaths = @()
    foreach ($m in $sharedMatches) {
        $sharedPaths += $m.Groups[1].Value
    }

    # Remove the relative-path Shared Policies pointer block so the standalone prompt
    # does not instruct the agent to look for local shared/*.md files in other repos
    $compiledBody = [regex]::Replace(
        $raw,
        '(?ms)^## Shared Policies\r?\n.*?(?=^## )',
        ''
    ).TrimEnd()

    $sb = [System.Text.StringBuilder]::new()
    [void]$sb.AppendLine($compiledBody)

    if ($sharedPaths.Count -gt 0) {
        [void]$sb.AppendLine()
        [void]$sb.AppendLine('---')
        [void]$sb.AppendLine()
        [void]$sb.AppendLine('## Shared Policies (Embedded)')

        foreach ($relPath in $sharedPaths) {
            $fullSharedPath = Join-Path $repoRoot ($relPath -replace '/', '\')
            if (-not (Test-Path $fullSharedPath)) {
                throw "Referenced shared policy not found: $fullSharedPath (referenced by $($file.Name))"
            }

            $policyContent = ([System.IO.File]::ReadAllText($fullSharedPath, $utf8NoBom)).Trim()
            # Demote markdown headings by two levels (# -> ###, ## -> ####) to preserve hierarchy
            $demoted = [regex]::Replace($policyContent, '(?m)^(#+)', '##$1')

            [void]$sb.AppendLine()
            [void]$sb.AppendLine($demoted)
        }
    }

    $outputPath = Join-Path $distDir $file.Name
    $finalText  = $sb.ToString().TrimEnd() + "`n"
    [System.IO.File]::WriteAllText($outputPath, $finalText, $utf8NoBom)

    $chars = $finalText.Length
    Write-Output "Built dist/$($file.Name) ($chars chars, $($sharedPaths.Count) shared policies embedded)"

    if ($Copy -and $botFiles.Count -eq 1) {
        Set-Clipboard -Value $finalText
        Write-Output "Copied dist/$($file.Name) to clipboard. Ready to paste into Orca."
    }
}
