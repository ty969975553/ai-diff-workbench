<#
.SYNOPSIS
  Generate deterministic 10k- and 100k-line Rust-like file pairs for UI performance runs.

.DESCRIPTION
  Writes <Name>_left.rs / <Name>_right.rs pairs with about 5% scattered single-line modifications
  (one change per 100-line block at offsets 3, 14, 37, 65, 88; every change is an isolated hunk with
  3 context lines). Default output is under target\perf\pairs (gitignored) so generated fixtures are
  never committed. Files use LF endings and UTF-8 without BOM; comments include Chinese and one emoji
  (built from char codes so this script stays pure ASCII for Windows PowerShell 5.1).
#>
param(
    [string]$OutDir = "",
    [int[]]$LineCounts = @(10000, 100000)
)
$ErrorActionPreference = 'Stop'
if (-not $OutDir) {
    $repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
    $OutDir = Join-Path $repo 'target\perf\pairs'
}
New-Item -ItemType Directory -Force $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path
$offsets = @(3, 14, 37, 65, 88)
$utf8 = New-Object System.Text.UTF8Encoding($false)

# Chinese words and emoji as char codes: "计算" "行的" "校验和" "分隔" + U+2705.
$zhCompute = -join ([char[]](0x8BA1, 0x7B97))
$zhLine = -join ([char[]](0x884C, 0x7684))
$zhChecksum = -join ([char[]](0x6821, 0x9A8C, 0x548C))
$zhSep = -join ([char[]](0x5206, 0x9694))
$emoji = [char]::ConvertFromUtf32(0x2705)
$commentFmt = '    // ' + $zhCompute + ' line {0} ' + $zhLine + $zhChecksum
$noteFmt = '    let note_{0:D6} = "item {0} ' + $emoji + '";'
$sepFmt = '// ---- ' + $zhSep + ' {0} ----'

foreach ($n in $LineCounts) {
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $oldSb = New-Object System.Text.StringBuilder($n * 64)
    $newSb = New-Object System.Text.StringBuilder($n * 64)
    for ($i = 0; $i -lt $n; $i++) {
        switch ($i % 10) {
            0 { $base = 'fn item_{0:D6}(value: u64) -> u64 {{' -f $i }
            1 { $base = '    let mut acc_{0:D6} = value.wrapping_add({0});' -f $i }
            2 { $base = $commentFmt -f $i }
            3 { $base = '    acc_{0:D6} = acc_{0:D6}.wrapping_mul(3).wrapping_add(0x{1:X4});' -f $i, ($i % 65536) }
            4 { $base = '    if acc_{0:D6} % 7 == 0 {{ acc_{0:D6} ^= 0x5a5a; }}' -f $i }
            5 { $base = $noteFmt -f $i }
            6 { $base = '    acc_{0:D6}.rotate_left({1})' -f $i, ($i % 31) }
            7 { $base = '}' }
            8 { $base = '' }
            default { $base = $sepFmt -f $i }
        }
        if ($offsets -contains ($i % 100)) {
            if ($base.Contains('wrapping_mul(3)')) {
                $modified = $base.Replace('wrapping_mul(3)', 'wrapping_mul(5)')
            } elseif ($base.Contains('% 7 == 0')) {
                $modified = $base.Replace('% 7 == 0', '% 11 == 0')
            } elseif ($base -eq '}') {
                $modified = '} // end ' + $i
            } elseif ($base.Length -eq 0) {
                $modified = '    // changed line ' + $i
            } else {
                $modified = $base + ' // changed ' + $i
            }
        } else {
            $modified = $base
        }
        [void]$oldSb.Append($base).Append("`n")
        [void]$newSb.Append($modified).Append("`n")
    }
    $leftPath = Join-Path $OutDir ("demo_{0}_left.rs" -f $n)
    $rightPath = Join-Path $OutDir ("demo_{0}_right.rs" -f $n)
    [System.IO.File]::WriteAllText($leftPath, $oldSb.ToString(), $utf8)
    [System.IO.File]::WriteAllText($rightPath, $newSb.ToString(), $utf8)
    $sw.Stop()
    [Console]::WriteLine(("generated lines={0} left={1} ({2} bytes) right={3} ({4} bytes) in {5} ms" -f `
        $n, $leftPath, $oldSb.Length, $rightPath, $newSb.Length, $sw.ElapsedMilliseconds))
}
