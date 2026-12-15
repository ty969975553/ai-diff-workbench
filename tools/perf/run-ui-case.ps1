<#
.SYNOPSIS
  Run one UI performance case with tools\ui-driver.ps1 and RW_FRAME_STATS=1.

.DESCRIPTION
  Uses a fresh temp --data-dir under target\perf\runs\<Name>\data (never the real
  %LOCALAPPDATA%\ReviewWorkbench), captures driver artifacts and screenshots into
  docs\reports\perf\ui-<Name>\, then copies <data-dir>\logs\workbench.log next to them.
  The driver stops only the review-workbench process it started.
#>
param(
    [Parameter(Mandatory = $true)][string]$Name,
    [Parameter(Mandatory = $true)][string]$StepsFile,
    [Parameter(Mandatory = $true)][string]$Left,
    [Parameter(Mandatory = $true)][string]$Right,
    [string]$OutRoot = "",
    [string]$RunRoot = "",
    [string]$Exe = "",
    [string]$ExtraAppArgs = ""
)
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
if (-not $OutRoot) { $OutRoot = Join-Path $repo 'docs\reports\perf' }
if (-not $RunRoot) { $RunRoot = Join-Path $repo 'target\perf\runs' }
if (-not $Exe) { $Exe = Join-Path $repo 'target\release\review-workbench.exe' }
$steps = (Resolve-Path $StepsFile).Path
$leftPath = (Resolve-Path $Left).Path
$rightPath = (Resolve-Path $Right).Path
$runDir = Join-Path $RunRoot $Name
$dataDir = Join-Path $runDir 'data'
$outDir = Join-Path $OutRoot ("ui-" + $Name)
if (Test-Path $runDir) { Remove-Item -Recurse -Force $runDir }
if (Test-Path $outDir) { Remove-Item -Recurse -Force $outDir }
New-Item -ItemType Directory -Force $runDir | Out-Null
New-Item -ItemType Directory -Force $outDir | Out-Null

$env:RW_FRAME_STATS = '1'
$argLine = "--data-dir `"$dataDir`" `"$leftPath`" `"$rightPath`""
if ($ExtraAppArgs) { $argLine = "$argLine $ExtraAppArgs" }
Write-Output ("case={0} steps={1} out={2}" -f $Name, $steps, $outDir)
$result = & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $repo 'tools\ui-driver.ps1') `
    -Exe $Exe -OutDir $outDir -StepsFile $steps -Arguments $argLine -WaitSeconds 60 -SettleMilliseconds 500
$result | Out-File -Encoding utf8 (Join-Path $outDir 'driver-summary.txt')
$logPath = Join-Path $dataDir 'logs\workbench.log'
if (Test-Path $logPath) {
    Copy-Item $logPath (Join-Path $outDir 'workbench.log') -Force
} else {
    Write-Output "WARNING: log file not found at $logPath"
}
Write-Output ("driver-summary: " + (Join-Path $outDir 'driver-summary.txt'))
Write-Output ("workbench-log: " + (Join-Path $outDir 'workbench.log'))
