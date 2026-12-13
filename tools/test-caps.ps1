# LI072：板卡能力矩阵回归。
#
# 校验三件事：
#   1. `micc --caps --格式 json` 可解析，结构自洽（每模块至少一块板、函数非空）；
#   2. 矩阵与实现同源：每块板源码里 `jm_native_register(` 的次数 = 矩阵里该板的支持数，
#      且每个模块的 `c_prefix` 在原生表头里的 ENTRY_COUNT = 矩阵里的函数数；
#   3. 文档不漂移：Markdown 总览行与 JSON 一致、语言卡里的原生模块与矩阵同名同数，
#      最后 `micc --check-caps` 退出码 0。
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot "toolchains.ps1")
$micc = Join-Path $root ("compiler/target/release/micc" + $ExeSuffix)
if (-not (Test-Path $micc)) { throw ("先构建 micc：" + $micc) }

$script:fail = 0
function Check([string]$name, [bool]$ok, [string]$detail) {
    if ($ok) {
        Write-Host ("  [通过] " + $name)
    }
    else {
        Write-Host ("  [不通过] " + $name)
        if ($detail) { Write-Host $detail }
        $script:fail++
    }
}

Push-Location $root
try {
    $json = (& $micc --caps --格式 json 2>&1 | Out-String)
    Check "--caps --格式 json 退出码 0 且有内容" (($LASTEXITCODE -eq 0) -and ($json.Trim().Length -gt 0)) $json
    $caps = $null
    try { $caps = $json | ConvertFrom-Json } catch { }
    $boards = @($caps.boards)
    $modules = @($caps.modules)
    Check "JSON 可解析：16 个模块 / 3 块板" `
        (($null -ne $caps) -and ($caps.schema -eq "jishi.caps/1") -and
         ($modules.Count -eq 16) -and ($boards.Count -eq 3)) `
        ("模块 " + $modules.Count + "、板 " + $boards.Count)

    $noSupport = @($modules | Where-Object { (@($_.support)).Count -eq 0 })
    $noFunc = @($modules | Where-Object { (@($_.functions)).Count -eq 0 })
    Check "每个模块都有支持的板与函数" `
        (($noSupport.Count -eq 0) -and ($noFunc.Count -eq 0)) `
        ((($noSupport | ForEach-Object { $_.name }) -join "、") + " / " + (($noFunc | ForEach-Object { $_.name }) -join "、"))

    # ---------- 与实现同源：板级登记次数 ----------
    $sources = @{
        host = "runtime/port/host/jm_host_native.c"
        f103 = "boards/f103/f103_native.c"
        esp32c3 = "boards/esp32c3/main/esp32c3_native.c"
    }
    $mismatch = @()
    foreach ($b in $boards) {
        $rel = $sources[$b.id]
        if (-not $rel -or -not (Test-Path $rel)) { $mismatch += ($b.id + "：找不到源码"); continue }
        $text = Get-Content $rel -Raw -Encoding UTF8
        # `板` / `时基` 走 jm_native_register_board_info / _clock（实现在运行时），单独计数。
        $regs = ([regex]::Matches($text, 'jm_native_register\s*\(')).Count +
                ([regex]::Matches($text, 'jm_native_register_board_info\s*\(')).Count +
                ([regex]::Matches($text, 'jm_native_register_clock\s*\(')).Count
        $want = @($modules | Where-Object { @($_.support) | Where-Object { $_.board -eq $b.id } }).Count
        if ($regs -ne $want) { $mismatch += ($b.id + "：登记 " + $regs + " 项，矩阵写 " + $want + " 项") }
    }
    Check "板级登记次数与矩阵一致（host/f103/esp32c3）" ($mismatch.Count -eq 0) ($mismatch -join "`n")

    # ---------- 与实现同源：原生表头的 ENTRY_COUNT ----------
    $hdr = Get-Content "runtime/include/jm_native_table.h" -Raw -Encoding UTF8
    $counts = @{}
    foreach ($m in [regex]::Matches($hdr, '#define\s+(\w+)_ENTRY_COUNT\s+(\d+)u')) {
        $counts[$m.Groups[1].Value] = [int]$m.Groups[2].Value
    }
    $bad = @()
    foreach ($mod in $modules) {
        if (-not $counts.ContainsKey($mod.c_prefix)) { $bad += ($mod.name + "：头里没有 " + $mod.c_prefix + "_ENTRY_COUNT"); continue }
        if ($counts[$mod.c_prefix] -ne @($mod.functions).Count) {
            $bad += ($mod.name + "：头里 " + $counts[$mod.c_prefix] + " 个，矩阵 " + @($mod.functions).Count + " 个")
        }
    }
    Check "原生表头 ENTRY_COUNT 与矩阵函数数一致" ($bad.Count -eq 0) ($bad -join "`n")

    # ---------- 文档不漂移 ----------
    $langcard = Get-Content "docs/语言卡.md" -Raw -Encoding UTF8
    $missing = @($modules | Where-Object { $langcard -notmatch ('模块 `' + [regex]::Escape($_.name) + '`') })
    Check "语言卡里的原生模块与矩阵同名" ($missing.Count -eq 0) (($missing | ForEach-Object { $_.name }) -join "、")

    $md = Get-Content "docs/能力矩阵.md" -Raw -Encoding UTF8
    $tick = [string][char]96
    $rowBad = @()
    foreach ($mod in $modules) {
        $cells = @()
        foreach ($b in $boards) {
            $hit = @($mod.support | Where-Object { $_.board -eq $b.id }).Count -gt 0
            $cells += $(if ($hit) { "✅" } else { "—" })
        }
        $row = "| " + $mod.name + " | " + $tick + $mod.table + $tick + " | " + @($mod.functions).Count + " | " + ($cells -join " | ") + " |"
        if ($md -notmatch [regex]::Escape($row)) { $rowBad += $mod.name }
    }
    Check "能力矩阵 Markdown 总览与 JSON 一致" ($rowBad.Count -eq 0) (($rowBad -join "、") + "（改完请跑 micc --emit-caps）")

    # ---------- LI077：按板一页 ----------
    $boardDoc = Get-Content "docs/板能力.md" -Raw -Encoding UTF8
    $boardBad = @()
    foreach ($b in $boards) {
        $mods = @($modules | Where-Object { @($_.support | Where-Object { $_.board -eq $b.id }).Count -gt 0 })
        $nfun = ($mods | ForEach-Object { @($_.functions).Count } | Measure-Object -Sum).Sum
        $head = "## " + $b.name + " · " + $tick + $b.id + $tick
        $line = "支持 **" + $mods.Count + "/" + $modules.Count + "** 个模块、**" + $nfun + "** 个函数。"
        if (($boardDoc -notmatch [regex]::Escape($head)) -or ($boardDoc -notmatch [regex]::Escape($line))) {
            $boardBad += ($b.id + "：缺小节或计数不符")
        }
    }
    Check "板能力页：每块板一节且模块/函数数与 JSON 一致" ($boardBad.Count -eq 0) ($boardBad -join "`n")

    $o = (& $micc --check-caps 2>&1 | Out-String)
    Check "--check-caps 退出码 0" (($LASTEXITCODE -eq 0) -and ($o -match "通过校验")) $o
}
finally {
    Pop-Location
}

if ($script:fail -ne 0) {
    Write-Host ("能力矩阵回归失败：" + $script:fail + " 项")
    exit 1
}
Write-Host "能力矩阵回归：9/9 通过（JSON 结构 / 板级登记 / 表头计数 / 语言卡 / Markdown / 板能力页 / check-caps）"
exit 0
