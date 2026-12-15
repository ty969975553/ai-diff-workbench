<#
.SYNOPSIS
  Drive a GUI app with real Windows input and capture screenshots between steps.

.DESCRIPTION
  Launches -Exe, waits for its largest visible top-level window, runs the steps, then stops only
  the process it started (unless -KeepRunning). Steps come from -StepsFile (UTF-8, one step per
  line; use this for non-ASCII text) or from -Steps (';'-separated). Lines starting with '#' are
  comments. Coordinates are fractions (0..1) of the window's CLIENT area.

  Steps that post messages straight to the target window (no focus change, never touch other windows):
    wait:<ms>                      sleep
    shot:<name>                    capture the window to <OutDir>\<name>.png
    move:<fx>,<fy>                 WM_MOUSEMOVE (hover)
    click:<fx>,<fy>                WM_MOUSEMOVE + WM_LBUTTONDOWN + WM_LBUTTONUP
    rclick:<fx>,<fy>               right click
    drag:<fx1>,<fy1>,<fx2>,<fy2>   left-button drag in 10 steps
    wheel:<fx>,<fy>,<notches>      WM_MOUSEWHEEL; notches < 0 scrolls DOWN, > 0 scrolls UP
    hwheel:<fx>,<fy>,<notches>     WM_MOUSEHWHEEL; notches > 0 scrolls RIGHT
    postkey:<key>                  WM_KEYDOWN/WM_KEYUP without modifiers (pagedown, down, f7, a, ...)
    postchar:<text>                WM_CHAR per UTF-16 unit (text input without IME composition)
    postcombo:<combo>              posted key combo with temporary keyboard state (ctrl+f, alt+down, ...);
                                   works on a locked desktop where SendInput steps are skipped
  Steps that use SendInput (the real OS input path). The window is brought to the foreground first;
  the step is SKIPPED if it is not the foreground window, so input never lands in another app:
    key:<combo>                    e.g. ctrl+q, alt+down, ctrl+shift+p, pagedown, f7, enter
    type:<text>                    KEYEVENTF_UNICODE text (works for CJK without an IME)
    realclick:<fx>,<fy>            moves the real cursor there and clicks (cursor restored after)
    realwheel:<fx>,<fy>,<notches>  moves the real cursor there and wheels (cursor restored after)
  Window and evidence steps:
    resize:<w>,<h>                 resize the window (physical pixels, position kept)
    maximize / restore             ShowWindow SW_MAXIMIZE / SW_RESTORE
    dpi                            log DPI awareness context (expects PerMonitorV2) and window DPI
    modules                        log graphics DLLs loaded by the app (d3d11, dxgi, dcomp, dwrite, ...)
    gpu:<ms>                       sample WMI GPU-engine utilization of the app's PID for <ms> milliseconds

  Output: <OutDir>\driver-log.json (one entry per step), <OutDir>\app.stdout.txt and
  <OutDir>\app.stderr.txt (the app's output), screenshots, and a JSON summary on stdout.

  Ordering: Windows delivers posted messages to the app before queued SendInput events, so the
  driver sleeps -StepDelayMs after every input step (and longer after typing) to keep steps in order.

.EXAMPLE
  powershell -NoProfile -ExecutionPolicy Bypass -File tools\ui-driver.ps1 `
      -Exe target\release\review-workbench.exe -OutDir docs\screenshots\phase0 `
      -StepsFile tools\steps\phase0.txt
#>
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [string]$OutDir = "",
    [string]$Steps = "",
    [string]$StepsFile = "",
    [string]$Arguments = "",
    [string]$WorkingDirectory = "",
    [int]$WaitSeconds = 60,
    [int]$SettleMilliseconds = 2000,
    [int]$StepDelayMs = 150,
    [switch]$KeepRunning
)
$ErrorActionPreference = 'Stop'

$Exe = (Resolve-Path $Exe).Path
if (-not $OutDir) { $OutDir = Join-Path (Split-Path $Exe) 'ui-driver' }
New-Item -ItemType Directory -Force $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path
if (-not $WorkingDirectory) { $WorkingDirectory = (Get-Location).Path }

if (-not ('UiDrv' -as [type])) {
Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Threading;

public static class UiDrv {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    [StructLayout(LayoutKind.Sequential)] public struct MOUSEINPUT { public int dx; public int dy; public uint mouseData; public uint dwFlags; public uint time; public IntPtr dwExtraInfo; }
    [StructLayout(LayoutKind.Sequential)] public struct KEYBDINPUT { public ushort wVk; public ushort wScan; public uint dwFlags; public uint time; public IntPtr dwExtraInfo; }
    [StructLayout(LayoutKind.Explicit)] public struct InputUnion { [FieldOffset(0)] public MOUSEINPUT mi; [FieldOffset(0)] public KEYBDINPUT ki; }
    [StructLayout(LayoutKind.Sequential)] public struct INPUT { public uint type; public InputUnion U; }
    public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);

    [DllImport("user32.dll")] static extern bool EnumWindows(EnumWindowsProc cb, IntPtr lParam);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT rect);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr hWnd, out RECT rect);
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr hWnd, ref POINT p);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr hWnd, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] static extern bool BringWindowToTop(IntPtr hWnd);
    [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr hWnd, int cmd);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern bool AttachThreadInput(uint idAttach, uint idAttachTo, bool fAttach);
    [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
    [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "PostMessageW")] static extern bool PostMessage(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll", SetLastError = true)] static extern uint SendInput(uint n, INPUT[] inputs, int size);
    [DllImport("user32.dll")] static extern bool GetKeyboardState(byte[] state);
    [DllImport("user32.dll")] static extern bool SetKeyboardState(byte[] state);
    [DllImport("user32.dll")] static extern bool SetProcessDpiAwarenessContext(IntPtr value);
    [DllImport("user32.dll")] static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr hWnd);
    [DllImport("user32.dll")] static extern uint MapVirtualKey(uint code, uint mapType);
    [DllImport("user32.dll")] static extern bool GetCursorPos(out POINT p);
    [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr hWnd, System.Text.StringBuilder sb, int max);
    [DllImport("user32.dll")] static extern IntPtr GetWindowDpiAwarenessContext(IntPtr hWnd);
    [DllImport("user32.dll")] static extern int GetAwarenessFromDpiAwarenessContext(IntPtr ctx);
    [DllImport("user32.dll")] static extern bool AreDpiAwarenessContextsEqual(IntPtr a, IntPtr b);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr hWnd, IntPtr after, int x, int y, int cx, int cy, uint flags);

    public static string DpiInfo(IntPtr h) {
        IntPtr ctx = GetWindowDpiAwarenessContext(h);
        int aw = GetAwarenessFromDpiAwarenessContext(ctx);
        bool pmv2 = AreDpiAwarenessContextsEqual(ctx, new IntPtr(-4));
        string name = aw == 0 ? "Unaware" : aw == 1 ? "SystemAware" : aw == 2 ? "PerMonitorAware" : ("Unknown(" + aw + ")");
        uint dpi = GetDpiForWindow(h);
        return "awareness=" + name + (pmv2 ? " (PerMonitorV2)" : "") + "; window_dpi=" + dpi + "; scale=" + (dpi / 96.0).ToString("0.00");
    }

    public static string Resize(IntPtr h, int w, int ht) {
        bool ok = SetWindowPos(h, IntPtr.Zero, 0, 0, w, ht, 0x0002 | 0x0004 | 0x0010); // NOMOVE | NOZORDER | NOACTIVATE
        return (ok ? "ok " : "error ") + Describe(h);
    }

    public static string Show(IntPtr h, int cmd) {
        ShowWindow(h, cmd);
        Thread.Sleep(300);
        return "ok " + Describe(h);
    }

    public static void InitDpi() {
        try { if (SetProcessDpiAwarenessContext(new IntPtr(-4))) return; } catch (EntryPointNotFoundException) { }
        SetProcessDPIAware();
    }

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

    public static string Title(IntPtr h) { var sb = new System.Text.StringBuilder(512); GetWindowText(h, sb, 512); return sb.ToString(); }

    public static string Describe(IntPtr h) {
        RECT w; GetWindowRect(h, out w); RECT c; GetClientRect(h, out c);
        return "window " + (w.Right - w.Left) + "x" + (w.Bottom - w.Top) + " at " + w.Left + "," + w.Top
             + "; client " + c.Right + "x" + c.Bottom + "; dpi " + GetDpiForWindow(h);
    }

    // ---------- screenshots ----------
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
        if (w <= 0 || ht <= 0) return "error: empty window rect";
        using (var bmp = new Bitmap(w, ht, PixelFormat.Format32bppArgb)) {
            bool ok;
            using (var g = Graphics.FromImage(bmp)) {
                IntPtr hdc = g.GetHdc();
                ok = PrintWindow(h, hdc, 2); // PW_RENDERFULLCONTENT
                g.ReleaseHdc(hdc);
            }
            if (ok && !MostlyUniform(bmp)) { bmp.Save(path, ImageFormat.Png); return "ok (printwindow)"; }
        }
        EnsureForeground(h);
        Thread.Sleep(500);
        GetWindowRect(h, out r);
        w = r.Right - r.Left; ht = r.Bottom - r.Top;
        using (var bmp = new Bitmap(w, ht, PixelFormat.Format32bppArgb)) {
            using (var g = Graphics.FromImage(bmp)) { g.CopyFromScreen(r.Left, r.Top, 0, 0, new Size(w, ht)); }
            bmp.Save(path, ImageFormat.Png);
        }
        return "ok (copyfromscreen)";
    }

    // ---------- coordinates ----------
    static POINT ClientPoint(IntPtr h, double fx, double fy) {
        RECT rc; GetClientRect(h, out rc);
        POINT p; p.X = (int)Math.Round((rc.Right - 1) * fx); p.Y = (int)Math.Round((rc.Bottom - 1) * fy);
        return p;
    }
    static POINT ScreenPoint(IntPtr h, POINT client) { POINT p = client; ClientToScreen(h, ref p); return p; }
    static IntPtr LParam(int lo, int hi) { return new IntPtr(((hi & 0xFFFF) << 16) | (lo & 0xFFFF)); }

    // ---------- posted messages (target window only) ----------
    public static string PostMove(IntPtr h, double fx, double fy) {
        POINT c = ClientPoint(h, fx, fy);
        PostMessage(h, 0x0200, IntPtr.Zero, LParam(c.X, c.Y));
        return "ok at client " + c.X + "," + c.Y;
    }

    public static string PostClick(IntPtr h, double fx, double fy, bool right) {
        POINT c = ClientPoint(h, fx, fy);
        IntPtr lp = LParam(c.X, c.Y);
        PostMessage(h, 0x0200, IntPtr.Zero, lp); Thread.Sleep(40);
        PostMessage(h, right ? 0x0204u : 0x0201u, new IntPtr(right ? 2 : 1), lp); Thread.Sleep(40);
        PostMessage(h, right ? 0x0205u : 0x0202u, IntPtr.Zero, lp);
        return "ok at client " + c.X + "," + c.Y;
    }

    public static string PostDrag(IntPtr h, double fx1, double fy1, double fx2, double fy2) {
        POINT a = ClientPoint(h, fx1, fy1), b = ClientPoint(h, fx2, fy2);
        PostMessage(h, 0x0200, IntPtr.Zero, LParam(a.X, a.Y)); Thread.Sleep(40);
        PostMessage(h, 0x0201, new IntPtr(1), LParam(a.X, a.Y)); Thread.Sleep(40);
        for (int i = 1; i <= 10; i++) {
            int x = a.X + (b.X - a.X) * i / 10, y = a.Y + (b.Y - a.Y) * i / 10;
            PostMessage(h, 0x0200, new IntPtr(1), LParam(x, y)); Thread.Sleep(25);
        }
        PostMessage(h, 0x0202, IntPtr.Zero, LParam(b.X, b.Y));
        return "ok from " + a.X + "," + a.Y + " to " + b.X + "," + b.Y;
    }

    public static string PostWheel(IntPtr h, double fx, double fy, int notches, bool horizontal) {
        POINT c = ClientPoint(h, fx, fy);
        POINT s = ScreenPoint(h, c);
        PostMessage(h, 0x0200, IntPtr.Zero, LParam(c.X, c.Y)); Thread.Sleep(20);
        int delta = notches > 0 ? 120 : -120;
        for (int i = 0; i < Math.Abs(notches); i++) {
            PostMessage(h, horizontal ? 0x020Eu : 0x020Au, new IntPtr((delta & 0xFFFF) << 16), LParam(s.X, s.Y));
            Thread.Sleep(16);
        }
        return "ok " + notches + " notches at client " + c.X + "," + c.Y;
    }

    public static string PostKey(IntPtr h, ushort vk, bool extended) {
        int scan = (int)MapVirtualKey(vk, 0);
        int lpDown = 1 | (scan << 16) | (extended ? (1 << 24) : 0);
        int lpUp = lpDown | (1 << 30) | (1 << 31);
        PostMessage(h, 0x0100, new IntPtr(vk), new IntPtr(lpDown)); Thread.Sleep(30);
        PostMessage(h, 0x0101, new IntPtr(vk), new IntPtr(lpUp));
        return "ok vk=0x" + vk.ToString("X2");
    }

    public static string PostChars(IntPtr h, string text) {
        foreach (char ch in text) { PostMessage(h, 0x0102, new IntPtr(ch), new IntPtr(1)); Thread.Sleep(15); }
        return "ok " + text.Length + " UTF-16 units";
    }

    // Posted key combo for locked desktops: temporarily shares the target UI thread's
    // keyboard state (AttachThreadInput + SetKeyboardState) so GPUI's GetKeyState sees the
    // modifiers, posts WM_KEYDOWN/WM_KEYUP, then restores the previous keyboard state.
    public static string PostCombo(IntPtr h, ushort[] mods, ushort vk, bool extended) {
        uint pid;
        uint targetThread = GetWindowThreadProcessId(h, out pid);
        uint me = GetCurrentThreadId();
        byte[] before = new byte[256];
        GetKeyboardState(before);
        bool attached = false;
        for (int i = 0; i < 10 && !attached; i++) {
            attached = AttachThreadInput(me, targetThread, true);
            if (!attached) Thread.Sleep(80);
        }
        if (!attached) return "error: could not attach to target input queue (win32 error " + Marshal.GetLastWin32Error() + ")";
        byte[] pressed = (byte[])before.Clone();
        foreach (ushort m in mods) {
            pressed[m] = 0x80;
            if (m == 0x11) { pressed[0xA2] = 0x80; pressed[0xA3] = 0x80; }
            else if (m == 0x10) { pressed[0xA0] = 0x80; pressed[0xA1] = 0x80; }
            else if (m == 0x12) { pressed[0xA4] = 0x80; pressed[0xA5] = 0x80; }
        }
        bool setOk = SetKeyboardState(pressed);
        int scan = (int)MapVirtualKey(vk, 0);
        long down = 1L | ((long)scan << 16) | (extended ? (1L << 24) : 0L);
        long up = down | (1L << 30) | (1L << 31);
        PostMessage(h, 0x0100, new IntPtr((int)vk), new IntPtr(down)); Thread.Sleep(45);
        PostMessage(h, 0x0101, new IntPtr((int)vk), new IntPtr(up)); Thread.Sleep(45);
        SetKeyboardState(before);
        AttachThreadInput(me, targetThread, false);
        return "ok posted combo (attached=" + attached + " set=" + setOk + ")";
    }

    // ---------- SendInput (real input path, foreground-guarded) ----------
    public static bool EnsureForeground(IntPtr h) {
        if (GetForegroundWindow() == h) return true;
        if (IsIconic(h)) ShowWindow(h, 9); // SW_RESTORE
        IntPtr fg = GetForegroundWindow();
        uint ignored;
        uint fgThread = fg == IntPtr.Zero ? 0 : GetWindowThreadProcessId(fg, out ignored);
        uint me = GetCurrentThreadId();
        bool attached = fgThread != 0 && fgThread != me && AttachThreadInput(me, fgThread, true);
        BringWindowToTop(h);
        SetForegroundWindow(h);
        if (attached) AttachThreadInput(me, fgThread, false);
        for (int i = 0; i < 40 && GetForegroundWindow() != h; i++) Thread.Sleep(25);
        return GetForegroundWindow() == h;
    }

    static INPUT KeyInput(ushort vk, ushort scan, uint flags) {
        INPUT i = new INPUT(); i.type = 1; i.U.ki.wVk = vk; i.U.ki.wScan = scan; i.U.ki.dwFlags = flags; return i;
    }
    static INPUT MouseInput(uint data, uint flags) {
        INPUT i = new INPUT(); i.type = 0; i.U.mi.mouseData = data; i.U.mi.dwFlags = flags; return i;
    }

    static string Send(IntPtr h, List<INPUT> list) {
        if (GetForegroundWindow() != h) return "skipped: target lost the foreground";
        uint sent = SendInput((uint)list.Count, list.ToArray(), Marshal.SizeOf(typeof(INPUT)));
        if (sent != list.Count) return "error: SendInput sent " + sent + "/" + list.Count + " (win32 error " + Marshal.GetLastWin32Error() + ")";
        return "ok";
    }

    public static string SendCombo(IntPtr h, ushort[] mods, ushort vk, bool extended) {
        if (!EnsureForeground(h)) return "skipped: target could not be brought to the foreground";
        List<INPUT> list = new List<INPUT>();
        foreach (ushort m in mods) list.Add(KeyInput(m, (ushort)MapVirtualKey(m, 0), 0));
        uint ext = extended ? 1u : 0u;
        list.Add(KeyInput(vk, (ushort)MapVirtualKey(vk, 0), ext));
        list.Add(KeyInput(vk, (ushort)MapVirtualKey(vk, 0), ext | 2u));
        for (int i = mods.Length - 1; i >= 0; i--) list.Add(KeyInput(mods[i], (ushort)MapVirtualKey(mods[i], 0), 2u));
        return Send(h, list);
    }

    public static string TypeText(IntPtr h, string text) {
        if (!EnsureForeground(h)) return "skipped: target could not be brought to the foreground";
        List<INPUT> list = new List<INPUT>();
        foreach (char ch in text) { list.Add(KeyInput(0, ch, 4u)); list.Add(KeyInput(0, ch, 4u | 2u)); }
        string r = Send(h, list);
        Thread.Sleep(Math.Min(3000, 100 + 10 * text.Length)); // let the app drain the queued input
        return r;
    }

    public static string RealClick(IntPtr h, double fx, double fy) {
        if (!EnsureForeground(h)) return "skipped: target could not be brought to the foreground";
        POINT s = ScreenPoint(h, ClientPoint(h, fx, fy));
        POINT old; GetCursorPos(out old);
        SetCursorPos(s.X, s.Y); Thread.Sleep(60);
        List<INPUT> list = new List<INPUT>();
        list.Add(MouseInput(0, 0x0002)); list.Add(MouseInput(0, 0x0004));
        string r = Send(h, list);
        Thread.Sleep(100);
        SetCursorPos(old.X, old.Y);
        return r + " at screen " + s.X + "," + s.Y;
    }

    public static string RealWheel(IntPtr h, double fx, double fy, int notches) {
        if (!EnsureForeground(h)) return "skipped: target could not be brought to the foreground";
        POINT s = ScreenPoint(h, ClientPoint(h, fx, fy));
        POINT old; GetCursorPos(out old);
        SetCursorPos(s.X, s.Y); Thread.Sleep(60);
        string r = "ok";
        uint data = notches > 0 ? 120u : unchecked((uint)(-120));
        for (int i = 0; i < Math.Abs(notches) && r == "ok"; i++) {
            List<INPUT> list = new List<INPUT>(); list.Add(MouseInput(data, 0x0800));
            r = Send(h, list); Thread.Sleep(16);
        }
        Thread.Sleep(100);
        SetCursorPos(old.X, old.Y);
        return r + " " + notches + " notches at screen " + s.X + "," + s.Y;
    }

    // ---------- key names ----------
    public static bool ParseKey(string name, out ushort vk, out bool extended) {
        extended = false; vk = 0;
        string n = name.Trim().ToLowerInvariant();
        if (n.Length == 1) {
            char c = n[0];
            if (c >= 'a' && c <= 'z') { vk = (ushort)(c - 'a' + 0x41); return true; }
            if (c >= '0' && c <= '9') { vk = (ushort)(c - '0' + 0x30); return true; }
            switch (c) {
                case '-': vk = 0xBD; return true; case '=': vk = 0xBB; return true;
                case ',': vk = 0xBC; return true; case '.': vk = 0xBE; return true;
                case '/': vk = 0xBF; return true; case '`': vk = 0xC0; return true;
                case '[': vk = 0xDB; return true; case '\\': vk = 0xDC; return true;
                case ']': vk = 0xDD; return true; case ';': vk = 0xBA; return true;
                case '\'': vk = 0xDE; return true;
            }
        }
        if (n.Length >= 2 && n[0] == 'f') {
            int fn;
            if (int.TryParse(n.Substring(1), out fn) && fn >= 1 && fn <= 24) { vk = (ushort)(0x70 + fn - 1); return true; }
        }
        switch (n) {
            case "enter": case "return": vk = 0x0D; return true;
            case "escape": case "esc": vk = 0x1B; return true;
            case "tab": vk = 0x09; return true;
            case "space": vk = 0x20; return true;
            case "backspace": vk = 0x08; return true;
            case "delete": case "del": vk = 0x2E; extended = true; return true;
            case "insert": vk = 0x2D; extended = true; return true;
            case "home": vk = 0x24; extended = true; return true;
            case "end": vk = 0x23; extended = true; return true;
            case "pageup": case "pgup": vk = 0x21; extended = true; return true;
            case "pagedown": case "pgdn": vk = 0x22; extended = true; return true;
            case "up": vk = 0x26; extended = true; return true;
            case "down": vk = 0x28; extended = true; return true;
            case "left": vk = 0x25; extended = true; return true;
            case "right": vk = 0x27; extended = true; return true;
            case "minus": vk = 0xBD; return true;
            case "plus": case "equal": vk = 0xBB; return true;
        }
        return false;
    }

    // Modifiers: ctrl, shift, alt. The Windows key is deliberately unsupported (win+l would lock the session).
    public static bool ParseCombo(string combo, out ushort[] mods, out ushort vk, out bool extended) {
        string[] parts = combo.Split('+');
        List<ushort> m = new List<ushort>();
        vk = 0; extended = false; mods = new ushort[0];
        for (int i = 0; i < parts.Length - 1; i++) {
            string p = parts[i].Trim().ToLowerInvariant();
            if (p == "ctrl" || p == "control") m.Add(0x11);
            else if (p == "shift") m.Add(0x10);
            else if (p == "alt") m.Add(0x12);
            else return false;
        }
        mods = m.ToArray();
        return ParseKey(parts[parts.Length - 1], out vk, out extended);
    }
}
'@
}

[UiDrv]::InitDpi()

function Get-Numbers([string]$text, [int]$count) {
    $parts = $text.Split(',')
    if ($parts.Count -ne $count) { throw "expected $count comma-separated numbers, got '$text'" }
    $inv = [System.Globalization.CultureInfo]::InvariantCulture
    return @($parts | ForEach-Object { [double]::Parse($_.Trim(), $inv) })
}

$lines = @()
if ($StepsFile) {
    $lines = [System.IO.File]::ReadAllLines((Resolve-Path $StepsFile).Path, [System.Text.Encoding]::UTF8)
} elseif ($Steps) {
    $lines = $Steps -split ';'
}

$stdout = Join-Path $OutDir 'app.stdout.txt'
$stderr = Join-Path $OutDir 'app.stderr.txt'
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
$null = $proc.Handle

$hwnd = [IntPtr]::Zero
$deadline = $started.AddSeconds($WaitSeconds)
while ((Get-Date) -lt $deadline) {
    if ($proc.HasExited) { break }
    $hwnd = [UiDrv]::FindLargestVisibleWindow([uint32]$proc.Id)
    if ($hwnd -ne [IntPtr]::Zero) { break }
    Start-Sleep -Milliseconds 200
}

$log = New-Object System.Collections.ArrayList
$summary = [ordered]@{
    pid               = $proc.Id
    exe               = $Exe
    window_found      = ($hwnd -ne [IntPtr]::Zero)
    seconds_to_window = $null
    title             = $null
    geometry          = $null
    steps             = $log
    exited_on_its_own = $false
    exit_code         = $null
    stopped_by_script = $false
    out_dir           = $OutDir
}

if ($hwnd -ne [IntPtr]::Zero) {
    $summary.seconds_to_window = [math]::Round(((Get-Date) - $started).TotalSeconds, 2)
    Start-Sleep -Milliseconds $SettleMilliseconds
    $summary.title = [UiDrv]::Title($hwnd)
    $summary.geometry = [UiDrv]::Describe($hwnd)

    foreach ($raw in $lines) {
        $s = $raw.Trim()
        if (-not $s -or $s.StartsWith('#')) { continue }
        if ($proc.HasExited) {
            [void]$log.Add([ordered]@{ step = $s; result = 'skipped: process exited'; t_ms = [int]((Get-Date) - $started).TotalMilliseconds })
            continue
        }
        $idx = $s.IndexOf(':')
        if ($idx -ge 0) { $kind = $s.Substring(0, $idx).Trim().ToLowerInvariant(); $arg = $s.Substring($idx + 1) }
        else { $kind = $s.ToLowerInvariant(); $arg = '' }
        try {
            switch ($kind) {
                'wait'      { Start-Sleep -Milliseconds ([int]$arg); $r = 'ok' }
                'shot'      { $png = Join-Path $OutDir ($arg.Trim() + '.png'); $r = [UiDrv]::Capture($hwnd, $png) + ' -> ' + $png }
                'move'      { $n = Get-Numbers $arg 2; $r = [UiDrv]::PostMove($hwnd, $n[0], $n[1]) }
                'click'     { $n = Get-Numbers $arg 2; $r = [UiDrv]::PostClick($hwnd, $n[0], $n[1], $false) }
                'rclick'    { $n = Get-Numbers $arg 2; $r = [UiDrv]::PostClick($hwnd, $n[0], $n[1], $true) }
                'drag'      { $n = Get-Numbers $arg 4; $r = [UiDrv]::PostDrag($hwnd, $n[0], $n[1], $n[2], $n[3]) }
                'wheel'     { $n = Get-Numbers $arg 3; $r = [UiDrv]::PostWheel($hwnd, $n[0], $n[1], [int]$n[2], $false) }
                'hwheel'    { $n = Get-Numbers $arg 3; $r = [UiDrv]::PostWheel($hwnd, $n[0], $n[1], [int]$n[2], $true) }
                'postchar'  { $r = [UiDrv]::PostChars($hwnd, $arg) }
                'postkey'   {
                    $vk = [uint16]0; $ext = $false
                    if (-not [UiDrv]::ParseKey($arg, [ref]$vk, [ref]$ext)) { throw "unknown key '$arg'" }
                    $r = [UiDrv]::PostKey($hwnd, $vk, $ext)
                }
                'postcombo' {
                    $mods = [uint16[]]@(); $vk = [uint16]0; $ext = $false
                    if (-not [UiDrv]::ParseCombo($arg, [ref]$mods, [ref]$vk, [ref]$ext)) { throw "unknown key combo '$arg'" }
                    $r = [UiDrv]::PostCombo($hwnd, $mods, $vk, $ext)
                }
                'key'       {
                    $mods = [uint16[]]@(); $vk = [uint16]0; $ext = $false
                    if (-not [UiDrv]::ParseCombo($arg, [ref]$mods, [ref]$vk, [ref]$ext)) { throw "unknown key combo '$arg'" }
                    $r = [UiDrv]::SendCombo($hwnd, $mods, $vk, $ext)
                }
                'type'      { $r = [UiDrv]::TypeText($hwnd, $arg) }
                'realclick' { $n = Get-Numbers $arg 2; $r = [UiDrv]::RealClick($hwnd, $n[0], $n[1]) }
                'realwheel' { $n = Get-Numbers $arg 3; $r = [UiDrv]::RealWheel($hwnd, $n[0], $n[1], [int]$n[2]) }
                'resize'    { $n = Get-Numbers $arg 2; $r = [UiDrv]::Resize($hwnd, [int]$n[0], [int]$n[1]) }
                'maximize'  { $r = [UiDrv]::Show($hwnd, 3) }
                'restore'   { $r = [UiDrv]::Show($hwnd, 9) }
                'dpi'       { $r = [UiDrv]::DpiInfo($hwnd) }
                'modules'   {
                    $mods = (Get-Process -Id $proc.Id).Modules | Where-Object { $_.ModuleName -match '^(d3d11|d3d10warp|dxgi|dcomp|dwrite|d2d1|d3dcompiler_47|nvwgf2umx|igd10iumd64|igd12umd64|aticfx64|amdxx64)\.dll$' } | ForEach-Object { $_.ModuleName.ToLowerInvariant() } | Sort-Object -Unique
                    $r = 'loaded: ' + ($mods -join ', ')
                }
                'gpu'       {
                    $ms = if ($arg) { [int]$arg } else { 2000 }
                    $end = (Get-Date).AddMilliseconds($ms); $max3d = 0.0; $samples = 0; $engines = @{}
                    while ((Get-Date) -lt $end) {
                        $rows = Get-CimInstance -ClassName Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine -ErrorAction SilentlyContinue | Where-Object { $_.Name -like "pid_$($proc.Id)_*" }
                        foreach ($row in $rows) {
                            $type = ($row.Name -split 'engtype_')[-1]
                            $engines[$type] = $true
                            if ($type -eq '3D' -and [double]$row.UtilizationPercentage -gt $max3d) { $max3d = [double]$row.UtilizationPercentage }
                        }
                        $samples++
                        Start-Sleep -Milliseconds 200
                    }
                    $r = "samples=$samples engines=[" + (($engines.Keys | Sort-Object) -join ',') + "] max_3d_util=$max3d%"
                }
                default     { $r = "error: unknown step '$kind'" }
            }
        } catch {
            $r = "error: $($_.Exception.Message)"
        }
        if ($kind -ne 'wait' -and $kind -ne 'shot' -and $kind -ne 'dpi' -and $kind -ne 'modules' -and $kind -ne 'gpu') { Start-Sleep -Milliseconds $StepDelayMs }
        [void]$log.Add([ordered]@{ step = $s; result = $r; t_ms = [int]((Get-Date) - $started).TotalMilliseconds })
    }
}

if ($proc.HasExited) {
    $summary.exited_on_its_own = $true
    $summary.exit_code = $proc.ExitCode
} elseif (-not $KeepRunning) {
    Stop-Process -Id $proc.Id -Force -Confirm:$false
    $summary.stopped_by_script = $true
}

$json = $summary | ConvertTo-Json -Depth 5
[System.IO.File]::WriteAllText((Join-Path $OutDir 'driver-log.json'), $json, (New-Object System.Text.UTF8Encoding $false))
$json
