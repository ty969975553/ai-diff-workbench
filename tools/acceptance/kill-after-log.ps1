<#
.SYNOPSIS
  Force-kill the review-workbench process for a given --data-dir once a log marker appears.
  Simulates an abrupt process termination (spec 16 #23: session recovery after abnormal exit).
#>
param(
    [Parameter(Mandatory = $true)][string]$LogFile,
    [Parameter(Mandatory = $true)][string]$Marker,
    [int]$MinCount = 1,
    [Parameter(Mandatory = $true)][string]$DataDir,
    [Parameter(Mandatory = $true)][string]$DoneFile,
    [int]$TimeoutSeconds = 60,
    [int]$DelayMs = 0
)
$ErrorActionPreference = 'Stop'
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)

function Read-SharedUtf8([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return '' }
    try {
        $fs = [System.IO.File]::Open($Path, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::ReadWrite)
        try {
            $sr = New-Object System.IO.StreamReader($fs, [System.Text.Encoding]::UTF8, $true)
            return $sr.ReadToEnd()
        } finally { $fs.Dispose() }
    } catch { return '' }
}

try {
    $re = New-Object System.Text.RegularExpressions.Regex($Marker)
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    $found = $false
    while ((Get-Date) -lt $deadline) {
        $text = Read-SharedUtf8 $LogFile
        if ($re.Matches($text).Count -ge $MinCount) { $found = $true; break }
        Start-Sleep -Milliseconds 100
    }
    if (-not $found) {
        [System.IO.File]::WriteAllText($DoneFile, "ERROR: marker not found`n", $utf8NoBom)
        exit 1
    }
    Start-Sleep -Milliseconds 250
    if ($DelayMs -gt 0) { Start-Sleep -Milliseconds $DelayMs }
    $needle = $DataDir.ToLowerInvariant()
    $procs = @(Get-CimInstance Win32_Process -Filter "Name='review-workbench.exe'" | Where-Object { $_.CommandLine -and $_.CommandLine.ToLowerInvariant().Contains($needle) })
    if ($procs.Count -eq 0) {
        [System.IO.File]::WriteAllText($DoneFile, "ERROR: app process not found for data dir`n", $utf8NoBom)
        exit 1
    }
    $killed = @()
    foreach ($p in $procs) {
        $targetPid = [int]$p.ProcessId
        try { Stop-Process -Id $targetPid -Force -ErrorAction Stop; $killed += $targetPid } catch { }
    }
    Start-Sleep -Milliseconds 400
    $alive = @()
    foreach ($targetPid in $killed) {
        $still = Get-Process -Id $targetPid -ErrorAction SilentlyContinue
        if ($still) { $alive += $targetPid }
    }
    $textOut = "killed=" + ($killed -join ',') + "`nalive=" + ($alive -join ',') + "`nmarker_count=" + $re.Matches((Read-SharedUtf8 $LogFile)).Count + "`n"
    [System.IO.File]::WriteAllText($DoneFile, $textOut, $utf8NoBom)
    exit 0
} catch {
    try { [System.IO.File]::WriteAllText($DoneFile, ("ERROR: " + $_.Exception.Message + "`n"), $utf8NoBom) } catch { }
    exit 1
}
