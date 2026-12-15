# Phase 3-7 real-input UI acceptance scenarios (defect prefix UB).
# Pure ASCII PowerShell 5.1. All Chinese UI strings / typed inputs are read from
# p37-strings.json and written to UTF-8 step files, so this script stays ASCII-only.

$script:P37Strings = $null
$script:P37AcceptDir = $null
$script:P37Utf8 = $null

function Initialize-P37 {
    param([string]$AcceptDir)
    $script:P37AcceptDir = $AcceptDir
    $script:P37Utf8 = New-Object System.Text.UTF8Encoding($false)
    if ($null -eq $script:P37Strings) {
        $path = Join-Path $AcceptDir 'p37-strings.json'
        $script:P37Strings = [System.IO.File]::ReadAllText($path, [System.Text.Encoding]::UTF8) | ConvertFrom-Json
    }
}

function Read-SharedUtf8 {
    param([string]$Path)
    if (-not (Test-Path -LiteralPath $Path)) { return '' }
    try {
        $fs = [System.IO.File]::Open($Path, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::ReadWrite)
        try {
            $sr = New-Object System.IO.StreamReader($fs, [System.Text.Encoding]::UTF8, $true)
            return $sr.ReadToEnd()
        } finally { $fs.Dispose() }
    } catch { return '' }
}

function Write-Utf8Text {
    param([string]$Path, [string]$Text)
    [System.IO.File]::WriteAllText($Path, $Text, (New-Object System.Text.UTF8Encoding($false)))
}

function Get-TreeFingerprint {
    param([string]$Root, [string]$ExcludeRelPrefix = '')
    $base = (Get-Item -LiteralPath $Root -Force).FullName.TrimEnd('\')
    $rows = New-Object System.Collections.ArrayList
    Get-ChildItem -LiteralPath $Root -Recurse -Force -File | Sort-Object FullName | ForEach-Object {
        $rel = $_.FullName.Substring($base.Length + 1)
        if ($ExcludeRelPrefix -and $rel.StartsWith($ExcludeRelPrefix)) { return }
        $hash = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        [void]$rows.Add(($rel + '|' + $_.Length + '|' + $hash + '|' + $_.LastWriteTimeUtc.Ticks))
    }
    return @($rows)
}

function Get-P37Sha256String {
    param([string]$Text)
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try {
        $bytes = (New-Object System.Text.UTF8Encoding($false)).GetBytes($Text)
        $hash = $sha.ComputeHash($bytes)
        return (($hash | ForEach-Object { $_.ToString('x2') }) -join '')
    } finally { $sha.Dispose() }
}

function Get-P37HashOrAbsent {
    param([string]$Path)
    if (Test-Path -LiteralPath $Path -PathType Leaf) { return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant() }
    return 'ABSENT'
}

function Compare-Fingerprints {
    param([string[]]$Before, [string[]]$After)
    $b = $Before -join "`n"
    $a = $After -join "`n"
    return ($a -eq $b)
}

function Invoke-P37Driver {
    param(
        [string]$Exe, [string]$RepoRoot, [string]$Driver, [string]$OutDir,
        [string[]]$Steps, [string]$RunName, [string]$Arguments,
        [int]$WaitSeconds = 45, [int]$SettleMilliseconds = 2000
    )
    $stepsPath = Join-Path $OutDir ("steps-" + $RunName + ".txt")
    Write-Utf8Text -Path $stepsPath -Text (($Steps -join "`n") + "`n")
    $dl = Join-Path $OutDir 'driver-log.json'
    if (Test-Path -LiteralPath $dl) { Remove-Item -LiteralPath $dl -Force }
    $dargs = @(
        '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $Driver,
        '-Exe', $Exe, '-OutDir', $OutDir, '-StepsFile', $stepsPath,
        '-WorkingDirectory', $RepoRoot,
        '-WaitSeconds', "$WaitSeconds", '-SettleMilliseconds', "$SettleMilliseconds"
    )
    if ($Arguments) { $dargs += @('-Arguments', $Arguments) }
    $out = & powershell.exe @dargs 2>&1
    $exit = $LASTEXITCODE
    Write-Utf8Text -Path (Join-Path $OutDir ("driver-summary-" + $RunName + ".txt")) -Text ((($out | Out-String) + "`ndriver_exit=$exit`n"))
    $log = $null
    if (Test-Path -LiteralPath $dl) {
        $logText = Read-SharedUtf8 $dl
        Copy-Item -LiteralPath $dl -Destination (Join-Path $OutDir ("driver-log-" + $RunName + ".json")) -Force
        Remove-Item -LiteralPath $dl -Force
        $log = $logText | ConvertFrom-Json
    }
    foreach ($f in @('app.stdout.txt', 'app.stderr.txt')) {
        $src = Join-Path $OutDir $f
        if (Test-Path -LiteralPath $src) {
            Copy-Item -LiteralPath $src -Destination (Join-Path $OutDir ($RunName + '-' + $f)) -Force
        }
    }
    return [pscustomobject]@{ Log = $log; Exit = $exit; StepsPath = $stepsPath }
}

function Start-P37Helper {
    param([string]$AcceptDir, [string]$ScriptName, [string[]]$ArgList)
    $script = Join-Path $AcceptDir $ScriptName
    return Start-Process powershell.exe -ArgumentList (@('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $script) + $ArgList) -PassThru -WindowStyle Hidden
}

function Wait-P37File {
    param([string]$Path, [int]$TimeoutSeconds = 30)
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    while ((Get-Date) -lt $deadline) {
        if (Test-Path -LiteralPath $Path) { return $true }
        Start-Sleep -Milliseconds 150
    }
    return $false
}

function New-P37WritePlan {
    param([string]$Path, [hashtable[]]$Files, [string[]]$Delete = @())
    $obj = [ordered]@{
        files = @($Files | ForEach-Object { [ordered]@{ path = $_['path']; content = $_['content'] } })
        delete = @($Delete)
    }
    Write-Utf8Text -Path $Path -Text ($obj | ConvertTo-Json -Depth 5)
}

function Read-ReviewOriginalMain {
    $p = Join-Path $script:P37SourceFixtures 'review-main-original.txt'
    return [System.IO.File]::ReadAllText($p, [System.Text.Encoding]::UTF8)
}

# Original src/main.rs of the 'review' fixture (must match tools/acceptance/fixtures.ps1).
$script:P37MainOriginal = @(
    '// main entry for the acceptance fixture',
    'fn main() {',
    '    let total = compute(10);',
    '    println!("total = {}", total);',
    '}',
    '',
    'fn compute(n: i64) -> i64 {',
    '    n * 2',
    '}',
    '',
    'fn helper() -> i64 {',
    '    1',
    '}',
    '',
    'fn cleanup() {',
    '    println!("cleanup");',
    '}',
    '',
    'fn render(value: i64) {',
    '    println!("value = {}", value);',
    '}'
) -join "`n"

function Get-P37MainVariant {
    param([hashtable]$Replacements)
    $lines = $script:P37MainOriginal -split "`n"
    for ($i = 0; $i -lt $lines.Count; $i++) {
        $n = $i + 1
        if ($Replacements.ContainsKey($n)) { $lines[$i] = $Replacements[$n] }
    }
    return (($lines -join "`n") + "`n")
}

function Invoke-P37Scenario {
    param([hashtable]$Scenario, [string]$Exe, [string]$RepoRoot, [string]$Driver, [string]$Fixtures, [string]$AcceptDir, [string]$OutRoot)
    Initialize-P37 -AcceptDir $AcceptDir
    $name = [string]$Scenario.Name
    $dir = Join-Path $OutRoot $name
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    Get-ChildItem -LiteralPath $dir -Force | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue

    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $tempRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("rw-p37-" + $name + "-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
    $dataDir = Join-Path $tempRoot 'data'
    $repoDir = Join-Path $tempRoot 'repo'
    New-Item -ItemType Directory -Force -Path $dataDir | Out-Null

    $ctx = [pscustomobject]@{
        Name = $name; Dir = $dir; TempRoot = $tempRoot; DataDir = $dataDir; RepoDir = $repoDir
        Exe = $Exe; RepoRoot = $RepoRoot; Driver = $Driver; AcceptDir = $AcceptDir
        Failures = (New-Object System.Collections.ArrayList)
        Notes = (New-Object System.Collections.ArrayList)
        EnvLimited = $false; Extra = [ordered]@{}
    }

    $fixtureOk = $false
    try {
        $null = & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $Fixtures -Kind 'review' -OutDir $repoDir
        if ($LASTEXITCODE -ne 0) { throw "review fixture generation failed" }
        $fixtureOk = $true
    } catch {
        [void]$ctx.Failures.Add("setup: " + $_.Exception.Message)
    }

    if ($fixtureOk) {
        switch ($name) {
            'p3-session-versions' { Invoke-P37P3 -Ctx $ctx }
            'p4-annotations-stale' { Invoke-P37P4 -Ctx $ctx }
            'p5-ai-assessment' { Invoke-P37P5 -Ctx $ctx }
            'p6-agent-loop' { Invoke-P37P6 -Ctx $ctx }
            'p7-apply' { Invoke-P37P7 -Ctx $ctx }
            default { [void]$ctx.Failures.Add("unknown Phase 3-7 scenario: $name") }
        }
    }

    # Copy the full app log as evidence.
    $logPath = Join-Path $dataDir 'logs\workbench.log'
    if (Test-Path -LiteralPath $logPath) { Copy-Item -LiteralPath $logPath -Destination (Join-Path $dir 'workbench.log') -Force }

    $sw.Stop()
    $passed = (@($ctx.Failures).Count -eq 0)
    $meta = [ordered]@{
        name = $name
        timestamp = (Get-Date).ToString('s')
        exe = $Exe
        args = 'repo + --data-dir (fresh temp; per-run step files steps-*.txt)'
        input_mode = 'posted (locked desktop; click/drag/wheel/postchar/postkey/step files)'
        mapped_steps = @()
        attempts = 1
        duration_s = [math]::Round($sw.Elapsed.TotalSeconds, 1)
        passed = $passed
        info_only = $false
        env_limited = $ctx.EnvLimited
        failures = @($ctx.Failures)
        notes = @($ctx.Notes)
    }
    if ($ctx.Extra.Count -gt 0) { $meta['extra'] = $ctx.Extra }
    Write-Utf8Text -Path (Join-Path $dir 'scenario.json') -Text ($meta | ConvertTo-Json -Depth 8)
    if (-not $KeepTemp) {
        try { Remove-Item -LiteralPath $tempRoot -Recurse -Force -ErrorAction SilentlyContinue } catch { }
    } else {
        [void]$ctx.Notes.Add("temp kept at $tempRoot")
    }
    return [pscustomobject]$meta
}

# ---- P3: Review Session (snapshot, version A/B, rounds, presets, isolation) ----

function Invoke-P37P3 {
    param($Ctx)
    $s = $script:P37Strings.p3
    $logFile = Join-Path $Ctx.DataDir 'logs\workbench.log'
    $repoBefore = Get-TreeFingerprint $Ctx.RepoDir
    Write-Utf8Text -Path (Join-Path $Ctx.Dir 'repo-before.txt') -Text (($repoBefore -join "`n") + "`n")

    # Plan for the external edit of version A's materialized directory.
    $mainEdited = Get-P37MainVariant -Replacements @{ 3 = '    let total = compute(20);'; 8 = '    n * 3' }
    $planPath = Join-Path $Ctx.Dir 'edit-plan-a.json'
    New-P37WritePlan -Path $planPath -Files @(
        @{ path = 'src/main.rs'; content = $mainEdited },
        @{ path = 'src/added.txt'; content = $s.added_file_content }
    )
    $editDone = Join-Path $Ctx.Dir 'edit-done.txt'
    $bBefore = Join-Path $Ctx.Dir 'b-before.txt'
    $helper = Start-P37Helper -AcceptDir $Ctx.AcceptDir -ScriptName 'edit-dir-after-log.ps1' -ArgList @(
        '-LogFile', "`"$logFile`"", '-Marker', "`"version directory opened: path=([^\r\n]+)`"",
        '-PlanFile', "`"$planPath`"", '-SiblingName', 'B', '-SiblingOut', "`"$bBefore`"",
        '-DoneFile', "`"$editDone`"", '-TimeoutSeconds', '45'
    )

    $args = "--data-dir `"$($Ctx.DataDir)`" `"$($Ctx.RepoDir)`""
    $title = $s.title
    $steps1 = @(
        'wait:2500', 'shot:01-repo-opened',
        'click:0.737,0.02113', 'wait:900', 'shot:02-picker-open',
        'click:0.0701,0.0612', 'wait:700', 'shot:03-new-session-form',
        "postchar:$($s.title)", 'wait:400', 'shot:04-title-typed',
        'postkey:enter', 'wait:5000', 'shot:05-session-created',
        'click:0.6680,0.06007', 'wait:700', 'shot:06-version-form',
        "postchar:$($s.desc_a)", 'wait:300', 'postkey:enter', 'wait:2600', 'shot:07-version-a-created',
        'click:0.6680,0.06007', 'wait:700',
        "postchar:$($s.desc_b)", 'wait:300', 'postkey:enter', 'wait:2600', 'shot:08-version-b-created',
        'click:0.2580,0.02113', 'wait:1600', 'shot:09-version-a-selected',
        'click:0.9082,0.06007', 'wait:2600', 'shot:10-a-dir-opened-edited',
        'click:0.9625,0.06007', 'wait:3500', 'shot:11-after-ingest-a2',
        'click:0.7430,0.06007', 'wait:700', 'shot:12-a3-form',
        "postchar:$($s.desc_a3)", 'wait:300', 'postkey:enter', 'wait:2800', 'shot:13-version-a3-created'
    )
    $r1 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps1 -RunName 'run1' -Arguments $args -WaitSeconds 45 -SettleMilliseconds 2000
    $null = $helper.WaitForExit(5000)
    if (-not $helper.HasExited) { Stop-Process -Id $helper.Id -Force -Confirm:$false }
    $log1 = Read-SharedUtf8 $logFile
    if (-not (Test-Path -LiteralPath $editDone)) { [void]$Ctx.Failures.Add('external edit helper did not run (open dir marker missing)') }
    else {
        $editInfo = Read-SharedUtf8 $editDone
        if ($editInfo -notmatch 'done=1') { [void]$Ctx.Failures.Add("external edit helper failed: $editInfo") }
        else { [void]$Ctx.Notes.Add('external edit of version A directory applied by helper after 打开目录') }
    }

    # Session / version assertions from run 1.
    $sessionId = ''
    $m = [regex]::Match($log1, 'session created: id=([0-9a-f-]+) title="([^"]+)"')
    if (-not $m.Success) { [void]$Ctx.Failures.Add('session created log missing') }
    else {
        $sessionId = $m.Groups[1].Value
        if ($m.Groups[2].Value -ne $title) { [void]$Ctx.Failures.Add("session title mismatch: got [$($m.Groups[2].Value)]") }
    }
    if ($sessionId) {
        $patterns = @(
            'new session form opened',
            'session opened: id=' + [regex]::Escape($sessionId),
            'new version form opened: parent=Original',
            'version created: session=' + [regex]::Escape($sessionId) + ' label=A description="',
            'version created: session=' + [regex]::Escape($sessionId) + ' label=B description="',
            'version created: session=' + [regex]::Escape($sessionId) + ' label=A2 description="',
            'version created: session=' + [regex]::Escape($sessionId) + ' label=A3 description="',
            'versions reloaded: session=' + [regex]::Escape($sessionId) + ' count=1',
            'versions reloaded: session=' + [regex]::Escape($sessionId) + ' count=2',
            'versions reloaded: session=' + [regex]::Escape($sessionId) + ' count=3',
            'versions reloaded: session=' + [regex]::Escape($sessionId) + ' count=4',
            'ingesting version directory: version=A',
            'opening version directory: version=A'
        )
        foreach ($p in $patterns) {
            if ($log1 -notmatch $p) { [void]$Ctx.Failures.Add("log pattern missing: $p") }
        }
        $expectedDir = Join-Path $Ctx.DataDir ("versions\" + $sessionId + "\A")
        $od = [regex]::Match($log1, 'version directory opened: path=([^\r\n]+)')
        if (-not $od.Success) { [void]$Ctx.Failures.Add('version directory opened log missing') }
        elseif ($od.Groups[1].Value.Trim() -ne $expectedDir) { [void]$Ctx.Failures.Add("version dir path mismatch: got [$($od.Groups[1].Value.Trim())] expected [$expectedDir]") }
        else { [void]$Ctx.Notes.Add("version A directory path: $expectedDir") }

        $a2Dir = Join-Path $Ctx.DataDir ("versions\" + $sessionId + "\A2")
        $a3Dir = Join-Path $Ctx.DataDir ("versions\" + $sessionId + "\A3")
        $bDir = Join-Path $Ctx.DataDir ("versions\" + $sessionId + "\B")
        foreach ($d in @($a2Dir, $a3Dir, $bDir)) {
            if (-not (Test-Path -LiteralPath (Join-Path $d 'src\main.rs'))) { [void]$Ctx.Failures.Add("materialized dir missing: $d") }
        }
        if (Test-Path -LiteralPath $a2Dir) {
            $a2Main = Read-SharedUtf8 (Join-Path $a2Dir 'src\main.rs')
            if ($a2Main -ne $mainEdited) { [void]$Ctx.Failures.Add('A2 materialized main.rs does not match the external edit') }
            $added = Join-Path $a2Dir 'src\added.txt'
            if (-not (Test-Path -LiteralPath $added)) { [void]$Ctx.Failures.Add('A2 materialized src/added.txt missing') }
            elseif ((Read-SharedUtf8 $added) -ne $s.added_file_content) { [void]$Ctx.Failures.Add('A2 src/added.txt content mismatch') }
        }
        # Isolation: B unchanged by editing A (compare with helper snapshot of B before the edit).
        if (Test-Path -LiteralPath $bBefore) {
            $bBeforeLines = @([System.IO.File]::ReadAllLines($bBefore, [System.Text.Encoding]::UTF8) | Where-Object { $_ -ne '' })
            $bAfter = Get-TreeFingerprint $bDir
            if (-not (Compare-Fingerprints -Before $bBeforeLines -After $bAfter)) {
                [void]$Ctx.Failures.Add('isolation: version B directory changed after editing A / ingesting A2 / creating A3')
            } else {
                [void]$Ctx.Notes.Add("isolation: B directory fingerprint unchanged ($($bAfter.Count) files) after A edit/ingest/A3")
            }
            $bMain = Read-SharedUf8Safe (Join-Path $bDir 'src\main.rs')
            if ($bMain -ne ($script:P37MainOriginal + "`n")) { [void]$Ctx.Failures.Add('isolation: B src/main.rs differs from Original') }
            $bAdded = Join-Path $bDir 'src\added.txt'
            if (Test-Path -LiteralPath $bAdded) { [void]$Ctx.Failures.Add('isolation: added.txt leaked into version B directory') }
        } else {
            [void]$Ctx.Failures.Add('helper did not snapshot sibling B before editing A')
        }
        $Ctx.Extra['session_id'] = $sessionId
    }

    # ---- Run 2: reopen the session and click the comparison presets ----
    # Preset row positions measured from the 4-version layout (chips A, B, A2, A3).
    $a = $script:P37Strings.assert
    $steps2 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'shot:14-picker-with-session',
        'click:0.0658,0.0934', 'wait:3200', 'shot:15-session-reopened',
        'click:0.1855,0.1268', 'wait:1800', 'shot:16-preset-original-a2',
        'click:0.3981,0.1268', 'wait:1800', 'shot:17-preset-a-b',
        'click:0.3549,0.1268', 'wait:1800', 'shot:18-preset-a2-a3',
        'click:0.4367,0.1268', 'wait:1800', 'shot:19-preset-a-a-bogus'
    )
    $r2 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps2 -RunName 'run2' -Arguments $args -WaitSeconds 45 -SettleMilliseconds 2000
    $log2 = Read-SharedUtf8 $logFile
    $log2Only = ''
    if ($log1.Length -le $log2.Length) { $log2Only = $log2.Substring($log1.Length) } else { $log2Only = $log2 }
    $m2 = [regex]::Match($log2Only, 'session opened: id=([0-9a-f-]+)')
    if (-not $m2.Success) { [void]$Ctx.Failures.Add('run2: session did not reopen via picker') }
    else { [void]$Ctx.Notes.Add('run2: session reopened from picker with persisted versions') }

    $req = @(
        @{ label = 'preset Original↔A2 click'; text = ('comparison preset clicked: label=' + $a.preset_orig_a2) },
        @{ label = 'comparison Original↔版本 A2'; text = $a.cmp_orig_a2 },
        @{ label = 'preset A↔B click'; text = ('comparison preset clicked: label=' + $a.preset_ab) },
        @{ label = 'preset A2↔A3 click'; text = ('comparison preset clicked: label=' + $a.preset_a2a3) },
        @{ label = 'comparison 版本 A2↔版本 A3'; text = $a.cmp_a2_a3 }
    )
    foreach ($r in $req) {
        if ($log2Only.IndexOf([string]$r.text) -lt 0) { [void]$Ctx.Failures.Add("run2: log missing [" + $r.label + "]: " + $r.text) }
    }
    # Defect probe: with rounds A2/A3 plus root B, the preset bar also shows bogus
    # self/duplicate presets and A<->B compares the stale round A2.
    $hasBogusAa = $log2Only.IndexOf('comparison preset clicked: label=' + $a.preset_aa) -ge 0
    $hasBa = $log2Only.IndexOf('comparison preset clicked: label=' + $a.preset_ba) -ge 0
    $abCmpStale = $log2Only.IndexOf($a.cmp_a2_b) -ge 0
    if ($hasBogusAa -and $abCmpStale) {
        [void]$Ctx.Notes.Add('DEFECT UB-01: preset bar shows bogus self/duplicate presets (A vs A, B vs A) when a lineage has multiple rounds; clicking "A vs B" compares stale round A2 with B (' + $a.cmp_a2_b + ')')
        $Ctx.Extra['preset_defect'] = 'bogus A<->A self preset and stale A2<->B comparison confirmed from logs and screenshot 19-preset-a-a-bogus'
    } else {
        [void]$Ctx.Notes.Add("preset probe: bogus_aa=$hasBogusAa stale_ab=$abCmpStale")
    }
    if ($log2Only.IndexOf('comparison preset clicked: label=' + $a.preset_orig_a2) -lt 0) {
        [void]$Ctx.Notes.Add('note: Original vs A2 preset click not observed')
    }

    # Repo must be byte-for-byte and mtime identical before/after.
    $repoAfter = Get-TreeFingerprint $Ctx.RepoDir
    Write-Utf8Text -Path (Join-Path $Ctx.Dir 'repo-after.txt') -Text (($repoAfter -join "`n") + "`n")
    if (-not (Compare-Fingerprints -Before $repoBefore -After $repoAfter)) {
        [void]$Ctx.Failures.Add('fixture repo .git/worktree changed (hash or mtime differs before/after)')
    } else {
        [void]$Ctx.Notes.Add("fixture repo unchanged: $($repoAfter.Count) files (hash + mtime) identical before/after")
    }

    # Final B isolation check after both runs.
    if (Test-Path -LiteralPath $bBefore) {
        $bBeforeLines = @([System.IO.File]::ReadAllLines($bBefore, [System.Text.Encoding]::UTF8) | Where-Object { $_ -ne '' })
        $bDir = Join-Path $Ctx.DataDir ("versions\" + $sessionId + "\B")
        $bAfter2 = Get-TreeFingerprint $bDir
        if (-not (Compare-Fingerprints -Before $bBeforeLines -After $bAfter2)) { [void]$Ctx.Failures.Add('isolation: B changed by run2') }
    }
}

function Get-P37HelperExe {
    param([string]$RepoRoot)
    $rel = 'target\p37-helper\debug\rw-acceptance-helper.exe'
    $exe = Join-Path $RepoRoot $rel
    if (-not (Test-Path -LiteralPath $exe)) {
        $manifest = Join-Path $RepoRoot 'tools\acceptance\svc-helper\Cargo.toml'
        $targetDir = Join-Path $RepoRoot 'target\p37-helper'
        & cargo build --manifest-path $manifest --target-dir $targetDir | Out-Null
    }
    return $exe
}

function Invoke-P37HelperExe {
    param([string]$HelperExe, [string[]]$ArgList, [string]$OutFile = '')
    $oldOut = $null
    try { $oldOut = [Console]::OutputEncoding; [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false) } catch { $oldOut = $null }
    $out = & $HelperExe @ArgList 2>&1
    $code = $LASTEXITCODE
    if ($null -ne $oldOut) { try { [Console]::OutputEncoding = $oldOut } catch { } }
    $text = ($out | Out-String).TrimEnd("`r", "`n")
    if ($OutFile) { Write-Utf8Text -Path $OutFile -Text ("exit=" + $code + "`n" + $text + "`n") }
    return [pscustomobject]@{ Exit = $code; Text = $text }
}

function Read-SharedUf8Safe {
    param([string]$Path)
    return (Read-SharedUtf8 $Path)
}

# ---- P4: annotations (hover + drag selection), persistence, crash recovery, stale relocation ----

function Invoke-P37P4 {
    param($Ctx)
    $s = $script:P37Strings.p4
    $a = $script:P37Strings.assert
    $logFile = Join-Path $Ctx.DataDir 'logs\workbench.log'
    $helperExe = Get-P37HelperExe -RepoRoot $Ctx.RepoRoot
    $args = "--data-dir `"$($Ctx.DataDir)`" `"$($Ctx.RepoDir)`""
    $mainEdited = Get-P37MainVariant -Replacements @{
        3 = '    let total = compute(20);'
        4 = '    println!("total is {}", total);'
        8 = '    n * 3'
        16 = '    println!("cleanup done");'
    }
    $planPath = Join-Path $Ctx.Dir 'edit-plan-a.json'
    New-P37WritePlan -Path $planPath -Files @(@{ path = 'src/main.rs'; content = $mainEdited })
    $editDone = Join-Path $Ctx.Dir 'edit-a-done.txt'
    $helper = Start-P37Helper -AcceptDir $Ctx.AcceptDir -ScriptName 'edit-dir-after-log.ps1' -ArgList @(
        '-LogFile', "`"$logFile`"", '-Marker', "`"version directory opened: path=([^\r\n]+)`"",
        '-PlanFile', "`"$planPath`"", '-DoneFile', "`"$editDone`"", '-TimeoutSeconds', '45'
    )

    # Run 1: new session, version A, external edit of A dir, ingest -> A2.
    $steps1 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0701,0.0612', 'wait:700',
        "postchar:$($s.title)", 'wait:300', 'postkey:enter', 'wait:5000',
        'click:0.6680,0.06007', 'wait:700', "postchar:$($s.desc_a)", 'wait:300', 'postkey:enter', 'wait:2600',
        'shot:01-version-a-created',
        'click:0.9082,0.06007', 'wait:2600', 'shot:02-a-dir-opened',
        'click:0.9625,0.06007', 'wait:3500', 'shot:03-ingested-a2'
    )
    $r1 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps1 -RunName 'run1' -Arguments $args
    $null = $helper.WaitForExit(5000)
    if (-not $helper.HasExited) { Stop-Process -Id $helper.Id -Force -Confirm:$false }
    $log1 = Read-SharedUtf8 $logFile
    $sessionId = ''
    $m = [regex]::Match($log1, 'session created: id=([0-9a-f-]+)')
    if (-not $m.Success) { [void]$Ctx.Failures.Add('run1: session created log missing') } else { $sessionId = $m.Groups[1].Value }
    if (-not (Test-Path -LiteralPath $editDone)) { [void]$Ctx.Failures.Add('run1: edit helper did not run') }
    elseif ((Read-SharedUtf8 $editDone) -notmatch 'done=1') { [void]$Ctx.Failures.Add('run1: edit helper failed: ' + (Read-SharedUtf8 $editDone)) }
    else { [void]$Ctx.Notes.Add('run1: external edit applied to version A directory; ingested as A2') }
    foreach ($p in @('version created: .* label=A ', 'version created: .* label=A2 ', 'versions reloaded: .* count=2', 'ingesting version directory: version=A', 'session compare loaded: .* changed=1')) {
        if ($log1 -notmatch $p) { [void]$Ctx.Failures.Add("run1: log pattern missing: $p") }
    }
    $a2Dir = if ($sessionId) { Join-Path $Ctx.DataDir ("versions\" + $sessionId + "\A2") } else { '' }
    if ($a2Dir) {
        $actual = Read-SharedUtf8 (Join-Path $a2Dir 'src\main.rs')
        if ($actual -ne $mainEdited) { [void]$Ctx.Failures.Add('run1: A2 materialized main.rs differs from external edit plan') }
    }

    # Run 2: reopen, annotate via hover (line 8) and drag selection (lines 3-4), then force-kill during wait.
    $killDone = Join-Path $Ctx.Dir 'kill-done.txt'
    $killer = Start-P37Helper -AcceptDir $Ctx.AcceptDir -ScriptName 'kill-after-log.ps1' -ArgList @(
        '-LogFile', "`"$logFile`"", '-Marker', "`"annotation created: id=`"", '-MinCount', '2',
        '-DataDir', "`"$($Ctx.DataDir)`"", '-DoneFile', "`"$killDone`"", '-TimeoutSeconds', '60', '-DelayMs', '6500'
    )
    $steps2 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0658,0.0934', 'wait:3200',
        'shot:04-reopened-for-annotations',
        'click:0.0944,0.2592', 'wait:1800',
        'move:0.5718,0.36819', 'wait:700', 'shot:05-hover-line8',
        'click:0.4850,0.36819', 'wait:1400', 'shot:06-composer1',
        'click:0.8377,0.6296', 'wait:500', "postchar:$($s.body_hover)", 'wait:500', 'shot:07-composer1-typed',
        'click:0.9693,0.5862', 'wait:2500', 'shot:08-annotation1-created',
        'drag:0.5718,0.24583,0.5718,0.27030', 'wait:700', 'shot:09-drag-selection',
        'click:0.4850,0.27030', 'wait:1400',
        'wheel:0.85,0.65,-30', 'wait:900', 'shot:10-composer2-scrolled',
        'click:0.8377,0.918', 'wait:500', "postchar:$($s.body_drag)", 'wait:500', 'shot:11-composer2-typed',
        'click:0.9685,0.8821', 'wait:2500', 'shot:12-annotation2-created',
        'wait:7000'
    )
    $r2 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps2 -RunName 'run2' -Arguments $args
    $null = $killer.WaitForExit(9000)
    if (-not $killer.HasExited) { Stop-Process -Id $killer.Id -Force -Confirm:$false; [void]$Ctx.Failures.Add('run2: killer helper did not finish') }
    $log2 = Read-SharedUtf8 $logFile
    $log2Only = if ($log1.Length -le $log2.Length) { $log2.Substring($log1.Length) } else { $log2 }
    $ids = @()
    foreach ($mm in [regex]::Matches($log2Only, 'annotation created: id=([0-9a-f-]+) kind=([a-z]+) location=([^\r\n]+)')) {
        $ids += [pscustomobject]@{ Id = $mm.Groups[1].Value; Kind = $mm.Groups[2].Value; Location = $mm.Groups[3].Value.Trim() }
    }
    if ($ids.Count -ne 2) { [void]$Ctx.Failures.Add("run2: expected 2 annotation created logs, got $($ids.Count)") }
    $idLine8 = ''
    $idSel = ''
    foreach ($item in $ids) {
        if ($item.Kind -eq 'line' -and $item.Location -eq 'src/main.rs:8') { $idLine8 = $item.Id }
        if ($item.Kind -eq 'selection' -and $item.Location -eq 'src/main.rs:3-4') { $idSel = $item.Id }
    }
    if (-not $idLine8) { [void]$Ctx.Failures.Add('run2: line annotation on src/main.rs:8 not created'); }
    if (-not $idSel) { [void]$Ctx.Failures.Add('run2: selection annotation on src/main.rs:3-4 not created'); }
    if ($log2Only -notmatch 'annotation composer opened: file=src/main\.rs side=Version lines=3-4 [^\r\n]*has_selection=true') {
        [void]$Ctx.Failures.Add('run2: drag selection composer did not carry selected text (has_selection=true missing)')
    }
    if ($log2Only -notmatch 'diff selection changed: Some\(\("right", 3, 4\)\)') {
        [void]$Ctx.Failures.Add('run2: drag selection over right rows 3..4 not logged')
    }
    if ($log2Only -notmatch 'annotation created: id=[0-9a-f-]+ kind=selection location=src/main\.rs:3-4') {
        [void]$Ctx.Failures.Add('run2: selection annotation creation not logged')
    }
    if (-not (Test-Path -LiteralPath $killDone)) { [void]$Ctx.Failures.Add('run2: kill helper did not write done file') }
    else {
        $killText = Read-SharedUtf8 $killDone
        if ($killText -notmatch 'killed=[1-9]') { [void]$Ctx.Failures.Add("run2: force-kill did not kill the app: $killText") }
        else { [void]$Ctx.Notes.Add('run2: app process force-killed with Stop-Process after both annotations were created: ' + ($killText -replace "`r?`n", '; ')) }
    }
    if ($r2.Log) {
        if (-not $r2.Log.exited_on_its_own) { [void]$Ctx.Failures.Add('run2: driver had to stop the process itself (expected external kill)') }
        else { [void]$Ctx.Notes.Add('run2: driver observed external process termination (exit_code=' + $r2.Log.exit_code + ')') }
    }
    $infoKill = Invoke-P37HelperExe -HelperExe $helperExe -ArgList @('info', $Ctx.DataDir, $sessionId) -OutFile (Join-Path $Ctx.Dir 'info-after-kill.txt')
    if ($infoKill.Exit -ne 0) { [void]$Ctx.Failures.Add('helper info after kill failed: ' + $infoKill.Text) }
    else {
        if ($infoKill.Text -notmatch 'annotations=2') { [void]$Ctx.Failures.Add('after kill: expected 2 persisted annotations') }
        if ($infoKill.Text -notmatch 'versions=2') { [void]$Ctx.Failures.Add('after kill: expected 2 versions') }
        if ($infoKill.Text.IndexOf($s.body_hover) -lt 0) { [void]$Ctx.Failures.Add('after kill: hover annotation body not persisted') }
        if ($infoKill.Text.IndexOf($s.body_drag) -lt 0) { [void]$Ctx.Failures.Add('after kill: selection annotation body not persisted') }
        if ($infoKill.Text -notmatch 'kind=line location=\(src/main\.rs:8-8 side=Version[^\)]*\) stale=false') { [void]$Ctx.Failures.Add('after kill: line annotation anchor missing or unexpectedly stale') }
        if ($infoKill.Text -notmatch 'kind=selection location=\(src/main\.rs:3-4 side=Version[^\)]*\) stale=false') { [void]$Ctx.Failures.Add('after kill: selection annotation anchor missing or unexpectedly stale') }
    }

    # Run 3: restart after the abrupt kill and verify UI still shows both annotations + gutter markers.
    $steps3 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0658,0.0934', 'wait:3200',
        'shot:13-restarted-after-kill',
        'wheel:0.85,0.65,-12', 'wait:900', 'shot:14-restarted-detail'
    )
    $r3 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps3 -RunName 'run3' -Arguments $args
    $log3 = Read-SharedUtf8 $logFile
    $log3Only = if ($log2.Length -le $log3.Length) { $log3.Substring($log2.Length) } else { $log3 }
    if ($log3Only -notmatch 'session opened: id=' + [regex]::Escape($sessionId) + ' [^\r\n]*versions=2') { [void]$Ctx.Failures.Add('run3: session did not reopen with 2 versions after abrupt kill') }
    if ($log3Only -notmatch 'review snapshot loaded: [^\r\n]* annotations=2 ') { [void]$Ctx.Failures.Add('run3: review snapshot did not load 2 annotations after restart') }
    else { [void]$Ctx.Notes.Add('run3: after abrupt kill + restart the session reopened with 2 versions and 2 annotations') }

    # External rewrite of the anchored line in the A2 materialized dir, then ingest as A3 -> relocation.
    $rewritten = Get-P37MainVariant -Replacements @{
        3 = '    let total = compute(20);'
        4 = '    println!("total is {}", total);'
        8 = '    n * 9'
        16 = '    println!("cleanup done");'
    }
    if ($a2Dir) { Write-Utf8Text -Path (Join-Path $a2Dir 'src\main.rs') -Text $rewritten }
    $steps4 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0658,0.0934', 'wait:3200',
        'shot:15-before-new-round',
        'click:0.9625,0.06007', 'wait:4500', 'shot:16-stale-relocation',
        'click:0.8377,0.4928', 'wait:900', 'shot:17-stale-detail'
    )
    $r4 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps4 -RunName 'run4' -Arguments $args
    $log4 = Read-SharedUtf8 $logFile
    $log4Only = if ($log3.Length -le $log4.Length) { $log4.Substring($log3.Length) } else { $log4 }
    if ($log4Only -notmatch 'version created: [^\r\n]* label=A3 ') { [void]$Ctx.Failures.Add('run4: A3 round not created by ingest') }
    if ($log4Only -notmatch 'annotation relocation started: [^\r\n]* from=A2 to=A3') { [void]$Ctx.Failures.Add('run4: relocation A2->A3 not started') }
    if ($log4Only -notmatch 'annotation relocation completed: [^\r\n]* from=A2 to=A3 exact=1 moved=0 ambiguous=0 stale=1') {
        $relLine = [regex]::Match($log4Only, 'annotation relocation completed: [^\r\n]+').Value
        [void]$Ctx.Failures.Add("run4: unexpected relocation summary [$relLine]")
    }
    if ($idLine8 -and $log4Only -notmatch ('annotation relocation outcome: id=' + [regex]::Escape($idLine8) + ' relocation=Stale')) {
        $actualOut = [regex]::Match($log4Only, ('annotation relocation outcome: id=' + [regex]::Escape($idLine8) + ' [^\r\n]+')).Value
        [void]$Ctx.Failures.Add("run4: rewritten anchor not Stale [$actualOut]")
    }
    if ($idSel -and $log4Only -notmatch ('annotation relocation outcome: id=' + [regex]::Escape($idSel) + ' relocation=Exact')) {
        $actualOut = [regex]::Match($log4Only, ('annotation relocation outcome: id=' + [regex]::Escape($idSel) + ' [^\r\n]+')).Value
        [void]$Ctx.Failures.Add("run4: unchanged anchor not Exact [$actualOut]")
    }
    $infoRel = Invoke-P37HelperExe -HelperExe $helperExe -ArgList @('info', $Ctx.DataDir, $sessionId) -OutFile (Join-Path $Ctx.Dir 'info-after-relocation.txt')
    if ($infoRel.Exit -ne 0) { [void]$Ctx.Failures.Add('helper info after relocation failed: ' + $infoRel.Text) }
    else {
        if ($infoRel.Text -notmatch 'versions=3') { [void]$Ctx.Failures.Add('after relocation: expected 3 versions') }
        if ($infoRel.Text -notmatch 'kind=line location=\(src/main\.rs:8-8 side=Version[^\)]*\) stale=true') { [void]$Ctx.Failures.Add('after relocation: line annotation not marked stale in DB') }
        if ($infoRel.Text -notmatch 'kind=selection location=\(src/main\.rs:3-4 side=Version[^\)]*\) stale=false') { [void]$Ctx.Failures.Add('after relocation: unchanged selection annotation unexpectedly stale') }
    }
    $Ctx.Extra['session_id'] = $sessionId
    $Ctx.Extra['annotation_line8_id'] = $idLine8
    $Ctx.Extra['annotation_selection_id'] = $idSel
}

# ---- P5: AI technical assessment (four verdicts), decisions, relation conflict ----

function Invoke-P37P5 {
    param($Ctx)
    $s = $script:P37Strings.p5
    $a = $script:P37Strings.assert
    $logFile = Join-Path $Ctx.DataDir 'logs\workbench.log'
    $helperExe = Get-P37HelperExe -RepoRoot $Ctx.RepoRoot
    $args = "--data-dir `"$($Ctx.DataDir)`" `"$($Ctx.RepoDir)`""
    $mainEdited = Get-P37MainVariant -Replacements @{
        3 = '    let total = compute(20);'
        4 = '    println!("total is {}", total);'
        8 = '    n * 3'
        12 = '    2'
        15 = 'fn cleanup_log() {'
        16 = '    println!("cleanup done");'
    }
    $planPath = Join-Path $Ctx.Dir 'edit-plan-a.json'
    New-P37WritePlan -Path $planPath -Files @(@{ path = 'src/main.rs'; content = $mainEdited })
    $editDone = Join-Path $Ctx.Dir 'edit-a-done.txt'
    $helper = Start-P37Helper -AcceptDir $Ctx.AcceptDir -ScriptName 'edit-dir-after-log.ps1' -ArgList @(
        '-LogFile', "`"$logFile`"", '-Marker', "`"version directory opened: path=([^\r\n]+)`"",
        '-PlanFile', "`"$planPath`"", '-DoneFile', "`"$editDone`"", '-TimeoutSeconds', '45'
    )

    # Run 1: setup session + A + external edit + ingest -> A2.
    $steps1 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0701,0.0612', 'wait:700',
        "postchar:$($s.title)", 'wait:300', 'postkey:enter', 'wait:5000',
        'click:0.6680,0.06007', 'wait:700', "postchar:$($s.desc_a)", 'wait:300', 'postkey:enter', 'wait:2600',
        'click:0.9082,0.06007', 'wait:2600', 'shot:01-a-dir-opened',
        'click:0.9625,0.06007', 'wait:3500', 'shot:02-ingested-a2'
    )
    $r1 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps1 -RunName 'run1' -Arguments $args
    $null = $helper.WaitForExit(5000)
    if (-not $helper.HasExited) { Stop-Process -Id $helper.Id -Force -Confirm:$false }
    $log1 = Read-SharedUtf8 $logFile
    $sessionId = ''
    $m = [regex]::Match($log1, 'session created: id=([0-9a-f-]+)')
    if (-not $m.Success) { [void]$Ctx.Failures.Add('run1: session created log missing') } else { $sessionId = $m.Groups[1].Value }
    if (-not (Test-Path -LiteralPath $editDone) -or (Read-SharedUtf8 $editDone) -notmatch 'done=1') { [void]$Ctx.Failures.Add('run1: external edit helper failed') }
    $a2Dir = if ($sessionId) { Join-Path $Ctx.DataDir ("versions\" + $sessionId + "\A2") } else { '' }
    if ($a2Dir) {
        $actual = Read-SharedUtf8 (Join-Path $a2Dir 'src\main.rs')
        if ($actual -ne $mainEdited) { [void]$Ctx.Failures.Add('run1: A2 materialized main.rs differs from edit plan') }
    }
    if ($log1 -notmatch 'version created: .* label=A2 ') { [void]$Ctx.Failures.Add('run1: A2 not created') }

    # Run 2: annotate six times via hover and drag selection (Chinese bodies).
    $steps2 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0658,0.0934', 'wait:3200',
        'shot:03-reopened',
        'click:0.0944,0.2592', 'wait:1800', 'shot:04-main-diff',
        # 1: hover line 3
        'move:0.5718,0.24583', 'wait:500', 'shot:05-hover-line3', 'click:0.4850,0.24583', 'wait:1400', 'shot:06-composer-acc',
        'click:0.8377,0.6296', 'wait:400', "postchar:$($s.body_acc)", 'wait:400', 'shot:07-typed-acc',
        'click:0.9693,0.5862', 'wait:2600', 'shot:08-created-acc',
        # 2: hover line 4 (composer below fold)
        'move:0.5718,0.27030', 'wait:400', 'click:0.4850,0.27030', 'wait:1400',
        'wheel:0.85,0.65,-40', 'wait:1000', 'click:0.8377,0.918', 'wait:400', "postchar:$($s.body_part)", 'wait:400',
        'click:0.9685,0.8821', 'wait:2600', 'shot:09-created-part',
        # 3: hover line 8
        'move:0.5718,0.36819', 'wait:400', 'click:0.4850,0.36819', 'wait:1400',
        'wheel:0.85,0.65,-40', 'wait:1000', 'click:0.8377,0.918', 'wait:400', "postchar:$($s.body_rej)", 'wait:400',
        'click:0.9685,0.8821', 'wait:2600', 'shot:10-created-rej',
        # 4: hover line 12
        'move:0.5718,0.46607', 'wait:400', 'click:0.4850,0.46607', 'wait:1400',
        'wheel:0.85,0.65,-40', 'wait:1000', 'click:0.8377,0.918', 'wait:400', "postchar:$($s.body_need)", 'wait:400',
        'click:0.9685,0.8821', 'wait:2600', 'shot:11-created-need',
        # 5: hover line 16
        'move:0.5718,0.56396', 'wait:400', 'click:0.4850,0.56396', 'wait:1400',
        'wheel:0.85,0.65,-40', 'wait:1000', 'click:0.8377,0.918', 'wait:400', "postchar:$($s.body_conf1)", 'wait:400',
        'click:0.9685,0.8821', 'wait:2600', 'shot:12-created-conf1',
        # 6: drag selection row 16 -> row 15 then hover bar on row 15
        'drag:0.5718,0.56396,0.5718,0.53949', 'wait:500', 'move:0.5718,0.53949', 'wait:700', 'shot:13-drag-conflict-selection',
        'click:0.4850,0.53949', 'wait:1400', 'wheel:0.85,0.65,-40', 'wait:1000', 'shot:14-composer-conf2',
        'click:0.8377,0.918', 'wait:400', "postchar:$($s.body_conf2)", 'wait:400', 'shot:15-typed-conf2',
        'click:0.9685,0.8821', 'wait:2600', 'shot:16-created-conf2'
    )
    $r2 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps2 -RunName 'run2' -Arguments $args
    $log2 = Read-SharedUtf8 $logFile
    $log2Only = if ($log1.Length -le $log2.Length) { $log2.Substring($log1.Length) } else { $log2 }
    $created = @()
    foreach ($mm in [regex]::Matches($log2Only, 'annotation created: id=([0-9a-f-]+) kind=([a-z]+) location=([^\r\n]+)')) {
        $created += [pscustomobject]@{ Id = $mm.Groups[1].Value; Kind = $mm.Groups[2].Value; Location = $mm.Groups[3].Value.Trim() }
    }
    if ($created.Count -ne 6) { [void]$Ctx.Failures.Add("run2: expected 6 annotation created logs, got $($created.Count)") }
    $idAcc = ''; $idPart = ''; $idRej = ''; $idNeed = ''; $idConf1 = ''; $idConf2 = ''
    foreach ($item in $created) {
        switch ($item.Location) {
            'src/main.rs:3' { $idAcc = $item.Id }
            'src/main.rs:4' { $idPart = $item.Id }
            'src/main.rs:8' { $idRej = $item.Id }
            'src/main.rs:12' { $idNeed = $item.Id }
            'src/main.rs:16' { $idConf1 = $item.Id }
            'src/main.rs:15-16' { $idConf2 = $item.Id; if ($item.Kind -ne 'selection') { [void]$Ctx.Failures.Add('run2: 15-16 annotation not selection kind') } }
        }
    }
    foreach ($pair in @(@('acc', $idAcc), @('part', $idPart), @('rej', $idRej), @('need', $idNeed), @('conf1', $idConf1), @('conf2', $idConf2))) {
        if (-not $pair[1]) { [void]$Ctx.Failures.Add("run2: annotation for $($pair[0]) missing (created=$($created.Count))") }
    }
    if ($log2Only -notmatch 'annotation composer opened: file=src/main\.rs side=Version lines=15-16 [^\r\n]*has_selection=true') {
        [void]$Ctx.Failures.Add('run2: conflict selection composer missing has_selection=true')
    }
    if ($log2Only -notmatch 'diff selection changed: Some\(\("right", 16, 15\)\)') {
        [void]$Ctx.Failures.Add('run2: reverse drag selection 16->15 not logged')
    }
    $infoAnno = Invoke-P37HelperExe -HelperExe $helperExe -ArgList @('info', $Ctx.DataDir, $sessionId) -OutFile (Join-Path $Ctx.Dir 'info-after-annotations.txt')
    if ($infoAnno.Exit -ne 0) { [void]$Ctx.Failures.Add('helper info after annotations failed') }
    else {
        if ($infoAnno.Text -notmatch 'annotations=6') { [void]$Ctx.Failures.Add('after annotations: expected 6 annotations') }
        foreach ($body in @($s.body_acc, $s.body_part, $s.body_rej, $s.body_need, $s.body_conf1, $s.body_conf2)) {
            if ($infoAnno.Text.IndexOf($body) -lt 0) { [void]$Ctx.Failures.Add("after annotations: body not persisted: $body") }
        }
        if ($infoAnno.Text -notmatch 'relations=1') { [void]$Ctx.Failures.Add('after annotations: expected exactly 1 detected relation (conflict)') }
        if ($infoAnno.Text -notmatch 'relation: kind=conflict ') { [void]$Ctx.Failures.Add('after annotations: relation is not conflict') }
    }

    # Import the four verdict assessment documents through the service entry point.
    $tplDir = Join-Path $Ctx.AcceptDir 'assessment-templates'
    $imports = @(
        @{ Name = 'accepted'; Id = $idAcc; File = 'import-assessment-accepted.txt' },
        @{ Name = 'partially_accepted'; Id = $idPart; File = 'import-assessment-partial.txt' },
        @{ Name = 'rejected'; Id = $idRej; File = 'import-assessment-rejected.txt' },
        @{ Name = 'need_clarification'; Id = $idNeed; File = 'import-assessment-need.txt' }
    )
    foreach ($imp in $imports) {
        if (-not $imp.Id) { continue }
        $tplText = [System.IO.File]::ReadAllText((Join-Path $tplDir ($imp.Name + '.json')), [System.Text.Encoding]::UTF8)
        $docPath = Join-Path $Ctx.Dir ('assessment-' + $imp.Name + '.json')
        Write-Utf8Text -Path $docPath -Text ($tplText.Replace('__COMMENT_ID__', $imp.Id))
        $res = Invoke-P37HelperExe -HelperExe $helperExe -ArgList @('import-assessment', $Ctx.DataDir, $sessionId, $imp.Id, $docPath) -OutFile (Join-Path $Ctx.Dir $imp.File)
        if ($res.Exit -ne 0) { [void]$Ctx.Failures.Add("assessment import $($imp.Name) failed: $($res.Text)") }
        elseif ($res.Text -notmatch '(?m)^valid=true' -or $res.Text -notmatch '(?m)^errors=0') {
            [void]$Ctx.Failures.Add("assessment $($imp.Name) not valid: $($res.Text)")
        } else { [void]$Ctx.Notes.Add("assessment $($imp.Name) imported via rw-service: valid=true errors=0 warnings=$(if ($res.Text -match '(?m)^warnings=(\d+)') { $Matches[1] } else { '?' })") }
    }
    $infoAssess = Invoke-P37HelperExe -HelperExe $helperExe -ArgList @('info', $Ctx.DataDir, $sessionId) -OutFile (Join-Path $Ctx.Dir 'info-after-assessments.txt')
    if ($infoAssess.Exit -ne 0) { [void]$Ctx.Failures.Add('helper info after assessments failed') }
    else {
        foreach ($v in @('verdict=Accepted ', 'verdict=PartiallyAccepted ', 'verdict=Rejected ', 'verdict=NeedClarification ')) {
            if ($infoAssess.Text.IndexOf($v) -lt 0) { [void]$Ctx.Failures.Add("after assessments: verdict not stored: $v") }
        }
        if ($infoAssess.Text -notmatch 'relations=1') { [void]$Ctx.Failures.Add('after assessments: expected 1 relation') }
        if ($infoAssess.Text -notmatch 'relation: kind=conflict ') { [void]$Ctx.Failures.Add('after assessments: relation not conflict') }
    }

    # Run 3: reopen and inspect accepted verdict; record agree decision.
    $steps3 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0658,0.0934', 'wait:3400',
        'shot:17-assessments-loaded',
        'click:0.7806,0.3610', 'wait:700', 'wheel:0.85,0.65,-7', 'wait:900', 'shot:18-verdict-accepted',
        'click:0.7262,0.7353', 'wait:1800', 'shot:19-decision-agreed'
    )
    $r3 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps3 -RunName 'run3' -Arguments $args
    $log3 = Read-SharedUtf8 $logFile
    $log3Only = if ($log2.Length -le $log3.Length) { $log3.Substring($log2.Length) } else { $log3 }
    if ($log3Only -notmatch 'review snapshot loaded: [^\r\n]* annotations=6 relations=1') {
        [void]$Ctx.Failures.Add('run3: review snapshot did not load 6 annotations + 1 relation')
    }
    if ($idAcc) {
        if ($log3Only -notmatch ('record decision requested: id=' + [regex]::Escape($idAcc) + ' decision=agree_with_ai')) { [void]$Ctx.Failures.Add('run3: agree decision not requested for accepted annotation') }
        if ($log3Only -notmatch ('decision recorded: id=' + [regex]::Escape($idAcc) + ' [^\r\n]* status=Decided')) { [void]$Ctx.Failures.Add('run3: agree decision not recorded as Decided') }
    }

    # Run 4: partial verdict screenshot; rejected verdict screenshot; Override with instruction + risks.
    $steps4 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0658,0.0934', 'wait:3400',
        'click:0.7806,0.4477', 'wait:700', 'wheel:0.85,0.65,-6', 'wait:900', 'shot:20-verdict-partial',
        'wheel:0.85,0.65,40', 'wait:700',
        'click:0.7806,0.5345', 'wait:700', 'wheel:0.85,0.65,-7', 'wait:900', 'shot:21-verdict-rejected',
        'wheel:0.85,0.65,-3', 'wait:800',
        'click:0.7877,0.5873', 'wait:900', 'shot:22-override-form',
        'click:0.8449,0.6796', 'wait:500', "postchar:$($s.override_instruction)", 'wait:600',
        'click:0.7806,0.7430', 'wait:300', 'click:0.7806,0.7642', 'wait:500', 'shot:23-override-filled',
        'click:0.9464,0.7887', 'wait:1800', 'shot:24-override-recorded'
    )
    $r4 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps4 -RunName 'run4' -Arguments $args
    $log4 = Read-SharedUtf8 $logFile
    $log4Only = if ($log3.Length -le $log4.Length) { $log4.Substring($log3.Length) } else { $log4 }
    if ($idRej) {
        if ($log4Only -notmatch ('record decision requested: id=' + [regex]::Escape($idRej) + ' decision=override')) { [void]$Ctx.Failures.Add('run4: override decision not requested for rejected annotation') }
        if ($log4Only -notmatch ('decision recorded: id=' + [regex]::Escape($idRej) + ' [^\r\n]* status=Decided')) { [void]$Ctx.Failures.Add('run4: override decision not recorded') }
    }

    # Run 5: need_clarification verdict screenshot; request reassessment with a question.
    $steps5 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0658,0.0934', 'wait:3400',
        'click:0.7806,0.6212', 'wait:700', 'wheel:0.85,0.65,-8', 'wait:900', 'shot:25-verdict-need',
        'click:0.8556,0.6029', 'wait:900', 'shot:26-reassess-form',
        'click:0.8449,0.6997', 'wait:500', "postchar:$($s.reassess_question)", 'wait:600', 'shot:27-reassess-filled',
        'click:0.9664,0.7464', 'wait:1800', 'shot:28-reassess-recorded'
    )
    $r5 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps5 -RunName 'run5' -Arguments $args
    $log5 = Read-SharedUtf8 $logFile
    $log5Only = if ($log4.Length -le $log5.Length) { $log5.Substring($log4.Length) } else { $log5 }
    if ($idNeed) {
        if ($log5Only -notmatch ('record decision requested: id=' + [regex]::Escape($idNeed) + ' decision=request_reassessment')) { [void]$Ctx.Failures.Add('run5: reassessment decision not requested') }
        if ($log5Only -notmatch ('decision recorded: id=' + [regex]::Escape($idNeed) + ' [^\r\n]* status=Assessing')) { [void]$Ctx.Failures.Add('run5: reassessment decision not recorded as Assessing') }
    }

    # Run 6: relation conflict card for the two opposing annotations.
    $steps6 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0658,0.0934', 'wait:3400',
        'click:0.7806,0.7080', 'wait:700', 'wheel:0.85,0.65,-10', 'wait:900', 'shot:29-relation-conflict'
    )
    $r6 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps6 -RunName 'run6' -Arguments $args
    $log6 = Read-SharedUtf8 $logFile
    $log6Only = if ($log5.Length -le $log6.Length) { $log6.Substring($log5.Length) } else { $log6 }
    if ($log6Only -notmatch 'review snapshot loaded: [^\r\n]* annotations=6 relations=1') { [void]$Ctx.Failures.Add('run6: conflict relation not loaded') }

    # Run 7: attempt the native file picker for "导入 AI 评估" and probe its window state.
    $probeOut = Join-Path $Ctx.Dir 'dialog-probe.txt'
    $probe = Start-P37Helper -AcceptDir $Ctx.AcceptDir -ScriptName 'dialog-probe.ps1' -ArgList @(
        '-LogFile', "`"$logFile`"", '-Marker', "`"assessment import dialog opened`"",
        '-DataDir', "`"$($Ctx.DataDir)`"", '-OutFile', "`"$probeOut`"", '-TimeoutSeconds', '30'
    )
    $steps7 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0658,0.0934', 'wait:3400',
        'click:0.7409,0.1624', 'wait:1400', 'shot:30-import-picker-blocked', 'wait:5000'
    )
    $r7 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps7 -RunName 'run7' -Arguments $args
    $null = $probe.WaitForExit(6000)
    if (-not $probe.HasExited) { Stop-Process -Id $probe.Id -Force -Confirm:$false; [void]$Ctx.Failures.Add('run7: dialog probe did not finish') }
    $log7 = Read-SharedUtf8 $logFile
    $log7Only = if ($log6.Length -le $log7.Length) { $log7.Substring($log6.Length) } else { $log7 }
    if ($log7Only -notmatch 'assessment import dialog opened') { [void]$Ctx.Failures.Add('run7: assessment import dialog not requested from UI') }
    if (Test-Path -LiteralPath $probeOut) {
        $probeText = Read-SharedUtf8 $probeOut
        if ($probeText -match 'probe_error=') { [void]$Ctx.Failures.Add("run7: dialog probe error: $probeText") }
        elseif ($probeText -notmatch 'title=AI Code Review Workbench visible=True enabled=False') {
            [void]$Ctx.Failures.Add('run7: expected main window disabled while native picker is modal; probe=' + ($probeText -replace "`r?`n", '; '))
        } elseif ($probeText -match 'class=#32770' -or $probeText -match 'title=[^\r\n]*评估[^\r\n]*visible=True') {
            [void]$Ctx.Failures.Add('run7: unexpected picker window found: ' + ($probeText -replace "`r?`n", '; '))
        } else {
            [void]$Ctx.Notes.Add('run7: native "导入 AI 评估" picker blocks the UI (main window disabled) but no picker window is displayed on the locked desktop; see dialog-probe.txt')
        }
    } else { [void]$Ctx.Failures.Add('run7: dialog probe output missing') }
    $ctlOut = Join-Path $Ctx.Dir 'native-dialog-control.txt'
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $Ctx.AcceptDir 'native-dialog-control.ps1') -OutFile $ctlOut | Out-Null
    if (Test-Path -LiteralPath $ctlOut) {
        $ctlText = Read-SharedUtf8 $ctlOut
        if ($ctlText -match 'RW-DLG-CONTROL-OWNER[^\r\n]*enabled=False' -and $ctlText -notmatch 'RW-DLG-CONTROL-PICK') {
            [void]$Ctx.Notes.Add('native dialog control: independent WinForms OpenFileDialog produces the same locked-desktop behavior (owner disabled, no dialog window) -> environment limitation')
            $Ctx.EnvLimited = $true
        } else {
            [void]$Ctx.Notes.Add('native dialog control unexpected: ' + ($ctlText -replace "`r?`n", '; '))
        }
    }
    $Ctx.Extra['assessment_import_ui'] = 'blocked by locked-desktop native picker; imports executed via rw-service helper (same API as UI job)'
    $Ctx.Extra['picker_attempt_screenshot'] = '30-import-picker-blocked.png'

    $infoFinal = Invoke-P37HelperExe -HelperExe $helperExe -ArgList @('info', $Ctx.DataDir, $sessionId) -OutFile (Join-Path $Ctx.Dir 'info-final.txt')
    if ($infoFinal.Exit -ne 0) { [void]$Ctx.Failures.Add('helper info final failed') }
    else {
        if ($infoFinal.Text -notmatch 'relations=1') { [void]$Ctx.Failures.Add('final: expected 1 relation') }
        if ($infoFinal.Text -notmatch 'relation: kind=conflict ') { [void]$Ctx.Failures.Add('final: relation not conflict') }
        if ($infoFinal.Text -notmatch 'terms=\["[^"]+"\]') { [void]$Ctx.Failures.Add('final: conflict terms missing') }
        if ($infoFinal.Text.IndexOf('kind: AgreeWithAi') -lt 0) { [void]$Ctx.Failures.Add('final: AgreeWithAi decision not persisted') }
        if ($infoFinal.Text.IndexOf('kind: Override') -lt 0) { [void]$Ctx.Failures.Add('final: Override decision not persisted') }
        if ($infoFinal.Text.IndexOf($s.override_instruction) -lt 0) { [void]$Ctx.Failures.Add('final: Override instruction not persisted') }
        if ($infoFinal.Text.IndexOf('kind: RequestReassessment') -lt 0) { [void]$Ctx.Failures.Add('final: RequestReassessment decision not persisted') }
        if ($infoFinal.Text.IndexOf($s.reassess_question) -lt 0) { [void]$Ctx.Failures.Add('final: reassessment question not persisted') }
        $statusMap = @(@('acc', $idAcc, 'Decided'), @('part', $idPart, 'Assessed'), @('rej', $idRej, 'Decided'), @('need', $idNeed, 'Assessing'))
        foreach ($entry in $statusMap) {
            $pat = 'annotation: id=' + [regex]::Escape([string]$entry[1]) + ' [^\r\n]*status=(\w+)'
            $sm = [regex]::Match($infoFinal.Text, $pat)
            if (-not $sm.Success) { [void]$Ctx.Failures.Add("final: annotation $($entry[0]) missing") }
            elseif ($sm.Groups[1].Value -ne $entry[2]) { [void]$Ctx.Failures.Add("final: annotation $($entry[0]) status=$($sm.Groups[1].Value) expected $($entry[2])") }
        }
        if ($infoFinal.Text -match 'implementation=(Implemented|Verified|Resolved)') { [void]$Ctx.Failures.Add('final: an annotation implementation status changed unexpectedly') }
    }
    $Ctx.Extra['session_id'] = $sessionId
    $Ctx.Extra['annotations'] = [ordered]@{ acc = $idAcc; part = $idPart; rej = $idRej; need = $idNeed; conf1 = $idConf1; conf2 = $idConf2 }
}

# ---- P6: Agent modification loop (export package, copy prompt, agent simulation, import, duplicate) ----

function Invoke-P37P6 {
    param($Ctx)
    $s = $script:P37Strings.p6
    $a = $script:P37Strings.assert
    $logFile = Join-Path $Ctx.DataDir 'logs\workbench.log'
    $helperExe = Get-P37HelperExe -RepoRoot $Ctx.RepoRoot
    $args = "--data-dir `"$($Ctx.DataDir)`" `"$($Ctx.RepoDir)`""
    $mainEdited = Get-P37MainVariant -Replacements @{ 3 = '    let total = compute(20);'; 8 = '    n * 3' }
    $planPath = Join-Path $Ctx.Dir 'edit-plan-a.json'
    New-P37WritePlan -Path $planPath -Files @(@{ path = 'src/main.rs'; content = $mainEdited })
    $editDone = Join-Path $Ctx.Dir 'edit-a-done.txt'
    $helper = Start-P37Helper -AcceptDir $Ctx.AcceptDir -ScriptName 'edit-dir-after-log.ps1' -ArgList @(
        '-LogFile', "`"$logFile`"", '-Marker', "`"version directory opened: path=([^\r\n]+)`"",
        '-PlanFile', "`"$planPath`"", '-DoneFile', "`"$editDone`"", '-TimeoutSeconds', '45'
    )

    # Run 1: setup session + A2 (A dir externally edited, then ingested).
    $steps1 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0701,0.0612', 'wait:700',
        "postchar:$($s.title)", 'wait:300', 'postkey:enter', 'wait:5000',
        'click:0.6680,0.06007', 'wait:700', "postchar:$($s.desc_a)", 'wait:300', 'postkey:enter', 'wait:2600',
        'click:0.9082,0.06007', 'wait:2600', 'shot:01-a-dir-opened',
        'click:0.9625,0.06007', 'wait:3500', 'shot:02-ingested-a2'
    )
    $r1 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps1 -RunName 'run1' -Arguments $args
    $null = $helper.WaitForExit(5000)
    if (-not $helper.HasExited) { Stop-Process -Id $helper.Id -Force -Confirm:$false }
    $log1 = Read-SharedUtf8 $logFile
    $sessionId = ''
    $m = [regex]::Match($log1, 'session created: id=([0-9a-f-]+)')
    if (-not $m.Success) { [void]$Ctx.Failures.Add('run1: session created log missing') } else { $sessionId = $m.Groups[1].Value }
    if (-not (Test-Path -LiteralPath $editDone) -or (Read-SharedUtf8 $editDone) -notmatch 'done=1') { [void]$Ctx.Failures.Add('run1: external edit helper failed') }
    $a3Dir = if ($sessionId) { Join-Path $Ctx.DataDir ("versions\" + $sessionId + "\A3") } else { '' }
    if ($log1 -notmatch 'version created: .* label=A2 ') { [void]$Ctx.Failures.Add('run1: A2 not created') }

    # Run 2: annotate line 3 and line 8 on A2 via hover + composer.
    $steps2 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0658,0.0934', 'wait:3200',
        'click:0.0944,0.2592', 'wait:1800',
        'move:0.5718,0.24583', 'wait:500', 'click:0.4850,0.24583', 'wait:1400',
        'click:0.8377,0.6296', 'wait:400', "postchar:$($s.body_a)", 'wait:400', 'click:0.9693,0.5862', 'wait:2600', 'shot:03-created-a',
        'move:0.5718,0.36819', 'wait:400', 'click:0.4850,0.36819', 'wait:1400',
        'wheel:0.85,0.65,-40', 'wait:1000', 'click:0.8377,0.918', 'wait:400', "postchar:$($s.body_b)", 'wait:400',
        'click:0.9685,0.8821', 'wait:2600', 'shot:04-created-b'
    )
    $r2 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps2 -RunName 'run2' -Arguments $args
    $log2 = Read-SharedUtf8 $logFile
    $log2Only = if ($log1.Length -le $log2.Length) { $log2.Substring($log1.Length) } else { $log2 }
    $created = @()
    foreach ($mm in [regex]::Matches($log2Only, 'annotation created: id=([0-9a-f-]+) kind=([a-z]+) location=([^\r\n]+)')) {
        $created += [pscustomobject]@{ Id = $mm.Groups[1].Value; Location = $mm.Groups[3].Value.Trim() }
    }
    $idA = ''; $idB = ''
    foreach ($item in $created) {
        if ($item.Location -eq 'src/main.rs:3') { $idA = $item.Id }
        if ($item.Location -eq 'src/main.rs:8') { $idB = $item.Id }
    }
    if ($created.Count -ne 2 -or -not $idA -or -not $idB) { [void]$Ctx.Failures.Add("run2: expected two annotations on lines 3 and 8; created=$($created.Count) idA=$idA idB=$idB") }

    # Import an accepted assessment for line 3 and a rejected one for line 8.
    $tplDir = Join-Path $Ctx.AcceptDir 'assessment-templates'
    $imports = @(
        @{ Name = 'accepted'; Id = $idA; File = 'import-assessment-accepted.txt' },
        @{ Name = 'rejected'; Id = $idB; File = 'import-assessment-rejected.txt' }
    )
    foreach ($imp in $imports) {
        if (-not $imp.Id) { continue }
        $tplText = [System.IO.File]::ReadAllText((Join-Path $tplDir ($imp.Name + '.json')), [System.Text.Encoding]::UTF8)
        $docPath = Join-Path $Ctx.Dir ('assessment-' + $imp.Name + '.json')
        Write-Utf8Text -Path $docPath -Text ($tplText.Replace('__COMMENT_ID__', $imp.Id))
        $res = Invoke-P37HelperExe -HelperExe $helperExe -ArgList @('import-assessment', $Ctx.DataDir, $sessionId, $imp.Id, $docPath) -OutFile (Join-Path $Ctx.Dir $imp.File)
        if ($res.Exit -ne 0 -or $res.Text -notmatch '(?m)^valid=true' -or $res.Text -notmatch '(?m)^errors=0') {
            [void]$Ctx.Failures.Add("assessment import $($imp.Name) failed: $($res.Text)")
        }
    }

    # Run 3: agree with the accepted AI assessment on line 3.
    $steps3 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0658,0.0934', 'wait:3400',
        'click:0.7806,0.3610', 'wait:700', 'wheel:0.85,0.65,-3', 'wait:900', 'shot:05-verdict-a',
        'click:0.7262,0.7353', 'wait:1800', 'shot:06-decided-a'
    )
    $r3 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps3 -RunName 'run3' -Arguments $args
    $log3 = Read-SharedUtf8 $logFile
    $log3Only = if ($log2.Length -le $log3.Length) { $log3.Substring($log2.Length) } else { $log3 }
    if ($log3Only -notmatch 'review snapshot loaded: [^\r\n]* annotations=2 ') { [void]$Ctx.Failures.Add('run3: expected 2 annotations loaded') }
    if ($idA) {
        if ($log3Only -notmatch ('record decision requested: id=' + [regex]::Escape($idA) + ' decision=agree_with_ai')) { [void]$Ctx.Failures.Add('run3: agree decision not requested for line3 accepted annotation') }
        if ($log3Only -notmatch ('decision recorded: id=' + [regex]::Escape($idA) + ' [^\r\n]* status=Decided')) { [void]$Ctx.Failures.Add('run3: agree decision not recorded for line3') }
    }

    # Run 4: accept the AI rejection on line 8 (produces a skip task in the plan).
    $steps4 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0658,0.0934', 'wait:3400',
        'click:0.7806,0.4483', 'wait:700', 'wheel:0.85,0.65,-3', 'wait:900', 'shot:07-verdict-b',
        'click:0.7262,0.7442', 'wait:1800', 'shot:08-decided-b'
    )
    $r4 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps4 -RunName 'run4' -Arguments $args
    $log4 = Read-SharedUtf8 $logFile
    $log4Only = if ($log3.Length -le $log4.Length) { $log4.Substring($log3.Length) } else { $log4 }
    if ($idB) {
        if ($log4Only -notmatch ('record decision requested: id=' + [regex]::Escape($idB) + ' decision=agree_with_ai')) { [void]$Ctx.Failures.Add('run4: agree decision not requested for line8 rejected annotation') }
        if ($log4Only -notmatch ('decision recorded: id=' + [regex]::Escape($idB) + ' [^\r\n]* status=Decided')) { [void]$Ctx.Failures.Add('run4: agree decision not recorded for line8') }
    }
    $infoDec = Invoke-P37HelperExe -HelperExe $helperExe -ArgList @('info', $Ctx.DataDir, $sessionId) -OutFile (Join-Path $Ctx.Dir 'info-after-decisions.txt')
    if ($infoDec.Exit -ne 0) { [void]$Ctx.Failures.Add('helper info after decisions failed') }
    else {
        if ($infoDec.Text.IndexOf('kind: AgreeWithAi') -lt 0) { [void]$Ctx.Failures.Add('after decisions: AgreeWithAi not persisted') }
        $agreeCount = ([regex]::Matches($infoDec.Text, 'kind: AgreeWithAi')).Count
        if ($agreeCount -ne 2) { [void]$Ctx.Failures.Add("after decisions: expected 2 AgreeWithAi decisions, got $agreeCount") }
        if ($infoDec.Text -notmatch 'status=Decided[^\r\n]*body="[^"]*"') { [void]$Ctx.Failures.Add('after decisions: annotations not in Decided status') }
    }

    # Run 5: export the modification Review package through the export dialog.
    $steps5 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0658,0.0934', 'wait:3400',
        'click:0.08435,0.09232', 'wait:1600', 'shot:09-export-config',
        'postkey:enter', 'wait:4500', 'shot:10-export-confirm',
        'postkey:enter', 'wait:4800', 'shot:11-export-done', 'wait:800',
        'click:0.2244,0.8343', 'wait:800', 'shot:12-prompt-copied',
        'click:0.7913,0.8343', 'wait:1200', 'shot:13-export-closed'
    )
    $r5 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps5 -RunName 'run5' -Arguments $args
    $log5 = Read-SharedUtf8 $logFile
    $log5Only = if ($log4.Length -le $log5.Length) { $log5.Substring($log4.Length) } else { $log5 }
    $pkgId = ''; $pkgDir = ''; $promptLines = 0
    $dm = [regex]::Match($log5Only, 'export package done: [^\r\n]*package_id=([^\s]+) directory=(.+?) prompt_lines=(\d+)')
    if (-not $dm.Success) { [void]$Ctx.Failures.Add('run5: export package done log missing: ' + (($log5Only -split "`n" | Select-String 'export' | Select-Object -Last 3) -join ' / ')) }
    else { $pkgId = $dm.Groups[1].Value; $pkgDir = $dm.Groups[2].Value.Trim(); $promptLines = [int]$dm.Groups[3].Value }
    if ($log5Only -notmatch 'export dialog opened') { [void]$Ctx.Failures.Add('run5: export dialog did not open') }
    if ($log5Only -notmatch 'export placeholder created: [^\r\n]* label=A3') { [void]$Ctx.Failures.Add('run5: placeholder A3 not created') }
    if ($log5Only -notmatch 'export plan built: [^\r\n]* tasks=2') { [void]$Ctx.Failures.Add('run5: modification plan did not have 2 tasks') }
    if ($pkgDir) {
        if (-not (Test-Path -LiteralPath $pkgDir -PathType Container)) { [void]$Ctx.Failures.Add("run5: package directory missing: $pkgDir") }
        else {
            foreach ($f in @('manifest.json', 'annotations.json', 'plan.json', 'prompt.md', 'review.md', 'context')) {
                if (-not (Test-Path -LiteralPath (Join-Path $pkgDir $f))) { [void]$Ctx.Failures.Add("run5: package file missing: $f") }
            }
            $promptPath = Join-Path $pkgDir 'prompt.md'
            if (Test-Path -LiteralPath $promptPath) {
                $promptText = [System.IO.File]::ReadAllText($promptPath, [System.Text.Encoding]::UTF8)
                if ($promptText.Length -eq 0) { [void]$Ctx.Failures.Add('run5: prompt.md is empty') }
                $missingChecks = @()
                foreach ($needle in @($s.prompt_checks)) {
                    if ($promptText.IndexOf([string]$needle) -lt 0) { $missingChecks += $needle }
                }
                if ($missingChecks.Count -gt 0) { [void]$Ctx.Failures.Add('run5: prompt.md missing spec 9.2 constraints: ' + ($missingChecks -join ' | ')) }
                else { [void]$Ctx.Notes.Add('run5: prompt.md contains all 16 spec 9.2 prompt/constraint fragments checked (' + $promptLines + ' lines)') }
            }
            $manifest = $null
            try { $manifest = [System.IO.File]::ReadAllText((Join-Path $pkgDir 'manifest.json'), [System.Text.Encoding]::UTF8) | ConvertFrom-Json } catch { [void]$Ctx.Failures.Add('run5: manifest.json unreadable: ' + $_.Exception.Message) }
            if ($manifest) {
                if ($manifest.schema -ne 'rw.review-package/v1') { [void]$Ctx.Failures.Add('run5: manifest schema unexpected: ' + $manifest.schema) }
                if ($manifest.package_id -ne $pkgId) { [void]$Ctx.Failures.Add('run5: manifest package_id mismatch') }
                if ($manifest.kind -ne 'modification') { [void]$Ctx.Failures.Add('run5: manifest kind not modification') }
                if ($manifest.session.id -ne $sessionId) { [void]$Ctx.Failures.Add('run5: manifest session id mismatch') }
                $Ctx.Extra['package_id'] = $pkgId
                $Ctx.Extra['package_dir'] = $pkgDir
                $Ctx.Extra['manifest_source_version'] = [string]$manifest.source_version.id
                $Ctx.Extra['manifest_target_version'] = [string]$manifest.target_version.id
                $Ctx.Extra['manifest_target_label'] = [string]$manifest.target_version.label
                $Ctx.Extra['manifest_working_directory'] = [string]$manifest.target_version.working_directory
                if ($manifest.target_version.label -ne 'A3') { [void]$Ctx.Failures.Add('run5: target version label is not A3: ' + $manifest.target_version.label) }
                $wd = [string]$manifest.target_version.working_directory
                if (-not (Test-Path -LiteralPath $wd -PathType Container)) { [void]$Ctx.Failures.Add("run5: target working_directory missing: $wd") }
                if ($manifest.constraints.only_target_version_modifiable -ne $true -or $manifest.constraints.forbid_original_modification -ne $true -or $manifest.constraints.forbid_resolved_or_approval -ne $true -or $manifest.constraints.forbid_fabricated_tests -ne $true) {
                    [void]$Ctx.Failures.Add('run5: manifest constraints flags not all true')
                }
            }
            $planObj = $null
            try { $planObj = [System.IO.File]::ReadAllText((Join-Path $pkgDir 'plan.json'), [System.Text.Encoding]::UTF8) | ConvertFrom-Json } catch { [void]$Ctx.Failures.Add('run5: plan.json unreadable') }
            if ($planObj) {
                if (@($planObj.tasks).Count -ne 2) { [void]$Ctx.Failures.Add("run5: plan.json tasks=$(@($planObj.tasks).Count) expected 2") }
                if (-not $planObj.approved_by) { [void]$Ctx.Failures.Add('run5: plan.json not confirmed (approved_by missing)') }
                $actions = @($planObj.tasks | ForEach-Object { [string]$_.action.action })
                if (-not ($actions -contains 'modify') -or -not ($actions -contains 'skip')) { [void]$Ctx.Failures.Add('run5: plan tasks do not include modify+skip: ' + ($actions -join ',')) }
            }
        }
    }
    $clipPath = Join-Path $Ctx.Dir 'clipboard.txt'
    $clip = $null
    try {
        $clip = Get-Clipboard -Raw -ErrorAction Stop
        Write-Utf8Text -Path $clipPath -Text ([string]$clip)
    } catch {
        Write-Utf8Text -Path $clipPath -Text ("ERROR: " + $_.Exception.Message + "`n")
    }
    if ($null -ne $clip -and $pkgDir) {
        $promptForCompare = [System.IO.File]::ReadAllText((Join-Path $pkgDir 'prompt.md'), [System.Text.Encoding]::UTF8)
        if (([string]$clip) -ne $promptForCompare) { [void]$Ctx.Failures.Add('run5: clipboard text differs from prompt.md') }
        else { [void]$Ctx.Notes.Add('run5: 复制 Prompt copied prompt.md byte-for-byte to the clipboard (' + $promptForCompare.Length + ' chars)') }
    } else {
        $clipErr = Read-SharedUtf8 $clipPath
        if ($log5Only -match 'export prompt copied: package_id=' + [regex]::Escape($pkgId)) {
            if ($log5Only -match 'Failed to open clipboard' -or $clipErr -match 'ERROR') {
                $Ctx.EnvLimited = $true
                [void]$Ctx.Notes.Add('run5: 复制 Prompt click handled and logged (export prompt copied), but clipboard content is unreadable on the locked desktop (OpenClipboard denied; see clipboard.txt) -> manual item')
            } else {
                [void]$Ctx.Failures.Add('run5: export prompt copied not logged or clipboard unavailable without clipboard error')
            }
        } else {
            [void]$Ctx.Failures.Add('run5: 复制 Prompt did not log export prompt copied')
        }
    }
    if ($log5Only -notmatch 'export prompt copied: package_id=' + [regex]::Escape($pkgId)) { [void]$Ctx.Failures.Add('run5: export prompt copied log missing') }

    # ---- Simulate the external agent: edit target A3 working dir and write AgentResult JSON ----
    if ($manifest) {
        $targetWd = [string]$manifest.target_version.working_directory
        $agentMain = Get-P37MainVariant -Replacements @{ 3 = '    let total = compute(20);'; 8 = '    n * 4' }
        Write-Utf8Text -Path (Join-Path $targetWd 'src\main.rs') -Text $agentMain
        $resultsDir = Join-Path $pkgDir 'results'
        New-Item -ItemType Directory -Force -Path $resultsDir | Out-Null
        $resultObj = [ordered]@{
            schema = 'rw.agent-result/v1'
            package_id = [string]$manifest.package_id
            session_id = [string]$manifest.session.id
            source_version = [string]$manifest.source_version.id
            new_version = [string]$manifest.target_version.id
            agent = [ordered]@{ name = 'p6-sim-agent'; run_id = 'run-1' }
            changes = @(
                [ordered]@{ annotation_id = $idA; status = 'modified'; description = $s.change_a; files = @('src/main.rs') },
                [ordered]@{ annotation_id = $idB; status = 'skipped'; description = $s.change_b }
            )
            modified_files = @('src/main.rs')
            deleted_files = @()
            tests = @(
                [ordered]@{ command = 'cargo test --quiet'; exit_code = 0; output_summary = $s.test_summary_ok; status = 'passed' },
                [ordered]@{ command = 'cargo test -- --ignored'; output_summary = $s.test_summary_not_run }
            )
            unresolved_items = @([ordered]@{ annotation_id = $idB; reason = $s.change_b })
            notes = $s.agent_notes
        }
        $resultPath = Join-Path $resultsDir 'agent-result.json'
        Write-Utf8Text -Path $resultPath -Text ($resultObj | ConvertTo-Json -Depth 8)
        $Ctx.Extra['agent_result_path'] = $resultPath
        [void]$Ctx.Notes.Add('simulated external agent edited A3 working dir src/main.rs (line 8 n * 4) and wrote results/agent-result.json (1 passed test + 1 not-executed test, changes modified+skipped)')
        # Copy the exported package (including the agent result) into the evidence dir.
        $pkgCopy = Join-Path $Ctx.Dir 'package'
        New-Item -ItemType Directory -Force -Path $pkgCopy | Out-Null
        Copy-Item -Path (Join-Path $pkgDir '*') -Destination $pkgCopy -Recurse -Force
        $Ctx.Extra['package_evidence_dir'] = $pkgCopy
    }

    # Run 6: attempt the native picker for 导入 Agent 结果 and probe it.
    $probeOut = Join-Path $Ctx.Dir 'dialog-probe.txt'
    $probe = Start-P37Helper -AcceptDir $Ctx.AcceptDir -ScriptName 'dialog-probe.ps1' -ArgList @(
        '-LogFile', "`"$logFile`"", '-Marker', "`"agent result import dialog opened`"",
        '-DataDir', "`"$($Ctx.DataDir)`"", '-OutFile', "`"$probeOut`"", '-TimeoutSeconds', '30'
    )
    $steps6 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0658,0.0934', 'wait:3400',
        'click:0.1565,0.09232', 'wait:1400', 'shot:14-import-picker-blocked', 'wait:5000'
    )
    $r6 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps6 -RunName 'run6' -Arguments $args
    $null = $probe.WaitForExit(6000)
    if (-not $probe.HasExited) { Stop-Process -Id $probe.Id -Force -Confirm:$false; [void]$Ctx.Failures.Add('run6: dialog probe did not finish') }
    $log6 = Read-SharedUtf8 $logFile
    $log6Only = if ($log5.Length -le $log6.Length) { $log6.Substring($log5.Length) } else { $log6 }
    if ($log6Only -notmatch 'agent result import dialog opened') { [void]$Ctx.Failures.Add('run6: agent result import dialog not requested from UI') }
    if (Test-Path -LiteralPath $probeOut) {
        $probeText = Read-SharedUtf8 $probeOut
        if ($probeText -match 'probe_error=') { [void]$Ctx.Failures.Add("run6: dialog probe error: $probeText") }
        elseif ($probeText -notmatch 'title=AI Code Review Workbench visible=True enabled=False') {
            [void]$Ctx.Failures.Add('run6: expected main window disabled while native picker is modal; probe=' + ($probeText -replace "`r?`n", '; '))
        } elseif ($probeText -match 'class=#32770') {
            [void]$Ctx.Failures.Add('run6: unexpected #32770 picker window found')
        } else {
            [void]$Ctx.Notes.Add('run6: native "导入 Agent 结果" picker blocks the UI (main window disabled) with no picker window on the locked desktop; see dialog-probe.txt')
        }
    } else { [void]$Ctx.Failures.Add('run6: dialog probe output missing') }
    $ctlOut = Join-Path $Ctx.Dir 'native-dialog-control.txt'
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $Ctx.AcceptDir 'native-dialog-control.ps1') -OutFile $ctlOut | Out-Null
    if (Test-Path -LiteralPath $ctlOut) {
        $ctlText = Read-SharedUtf8 $ctlOut
        if ($ctlText -match 'RW-DLG-CONTROL-OWNER[^\r\n]*enabled=False' -and $ctlText -notmatch 'RW-DLG-CONTROL-PICK') {
            [void]$Ctx.Notes.Add('native dialog control: independent WinForms OpenFileDialog shows the same locked-desktop behavior (owner disabled, no dialog window) -> environment limitation')
            $Ctx.EnvLimited = $true
        }
    }
    $Ctx.Extra['agent_import_ui'] = 'blocked by locked-desktop native picker; import executed via rw-service helper (same API as UI job); UI summary dialog not reachable'
    $Ctx.Extra['picker_attempt_screenshot'] = '14-import-picker-blocked.png'

    # Run 7 (service entry point): import the Agent Result, then import the same file again (idempotency).
    if ($resultPath) {
        $imp1 = Invoke-P37HelperExe -HelperExe $helperExe -ArgList @('import-result', $Ctx.DataDir, $sessionId, $resultPath) -OutFile (Join-Path $Ctx.Dir 'import-result-1.txt')
        if ($imp1.Exit -ne 0) { [void]$Ctx.Failures.Add('import-result #1 failed: ' + $imp1.Text) }
        else {
            if ($imp1.Text -notmatch '(?m)^duplicate=false') { [void]$Ctx.Failures.Add('import #1: duplicate flag should be false') }
            if ($imp1.Text -notmatch '(?m)^version=A3') { [void]$Ctx.Failures.Add('import #1: did not update version A3: ' + (($imp1.Text -split "`n" | Select-Object -First 8) -join ' / ')) }
            if ($imp1.Text -notmatch '(?m)^plan_tests=2') { [void]$Ctx.Failures.Add('import #1: expected 2 test records (1 executed + 1 not executed)') }
            if ($imp1.Text -notmatch 'test: [^\r\n]*executed=false flagged=true') { [void]$Ctx.Failures.Add('import #1: not-executed test not flagged (executed=false flagged=true missing)') }
            if ($imp1.Text -notmatch 'not_executed') { [void]$Ctx.Failures.Add('import #1: warning missing not_executed marker') }
            if ($imp1.Text -notmatch ('implementation_update: annotation=' + [regex]::Escape($idA) + ' [^\r\n]*status=Some\(Implemented')) { [void]$Ctx.Failures.Add('import #1: annotation A implementation not advanced to Implemented') }
            if ($imp1.Text -notmatch ('implementation_update: annotation=' + [regex]::Escape($idB) + ' [^\r\n]*status=None')) { [void]$Ctx.Failures.Add('import #1: skipped annotation B should not set implementation status') }
            if ($imp1.Text -notmatch 'new_version: label=A3') { [void]$Ctx.Failures.Add('import #1: new_version label not A3') }
            [void]$Ctx.Notes.Add('import #1 (service entry point): version A3 updated, 2 test records (1 flagged not_executed), implementation update for line3, skipped for line8')
        }
        $infoImp = Invoke-P37HelperExe -HelperExe $helperExe -ArgList @('info', $Ctx.DataDir, $sessionId) -OutFile (Join-Path $Ctx.Dir 'info-after-import.txt')
        if ($infoImp.Exit -ne 0) { [void]$Ctx.Failures.Add('helper info after import failed') }
        else {
            if ($infoImp.Text -notmatch 'versions=3') { [void]$Ctx.Failures.Add('after import: expected 3 versions') }
            if ($infoImp.Text.IndexOf($s.agent_notes) -lt 0) { [void]$Ctx.Failures.Add('after import: A3 description not updated from agent notes') }
            if ($infoImp.Text -notmatch 'implementation=Implemented') { [void]$Ctx.Failures.Add('after import: implementation status not Implemented') }
            if ($infoImp.Text -match 'implementation=(Resolved|Verified)') { [void]$Ctx.Failures.Add('after import: implementation status advanced beyond Implemented') }
            if ($infoImp.Text -notmatch 'approval: state=Draft') { [void]$Ctx.Failures.Add('after import: approval changed by agent import (must remain Draft)') }
            if ($infoImp.Text.IndexOf('kind: AgreeWithAi') -lt 0) { [void]$Ctx.Failures.Add('after import: human decisions were altered') }
            $a3m = [regex]::Match($infoImp.Text, 'version: label=A3 id=([0-9a-f-]+) status=(\w+) description="[^"]*" snapshot_ref=([0-9a-f]+)')
            if ($a3m.Success) { $Ctx.Extra['a3_snapshot_after_import'] = $a3m.Groups[3].Value; $Ctx.Extra['a3_status_after_import'] = $a3m.Groups[2].Value }
        }
        $imp2 = Invoke-P37HelperExe -HelperExe $helperExe -ArgList @('import-result', $Ctx.DataDir, $sessionId, $resultPath) -OutFile (Join-Path $Ctx.Dir 'import-result-2.txt')
        if ($imp2.Exit -ne 0) { [void]$Ctx.Failures.Add('import-result #2 failed: ' + $imp2.Text) }
        else {
            if ($imp2.Text -notmatch '(?m)^duplicate=true') { [void]$Ctx.Failures.Add('import #2: duplicate import not detected (duplicate=true missing)') }
            if ($imp2.Text -notmatch '(?m)^warning: ') { [void]$Ctx.Failures.Add('import #2: duplicate warning line missing') }
            if ($imp2.Text -notmatch '(?m)^version=A3') { [void]$Ctx.Failures.Add('import #2: duplicate outcome should still report version A3') }
            if ($imp2.Text -match '(?m)^plan_') { [void]$Ctx.Failures.Add('import #2: duplicate import unexpectedly produced an ImportPlan') }
        }
        $infoDup = Invoke-P37HelperExe -HelperExe $helperExe -ArgList @('info', $Ctx.DataDir, $sessionId) -OutFile (Join-Path $Ctx.Dir 'info-after-duplicate.txt')
        if ($infoDup.Exit -eq 0) {
            if ($infoDup.Text -notmatch 'versions=3') { [void]$Ctx.Failures.Add('after duplicate import: version count changed') }
            $a3d = [regex]::Match($infoDup.Text, 'version: label=A3 id=([0-9a-f-]+) status=(\w+) description="[^"]*" snapshot_ref=([0-9a-f]+)')
            if ($a3d.Success -and $Ctx.Extra['a3_snapshot_after_import'] -and $a3d.Groups[3].Value -ne $Ctx.Extra['a3_snapshot_after_import']) {
                [void]$Ctx.Failures.Add('after duplicate import: A3 snapshot changed')
            }
            $reps1 = @{}
            foreach ($rm in [regex]::Matches($infoImp.Text, 'annotation: id=([0-9a-f-]+)[\s\S]*?replies=(\d+)')) { $reps1[$rm.Groups[1].Value] = $rm.Groups[2].Value }
            foreach ($rm in [regex]::Matches($infoDup.Text, 'annotation: id=([0-9a-f-]+)[\s\S]*?replies=(\d+)')) {
                $aid = $rm.Groups[1].Value
                if ($reps1.ContainsKey($aid) -and $reps1[$aid] -ne $rm.Groups[2].Value) { [void]$Ctx.Failures.Add("after duplicate import: replies changed for $aid") }
            }
            [void]$Ctx.Notes.Add('import #2 (same file): duplicate=true, no new version/snapshot/replies (idempotent)')
        }
    }

    # Run 8: reopen the UI after the agent import and verify the updated round is visible.
    $steps8 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0658,0.0934', 'wait:3600',
        'shot:15-after-agent-import'
    )
    $r8 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps8 -RunName 'run8' -Arguments $args
    $log8 = Read-SharedUtf8 $logFile
    $log8Only = if ($log6.Length -le $log8.Length) { $log8.Substring($log6.Length) } else { $log8 }
    if ($log8Only -notmatch 'session opened: [^\r\n]* versions=3') { [void]$Ctx.Failures.Add('run8: session did not reopen with 3 versions after agent import') }
    if ($log8Only -notmatch 'diff loaded: path=src/main\.rs left=Original right=[^\r\n]*A3 status=Modified binary=false stats="\+0 -0 ~2 . 1 Hunk"') {
        $dl8 = [regex]::Match($log8Only, 'diff loaded: [^\r\n]+').Value
        [void]$Ctx.Failures.Add("run8: diff for imported A3 unexpected [$dl8]")
    }
    if ($log8Only -notmatch 'review snapshot loaded: [^\r\n]* annotations=2') { [void]$Ctx.Failures.Add('run8: expected 2 annotations after agent import') }
    $Ctx.Extra['session_id'] = $sessionId
    $Ctx.Extra['idA'] = $idA
    $Ctx.Extra['idB'] = $idB
}

# ---- P7: Apply (gates, entire version, files, accepted hunks, undo, external modification) ----

function Invoke-P37P7 {
    param($Ctx)
    $s = $script:P37Strings.p7
    $a = $script:P37Strings.assert
    $logFile = Join-Path $Ctx.DataDir 'logs\workbench.log'
    $helperExe = Get-P37HelperExe -RepoRoot $Ctx.RepoRoot
    $args = "--data-dir `"$($Ctx.DataDir)`" `"$($Ctx.RepoDir)`""
    $origMain = $script:P37MainOriginal + "`n"
    $a2Main = Get-P37MainVariant -Replacements @{ 3 = '    let total = compute(20);'; 16 = '    println!("cleanup done");' }
    $addedContent = "added by acceptance`n"

    # Record original working tree + .git fingerprints.
    $gitBefore = Get-TreeFingerprint (Join-Path $Ctx.RepoDir '.git')
    $workBefore = @($origMain)
    $planPath = Join-Path $Ctx.Dir 'edit-plan-a.json'
    New-P37WritePlan -Path $planPath -Files @(
        @{ path = 'src/main.rs'; content = $a2Main },
        @{ path = 'src/added.txt'; content = $addedContent }
    )
    $editDone = Join-Path $Ctx.Dir 'edit-a-done.txt'
    $helper = Start-P37Helper -AcceptDir $Ctx.AcceptDir -ScriptName 'edit-dir-after-log.ps1' -ArgList @(
        '-LogFile', "`"$logFile`"", '-Marker', "`"version directory opened: path=([^\r\n]+)`"",
        '-PlanFile', "`"$planPath`"", '-DoneFile', "`"$editDone`"", '-TimeoutSeconds', '45'
    )

    # Run 1: setup A2, accept one hunk, preview blocked, advance approval steps -> approved.
    $steps1 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0701,0.0612', 'wait:700',
        "postchar:$($s.title)", 'wait:300', 'postkey:enter', 'wait:5000',
        'click:0.6680,0.06007', 'wait:700', "postchar:$($s.desc_a)", 'wait:300', 'postkey:enter', 'wait:2600',
        'click:0.9082,0.06007', 'wait:2600', 'shot:01-a-dir-opened',
        'click:0.9625,0.06007', 'wait:3500', 'shot:02-ingested-a2',
        'click:0.1226,0.1268', 'wait:1800', 'shot:03-original-a2',
        'click:0.0944,0.2870', 'wait:1800', 'shot:04-main-diff',
        'move:0.5718,0.24583', 'wait:700', 'shot:05-hover-line3',
        'click:0.5282,0.24583', 'wait:900', 'shot:06-hunk-accepted',
        'click:0.2541,0.09232', 'wait:3000', 'shot:07-apply-preview-blocked',
        'click:0.7584,0.7330', 'wait:700', 'shot:08-blocked-execute-attempt',
        'postkey:escape', 'wait:800', 'shot:08-dialog-closed',
        'click:0.7709,0.1958', 'wait:1000', 'shot:09-approval-1',
        'click:0.8027,0.1958', 'wait:1000', 'shot:10-approval-2',
        'click:0.7920,0.1958', 'wait:1000', 'shot:11-approval-3',
        'click:0.7877,0.1958', 'wait:1200', 'shot:12-approval-human-review',
        'wheel:0.85,0.65,-40', 'wait:1000', 'shot:13-approval-card',
        'click:0.7934,0.5373', 'wait:1800', 'shot:14-approved'
    )
    $r1 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps1 -RunName 'run1' -Arguments $args
    $null = $helper.WaitForExit(5000)
    if (-not $helper.HasExited) { Stop-Process -Id $helper.Id -Force -Confirm:$false }
    $log1 = Read-SharedUtf8 $logFile
    $sessionId = ''
    $m = [regex]::Match($log1, 'session created: id=([0-9a-f-]+)')
    if (-not $m.Success) { [void]$Ctx.Failures.Add('run1: session created log missing') } else { $sessionId = $m.Groups[1].Value }
    if (-not (Test-Path -LiteralPath $editDone) -or (Read-SharedUtf8 $editDone) -notmatch 'done=1') { [void]$Ctx.Failures.Add('run1: external edit helper failed') }
    if ($log1 -notmatch 'version created: .* label=A2 ') { [void]$Ctx.Failures.Add('run1: A2 not created') }
    if ($log1 -notmatch ('comparison preset clicked: label=' + [regex]::Escape($a.preset_orig_a2))) { [void]$Ctx.Failures.Add('run1: Original vs A2 preset click not logged') }
    if ($log1 -notmatch 'session file selected: path=src/main\.rs kind=Modified') { [void]$Ctx.Failures.Add('run1: src/main.rs not selected') }
    if ($log1 -notmatch ('hunk decision changed: id=[^ ]+ decision=' + [regex]::Escape($a.hunk_accepted))) { [void]$Ctx.Failures.Add('run1: hunk accept not logged') }
    if ($log1 -notmatch 'apply dialog opened: [^\r\n]* label=A2') { [void]$Ctx.Failures.Add('run1: apply dialog for A2 did not open') }
    if ($log1 -notmatch 'apply preview loaded: [^\r\n]* version=A2 files=2 blocking=0 approval_ready=false') { [void]$Ctx.Failures.Add('run1: blocked preview log unexpected') }
    if ($log1 -match 'apply execute started') { [void]$Ctx.Failures.Add('run1: apply executed while not approved') }
    if ($log1 -notmatch 'apply preview loaded: [^\r\n]* approval_ready=false') { [void]$Ctx.Failures.Add('run1: blocked preview log missing') }
    $approvalCount = ([regex]::Matches($log1, 'approval updated:')).Count
    if ($approvalCount -ne 5) { [void]$Ctx.Failures.Add("run1: expected 5 approval updates (4 steps + approve), got $approvalCount") }
    $infoApproved = Invoke-P37HelperExe -HelperExe $helperExe -ArgList @('info', $Ctx.DataDir, $sessionId) -OutFile (Join-Path $Ctx.Dir 'info-after-approval.txt')
    if ($infoApproved.Exit -ne 0) { [void]$Ctx.Failures.Add('helper info after approval failed') }
    else {
        if ($infoApproved.Text -notmatch 'approval: state=Approved') { [void]$Ctx.Failures.Add('after approval: approval state not Approved: ' + (($infoApproved.Text -split "`n" | Select-String 'approval') -join ' ')) }
        if ($infoApproved.Text -notmatch 'approved_version=Some\(') { [void]$Ctx.Failures.Add('after approval: approved_version missing') }
        if ($infoApproved.Text -notmatch 'apply_history=0') { [void]$Ctx.Failures.Add('after approval: apply history should be empty') }
    }
    $Ctx.Extra['session_id'] = $sessionId

    # Helper for worktree byte verification.
    $mainPath = Join-Path $Ctx.RepoDir 'src\main.rs'
    $addedPath = Join-Path $Ctx.RepoDir 'src\added.txt'
    $origMainHash = Get-P37Sha256String $origMain
    $a2MainHash = Get-P37Sha256String $a2Main
    $addedHash = Get-P37Sha256String $addedContent
    $partialMain = Get-P37MainVariant -Replacements @{ 3 = '    let total = compute(20);' }
    $partialHash = Get-P37Sha256String $partialMain
    $workState = New-Object System.Collections.ArrayList
    function Check-Worktree {
        param([string]$Stage, [string]$ExpectMain, [string]$ExpectAdded)
        $hm = Get-P37HashOrAbsent $mainPath
        $ha = Get-P37HashOrAbsent $addedPath
        [void]$workState.Add("$Stage main=$hm added=$ha")
        if ($hm -ne $ExpectMain) { [void]$Ctx.Failures.Add("${Stage}: src/main.rs hash $hm expected $ExpectMain") }
        if ($ha -ne $ExpectAdded) { [void]$Ctx.Failures.Add("${Stage}: src/added.txt hash $ha expected $ExpectAdded") }
    }

    # Run 2: approved preview -> apply entire version -> verify bytes equal A2.
    $steps2 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0658,0.0934', 'wait:3400',
        'click:0.2541,0.09232', 'wait:3000', 'shot:15-apply-preview-approved',
        'click:0.7584,0.7253', 'wait:3000', 'shot:16-apply-result-entire', 'wait:500'
    )
    $r2 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps2 -RunName 'run2' -Arguments $args
    $log2 = Read-SharedUtf8 $logFile
    $log2Only = if ($log1.Length -le $log2.Length) { $log2.Substring($log1.Length) } else { $log2 }
    if ($log2Only -notmatch 'apply preview loaded: [^\r\n]* version=A2 files=2 blocking=0 approval_ready=true') { [void]$Ctx.Failures.Add('run2: approved preview log unexpected') }
    if ($log2Only -notmatch 'apply executed: [^\r\n]* history_id=1 files=2') { [void]$Ctx.Failures.Add('run2: apply entire not executed as history_id=1 files=2') }
    Check-Worktree -Stage 'after-apply-entire' -ExpectMain $a2MainHash -ExpectAdded $addedHash
    [void]$Ctx.Notes.Add('run2: applied entire A2 (2 files); worktree bytes equal A2 (sha256 checked)')

    # Run 3: Apply history -> undo #1 -> verify Original bytes restored.
    $steps3 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0658,0.0934', 'wait:3400',
        'click:0.3127,0.09232', 'wait:2200', 'shot:17-history-after-entire',
        'click:0.7934,0.5083', 'wait:900', 'shot:18-history-confirm',
        'click:0.7498,0.5083', 'wait:2600', 'shot:19-history-undone', 'wait:400'
    )
    $r3 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps3 -RunName 'run3' -Arguments $args
    $log3 = Read-SharedUtf8 $logFile
    $log3Only = if ($log2.Length -le $log3.Length) { $log3.Substring($log2.Length) } else { $log3 }
    if ($log3Only -notmatch 'apply history loaded: [^\r\n]* records=1') { [void]$Ctx.Failures.Add('run3: history did not load 1 record') }
    if ($log3Only -notmatch 'apply undo started: [^\r\n]* history_id=1') { [void]$Ctx.Failures.Add('run3: undo #1 not started') }
    if ($log3Only -notmatch 'apply undone: [^\r\n]* history_id=1') { [void]$Ctx.Failures.Add('run3: undo #1 not completed') }
    Check-Worktree -Stage 'after-undo-entire' -ExpectMain $origMainHash -ExpectAdded 'ABSENT'
    [void]$Ctx.Notes.Add('run3: Apply 历史 -> 撤销 #1 restored Original bytes and removed src/added.txt')

    # Run 4: 选中文件 scope (src/added.txt only) applied for real.
    $steps4 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0658,0.0934', 'wait:3400',
        'click:0.01358,0.2592', 'wait:800', 'shot:20-file-checked',
        'click:0.2541,0.09232', 'wait:2800',
        'click:0.2814,0.4461', 'wait:2800', 'shot:21-apply-preview-files',
        'click:0.7584,0.7070', 'wait:2800', 'shot:22-apply-result-files', 'wait:400'
    )
    $r4 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps4 -RunName 'run4' -Arguments $args
    $log4 = Read-SharedUtf8 $logFile
    $log4Only = if ($log3.Length -le $log4.Length) { $log4.Substring($log3.Length) } else { $log4 }
    if ($log4Only -notmatch 'apply file selection toggled: path=src/added\.txt checked=True count=1') { [void]$Ctx.Failures.Add('run4: file checkbox click not logged') }
    if ($log4Only -notmatch ('apply scope changed: scope=' + [regex]::Escape($a.scope_files))) { [void]$Ctx.Failures.Add('run4: scope changed to files not logged') }
    if ($log4Only -notmatch 'apply preview loaded: [^\r\n]* version=A2 files=1 blocking=0 approval_ready=true') { [void]$Ctx.Failures.Add('run4: files-scope preview unexpected (expected files=1)') }
    if ($log4Only -notmatch 'apply executed: [^\r\n]* history_id=2 files=1') { [void]$Ctx.Failures.Add('run4: files-scope apply not executed as history_id=2 files=1') }
    Check-Worktree -Stage 'after-apply-files' -ExpectMain $origMainHash -ExpectAdded $addedHash
    [void]$Ctx.Notes.Add('run4: selected-file scope applied only src/added.txt (src/main.rs unchanged; sha256 checked)')

    # Run 5: undo the second apply (row #2 in history) and verify Original again.
    $steps5 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0658,0.0934', 'wait:3400',
        'click:0.3127,0.09232', 'wait:2400', 'shot:23-history-two-rows',
        'click:0.7934,0.5373', 'wait:900', 'shot:24-history-two-confirm',
        'click:0.7498,0.5373', 'wait:2600', 'shot:25-history-two-undone', 'wait:400'
    )
    $r5 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps5 -RunName 'run5' -Arguments $args
    $log5 = Read-SharedUtf8 $logFile
    $log5Only = if ($log4.Length -le $log5.Length) { $log5.Substring($log4.Length) } else { $log5 }
    if ($log5Only -notmatch 'apply history loaded: [^\r\n]* records=2') { [void]$Ctx.Failures.Add('run5: history did not load 2 records') }
    if ($log5Only -notmatch 'apply undone: [^\r\n]* history_id=2') { [void]$Ctx.Failures.Add('run5: undo #2 not completed') }
    Check-Worktree -Stage 'after-undo-files' -ExpectMain $origMainHash -ExpectAdded 'ABSENT'

    # Run 6: accept hunk 1 of src/main.rs in Original<->A2 and apply "已接受的 Hunk" scope for real.
    $steps6 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0658,0.0934', 'wait:3400',
        'click:0.0944,0.2870', 'wait:1800',
        'move:0.5718,0.24583', 'wait:700', 'click:0.5282,0.24583', 'wait:900', 'shot:26-hunk-accepted-again',
        'click:0.2541,0.09232', 'wait:2800',
        'click:0.3971,0.4461', 'wait:2800', 'shot:27-apply-preview-hunks',
        'click:0.7584,0.7070', 'wait:2800', 'shot:28-apply-result-hunks', 'wait:400'
    )
    $r6 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps6 -RunName 'run6' -Arguments $args
    $log6 = Read-SharedUtf8 $logFile
    $log6Only = if ($log5.Length -le $log6.Length) { $log6.Substring($log5.Length) } else { $log6 }
    if ($log6Only -notmatch ('hunk decision changed: id=[^ ]+ decision=' + [regex]::Escape($a.hunk_accepted))) { [void]$Ctx.Failures.Add('run6: hunk accept not logged') }
    if ($log6Only -notmatch ('apply scope changed: scope=' + [regex]::Escape($a.scope_hunks))) { [void]$Ctx.Failures.Add('run6: scope changed to accepted hunks not logged') }
    if ($log6Only -notmatch 'apply preview loaded: [^\r\n]* version=A2 files=1 blocking=0 approval_ready=true') { [void]$Ctx.Failures.Add('run6: hunks-scope preview unexpected (expected files=1)') }
    if ($log6Only -notmatch 'apply executed: [^\r\n]* history_id=3 files=1') { [void]$Ctx.Failures.Add('run6: hunks-scope apply not executed as history_id=3 files=1') }
    Check-Worktree -Stage 'after-apply-hunks' -ExpectMain $partialHash -ExpectAdded 'ABSENT'
    [void]$Ctx.Notes.Add('run6: accepted-hunk scope applied only hunk 1 (line 3 compute(20); line 16 kept Original cleanup; sha256 checked)')

    # Run 7: undo the third apply (row #3 in history) and verify Original bytes.
    $steps7 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0658,0.0934', 'wait:3400',
        'click:0.3127,0.09232', 'wait:2400', 'shot:29-history-three-rows',
        'click:0.7934,0.5662', 'wait:900', 'shot:30-history-three-confirm',
        'click:0.7498,0.5662', 'wait:2600', 'shot:31-history-three-undone', 'wait:400'
    )
    $r7 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps7 -RunName 'run7' -Arguments $args
    $log7 = Read-SharedUtf8 $logFile
    $log7Only = if ($log6.Length -le $log7.Length) { $log7.Substring($log6.Length) } else { $log7 }
    if ($log7Only -notmatch 'apply history loaded: [^\r\n]* records=3') { [void]$Ctx.Failures.Add('run7: history did not load 3 records') }
    if ($log7Only -notmatch 'apply undone: [^\r\n]* history_id=3') { [void]$Ctx.Failures.Add('run7: undo #3 not completed') }
    Check-Worktree -Stage 'after-undo-hunks' -ExpectMain $origMainHash -ExpectAdded 'ABSENT'
    [void]$Ctx.Notes.Add('run7: Apply 历史 -> 撤销 #3 restored Original bytes after hunk apply')

    # Run 8: external modification of src/main.rs after session creation -> preview reports 外部修改 and execution is refused.
    $externalMain = $origMain + "// external edit after session creation`n"
    Write-Utf8Text -Path $mainPath -Text $externalMain
    $externalHash = Get-P37Sha256String $externalMain
    $steps8 = @(
        'wait:2500', 'click:0.737,0.02113', 'wait:900', 'click:0.0658,0.0934', 'wait:3400',
        'click:0.2541,0.09232', 'wait:3000', 'shot:32-apply-preview-external',
        'click:0.7570,0.7525', 'wait:900', 'shot:33-external-execute-attempt', 'wait:400'
    )
    $r8 = Invoke-P37Driver -Exe $Ctx.Exe -RepoRoot $Ctx.RepoRoot -Driver $Ctx.Driver -OutDir $Ctx.Dir -Steps $steps8 -RunName 'run8' -Arguments $args
    $log8 = Read-SharedUtf8 $logFile
    $log8Only = if ($log7.Length -le $log8.Length) { $log8.Substring($log7.Length) } else { $log8 }
    if ($log8Only -notmatch 'apply preview loaded: [^\r\n]* version=A2 files=2 blocking=1 approval_ready=true') { [void]$Ctx.Failures.Add('run8: expected blocking=1 due to external modification') }
    if ($log8Only -match 'apply execute started') { [void]$Ctx.Failures.Add('run8: apply execution was started despite external modification') }
    Check-Worktree -Stage 'after-external-preview' -ExpectMain $externalHash -ExpectAdded 'ABSENT'
    $infoFinal = Invoke-P37HelperExe -HelperExe $helperExe -ArgList @('info', $Ctx.DataDir, $sessionId) -OutFile (Join-Path $Ctx.Dir 'info-final.txt')
    if ($infoFinal.Exit -ne 0) { [void]$Ctx.Failures.Add('helper info final failed') }
    else {
        if ($infoFinal.Text -notmatch 'apply_history=3') { [void]$Ctx.Failures.Add('final: expected 3 apply history records') }
        $applyLines = @($infoFinal.Text -split "`n" | Select-String '^apply:')
        if ($applyLines.Count -ne 3) { [void]$Ctx.Failures.Add("final: expected 3 apply lines, got $($applyLines.Count)") }
    }
    # .git must be untouched (no auto commit/push/reset/checkout; refs/index/reflog/config identical).
    $gitAfter = Get-TreeFingerprint (Join-Path $Ctx.RepoDir '.git')
    Write-Utf8Text -Path (Join-Path $Ctx.Dir 'git-before.txt') -Text (($gitBefore -join "`n") + "`n")
    Write-Utf8Text -Path (Join-Path $Ctx.Dir 'git-after.txt') -Text (($gitAfter -join "`n") + "`n")
    Write-Utf8Text -Path (Join-Path $Ctx.Dir 'worktree-states.txt') -Text (($workState -join "`n") + "`n")
    if (-not (Compare-Fingerprints -Before $gitBefore -After $gitAfter)) { [void]$Ctx.Failures.Add('final: fixture repo .git changed (auto git operation?)') }
    else { [void]$Ctx.Notes.Add("final: fixture repo .git unchanged ($($gitAfter.Count) files hash+mtime identical); no Commit/Push/Reset/Checkout") }
    $Ctx.Extra['worktree_states'] = @($workState)
}
