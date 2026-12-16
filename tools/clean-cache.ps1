<#
.SYNOPSIS
  Remove regenerable Rust build caches under target\ without touching compiled outputs.

.DESCRIPTION
  Deletes target\debug\incremental and target\release\incremental (rustc incremental
  compilation caches, several GB after a full test / release cycle). They are recreated
  automatically on the next build; removing them does not force a full recompile.

  -Full removes the whole target directory with `cargo clean` (next build recompiles
  all crates, several minutes).

.EXAMPLE
  powershell -NoProfile -ExecutionPolicy Bypass -File tools\clean-cache.ps1
  powershell -NoProfile -ExecutionPolicy Bypass -File tools\clean-cache.ps1 -Full
#>
param(
    [switch]$Full
)

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $repoRoot

function Get-SizeGB([string]$path) {
    if (-not (Test-Path $path)) { return 0 }
    $bytes = (Get-ChildItem $path -Recurse -File -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum
    if ($null -eq $bytes) { return 0 }
    return [math]::Round($bytes / 1GB, 2)
}

if ($Full) {
    Write-Host 'cargo clean ...'
    & cargo clean
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    Write-Host 'target directory removed.'
    exit 0
}

$before = Get-SizeGB (Join-Path $repoRoot 'target')
$targets = @(
    (Join-Path $repoRoot 'target\debug\incremental'),
    (Join-Path $repoRoot 'target\release\incremental')
)
foreach ($dir in $targets) {
    if (Test-Path $dir) {
        Write-Host ("removing {0} ({1} GB)" -f $dir, (Get-SizeGB $dir))
        Remove-Item -Recurse -Force $dir
    }
}
$after = Get-SizeGB (Join-Path $repoRoot 'target')
Write-Host ("target: {0} GB -> {1} GB (freed {2} GB)" -f $before, $after, [math]::Round($before - $after, 2))
