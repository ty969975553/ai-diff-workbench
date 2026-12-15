<#
.SYNOPSIS
  Phase 0 high-DPI check: run the release EXE once and record DPI evidence.

.DESCRIPTION
  Launches target\release\review-workbench.exe through tools\ui-driver.ps1 with
  tools\steps\phase0-dpi.txt (dpi step + screenshot), reads the window DPI awareness and
  scale factor (from both the driver step and the workbench.log lines) and stores
  screenshot, driver log, app logs and dpi-info.txt under
  docs\screenshots\phase0\dpi-<dpi>\ (for example dpi-96 for 100% scaling).

  Manual high-DPI acceptance:
    Run this script once at the current scaling to capture the baseline (96 DPI / 100%),
    then change Windows scaling (Settings > System > Display > Scale) to 125%, 150% and
    200%, re-run the script at each setting, and compare the screenshots and the Scale
    value shown in the status bar. Restore the original scale afterwards.

.PARAMETER Exe
  Path to review-workbench.exe. Defaults to target\release\review-workbench.exe.
#>
param(
    [string]$Exe = ""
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
$steps = Join-Path $repo 'tools\steps\phase0-dpi.txt'
$outRoot = Join-Path $repo 'docs\screenshots\phase0'
New-Item -ItemType Directory -Force -Path $outRoot | Out-Null

$localAppData = [Environment]::GetFolderPath('LocalApplicationData')
if (-not $localAppData) { $localAppData = $env:LOCALAPPDATA }
$logFile = Join-Path $localAppData 'ReviewWorkbench\logs\workbench.log'
$offset = [int64]0
if (Test-Path -LiteralPath $logFile) {
    $offset = (Get-Item -LiteralPath $logFile).Length
}

$staging = Join-Path $outRoot 'dpi-staging'
if (Test-Path -LiteralPath $staging) { Remove-Item -LiteralPath $staging -Recurse -Force }
New-Item -ItemType Directory -Force -Path $staging | Out-Null

Write-Host "Phase 0 DPI check: $Exe"
Write-Host "Staging output: $staging"

$driverArgs = @(
    '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $driver,
    '-Exe', $Exe,
    '-OutDir', $staging,
    '-StepsFile', $steps,
    '-WorkingDirectory', $repo,
    '-WaitSeconds', '45',
    '-SettleMilliseconds', '2000'
)
$null = & powershell.exe @driverArgs
$driverExit = $LASTEXITCODE
Start-Sleep -Milliseconds 250

# Copy the workbench.log bytes produced by this run.
$logText = ''
if (Test-Path -LiteralPath $logFile) {
    $share = [System.IO.FileShare]::ReadWrite
    $fs = [System.IO.File]::Open($logFile, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, $share)
    try {
        if ($offset -gt $fs.Length) { $offset = 0 }
        $fs.Position = $offset
        $remaining = [int64]($fs.Length - $offset)
        if ($remaining -gt 0) {
            $buf = New-Object byte[] ([int]$remaining)
            $read = 0
            while ($read -lt $buf.Length) {
                $n = $fs.Read($buf, $read, $buf.Length - $read)
                if ($n -le 0) { break }
                $read += $n
            }
            if ($read -lt $buf.Length) {
                $trim = New-Object byte[] $read
                [Array]::Copy($buf, $trim, $read)
                $buf = $trim
            }
            [System.IO.File]::WriteAllBytes((Join-Path $staging 'workbench.log'), $buf)
            $logText = [System.Text.Encoding]::UTF8.GetString($buf)
        }
    } finally {
        $fs.Close()
    }
}

$failures = New-Object System.Collections.ArrayList
if ($driverExit -ne 0) { [void]$failures.Add("ui-driver exit code $driverExit") }
$driverLogPath = Join-Path $staging 'driver-log.json'
$dpiValue = $null
$awareness = ''
$driverScale = ''
if (-not (Test-Path -LiteralPath $driverLogPath)) {
    [void]$failures.Add('driver-log.json missing')
} else {
    $log = Get-Content -LiteralPath $driverLogPath -Raw -Encoding UTF8 | ConvertFrom-Json
    if (-not $log.window_found) { [void]$failures.Add('window not found') }
    $stepsList = @($log.steps)
    foreach ($st in $stepsList) {
        $res = [string]$st.result
        if ($res -match '^skipped') { [void]$failures.Add("step skipped: $($st.step) -> $res") }
        elseif ($res -match '^error') { [void]$failures.Add("step error: $($st.step) -> $res") }
    }
    $dpiStep = $stepsList | Where-Object { $_.step -eq 'dpi' } | Select-Object -First 1
    if (-not $dpiStep) {
        [void]$failures.Add('dpi step missing')
    } else {
        $dpiText = [string]$dpiStep.result
        $m = [regex]::Match($dpiText, 'window_dpi=(\d+)')
        if ($m.Success) { $dpiValue = $m.Groups[1].Value } else { [void]$failures.Add("cannot parse window_dpi from: $dpiText") }
        $sm = [regex]::Match($dpiText, 'scale=([0-9.]+)')
        if ($sm.Success) { $driverScale = $sm.Groups[1].Value }
        if ($dpiText -match 'PerMonitorV2') { $awareness = 'PerMonitorV2' } elseif ($dpiText -match 'awareness=([A-Za-z]+)') { $awareness = $Matches[1] }
        if ($dpiText -notmatch 'PerMonitorV2') { [void]$failures.Add("window is not PerMonitorV2: $dpiText") }
    }
    if (-not $log.stopped_by_script) { [void]$failures.Add('driver did not stop the process') }
}
$shotPath = Join-Path $staging 'screenshot.png'
if (-not (Test-Path -LiteralPath $shotPath)) { [void]$failures.Add('screenshot.png missing') }

$logScale = ''
$lm = [regex]::Match($logText, 'window opened: .*scale_factor=([0-9.]+)')
if ($lm.Success) { $logScale = $lm.Groups[1].Value }
if (-not $logScale) { [void]$failures.Add('scale_factor line not found in workbench.log') }
if ($logText -notmatch 'Using GPU: ') { [void]$failures.Add('GPU log line not captured in workbench.log') }

if (-not $dpiValue) { $dpiValue = 'unknown' }
$targetName = 'dpi-' + $dpiValue
$targetDir = Join-Path $outRoot $targetName
if (Test-Path -LiteralPath $targetDir) { Remove-Item -LiteralPath $targetDir -Recurse -Force }
Move-Item -LiteralPath $staging -Destination $targetDir

$info = @(
    'Phase 0 DPI evidence',
    ('timestamp=' + (Get-Date).ToString('s')),
    ('exe=' + $Exe),
    ('window_dpi=' + $dpiValue),
    ('dpi_pct=' + [string]([math]::Round([double]$dpiValue / 96.0 * 100.0, 1))),
    ('awareness=' + $awareness),
    ('driver_scale=' + $driverScale),
    ('logged_scale_factor=' + $logScale),
    ('screenshot=' + (Join-Path $targetDir 'screenshot.png')),
    ('driver_log=' + (Join-Path $targetDir 'driver-log.json')),
    ('workbench_log=' + (Join-Path $targetDir 'workbench.log'))
)
[System.IO.File]::WriteAllText((Join-Path $targetDir 'dpi-info.txt'), (($info -join "`r`n") + "`r`n"), (New-Object System.Text.UTF8Encoding $false))

Write-Host ""
Write-Host ("DPI result: window_dpi=" + $dpiValue + " awareness=" + $awareness + " driver_scale=" + $driverScale + " logged_scale_factor=" + $logScale)
Write-Host ("Evidence directory: " + $targetDir)
if ($failures.Count -gt 0) {
    Write-Host "DPI check FAILED:"
    foreach ($f in $failures) { Write-Host ("  - " + $f) }
} else {
    Write-Host "DPI check PASSED."
}
Write-Host ""
Write-Host "Manual high-DPI acceptance instructions:"
Write-Host "  1. Open Windows Settings > System > Display > Scale."
Write-Host "  2. Select 125%, 150% or 200% (sign out and back in if Windows asks)."
Write-Host "  3. Re-run: powershell -NoProfile -ExecutionPolicy Bypass -File tools\phase0-dpi-check.ps1"
Write-Host "  4. Confirm the status bar shows the matching Scale factor (1.25, 1.50 or 2.00),"
Write-Host "     the layout has no clipped or overlapping text, and the screenshot in"
Write-Host "     docs\screenshots\phase0\dpi-<dpi>\ looks correct."
Write-Host "  5. Restore the original display scaling when done."
if ($failures.Count -gt 0) { exit 1 }
exit 0
