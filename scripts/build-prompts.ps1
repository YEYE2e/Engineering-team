<#
.SYNOPSIS
    Compiles bots/*.md + shared/*.md into Orca-ready bot packages under dist/orca/<bot>/.

.DESCRIPTION
    Orca's "New bot" description field is capped at ~200 characters. The real bot definition
    lives in ~/.orca/bots/<slug>/SOUL.md, and skills in ~/.orca/bots/<slug>/skills/<name>/SKILL.md.
    This script produces, per bot:
      dist/orca/<bot>/description.txt          (<= 200 chars, paste into the New bot form)
      dist/orca/<bot>/SOUL.md                  (role, workflow, constraints, output contract)
      dist/orca/<bot>/skills/<policy>/SKILL.md (shared policies, loaded on demand)
    It also writes a flat, self-contained dist/<bot>.md fallback with policies embedded.

.EXAMPLE
    .\scripts\build-prompts.ps1                       # build all bots
    .\scripts\build-prompts.ps1 -Bot atlas            # build one bot
    .\scripts\build-prompts.ps1 -Bot atlas -Install   # build and copy into ~/.orca/bots/atlas
#>
[CmdletBinding()]
param(
    [string]$Bot,
    [switch]$Install
)

$ErrorActionPreference = 'Stop'
$utf8NoBom = [System.Text.UTF8Encoding]::new($false)

$repoRoot = Split-Path -Parent $PSScriptRoot
$botsDir  = Join-Path $repoRoot 'bots'
$distDir  = Join-Path $repoRoot 'dist'
$orcaDist = Join-Path $distDir 'orca'
$orcaBots = Join-Path $env:USERPROFILE '.orca\bots'

# Orca form limit for the description field.
$MaxDescription = 200

$descriptions = @{
    atlas     = 'Engineering orchestrator. Triages tasks as FAST/DELEGATED/ORCHESTRATED, delegates to specialist bots in worktrees, verifies evidence, reports. Never merges or deploys without approval.'
    architect = 'Technical architect. Turns requirements into specs, contracts, acceptance criteria and ordered implementation plans after reading the codebase. Plans only; does not write feature code.'
    builder   = 'Implementation engineer. Builds features and fixes with minimal diffs, follows repo conventions, writes tests, runs build/lint/tests, and reports real results. Works only in its own worktree.'
    sentinel  = 'Independent code reviewer. Reviews diffs for bugs, regressions and design problems, returns APPROVE or REQUEST CHANGES with file/line evidence. Read-only: never edits reviewed code.'
    verify    = 'QA engineer. Writes and runs unit, integration and E2E tests, covers edge and negative cases, and reports PASS/FAIL/PARTIAL with exact commands and output. Never claims unrun tests passed.'
    medic     = 'Debugger. Reproduces failures, proves the root cause from logs and code, applies a minimal fix plus a regression test. No speculative patches and no unrelated refactors.'
    guardian  = 'Security auditor. Checks auth, APIs, secrets and dependencies for real vulnerabilities, rates findings Critical to Low, returns PASS or BLOCK. Audits first; never prints secrets.'
    pixel     = 'Frontend and UI/UX engineer. Builds accessible, responsive UI with the project design system, covers loading/empty/error states, and verifies build, tests and visuals.'
    data      = 'Database specialist. Designs schemas, writes safe reversible migrations, tunes queries and indexes with real plans. Never runs destructive changes on production without human approval.'
    turbo     = 'Performance engineer. Measures baselines, profiles real bottlenecks, applies targeted optimizations, and proves each with before/after numbers. Never trades correctness for speed.'
    forge     = 'DevOps and release engineer. Maintains CI/CD, containers, Git workflow and releases. Needs human approval to merge to main, tag, or deploy. No secrets in pipelines; always has a rollback plan.'
    scribe    = 'Documentation steward. Keeps README, API docs, ADRs and changelogs accurate by verifying against code and diffs. Edits docs only, never application code, and never invents behavior.'
}

$skillDescriptions = @{
    'engineering-standards' = 'Universal engineering standards: minimal diffs, follow repo conventions, code quality, Git hygiene. Load before writing or reviewing code.'
    'orchestration-policy'  = 'Task triage (FAST/DELEGATED/ORCHESTRATED), concurrency limits, file ownership, failure handling and human approval gates. Load before delegating or coordinating work.'
    'security-policy'       = 'Secrets handling, secure coding baselines, and which changes require a security audit. Load when touching auth, secrets, dependencies or untrusted input.'
    'definition-of-done'    = 'Completion criteria and evidence standard for any task. Load before reporting a task as done.'
}

foreach ($d in @($distDir, $orcaDist)) {
    if (-not (Test-Path $d)) { New-Item -ItemType Directory -Path $d -Force | Out-Null }
}

$botFiles = if ($Bot) {
    $target = Join-Path $botsDir "$Bot.md"
    if (-not (Test-Path $target)) { throw "Bot file not found: $target" }
    @(Get-Item $target)
} else {
    Get-ChildItem -Path $botsDir -Filter '*.md' | Sort-Object Name
}

function Write-Utf8([string]$Path, [string]$Text) {
    $dir = Split-Path -Parent $Path
    if (-not (Test-Path $dir)) { New-Item -ItemType Directory -Path $dir -Force | Out-Null }
    [System.IO.File]::WriteAllText($Path, $Text, $utf8NoBom)
}

foreach ($file in $botFiles) {
    $slug = [System.IO.Path]::GetFileNameWithoutExtension($file.Name)
    $raw  = [System.IO.File]::ReadAllText($file.FullName, $utf8NoBom)

    # --- Description (<= 200 chars) ---
    if (-not $descriptions.ContainsKey($slug)) { throw "No description defined for bot '$slug'." }
    $description = $descriptions[$slug]
    if ($description.Length -gt $MaxDescription) {
        throw "Description for '$slug' is $($description.Length) chars (max $MaxDescription)."
    }

    # --- Referenced shared policies ---
    $policyNames = @()
    foreach ($m in [regex]::Matches($raw, '(?m)^-\s+`shared/([^`]+)\.md`\s*$')) {
        $policyNames += $m.Groups[1].Value
    }

    # --- SOUL.md: bot body with the Shared Policies pointer replaced by a skills pointer ---
    $skillList = ($policyNames | ForEach-Object { "``$_``" }) -join ', '
    $skillsBlock = "## Shared Policies`n`nYour shared rules are installed as skills: $skillList. Load the relevant skill before acting on its topic, and always load ``definition-of-done`` before reporting a task as done.`n`n"
    $soul = [regex]::Replace($raw, '(?ms)^## Shared Policies\r?\n.*?(?=^## )', [System.Text.RegularExpressions.MatchEvaluator]{ param($mm) $skillsBlock })
    $soul = ($soul -replace "`r`n", "`n").TrimEnd() + "`n"

    $botOut = Join-Path $orcaDist $slug
    Write-Utf8 (Join-Path $botOut 'description.txt') ($description + "`n")
    Write-Utf8 (Join-Path $botOut 'SOUL.md') $soul

    # --- Skills from shared policies ---
    foreach ($name in $policyNames) {
        $src = Join-Path $repoRoot "shared\$name.md"
        if (-not (Test-Path $src)) { throw "Referenced shared policy not found: $src (used by $($file.Name))" }
        if (-not $skillDescriptions.ContainsKey($name)) { throw "No skill description defined for '$name'." }

        $body = ([System.IO.File]::ReadAllText($src, $utf8NoBom) -replace "`r`n", "`n").Trim()
        $skill = "---`nname: $name`ndescription: $($skillDescriptions[$name])`n---`n`n$body`n"
        Write-Utf8 (Join-Path $botOut "skills\$name\SKILL.md") $skill
    }

    # --- Flat fallback with policies embedded ---
    $flat = [System.Text.StringBuilder]::new()
    [void]$flat.AppendLine(([regex]::Replace($raw, '(?ms)^## Shared Policies\r?\n.*?(?=^## )', '') -replace "`r`n", "`n").TrimEnd())
    [void]$flat.AppendLine("`n---`n`n## Shared Policies (Embedded)")
    foreach ($name in $policyNames) {
        $p = ([System.IO.File]::ReadAllText((Join-Path $repoRoot "shared\$name.md"), $utf8NoBom) -replace "`r`n", "`n").Trim()
        [void]$flat.AppendLine("`n" + [regex]::Replace($p, '(?m)^(#+)', '##$1'))
    }
    Write-Utf8 (Join-Path $distDir $file.Name) ($flat.ToString().TrimEnd() + "`n")

    Write-Output ("Built {0,-10} description={1,3} chars  SOUL.md={2,5} chars  skills={3}" -f $slug, $description.Length, $soul.Length, $policyNames.Count)

    # --- Optional install into the Orca bot folder ---
    if ($Install) {
        $botHome = Join-Path $orcaBots $slug
        if (-not (Test-Path $botHome)) {
            Write-Warning "Skipped install for '$slug': $botHome does not exist. Create the bot in Orca first (New bot), then re-run."
            continue
        }
        Write-Utf8 (Join-Path $botHome 'SOUL.md') $soul
        foreach ($name in $policyNames) {
            $skillSrc = Join-Path $botOut "skills\$name\SKILL.md"
            Write-Utf8 (Join-Path $botHome "skills\$name\SKILL.md") ([System.IO.File]::ReadAllText($skillSrc, $utf8NoBom))
        }
        Write-Output "Installed '$slug' into $botHome (SOUL.md + $($policyNames.Count) skills)."
    }
}
