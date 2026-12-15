<#
.SYNOPSIS
  Phase 0 acceptance evidence runner for AI Code Review Workbench.

.DESCRIPTION
  Drives the already-built RELEASE executable target\release\review-workbench.exe through
  tools\ui-driver.ps1 using UTF-8 step files in tools\steps\, and stores screenshots,
  driver logs, app stderr/stdout and the per-run workbench.log segment under
  docs\screenshots\phase0\<scenario>\.

  Scenarios:
    startup              (a) built-in samples: screenshot, DPI awareness, loaded GPU DLLs
    independent-scroll   (b) real wheel on LEFT pane, posted wheel on RIGHT pane
    keyboard             (c) click RIGHT pane, PageDown x3, Down x5, Ctrl+End, Ctrl+Home
    goto-demo            (d) --demo-lines 100000: Ctrl+G 54321, Enter, invalid 999999
    find-chinese         (e) Ctrl+F Chinese query present in samples, Enter, F3, Shift+F3, Esc
    font-size            (f) Ctrl+= twice, Ctrl+0
    long-line            (g) --demo-lines 100000: go to line 1000, horizontal wheel, gutter fixed
    window               (h) resize 1100x720, maximize, restore
    virtualization       (i) --demo-lines 100000: real wheel bursts, GPU sample, screenshot
    quit                 (j) Ctrl+Q -> exited_on_its_own with exit code 0
    cli-source-files     two real Rust source files via the CLI
    cli-gbk-utf16        GBK fixture + UTF-16LE BOM fixture via the CLI
    cli-binary           binary fixture via the CLI (expect error state)
    cli-help             --help exit code 0 and usage text
    cli-invalid-args     --demo-lines 0 exit code 2 and error text

  A skipped SendInput step (for example because the window cannot be brought to the
  foreground, e.g. a locked workstation) fails the scenario. Re-run when the desktop is
  interactive.

.PARAMETER Exe
  Path to review-workbench.exe. Defaults to target\release\review-workbench.exe.

.PARAMETER Only
  Optional comma-separated scenario names to run (for example -Only startup,cli-binary).
#>
param(
    [string]$Exe = "",
    [string]$Only = ""
)
$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent $PSScriptRoot
if (-not $Exe) { $Exe = Join-Path $repo 'target\release\review-workbench.exe' }
if (-not (Test-Path -LiteralPath $Exe)) {
    Write-Host "ERROR: release executable not found: $Exe"
    Write-Host "Build it first: cargo build --release"
    exit 1
}
$Exe = (Resolve-Path -LiteralPath $Exe).Path
$driver = Join-Path $repo 'tools\ui-driver.ps1'
$stepsDir = Join-Path $repo 'tools\steps'
$outRoot = Join-Path $repo 'docs\screenshots\phase0'
New-Item -ItemType Directory -Force -Path $outRoot | Out-Null

$localAppData = [Environment]::GetFolderPath('LocalApplicationData')
if (-not $localAppData) { $localAppData = $env:LOCALAPPDATA }
$logFile = Join-Path $localAppData 'ReviewWorkbench\logs\workbench.log'
$script:results = New-Object System.Collections.ArrayList

function Test-Selected {
    param([string]$Name)
    if (-not $Only) { return $true }
    foreach ($item in ($Only -split ',')) {
        if ($item.Trim() -eq $Name) { return $true }
    }
    return $false
}

function Get-LogLength {
    if (Test-Path -LiteralPath $logFile) {
        return (Get-Item -LiteralPath $logFile).Length
    }
    return [int64]0
}

function Copy-LogSegment {
    param([string]$Dir, [int64]$Offset)
    $dest = Join-Path $Dir 'workbench.log'
    $bytes = New-Object byte[] 0
    if (Test-Path -LiteralPath $logFile) {
        $share = [System.IO.FileShare]::ReadWrite
        $fs = [System.IO.File]::Open($logFile, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, $share)
        try {
            if ($Offset -gt $fs.Length) { $Offset = 0 }
            $fs.Position = $Offset
            $remaining = [int64]($fs.Length - $Offset)
            if ($remaining -gt 0) {
                $bytes = New-Object byte[] ([int]$remaining)
                $read = 0
                while ($read -lt $bytes.Length) {
                    $n = $fs.Read($bytes, $read, $bytes.Length - $read)
                    if ($n -le 0) { break }
                    $read += $n
                }
                if ($read -lt $bytes.Length) {
                    $trimmed = New-Object byte[] $read
                    [Array]::Copy($bytes, $trimmed, $read)
                    $bytes = $trimmed
                }
            }
        } finally {
            $fs.Close()
        }
    }
    [System.IO.File]::WriteAllBytes($dest, $bytes)
    return $bytes.Length
}

function Invoke-Scenario {
    param(
        [Parameter(Mandatory = $true)][string]$Name,
        [Parameter(Mandatory = $true)][string]$StepsFile,
        [string]$Arguments = "",
        [string]$WorkingDirectory = $repo,
        [int]$WaitSeconds = 45,
        [switch]$ExpectSelfExit,
        [string[]]$RequiredShots = @(),
        [string[]]$LogPatterns = @(),
        [scriptblock]$Check = $null
    )
    $dir = Join-Path $outRoot $Name
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    Get-ChildItem -LiteralPath $dir -File -ErrorAction SilentlyContinue | Remove-Item -Force
    $offset = Get-LogLength
    $stepPath = Join-Path $stepsDir $StepsFile
    if (-not (Test-Path -LiteralPath $stepPath)) { throw "missing step file: $stepPath" }

    $driverArgs = @(
        '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $driver,
        '-Exe', $Exe,
        '-OutDir', $dir,
        '-StepsFile', $stepPath,
        '-WorkingDirectory', $WorkingDirectory,
        '-WaitSeconds', "$WaitSeconds",
        '-SettleMilliseconds', '2000'
    )
    if ($Arguments) { $driverArgs += @('-Arguments', $Arguments) }
    $null = & powershell.exe @driverArgs
    $driverExit = $LASTEXITCODE
    Start-Sleep -Milliseconds 250
    $segLength = Copy-LogSegment -Dir $dir -Offset $offset

    $failures = New-Object System.Collections.ArrayList
    if ($driverExit -ne 0) { [void]$failures.Add("ui-driver exit code $driverExit") }
    $driverLogPath = Join-Path $dir 'driver-log.json'
    $log = $null
    if (-not (Test-Path -LiteralPath $driverLogPath)) {
        [void]$failures.Add('driver-log.json was not written')
    } else {
        $log = Get-Content -LiteralPath $driverLogPath -Raw -Encoding UTF8 | ConvertFrom-Json
        if (-not $log.window_found) { [void]$failures.Add('window not found') }
        if ($log.title -ne 'AI Code Review Workbench') { [void]$failures.Add("unexpected title '$($log.title)'") }
        $steps = @($log.steps)
        foreach ($st in $steps) {
            $res = [string]$st.result
            if ($res -match '^skipped') {
                if ($ExpectSelfExit -and $res -match '^skipped: process exited' -and ([string]$st.step) -match '^wait:') {
                    # Expected: the app exited on its own during the trailing wait.
                } else {
                    [void]$failures.Add("step skipped: $($st.step) -> $res")
                }
            } elseif ($res -match '^error') {
                [void]$failures.Add("step error: $($st.step) -> $res")
            }
        }
        if ($ExpectSelfExit) {
            if (-not $log.exited_on_its_own) { [void]$failures.Add('process did not exit on its own') }
            if ($log.exit_code -ne 0) { [void]$failures.Add("exit code is $($log.exit_code), expected 0") }
            if ($log.stopped_by_script) { [void]$failures.Add('driver had to stop the process') }
        } else {
            if (-not $log.stopped_by_script) { [void]$failures.Add('driver did not stop the process after steps (unexpected exit)') }
        }
    }
    foreach ($shot in $RequiredShots) {
        $png = Join-Path $dir ($shot + '.png')
        if (-not (Test-Path -LiteralPath $png)) {
            [void]$failures.Add("missing screenshot $shot.png")
        } elseif ((Get-Item -LiteralPath $png).Length -lt 5000) {
            [void]$failures.Add("screenshot too small: $shot.png")
        }
    }
    $appLog = ''
    $segPath = Join-Path $dir 'workbench.log'
    if (Test-Path -LiteralPath $segPath) {
        $appLog = [System.IO.File]::ReadAllText($segPath, [System.Text.Encoding]::UTF8)
    }
    if ($segLength -le 0 -or $appLog.Length -eq 0) {
        [void]$failures.Add("workbench.log segment is empty ($logFile)")
    }
    foreach ($pattern in $LogPatterns) {
        if ($appLog -notmatch $pattern) {
            [void]$failures.Add("log pattern not found: $pattern")
        }
    }
    if ($Check -and $log) {
        $problems = & $Check $log $appLog
        foreach ($p in @($problems)) {
            if ($p) { [void]$failures.Add([string]$p) }
        }
    }
    return [pscustomobject]@{
        Name = $Name
        Passed = ($failures.Count -eq 0)
        Failures = @($failures)
        Directory = $dir
    }
}

function Invoke-CliChecks {
    $found = New-Object System.Collections.ArrayList

    $dir = Join-Path $outRoot 'cli-help'
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    Get-ChildItem -LiteralPath $dir -File -ErrorAction SilentlyContinue | Remove-Item -Force
    $out = Join-Path $dir 'help.stdout.txt'
    $err = Join-Path $dir 'help.stderr.txt'
    $proc = Start-Process -FilePath $Exe -ArgumentList @('--help') -Wait -PassThru -RedirectStandardOutput $out -RedirectStandardError $err
    $failures = New-Object System.Collections.ArrayList
    if ($proc.ExitCode -ne 0) { [void]$failures.Add("exit code $($proc.ExitCode), expected 0") }
    $text = ''
    if (Test-Path -LiteralPath $out) { $text = [System.IO.File]::ReadAllText($out, [System.Text.Encoding]::UTF8) }
    if ($text -notmatch 'USAGE') { [void]$failures.Add('help stdout missing USAGE') }
    if ($text -notmatch '--demo-lines') { [void]$failures.Add('help stdout missing --demo-lines') }
    [void]$found.Add([pscustomobject]@{ Name = 'cli-help'; Passed = ($failures.Count -eq 0); Failures = @($failures); Directory = $dir })

    $dir = Join-Path $outRoot 'cli-invalid-args'
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    Get-ChildItem -LiteralPath $dir -File -ErrorAction SilentlyContinue | Remove-Item -Force
    $out2 = Join-Path $dir 'invalid.stdout.txt'
    $err2 = Join-Path $dir 'invalid.stderr.txt'
    $proc2 = Start-Process -FilePath $Exe -ArgumentList @('--demo-lines', '0') -Wait -PassThru -RedirectStandardOutput $out2 -RedirectStandardError $err2
    $failures2 = New-Object System.Collections.ArrayList
    if ($proc2.ExitCode -ne 2) { [void]$failures2.Add("exit code $($proc2.ExitCode), expected 2") }
    $errText = ''
    if (Test-Path -LiteralPath $err2) { $errText = [System.IO.File]::ReadAllText($err2, [System.Text.Encoding]::UTF8) }
    if ($errText -notmatch 'invalid --demo-lines') { [void]$failures2.Add('stderr missing invalid --demo-lines message') }
    [void]$found.Add([pscustomobject]@{ Name = 'cli-invalid-args'; Passed = ($failures2.Count -eq 0); Failures = @($failures2); Directory = $dir })

    return $found
}

# ---- scenario-specific assertions -----------------------------------------

$checkStartup = {
    param($log, $appLog)
    $problems = @()
    $steps = @($log.steps)
    $dpiStep = $steps | Where-Object { $_.step -eq 'dpi' } | Select-Object -First 1
    if (-not $dpiStep) { $problems += 'dpi step missing' }
    elseif ([string]$dpiStep.result -notmatch 'PerMonitorV2') { $problems += "DPI awareness mismatch: $($dpiStep.result)" }
    $modStep = $steps | Where-Object { $_.step -eq 'modules' } | Select-Object -First 1
    if (-not $modStep) { $problems += 'modules step missing' }
    else {
        $modText = [string]$modStep.result
        foreach ($dll in @('d3d11.dll', 'dxgi.dll', 'dcomp.dll', 'dwrite.dll')) {
            if ($modText -notmatch [regex]::Escape($dll)) { $problems += "modules result missing $dll ($modText)" }
        }
    }
    if ($appLog -notmatch 'file loaded: pane=LEFT .*encoding=UTF-8 bom=false guessed=false eol=LF lines=4995') { $problems += 'LEFT sample load line mismatch' }
    if ($appLog -notmatch 'file loaded: pane=RIGHT .*encoding=UTF-8 bom=false guessed=false eol=LF lines=5101') { $problems += 'RIGHT sample load line mismatch' }
    return $problems
}

$checkIndependent = {
    param($log, $appLog)
    $problems = @()
    $left = [regex]::Matches($appLog, 'pane scrolled: pane=LEFT top_row=(\d+)')
    $right = [regex]::Matches($appLog, 'pane scrolled: pane=RIGHT top_row=(\d+)')
    if ($left.Count -lt 1) { $problems += 'no LEFT scroll log lines' }
    if ($right.Count -lt 1) { $problems += 'no RIGHT scroll log lines' }
    if ($left.Count -ge 1 -and $right.Count -ge 1) {
        $lt = [int]$left[$left.Count - 1].Groups[1].Value
        $rt = [int]$right[$right.Count - 1].Groups[1].Value
        if ($lt -le 0) { $problems += "LEFT did not scroll (top_row=$lt)" }
        if ($rt -le 0) { $problems += "RIGHT did not scroll (top_row=$rt)" }
        if ([Math]::Abs($lt - $rt) -lt 10) { $problems += "panes ended at similar rows (LEFT=$lt RIGHT=$rt)" }
    }
    return $problems
}

$checkKeyboard = {
    param($log, $appLog)
    $problems = @()
    if ($appLog -notmatch 'focus changed: pane=RIGHT') { $problems += 'RIGHT pane focus change not logged' }
    $click = [regex]::Matches($appLog, 'cursor moved: pane=RIGHT line=(\d+) of 5101 reason=click')
    $pd = [regex]::Matches($appLog, 'cursor moved: pane=RIGHT line=(\d+) of 5101 reason=pagedown')
    $dn = [regex]::Matches($appLog, 'cursor moved: pane=RIGHT line=(\d+) of 5101 reason=down')
    if ($click.Count -ne 1) { $problems += "expected 1 click cursor log, got $($click.Count)" }
    if ($pd.Count -ne 3) { $problems += "expected 3 pagedown cursor logs, got $($pd.Count)" }
    if ($dn.Count -ne 5) { $problems += "expected 5 down cursor logs, got $($dn.Count)" }
    if ($click.Count -eq 1 -and $pd.Count -eq 3) {
        $c = [int]$click[0].Groups[1].Value
        $p1 = [int]$pd[0].Groups[1].Value
        $p2 = [int]$pd[1].Groups[1].Value
        $p3 = [int]$pd[2].Groups[1].Value
        if (($p1 - $c) -lt 20) { $problems += "pagedown 1 step too small: $c -> $p1" }
        if (($p2 - $p1) -lt 20) { $problems += "pagedown 2 step too small: $p1 -> $p2" }
        if (($p3 - $p2) -lt 20) { $problems += "pagedown 3 step too small: $p2 -> $p3" }
    }
    if ($appLog -notmatch 'cursor moved: pane=RIGHT line=5101 of 5101 reason=end') { $problems += 'Ctrl+End did not reach line 5101' }
    if ($appLog -notmatch 'cursor moved: pane=RIGHT line=1 of 5101 reason=home') { $problems += 'Ctrl+Home did not reach line 1' }
    return $problems
}

$checkGoto = {
    param($log, $appLog)
    $problems = @()
    if ($appLog -notmatch 'mode=demo lines=100000') { $problems += 'demo 100000 mode not logged' }
    if ($appLog -notmatch 'file loaded: pane=LEFT .*lines=100000') { $problems += 'LEFT 100k demo not loaded' }
    if ($appLog -notmatch 'go-to-line: pane=LEFT line=54321') { $problems += 'go-to-line 54321 not logged' }
    if ($appLog -notmatch 'go-to-line rejected: pane=LEFT') { $problems += 'invalid go-to-line not rejected' }
    if ($appLog -notmatch 'input bar closed: go-to-line applied; focus pane=LEFT') { $problems += 'input bar not closed after valid go-to-line' }
    if ($appLog -notmatch 'input bar closed: focus returned to pane=LEFT') { $problems += 'Escape did not close input bar after invalid go-to-line' }
    return $problems
}

$checkFind = {
    param($log, $appLog)
    $problems = @()
    if ($appLog -notmatch 'input bar opened: mode=find') { $problems += 'find input bar not opened' }
    $hits = [regex]::Matches($appLog, 'find match: pane=LEFT query="[^"]+" position=(\d+)/(\d+) line=(\d+) forward=(true|false)')
    if ($hits.Count -lt 2) { $problems += "expected at least 2 find match logs, got $($hits.Count)" }
    if ($appLog -notmatch 'forward=true') { $problems += 'forward find not logged' }
    if ($appLog -notmatch 'forward=false') { $problems += 'previous find not logged' }
    if ($appLog -notmatch 'input bar closed: focus returned to pane=LEFT') { $problems += 'Escape did not close the find input bar' }
    if ($hits.Count -ge 1) {
        $h = $hits[0]
        if ($h.Groups[2].Value -ne '1' -or $h.Groups[3].Value -ne '2') { $problems += "unexpected find match 1: $($h.Value)" }
        if ($h.Groups[1].Value -ne '1') { $problems += "unexpected find position 1: $($h.Value)" }
    }
    if ($hits.Count -ge 2) {
        $h2 = $hits[1]
        if ($h2.Groups[1].Value -ne '1' -or $h2.Groups[2].Value -ne '1') { $problems += "F3 wrap position unexpected: $($h2.Value)" }
    }
    return $problems
}

$checkFont = {
    param($log, $appLog)
    $problems = @()
    if ($appLog -notmatch 'font size: pane=LEFT before=13 after=14 reason=increase') { $problems += 'first font increase 13->14 not logged' }
    if ($appLog -notmatch 'font size: pane=LEFT before=14 after=15 reason=increase') { $problems += 'second font increase 14->15 not logged' }
    if ($appLog -notmatch 'font size: pane=LEFT before=15 after=13 reason=reset') { $problems += 'font reset 15->13 not logged' }
    return $problems
}

$checkLongLine = {
    param($log, $appLog)
    $problems = @()
    if ($appLog -notmatch 'go-to-line: pane=LEFT line=1000') { $problems += 'go-to-line 1000 not logged' }
    $events = [regex]::Matches($appLog, 'pane scrolled: pane=LEFT top_row=(\d+) top_line=(\d+) h_offset=([0-9.]+) horizontal=true')
    if ($events.Count -lt 50) { $problems += "expected many horizontal scroll events, got $($events.Count)" }
    if ($events.Count -ge 1) {
        $first = $events[0]
        $last = $events[$events.Count - 1]
        $offset = [double]$last.Groups[3].Value
        if ($offset -lt 7000) { $problems += "final h_offset too small: $offset" }
        if ($first.Groups[1].Value -ne $last.Groups[1].Value) { $problems += "horizontal wheel changed top row ($($first.Groups[1].Value) -> $($last.Groups[1].Value))" }
    }
    return $problems
}

$checkWindow = {
    param($log, $appLog)
    $problems = @()
    $steps = @($log.steps)
    $resize = $steps | Where-Object { $_.step -eq 'resize:1100,720' } | Select-Object -First 1
    if (-not $resize) { $problems += 'resize step missing' }
    elseif ([string]$resize.result -notmatch 'window 1100x720') { $problems += "resize result unexpected: $($resize.result)" }
    $maxStep = $steps | Where-Object { $_.step -eq 'maximize' } | Select-Object -First 1
    if (-not $maxStep) { $problems += 'maximize step missing' }
    else {
        $m = [regex]::Match([string]$maxStep.result, 'window (\d+)x(\d+)')
        if (-not $m.Success) { $problems += "maximize result unexpected: $($maxStep.result)" }
        elseif ([int]$m.Groups[1].Value -le 1100) { $problems += "window not maximized: $($maxStep.result)" }
    }
    $restore = $steps | Where-Object { $_.step -eq 'restore' } | Select-Object -First 1
    if (-not $restore) { $problems += 'restore step missing' }
    elseif ([string]$restore.result -notmatch 'window 1100x720') { $problems += "restore result unexpected: $($restore.result)" }
    return $problems
}

$checkVirtualization = {
    param($log, $appLog)
    $problems = @()
    if ($appLog -notmatch 'file loaded: pane=LEFT .*lines=100000') { $problems += 'LEFT 100k document not loaded' }
    if ($appLog -notmatch 'file loaded: pane=RIGHT .*lines=100000') { $problems += 'RIGHT 100k document not loaded' }
    $left = [regex]::Matches($appLog, 'pane scrolled: pane=LEFT top_row=(\d+)')
    $right = [regex]::Matches($appLog, 'pane scrolled: pane=RIGHT top_row=(\d+)')
    if ($left.Count -lt 40) { $problems += "expected many LEFT scroll events, got $($left.Count)" }
    if ($right.Count -lt 20) { $problems += "expected many RIGHT scroll events, got $($right.Count)" }
    if ($left.Count -ge 1 -and $right.Count -ge 1) {
        $lt = [int]$left[$left.Count - 1].Groups[1].Value
        $rt = [int]$right[$right.Count - 1].Groups[1].Value
        if ($lt -lt 200) { $problems += "LEFT final top row too small: $lt" }
        if ($rt -lt 100) { $problems += "RIGHT final top row too small: $rt" }
        if ($lt -le $rt) { $problems += "LEFT did not scroll further than RIGHT ($lt vs $rt)" }
    }
    $gpuStep = @($log.steps) | Where-Object { $_.step -like 'gpu:*' } | Select-Object -First 1
    if (-not $gpuStep) { $problems += 'gpu sampling step missing' }
    else {
        $g = [string]$gpuStep.result
        if ($g -notmatch 'samples=') { $problems += "gpu result unexpected: $g" }
        if ($g -notmatch '3D') { $problems += "gpu engines missing 3D: $g" }
    }
    return $problems
}

$checkCliSource = {
    param($log, $appLog)
    $problems = @()
    if ($appLog -notmatch 'file loaded: pane=LEFT .*name=encoding\.rs .*encoding=UTF-8') { $problems += 'left encoding.rs source file not loaded' }
    if ($appLog -notmatch 'file loaded: pane=RIGHT .*name=text\.rs .*encoding=UTF-8') { $problems += 'right text.rs source file not loaded' }
    if ($appLog -notmatch 'request=kind=file path=.*diff-engine.*text.*encoding\.rs') { $problems += 'left diff-engine encoding.rs path not logged' }
    if ($appLog -notmatch 'request=kind=file path=.*spikes.*diff-libs.*text\.rs') { $problems += 'right spikes diff-libs text.rs path not logged' }
    return $problems
}

$checkCliGbk = {
    param($log, $appLog)
    $problems = @()
    if ($appLog -notmatch 'file loaded: pane=LEFT .*encoding=GB18030/GBK bom=false guessed=true eol=LF lines=3') { $problems += 'GBK fixture metadata mismatch' }
    if ($appLog -notmatch 'file loaded: pane=RIGHT .*encoding=UTF-16LE bom=true guessed=false') { $problems += 'UTF-16LE fixture metadata mismatch' }
    return $problems
}

$checkCliBinary = {
    param($log, $appLog)
    $problems = @()
    if ($appLog -notmatch 'file load failed: pane=LEFT .*kind=binary') { $problems += 'binary failure not logged' }
    if ($appLog -notmatch 'pane RIGHT empty') { $problems += 'right pane empty state not logged' }
    return $problems
}

# ---- run scenarios ---------------------------------------------------------

Write-Host "Phase 0 acceptance: $Exe"
Write-Host "Evidence root: $outRoot"
Write-Host "App log file: $logFile"

if (Test-Selected 'startup') {
    [void]$script:results.Add((Invoke-Scenario -Name 'startup' -StepsFile 'phase0-a-startup.txt' `
        -RequiredShots @('startup') `
        -LogPatterns @('Using GPU: ', 'Created device with Direct3D 11', 'first frame rendered', 'window opened: .*scale_factor=1\.00', 'load started: pane=LEFT .*kind=sample', 'file loaded: pane=LEFT', 'file loaded: pane=RIGHT', 'load_ms=') `
        -Check $checkStartup))
}
if (Test-Selected 'independent-scroll') {
    [void]$script:results.Add((Invoke-Scenario -Name 'independent-scroll' -StepsFile 'phase0-b-independent-scroll.txt' `
        -RequiredShots @('01-start', '02-left-scrolled', '03-right-scrolled') `
        -LogPatterns @('pane scrolled: pane=LEFT top_row=', 'pane scrolled: pane=RIGHT top_row=') `
        -Check $checkIndependent))
}
if (Test-Selected 'keyboard') {
    [void]$script:results.Add((Invoke-Scenario -Name 'keyboard' -StepsFile 'phase0-c-keyboard.txt' `
        -RequiredShots @('01-pagedown-3', '02-down-5', '03-ctrl-end', '04-ctrl-home') `
        -LogPatterns @('focus changed: pane=RIGHT', 'cursor moved: pane=RIGHT .*reason=pagedown', 'cursor moved: pane=RIGHT .*reason=down') `
        -Check $checkKeyboard))
}
if (Test-Selected 'goto-demo') {
    [void]$script:results.Add((Invoke-Scenario -Name 'goto-demo' -StepsFile 'phase0-d-goto-demo.txt' -Arguments '--demo-lines 100000' `
        -RequiredShots @('goto-54321', 'goto-invalid') `
        -LogPatterns @('mode=demo lines=100000', 'load started: pane=LEFT .*kind=demo lines=100000', 'go-to-line: pane=LEFT line=54321', 'go-to-line rejected: pane=LEFT') `
        -Check $checkGoto))
}
if (Test-Selected 'find-chinese') {
    [void]$script:results.Add((Invoke-Scenario -Name 'find-chinese' -StepsFile 'phase0-e-find-chinese.txt' `
        -RequiredShots @('find-chinese', 'find-previous', 'find-closed') `
        -LogPatterns @('input bar opened: mode=find', 'find match: pane=LEFT', 'forward=true', 'forward=false', 'input bar closed: focus returned to pane=LEFT') `
        -Check $checkFind))
}
if (Test-Selected 'font-size') {
    [void]$script:results.Add((Invoke-Scenario -Name 'font-size' -StepsFile 'phase0-f-font-size.txt' `
        -RequiredShots @('font-15', 'font-reset') `
        -LogPatterns @('font size: pane=LEFT before=13 after=14', 'font size: pane=LEFT before=14 after=15', 'font size: pane=LEFT before=15 after=13') `
        -Check $checkFont))
}
if (Test-Selected 'long-line') {
    [void]$script:results.Add((Invoke-Scenario -Name 'long-line' -StepsFile 'phase0-g-long-line.txt' -Arguments '--demo-lines 100000' `
        -RequiredShots @('long-line-start', 'long-line-shifted') `
        -LogPatterns @('go-to-line: pane=LEFT line=1000', 'horizontal=true') `
        -Check $checkLongLine))
}
if (Test-Selected 'window') {
    [void]$script:results.Add((Invoke-Scenario -Name 'window' -StepsFile 'phase0-h-window.txt' `
        -RequiredShots @('01-resized-1100x720', '02-maximized', '03-restored') `
        -Check $checkWindow))
}
if (Test-Selected 'virtualization') {
    [void]$script:results.Add((Invoke-Scenario -Name 'virtualization' -StepsFile 'phase0-i-virtualization.txt' -Arguments '--demo-lines 100000' `
        -WaitSeconds 60 `
        -RequiredShots @('virtual-100k') `
        -LogPatterns @('lines=100000', 'pane scrolled: pane=LEFT top_row=', 'pane scrolled: pane=RIGHT top_row=') `
        -Check $checkVirtualization))
}
if (Test-Selected 'quit') {
    [void]$script:results.Add((Invoke-Scenario -Name 'quit' -StepsFile 'phase0-j-quit.txt' `
        -ExpectSelfExit `
        -RequiredShots @('before-quit') `
        -LogPatterns @('quit requested')))
}
if (Test-Selected 'cli-source-files') {
    [void]$script:results.Add((Invoke-Scenario -Name 'cli-source-files' -StepsFile 'phase0-cli-source-files.txt' `
        -Arguments 'crates/diff-engine/src/text/encoding.rs spikes/diff-libs/src/text.rs' `
        -RequiredShots @('source-files') `
        -LogPatterns @('mode=two-files', 'file loaded: pane=LEFT', 'file loaded: pane=RIGHT', 'encoding=UTF-8') `
        -Check $checkCliSource))
}
if (Test-Selected 'cli-gbk-utf16') {
    [void]$script:results.Add((Invoke-Scenario -Name 'cli-gbk-utf16' -StepsFile 'phase0-cli-gbk-utf16.txt' `
        -Arguments 'crates/diff-engine/tests/fixtures/gbk_chinese.txt crates/diff-engine/tests/fixtures/utf16le_bom.txt' `
        -RequiredShots @('gbk-utf16') `
        -LogPatterns @('mode=two-files', 'encoding=GB18030/GBK', 'encoding=UTF-16LE', 'guessed=true', 'bom=true') `
        -Check $checkCliGbk))
}
if (Test-Selected 'cli-binary') {
    [void]$script:results.Add((Invoke-Scenario -Name 'cli-binary' -StepsFile 'phase0-cli-binary.txt' `
        -Arguments 'crates/diff-engine/tests/fixtures/binary_nul.bin' `
        -RequiredShots @('binary-error') `
        -LogPatterns @('mode=one-file', 'file load failed: pane=LEFT', 'kind=binary') `
        -Check $checkCliBinary))
}
if ((Test-Selected 'cli-help') -or (Test-Selected 'cli-invalid-args')) {
    $cliResults = Invoke-CliChecks
    foreach ($item in $cliResults) {
        if ($item.Name -eq 'cli-help' -and -not (Test-Selected 'cli-help')) { continue }
        if ($item.Name -eq 'cli-invalid-args' -and -not (Test-Selected 'cli-invalid-args')) { continue }
        [void]$script:results.Add($item)
    }
}

# ---- summary ---------------------------------------------------------------

Write-Host ""
Write-Host "Phase 0 acceptance summary:"
$failed = New-Object System.Collections.ArrayList
foreach ($r in $script:results) {
    if ($r.Passed) {
        Write-Host ("  PASS  " + $r.Name)
    } else {
        Write-Host ("  FAIL  " + $r.Name)
        foreach ($f in $r.Failures) { Write-Host ("          - " + $f) }
        [void]$failed.Add($r.Name)
    }
}

$summaryPath = Join-Path $outRoot 'acceptance-summary.json'
$summary = [ordered]@{
    timestamp = (Get-Date).ToString('s')
    exe = $Exe
    passed = ($failed.Count -eq 0)
    failed = @($failed)
    scenarios = @($script:results)
}
[System.IO.File]::WriteAllText($summaryPath, ($summary | ConvertTo-Json -Depth 6), (New-Object System.Text.UTF8Encoding $false))
Write-Host ""
Write-Host ("Summary written to " + $summaryPath)
if ($failed.Count -gt 0) {
    Write-Host ("FAILED scenarios: " + ($failed -join ', '))
    exit 1
}
Write-Host "All selected scenarios passed."
exit 0
