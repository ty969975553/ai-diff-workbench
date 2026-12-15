<#
.SYNOPSIS
  Wait for a log marker, then edit a materialized version directory (or any target dir)
  according to a JSON plan. Used by the Phase 3-7 UI acceptance runner to perform the
  external edits a simulated external actor makes while the app is open.

.DESCRIPTION
  Pure ASCII PowerShell 5.1. Polls -LogFile (UTF-8, shared read) until -Marker (regex)
  matches at least -MinCount times (default 1), then:
    - determines the target directory: if -TargetDir is empty the first regex capture
      group of the matched line is used; otherwise -TargetDir is used with {SESSION}
      replaced by capture group 1;
    - optionally snapshots the fingerprints (relative path | size | sha256 | mtime ticks)
      of a sibling directory (-SiblingName, relative to the target's parent) into
      -SiblingOut before editing;
    - applies -PlanFile: { "files": [ { "path": "...", "content": "..." } ],
      "delete": [ "..." ] } (UTF-8 JSON; files are written as UTF-8 without BOM);
    - writes -DoneFile with the applied summary.

.PARAMETER LogFile
  Application log file to watch (UTF-8).

.PARAMETER Marker
  .NET regex that triggers the edit.

.PARAMETER MinCount
  Minimum number of matches required in the log before editing (default 1).

.PARAMETER TargetDir
  Target directory. Empty: use regex group 1 of the matched line.
  Placeholder {SESSION} is replaced by regex group 1.

.PARAMETER PlanFile
  JSON edit plan.

.PARAMETER SiblingName
  Optional sibling directory name (under the target's parent) to fingerprint before editing.

.PARAMETER SiblingOut
  Output file for the sibling fingerprint.

.PARAMETER DoneFile
  Written when the edit has been applied (or on failure, with ERROR prefix).

.PARAMETER TimeoutSeconds
  Give up after this many seconds.
#>
param(
    [Parameter(Mandatory = $true)][string]$LogFile,
    [Parameter(Mandatory = $true)][string]$Marker,
    [int]$MinCount = 1,
    [string]$TargetDir = "",
    [Parameter(Mandatory = $true)][string]$PlanFile,
    [string]$SiblingName = "",
    [string]$SiblingOut = "",
    [Parameter(Mandatory = $true)][string]$DoneFile,
    [int]$TimeoutSeconds = 60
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

function Get-TreeFingerprint([string]$Root) {
    $base = (Get-Item -LiteralPath $Root).FullName.TrimEnd('\')
    $rows = New-Object System.Collections.ArrayList
    Get-ChildItem -LiteralPath $Root -Recurse -Force -File | Sort-Object FullName | ForEach-Object {
        $rel = $_.FullName.Substring($base.Length + 1)
        $hash = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        [void]$rows.Add(($rel + '|' + $_.Length + '|' + $hash + '|' + $_.LastWriteTimeUtc.Ticks))
    }
    return @($rows)
}

try {
    $re = New-Object System.Text.RegularExpressions.Regex($Marker)
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    $match = $null
    while ((Get-Date) -lt $deadline) {
        $text = Read-SharedUtf8 $LogFile
        $matchesAll = $re.Matches($text)
        if ($matchesAll.Count -ge $MinCount) {
            $match = $matchesAll[$MinCount - 1]
            break
        }
        Start-Sleep -Milliseconds 120
    }
    if ($null -eq $match) {
        [System.IO.File]::WriteAllText($DoneFile, "ERROR: marker not found within $TimeoutSeconds s`n", $utf8NoBom)
        exit 1
    }
    $sessionCapture = ''
    if ($match.Groups.Count -gt 1) { $sessionCapture = $match.Groups[1].Value.Trim() }
    $dir = $TargetDir
    if (-not $dir) { $dir = $sessionCapture }
    $dir = $dir.Replace('{SESSION}', $sessionCapture)
    if (-not (Test-Path -LiteralPath $dir -PathType Container)) {
        [System.IO.File]::WriteAllText($DoneFile, ("ERROR: target dir not found: " + $dir + "`n"), $utf8NoBom)
        exit 1
    }

    $lines = New-Object System.Collections.ArrayList
    [void]$lines.Add("target_dir=$dir")
    if ($SiblingName) {
        $sib = Join-Path (Split-Path -Parent $dir) $SiblingName
        if (-not (Test-Path -LiteralPath $sib -PathType Container)) {
            [System.IO.File]::WriteAllText($DoneFile, ("ERROR: sibling dir not found: " + $sib + "`n"), $utf8NoBom)
            exit 1
        }
        $fp = Get-TreeFingerprint $sib
        if ($SiblingOut) {
            [System.IO.File]::WriteAllText($SiblingOut, (($fp -join "`n") + "`n"), $utf8NoBom)
        }
        [void]$lines.Add("sibling=$sib")
        [void]$lines.Add("sibling_files=$($fp.Count)")
    }

    $planText = [System.IO.File]::ReadAllText($PlanFile, [System.Text.Encoding]::UTF8)
    $plan = $planText | ConvertFrom-Json
    if ($plan.PSObject.Properties.Name -contains 'files') {
        foreach ($item in @($plan.files)) {
            $rel = ([string]$item.path).Replace('/', '\')
            $dest = Join-Path $dir $rel
            $parent = Split-Path -Parent $dest
            if ($parent -and -not (Test-Path -LiteralPath $parent)) {
                New-Item -ItemType Directory -Force -Path $parent | Out-Null
            }
            [System.IO.File]::WriteAllText($dest, [string]$item.content, $utf8NoBom)
            [void]$lines.Add("wrote=$($item.path)")
        }
    }
    if ($plan.PSObject.Properties.Name -contains 'delete') {
        foreach ($relRaw in @($plan.delete)) {
            $rel = ([string]$relRaw).Replace('/', '\')
            $dest = Join-Path $dir $rel
            if (Test-Path -LiteralPath $dest -PathType Leaf) {
                Remove-Item -LiteralPath $dest -Force
                [void]$lines.Add("deleted=$relRaw")
            }
        }
    }
    [void]$lines.Add("done=1")
    [System.IO.File]::WriteAllText($DoneFile, (($lines -join "`n") + "`n"), $utf8NoBom)
    exit 0
} catch {
    try { [System.IO.File]::WriteAllText($DoneFile, ("ERROR: " + $_.Exception.Message + "`n"), $utf8NoBom) } catch { }
    exit 1
}
