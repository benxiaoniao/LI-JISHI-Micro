# 固件体积报告：Flash / RAM 实测、模块贡献、与基线对比（分板）
#
# 用法：
#   powershell -ExecutionPolicy Bypass -File tools\size-report.ps1                 # 默认 F103
#   powershell -ExecutionPolicy Bypass -File tools\size-report.ps1 -Board esp32c3
#   powershell -ExecutionPolicy Bypass -File tools\size-report.ps1 -Board esp32c3 -WriteBaseline
#
# 数据来源（F103）：
#   - Flash / RAM 段：arm-none-eabi-size -A（.isr_vector/.text/.ARM.exidx/.data/.bss）
#   - Flash 整包：jishim.bin 的字节数（链接器实际要烧进去的镜像）
#   - RAM 实际占用：链接符号 _ebss - 0x20000000（含 .bss 末尾对齐）
#   - 模块贡献：arm-none-eabi-objdump --dwarf=info，按编译单元汇总函数地址区间
#   - RAM 大户：arm-none-eabi-nm --print-size
#   - 基线：tools\size-baseline\f103.json（入库，供 CI 与本地对比）
#
# 数据来源（ESP32-C3）：
#   - Flash 整包：jishi_esp32c3.bin 的字节数；上限取应用分区（partitions.csv 的 factory 或
#     ota_0 项，没有自定义分区表时按 IDF 单应用大分区 1.5 MB）
#   - 段体积：ESP-IDF 自带的 riscv32-esp-elf-size -A（.flash.* / .iram0.text / .dram0.*）
#   - RAM：.dram0.data + .dram0.bss 静态占用；片内 SRAM 由 IDF 动态分配，不设硬上限
#   - 基线：tools\size-baseline\esp32c3.json


param(
    # 板卡：f103 用 arm-none-eabi；esp32c3 用 ESP-IDF 自带的 riscv32-esp-elf（基线分板入库）
    [ValidateSet("f103", "esp32c3")]
    [string]$Board = "f103",
    # 以下路径留空时按 -Board 取默认值（见 $defaults）
    [string]$Elf = "",
    [string]$Bin = "",
    [string]$Map = "",
    [string]$Ld = "",
    [string]$Baseline = "",
    [string]$OutJson = "",
    [string]$Label = "",
    # 保留调试段的 .jmb（build-firmware 生成），用来算调试段体积；缺失时该行显示「未覆盖」
    [string]$DebugJmb = "",
    # esp32c3：应用分区上限；留空时读 boards\esp32c3\partitions.csv，没有该文件则按单应用大分区 1.5 MB
    [int]$FlashLimit = 0,
    # esp32c3：ESP-IDF 安装目录；留空时用环境变量 IDF_PATH，最后兜底 D:\esp\esp-idf
    [string]$IdfPath = "",
    [switch]$WriteBaseline
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot

function Get-ModuleGroup([string]$name) {
    if ($name -match '/jm_(vm|heap|builtin|loader|error|native)\.c$') { return "运行时" }
    if ($name -match '/jm_blob\.c$') { return "内嵌字节码" }
    if ($name -match '/jmk(_port_cm3)?\.(c|s)$') { return "内核 JMK" }
    if ($name -match '/startup_') { return "启动文件" }
    if ($name -match '^boards/(f103|gd32f407)/') { return "固件与板级" }
    return "其他/编译器辅助"
}

function Format-Delta([int64]$now, [int64]$before) {
    $d = $now - $before
    if ($d -gt 0) { return ("+" + $d) }
    if ($d -lt 0) { return ("-" + [Math]::Abs($d)) }
    return "+0"
}

function ConvertTo-Bytes([string]$text) {
    $v = $text.Trim()
    if ($v -match '^0x([0-9a-fA-F]+)$') { return [int64]::Parse($Matches[1], [Globalization.NumberStyles]::HexNumber) }
    if ($v -match '^(\d+)\s*([KkMm])$') {
        $n = [int64]$Matches[1]
        if ($Matches[2] -match '[Kk]') { return $n * 1024 }
        return $n * 1024 * 1024
    }
    return [int64]$v
}

Push-Location $root
try {
    # ---------- 默认路径（分板） ----------
    $defaults = if ($Board -eq "esp32c3") {
        [ordered]@{
            Elf = "build\esp32c3\jishi_esp32c3.elf"
            Bin = "build\esp32c3\jishi_esp32c3.bin"
            Map = "build\esp32c3\jishi_esp32c3.map"
            Ld = ""
            Baseline = "tools\size-baseline\esp32c3.json"
            OutJson = "build\esp32c3\size-report.json"
            DebugJmb = ""
        }
    } else {
        [ordered]@{
            Elf = "build\stm32\jishim.elf"
            Bin = "build\stm32\jishim.bin"
            Map = "build\stm32\jishim.map"
            Ld = "boards\f103\stm32f103c8.ld"
            Baseline = "tools\size-baseline\f103.json"
            OutJson = "build\stm32\size-report.json"
            DebugJmb = "build\stm32\app.debug.jmb"
        }
    }
    foreach ($k in @("Elf", "Bin", "Map", "Ld", "Baseline", "OutJson", "DebugJmb")) {
        if (-not (Get-Variable -Name $k -ValueOnly)) { Set-Variable -Name $k -Value $defaults[$k] }
    }

    # ---------- 工具链（按板选 binutils） ----------
    if ($Board -eq "esp32c3") {
        if (-not $IdfPath) {
            $IdfPath = if ($env:IDF_PATH) { $env:IDF_PATH } else { "D:\esp\esp-idf" }
        }
        if (-not (Test-Path (Join-Path $IdfPath "export.ps1"))) {
            throw ("找不到 ESP-IDF：" + $IdfPath + "（先跑 install.ps1 esp32c3，或用 -IdfPath 指定）")
        }
        # export.ps1 用 python 打印激活信息（stderr），在 Stop 策略下会被当成终止错误。
        $savedEap = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        . (Join-Path $IdfPath "export.ps1") *>&1 | Out-Null
        $ErrorActionPreference = $savedEap
        function Find-RiscvTool([string]$name) {
            $cmd = Get-Command $name -ErrorAction SilentlyContinue
            if ($cmd) { return $cmd.Source }
            return $null
        }
        $sizeExe = Find-RiscvTool "riscv32-esp-elf-size"
        $nmExe = Find-RiscvTool "riscv32-esp-elf-nm"
        $objdumpExe = Find-RiscvTool "riscv32-esp-elf-objdump"
        foreach ($p in @($sizeExe, $nmExe, $objdumpExe)) {
            if (-not $p) { throw "ESP-IDF 环境里找不到 riscv32-esp-elf 工具（先跑 install.ps1 esp32c3）" }
        }
    }
    else {
        . "$PSScriptRoot\toolchains.ps1"
        if (-not $ArmGcc) { throw "找不到 arm-none-eabi-gcc（先跑 tools\fetch-toolchain.ps1）" }
        $binDir = Split-Path $ArmGcc
        $sizeExe = Join-Path $binDir "arm-none-eabi-size.exe"
        $nmExe = Join-Path $binDir "arm-none-eabi-nm.exe"
        $objdumpExe = Join-Path $binDir "arm-none-eabi-objdump.exe"
        foreach ($p in @($sizeExe, $nmExe, $objdumpExe)) {
            if (-not (Test-Path $p)) { throw ("找不到工具：" + $p) }
        }
    }
    if (-not (Test-Path $Elf)) { throw ("找不到 " + $Elf + "；先运行构建脚本") }

    # ---------- 芯片容量（从链接脚本 / 分区表读，避免手写漂移） ----------
    $flashLimit = 64 * 1024
    $ramLimit = 20 * 1024
    if ($Board -eq "esp32c3") {
        # ESP32-C3 的 Flash 上限是应用分区大小，不是整片 4 MB。
        $partCsv = "boards\esp32c3\partitions.csv"
        $flashLimit = 0
        if (Test-Path $partCsv) {
            foreach ($line in (Get-Content $partCsv -Encoding UTF8)) {
                $t = $line.Trim()
                if (-not $t -or $t.StartsWith("#")) { continue }
                $f = $t.Split(",")
                if ($f.Count -ge 5 -and $f[1].Trim() -eq "app" -and
                    ($f[2].Trim() -eq "factory" -or $f[2].Trim().StartsWith("ota_"))) {
                    $flashLimit = [int](ConvertTo-Bytes $f[4])
                    break
                }
            }
        }
        if ($FlashLimit -gt 0) { $flashLimit = $FlashLimit }
        # 没有自定义分区表时用 ESP-IDF 的「单应用大分区」：0x10000 起 1.5 MB。
        if ($flashLimit -eq 0) { $flashLimit = 1536 * 1024 }
        # 片内 400 KB SRAM 由 IDF 与 FreeRTOS 动态分配，没有可比的硬上限。
        $ramLimit = 0
    }
    elseif (Test-Path $Ld) {
        $ldText = Get-Content $Ld -Raw -Encoding UTF8
        if ($ldText -match 'FLASH\s*\([^)]*\)\s*:\s*ORIGIN\s*=\s*0x[0-9A-Fa-f]+,\s*LENGTH\s*=\s*(\d+)K') {
            $flashLimit = [int]$Matches[1] * 1024
        }
        if ($ldText -match 'RAM\s*\([^)]*\)\s*:\s*ORIGIN\s*=\s*0x[0-9A-Fa-f]+,\s*LENGTH\s*=\s*(\d+)K') {
            $ramLimit = [int]$Matches[1] * 1024
        }
    }

    # ---------- 段体积 ----------
    $sections = @{}
    foreach ($line in (& $sizeExe -A $Elf)) {
        if ($line -match '^\s*(\.\S+)\s+(\d+)\s+(\d+)\s*$') {
            $sections[$Matches[1]] = @{ size = [int64]$Matches[2]; addr = [int64]$Matches[3] }
        }
    }
    $flashFromSections = 0
    $ramFromSections = 0
    if ($Board -eq "esp32c3") {
        # ESP32-C3：镜像 = .flash.* + IRAM 代码 + 初始化数据；静态 RAM 只看 DRAM 段。
        foreach ($k in $sections.Keys) {
            $n = $sections[$k].size
            if ($k -match '^\.flash' -or $k -match '^\.iram0\.(text|vectors)$' -or $k -match '^\.dram0\.(data|noinit)$') {
                $flashFromSections += $n
            }
            if ($k -match '^\.dram0\.(data|bss|noinit)$') { $ramFromSections += $n }
        }
    }
    else {
        foreach ($s in @(".isr_vector", ".text", ".ARM.exidx", ".data")) {
            if ($sections.ContainsKey($s)) { $flashFromSections += $sections[$s].size }
        }
        foreach ($s in @(".data", ".bss")) {
            if ($sections.ContainsKey($s)) { $ramFromSections += $sections[$s].size }
        }
    }
    $flashUsed = if (Test-Path $Bin) { (Get-Item $Bin).Length } else { $flashFromSections }

    # ---------- 符号：RAM 占用与 _ebss ----------
    $symbols = @{}
    $ramSymbols = @{}
    foreach ($line in (& $nmExe --print-size --size-sort --radix=d $Elf)) {
        if ($line -match '^\s*(\d+)\s+(\d+)\s+([A-Za-z])\s+(.+?)\s*$') {
            $addr = [int64]$Matches[1]
            $size = [int64]$Matches[2]
            $type = $Matches[3]
            $name = $Matches[4]
            $symbols[$name] = @{ addr = $addr; size = $size; type = $type }
            if (($type -match '[bBdD]') -and ($size -gt 0) -and ($Board -eq "f103")) { $ramSymbols[$name] = $size }
        }
    }
    $ramUsed = $ramFromSections
    $ramBase = [int64]0x20000000
    # nm --print-size 不列无尺寸的链接符号，边界符号单独取一次（只有 F103 链接脚本定义 _ebss/_estack）。
    $bounds = @{}
    if ($Board -eq "f103") {
        foreach ($line in (& $nmExe $Elf)) {
            if ($line -match '^\s*([0-9a-fA-F]+)\s+([A-Za-z])\s+(\S+)\s*$') {
                $bounds[$Matches[3]] = [int64]::Parse($Matches[1], [Globalization.NumberStyles]::HexNumber)
            }
        }
    }
    if ($bounds.ContainsKey("_ebss")) { $ramUsed = $bounds["_ebss"] - $ramBase }
    $stackHeadroom = 0
    if ($bounds.ContainsKey("_estack") -and $bounds.ContainsKey("_ebss")) {
        $stackHeadroom = $bounds["_estack"] - $bounds["_ebss"]
    }
    $appJmbBytes = 0
    if ($symbols.ContainsKey("jm_app_jmb")) { $appJmbBytes = $symbols["jm_app_jmb"].size }

    # ---------- .jmb 调试段：剥离前 / 剥离后 ----------
    # 剥离后以内嵌符号为准；剥离前取 build-firmware 另存的 app.debug.jmb（不进固件）。
    $jmbStripped = $appJmbBytes
    $jmbRaw = 0
    if ($DebugJmb -and (Test-Path $DebugJmb)) { $jmbRaw = (Get-Item $DebugJmb).Length }
    $jmbDbgBytes = if ($jmbRaw -gt 0) { $jmbRaw - $jmbStripped } else { -1 }

    # ---------- 模块贡献：按 DWARF 编译单元汇总函数区间（仅 F103；ESP-IDF 组件表过长，不做拆分） ----------
    $modules = @{}
    $cuName = $null
    $cname = $null
    $tag = $null
    $low = $null
    $high = $null
    $lastWasCu = $false
    $dwarfLines = if ($Board -eq "f103") { & $objdumpExe --dwarf=info $Elf 2>$null } else { @() }
    foreach ($line in $dwarfLines) {
        if ($line -match '^\s*<\d+><[0-9a-f]+>:\s+Abbrev Number:') {
            # 上一个 DIE 结束：收尾
            if ($tag -eq "DW_TAG_compile_unit" -and $cname) {
                $cuName = $cname
                $lastWasCu = $true
            }
            elseif ($tag -eq "DW_TAG_subprogram" -and $cuName -and $null -ne $low -and $null -ne $high) {
                $size = if (($high -ge 0x08000000) -and ($high -gt $low)) { $high - $low } else { $high }
                if ($size -gt 0) {
                    if (-not $modules.ContainsKey($cuName)) { $modules[$cuName] = [int64]0 }
                    $modules[$cuName] += [int64]$size
                }
            }
            $cname = $null
            $low = $null
            $high = $null
            if ($line -match '\((DW_TAG_\w+)\)') { $tag = $Matches[1] } else { $tag = $null }
            continue
        }
        if ($line -match 'DW_AT_low_pc\s*:\s*(0x[0-9a-fA-F]+)') {
            $low = [int64]$Matches[1]
        }
        elseif ($line -match 'DW_AT_high_pc\s*:\s*(0x[0-9a-fA-F]+|\d+)') {
            $high = if ($Matches[1].StartsWith("0x")) { [int64]::Parse($Matches[1].Substring(2), [Globalization.NumberStyles]::HexNumber) } else { [int64]$Matches[1] }
        }
        elseif ($line -match 'DW_AT_name\s*:\s*(?:\(indirect string[^)]*\):\s*)?(.+?)\s*$') {
            if (-not $cname) {
                $cname = ($Matches[1] -replace '\\', '/')
                if ($cname.StartsWith("./")) { $cname = $cname.Substring(2) }
                if ($cname -match '/build-assets/') { $cname = "libgcc/" + (Split-Path -Leaf $cname) }
            }
        }
    }
    # 最后一个 DIE
    if ($tag -eq "DW_TAG_subprogram" -and $cuName -and $null -ne $low -and $null -ne $high) {
        $size = if (($high -ge 0x08000000) -and ($high -gt $low)) { $high - $low } else { $high }
        if ($size -gt 0) {
            if (-not $modules.ContainsKey($cuName)) { $modules[$cuName] = [int64]0 }
            $modules[$cuName] += [int64]$size
        }
    }

    $moduleTotal = 0
    foreach ($v in $modules.Values) { $moduleTotal += $v }
    $textSize = if ($sections.ContainsKey(".text")) { $sections[".text"].size } else { 0 }
    $textAddr = if ($sections.ContainsKey(".text")) { $sections[".text"].addr } else { [int64]0 }
    $textEnd = $textAddr + $textSize

    # ---------- 只读数据：链接脚本把 *(.rodata*) 并进 .text（只有 F103 用这套口径） ----------
    $rodataBytes = 0
    if ($Board -eq "f103" -and (Test-Path $Map)) {
        $mapLines = Get-Content $Map
        $ranges = New-Object System.Collections.ArrayList
        for ($i = 0; $i -lt $mapLines.Count; $i++) {
            $l = $mapLines[$i]
            if ($l -match '^\s+(\.rodata\S*)\s+0x([0-9a-fA-F]+)\s+0x([0-9a-fA-F]+)\s+\S+') {
                $a = [int64]::Parse($Matches[2], [Globalization.NumberStyles]::HexNumber)
                $n = [int64]::Parse($Matches[3], [Globalization.NumberStyles]::HexNumber)
                [void]$ranges.Add([pscustomobject]@{ a = $a; e = $a + $n })
            }
            elseif (($l -match '^\s+(\.rodata\S*)\s*$') -and ($i + 1 -lt $mapLines.Count)) {
                if ($mapLines[$i + 1] -match '^\s+0x([0-9a-fA-F]+)\s+0x([0-9a-fA-F]+)') {
                    $a = [int64]::Parse($Matches[1], [Globalization.NumberStyles]::HexNumber)
                    $n = [int64]::Parse($Matches[2], [Globalization.NumberStyles]::HexNumber)
                    [void]$ranges.Add([pscustomobject]@{ a = $a; e = $a + $n })
                }
            }
        }
        # 合并重叠区间（字符串常量会被链接器折叠到同一地址），只统计落在 .text 里的部分。
        $cursor = [int64]0
        foreach ($r in ($ranges | Sort-Object a)) {
            $a = [Math]::Max($r.a, $textAddr)
            $e = [Math]::Min($r.e, $textEnd)
            if ($e -le $a) { continue }
            if ($e -le $cursor) { continue }
            if ($a -gt $cursor) { $rodataBytes += $e - $a }
            else { $rodataBytes += $e - $cursor }
            $cursor = $e
        }
    }
    $unattributed = $textSize - $moduleTotal - $rodataBytes

    # ---------- 输出：人读 ----------
    $labelText = if ($Label) { $Label } else { "（未指定）" }
    $boardName = if ($Board -eq "esp32c3") { "ESP32-C3（RISC-V，ESP-IDF）" } else { "STM32F103C8T6（Cortex-M3）" }
    Write-Host "砾 固件体积报告"
    Write-Host ("  板卡     " + $boardName)
    Write-Host ("  ELF      " + $Elf)
    Write-Host ("  标签     " + $labelText)
    if ($flashLimit -gt 0) {
        $flashPct = 100.0 * $flashUsed / $flashLimit
        Write-Host ("  Flash    {0} B / {1} B（{2:N2}%），剩余 {3} B" -f $flashUsed, $flashLimit, $flashPct, ($flashLimit - $flashUsed))
    }
    else {
        Write-Host ("  Flash    {0} B" -f $flashUsed)
    }
    if ($ramLimit -gt 0) {
        $ramPct = 100.0 * $ramUsed / $ramLimit
        Write-Host ("  RAM      {0} B / {1} B（{2:N2}%），剩余 {3} B" -f $ramUsed, $ramLimit, $ramPct, ($ramLimit - $ramUsed))
    }
    else {
        Write-Host ("  RAM      {0} B 静态占用（片内 400 KB SRAM 由 IDF 动态分配，不设硬上限）" -f $ramUsed)
    }
    if ($Board -eq "esp32c3") {
        Write-Host ("  段       .flash.text {0}  .flash.rodata {1}  .flash.appdesc {2}  .iram0.text {3}" -f `
            $(if ($sections.ContainsKey(".flash.text")) { $sections[".flash.text"].size } else { 0 }), `
            $(if ($sections.ContainsKey(".flash.rodata")) { $sections[".flash.rodata"].size } else { 0 }), `
            $(if ($sections.ContainsKey(".flash.appdesc")) { $sections[".flash.appdesc"].size } else { 0 }), `
            $(if ($sections.ContainsKey(".iram0.text")) { $sections[".iram0.text"].size } else { 0 }))
        Write-Host ("  RAM 段   .dram0.data {0}  .dram0.bss {1}" -f `
            $(if ($sections.ContainsKey(".dram0.data")) { $sections[".dram0.data"].size } else { 0 }), `
            $(if ($sections.ContainsKey(".dram0.bss")) { $sections[".dram0.bss"].size } else { 0 }))
    }
    else {
        Write-Host ("  段       .isr_vector {0}  .text {1}  .ARM.exidx {2}  .data {3}（加载镜像）" -f `
            $(if ($sections.ContainsKey(".isr_vector")) { $sections[".isr_vector"].size } else { 0 }), `
            $(if ($sections.ContainsKey(".text")) { $sections[".text"].size } else { 0 }), `
            $(if ($sections.ContainsKey(".ARM.exidx")) { $sections[".ARM.exidx"].size } else { 0 }), `
            $(if ($sections.ContainsKey(".data")) { $sections[".data"].size } else { 0 }))
        Write-Host ("  RAM 段   .data {0}  .bss {1}" -f `
            $(if ($sections.ContainsKey(".data")) { $sections[".data"].size } else { 0 }), `
            $(if ($sections.ContainsKey(".bss")) { $sections[".bss"].size } else { 0 }))
        if ($stackHeadroom -gt 0) {
            Write-Host ("  主栈余量 " + $stackHeadroom + " B（_estack - _ebss，链接脚本要求 ≥ 2048 B）")
        }
    }
    Write-Host ""
    $topRam = @()
    if ($Board -eq "f103") {
        Write-Host "Flash 构成（.text 内，按来源）"
        Write-Host ("  代码（DWARF 函数）      {0} B" -f $moduleTotal)
        Write-Host ("  只读数据（.rodata*）    {0} B（其中内嵌 .jmb {1} B）" -f $rodataBytes, $appJmbBytes)
        Write-Host ("  汇编/链接器生成         {0} B" -f $unattributed)
        Write-Host ""
        Write-Host ".jmb 调试段（剥离前 / 剥离后，均不占固件 Flash）"
        if ($jmbRaw -gt 0) {
            Write-Host ("  剥离前（保留 DBG1）     {0} B" -f $jmbRaw)
            Write-Host ("  剥离后（内嵌固件）       {0} B" -f $jmbStripped)
            $dbgPct = 100.0 * $jmbDbgBytes / $jmbRaw
            Write-Host ("  调试段                  {0} B（占剥离前 {1:N1}%）" -f $jmbDbgBytes, $dbgPct)
        }
        else {
            Write-Host "  剥离前 / 调试段         未覆盖（缺 app.debug.jmb；先跑 tools\build-firmware.ps1）"
            Write-Host ("  剥离后（内嵌固件）       {0} B" -f $jmbStripped)
        }
        Write-Host ""
        Write-Host "模块贡献（代码，按 DWARF 编译单元）"
        Write-Host ("  {0,-42} {1,-12} {2,8}  {3,7}" -f "编译单元", "分组", "代码 B", "占比")
        foreach ($kv in ($modules.GetEnumerator() | Sort-Object Value -Descending)) {
            $pct = if ($textSize -gt 0) { 100.0 * $kv.Value / $textSize } else { 0 }
            Write-Host ("  {0,-42} {1,-12} {2,8}  {3,6:N1}%" -f $kv.Key, (Get-ModuleGroup $kv.Key), $kv.Value, $pct)
        }
        Write-Host ("  {0,-42} {1,-12} {2,8}" -f "合计（有调试信息的函数）", "", $moduleTotal)
        Write-Host ("  {0,-42} {1,-12} {2,8}" -f "汇编/链接器生成（无 DWARF）", "", $unattributed)
        Write-Host ""
        Write-Host "RAM 主要符号（nm）"
        $topRam = $ramSymbols.GetEnumerator() | Sort-Object Value -Descending | Select-Object -First 8
        foreach ($kv in $topRam) {
            Write-Host ("  {0,-32} {1,8} B" -f $kv.Key, $kv.Value)
        }
        $restCount = [Math]::Max(0, $ramSymbols.Count - $topRam.Count)
        $restBytes = 0
        foreach ($kv in ($ramSymbols.GetEnumerator() | Sort-Object Value -Descending | Select-Object -Skip 8)) {
            $restBytes += $kv.Value
        }
        Write-Host ("  其余 {0} 个符号 {1} B" -f $restCount, $restBytes)
        Write-Host ""
    }
    else {
        Write-Host ("内嵌 .jmb  {0} B；镜像其余部分是 ESP-IDF 组件与启动引导" -f $appJmbBytes)
        Write-Host "（ESP32-C3 侧暂不按编译单元拆分体积，模块归因留到 LI053 再谈）"
        Write-Host ""
    }

    # ---------- 快照 ----------
    $sectionSizes = [ordered]@{}
    foreach ($k in $sections.Keys) { $sectionSizes[$k] = $sections[$k].size }
    $snapshot = [ordered]@{
        schema = "jishi.size/1"
        board = $Board
        generated = (Get-Date -Format "yyyy-MM-dd")
        label = $labelText
        flash = [ordered]@{ used = $flashUsed; limit = $flashLimit }
        ram = [ordered]@{ used = $ramUsed; limit = $ramLimit; stack_headroom = $stackHeadroom }
        sections = $sectionSizes
    }
    if ($Board -eq "f103") {
        $snapshot.text = [ordered]@{ code = $moduleTotal; rodata = $rodataBytes; other = $unattributed; app_jmb = $appJmbBytes }
        $snapshot.jmb_debug = [ordered]@{
            stripped = $jmbStripped
            raw = $jmbRaw
            section = $(if ($jmbDbgBytes -ge 0) { $jmbDbgBytes } else { $null })
        }
        $snapshot.modules = $modules
        $snapshot.ram_symbols = $ramSymbols
    }
    else {
        $snapshot.text = [ordered]@{ app_jmb = $appJmbBytes }
    }
    function Write-JsonFile([string]$path, $obj) {
        $json = ($obj | ConvertTo-Json -Depth 8) -replace "`r`n", "`n"
        $dir = Split-Path -Parent $path
        if ($dir -and -not (Test-Path $dir)) { New-Item -ItemType Directory -Force -Path $dir | Out-Null }
        [System.IO.File]::WriteAllText((Join-Path $root $path), $json + "`n", (New-Object System.Text.UTF8Encoding($false)))
    }

    if ($WriteBaseline) {
        Write-JsonFile $Baseline $snapshot
        Write-Host ("已写基线：" + $Baseline)
    }
    else {
        Write-JsonFile $OutJson $snapshot
        Write-Host ("快照：" + $OutJson)
        if (Test-Path $Baseline) {
            $before = Get-Content $Baseline -Raw -Encoding UTF8 | ConvertFrom-Json
            Write-Host ""
            Write-Host ("基线对比（" + $Baseline + "）")
            Write-Host ("  {0,-34} {1,9} {2,9} {3,9}" -f "项目", "本次", "基线", "增减")
            if ($before.board -and ($before.board -ne $Board)) {
                Write-Host ("  ！基线板卡是 " + $before.board + "，与本次 " + $Board + " 不一致，先重写基线")
            }
            Write-Host ("  {0,-34} {1,9} {2,9} {3,9}" -f "Flash 整包", $flashUsed, $before.flash.used, (Format-Delta $flashUsed $before.flash.used))
            Write-Host ("  {0,-34} {1,9} {2,9} {3,9}" -f "RAM 实际占用", $ramUsed, $before.ram.used, (Format-Delta $ramUsed $before.ram.used))
            if ($before.text -and ($null -ne $before.text.code)) {
                Write-Host ("  {0,-34} {1,9} {2,9} {3,9}" -f "代码（DWARF 函数）", $moduleTotal, $before.text.code, (Format-Delta $moduleTotal $before.text.code))
                Write-Host ("  {0,-34} {1,9} {2,9} {3,9}" -f "只读数据（.rodata*）", $rodataBytes, $before.text.rodata, (Format-Delta $rodataBytes $before.text.rodata))
            }
            if ($before.text -and ($null -ne $before.text.app_jmb)) {
                Write-Host ("  {0,-34} {1,9} {2,9} {3,9}" -f "内嵌 .jmb", $appJmbBytes, $before.text.app_jmb, (Format-Delta $appJmbBytes $before.text.app_jmb))
            }
            if ($before.jmb_debug -and $jmbRaw -gt 0) {
                $oldRaw = if ($null -ne $before.jmb_debug.raw) { [int64]$before.jmb_debug.raw } else { [int64]0 }
                Write-Host ("  {0,-34} {1,9} {2,9} {3,9}" -f ".jmb 剥离前", $jmbRaw, $oldRaw, (Format-Delta $jmbRaw $oldRaw))
                Write-Host ("  {0,-34} {1,9} {2,9} {3,9}" -f ".jmb 调试段", $jmbDbgBytes, ([int64]$oldRaw - [int64]$before.jmb_debug.stripped), (Format-Delta $jmbDbgBytes ([int64]$oldRaw - [int64]$before.jmb_debug.stripped)))
            }
            $beforeModules = @{}
            if ($before.modules) {
                foreach ($p in $before.modules.PSObject.Properties) { $beforeModules[$p.Name] = [int64]$p.Value }
            }
            $allModules = @{}
            foreach ($k in $modules.Keys) { $allModules[$k] = $modules[$k] }
            foreach ($k in $beforeModules.Keys) {
                if (-not $allModules.ContainsKey($k)) { $allModules[$k] = [int64]0 }
            }
            foreach ($kv in ($allModules.GetEnumerator() | Sort-Object Value -Descending)) {
                $old = if ($beforeModules.ContainsKey($kv.Key)) { $beforeModules[$kv.Key] } else { [int64]0 }
                Write-Host ("  {0,-34} {1,9} {2,9} {3,9}" -f ("代码 " + $kv.Key), $kv.Value, $old, (Format-Delta $kv.Value $old))
            }
            $beforeRam = @{}
            if ($before.ram_symbols) {
                foreach ($p in $before.ram_symbols.PSObject.Properties) { $beforeRam[$p.Name] = [int64]$p.Value }
            }
            foreach ($kv in $topRam) {
                $old = if ($beforeRam.ContainsKey($kv.Key)) { $beforeRam[$kv.Key] } else { [int64]0 }
                Write-Host ("  {0,-34} {1,9} {2,9} {3,9}" -f ("RAM " + $kv.Key), $kv.Value, $old, (Format-Delta $kv.Value $old))
            }
        }
        else {
            Write-Host ("（还没有基线；运行 tools\size-report.ps1 -WriteBaseline 生成 " + $Baseline + "）")
        }
    }
}
finally {
    Pop-Location
}
