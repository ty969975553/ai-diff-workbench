<#
.SYNOPSIS
  Fixture generator for the UI acceptance scenarios (phases 0-2).

.DESCRIPTION
  Pure ASCII PowerShell 5.1. Creates deterministic inputs in a caller-provided temp
  directory. Never touches the user repository or the real application data dir.

  Kinds:
    repo         Temp Git repository with 4 commits and a mixed working tree:
                   staged:   M README.md, R src/feature_renamed.rs (from src/feature.rs),
                             A src/staged_new.txt
                   unstaged: M src/main.rs, D src/util.rs
                   untracked: notes/untracked.txt
                 Also writes <OutDir>\fixture-info.json with the commit ids.
    review       Clean 2-commit Git repository used by the Phase 3-7 acceptance
                 scenarios: src/main.rs (21 lines), src/lib.rs (4 lines), README.md.
                 Also writes <OutDir>\..\fixture-info.json with the commit ids.
    whitespace   ws-before.txt / ws-after.txt: tab vs spaces and extra spaces.
    inline       inline-before.txt / inline-after.txt: short lines with word/char differences.
    large        100000-line pair before.rs / after.rs (changes every 100 lines).

.PARAMETER Kind
  Fixture kind: repo | review | whitespace | inline | large.

.PARAMETER OutDir
  Directory to create the fixture in (the repo kind uses <OutDir> as the repo root).
#>
param(
    [Parameter(Mandatory = $true)][ValidateSet('repo', 'review', 'whitespace', 'inline', 'large')][string]$Kind,
    [Parameter(Mandatory = $true)][string]$OutDir
)
$ErrorActionPreference = 'Stop'

$utf8NoBom = New-Object System.Text.UTF8Encoding($false)

function Write-Utf8 {
    param([string]$Path, [string]$Text)
    $dir = Split-Path -Parent $Path
    if ($dir -and -not (Test-Path -LiteralPath $dir)) {
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
    }
    [System.IO.File]::WriteAllText($Path, $Text, $utf8NoBom)
}

function Invoke-Git {
    param([string]$Repo, [string[]]$GitArgs)
    $out = & git -C $Repo @GitArgs 2>&1
    if ($LASTEXITCODE -ne 0) {
        throw ("git " + ($GitArgs -join ' ') + " failed ($LASTEXITCODE): " + ($out -join "`n"))
    }
    return $out
}

function New-RepoFixture {
    param([string]$Repo)
    if (-not (Test-Path -LiteralPath $Repo)) {
        New-Item -ItemType Directory -Force -Path $Repo | Out-Null
    }
    Invoke-Git $Repo @('init', '-q', '-b', 'main') | Out-Null
    Invoke-Git $Repo @('config', 'user.name', 'Acceptance Bot') | Out-Null
    Invoke-Git $Repo @('config', 'user.email', 'acceptance@example.invalid') | Out-Null
    Invoke-Git $Repo @('config', 'core.autocrlf', 'false') | Out-Null
    Invoke-Git $Repo @('config', 'commit.gpgsign', 'false') | Out-Null

    # ---- commit 1: base files ----
    Write-Utf8 (Join-Path $Repo 'README.md') ((@(
        '# Demo Repository',
        '',
        'Line alpha.',
        'Line beta.'
    )) -join "`n") + "`n"
    Write-Utf8 (Join-Path $Repo 'src\main.rs') ((@(
        '// main program: demo repository',
        'fn main() {',
        '    let total = compute(1);',
        '    println!("total = {}", total);',
        '}',
        '',
        'fn compute(n: usize) -> usize {',
        '    n * 2',
        '}'
    )) -join "`n") + "`n"
    Write-Utf8 (Join-Path $Repo 'src\lib.rs') ((@(
        '//! library module',
        'pub fn version() -> &''static str {',
        '    "0.1.0"',
        '}'
    )) -join "`n") + "`n"
    Write-Utf8 (Join-Path $Repo 'src\old_name.txt') ((@(
        'legacy helper A',
        'legacy helper B',
        'line three',
        'line four'
    )) -join "`n") + "`n"
    Write-Utf8 (Join-Path $Repo 'docs\notes.md') ((@(
        '# Notes',
        '',
        'old note'
    )) -join "`n") + "`n"
    Invoke-Git $Repo @('add', '-A') | Out-Null
    Invoke-Git $Repo @('commit', '-q', '-m', 'init: base files') | Out-Null
    $c1 = (Invoke-Git $Repo @('rev-parse', 'HEAD') | Select-Object -First 1).Trim()

    # ---- commit 2: modify main.rs, add feature.rs ----
    Write-Utf8 (Join-Path $Repo 'src\main.rs') ((@(
        '// main program: demo repository',
        'fn main() {',
        '    let total = compute(2) + helper();',
        '    println!("total = {}", total);',
        '}',
        '',
        'fn compute(n: usize) -> usize {',
        '    n * 2',
        '}',
        '',
        'fn helper() -> usize {',
        '    7',
        '}'
    )) -join "`n") + "`n"
    Write-Utf8 (Join-Path $Repo 'src\feature.rs') ((@(
        '//! feature module',
        'pub fn feature_name() -> &''static str {',
        '    "feature-v1"',
        '}',
        '',
        'pub fn feature_count() -> usize {',
        '    3',
        '}'
    )) -join "`n") + "`n"
    Invoke-Git $Repo @('add', '-A') | Out-Null
    Invoke-Git $Repo @('commit', '-q', '-m', 'feat: update main and add feature') | Out-Null
    $c2 = (Invoke-Git $Repo @('rev-parse', 'HEAD') | Select-Object -First 1).Trim()

    # ---- commit 3: modify lib.rs, remove notes.md ----
    Write-Utf8 (Join-Path $Repo 'src\lib.rs') ((@(
        '//! library module',
        'pub fn version() -> &''static str {',
        '    "0.2.0"',
        '}'
    )) -join "`n") + "`n"
    Invoke-Git $Repo @('rm', '-q', 'docs\notes.md') | Out-Null
    Invoke-Git $Repo @('add', '-A') | Out-Null
    Invoke-Git $Repo @('commit', '-q', '-m', 'fix: update lib and remove notes') | Out-Null
    $c3 = (Invoke-Git $Repo @('rev-parse', 'HEAD') | Select-Object -First 1).Trim()

    # ---- commit 4: rename old_name.txt -> new_name.txt, add util.rs ----
    Invoke-Git $Repo @('mv', 'src\old_name.txt', 'src\new_name.txt') | Out-Null
    Write-Utf8 (Join-Path $Repo 'src\util.rs') ((@(
        '//! utility module',
        'pub fn double(x: usize) -> usize {',
        '    x * 2',
        '}'
    )) -join "`n") + "`n"
    Invoke-Git $Repo @('add', '-A') | Out-Null
    Invoke-Git $Repo @('commit', '-q', '-m', 'refactor: rename and add util') | Out-Null
    $c4 = (Invoke-Git $Repo @('rev-parse', 'HEAD') | Select-Object -First 1).Trim()

    # ---- working tree: staged changes ----
    Write-Utf8 (Join-Path $Repo 'README.md') ((@(
        '# Demo Repository',
        '',
        'Line alpha (staged edit).',
        'Line beta.',
        'Added while staging.'
    )) -join "`n") + "`n"
    Invoke-Git $Repo @('add', 'README.md') | Out-Null
    Write-Utf8 (Join-Path $Repo 'src\staged_new.txt') ((@(
        'staged new file',
        'second line'
    )) -join "`n") + "`n"
    Invoke-Git $Repo @('add', 'src\staged_new.txt') | Out-Null
    Invoke-Git $Repo @('mv', 'src\feature.rs', 'src\feature_renamed.rs') | Out-Null

    # ---- working tree: unstaged changes ----
    Write-Utf8 (Join-Path $Repo 'src\main.rs') ((@(
        '// main program: demo repository',
        'fn main() {',
        '    let total = compute(3) + helper();',
        '    println!("total = {}", total);',
        '}',
        '',
        'fn compute(n: usize) -> usize {',
        '    n * 2',
        '}',
        '',
        'fn helper() -> usize {',
        '    7',
        '}'
    )) -join "`n") + "`n"
    Remove-Item -LiteralPath (Join-Path $Repo 'src\util.rs') -Force

    # ---- working tree: untracked ----
    Write-Utf8 (Join-Path $Repo 'notes\untracked.txt') ((@(
        'untracked scratch note'
    )) -join "`n") + "`n"

    $info = [ordered]@{
        repo  = $Repo
        c1    = $c1
        c2    = $c2
        c3    = $c3
        c4    = $c4
        head  = $c4
        files = @(
            'README.md', 'src/main.rs', 'src/lib.rs', 'src/feature_renamed.rs',
            'src/staged_new.txt', 'src/util.rs', 'notes/untracked.txt'
        )
    }
    $infoDir = Split-Path -Parent $Repo
    if ($infoDir) {
        Write-Utf8 (Join-Path $infoDir 'fixture-info.json') ($info | ConvertTo-Json -Depth 4)
    }
}

function Read-ReviewMain {
    return ((@(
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
    )) -join "`n") + "`n"
}

function New-ReviewFixture {
    param([string]$Repo)
    if (-not (Test-Path -LiteralPath $Repo)) {
        New-Item -ItemType Directory -Force -Path $Repo | Out-Null
    }
    Invoke-Git $Repo @('init', '-q', '-b', 'main') | Out-Null
    Invoke-Git $Repo @('config', 'user.name', 'Acceptance Bot') | Out-Null
    Invoke-Git $Repo @('config', 'user.email', 'acceptance@example.invalid') | Out-Null
    Invoke-Git $Repo @('config', 'core.autocrlf', 'false') | Out-Null
    Invoke-Git $Repo @('config', 'commit.gpgsign', 'false') | Out-Null
    Write-Utf8 (Join-Path $Repo 'README.md') ((@(
        '# Acceptance Fixture',
        '',
        'Line one.',
        'Line two.'
    )) -join "`n") + "`n"
    Write-Utf8 (Join-Path $Repo 'src\main.rs') (Read-ReviewMain)
    Write-Utf8 (Join-Path $Repo 'src\lib.rs') ((@(
        '//! helper library',
        'pub fn version() -> &''static str {',
        '    "0.1.0"',
        '}'
    )) -join "`n") + "`n"
    Invoke-Git $Repo @('add', '-A') | Out-Null
    Invoke-Git $Repo @('commit', '-q', '-m', 'init: acceptance fixture') | Out-Null
    $c1 = (Invoke-Git $Repo @('rev-parse', 'HEAD') | Select-Object -First 1).Trim()
    Write-Utf8 (Join-Path $Repo 'README.md') ((@(
        '# Acceptance Fixture',
        '',
        'Line one (updated).',
        'Line two.'
    )) -join "`n") + "`n"
    Invoke-Git $Repo @('add', '-A') | Out-Null
    Invoke-Git $Repo @('commit', '-q', '-m', 'docs: update readme') | Out-Null
    $c2 = (Invoke-Git $Repo @('rev-parse', 'HEAD') | Select-Object -First 1).Trim()
    $info = [ordered]@{
        repo  = $Repo
        c1    = $c1
        c2    = $c2
        head  = $c2
        files = @('README.md', 'src/main.rs', 'src/lib.rs')
    }
    $infoDir = Split-Path -Parent $Repo
    if ($infoDir) {
        Write-Utf8 (Join-Path $infoDir 'fixture-info.json') ($info | ConvertTo-Json -Depth 4)
    }
}

function New-WhitespaceFixture {
    param([string]$Dir)
    New-Item -ItemType Directory -Force -Path $Dir | Out-Null
    $before = @(
        'fn main() {',
        '    let x = 1;',
        "`tlet y = 2;",
        '    let z  =  3;',
        '    println!("{} {}", x, y);',
        '}'
    ) -join "`n"
    $after = @(
        'fn main() {',
        '    let x = 1;',
        '    let y = 2;',
        '    let z = 3;',
        '    println!("{} {}", x, y);',
        '}'
    ) -join "`n"
    Write-Utf8 (Join-Path $Dir 'ws-before.txt') ($before + "`n")
    Write-Utf8 (Join-Path $Dir 'ws-after.txt') ($after + "`n")
}

function New-InlineFixture {
    param([string]$Dir)
    New-Item -ItemType Directory -Force -Path $Dir | Out-Null
    $before = @(
        'fn main() {',
        '    let msg = "hello world";',
        '    let color = "gray";',
        '    let total = compute(10);',
        '    println!("{} {}", msg, total);',
        '}'
    ) -join "`n"
    $after = @(
        'fn main() {',
        '    let msg = "hello brave world";',
        '    let color = "grey";',
        '    let total = compute(20);',
        '    println!("{} {}", msg, total);',
        '}'
    ) -join "`n"
    Write-Utf8 (Join-Path $Dir 'inline-before.txt') ($before + "`n")
    Write-Utf8 (Join-Path $Dir 'inline-after.txt') ($after + "`n")
}

function New-LargeFixture {
    param([string]$Dir)
    New-Item -ItemType Directory -Force -Path $Dir | Out-Null
    $count = 100000
    $before = New-Object System.Text.StringBuilder
    $after = New-Object System.Text.StringBuilder
    for ($i = 1; $i -le $count; $i++) {
        $prefix = 'let value_{0} = compute({0});' -f $i
        $tail = ' // line {0}' -f $i
        $leftLine = $prefix + $tail
        $rightLine = $leftLine
        if ($i % 100 -eq 0) {
            $leftLine = $prefix + ' // original line ' + $i
            $rightLine = ('let value_{0} = compute_fast({0}); // changed line {0}' -f $i)
        } elseif ($i % 250 -eq 0) {
            $rightLine = $leftLine + ' [added]'
        }
        [void]$before.Append($leftLine).Append("`n")
        [void]$after.Append($rightLine).Append("`n")
    }
    Write-Utf8 (Join-Path $Dir 'before.rs') $before.ToString()
    Write-Utf8 (Join-Path $Dir 'after.rs') $after.ToString()
}

switch ($Kind) {
    'repo' {
        New-RepoFixture -Repo $OutDir
    }
    'review' {
        New-ReviewFixture -Repo $OutDir
    }
    'whitespace' {
        New-WhitespaceFixture -Dir $OutDir
    }
    'inline' {
        New-InlineFixture -Dir $OutDir
    }
    'large' {
        New-LargeFixture -Dir $OutDir
    }
}
Write-Output $OutDir
