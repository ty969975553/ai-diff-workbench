<#
.SYNOPSIS
  Run the spec section 17 quality gates for the AI Code Review Workbench workspace.

.DESCRIPTION
  Runs the gate steps from the repository root:
    fmt             cargo fmt --all -- --check
    clippy          cargo clippy --workspace --all-targets -- -D warnings
    test            cargo test --workspace
    release         cargo build --workspace --release
    forbidden-deps  cargo tree --workspace -e normal --prefix none must not contain
                    wry, webview2*, gpui-webview, gpui-shell, tao, cef*, electron*,
                    gpui-fast* packages
    arch            dependency direction rules of docs/ARCHITECTURE.md section 3,
                    checked on cargo metadata --format-version 1 --no-deps

  Native commands run through cmd.exe /c "<command> 2>&1" so Windows PowerShell 5.1
  does not wrap stderr in NativeCommandError records. All command output is streamed
  to the console and appended to target/check/check-<yyyyMMdd-HHmmss>.log.

  Prints a PASS/FAIL table with durations and exits 1 if any step fails.

.PARAMETER SkipRelease
  Skip the release build step (useful for quick inner-loop checks).

.PARAMETER Only
  Comma-separated subset of step names to run, for example:
  -Only fmt,test  or  -Only "fmt,clippy"

.EXAMPLE
  powershell -NoProfile -ExecutionPolicy Bypass -File tools\check.ps1
  powershell -NoProfile -ExecutionPolicy Bypass -File tools\check.ps1 -SkipRelease
  powershell -NoProfile -ExecutionPolicy Bypass -File tools\check.ps1 -Only fmt,clippy
#>
param(
    [switch]$SkipRelease,
    [string[]]$Only = @()
)
$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $repoRoot

$timestamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$logDir = Join-Path $repoRoot 'target\check'
if (-not (Test-Path $logDir)) {
    New-Item -ItemType Directory -Force -Path $logDir | Out-Null
}
$logPath = Join-Path $logDir ("check-{0}.log" -f $timestamp)
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)

function Write-Log {
    param([string]$Text = "")
    Write-Host $Text
    [System.IO.File]::AppendAllText($logPath, $Text + [Environment]::NewLine, $utf8NoBom)
}

function Invoke-NativeStreamed {
    param(
        [Parameter(Mandatory = $true)][string]$Command,
        [System.Collections.Generic.List[string]]$CaptureList = $null
    )
    $full = "$Command 2>&1"
    & cmd.exe /c $full | ForEach-Object {
        $line = [string]$_
        if ($null -ne $CaptureList) {
            $CaptureList.Add($line)
        }
        Write-Log $line
    }
    return $LASTEXITCODE
}

function Invoke-StepFmt {
    return (Invoke-NativeStreamed -Command 'cargo fmt --all -- --check')
}

function Invoke-StepClippy {
    return (Invoke-NativeStreamed -Command 'cargo clippy --workspace --all-targets -- -D warnings')
}

function Invoke-StepTest {
    return (Invoke-NativeStreamed -Command 'cargo test --workspace')
}

function Invoke-StepRelease {
    return (Invoke-NativeStreamed -Command 'cargo build --workspace --release')
}

function Invoke-StepForbiddenDeps {
    $lines = New-Object System.Collections.Generic.List[string]
    $code = Invoke-NativeStreamed -Command 'cargo tree --workspace -e normal --prefix none' -CaptureList $lines
    if ($code -ne 0) {
        Write-Log ("forbidden-deps: cargo tree failed with exit code {0}" -f $code)
        return $code
    }
    $pattern = '^(wry|webview2.*|gpui-webview|gpui-shell|tao|cef.*|electron.*|gpui-fast.*)$'
    $found = New-Object System.Collections.Generic.List[string]
    foreach ($line in $lines) {
        $trimmed = $line.Trim()
        if ($trimmed -eq '') { continue }
        $name = ($trimmed -split '\s+')[0]
        if ($name -match $pattern) {
            $found.Add($trimmed)
        }
    }
    if ($found.Count -gt 0) {
        Write-Log ("forbidden-deps: {0} forbidden package line(s) found:" -f $found.Count)
        foreach ($matchLine in $found) {
            Write-Log ("  FORBIDDEN: {0}" -f $matchLine)
        }
        return 1
    }
    Write-Log ("forbidden-deps: no forbidden packages found ({0} lines scanned)." -f $lines.Count)
    return 0
}

function Invoke-StepArch {
    $lines = New-Object System.Collections.Generic.List[string]
    $code = Invoke-NativeStreamed -Command 'cargo metadata --format-version 1 --no-deps' -CaptureList $lines
    if ($code -ne 0) {
        Write-Log ("arch: cargo metadata failed with exit code {0}" -f $code)
        return $code
    }
    $jsonLine = $null
    foreach ($line in $lines) {
        $trimmed = $line.Trim()
        if ($trimmed.StartsWith('{') -and $trimmed.EndsWith('}')) {
            $jsonLine = $trimmed
        }
    }
    if ($null -eq $jsonLine) {
        Write-Log 'arch: no JSON payload found in cargo metadata output.'
        return 1
    }
    try {
        $metadata = $jsonLine | ConvertFrom-Json
    } catch {
        Write-Log ("arch: failed to parse cargo metadata JSON: {0}" -f $_.Exception.Message)
        return 1
    }

    # Allowed internal edges (docs/ARCHITECTURE.md section 3). '*' means any rw-* crate.
    $allowedInternal = @{
        'rw-core'         = @()
        'rw-diff-engine'  = @()
        'rw-git-backend'  = @('rw-core', 'rw-diff-engine')
        'rw-annotation'   = @('rw-core', 'rw-diff-engine')
        'rw-ai-review'    = @('rw-core', 'rw-annotation')
        'rw-agent-bridge' = @('rw-core', 'rw-annotation', 'rw-ai-review')
        'rw-persistence'  = @('rw-core')
        'rw-apply'        = @('rw-core', 'rw-diff-engine')
        'rw-service'      = @('rw-core', 'rw-diff-engine', 'rw-git-backend', 'rw-annotation', 'rw-ai-review', 'rw-agent-bridge', 'rw-persistence', 'rw-apply')
        'rw-ui-diff'      = @('rw-core', 'rw-diff-engine', 'rw-annotation')
        'rw-ui-review'    = @('rw-core', 'rw-annotation', 'rw-ai-review')
        'rw-app'          = @('rw-core', 'rw-diff-engine', 'rw-service', 'rw-ui-diff', 'rw-ui-review')
    }
    $gpuiAllowed = @('rw-app', 'rw-ui-diff', 'rw-ui-review')
    $gpuiCrates = @('gpui-kit', 'gpui')
    $uiCrates = @('rw-ui-diff', 'rw-ui-review')
    $uiForbidden = @('rw-git-backend', 'rw-persistence', 'rw-apply', 'rw-service', 'gix', 'rusqlite')
    $appForbidden = @('rw-git-backend', 'rw-persistence', 'rw-apply', 'gix', 'rusqlite')

    $violations = New-Object System.Collections.Generic.List[string]
    $packages = @($metadata.packages)
    $internalEdges = 0
    foreach ($pkg in $packages) {
        $pkgName = [string]$pkg.name
        foreach ($dep in @($pkg.dependencies)) {
            $depName = [string]$dep.name
            $kind = 'normal'
            if ($null -ne $dep.kind -and ([string]$dep.kind) -ne '') {
                $kind = [string]$dep.kind
            }
            # Rule 1: only rw-app, rw-ui-diff and rw-ui-review may depend on GPUI / GPUI Kit.
            if (($gpuiAllowed -notcontains $pkgName) -and ($gpuiCrates -contains $depName)) {
                $violations.Add(("rule1: {0} must not depend on {1} ({2})" -f $pkgName, $depName, $kind))
            }
            # Rule 2: UI crates must not touch Git or SQLite directly.
            if (($uiCrates -contains $pkgName) -and ($uiForbidden -contains $depName)) {
                $violations.Add(("rule2: {0} must not depend on {1} ({2})" -f $pkgName, $depName, $kind))
            }
            # Rule 4: rw-app reaches Git / SQLite / the user worktree only through rw-service (D-022).
            if (($pkgName -eq 'rw-app') -and ($appForbidden -contains $depName)) {
                $violations.Add(("rule4: rw-app must not depend on {0} ({1}); use rw-service (D-022)" -f $depName, $kind))
            }
            # Rule 3: internal rw-* edges must stay within the allowed table.
            if ($depName.StartsWith('rw-')) {
                $internalEdges++
                if (-not $allowedInternal.ContainsKey($pkgName)) {
                    $violations.Add(("rule3: unknown internal crate {0} depends on {1} ({2})" -f $pkgName, $depName, $kind))
                } else {
                    $allowed = @($allowedInternal[$pkgName])
                    if (($allowed -notcontains '*') -and ($allowed -notcontains $depName)) {
                        $violations.Add(("rule3: {0} is not allowed to depend on {1} ({2})" -f $pkgName, $depName, $kind))
                    }
                }
            }
        }
    }
    if ($violations.Count -gt 0) {
        Write-Log ("arch: {0} violation(s) across {1} workspace packages:" -f $violations.Count, $packages.Count)
        foreach ($violation in $violations) {
            Write-Log ("  ARCH VIOLATION: {0}" -f $violation)
        }
        return 1
    }
    Write-Log ("arch: {0} workspace packages, {1} internal rw-* edges; all dependency rules passed." -f $packages.Count, $internalEdges)
    return 0
}

$stepOrder = @('fmt', 'clippy', 'test', 'release', 'forbidden-deps', 'arch')
$selected = New-Object System.Collections.Generic.HashSet[string]
if ($Only.Count -eq 0) {
    foreach ($stepName in $stepOrder) {
        [void]$selected.Add($stepName)
    }
} else {
    foreach ($entry in $Only) {
        foreach ($rawName in ([string]$entry).Split(',')) {
            $name = $rawName.Trim().ToLowerInvariant()
            if ($name -eq '') { continue }
            if ($stepOrder -notcontains $name) {
                Write-Host ("ERROR: unknown step '{0}'. Valid steps: {1}" -f $rawName, ($stepOrder -join ', '))
                exit 1
            }
            [void]$selected.Add($name)
        }
    }
    if ($selected.Count -eq 0) {
        Write-Host 'ERROR: -Only selected no steps.'
        exit 1
    }
}
if ($SkipRelease) {
    [void]$selected.Remove('release')
}
if ($selected.Count -eq 0) {
    Write-Host 'ERROR: no steps selected to run.'
    exit 1
}

Write-Log '=== AI Code Review Workbench gate check ==='
Write-Log ("Started:  {0}" -f (Get-Date -Format 'yyyy-MM-dd HH:mm:ss'))
Write-Log ("Repo:     {0}" -f $repoRoot)
Write-Log ("Log:      {0}" -f $logPath)
$selectedNames = @($stepOrder | Where-Object { $selected.Contains($_) })
Write-Log ("Steps:    {0}" -f ($selectedNames -join ', '))
Write-Log ''

$results = New-Object System.Collections.Generic.List[object]
$anyFailed = $false

foreach ($stepName in $stepOrder) {
    if (-not $selected.Contains($stepName)) {
        $results.Add([pscustomobject]@{ Step = $stepName; Status = 'SKIP'; Seconds = $null })
        continue
    }
    Write-Log ("==> [{0}]" -f $stepName)
    $stopwatch = [System.Diagnostics.Stopwatch]::StartNew()
    $code = switch ($stepName) {
        'fmt' { Invoke-StepFmt }
        'clippy' { Invoke-StepClippy }
        'test' { Invoke-StepTest }
        'release' { Invoke-StepRelease }
        'forbidden-deps' { Invoke-StepForbiddenDeps }
        'arch' { Invoke-StepArch }
    }
    $stopwatch.Stop()
    $seconds = $stopwatch.Elapsed.TotalSeconds
    if ($code -eq 0) {
        $status = 'PASS'
    } else {
        $status = 'FAIL'
        $anyFailed = $true
    }
    Write-Log ("<== [{0}] {1} (exit {2}, {3:N1}s)" -f $stepName, $status, $code, $seconds)
    Write-Log ''
    $results.Add([pscustomobject]@{ Step = $stepName; Status = $status; Seconds = $seconds })
}

Write-Log '=== Summary ==='
Write-Log ("{0,-16} {1,-6} {2,10}" -f 'Step', 'Status', 'Duration')
Write-Log ("{0,-16} {1,-6} {2,10}" -f ('-' * 16), ('-' * 6), ('-' * 10))
foreach ($result in $results) {
    $duration = '-'
    if ($null -ne $result.Seconds) {
        $duration = ("{0:N1}s" -f $result.Seconds)
    }
    Write-Log ("{0,-16} {1,-6} {2,10}" -f $result.Step, $result.Status, $duration)
}
Write-Log ''
Write-Log ("Log file: {0}" -f $logPath)
if ($anyFailed) {
    Write-Log 'RESULT: FAIL'
    exit 1
}
Write-Log 'RESULT: PASS'
exit 0
