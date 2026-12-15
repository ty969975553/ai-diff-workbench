<#
.SYNOPSIS
  Control experiment for the locked-desktop native file dialog limitation:
  launches an independent WinForms process that opens a standard OpenFileDialog on its
  own Form, then enumerates that process's windows and records whether the owner form
  is disabled and whether any dialog window became visible.
  Pure ASCII PowerShell 5.1.
#>
param(
    [Parameter(Mandatory = $true)][string]$OutFile
)
$ErrorActionPreference = 'Stop'
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
$dir = Join-Path ([System.IO.Path]::GetTempPath()) ("rw-dlg-control-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Force -Path $dir | Out-Null
$inner = @'
Add-Type -AssemblyName System.Windows.Forms
$form = New-Object System.Windows.Forms.Form
$form.Text = 'RW-DLG-CONTROL-OWNER'
$form.Width = 420; $form.Height = 180
$form.Add_Shown({
  Start-Sleep -Milliseconds 500
  $dlg = New-Object System.Windows.Forms.OpenFileDialog
  $dlg.Title = 'RW-DLG-CONTROL-PICK'
  $dlg.CheckFileExists = $true
  $r = $dlg.ShowDialog($form)
})
[System.Windows.Forms.Application]::Run($form)
'@
$innerPath = Join-Path $dir 'inner.ps1'
[System.IO.File]::WriteAllText($innerPath, $inner, $utf8NoBom)

if (-not ('P37CtlWin' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public class P37CtlWin {
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool IsWindowEnabled(IntPtr h);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder sb, int max);
    public static string Dump(uint target) {
        var sb = new StringBuilder();
        int visible = 0, count = 0;
        EnumWindows((h, l) => {
            uint p; GetWindowThreadProcessId(h, out p);
            if (p == target) {
                count++;
                var t = new StringBuilder(512); GetWindowText(h, t, 512);
                var c = new StringBuilder(256); GetClassName(h, c, 256);
                bool vis = IsWindowVisible(h);
                if (vis) visible++;
                sb.AppendLine("window: class=" + c.ToString() + " title=" + t.ToString() + " visible=" + vis + " enabled=" + IsWindowEnabled(h));
            }
            return true;
        }, IntPtr.Zero);
        return "window_count=" + count + "\nvisible_count=" + visible + "\n" + sb.ToString();
    }
}
'@
}

try {
    $proc = Start-Process powershell.exe -ArgumentList @('-NoProfile', '-STA', '-ExecutionPolicy', 'Bypass', '-File', "`"$innerPath`"") -PassThru
    Start-Sleep -Seconds 4
    $dump = [P37CtlWin]::Dump([uint32]$proc.Id)
    if (-not $proc.HasExited) { Stop-Process -Id $proc.Id -Force -Confirm:$false }
    $header = "control=winforms OpenFileDialog`npid=" + $proc.Id + "`n"
    [System.IO.File]::WriteAllText($OutFile, $header + $dump, $utf8NoBom)
    exit 0
} catch {
    [System.IO.File]::WriteAllText($OutFile, ("probe_error=" + $_.Exception.Message + "`n"), $utf8NoBom)
    exit 1
} finally {
    try { Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction SilentlyContinue } catch { }
}
