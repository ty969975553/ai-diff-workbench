<#
.SYNOPSIS
  Rebuild docs\screenshots\acceptance\acceptance-summary.json from all per-scenario
  scenario.json files (phases 0-7), in canonical scenario order.

.DESCRIPTION
  tools\acceptance.ps1 writes one summary per invocation (a -Only batch overwrites the
  previous summary with only the selected scenarios). This script merges every existing
  docs\screenshots\acceptance\<scenario>\scenario.json back into a single summary so the
  phases 0-2 run and the phases 3-7 run can be reviewed together. Pure ASCII.

.PARAMETER OutRoot
  Evidence root (default docs\screenshots\acceptance).
#>
param([string]$OutRoot = "")
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
if (-not $OutRoot) { $OutRoot = Join-Path $repo 'docs\screenshots\acceptance' }
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)

$order = @(
    'p0-welcome', 'p0-dpi', 'p0-gpu', 'p0-window', 'p0-quit', 'p0-no-console',
    'p1-sync-scroll', 'p1-independent', 'p1-unified', 'p1-inline', 'p1-whitespace',
    'p1-hunk-nav', 'p1-find-chinese', 'p1-goto-100k', 'p1-hover-copy', 'p1-hunk-decision',
    'p1-font-size', 'p1-enc-utf8-bom-crlf', 'p1-enc-gbk-utf16', 'p1-enc-mixed-eol', 'p1-enc-binary',
    'p2-repo-changes', 'p2-scopes', 'p2-history-commit-changes', 'p2-file-history',
    'p2-commit-compare', 'p2-f5-refresh', 'env-real-input-probe',
    'p3-session-versions', 'p4-annotations-stale', 'p5-ai-assessment', 'p6-agent-loop', 'p7-apply'
)

$scenarios = New-Object System.Collections.ArrayList
$failed = New-Object System.Collections.ArrayList
foreach ($name in $order) {
    $path = Join-Path (Join-Path $OutRoot $name) 'scenario.json'
    if (-not (Test-Path -LiteralPath $path)) { continue }
    $text = [System.IO.File]::ReadAllText($path, [System.Text.Encoding]::UTF8)
    $obj = $text | ConvertFrom-Json
    [void]$scenarios.Add($obj)
    if (-not $obj.passed -and -not $obj.info_only) { [void]$failed.Add([string]$obj.name) }
}

$envPath = Join-Path $OutRoot 'environment.txt'
$envMap = @{}
if (Test-Path -LiteralPath $envPath) {
    foreach ($line in [System.IO.File]::ReadAllLines($envPath, [System.Text.Encoding]::UTF8)) {
        $idx = $line.IndexOf('=')
        if ($idx -gt 0) { $envMap[$line.Substring(0, $idx)] = $line.Substring($idx + 1) }
    }
}
$exe = ''
if ($scenarios.Count -gt 0) { $exe = [string]$scenarios[$scenarios.Count - 1].exe }
$locked = $false
if ($envMap.ContainsKey('desktop_locked')) { $locked = ($envMap['desktop_locked'] -eq 'True') }
$foreground = ''
if ($envMap.ContainsKey('foreground_process')) { $foreground = [string]$envMap['foreground_process'] }

$summary = [ordered]@{
    timestamp = (Get-Date).ToString('s')
    exe = $exe
    desktop_locked = $locked
    foreground_process = $foreground
    input_mode_requested = 'auto'
    effective_input_mode = 'posted'
    merged_from_scenario_json = $true
    passed = ($failed.Count -eq 0)
    failed = @($failed)
    scenarios = @($scenarios)
}
$summaryPath = Join-Path $OutRoot 'acceptance-summary.json'
[System.IO.File]::WriteAllText($summaryPath, ($summary | ConvertTo-Json -Depth 10), $utf8NoBom)
Write-Host ("Merged {0} scenarios into {1}; failed=[{2}]" -f $scenarios.Count, $summaryPath, ($failed -join ','))
