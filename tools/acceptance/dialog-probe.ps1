<#
.SYNOPSIS
  While the app is blocked on the native path-picker, sample the process windows and
  record whether a picker window exists and whether the main window is disabled.
  Pure ASCII PowerShell 5.1.
#>
param(
    [Parameter(Mandatory = $true)][string]$LogFile,
    [Parameter(Mandatory = $true)][string]$Marker,
    [Parameter(Mandatory = $true)][string]$DataDir,
    [Parameter(Mandatory = $true)][string]$OutFile,
    [int]$TimeoutSeconds = 30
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

if (-not ('P37Win' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public class P37Win {
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool IsWindowEnabled(IntPtr h);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder sb, int max);
    public static string Dump(uint target) {
        var sb = new StringBuilder();
        int count = 0;
        EnumWindows((h, l) => {
            uint p; GetWindowThreadProcessId(h, out p);
            if (p == target) {
                count++;
                var t = new StringBuilder(512); GetWindowText(h, t, 512);
                var c = new StringBuilder(256); GetClassName(h, c, 256);
                sb.AppendLine("window: class=" + c.ToString() + " title=" + t.ToString() + " visible=" + IsWindowVisible(h) + " enabled=" + IsWindowEnabled(h));
            }
            return true;
        }, IntPtr.Zero);
        return "window_count=" + count + "\n" + sb.ToString();
    }
}
'@
}

try {
    $re = New-Object System.Text.RegularExpressions.Regex($Marker)
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    $found = $false
    while ((Get-Date) -lt $deadline) {
        if ($re.IsMatch((Read-SharedUtf8 $LogFile))) { $found = $true; break }
        Start-Sleep -Milliseconds 100
    }
    if (-not $found) {
        [System.IO.File]::WriteAllText($OutFile, "probe_error=marker not observed`n", $utf8NoBom)
        exit 1
    }
    Start-Sleep -Milliseconds 900
    $needle = $DataDir.ToLowerInvariant()
    $procs = @(Get-CimInstance Win32_Process -Filter "Name='review-workbench.exe'" | Where-Object { $_.CommandLine -and $_.CommandLine.ToLowerInvariant().Contains($needle) })
    if ($procs.Count -eq 0) {
        [System.IO.File]::WriteAllText($OutFile, "probe_error=process not found`n", $utf8NoBom)
        exit 1
    }
    $targetPid = [int]$procs[0].ProcessId
    $text = "pid=$targetPid`n" + [P37Win]::Dump([uint32]$targetPid)
    [System.IO.File]::WriteAllText($OutFile, $text, $utf8NoBom)
    exit 0
} catch {
    try { [System.IO.File]::WriteAllText($OutFile, ("probe_error=" + $_.Exception.Message + "`n"), $utf8NoBom) } catch { }
    exit 1
}
