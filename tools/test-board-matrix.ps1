# 跨板编译矩阵（LI076）：同一份 .jsh 对 host / f103 / esp32c3 三目标各编译一次，
# 结果是「哪些板能编译、为什么不能」，可读成一张表，并与入库快照逐行比对防漂移。
#
# 用法：
#   powershell -ExecutionPolicy Bypass -File tools\test-board-matrix.ps1
#   powershell -ExecutionPolicy Bypass -File tools\test-board-matrix.ps1 -WriteSnapshot
#
# 只编译不烧录：micc 的 `--板` 按 native_spec.rs 的 support 校验顶层 `导入`。
# 不支持时的错误码固定是 E154；其它错误码说明示例本身坏了，直接判失败。

param(
    [switch]$WriteSnapshot,
    [string]$Micc = ""
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$boards = @("host", "f103", "esp32c3")
$snapshot = "tools/board-matrix.snapshot.txt"
$probeDir = "build/board-matrix"
New-Item -ItemType Directory -Force -Path $probeDir | Out-Null
$probe = Join-Path $probeDir "probe.jmb"

if (-not $Micc) {
    $exe = "compiler/target/release/micc"
    if (Test-Path ($exe + ".exe")) { $exe = $exe + ".exe" }
    elseif (Test-Path $exe) { }
    else { throw "先构建 micc：cargo build --release --manifest-path compiler/Cargo.toml" }
    $Micc = $exe
}

# CJK 字符在等宽字体里占两列；表格按显示宽度对齐，避免中文路径把列挤歪。
function Get-DisplayWidth([string]$s) {
    $w = 0
    foreach ($ch in $s.ToCharArray()) {
        $c = [int][char]$ch
        if (($c -ge 0x1100 -and $c -le 0x115F) -or
            ($c -ge 0x2E80 -and $c -le 0xA4CF) -or
            ($c -ge 0xAC00 -and $c -le 0xD7A3) -or
            ($c -ge 0xF900 -and $c -le 0xFAFF) -or
            ($c -ge 0xFE30 -and $c -le 0xFE6F) -or
            ($c -ge 0xFF00 -and $c -le 0xFF60) -or
            ($c -ge 0xFFE0 -and $c -le 0xFFE6)) { $w += 2 } else { $w += 1 }
    }
    return $w
}

function Pad-To([string]$s, [int]$width) {
    $pad = $width - (Get-DisplayWidth $s)
    if ($pad -lt 0) { $pad = 0 }
    return $s + (" " * $pad)
}

# 示例清单：examples/ 与 examples/board/。按相对路径的「序数」排序——
# Sort-Object 走区域设置，Windows / Linux / macOS 的中文顺序不同，会让快照漂移。
[string[]]$relPaths = @()
$relPaths += @(Get-ChildItem "examples" -Filter "*.jsh" | ForEach-Object { $_.Name })
$relPaths += @(Get-ChildItem "examples/board" -Filter "*.jsh" | ForEach-Object { "board/" + $_.Name })
[Array]::Sort($relPaths, [StringComparer]::Ordinal)

$rows = @()
$bad = @()
foreach ($relName in $relPaths) {
    $rel = "examples/" + $relName
    $full = Join-Path $root $rel
    $cell = [ordered]@{}
    foreach ($b in $boards) {
        # PS5 的 Stop 会把原生命令写到 stderr 的内容当致命错误；这里只看退出码。
        $savedEap = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        $raw = & $Micc $full -o $probe "--板" $b 2>&1
        $exit = $LASTEXITCODE
        $ErrorActionPreference = $savedEap
        if ($exit -eq 0) {
            $cell[$b] = "ok"
        }
        else {
            $text = ($raw | Out-String)
            $m = [regex]::Match($text, "错误\[(E\d+)\]")
            if ($m.Success) {
                $cell[$b] = $m.Groups[1].Value
            }
            else {
                $cell[$b] = "FAIL"
            }
        }
    }
    $okBoards = @($boards | Where-Object { $cell[$_] -eq "ok" })
    $missing = @($boards | Where-Object { $cell[$_] -ne "ok" })
    $odd = @($boards | Where-Object { $cell[$_] -ne "ok" -and $cell[$_] -ne "E154" })
    if ($odd.Count -gt 0) {
        $bad += ("  " + $rel + "：意外错误 " + (($odd | ForEach-Object { $_ + "=" + $cell[$_] }) -join " "))
    }
    $verdict = if ($missing.Count -eq 0) { "通用" } else { "仅 " + ($okBoards -join "+") }
    if ($okBoards.Count -eq 0) { $verdict = "无" }
    $rows += [pscustomobject]@{
        Path    = $rel
        Host    = $cell["host"]
        F103    = $cell["f103"]
        C3      = $cell["esp32c3"]
        Missing = $missing.Count
        Verdict = $verdict
        OkCount = $okBoards.Count
    }
}

# 表格
$wPath = 4
foreach ($r in $rows) {
    if ((Get-DisplayWidth $r.Path) -gt $wPath) { $wPath = Get-DisplayWidth $r.Path }
}
$wPath += 2
Write-Host ("  " + (Pad-To "示例" $wPath) + (Pad-To "host" 7) + (Pad-To "f103" 7) + (Pad-To "esp32c3" 9) + "判定")
foreach ($r in $rows) {
    Write-Host ("  " + (Pad-To $r.Path $wPath) + (Pad-To $r.Host 7) + (Pad-To $r.F103 7) + (Pad-To $r.C3 9) + $r.Verdict)
}

$total = $rows.Count
$common = @($rows | Where-Object { $_.Missing -eq 0 }).Count
$boardOnly = $total - $common

# 快照：每行「路径 \t host=结果 f103=结果 esp32c3=结果」，顺序与表格一致。
$lines = @()
foreach ($r in $rows) {
    $lines += ($r.Path + "`t" + "host=" + $r.Host + " f103=" + $r.F103 + " esp32c3=" + $r.C3)
}
$actual = (($lines -join "`n") + "`n")

$failed = $false
if ($bad.Count -gt 0) {
    Write-Host "[不通过] 出现 E154 以外的编译错误（示例本身坏了）："
    $bad | ForEach-Object { Write-Host $_ }
    $failed = $true
}
$zero = @($rows | Where-Object { $_.OkCount -eq 0 })
if ($zero.Count -gt 0) {
    Write-Host "[不通过] 没有任何板能编译："
    $zero | ForEach-Object { Write-Host ("  " + $_.Path) }
    $failed = $true
}

if ($WriteSnapshot) {
    [IO.File]::WriteAllText(
        (Join-Path $root $snapshot),
        $actual,
        (New-Object System.Text.UTF8Encoding($false)))
    Write-Host ("已写入快照：" + $snapshot)
}
elseif (Test-Path $snapshot) {
    $want = [IO.File]::ReadAllText((Join-Path $root $snapshot))
    $want = ($want -replace "`r`n", "`n").TrimEnd()
    $got = $actual.TrimEnd()
    if ($want -ne $got) {
        $wantLines = @($want -split "`n")
        $gotLines = @($got -split "`n")
        Write-Host "[不通过] 跨板矩阵与快照不一致："
        $n = [Math]::Max($wantLines.Count, $gotLines.Count)
        for ($i = 0; $i -lt $n; $i++) {
            $a = if ($i -lt $wantLines.Count) { $wantLines[$i] } else { "<缺行>" }
            $b = if ($i -lt $gotLines.Count) { $gotLines[$i] } else { "<缺行>" }
            if ($a -ne $b) {
                Write-Host ("  第 " + ($i + 1) + " 行")
                Write-Host ("    快照：" + $a)
                Write-Host ("    实际：" + $b)
            }
        }
        Write-Host "  变化是预期的就重跑：tools/test-board-matrix.ps1 -WriteSnapshot"
        $failed = $true
    }
}
else {
    Write-Host ("[不通过] 没有快照文件 " + $snapshot + "；先跑 -WriteSnapshot")
    $failed = $true
}

Write-Host ("跨板编译矩阵：{0} 个示例（通用 {1} / 板专用 {2}）" -f $total, $common, $boardOnly)
if ($failed) {
    Write-Host "跨板编译矩阵回归失败"
    exit 1
}
Write-Host "跨板编译矩阵回归通过"
exit 0
