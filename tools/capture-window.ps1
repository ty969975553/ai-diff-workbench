<#
.SYNOPSIS
  Launch a GUI executable, wait for its top-level window, capture that window to PNG,
  then stop the process (only the PID this script started).

.DESCRIPTION
  Used to verify what a GPUI window actually renders. Captures with PrintWindow
  (PW_RENDERFULLCONTENT, works for DirectX/DirectComposition content even when occluded);
  falls back to bringing the window to the front and copying the screen region when the
  PrintWindow result is blank. Writes <Out>.stdout.txt / <Out>.stderr.txt next to the PNG
  and prints a JSON summary (pid, title, rect, dpi, capture method, exit state).

.EXAMPLE
  powershell -NoProfile -ExecutionPolicy Bypass -File tools\capture-window.ps1 `
      -Exe spikes\gpui-validate\target\debug\gpui-validate.exe -Out spikes\gpui-validate\shot.png -WaitSeconds 30
#>
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [string]$Out = "",
    [int]$WaitSeconds = 30,
    [int]$SettleMilliseconds = 2500,
    [string]$Arguments = "",
    [string]$WorkingDirectory = "",
    [switch]$KeepRunning
)
$ErrorActionPreference = 'Stop'

$Exe = (Resolve-Path $Exe).Path
if (-not $Out) { $Out = Join-Path (Split-Path $Exe) 'window.png' }
$Out = [System.IO.Path]::GetFullPath($Out)
$outDir = Split-Path -Parent $Out
if (-not (Test-Path $outDir)) { New-Item -ItemType Directory -Force $outDir | Out-Null }
if (-not $WorkingDirectory) { $WorkingDirectory = (Get-Location).Path }
$stdout = [System.IO.Path]::ChangeExtension($Out, '.stdout.txt')
$stderr = [System.IO.Path]::ChangeExtension($Out, '.stderr.txt')

if (-not ('CapNative' -as [type])) {
Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @"
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
public static class CapNative {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr lParam);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT rect);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hWnd, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr hWnd);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr hWnd, System.Text.StringBuilder sb, int max);

    public static IntPtr FindLargestVisibleWindow(uint pid) {
        IntPtr best = IntPtr.Zero; long bestArea = 0;
        EnumWindows(delegate (IntPtr h, IntPtr l) {
            uint p; GetWindowThreadProcessId(h, out p);
            if (p == pid && IsWindowVisible(h)) {
                RECT r; GetWindowRect(h, out r);
                long area = (long)(r.Right - r.Left) * (long)(r.Bottom - r.Top);
                if (area > bestArea) { bestArea = area; best = h; }
            }
            return true;
        }, IntPtr.Zero);
        return best;
    }

    public static string Title(IntPtr h) {
        var sb = new System.Text.StringBuilder(512); GetWindowText(h, sb, 512); return sb.ToString();
    }

    static bool MostlyUniform(Bitmap bmp) {
        int same = 0, total = 0; Color first = bmp.GetPixel(0, 0);
        int sy = Math.Max(1, bmp.Height / 40), sx = Math.Max(1, bmp.Width / 40);
        for (int y = 0; y < bmp.Height; y += sy)
            for (int x = 0; x < bmp.Width; x += sx) {
                Color c = bmp.GetPixel(x, y); total++;
                if (Math.Abs(c.R - first.R) < 4 && Math.Abs(c.G - first.G) < 4 && Math.Abs(c.B - first.B) < 4) same++;
            }
        return total > 0 && same * 100 / total > 98;
    }

    public static string Capture(IntPtr h, string path) {
        RECT r; GetWindowRect(h, out r);
        int w = r.Right - r.Left, ht = r.Bottom - r.Top;
        if (w <= 0 || ht <= 0) return "empty-rect";
        using (var bmp = new Bitmap(w, ht, PixelFormat.Format32bppArgb)) {
            bool ok;
            using (var g = Graphics.FromImage(bmp)) {
                IntPtr hdc = g.GetHdc();
                ok = PrintWindow(h, hdc, 2); // PW_RENDERFULLCONTENT
                g.ReleaseHdc(hdc);
            }
            if (ok && !MostlyUniform(bmp)) { bmp.Save(path, ImageFormat.Png); return "printwindow"; }
        }
        SetForegroundWindow(h);
        System.Threading.Thread.Sleep(700);
        GetWindowRect(h, out r);
        w = r.Right - r.Left; ht = r.Bottom - r.Top;
        using (var bmp = new Bitmap(w, ht, PixelFormat.Format32bppArgb)) {
            using (var g = Graphics.FromImage(bmp)) { g.CopyFromScreen(r.Left, r.Top, 0, 0, new Size(w, ht)); }
            bmp.Save(path, ImageFormat.Png);
        }
        return "copyfromscreen";
    }
}
"@
}

[CapNative]::SetProcessDPIAware() | Out-Null

$startArgs = @{
    FilePath               = $Exe
    WorkingDirectory       = $WorkingDirectory
    PassThru               = $true
    RedirectStandardOutput = $stdout
    RedirectStandardError  = $stderr
}
if ($Arguments) { $startArgs.ArgumentList = $Arguments }
$started = Get-Date
$proc = Start-Process @startArgs
$null = $proc.Handle  # keep a handle so ExitCode stays readable after exit

$hwnd = [IntPtr]::Zero
$deadline = $started.AddSeconds($WaitSeconds)
while ((Get-Date) -lt $deadline) {
    if ($proc.HasExited) { break }
    $hwnd = [CapNative]::FindLargestVisibleWindow([uint32]$proc.Id)
    if ($hwnd -ne [IntPtr]::Zero) { break }
    Start-Sleep -Milliseconds 200
}

$result = [ordered]@{
    pid                 = $proc.Id
    exe                 = $Exe
    window_found        = ($hwnd -ne [IntPtr]::Zero)
    seconds_to_window   = $null
    title               = $null
    rect                = $null
    dpi                 = $null
    capture_method      = $null
    screenshot          = $null
    exited_on_its_own   = $false
    exit_code           = $null
    stopped_by_script   = $false
    stdout              = $stdout
    stderr              = $stderr
}

if ($hwnd -ne [IntPtr]::Zero) {
    $result.seconds_to_window = [math]::Round(((Get-Date) - $started).TotalSeconds, 2)
    Start-Sleep -Milliseconds $SettleMilliseconds
    $rect = New-Object CapNative+RECT
    [CapNative]::GetWindowRect($hwnd, [ref]$rect) | Out-Null
    $result.title = [CapNative]::Title($hwnd)
    $result.rect = "$($rect.Left),$($rect.Top) $($rect.Right - $rect.Left)x$($rect.Bottom - $rect.Top)"
    $result.dpi = [CapNative]::GetDpiForWindow($hwnd)
    $result.capture_method = [CapNative]::Capture($hwnd, $Out)
    $result.screenshot = $Out
}

if ($proc.HasExited) {
    $result.exited_on_its_own = $true
    $result.exit_code = $proc.ExitCode
} elseif (-not $KeepRunning) {
    Stop-Process -Id $proc.Id -Force -Confirm:$false
    $result.stopped_by_script = $true
}

$result | ConvertTo-Json
