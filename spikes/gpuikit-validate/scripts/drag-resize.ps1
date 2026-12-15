param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [Parameter(Mandatory = $true)][string]$Out,
    [int]$WaitSeconds = 30,
    [string]$Arguments = ""
)
$ErrorActionPreference = 'Stop'
$Exe = (Resolve-Path $Exe).Path
$Out = [System.IO.Path]::GetFullPath($Out)
$outDir = Split-Path -Parent $Out
if (-not (Test-Path $outDir)) { New-Item -ItemType Directory -Force $outDir | Out-Null }

Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @"
using System;
using System.Drawing;
using System.Runtime.InteropServices;
public static class DragNative {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr lParam);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT rect);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hWnd, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint dx, uint dy, uint data, UIntPtr extra);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    public static IntPtr Find(uint pid) {
        IntPtr best = IntPtr.Zero; long bestArea = 0;
        EnumWindows(delegate (IntPtr h, IntPtr l) {
            uint p; GetWindowThreadProcessId(h, out p);
            if (p == pid && IsWindowVisible(h)) {
                RECT r; GetWindowRect(h, out r);
                long a = (long)(r.Right - r.Left) * (r.Bottom - r.Top);
                if (a > bestArea) { bestArea = a; best = h; }
            }
            return true;
        }, IntPtr.Zero);
        return best;
    }
    public static void Capture(IntPtr h, string path) {
        RECT r; GetWindowRect(h, out r);
        int w = r.Right - r.Left, hh = r.Bottom - r.Top;
        using (Bitmap bmp = new Bitmap(w, hh)) {
            using (Graphics g = Graphics.FromImage(bmp)) {
                IntPtr hdc = g.GetHdc();
                PrintWindow(h, hdc, 2);
                g.ReleaseHdc(hdc);
            }
            bmp.Save(path, System.Drawing.Imaging.ImageFormat.Png);
        }
    }
    public static void Drag(int x1, int y1, int x2, int y2) {
        SetCursorPos(x1, y1);
        System.Threading.Thread.Sleep(150);
        mouse_event(0x0002, 0, 0, 0, UIntPtr.Zero);
        System.Threading.Thread.Sleep(100);
        for (int i = 1; i <= 20; i++) {
            SetCursorPos(x1 + (x2 - x1) * i / 20, y1 + (y2 - y1) * i / 20);
            System.Threading.Thread.Sleep(20);
        }
        mouse_event(0x0004, 0, 0, 0, UIntPtr.Zero);
        System.Threading.Thread.Sleep(300);
    }
}
"@
[DragNative]::SetProcessDPIAware() | Out-Null

if ($Arguments.Trim().Length -gt 0) {
    $proc = Start-Process -FilePath $Exe -ArgumentList $Arguments.Split(' ') -PassThru
} else {
    $proc = Start-Process -FilePath $Exe -PassThru
}
try {
    $hwnd = [IntPtr]::Zero
    for ($i = 0; $i -lt $WaitSeconds * 4; $i++) {
        $hwnd = [DragNative]::Find([uint32]$proc.Id)
        if ($hwnd -ne [IntPtr]::Zero) { break }
        Start-Sleep -Milliseconds 250
    }
    if ($hwnd -eq [IntPtr]::Zero) { throw "no window" }
    Start-Sleep -Milliseconds 2500
    $rect = New-Object DragNative+RECT
    [DragNative]::GetWindowRect($hwnd, [ref]$rect) | Out-Null
    $left = $rect.Left; $top = $rect.Top; $width = $rect.Right - $rect.Left
    [DragNative]::SetForegroundWindow($hwnd) | Out-Null
    Start-Sleep -Milliseconds 500

    $before = [System.IO.Path]::ChangeExtension($Out, '.before.png')
    [DragNative]::Capture($hwnd, $before)

    # Left divider at about x=300; right divider at about width-350.
    [DragNative]::Drag($left + 300, $top + 460, $left + 370, $top + 460)
    Start-Sleep -Milliseconds 500
    [DragNative]::Drag($left + $width - 350, $top + 460, $left + $width - 420, $top + 460)
    Start-Sleep -Milliseconds 800
    [DragNative]::Capture($hwnd, $Out)

    Write-Output (ConvertTo-Json @{ pid = $proc.Id; rect = "$($rect.Left),$($rect.Top) $($rect.Right - $rect.Left)x$($rect.Bottom - $rect.Top)"; before = $before; after = $Out } -Compress)
} finally {
    if (-not $proc.HasExited) { Stop-Process -Id $proc.Id -Force }
}
