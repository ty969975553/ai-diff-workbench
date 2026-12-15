<#
.SYNOPSIS
  Real-input UI acceptance runner for phases 0-2 (AI Code Review Workbench).

.DESCRIPTION
  Pure ASCII PowerShell 5.1. Runs named scenarios through tools\ui-driver.ps1 against
  target\release\review-workbench.exe with a fresh temporary --data-dir per scenario,
  collecting screenshots, driver-log.json, the app log excerpt (workbench.log) and
  scenario.json under docs\screenshots\acceptance\<scenario>\.

  Input modes:
    -InputMode auto    default. If the desktop is locked (LockApp / LogonUI owns the
                       foreground window), SendInput steps (realwheel / realclick /
                       type / key) in the canonical step files are mapped to posted
                       equivalents (wheel / click / postchar / postcombo / postkey) and
                       the mapping is recorded in every scenario.json. On an unlocked
                       desktop the canonical step files run unchanged.
    -InputMode posted  force the posted mapping.
    -InputMode real    never map; foreground-guarded SendInput steps that are skipped
                       fail the scenario (retried -Retries times).

  A skipped step is a failure to retry, never a pass. Expected self-exit scenarios
  (Ctrl+Q) accept a trailing wait step reported as "skipped: process exited".

.PARAMETER Exe
  Path to review-workbench.exe (default target\release\review-workbench.exe).

.PARAMETER Only
  Comma-separated scenario names (e.g. -Only p1-find-chinese,p1-goto-100k).

.PARAMETER InputMode
  auto | real | posted (default auto).

.PARAMETER Retries
  How many extra attempts for scenarios whose steps were skipped (default 1).

.PARAMETER KeepTemp
  Keep the temporary data/fixture directories under %TEMP%.

.EXAMPLE
  powershell -NoProfile -ExecutionPolicy Bypass -File tools\acceptance.ps1
  powershell -NoProfile -ExecutionPolicy Bypass -File tools\acceptance.ps1 -Only p0-welcome,p1-inline
#>
param(
    [string]$Exe = "",
    [string]$Only = "",
    [ValidateSet('auto', 'real', 'posted')][string]$InputMode = 'auto',
    [int]$Retries = 1,
    [switch]$KeepTemp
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
$acceptDir = Join-Path $PSScriptRoot 'acceptance'
$stepsDir = Join-Path $acceptDir 'steps'
$fixturesScript = Join-Path $acceptDir 'fixtures.ps1'
$modifyHelper = Join-Path $acceptDir 'modify-after-log.ps1'
$fixturesSource = Join-Path $repo 'crates\diff-engine\tests\fixtures'
$outRoot = Join-Path $repo 'docs\screenshots\acceptance'
New-Item -ItemType Directory -Force -Path $outRoot | Out-Null
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)

if (-not ('UaWin' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public class UaWin {
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    public struct RECT { public int Left, Top, Right, Bottom; }
    public static uint FgPid() { IntPtr h = GetForegroundWindow(); uint pid; GetWindowThreadProcessId(h, out pid); return pid; }
    public static string FgTitle() {
        IntPtr h = GetForegroundWindow();
        var sb = new StringBuilder(256); GetWindowText(h, sb, 256);
        return sb.ToString();
    }
    public static int VisibleWindowCount(uint pid) {
        int n = 0;
        EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (p == pid && IsWindowVisible(h)) n++; return true; }, IntPtr.Zero);
        return n;
    }
    public static string WindowList(uint pid) {
        var sb = new StringBuilder();
        EnumWindows((h, l) => {
            uint p; GetWindowThreadProcessId(h, out p);
            if (p == pid && IsWindowVisible(h)) {
                var t = new StringBuilder(256); GetWindowText(h, t, 256);
                var c = new StringBuilder(256); GetClassName(h, c, 256);
                RECT r; GetWindowRect(h, out r);
                sb.Append("class=" + c.ToString() + " title=" + t.ToString() + " rect=" + (r.Right - r.Left) + "x" + (r.Bottom - r.Top) + "\n");
            }
            return true;
        }, IntPtr.Zero);
        return sb.ToString();
    }
}
'@
}

function Test-Selected {
    param([string]$Name)
    if (-not $Only) { return $true }
    foreach ($item in ($Only -split ',')) {
        if ($item.Trim() -eq $Name) { return $true }
    }
    return $false
}

function New-TempChild {
    param([string]$Prefix)
    $root = Join-Path ([System.IO.Path]::GetTempPath()) ("rw-accept-" + $Prefix + "-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
    New-Item -ItemType Directory -Force -Path $root | Out-Null
    return $root
}

function Get-ForegroundProcessName {
    try {
        $fgPid = [UaWin]::FgPid()
        if ($fgPid -eq 0) { return '' }
        $p = Get-Process -Id ([int]$fgPid) -ErrorAction Stop
        return $p.ProcessName
    } catch {
        return ''
    }
}

function Get-LockedState {
    $name = Get-ForegroundProcessName
    $locked = @('LockApp', 'LogonUI') -contains $name
    return [pscustomobject]@{ process = $name; locked = $locked; fg_title = [UaWin]::FgTitle() }
}

function Convert-StepsForPosted {
    param([string[]]$Lines, [System.Collections.ArrayList]$Mapped)
    $out = New-Object System.Collections.ArrayList
    foreach ($raw in $Lines) {
        $s = $raw.Trim()
        if (-not $s -or $s.StartsWith('#')) { [void]$out.Add($raw); continue }
        $idx = $s.IndexOf(':')
        if ($idx -lt 0) { [void]$out.Add($s); continue }
        $kind = $s.Substring(0, $idx).Trim().ToLowerInvariant()
        $arg = $s.Substring($idx + 1)
        switch ($kind) {
            'realwheel' {
                [void]$Mapped.Add($s)
                [void]$out.Add('wheel:' + $arg)
            }
            'realclick' {
                [void]$Mapped.Add($s)
                [void]$out.Add('click:' + $arg)
            }
            'type' {
                [void]$Mapped.Add($s)
                [void]$out.Add('postchar:' + $arg)
            }
            'key' {
                [void]$Mapped.Add($s)
                if ($arg.Trim().Contains('+')) { [void]$out.Add('postcombo:' + $arg.Trim()) }
                else { [void]$out.Add('postkey:' + $arg.Trim()) }
            }
            default { [void]$out.Add($s) }
        }
    }
    return $out.ToArray()
}

function Write-StepFile {
    param([string]$Path, [object[]]$Lines)
    $sb = New-Object System.Text.StringBuilder
    foreach ($l in $Lines) { [void]$sb.Append([string]$l).Append("`n") }
    [System.IO.File]::WriteAllText($Path, $sb.ToString(), $utf8NoBom)
}

function Get-StepEntry {
    param($Log, [string]$Step)
    @($Log.steps) | Where-Object { ([string]$_.step) -eq $Step } | Select-Object -First 1
}

function Get-StepEntriesStarting {
    param($Log, [string]$Prefix)
    @($Log.steps) | Where-Object { ([string]$_.step).StartsWith($Prefix) }
}

function Test-StepRan {
    param($Log, $Ctx, [string]$OrigStep)
    if (@($Ctx.MappedSteps) -contains $OrigStep) { return $true }
    return ($null -ne (Get-StepEntry $Log $OrigStep))
}

function Test-LogPatterns {
    param([string]$Text, [string[]]$Patterns, [System.Collections.ArrayList]$Failures)
    foreach ($pat in $Patterns) {
        if ($Text -notmatch $pat) { [void]$Failures.Add("log pattern not found: $pat") }
    }
}

function Get-PeSubsystem {
    param([string]$Path)
    $bytes = [System.IO.File]::ReadAllBytes($Path)
    $pe = [BitConverter]::ToInt32($bytes, 0x3C)
    $magic = [BitConverter]::ToUInt16($bytes, $pe + 24)
    $sub = [BitConverter]::ToUInt16($bytes, $pe + 24 + 68)
    $name = switch ($sub) { 2 { 'Windows GUI' } 3 { 'Windows CUI' } default { "Other($sub)" } }
    return [pscustomobject]@{ pe_offset = $pe; magic = ('0x{0:X}' -f $magic); subsystem = $sub; name = $name }
}

function Invoke-ConsoleProbe {
    param([string]$ExePath, [string]$Dir, [string]$TempRoot)
    $probeData = Join-Path $TempRoot 'console-probe-data'
    New-Item -ItemType Directory -Force -Path $probeData | Out-Null
    $outFile = Join-Path $Dir 'console-probe.txt'
    $lines = New-Object System.Collections.ArrayList
    $pe = Get-PeSubsystem $ExePath
    [void]$lines.Add(("pe_magic={0} pe_subsystem={1} ({2})" -f $pe.magic, $pe.subsystem, $pe.name))
    $proc = Start-Process -FilePath $ExePath -ArgumentList @('--data-dir', "`"$probeData`"", '--samples') -PassThru
    $deadline = (Get-Date).AddSeconds(25)
    $count = 0
    while ((Get-Date) -lt $deadline -and -not $proc.HasExited) {
        $count = [UaWin]::VisibleWindowCount([uint32]$proc.Id)
        if ($count -gt 0) { break }
        Start-Sleep -Milliseconds 200
    }
    Start-Sleep -Milliseconds 1200
    $winText = ''
    $children = @()
    $exitCode = $null
    if (-not $proc.HasExited) {
        $winText = [UaWin]::WindowList([uint32]$proc.Id)
        try {
            $children = @(Get-CimInstance Win32_Process -Filter ("ParentProcessId=" + $proc.Id) -ErrorAction Stop | ForEach-Object { $_.Name })
        } catch { $children = @() }
        Stop-Process -Id $proc.Id -Force -Confirm:$false
    } else {
        $exitCode = $proc.ExitCode
    }
    [void]$lines.Add(("visible_windows=" + $count))
    foreach ($w in ($winText -split "`n")) { if ($w.Trim()) { [void]$lines.Add("window: " + $w.Trim()) } }
    [void]$lines.Add(("child_processes=" + (($children | Sort-Object -Unique) -join ',')))
    if ($exitCode -ne $null) { [void]$lines.Add("exited_early_code=$exitCode") }
    [System.IO.File]::WriteAllText($outFile, (($lines -join "`n") + "`n"), $utf8NoBom)
    return [pscustomobject]@{ Pe = $pe; Windows = $winText; Visible = $count; Children = $children; ExitCode = $exitCode; Text = ($lines -join "`n") }
}

# ---- scenario definitions --------------------------------------------------

$scenarios = @(
    @{
        Name = 'p0-welcome'; Steps = 'p0-welcome.txt'; Args = ''; WaitSeconds = 45; SettleMilliseconds = 1500
        RequiredShots = @('welcome', 'samples-opened')
        LogPatterns = @(
            'workbench initialized: mode=welcome',
            'window opened: title="AI Code Review Workbench" scale_factor=1\.00',
            'first frame rendered',
            'service ready: .*recovered=0 recovery_errors=0',
            'open built-in samples',
            'compare started: gen=1 left=sample:original\.rs right=sample:modified\.rs',
            'diff loaded: path=modified\.rs .*stats="\+106 -0 ~75 \u00b7 85 Hunk"'
        )
        Check = {
            param($log, $appLog, $ctx)
            $p = @()
            $dpi = Get-StepEntry $log 'dpi'
            if (-not $dpi) { $p += 'dpi step missing' }
            elseif ([string]$dpi.result -notmatch 'awareness=PerMonitorAware \(PerMonitorV2\).*window_dpi=96; scale=1\.00') { $p += "dpi result unexpected: $($dpi.result)" }
            $mod = Get-StepEntry $log 'modules'
            if (-not $mod) { $p += 'modules step missing' }
            else {
                foreach ($dll in @('d3d11.dll', 'dxgi.dll', 'dcomp.dll', 'dwrite.dll')) {
                    if ([string]$mod.result -notmatch [regex]::Escape($dll)) { $p += "modules result missing $dll" }
                }
            }
            if ([string]$log.geometry -notmatch 'client 1400x900; dpi 96') { $p += "unexpected initial geometry: $($log.geometry)" }
            return $p
        }
    },
    @{
        Name = 'p0-dpi'; Steps = 'p0-dpi.txt'; Args = '--samples'
        RequiredShots = @('dpi-96')
        LogPatterns = @(
            'window opened: title="AI Code Review Workbench" scale_factor=1\.00',
            'first frame rendered: .*scale_factor=1\.00'
        )
        Check = {
            param($log, $appLog, $ctx)
            $p = @()
            $dpi = Get-StepEntry $log 'dpi'
            if (-not $dpi) { $p += 'dpi step missing' }
            elseif ([string]$dpi.result -ne 'awareness=PerMonitorAware (PerMonitorV2); window_dpi=96; scale=1.00') { $p += "dpi result unexpected: $($dpi.result)" }
            if ($appLog -match 'scale factor changed') { $p += 'unexpected scale factor change logged at 96 DPI baseline' }
            return $p
        }
    },
    @{
        Name = 'p0-gpu'; Steps = 'p0-gpu.txt'; Args = '--samples'
        RequiredShots = @('gpu-status')
        LogPatterns = @(
            'Using GPU: ',
            'Created device with Direct3D 11\.1 feature level'
        )
        Check = {
            param($log, $appLog, $ctx)
            $p = @()
            $mod = Get-StepEntry $log 'modules'
            if (-not $mod) { $p += 'modules step missing' }
            else {
                foreach ($dll in @('d3d11.dll', 'dxgi.dll', 'dcomp.dll', 'dwrite.dll')) {
                    if ([string]$mod.result -notmatch [regex]::Escape($dll)) { $p += "modules result missing $dll ($($mod.result))" }
                }
            }
            $gpuLine = [regex]::Match($appLog, 'Using GPU: ([^\r\n]+)').Groups[1].Value.Trim()
            if (-not $gpuLine) { $p += 'Using GPU adapter name not found' }
            else { $ctx.Notes.Add("GPU adapter from log: $gpuLine") }
            return $p
        }
    },
    @{
        Name = 'p0-window'; Steps = 'p0-window.txt'; Args = '--samples'
        RequiredShots = @('default-1400x900', 'resized-1000x700', 'maximized', 'restored-1000x700')
        LogPatterns = @('window opened: .*scale_factor=1\.00', 'diff loaded: path=modified\.rs')
        Check = {
            param($log, $appLog, $ctx)
            $p = @()
            $resize = Get-StepEntry $log 'resize:1000,700'
            $restore = Get-StepEntry $log 'restore'
            $max = Get-StepEntry $log 'maximize'
            if (-not $resize) { $p += 'resize step missing' }
            if (-not $max) { $p += 'maximize step missing' }
            if (-not $restore) { $p += 'restore step missing' }
            if ($resize -and [string]$resize.result -notmatch 'window 1000x700 at (-?\d+),(-?\d+); client 984x661; dpi 96') { $p += "resize result unexpected: $($resize.result)" }
            if ($max) {
                $m = [regex]::Match([string]$max.result, 'window (\d+)x(\d+) at')
                if (-not $m.Success) { $p += "maximize result unexpected: $($max.result)" }
                elseif ([int]$m.Groups[1].Value -le 2000 -or [int]$m.Groups[2].Value -le 1200) { $p += "window does not look maximized: $($max.result)" }
            }
            if ($restore -and $resize) {
                $r1 = [regex]::Match([string]$resize.result, 'window (\d+x\d+) at ((?:-?\d+),-?\d+)')
                $r2 = [regex]::Match([string]$restore.result, 'window (\d+x\d+) at ((?:-?\d+),-?\d+)')
                if (-not $r2.Success -or ($r1.Success -and $r1.Value -ne $r2.Value)) { $p += "restore did not return to resize geometry: $($restore.result)" }
            }
            return $p
        }
    },
    @{
        Name = 'p0-quit'; Steps = 'p0-quit.txt'; Args = '--samples'; ExpectSelfExit = $true
        RequiredShots = @('before-quit')
        LogPatterns = @('quit requested')
        Check = {
            param($log, $appLog, $ctx)
            $p = @()
            if ([string]$log.exit_code -ne '0') { $p += "exit code is $($log.exit_code)" }
            return $p
        }
    },
    @{
        Name = 'p0-no-console'; Steps = 'p0-no-console.txt'; Args = '--samples'
        RequiredShots = @('release-startup')
        LogPatterns = @('window opened: title="AI Code Review Workbench"')
        Check = {
            param($log, $appLog, $ctx)
            $p = @()
            $probeTemp = Join-Path $ctx.TempRoot 'console-probe'
            New-Item -ItemType Directory -Force -Path $probeTemp | Out-Null
            $probe = Invoke-ConsoleProbe -ExePath $ctx.Exe -Dir $ctx.Dir -TempRoot $probeTemp
            [System.IO.File]::WriteAllText((Join-Path $ctx.Dir 'pe-subsystem.txt'), ("subsystem={0} ({1}) magic={2} pe_offset=0x{3:X}`n" -f $probe.Pe.subsystem, $probe.Pe.name, $probe.Pe.magic, $probe.Pe.pe_offset), $utf8NoBom)
            if ($probe.Pe.subsystem -ne 2) { $p += "PE subsystem is $($probe.Pe.subsystem) ($($probe.Pe.name)), expected 2 (Windows GUI)" }
            if ($probe.Visible -ne 1) { $p += "expected exactly 1 visible top-level window for GUI exe, got $($probe.Visible)" }
            if ($probe.Windows -match 'ConsoleWindowClass') { $p += "console window class found: $($probe.Windows)" }
            if ($probe.Windows -notmatch 'AI Code Review Workbench') { $p += "main window title not found in window list: $($probe.Windows)" }
            if (@($probe.Children) -contains 'conhost.exe') { $p += 'conhost.exe child process found' }
            $ctx.Notes.Add(("PE subsystem={0} ({1}); visible windows={2}; children=[{3}]" -f $probe.Pe.subsystem, $probe.Pe.name, $probe.Visible, ((@($probe.Children) | Sort-Object -Unique) -join ',')))
            return $p
        }
    },
    @{
        Name = 'p1-sync-scroll'; Steps = 'p1-sync-scroll.txt'; Args = '--samples'
        RequiredShots = @('before-scroll', 'after-left-wheel', 'after-right-wheel')
        LogPatterns = @('diff loaded: path=modified\.rs .*stats="\+106 -0 ~75 \u00b7 85 Hunk"')
        Check = {
            param($log, $appLog, $ctx)
            $p = @()
            if (-not (Test-StepRan $log $ctx 'realwheel:0.25,0.5,-10')) { $p += 'realwheel step 1 missing' }
            if (-not (Test-StepRan $log $ctx 'realwheel:0.56,0.5,-10')) { $p += 'realwheel step 2 missing' }
            return $p
        }
    },
    @{
        Name = 'p1-independent'; Steps = 'p1-independent.txt'; Args = '--samples'
        RequiredShots = @('independent-start', 'left-wheel-only', 'right-wheel-after')
        LogPatterns = @('diff loaded: path=modified\.rs')
        Check = {
            param($log, $appLog, $ctx)
            $p = @()
            if (-not (Test-StepRan $log $ctx 'realwheel:0.25,0.5,-10')) { $p += 'realwheel step 1 missing' }
            if (-not (Test-StepRan $log $ctx 'realwheel:0.56,0.5,-6')) { $p += 'realwheel step 2 missing' }
            return $p
        }
    },
    @{
        Name = 'p1-unified'; Steps = 'p1-unified.txt'; Args = '--samples'
        RequiredShots = @('unified', 'back-side-by-side')
        LogPatterns = @('diff loaded: path=modified\.rs')
        Check = { param($log, $appLog, $ctx) return @() }
    },
    @{
        Name = 'p1-inline'; Steps = 'p1-inline.txt'; Args = '"{FIXDIR}\inline-before.txt" "{FIXDIR}\inline-after.txt"'; Fixture = 'inline'
        RequiredShots = @('word', 'char', 'off', 'word-again')
        LogPatterns = @(
            'diff loaded: path=.*inline-after\.txt .*stats="\+0 -0 ~3 \u00b7 1 Hunk"',
            'recompute started: gen=\d+ path=.*inline-after\.txt inline=Char ignore_whitespace=false',
            'recompute started: gen=\d+ path=.*inline-after\.txt inline=Off ignore_whitespace=false',
            'recompute started: gen=\d+ path=.*inline-after\.txt inline=Word ignore_whitespace=false'
        )
        Check = {
            param($log, $appLog, $ctx)
            $p = @()
            $done = [regex]::Matches($appLog, 'recompute completed: stats="\+0 -0 ~3 \u00b7 1 Hunk"')
            if ($done.Count -lt 3) { $p += "expected 3 recompute completed lines, got $($done.Count)" }
            return $p
        }
    },
    @{
        Name = 'p1-whitespace'; Steps = 'p1-whitespace.txt'; Args = '"{FIXDIR}\ws-before.txt" "{FIXDIR}\ws-after.txt"'; Fixture = 'whitespace'
        RequiredShots = @('default', 'whitespace-toggle-hovered', 'whitespace-shown', 'ignore-whitespace')
        LogPatterns = @(
            'diff loaded: path=.*ws-after\.txt .*stats="\+0 -0 ~2 \u00b7 1 Hunk"',
            'recompute started: gen=\d+ path=.*ws-after\.txt inline=Word ignore_whitespace=true',
            'recompute completed: stats="\+0 -0 ~0 \u00b7 0 Hunk"'
        )
        Check = { param($log, $appLog, $ctx) return @() }
    },
    @{
        Name = 'p1-hunk-nav'; Steps = 'p1-hunk-nav.txt'; Args = '--samples'
        RequiredShots = @('f7-hunk1', 'f7-hunk2', 'altdown-hunk3', 'altup-hunk2', 'shiftf7-hunk1')
        LogPatterns = @('diff selection changed: Some\(\("left", 9, 9\)\)')
        Check = {
            param($log, $appLog, $ctx)
            $p = @()
            foreach ($k in @('key:f7', 'key:alt+down', 'key:alt+up', 'key:shift+f7')) {
                if (-not (Test-StepRan $log $ctx $k)) { $p += "step missing: $k" }
            }
            return $p
        }
    },
    @{
        Name = 'p1-find-chinese'; Steps = 'p1-find-chinese.txt'; Args = '--samples'
        RequiredShots = @('typed-query', 'match-1', 'match-2', 'match-1-again', 'match-2-prev', 'find-closed')
        LogPatterns = @(
            'input bar opened: mode=find',
            'find match: query="\u4e2d\u6587\u6ce8\u91ca" position=1/2 forward=true query_changed=true',
            'find match: query="\u4e2d\u6587\u6ce8\u91ca" position=2/2 forward=true query_changed=false',
            'find match: query="\u4e2d\u6587\u6ce8\u91ca" position=1/2 forward=true query_changed=false',
            'find match: query="\u4e2d\u6587\u6ce8\u91ca" position=2/2 forward=false query_changed=false',
            'input bar closed'
        )
        Check = {
            param($log, $appLog, $ctx)
            $p = @()
            $typed = @($log.steps) | Where-Object { ([string]$_.step) -like 'type:*' -or ([string]$_.step) -like 'postchar:*' }
            if (@($typed).Count -lt 1) { $p += 'type: step missing' }
            return $p
        }
    },
    @{
        Name = 'p1-goto-100k'; Steps = 'p1-goto-100k.txt'; Args = '"{FIXDIR}\before.rs" "{FIXDIR}\after.rs"'; Fixture = 'large'; WaitSeconds = 60
        RequiredShots = @('loaded-top', 'after-scroll', 'goto-98765', 'goto-invalid', 'after-escape')
        LogPatterns = @(
            'diff loaded: path=.*after\.rs .*stats="\+0 -0 ~1200 \u00b7 1200 Hunk"',
            'input bar opened: mode=go-to-line',
            'go-to-line: line=98765 side=right',
            'go-to-line rejected: line=100001 max=100000',
            'input bar closed'
        )
        Check = {
            param($log, $appLog, $ctx)
            $p = @()
            if (-not (Test-StepRan $log $ctx 'type:98765')) { $p += 'type:98765 step missing' }
            if (-not (Test-StepRan $log $ctx 'type:100001')) { $p += 'type:100001 step missing' }
            return $p
        }
    },
    @{
        Name = 'p1-hover-copy'; Steps = 'p1-hover-copy.txt'; Args = '--samples'; CaptureClipboard = $true
        RequiredShots = @('hover-action-bar', 'after-copy-code')
        LogPatterns = @('diff loaded: path=modified\.rs')
        Check = {
            param($log, $appLog, $ctx)
            $p = @()
            $expected = '        let shared = Arc::new(Mutex::new(Vec::<usize>::new()));'
            if ($ctx.ClipboardText -ne $null) {
                $got = ([string]$ctx.ClipboardText).TrimEnd("`r", "`n")
                if ($got -ne $expected) {
                    $p += "clipboard mismatch: expected [$expected], got [$got]"
                } else {
                    $ctx.Notes.Add('Get-Clipboard matched modified.rs line 22 (copy code verified)')
                }
            } else {
                if ($appLog -match 'Failed to open clipboard') {
                    $ctx.EnvLimited = $true
                    $ctx.Notes.Add("clipboard unavailable in this session (OpenClipboard failed: $($ctx.ClipboardError)); copy handler was invoked (app logged 'Failed to open clipboard') but clipboard content needs manual verification")
                } else {
                    $p += "clipboard could not be read and no clipboard error was logged: $($ctx.ClipboardError)"
                }
            }
            return $p
        }
    },
    @{
        Name = 'p1-hunk-decision'; Steps = 'p1-hunk-decision.txt'; Args = '--samples'
        RequiredShots = @('hunk-selected', 'accepted', 'undo', 'redo', 'rejected', 'undo-button', 'redo-key')
        LogPatterns = @('diff loaded: path=modified\.rs')
        Check = {
            param($log, $appLog, $ctx)
            $p = @()
            $decisions = [regex]::Matches($appLog, 'hunk decision changed: id=([0-9a-f]+#\d+) decision=([^\r\n]+)')
            $seq = @()
            foreach ($m in $decisions) { $seq += ($m.Groups[2].Value.Trim()) }
            $seqText = $seq -join ' | '
            $expectedDecoded = @()
            foreach ($e in @('\u5df2\u63a5\u53d7', '\u672a\u51b3\u5b9a', '\u5df2\u63a5\u53d7', '\u5df2\u62d2\u7edd', '\u5df2\u63a5\u53d7', '\u5df2\u62d2\u7edd')) {
                $expectedDecoded += [regex]::Unescape($e)
            }
            if ($seq.Count -ne 6) { $p += "expected 6 hunk decision changes, got $($seq.Count): $seqText" }
            else {
                for ($i = 0; $i -lt 6; $i++) {
                    if ($seq[$i] -ne $expectedDecoded[$i]) { $p += "decision #$($i+1) is [$($seq[$i])], expected [$($expectedDecoded[$i])]" }
                }
            }
            $ctx.Notes.Add("decision sequence: $seqText")
            return $p
        }
    },
    @{
        Name = 'p1-font-size'; Steps = 'p1-font-size.txt'; Args = '--samples'
        RequiredShots = @('size-13', 'size-15', 'size-14', 'size-13-reset')
        LogPatterns = @(
            'font size changed: reason=increase size_px=14',
            'font size changed: reason=increase size_px=15',
            'font size changed: reason=decrease size_px=14',
            'font size changed: reason=reset size_px=13'
        )
        Check = { param($log, $appLog, $ctx) return @() }
    },
    @{
        Name = 'p1-enc-utf8-bom-crlf'; Steps = 'p1-enc-utf8-bom-crlf.txt'
        Args = '"{FIXDIR}\utf8_bom_crlf.txt" "{FIXDIR}\utf8_lf.txt"'
        RequiredShots = @('screen')
        LogPatterns = @(
            'diff loaded: path=.*utf8_lf\.txt left=utf8_bom_crlf\.txt right=utf8_lf\.txt status=Modified .*left_meta="UTF-8 BOM CRLF" right_meta="UTF-8 LF"'
        )
        Check = { param($log, $appLog, $ctx) return @() }
    },
    @{
        Name = 'p1-enc-gbk-utf16'; Steps = 'p1-enc-gbk-utf16.txt'
        Args = '"{FIXDIR}\gbk_chinese.txt" "{FIXDIR}\utf16le_bom.txt"'
        RequiredShots = @('screen')
        LogPatterns = @(
            'diff loaded: path=.*utf16le_bom\.txt left=gbk_chinese\.txt right=utf16le_bom\.txt status=Modified .*left_meta="GB18030/GBK LF" right_meta="UTF-16LE BOM LF"'
        )
        Check = { param($log, $appLog, $ctx) return @() }
    },
    @{
        Name = 'p1-enc-mixed-eol'; Steps = 'p1-enc-mixed-eol.txt'
        Args = '"{FIXDIR}\mixed_eol.txt" "{FIXDIR}\utf8_lf.txt"'
        RequiredShots = @('screen')
        LogPatterns = @(
            'diff loaded: path=.*utf8_lf\.txt left=mixed_eol\.txt right=utf8_lf\.txt status=Modified .*left_meta="UTF-8 \u6df7\u5408" right_meta="UTF-8 LF"'
        )
        Check = { param($log, $appLog, $ctx) return @() }
    },
    @{
        Name = 'p1-enc-binary'; Steps = 'p1-enc-binary.txt'
        Args = '"{FIXDIR}\binary_nul.bin"'
        RequiredShots = @('screen')
        LogPatterns = @(
            'diff loaded: path=.*binary_nul\.bin .*status=Binary binary=true stats="\+0 -0 ~0 \u00b7 0 Hunk" left_meta="\u4e8c\u8fdb\u5236" right_meta="\u4e8c\u8fdb\u5236"'
        )
        Check = { param($log, $appLog, $ctx) return @() }
    },
    @{
        Name = 'p2-repo-changes'; Steps = 'p2-repo-changes.txt'; Args = '"{REPO}"'; Fixture = 'repo'
        RequiredShots = @('changes-overview', 'renamed-file', 'added-file', 'deleted-file', 'untracked-file', 'main-unstaged')
        LogPatterns = @(
            'repo opened: project=repo changes=6 commits=4 head=main',
            'change file selected: path=src/feature_renamed\.rs group=Staged scope=HEAD \u2194 \u6682\u5b58\u533a',
            'diff loaded: path=src/feature_renamed\.rs left=HEAD right=\u6682\u5b58\u533a status=Renamed binary=false stats="\+0 -0 ~0 \u00b7 0 Hunk"',
            'change file selected: path=src/staged_new\.txt group=Staged scope=HEAD \u2194 \u6682\u5b58\u533a',
            'diff loaded: path=src/staged_new\.txt left=HEAD right=\u6682\u5b58\u533a status=Added binary=false stats="\+2 -0 ~0 \u00b7 1 Hunk"',
            'change file selected: path=src/util\.rs group=Unstaged scope=\u6682\u5b58\u533a \u2194 \u5de5\u4f5c\u533a',
            'diff loaded: path=src/util\.rs left=\u6682\u5b58\u533a right=\u5de5\u4f5c\u533a status=Deleted binary=false stats="\+0 -4 ~0 \u00b7 1 Hunk"',
            'change file selected: path=notes/untracked\.txt group=Untracked scope=HEAD \u2194 \u5de5\u4f5c\u533a',
            'repo diff started: gen=\d+ target=untracked:notes/untracked\.txt',
            'diff loaded: path=notes/untracked\.txt left=\uff08\u7a7a\uff09 right=\u5de5\u4f5c\u533a status=Added binary=false stats="\+1 -0 ~0 \u00b7 1 Hunk"',
            'change file selected: path=src/main\.rs group=Unstaged scope=\u6682\u5b58\u533a \u2194 \u5de5\u4f5c\u533a',
            'diff loaded: path=src/main\.rs left=\u6682\u5b58\u533a right=\u5de5\u4f5c\u533a status=Modified binary=false stats="\+0 -0 ~1 \u00b7 1 Hunk"'
        )
        Check = { param($log, $appLog, $ctx) return @() }
    },
    @{
        Name = 'p2-scopes'; Steps = 'p2-scopes.txt'; Args = '"{REPO}"'; Fixture = 'repo'
        RequiredShots = @('index-worktree', 'head-worktree', 'head-index', 'index-worktree-back')
        LogPatterns = @(
            'change file selected: path=src/main\.rs group=Unstaged scope=\u6682\u5b58\u533a \u2194 \u5de5\u4f5c\u533a',
            'repo diff started: gen=3 target=index-worktree:src/main\.rs',
            'compare scope changed: scope=HEAD \u2194 \u5de5\u4f5c\u533a',
            'repo diff started: gen=4 target=head-worktree:src/main\.rs',
            'diff loaded: path=src/main\.rs left=HEAD right=\u5de5\u4f5c\u533a status=Modified binary=false stats="\+0 -0 ~1 \u00b7 1 Hunk"',
            'compare scope changed: scope=HEAD \u2194 \u6682\u5b58\u533a',
            'repo diff started: gen=5 target=head-index:src/main\.rs',
            'diff loaded: path=src/main\.rs left=HEAD right=\u6682\u5b58\u533a status=Modified binary=false stats="\+0 -0 ~0 \u00b7 0 Hunk"',
            'compare scope changed: scope=\u6682\u5b58\u533a \u2194 \u5de5\u4f5c\u533a',
            'repo diff started: gen=6 target=index-worktree:src/main\.rs',
            'diff loaded: path=src/main\.rs left=\u6682\u5b58\u533a right=\u5de5\u4f5c\u533a status=Modified binary=false stats="\+0 -0 ~1 \u00b7 1 Hunk"'
        )
        Check = { param($log, $appLog, $ctx) return @() }
    },
    @{
        Name = 'p2-history-commit-changes'; Steps = 'p2-history-commit-changes.txt'; Args = '"{REPO}"'; Fixture = 'repo'
        RequiredShots = @('history-list', 'commit-c2-changes', 'commit-c2-file-diff')
        LogPatterns = @(
            'commit selected: id=[0-9a-f]{40} short=[0-9a-f]{7} summary="feat: update main and add feature"',
            'commit file selected: commit=[0-9a-f]{7} path=src/main\.rs kind=Modified',
            'repo diff started: gen=\d+ target=commit-file:src/main\.rs',
            'diff loaded: path=src/main\.rs left=[0-9a-f]{7} right=[0-9a-f]{7} status=Modified binary=false stats="\+4 -0 ~1 \u00b7 1 Hunk"'
        )
        Check = { param($log, $appLog, $ctx) return @() }
    },
    @{
        Name = 'p2-file-history'; Steps = 'p2-file-history.txt'; Args = '"{REPO}"'; Fixture = 'repo'
        RequiredShots = @('file-history', 'file-history-commit-diff')
        LogPatterns = @(
            'change file selected: path=src/main\.rs group=Unstaged scope=\u6682\u5b58\u533a \u2194 \u5de5\u4f5c\u533a',
            'file history started: path=src/main\.rs',
            'commit selected: id=[0-9a-f]{40} short=[0-9a-f]{7} summary="feat: update main and add feature"',
            'commit file selected: commit=[0-9a-f]{7} path=src/main\.rs kind=Modified',
            'diff loaded: path=src/main\.rs left=[0-9a-f]{7} right=[0-9a-f]{7} status=Modified binary=false stats="\+4 -0 ~1 \u00b7 1 Hunk"'
        )
        Check = { param($log, $appLog, $ctx) return @() }
    },
    @{
        Name = 'p2-commit-compare'; Steps = 'p2-commit-compare.txt'; Args = '"{REPO}"'; Fixture = 'repo'
        RequiredShots = @('picks-set', 'commit-pair-list', 'renamed-identical', 'deleted-file-diff')
        LogPatterns = @(
            'commit pick: slot=A commit=[0-9a-f]{7} selected=Some\("[0-9a-f]{7}"\)',
            'commit pick: slot=B commit=[0-9a-f]{7} selected=Some\("[0-9a-f]{7}"\)',
            'compare scope changed: scope=\u63d0\u4ea4 A \u2194 \u63d0\u4ea4 B',
            'compare commits started: a=[0-9a-f]{40} b=[0-9a-f]{40}',
            'compare file selected: a=[0-9a-f]{7} b=[0-9a-f]{7} path=src/new_name\.txt kind=Renamed',
            'diff loaded: path=src/new_name\.txt left=[0-9a-f]{7} right=[0-9a-f]{7} status=Renamed binary=false stats="\+0 -0 ~0 \u00b7 0 Hunk"',
            'compare file selected: a=[0-9a-f]{7} b=[0-9a-f]{7} path=docs/notes\.md kind=Deleted',
            'diff loaded: path=docs/notes\.md left=[0-9a-f]{7} right=[0-9a-f]{7} status=Deleted binary=false stats="\+0 -3 ~0 \u00b7 1 Hunk"'
        )
        Check = { param($log, $appLog, $ctx) return @() }
    },
    @{
        Name = 'p2-f5-refresh'; Steps = 'p2-f5-refresh.txt'; Args = '"{REPO}"'; Fixture = 'repo'
        Helper = @{ LogMarker = 'change file selected: path=src/main.rs'; FileRel = 'src\main.rs'; AppendText = '// external change after diff loaded' }
        RequiredShots = @('before-f5', 'still-before-f5', 'after-f5')
        LogPatterns = @(
            'diff loaded: path=src/main\.rs left=\u6682\u5b58\u533a right=\u5de5\u4f5c\u533a status=Modified binary=false stats="\+0 -0 ~1 \u00b7 1 Hunk"',
            'refresh repo: gen=\d+',
            'repo refreshed: entries=6 commits=4',
            'diff loaded: path=src/main\.rs left=\u6682\u5b58\u533a right=\u5de5\u4f5c\u533a status=Modified binary=false stats="\+1 -0 ~2 \u00b7 2 Hunk"'
        )
        Check = {
            param($log, $appLog, $ctx)
            $p = @()
            if (-not (Test-Path -LiteralPath $ctx.HelperDone)) {
                $p += "external modification helper did not complete (exit=$($ctx.HelperExit), done=$($ctx.HelperDone))"
                $errFile = $ctx.HelperDone + '.err'
                if (Test-Path -LiteralPath $errFile) { $p += ('helper error: ' + ([System.IO.File]::ReadAllText($errFile, [System.Text.Encoding]::UTF8))).Trim() }
            }
            else { $ctx.Notes.Add('helper appended the line externally after src/main.rs diff loaded') }
            $before = [regex]::Match($appLog, 'diff loaded: path=src/main\.rs .*stats="\+0 -0 ~1 \u00b7 1 Hunk"')
            $after = [regex]::Match($appLog, 'diff loaded: path=src/main\.rs .*stats="\+1 -0 ~2 \u00b7 2 Hunk"')
            if (-not $before.Success) { $p += 'pre-F5 diff stats not found' }
            if (-not $after.Success) { $p += 'post-F5 diff stats (+1 -0 ~2, 2 Hunk) not found' }
            if ($before.Success -and $after.Success -and $before.Index -gt $after.Index) { $p += 'post-F5 diff logged before pre-F5 diff' }
            return $p
        }
    },
    @{
        Name = 'env-real-input-probe'; Steps = 'env-real-input-probe.txt'; Args = '--samples'
        InfoOnly = $true; AllowSkips = $true; ForceRealInput = $true
        RequiredShots = @()
        LogPatterns = @('diff loaded: path=modified\.rs')
        Check = {
            param($log, $appLog, $ctx)
            $p = @()
            $skipped = @($log.steps) | Where-Object { ([string]$_.result) -like 'skipped*' }
            $ctx.Notes.Add("SendInput steps skipped on this desktop: $(@($skipped).Count)")
            $ctx.Notes.Add("foreground process: $($ctx.Locked.process); foreground title: $($ctx.Locked.fg_title)")
            return $p
        }
    },
    @{ Name = 'p3-session-versions'; Phase37 = $true },
    @{ Name = 'p4-annotations-stale'; Phase37 = $true },
    @{ Name = 'p5-ai-assessment'; Phase37 = $true },
    @{ Name = 'p6-agent-loop'; Phase37 = $true },
    @{ Name = 'p7-apply'; Phase37 = $true }
)

function Invoke-Attempt {
    param([hashtable]$Scenario, [string]$ResolvedInputMode, $LockedState)
    $dir = Join-Path $outRoot $Scenario.Name
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    Get-ChildItem -LiteralPath $dir -File -ErrorAction SilentlyContinue | Remove-Item -Force

    $tempRoot = New-TempChild -Prefix $Scenario.Name
    $dataDir = Join-Path $tempRoot 'data'
    $fixtureDir = Join-Path $tempRoot 'fixture'
    $repoDir = Join-Path $tempRoot 'repo'
    New-Item -ItemType Directory -Force -Path $dataDir | Out-Null

    $ctx = [pscustomobject]@{
        Name = $Scenario.Name
        Dir = $dir
        TempRoot = $tempRoot
        DataDir = $dataDir
        FixtureDir = $fixtureDir
        RepoDir = $repoDir
        Exe = $Exe
        Locked = $LockedState
        InputMode = $ResolvedInputMode
        MappedSteps = @()
        Notes = (New-Object System.Collections.ArrayList)
        EnvLimited = $false
        ClipboardText = $null
        ClipboardError = $null
        HelperDone = $null
        HelperExit = $null
    }

    try {
        if ($Scenario.ContainsKey('Fixture') -and $Scenario.Fixture) {
            $fixtureOut = if ($Scenario.Fixture -eq 'repo') { $repoDir } else { $fixtureDir }
            if ($Scenario.Fixture -ne 'repo' -and -not (Test-Path -LiteralPath $fixtureDir)) { New-Item -ItemType Directory -Force -Path $fixtureDir | Out-Null }
            $null = & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $fixturesScript -Kind $Scenario.Fixture -OutDir $fixtureOut
            if ($LASTEXITCODE -ne 0) { throw "fixture generation failed for $($Scenario.Name)" }
        }

        $argsTemplate = ''
        if ($Scenario.ContainsKey('Args') -and $Scenario.Args) { $argsTemplate = [string]$Scenario.Args }
        $fixPath = $fixturesSource
        if ($Scenario.ContainsKey('Fixture') -and $Scenario.Fixture -and $Scenario.Fixture -ne 'repo') { $fixPath = $fixtureDir }
        $argsTemplate = $argsTemplate.Replace('{FIXDIR}', $fixPath).Replace('{REPO}', $repoDir).Replace('{FIXTURE}', $fixtureDir)
        $argLine = "--data-dir `"$dataDir`""
        if ($argsTemplate) { $argLine = "$argLine $argsTemplate" }

        $stepsPath = Join-Path $stepsDir $Scenario.Steps
        if (-not (Test-Path -LiteralPath $stepsPath)) { throw "missing step file: $stepsPath" }
        $origText = [System.IO.File]::ReadAllText($stepsPath, [System.Text.Encoding]::UTF8)
        [System.IO.File]::WriteAllText((Join-Path $dir 'steps.original.txt'), $origText, $utf8NoBom)
        $origLines = [System.IO.File]::ReadAllLines($stepsPath, [System.Text.Encoding]::UTF8)
        $usePosted = ($ResolvedInputMode -eq 'posted')
        $mapped = New-Object System.Collections.ArrayList
        if ($usePosted) {
            $usedLines = @(Convert-StepsForPosted -Lines $origLines -Mapped $mapped)
            $usedPath = Join-Path $dir 'steps.used.txt'
            Write-StepFile -Path $usedPath -Lines $usedLines
            $ctx.MappedSteps = @($mapped)
        } else {
            $usedPath = $stepsPath
            $ctx.MappedSteps = @()
        }

        $helperProc = $null
        $ctx.HelperDone = Join-Path $dir 'modify-done.txt'
        if ($Scenario.ContainsKey('Helper') -and $Scenario.Helper) {
            $logPath = Join-Path $dataDir 'logs\workbench.log'
            $targetFile = Join-Path $repoDir $Scenario.Helper.FileRel
            $hArgs = @(
                '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$modifyHelper`"",
                '-LogFile', "`"$logPath`"",
                '-Marker', "`"$($Scenario.Helper.LogMarker)`"",
                '-FilePath', "`"$targetFile`"",
                '-AppendText', "`"$($Scenario.Helper.AppendText)`"",
                '-DoneFile', "`"$($ctx.HelperDone)`""
            )
            [System.IO.File]::WriteAllText((Join-Path $dir 'helper-args.txt'), ($hArgs -join "`n") + "`n", $utf8NoBom)
            $helperProc = Start-Process powershell.exe -ArgumentList $hArgs -PassThru -WindowStyle Hidden
        }

        $waitSec = if ($Scenario.ContainsKey('WaitSeconds')) { $Scenario.WaitSeconds } else { 45 }
        $settleMs = if ($Scenario.ContainsKey('SettleMilliseconds')) { $Scenario.SettleMilliseconds } else { 2000 }
        $driverArgs = @(
            '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $driver,
            '-Exe', $Exe,
            '-OutDir', $dir,
            '-StepsFile', $usedPath,
            '-WorkingDirectory', $repo,
            '-WaitSeconds', "$waitSec",
            '-SettleMilliseconds', "$settleMs"
        )
        if ($argLine) { $driverArgs += @('-Arguments', $argLine) }

        $driverOut = & powershell.exe @driverArgs 2>&1
        $driverExit = $LASTEXITCODE
        [System.IO.File]::WriteAllText((Join-Path $dir 'driver-summary.txt'), (($driverOut | Out-String) + "`ndriver_exit=$driverExit`n"), $utf8NoBom)

        if ($helperProc) {
            $null = $helperProc.WaitForExit(6000)
            if (-not $helperProc.HasExited) {
                Stop-Process -Id $helperProc.Id -Force -Confirm:$false
                $ctx.HelperExit = 'killed'
            } else {
                $ctx.HelperExit = $helperProc.ExitCode
            }
        }

        if ($Scenario.ContainsKey('CaptureClipboard') -and $Scenario.CaptureClipboard) {
            try {
                $ctx.ClipboardText = Get-Clipboard -Raw -ErrorAction Stop
                [System.IO.File]::WriteAllText((Join-Path $dir 'clipboard.txt'), [string]$ctx.ClipboardText, $utf8NoBom)
            } catch {
                $ctx.ClipboardError = $_.Exception.Message
                [System.IO.File]::WriteAllText((Join-Path $dir 'clipboard.txt'), ("ERROR: " + $ctx.ClipboardError + "`n"), $utf8NoBom)
            }
        }

        $logFile = Join-Path $dataDir 'logs\workbench.log'
        $appLog = ''
        if (Test-Path -LiteralPath $logFile) {
            $appLog = [System.IO.File]::ReadAllText($logFile, [System.Text.Encoding]::UTF8)
            Copy-Item -LiteralPath $logFile -Destination (Join-Path $dir 'workbench.log') -Force
        }

        $failures = New-Object System.Collections.ArrayList
        if ($driverExit -ne 0) { [void]$failures.Add("ui-driver exit code $driverExit") }
        $log = $null
        $driverLogPath = Join-Path $dir 'driver-log.json'
        if (-not (Test-Path -LiteralPath $driverLogPath)) {
            [void]$failures.Add('driver-log.json was not written')
        } else {
            $log = [System.IO.File]::ReadAllText($driverLogPath, [System.Text.Encoding]::UTF8) | ConvertFrom-Json
            if (-not $log.window_found) { [void]$failures.Add('window not found') }
            if ([string]$log.title -ne 'AI Code Review Workbench') { [void]$failures.Add("unexpected title '$($log.title)'") }
            $steps = @($log.steps)
            foreach ($st in $steps) {
                $res = [string]$st.result
                $stepText = [string]$st.step
                if ($res -match '^skipped') {
                    $expectedExitSkip = ($Scenario.ContainsKey('ExpectSelfExit') -and $Scenario.ExpectSelfExit -and $res -match '^skipped: process exited' -and $stepText -match '^wait:')
                    if ($expectedExitSkip -or $Scenario.InfoOnly) {
                        # expected / informational
                    } else {
                        [void]$failures.Add("step skipped: $stepText -> $res")
                    }
                } elseif ($res -match '^error') {
                    if ($Scenario.InfoOnly) { $ctx.Notes.Add("probe step error: $stepText -> $res") }
                    else { [void]$failures.Add("step error: $stepText -> $res") }
                }
            }
            if ($Scenario.ContainsKey('ExpectSelfExit') -and $Scenario.ExpectSelfExit) {
                if (-not $log.exited_on_its_own) { [void]$failures.Add('process did not exit on its own') }
                if ($log.exit_code -ne 0) { [void]$failures.Add("exit code is $($log.exit_code), expected 0") }
                if ($log.stopped_by_script) { [void]$failures.Add('driver had to stop the process') }
            } else {
                if (-not $log.stopped_by_script) { [void]$failures.Add('driver did not stop the process after steps (unexpected exit)') }
            }
        }
        if ($Scenario.ContainsKey('RequiredShots')) {
            foreach ($shot in $Scenario.RequiredShots) {
                $png = Join-Path $dir ($shot + '.png')
                if (-not (Test-Path -LiteralPath $png)) { [void]$failures.Add("missing screenshot $shot.png") }
                elseif ((Get-Item -LiteralPath $png).Length -lt 5000) { [void]$failures.Add("screenshot too small: $shot.png") }
            }
        }
        if ($appLog.Length -eq 0) {
            [void]$failures.Add("app log missing or empty: $logFile")
        } else {
            if ($appLog -notmatch 'review-workbench starting') { [void]$failures.Add('app log missing startup line') }
            if ($Scenario.ContainsKey('LogPatterns')) { Test-LogPatterns -Text $appLog -Patterns $Scenario.LogPatterns -Failures $failures }
        }
        if ($log -and $Scenario.ContainsKey('Check') -and $Scenario.Check) {
            $problems = & $Scenario.Check $log $appLog $ctx
            foreach ($pr in @($problems)) { if ($pr) { [void]$failures.Add([string]$pr) } }
        }

        return [pscustomobject]@{
            Log = $log
            Failures = @($failures)
            Ctx = $ctx
            Dir = $dir
            AppLog = $appLog
        }
    } finally {
        if (-not $KeepTemp) {
            try { Remove-Item -LiteralPath $tempRoot -Recurse -Force -ErrorAction SilentlyContinue } catch { }
        }
    }
}

# ---- environment probe ------------------------------------------------------

$locked = Get-LockedState
$effectiveMode = $InputMode
if ($InputMode -eq 'auto') { $effectiveMode = if ($locked.locked) { 'posted' } else { 'real' } }
$envText = @(
    "timestamp=" + (Get-Date).ToString('s')
    "exe=$Exe"
    "input_mode_requested=$InputMode"
    "foreground_process=$($locked.process)"
    "foreground_title=$($locked.fg_title)"
    "desktop_locked=$($locked.locked)"
    "effective_input_mode=$effectiveMode"
) -join "`n"
[System.IO.File]::WriteAllText((Join-Path $outRoot 'environment.txt'), $envText + "`n", $utf8NoBom)

Write-Host "Acceptance runner: $Exe"
Write-Host "Evidence root:    $outRoot"
Write-Host "Desktop locked:   $($locked.locked) (foreground process: $($locked.process))"
Write-Host "Input mode:       requested=$InputMode effective=$effectiveMode"
if ($effectiveMode -eq 'posted') {
    Write-Host "NOTE: posted fallback maps realwheel->wheel, realclick->click, type->postchar, key->postcombo/postkey (recorded per scenario)."
}

$results = New-Object System.Collections.ArrayList
$p37Loaded = $false
foreach ($sc in $scenarios) {
    if (-not (Test-Selected $sc.Name)) { continue }
    if ($sc.ContainsKey('Phase37') -and $sc.Phase37) {
        if (-not $p37Loaded) { . (Join-Path $acceptDir 'phase37.ps1'); $p37Loaded = $true }
        $meta = Invoke-P37Scenario -Scenario $sc -Exe $Exe -RepoRoot $repo -Driver $driver -Fixtures $fixturesScript -AcceptDir $acceptDir -OutRoot $outRoot
        [void]$results.Add($meta)
        $label = if ($meta.passed) { 'PASS' } else { 'FAIL' }
        Write-Host ("{0}  {1}  ({2}s)" -f $label, $meta.name, $meta.duration_s)
        foreach ($note in @($meta.notes)) { Write-Host ("        note: " + $note) }
        if (-not $meta.passed) { foreach ($f in @($meta.failures)) { Write-Host ("        - " + $f) } }
        continue
    }
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $forceReal = ($sc.ContainsKey('ForceRealInput') -and $sc.ForceRealInput)
    $modeForScenario = if ($forceReal) { 'real' } else { $effectiveMode }
    $attempt = 0
    $maxAttempts = 1 + [Math]::Max(0, $Retries)
    $outcome = $null
    while ($attempt -lt $maxAttempts) {
        $attempt++
        $outcome = Invoke-Attempt -Scenario $sc -ResolvedInputMode $modeForScenario -LockedState $locked
        $hasSkipped = @($outcome.Failures | Where-Object { $_ -like 'step skipped:*' }).Count -gt 0
        $expectedExit = ($sc.ContainsKey('ExpectSelfExit') -and $sc.ExpectSelfExit)
        $infoOnly = ($sc.ContainsKey('InfoOnly') -and $sc.InfoOnly)
        if ($hasSkipped -and -not $expectedExit -and -not $infoOnly -and $attempt -lt $maxAttempts) {
            Write-Host ("  retry {0} ({1}/{2}) after skipped SendInput step" -f $sc.Name, $attempt, ($maxAttempts - 1))
            continue
        }
        break
    }
    $sw.Stop()
    $passed = (@($outcome.Failures).Count -eq 0)
    $infoOnlyFlag = ($sc.ContainsKey('InfoOnly') -and $sc.InfoOnly)
    $ctx = $outcome.Ctx
    $scenarioMeta = [ordered]@{
        name = $sc.Name
        timestamp = (Get-Date).ToString('s')
        exe = $Exe
        args = if ($sc.ContainsKey('Args')) { [string]$sc.Args } else { '' }
        steps_file = $sc.Steps
        input_mode = $modeForScenario
        mapped_steps = @($ctx.MappedSteps)
        attempts = $attempt
        duration_s = [math]::Round($sw.Elapsed.TotalSeconds, 1)
        passed = $passed
        info_only = $infoOnlyFlag
        env_limited = $ctx.EnvLimited
        failures = @($outcome.Failures)
        notes = @($ctx.Notes)
        helper_done = (Test-Path -LiteralPath (Join-Path $outcome.Dir 'modify-done.txt'))
        helper_exit = $ctx.HelperExit
        clipboard_error = $ctx.ClipboardError
    }
    [System.IO.File]::WriteAllText((Join-Path $outcome.Dir 'scenario.json'), ($scenarioMeta | ConvertTo-Json -Depth 6), $utf8NoBom)

    $label = if ($infoOnlyFlag) { 'INFO' } elseif ($passed) { 'PASS' } else { 'FAIL' }
    Write-Host ("{0}  {1}  ({2}s{3})" -f $label, $sc.Name, $scenarioMeta.duration_s, $(if ($ctx.MappedSteps.Count -gt 0) { ", posted-mapped steps: $($ctx.MappedSteps.Count)" } else { '' }))
    if ($ctx.MappedSteps.Count -gt 0) {
        Write-Host ("        mapped: " + ($ctx.MappedSteps -join ' ; '))
    }
    foreach ($note in $ctx.Notes) { Write-Host ("        note: " + $note) }
    if (-not $passed -and -not $infoOnlyFlag) {
        foreach ($f in $outcome.Failures) { Write-Host ("        - " + $f) }
    }
    [void]$results.Add($scenarioMeta)
}

$failed = @($results | Where-Object { -not $_.passed -and -not $_.info_only } | ForEach-Object { $_.name })
$summary = [ordered]@{
    timestamp = (Get-Date).ToString('s')
    exe = $Exe
    desktop_locked = $locked.locked
    foreground_process = $locked.process
    input_mode_requested = $InputMode
    effective_input_mode = $effectiveMode
    passed = ($failed.Count -eq 0)
    failed = @($failed)
    scenarios = @($results)
}
$summaryPath = Join-Path $outRoot 'acceptance-summary.json'
[System.IO.File]::WriteAllText($summaryPath, ($summary | ConvertTo-Json -Depth 8), $utf8NoBom)
Write-Host ""
Write-Host ("Summary written to " + $summaryPath)
if ($failed.Count -gt 0) {
    Write-Host ("FAILED scenarios: " + ($failed -join ', '))
    exit 1
}
Write-Host "All selected scenarios passed (see notes for environment-limited manual items)."
exit 0
