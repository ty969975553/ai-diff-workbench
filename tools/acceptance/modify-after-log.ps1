<#
.SYNOPSIS
  Wait until the app log contains a marker, then modify a file on disk (F5 test helper).

.DESCRIPTION
  Pure ASCII PowerShell 5.1. Polls -LogFile (UTF-8) for the literal -Marker,
  appends -AppendText to -FilePath (creating the file if needed), writes -DoneFile,
  and exits. Times out after -TimeoutSeconds. Used by tools\acceptance.ps1 for the
  "F5 after external modification" scenario. The file is modified at most once.
#>
param(
    [Parameter(Mandatory = $true)][string]$LogFile,
    [Parameter(Mandatory = $true)][string]$Marker,
    [Parameter(Mandatory = $true)][string]$FilePath,
    [Parameter(Mandatory = $true)][string]$AppendText,
    [Parameter(Mandatory = $true)][string]$DoneFile,
    [int]$TimeoutSeconds = 40
)
$ErrorActionPreference = 'Stop'
$deadline = (Get-Date).AddSeconds($TimeoutSeconds)
$utf8 = New-Object System.Text.UTF8Encoding($false)
$modified = $false
while ((Get-Date) -lt $deadline) {
    if (Test-Path -LiteralPath $LogFile) {
        $found = $false
        try {
            $share = [System.IO.FileShare]::ReadWrite
            $fs = [System.IO.File]::Open($LogFile, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, $share)
            try {
                $sr = New-Object System.IO.StreamReader($fs, [System.Text.Encoding]::UTF8)
                $text = $sr.ReadToEnd()
                $sr.Dispose()
            } finally {
                $fs.Close()
            }
            if ($text.Contains($Marker)) { $found = $true }
        } catch {
            $found = $false
        }
        if ($found) {
            if (-not $modified) {
                $existing = ''
                if (Test-Path -LiteralPath $FilePath) {
                    $existing = [System.IO.File]::ReadAllText($FilePath, $utf8)
                }
                if (-not $existing.EndsWith("`n")) { $existing += "`n" }
                [System.IO.File]::WriteAllText($FilePath, ($existing + $AppendText + "`n"), $utf8)
                $modified = $true
            }
            try {
                [System.IO.File]::WriteAllText($DoneFile, ("modified " + $FilePath + " after marker `"" + $Marker + "`"`n"), $utf8)
                exit 0
            } catch {
                $msg = "DoneFile=[$DoneFile] Exception=" + $_.Exception.ToString()
                try { [System.IO.File]::WriteAllText($DoneFile + '.err', ($msg + "`n"), $utf8) } catch { }
                try { Add-Content -LiteralPath (Join-Path $env:TEMP 'rw-modify-helper-error.log') -Value $msg -Encoding UTF8 } catch { }
                exit 3
            }
        }
    }
    Start-Sleep -Milliseconds 100
}
try { [System.IO.File]::WriteAllText($DoneFile + '.timeout', ("timeout after " + $TimeoutSeconds + "s waiting for: " + $Marker + "`n"), $utf8) } catch { }
exit 2
