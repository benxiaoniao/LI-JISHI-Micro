# 包（H4 最小可用切分）回归：源码包 + 单 .jmb。
# 所有夹具都建在 $env:TEMP 下的临时目录，跑完删除，不污染仓库。
$ErrorActionPreference = "Continue"
$root = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot "toolchains.ps1")
$micc = Join-Path $root ("compiler/target/release/micc" + $ExeSuffix)
$jmrun = Join-Path $root ("build/jmrun" + $ExeSuffix)

Push-Location $root
try {
    if (-not (Test-Path $micc)) { throw "先运行 tools/build.ps1" }
    if (-not (Test-Path $jmrun)) { throw "先运行 tools/build.ps1（缺 build/jmrun）" }

    $sandbox = Join-Path ([IO.Path]::GetTempPath()) ("li-pack-" + [guid]::NewGuid().ToString("N").Substring(0, 8))
    New-Item -ItemType Directory -Path $sandbox | Out-Null
    $script:fail = 0
    $script:total = 0
    $script:skip = 0

    # 写一个包：砾包.toml + 主.jsh。故意带 UTF-8 BOM，顺带覆盖 BOM 处理。
    function New-Pkg([string]$dir, [string]$toml, [string]$src) {
        New-Item -ItemType Directory -Path $dir -Force | Out-Null
        $enc = New-Object System.Text.UTF8Encoding($true)
        [IO.File]::WriteAllText((Join-Path $dir "砾包.toml"), $toml, $enc)
        [IO.File]::WriteAllText((Join-Path $dir "主.jsh"), $src, $enc)
    }

    function Invoke-Pack([string]$dir, [switch]$Offline) {
        if ($Offline) {
            $o = (& $micc pack --目录 $dir --离线 2>&1 | Out-String)
        }
        else {
            $o = (& $micc pack --目录 $dir 2>&1 | Out-String)
        }
        return @{ code = $LASTEXITCODE; out = $o }
    }

    function Check([string]$name, [bool]$ok, [string]$detail) {
        $script:total++
        if ($ok) {
            Write-Host ("[通过] " + $name)
        }
        else {
            Write-Host ("[不通过] " + $name)
            if ($detail) { Write-Host $detail }
            $script:fail++
        }
    }

    function Check-Error([string]$name, $r, [string]$code, [string]$needle) {
        $ok = ($r.code -ne 0) -and ($r.out -match [regex]::Escape($code)) -and $r.out.Contains($needle)
        Check $name $ok ("期望 " + $code + " 且包含「" + $needle + "」，实际退出码 " + $r.code + "：`n" + $r.out)
    }

    function Run-Jmb([string]$jmb) {
        if (-not (Test-Path $jmb)) { return "<缺少 jmb>" }
        $o = (& $jmrun $jmb 2>&1 | Out-String).TrimEnd()
        return ($o -replace "`r`n", "`n")
    }

    # ---------- 1. 单包 ----------
    $d = Join-Path $sandbox "单包"
    $toml = @"
[包]
名字 = "单包"
版本 = "1.0.0"
"@
    $src = @"
打印("单包", 1 + 2)
"@
    New-Pkg $d $toml $src
    $r = Invoke-Pack $d
    $jmb = Join-Path $d "单包.jmb"
    $out = Run-Jmb $jmb
    Check "单包：打包并运行" (($r.code -eq 0) -and ($out -eq "单包 3") -and (Test-Path $jmb)) ($r.out + "`n实际输出：" + $out)

    # ---------- 2. 双包依赖 ----------
    $root2 = Join-Path $sandbox "双包"
    $tool = Join-Path $root2 "工具"
    $app = Join-Path $root2 "应用"
    $toml = @"
[包]
名字 = "工具"
版本 = "0.1.0"

[导出]
名字 = ["加一", "问候"]
"@
    $src = @"
函数 加一(数)：
    返回 数 + 1

函数 问候(名)：
    返回 "你好，" + 名

令 内部 = 99
"@
    New-Pkg $tool $toml $src
    $toml = @"
[包]
名字 = "应用"
版本 = "1.0.0"

[依赖]
工具 = { 路径 = "../工具", 版本 = "^0.1.0" }
"@
    $src = @"
令 结果 = 工具.加一(41)
打印(工具.问候("砾"))
打印(结果)
"@
    New-Pkg $app $toml $src
    $r = Invoke-Pack $app
    $out = Run-Jmb (Join-Path $app "应用.jmb")
    Check "双包依赖：源码级合并并运行" (($r.code -eq 0) -and ($out -eq "你好，砾`n42") -and $r.out.Contains("共 1 个")) ($r.out + "`n实际输出：" + $out)

    # ---------- 3. 同名字共存（不同包同名，不串） ----------
    $root3 = Join-Path $sandbox "同名"
    $toml = @"
[包]
名字 = "甲"
版本 = "1.0.0"

[导出]
名字 = ["名字"]
"@
    $src = @"
函数 名字()：
    返回 "甲"
"@
    New-Pkg (Join-Path $root3 "甲") $toml $src
    $toml = @"
[包]
名字 = "乙"
版本 = "1.0.0"

[导出]
名字 = ["名字"]
"@
    $src = @"
函数 名字()：
    返回 "乙"
"@
    New-Pkg (Join-Path $root3 "乙") $toml $src
    $toml = @"
[包]
名字 = "应用"
版本 = "1.0.0"

[依赖]
甲 = { 路径 = "../甲", 版本 = "*" }
乙 = { 路径 = "../乙", 版本 = "*" }
"@
    $src = @"
打印(甲.名字(), 乙.名字())
"@
    New-Pkg (Join-Path $root3 "应用") $toml $src
    $r = Invoke-Pack (Join-Path $root3 "应用")
    $out = Run-Jmb (Join-Path $root3 "应用/应用.jmb")
    Check "同名函数在不同包内共存" (($r.code -eq 0) -and ($out -eq "甲 乙")) ($r.out + "`n实际输出：" + $out)

    # ---------- 3b. 跨包类型导出（LI016）：类/枚举显式写 [导出] 类型 ----------
    $rootTypes = Join-Path $sandbox "类型导出"
    $typeLib = Join-Path $rootTypes "类型库"
    $toml = @"
[包]
名字 = "类型库"
版本 = "1.0.0"

[导出]
名字 = ["描述"]
类型 = ["计数器", "状态"]
"@
    $libSrc = @"
类 计数器:
    令 值 = 0
    函数 初始化(起点):
        本.值 = 起点
    函数 加(n):
        本.值 = 本.值 + n
        返回 本.值
    函数 读():
        返回 本.值

枚举 状态:
    空闲
    运行

函数 描述():
    返回 "库"
"@
    New-Pkg $typeLib $toml $libSrc
    $typeApp = Join-Path $rootTypes "应用"
    $toml = @"
[包]
名字 = "应用"
版本 = "1.0.0"

[依赖]
类型库 = { 路径 = "../类型库", 版本 = "^1.0.0" }
"@
    $src = @"
函数 使用(c: 类型库.计数器) -> 整数:
    返回 c.读()

令 c = 新建 类型库.计数器(10)
打印("新建:", 使用(c))
打印("加:", c.加(5))

令 s = 类型库.状态.运行
打印("枚举:", s)

匹配 s:
    情形 类型库.状态.空闲:
        打印("匹配:空闲")
    情形 类型库.状态.运行:
        打印("匹配:运行")
    情形 其他:
        打印("匹配:其他")
"@
    New-Pkg $typeApp $toml $src
    $o = (& $micc pack --目录 $typeApp --strict-type 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $out = Run-Jmb (Join-Path $typeApp "应用.jmb")
    $expect = "新建: 10`n加: 15`n枚举: 1`n匹配:运行"
    Check "跨包类型：新建类 + 枚举 + 跨包类型标注（--strict-type）" (($code -eq 0) -and ($out -eq $expect)) ($o + "`n实际输出：" + $out)

    # LI017：默认公开 —— 没写 [导出] 也能跨包用类/枚举/函数
    $pubLib = Join-Path $rootTypes "公开库"
    $toml = @"
[包]
名字 = "公开库"
版本 = "1.0.0"
"@
    New-Pkg $pubLib $toml $libSrc
    $pubApp = Join-Path $rootTypes "公开应用"
    $toml = @"
[包]
名字 = "公开应用"
版本 = "1.0.0"

[依赖]
公开库 = { 路径 = "../公开库", 版本 = "^1.0.0" }
"@
    $src = @"
令 c = 新建 公开库.计数器(3)
打印("默认公开:", c.读(), 公开库.状态.运行, 公开库.描述())
"@
    New-Pkg $pubApp $toml $src
    $r = Invoke-Pack $pubApp
    $out = Run-Jmb (Join-Path $pubApp "公开应用.jmb")
    Check "默认公开：没写 [导出] 的类/枚举/函数可跨包" (($r.code -eq 0) -and ($out -eq "默认公开: 3 1 库")) ($r.out + "`n实际输出：" + $out)

    # LI017：私有类/枚举/函数/令 一律不能跨包
    $privLib = Join-Path $rootTypes "私有库"
    $toml = @"
[包]
名字 = "私有库"
版本 = "1.0.0"
"@
    $privSrc = @"
类 公开类:
    令 值 = 0

私有 类 隐藏类:
    令 值 = 0

私有 枚举 隐藏状态:
    甲
    乙

私有 函数 内部():
    返回 1

私有 令 秘密 = 42
"@
    New-Pkg $privLib $toml $privSrc
    $privCases = @(
        @{ name = "私有类"; src = "令 c = 新建 私有库.隐藏类()" },
        @{ name = "私有枚举"; src = "打印(私有库.隐藏状态.甲)" },
        @{ name = "私有函数"; src = "打印(私有库.内部())" },
        @{ name = "私有令"; src = "打印(私有库.秘密)" }
    )
    foreach ($case in $privCases) {
        $d = Join-Path $rootTypes ("私有应用-" + $case.name)
        $toml = @"
[包]
名字 = "私有应用"
版本 = "1.0.0"

[依赖]
私有库 = { 路径 = "../私有库", 版本 = "^1.0.0" }
"@
        New-Pkg $d $toml $case.src
        $r = Invoke-Pack $d
        Check-Error ($case.name + "不能跨包：E128") $r "E128" "私有声明"
    }

    # 私有声明写进 [导出]：E144
    $conflict = Join-Path $rootTypes "冲突库"
    $toml = @"
[包]
名字 = "冲突库"
版本 = "1.0.0"

[导出]
名字 = ["内部"]
类型 = ["隐藏类"]
"@
    New-Pkg $conflict $toml $privSrc
    $conflictApp = Join-Path $rootTypes "冲突应用"
    $toml = @"
[包]
名字 = "冲突应用"
版本 = "1.0.0"

[依赖]
冲突库 = { 路径 = "../冲突库", 版本 = "^1.0.0" }
"@
    New-Pkg $conflictApp $toml '打印("x")'
    $r = Invoke-Pack $conflictApp
    Check-Error "私有声明写进 [导出]：E144" $r "E144" "私有"

    # 接口清单：默认公开的类型/函数入清单，私有声明不入
    $o = (& $micc interface --目录 $pubLib 2>&1 | Out-String)
    $pubIf = Join-Path $pubLib "接口.toml"
    $pubText = if (Test-Path $pubIf) { [IO.File]::ReadAllText($pubIf) } else { "" }
    Check "interface：默认公开的类/枚举/函数都列出" (($LASTEXITCODE -eq 0) -and $pubText.Contains("[类.计数器]") -and $pubText.Contains("[枚举.状态]") -and $pubText.Contains("描述 = 0")) ($o + "`n" + $pubText)

    $o = (& $micc interface --目录 $privLib 2>&1 | Out-String)
    $privIf = Join-Path $privLib "接口.toml"
    $privText = if (Test-Path $privIf) { [IO.File]::ReadAllText($privIf) } else { "" }
    $privOk = ($LASTEXITCODE -eq 0) -and $privText.Contains("[类.公开类]") -and
              (-not $privText.Contains("隐藏类")) -and (-not $privText.Contains("隐藏状态")) -and
              (-not $privText.Contains("内部")) -and (-not $privText.Contains("秘密"))
    Check "interface：私有类/枚举/函数不入清单" $privOk ($o + "`n" + $privText)

    # LI018：标准库模块（导入 文本）不需要写进 [包] 原生
    $stdLib = Join-Path $rootTypes "标准库包"
    $toml = @"
[包]
名字 = "标准库包"
版本 = "1.0.0"
"@
    New-Pkg $stdLib $toml @"
导入 文本

函数 首字(s):
    返回 子串(s, 0, 1)
"@
    $stdApp = Join-Path $rootTypes "标准库应用"
    $toml = @"
[包]
名字 = "标准库应用"
版本 = "1.0.0"

[依赖]
标准库包 = { 路径 = "../标准库包", 版本 = "^1.0.0" }
"@
    New-Pkg $stdApp $toml '打印(标准库包.首字("砾石"))'
    $r = Invoke-Pack $stdApp
    $out = Run-Jmb (Join-Path $stdApp "标准库应用.jmb")
    Check "标准库模块：导入 文本 不需要 [包] 原生" (($r.code -eq 0) -and ($out -eq "砾")) ($r.out + "`n实际输出：" + $out)

    # 类名不能当值用
    $valApp = Join-Path $rootTypes "值引用应用"
    $toml = @"
[包]
名字 = "值引用应用"
版本 = "1.0.0"

[依赖]
类型库 = { 路径 = "../类型库", 版本 = "^1.0.0" }
"@
    New-Pkg $valApp $toml "令 c = 类型库.计数器"
    $r = Invoke-Pack $valApp
    Check-Error "类名当值用：E128 提示改用 新建" $r "E128" "不能当值用"

    # 接口清单：类 / 字段 / 方法 / 枚举；归档 verify 对照类表
    $o = (& $micc interface --目录 $typeLib 2>&1 | Out-String)
    $ifPath = Join-Path $typeLib "接口.toml"
    $ifText = if (Test-Path $ifPath) { [IO.File]::ReadAllText($ifPath) } else { "" }
    $ifOk = ($LASTEXITCODE -eq 0) -and $ifText.Contains("[类.计数器]") -and
            $ifText.Contains('字段 = ["值"]') -and
            $ifText.Contains('方法 = ["初始化/1", "加/1", "读/0"]') -and
            $ifText.Contains("[枚举.状态]") -and $ifText.Contains('成员 = ["空闲", "运行"]')
    Check "interface：表达类/字段/方法与枚举" $ifOk ($o + "`n" + $ifText)

    & $micc pack --目录 $typeLib --归档 | Out-Null
    $typeZip = Join-Path $typeLib "类型库-1.0.0.zip"
    $v = (& $micc verify $typeZip 2>&1 | Out-String)
    Check "verify 归档：接口里的类/方法对照类表通过" (($LASTEXITCODE -eq 0) -and $v.Contains("校验通过")) $v

    $badIface = $ifText -replace "加/1", "加/2"
    [IO.File]::WriteAllText($ifPath, $badIface, (New-Object System.Text.UTF8Encoding($false)))
    $v = (& $micc verify $typeLib 2>&1 | Out-String)
    $code = $LASTEXITCODE
    Check-Error "接口方法参数个数不符：E137" @{ code = $code; out = $v } "E137" "参数个数不符"

    & $micc interface --目录 $typeLib | Out-Null
    $v = (& $micc verify $typeLib 2>&1 | Out-String)
    Check "重新生成接口后类校验恢复通过" (($LASTEXITCODE -eq 0) -and $v.Contains("校验通过")) $v

    # ---------- 4. 菱形依赖（基础只装一份） ----------
    $root4 = Join-Path $sandbox "菱形"
    $toml = @"
[包]
名字 = "基础"
版本 = "1.2.3"

[导出]
名字 = ["值"]
"@
    $src = @"
函数 值()：
    返回 7
"@
    New-Pkg (Join-Path $root4 "基础") $toml $src
    foreach ($side in @("左", "右")) {
        $toml = @"
[包]
名字 = "$side"
版本 = "1.0.0"

[依赖]
基础 = { 路径 = "../基础", 版本 = "^1.2.0" }

[导出]
名字 = ["取"]
"@
        $src = @"
函数 取()：
    返回 基础.值()
"@
        New-Pkg (Join-Path $root4 $side) $toml $src
    }
    $toml = @"
[包]
名字 = "应用"
版本 = "1.0.0"

[依赖]
左 = { 路径 = "../左", 版本 = "^1.0.0" }
右 = { 路径 = "../右", 版本 = "^1.0.0" }
"@
    $src = @"
打印(左.取(), 右.取())
"@
    New-Pkg (Join-Path $root4 "应用") $toml $src
    $r = Invoke-Pack (Join-Path $root4 "应用")
    $out = Run-Jmb (Join-Path $root4 "应用/应用.jmb")
    Check "菱形依赖：基础只解析一份（共 3 个）" (($r.code -eq 0) -and $r.out.Contains("共 3 个") -and ($out -eq "7 7")) ($r.out + "`n实际输出：" + $out)

    # ---------- 5. 名字表接近上限 ----------
    $root5 = Join-Path $sandbox "名字表接近"
    $toml = @"
[包]
名字 = "工具"
版本 = "1.0.0"
"@
    $sb = New-Object System.Text.StringBuilder
    for ($i = 1; $i -le 240; $i++) {
        [void]$sb.AppendLine("令 g" + $i.ToString("000") + " = 1")
    }
    New-Pkg (Join-Path $root5 "工具") $toml $sb.ToString()
    $toml = @"
[包]
名字 = "应用"
版本 = "1.0.0"

[依赖]
工具 = { 路径 = "../工具", 版本 = "^1.0.0" }
"@
    $src = @"
打印("接近上限")
"@
    New-Pkg (Join-Path $root5 "应用") $toml $src
    $r = Invoke-Pack (Join-Path $root5 "应用")
    $m = [regex]::Match($r.out, "名字表：(\d+) / 255")
    $n = if ($m.Success) { [int]$m.Groups[1].Value } else { 0 }
    Check ("名字表接近上限：" + $n + " / 255 仍可打包") (($r.code -eq 0) -and ($n -ge 200) -and ($n -le 255)) $r.out

    # ---------- 6. 名字表超过 255（E124 并指出占用最多的包） ----------
    $root6 = Join-Path $sandbox "名字表超限"
    $toml = @"
[包]
名字 = "工具"
版本 = "1.0.0"
"@
    $sb = New-Object System.Text.StringBuilder
    for ($i = 1; $i -le 260; $i++) {
        [void]$sb.AppendLine("令 g" + $i.ToString("000") + " = 1")
    }
    New-Pkg (Join-Path $root6 "工具") $toml $sb.ToString()
    $toml = @"
[包]
名字 = "应用"
版本 = "1.0.0"

[依赖]
工具 = { 路径 = "../工具", 版本 = "^1.0.0" }
"@
    New-Pkg (Join-Path $root6 "应用") $toml $src
    $r = Invoke-Pack (Join-Path $root6 "应用")
    Check-Error "名字表超限：E124 + 占用最多的包" $r "E124" "占用最多的是：工具"

    # ---------- 7. native ABI 不一致（拒绝） ----------
    $root7 = Join-Path $sandbox "ABI"
    $tomlBad = @"
[包]
名字 = "工具"
版本 = "1.0.0"
原生ABI = 3
"@
    $src = @"
令 值 = 1
"@
    New-Pkg (Join-Path $root7 "工具") $tomlBad $src
    $toml = @"
[包]
名字 = "应用"
版本 = "1.0.0"

[依赖]
工具 = { 路径 = "../工具", 版本 = "^1.0.0" }
"@
    New-Pkg (Join-Path $root7 "应用") $toml $src
    $r = Invoke-Pack (Join-Path $root7 "应用")
    Check-Error "native ABI 不一致：E129 拒绝" $r "E129" "ABI"

    # ---------- 7.1 install 阶段 ABI 校验（LI022） ----------
    $io = (& $micc install --目录 (Join-Path $root7 "应用") 2>&1 | Out-String)
    Check-Error "install：路径依赖 ABI 不一致 → E129" @{ code = $LASTEXITCODE; out = $io } "E129" "ABI"

    # 先按 ABI 2 正常安装，再把缓存里的清单改成 ABI 3，离线校验必须拒绝
    $root7b = Join-Path $sandbox "ABI-offline"
    $tomlOk = @"
[包]
名字 = "工具"
版本 = "1.0.0"
原生ABI = 2
"@
    New-Pkg (Join-Path $root7b "工具") $tomlOk $src
    New-Pkg (Join-Path $root7b "应用") $toml $src
    $app7b = Join-Path $root7b "应用"
    $io = (& $micc install --目录 $app7b 2>&1 | Out-String)
    $installed7b = ($LASTEXITCODE -eq 0)
    Check "install：ABI 2 正常安装" $installed7b $io
    if ($installed7b) {
        $cached7b = Join-Path $app7b ".砾/包/工具-1.0.0/砾包.toml"
        [IO.File]::WriteAllText($cached7b, $tomlBad, (New-Object System.Text.UTF8Encoding($true)))
        $io = (& $micc install --目录 $app7b --离线 2>&1 | Out-String)
        Check-Error "install --离线：缓存 ABI 不一致 → E129" @{ code = $LASTEXITCODE; out = $io } "E129" "ABI"
    }
    else {
        Check-Error "install --离线：缓存 ABI 不一致 → E129" @{ code = 1; out = $io } "E129" "ABI"
    }

    # ---------- 8. native 需求并集（依赖声明的模块对根包生效） ----------
    $root8 = Join-Path $sandbox "原生并集"
    $toml = @"
[包]
名字 = "工具"
版本 = "1.0.0"
原生 = ["引脚"]
"@
    $src = @"
导入 引脚

函数 亮()：
    引脚写(13, 0)
"@
    New-Pkg (Join-Path $root8 "工具") $toml $src
    $toml = @"
[包]
名字 = "应用"
版本 = "1.0.0"

[依赖]
工具 = { 路径 = "../工具", 版本 = "^1.0.0" }
"@
    $src = @"
打印("native 并集")
"@
    New-Pkg (Join-Path $root8 "应用") $toml $src
    $r = Invoke-Pack (Join-Path $root8 "应用")
    Check "native 并集：依赖声明的模块被合并" (($r.code -eq 0) -and $r.out.Contains("原生并集：引脚")) $r.out

    # ---------- LI078：包级按板门禁 ----------
    $rootB = Join-Path $sandbox "按板打包"
    $bToml = @"
[包]
名字 = "蓝牙工具"
版本 = "1.0.0"
原生 = ["蓝牙"]
"@
    $bSrc = @"
导入 蓝牙
打印("x")
"@
    $bDir = Join-Path $rootB "普通"
    New-Pkg $bDir $bToml $bSrc
    $o = (& $micc pack --目录 $bDir 2>&1 | Out-String)
    Check "按板：不写 --板 时行为不变（通用字节码）" ($LASTEXITCODE -eq 0) $o
    $o = (& $micc pack --目录 $bDir --板 f103 2>&1 | Out-String)
    Check-Error "按板：--板 f103 → E154" @{ code = $LASTEXITCODE; out = $o } "E154" "蓝牙"
    $o = (& $micc pack --目录 $bDir --板 esp32c3 2>&1 | Out-String)
    Check "按板：--板 esp32c3 通过" ($LASTEXITCODE -eq 0) $o

    $c3Toml = @"
[包]
名字 = "蓝牙工具"
版本 = "1.0.0"
原生 = ["蓝牙"]
目标板 = ["esp32c3"]
"@
    $c3Dir = Join-Path $rootB "声明c3"
    New-Pkg $c3Dir $c3Toml $bSrc
    $o = (& $micc pack --目录 $c3Dir 2>&1 | Out-String)
    Check "目标板：声明的板校验通过（不写 --板）" ($LASTEXITCODE -eq 0) $o
    $o = (& $micc pack --目录 $c3Dir --板 f103 2>&1 | Out-String)
    Check-Error "目标板：--板 不在声明里 → E125" @{ code = $LASTEXITCODE; out = $o } "E125" "不含"

    $badToml = @"
[包]
名字 = "蓝牙工具"
版本 = "1.0.0"
原生 = ["蓝牙"]
目标板 = ["host", "f103"]
"@
    $badDir = Join-Path $rootB "声明错"
    New-Pkg $badDir $badToml $bSrc
    $o = (& $micc pack --目录 $badDir 2>&1 | Out-String)
    Check-Error "目标板：声明的板不支持导入 → E154" @{ code = $LASTEXITCODE; out = $o } "E154" "主机"

    $unkToml = @"
[包]
名字 = "甲"
版本 = "1.0.0"
目标板 = ["gd32"]
"@
    $unkDir = Join-Path $rootB "未知板"
    New-Pkg $unkDir $unkToml "打印(`"x`")"
    $o = (& $micc pack --目录 $unkDir 2>&1 | Out-String)
    Check-Error "目标板：未知板 → E125" @{ code = $LASTEXITCODE; out = $o } "E125" "gd32"

    # 依赖包的目标板也约束整包（声明取交集）
    $depToml = @"
[包]
名字 = "蓝牙底座"
版本 = "1.0.0"
原生 = ["蓝牙"]
目标板 = ["esp32c3"]
"@
    $depSrc = @"
导入 蓝牙

函数 已连()：
    返回 蓝牙已连接()
"@
    New-Pkg (Join-Path $rootB "底座") $depToml $depSrc
    $appToml = @"
[包]
名字 = "应用"
版本 = "1.0.0"

[依赖]
蓝牙底座 = { 路径 = "../底座", 版本 = "^1.0.0" }
"@
    $appDir = Join-Path $rootB "应用"
    New-Pkg $appDir $appToml "打印(`"app`")"
    $o = (& $micc pack --目录 $appDir --板 host 2>&1 | Out-String)
    Check-Error "目标板：依赖声明的板也约束整包 → E125" @{ code = $LASTEXITCODE; out = $o } "E125" "蓝牙底座"
    $o = (& $micc pack --目录 $appDir 2>&1 | Out-String)
    Check "目标板：依赖声明 c3 时整包按 c3 校验通过" ($LASTEXITCODE -eq 0) $o


    # ---------- 9. 依赖包顶层出现可执行语句（E127） ----------
    $root9 = Join-Path $sandbox "顶层语句"
    $toml = @"
[包]
名字 = "工具"
版本 = "1.0.0"
"@
    $src = @"
打印("我是可执行语句")
"@
    New-Pkg (Join-Path $root9 "工具") $toml $src
    $toml = @"
[包]
名字 = "应用"
版本 = "1.0.0"

[依赖]
工具 = { 路径 = "../工具", 版本 = "^1.0.0" }
"@
    $src = @"
打印("根包")
"@
    New-Pkg (Join-Path $root9 "应用") $toml $src
    $r = Invoke-Pack (Join-Path $root9 "应用")
    Check-Error "依赖包顶层可执行语句：E127" $r "E127" "依赖包"

    # ---------- 10. 引用未导出名字（E128） ----------
    $root10 = Join-Path $sandbox "未导出"
    $toml = @"
[包]
名字 = "工具"
版本 = "1.0.0"

[导出]
名字 = ["加一"]
"@
    $src = @"
函数 加一(数)：
    返回 数 + 1

令 内部 = 99
"@
    New-Pkg (Join-Path $root10 "工具") $toml $src
    $toml = @"
[包]
名字 = "应用"
版本 = "1.0.0"

[依赖]
工具 = { 路径 = "../工具", 版本 = "^1.0.0" }
"@
    $src = @"
打印(工具.内部)
"@
    New-Pkg (Join-Path $root10 "应用") $toml $src
    $r = Invoke-Pack (Join-Path $root10 "应用")
    Check-Error "引用未导出名字：E128" $r "E128" "没有导出"

    # ---------- 11. 堆预算超限（E130） ----------
    $root11 = Join-Path $sandbox "堆预算"
    $zeros = (0..254 | ForEach-Object { "0" }) -join ", "
    $sb = New-Object System.Text.StringBuilder
    foreach ($v in @("a", "b", "c", "d", "e")) {
        [void]$sb.AppendLine("令 $v = [$zeros]")
    }
    $toml = @"
[包]
名字 = "应用"
版本 = "1.0.0"
"@
    New-Pkg $root11 $toml $sb.ToString()
    $r = Invoke-Pack $root11
    Check-Error "堆预算超限：E130" $r "E130" "堆下界"

    # ---------- 12. .jmb 体积超限（E130） ----------
    $root12 = Join-Path $sandbox "字节码上限"
    $sb = New-Object System.Text.StringBuilder
    for ($i = 0; $i -lt 60; $i++) {
        [void]$sb.AppendLine('打印("abcdefghij")')
    }
    $toml = @"
[包]
名字 = "应用"
版本 = "1.0.0"
字节码上限 = 100
"@
    New-Pkg $root12 $toml $sb.ToString()
    $r = Invoke-Pack $root12
    Check-Error "字节码上限超限：E130" $r "E130" "字节码上限"

    # ---------- 13. 离线缺包（没装过，E126） ----------
    $root13 = Join-Path $sandbox "离线缺包"
    $toml = @"
[包]
名字 = "工具"
版本 = "1.0.0"
"@
    $src = @"
令 值 = 1
"@
    New-Pkg (Join-Path $root13 "工具") $toml $src
    $toml = @"
[包]
名字 = "应用"
版本 = "1.0.0"

[依赖]
工具 = { 路径 = "../工具", 版本 = "^1.0.0" }
"@
    New-Pkg (Join-Path $root13 "应用") $toml $src
    $r = Invoke-Pack (Join-Path $root13 "应用") -Offline
    Check-Error "离线缺包：E126" $r "E126" "锁文件"

    # ---------- 14. 版本冲突：单版本约束 + 来源链 ----------
    $root14 = Join-Path $sandbox "版本冲突"
    $toml = @"
[包]
名字 = "基础"
版本 = "0.1.0"
"@
    $src = @"
函数 值()：
    返回 1
"@
    New-Pkg (Join-Path $root14 "基础") $toml $src
    $toml = @"
[包]
名字 = "左"
版本 = "1.0.0"

[依赖]
基础 = { 路径 = "../基础", 版本 = "^0.1.0" }
"@
    New-Pkg (Join-Path $root14 "左") $toml $src
    $toml = @"
[包]
名字 = "右"
版本 = "1.0.0"

[依赖]
基础 = { 路径 = "../基础", 版本 = "^0.2.0" }
"@
    New-Pkg (Join-Path $root14 "右") $toml $src
    $toml = @"
[包]
名字 = "应用"
版本 = "1.0.0"

[依赖]
左 = { 路径 = "../左", 版本 = "^1.0.0" }
右 = { 路径 = "../右", 版本 = "^1.0.0" }
"@
    New-Pkg (Join-Path $root14 "应用") $toml $src
    $r = Invoke-Pack (Join-Path $root14 "应用")
    Check-Error "版本冲突：E126 + 来源链" $r "E126" "来源链"

    # ---------- 15. install + 离线打包（只读锁与缓存） ----------
    $installDir = Join-Path $root2 "应用"
    $io = (& $micc install --目录 $installDir 2>&1 | Out-String)
    $installed = ($LASTEXITCODE -eq 0) -and (Test-Path (Join-Path $installDir ".砾/锁.toml")) -and (Test-Path (Join-Path $installDir ".砾/包/工具-0.1.0/主.jsh"))
    $r = Invoke-Pack $installDir -Offline
    $out = Run-Jmb (Join-Path $installDir "应用.jmb")
    Check "install + 离线打包可运行" ($installed -and ($r.code -eq 0) -and ($r.out.Contains("离线")) -and ($out -eq "你好，砾`n42")) ($io + $r.out + "`n实际输出：" + $out)

    # ---------- 16. 离线缓存被改坏：校验拒绝 ----------
    $cached = Join-Path $installDir ".砾/包/工具-0.1.0/主.jsh"
    [IO.File]::WriteAllText($cached, "函数 加一(数)：`r`n    返回 数 + 2`r`n", (New-Object System.Text.UTF8Encoding($true)))
    $r = Invoke-Pack $installDir -Offline
    Check-Error "离线缓存被改坏：E126 校验失败" $r "E126" "校验"

    # ---------- 17. 仓库内示例包（examples/packages） ----------
    $exampleDir = Join-Path $root "examples/packages/应用"
    $exampleJmb = Join-Path $sandbox "示例.jmb"
    $o = (& $micc pack --目录 $exampleDir -o $exampleJmb 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $out = Run-Jmb $exampleJmb
    Check "仓库示例包 examples/packages：打包并运行" (($code -eq 0) -and ($out -eq "你好，砾`n42")) ($o + "`n实际输出：" + $out)

    # ---------- 17b. 标准库/集合 源码包（LI035） ----------
    $collApp = Join-Path $root "examples/packages/集合应用"
    $collJmb = Join-Path $sandbox "集合示例.jmb"
    $o = (& $micc pack --目录 $collApp -o $collJmb 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $out = Run-Jmb $collJmb
    $expectColl = @(
        "平方: [1, 4, 9, 16, 25]",
        "偶数: [2, 4]",
        "求和: 15",
        "有负数: 假",
        "全正数: 真",
        "空: [] [] 100 假 真",
        "大于阈值: [4, 5]",
        "捕获: 四不行"
    ) -join "`n"
    Check "标准库/集合：示例包打包并运行" (($code -eq 0) -and ($out -eq $expectColl)) ($o + "`n实际输出：" + $out)

    $collUse = Join-Path $sandbox "集合安装"
    $collPath = (Join-Path $root "标准库/集合") -replace '\\', '/'
    $toml = @"
[包]
名字 = "集合安装"
版本 = "1.0.0"
入口 = "主.jsh"

[依赖]
集合 = { 路径 = "$collPath", 版本 = "^0.1.0" }
"@
    $src = @"
令 数 = [1, 2, 3, 4, 5]
打印(集合.映射(数, 函数(x): x * 2))
打印(集合.归约(数, 0, 函数(a, b): a + b))
令 空表 = []
打印(集合.任意(空表, 函数(x): 真), 集合.全部(空表, 函数(x): 假))
"@
    New-Pkg $collUse $toml $src
    $io = (& $micc install --目录 $collUse 2>&1 | Out-String)
    $installOk = ($LASTEXITCODE -eq 0) -and (Test-Path (Join-Path $collUse ".砾/锁.toml"))
    $r = Invoke-Pack $collUse -Offline
    $out = Run-Jmb (Join-Path $collUse "集合安装.jmb")
    Check "标准库/集合：install 后离线打包可运行" `
        ($installOk -and ($r.code -eq 0) -and ($out -eq "[2, 4, 6, 8, 10]`n15`n假 真")) `
        ($io + $r.out + "`n实际输出：" + $out)

    # ---------- 17b-2. 标准库/JSON 源码包（LI049） ----------
    $jsonApp = Join-Path $root "examples/packages/JSON应用"
    $jsonJmb = Join-Path $sandbox "JSON示例.jmb"
    $o = (& $micc pack --目录 $jsonApp -o $jsonJmb 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $out = Run-Jmb $jsonJmb
    $expectJson = @(
        "顶层类型: 字典",
        "名字: 砾 版本: 2",
        "标签数: 2",
        "标签: 单片机 中文",
        "启用: 真 备注类型: 空",
        "比例: 1.25",
        '再编码: {"名字":"砾","版本":2,"标签":["单片机","中文"],"启用":true,"备注":null,"比例":1.25}',
        "转义后长度: 11",
        "行一",
        "行二`t制表 你好",
        '编码转义: "行一\n行二\t制表 \"引号\" \\反斜杠"',
        "捕获: JSON 解析失败：这里需要一个值（位置 6）",
        "JSON 示例结束"
    ) -join "`n"
    Check "标准库/JSON：示例包打包并运行" (($code -eq 0) -and ($out -eq $expectJson)) ($o + "`n实际输出：" + $out)

    $jsonUse = Join-Path $sandbox "JSON安装"
    $jsonPath = (Join-Path $root "标准库/JSON") -replace '\\', '/'
    $toml = @"
[包]
名字 = "JSON安装"
版本 = "1.0.0"
入口 = "主.jsh"

[依赖]
JSON = { 路径 = "$jsonPath", 版本 = "^0.1.0" }
"@
    $src = @"
令 值 = JSON.解码("\{\"甲\": [1, 2.5, true, null]\}")
打印(类型(值), 长度(值["甲"]))
打印(值["甲"][1], 值["甲"][2], 类型(值["甲"][3]))
打印(JSON.编码(值))
"@
    New-Pkg $jsonUse $toml $src
    $io = (& $micc install --目录 $jsonUse 2>&1 | Out-String)
    $installOk = ($LASTEXITCODE -eq 0) -and (Test-Path (Join-Path $jsonUse ".砾/锁.toml"))
    $r = Invoke-Pack $jsonUse -Offline
    $out = Run-Jmb (Join-Path $jsonUse "JSON安装.jmb")
    Check "标准库/JSON：install 后离线打包可运行" `
        ($installOk -and ($r.code -eq 0) -and ($out -eq "字典 4`n2.5 真 空`n{""甲"":[1,2.5,true,null]}")) `
        ($io + $r.out + "`n实际输出：" + $out)

    # ---------- 17b-3. 标准库/数学 · 随机 · 格式化 源码包（LI055） ----------
    $stdApp = Join-Path $root "examples/packages/标准库演示"
    $stdJmb = Join-Path $sandbox "标准库示例.jmb"
    $o = (& $micc pack --目录 $stdApp -o $stdJmb 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $out = Run-Jmb $stdJmb
    $expectStd = @(
        "== 数学 ==",
        "5! = 120",
        "2^10 = 1024",
        "gcd(84, 30) = 6",
        "lcm(21, 6) = 42",
        "97 质数: 真  91 质数: 假",
        "== 格式化 ==",
        "补零: 00042 07",
        "千分位: 1,234,567 0 -9,876",
        "百分比: 12.50% 67% 33.3%",
        "== 随机 ==",
        "前 5 个: [17, 98, 78, 39, 56]",
        "区间 1..6: 2 6 2",
        "重放一致: 真",
        "捕获: 阶乘只接受非负整数",
        "捕获: 百分比的分母不能为 0",
        "捕获: 区间起点不能大于终点",
        "捕获: 阶乘结果超出 29 位整数"
    ) -join "`n"
    Check "标准库/数学·随机·格式化：示例包打包并运行" (($code -eq 0) -and ($out -eq $expectStd)) ($o + "`n实际输出：" + $out)

    $stdUse = Join-Path $sandbox "数学安装"
    $mathPath = (Join-Path $root "标准库/数学") -replace '\\', '/'
    $toml = @"
[包]
名字 = "数学安装"
版本 = "1.0.0"
入口 = "主.jsh"

[依赖]
数学 = { 路径 = "$mathPath", 版本 = "^0.1.0" }
"@
    $src = @"
打印(数学.阶乘(6), 数学.整数幂(3, 4))
打印(数学.最大公约数(1071, 462), 数学.最小公倍数(4, 6))
打印(数学.质数判定(2), 数学.质数判定(9))
"@
    New-Pkg $stdUse $toml $src
    $io = (& $micc install --目录 $stdUse 2>&1 | Out-String)
    $installOk = ($LASTEXITCODE -eq 0) -and (Test-Path (Join-Path $stdUse ".砾/锁.toml"))
    $r = Invoke-Pack $stdUse -Offline
    $out = Run-Jmb (Join-Path $stdUse "数学安装.jmb")
    Check "标准库/数学：install 后离线打包可运行" `
        ($installOk -and ($r.code -eq 0) -and ($out -eq "720 81`n21 12`n真 假")) `
        ($io + $r.out + "`n实际输出：" + $out)

    # ---------- 17b-4. 标准库/日期 · 校验 · 环形缓冲 源码包（LI070） ----------
    $extApp = Join-Path $root "examples/packages/标准库扩展"
    $extJmb = Join-Path $sandbox "标准库扩展示例.jmb"
    $o = (& $micc pack --目录 $extApp -o $extJmb 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $out = Run-Jmb $extJmb
    $expectExt = @(
        "== 校验 ==",
        "CRC16(123456789): 19255 4B37",
        "砾 的校验和/异或: 69 249",
        "== 日期 ==",
        "起点: [2026, 2, 28, 8, 30, 0] 周六",
        "加一天: 2026-03-01 周日",
        "到年末: 306 天",
        "== 环形缓冲 ==",
        "压入 1 挤掉 空",
        "压入 2 挤掉 空",
        "压入 3 挤掉 空",
        "压入 4 挤掉 1",
        "压入 5 挤掉 2",
        "现有: 3 4 5 空"
    ) -join "`n"
    Check "标准库/日期·校验·环形缓冲：示例包打包并运行" (($code -eq 0) -and ($out -eq $expectExt)) ($o + "`n实际输出：" + $out)

    # ---------- 17c. 包内多文件模块（LI036） ----------
    $multiApp = Join-Path $root "examples/packages/多文件应用"
    $multiJmb = Join-Path $sandbox "多文件示例.jmb"
    $o = (& $micc pack --目录 $multiApp -o $multiJmb 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $out = Run-Jmb $multiJmb
    Check "包内多文件：同目录 + 子目录模块打包并运行" `
        (($code -eq 0) -and ($out -eq "面积: 12 27`n你好，砾！")) ($o + "`n实际输出：" + $out)

    $multiUse = Join-Path $sandbox "多文件安装"
    $multiPath = (Join-Path $root "examples/packages/多文件包") -replace '\\', '/'
    $toml = @"
[包]
名字 = "多文件安装"
版本 = "1.0.0"
入口 = "主.jsh"

[依赖]
多文件包 = { 路径 = "$multiPath", 版本 = "^1.0.0" }
"@
    $src = @"
打印(多文件包.面积(4))
打印(多文件包.问候("安装"))
"@
    New-Pkg $multiUse $toml $src
    $io = (& $micc install --目录 $multiUse 2>&1 | Out-String)
    $installOk = ($LASTEXITCODE -eq 0) -and (Test-Path (Join-Path $multiUse ".砾/包/多文件包-1.0.0/词/主.jsh"))
    $r = Invoke-Pack $multiUse -Offline
    $out = Run-Jmb (Join-Path $multiUse "多文件安装.jmb")
    Check "包内多文件：install 收子目录，离线打包可运行" `
        ($installOk -and ($r.code -eq 0) -and ($out -eq "48`n你好，安装！")) `
        ($io + $r.out + "`n实际输出：" + $out)

    $multiPkg = Join-Path $root "examples/packages/多文件包"
    $multiZip = Join-Path $sandbox "多文件包-源码.zip"
    $o = (& $micc pack --目录 $multiPkg --源码 -o $multiZip 2>&1 | Out-String)
    $code = $LASTEXITCODE
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zipNames = @()
    if (Test-Path $multiZip) {
        $z = [IO.Compression.ZipFile]::OpenRead($multiZip)
        $zipNames = @($z.Entries | ForEach-Object { $_.FullName })
        $z.Dispose()
    }
    Check "包内多文件：--源码 收子目录" `
        (($code -eq 0) -and ($zipNames -contains "数学.jsh") -and ($zipNames -contains "词/主.jsh") -and ($zipNames -contains "词/后缀.jsh")) `
        ($o + "`n归档条目：" + ($zipNames -join ", "))

    $cyc = Join-Path $sandbox "循环模块"
    $toml = @"
[包]
名字 = "循环模块"
版本 = "1.0.0"
入口 = "主.jsh"
"@
    New-Pkg $cyc $toml "导入 甲`n"
    $enc = New-Object System.Text.UTF8Encoding($false)
    [IO.File]::WriteAllText((Join-Path $cyc "甲.jsh"), "导入 乙`n函数 甲()：`n    返回 1`n", $enc)
    [IO.File]::WriteAllText((Join-Path $cyc "乙.jsh"), "导入 甲`n函数 乙()：`n    返回 2`n", $enc)
    $r = Invoke-Pack $cyc
    Check-Error "包内多文件：循环导入报 E112" $r "E112" "循环导入"

    # ---------- 18. 静态索引：按 ^ 约束挑版本（1.2.0），install 后在线/离线都可打包 ----------
    $idxRoot = Join-Path $sandbox "索引"
    $artifact = Join-Path $idxRoot "工件"
    foreach ($v in @("1.0.0", "1.2.0", "2.0.0")) {
        $toml = @"
[包]
名字 = "工具"
版本 = "$v"

[导出]
名字 = ["版本"]
"@
        $src = @"
函数 版本()：
    返回 "$v"
"@
        New-Pkg (Join-Path $artifact "工具-$v") $toml $src
    }
    function Get-PkgHash([string]$dir) {
        $o = (& $micc hash --目录 $dir 2>&1 | Out-String).Trim()
        if ($LASTEXITCODE -ne 0) { throw ("micc hash 失败：" + $o) }
        return $o
    }
    $h100 = Get-PkgHash (Join-Path $artifact "工具-1.0.0")
    $h120 = Get-PkgHash (Join-Path $artifact "工具-1.2.0")
    $h200 = Get-PkgHash (Join-Path $artifact "工具-2.0.0")
    $idxFile = Join-Path $idxRoot "砾索引.toml"
    $idxText = @"
# 静态索引夹具：来源相对本文件
索引版本 = 1

[包]
"工具@1.0.0" = { 来源 = "file:工件/工具-1.0.0", 校验 = "$h100" }
"工具@1.2.0" = { 来源 = "file:工件/工具-1.2.0", 校验 = "$h120" }
"工具@2.0.0" = { 来源 = "file:工件/工具-2.0.0", 校验 = "$h200" }
"@
    [IO.File]::WriteAllText($idxFile, $idxText, (New-Object System.Text.UTF8Encoding($false)))

    $app18 = Join-Path $idxRoot "应用"
    $toml = @"
[包]
名字 = "应用"
版本 = "1.0.0"

[依赖]
工具 = { 版本 = "^1.0.0" }
"@
    New-Pkg $app18 $toml '打印(工具.版本())'
    $io = (& $micc install --目录 $app18 --索引 $idxFile 2>&1 | Out-String)
    $installCode = $LASTEXITCODE
    $lockText = [IO.File]::ReadAllText((Join-Path $app18 ".砾/锁.toml"))
    $rOff = Invoke-Pack $app18 -Offline
    $outOff = Run-Jmb (Join-Path $app18 "应用.jmb")
    $rOn = Invoke-Pack $app18
    $outOn = Run-Jmb (Join-Path $app18 "应用.jmb")
    Check "索引：^1.0.0 选中 1.2.0，install 后在线/离线都可运行" (($installCode -eq 0) -and $lockText.Contains('版本 = "1.2.0"') -and ($rOff.code -eq 0) -and ($rOn.code -eq 0) -and ($outOff -eq "1.2.0") -and ($outOn -eq "1.2.0")) ($io + $rOff.out + $rOn.out + "`n离线输出：" + $outOff + "`n在线输出：" + $outOn)

    # ---------- 19. 静态索引：* 取最高版本（2.0.0） ----------
    $app19 = Join-Path $idxRoot "应用最大"
    $toml = @"
[包]
名字 = "应用"
版本 = "1.0.0"

[依赖]
工具 = { 版本 = "*" }
"@
    New-Pkg $app19 $toml '打印(工具.版本())'
    $io = (& $micc install --目录 $app19 --索引 $idxFile 2>&1 | Out-String)
    $installCode = $LASTEXITCODE
    $lockText = [IO.File]::ReadAllText((Join-Path $app19 ".砾/锁.toml"))
    $r = Invoke-Pack $app19 -Offline
    $out = Run-Jmb (Join-Path $app19 "应用.jmb")
    Check "索引：* 选中最高版本 2.0.0" (($installCode -eq 0) -and $lockText.Contains('版本 = "2.0.0"') -and ($r.code -eq 0) -and ($out -eq "2.0.0")) ($io + $r.out + "`n实际输出：" + $out)

    # ---------- 20. 静态索引：没有满足约束的版本（E134） ----------
    $app20 = Join-Path $idxRoot "应用缺版本"
    $toml = @"
[包]
名字 = "应用"
版本 = "1.0.0"

[依赖]
工具 = { 版本 = "^1.3.0" }
"@
    New-Pkg $app20 $toml '打印(工具.版本())'
    $io = (& $micc install --目录 $app20 --索引 $idxFile 2>&1 | Out-String)
    $installCode = $LASTEXITCODE
    Check-Error "索引：没有满足 ^1.3.0 的版本 → E134" @{ code = $installCode; out = $io } "E134" "没有满足"

    # ---------- 21. 静态索引：索引里没有这个包（E133） ----------
    $app21 = Join-Path $idxRoot "应用缺包"
    $toml = @"
[包]
名字 = "应用"
版本 = "1.0.0"

[依赖]
无此包 = { 版本 = "*" }
"@
    New-Pkg $app21 $toml '打印(1)'
    $io = (& $micc install --目录 $app21 --索引 $idxFile 2>&1 | Out-String)
    $installCode = $LASTEXITCODE
    Check-Error "索引：包不存在 → E133" @{ code = $installCode; out = $io } "E133" "索引里没有包"

    # ---------- 22. 静态索引：内容哈希不符（E136） ----------
    $badIdx = Join-Path $idxRoot "砾索引-坏校验.toml"
    $badText = @"
索引版本 = 1

[包]
"工具@1.0.0" = { 来源 = "file:工件/工具-1.0.0", 校验 = "fnv1a64:0000000000000000" }
"@
    [IO.File]::WriteAllText($badIdx, $badText, (New-Object System.Text.UTF8Encoding($false)))
    $app22 = Join-Path $idxRoot "应用坏校验"
    $toml = @"
[包]
名字 = "应用"
版本 = "1.0.0"

[依赖]
工具 = { 版本 = "1.0.0" }
"@
    New-Pkg $app22 $toml '打印(工具.版本())'
    $io = (& $micc install --目录 $app22 --索引 $badIdx 2>&1 | Out-String)
    $installCode = $LASTEXITCODE
    Check-Error "索引：哈希不符 → E136" @{ code = $installCode; out = $io } "E136" "不一致"

    # ---------- 23. HTTP 静态索引：真 curl 下载 + tar 解包 + 哈希校验 + 打包运行 ----------
    # 本机起 python -m http.server；起不来（没有 python / 没端口 / 2 秒内没就绪）就显式跳过，
    # 不拿本地目录冒充 HTTP 证据。
    $pyExe = Get-Command python -ErrorAction SilentlyContinue
    if ($null -eq $pyExe) {
        $pyExe = Get-Command python3 -ErrorAction SilentlyContinue
    }
    if ($null -eq $pyExe) {
        Write-Host "[跳过] HTTP 索引：本机没有 python，无法起静态服务"
        $script:skip++
    }
    else {
        $httpRoot = Join-Path $sandbox "http"
        $pkgSrc = Join-Path $httpRoot "工具-1.0.0"
        $toml = @"
[包]
名字 = "工具"
版本 = "1.0.0"

[导出]
名字 = ["版本"]
"@
        $srcHttp = @"
函数 版本()：
    返回 "1.0.0"
"@
        New-Pkg $pkgSrc $toml $srcHttp
        $h = Get-PkgHash $pkgSrc
        Compress-Archive -Path (Join-Path $pkgSrc "*") -DestinationPath (Join-Path $httpRoot "tool-1.0.0.zip") -Force
        $zipBytes = (Get-Item (Join-Path $httpRoot "tool-1.0.0.zip")).Length

        $port = 0
        try {
            $probe = New-Object System.Net.Sockets.TcpListener -ArgumentList @([Net.IPAddress]::Loopback, 0)
            $probe.Start()
            $port = $probe.LocalEndpoint.Port
            $probe.Stop()
        }
        catch {
            Write-Host "[跳过] HTTP 索引：挑不到空闲端口"
            $script:skip++
        }

        if ($port -gt 0) {
            $idxHttp = @"
索引版本 = 1

[包]
"工具@1.0.0" = { 来源 = "http://127.0.0.1:$port/tool-1.0.0.zip", 校验 = "$h" }
"@
            [IO.File]::WriteAllText((Join-Path $httpRoot "index.toml"), $idxHttp, (New-Object System.Text.UTF8Encoding($false)))

            $srv = $null
            try {
                $srvArgs = @{
                    FilePath = $pyExe.Source
                    ArgumentList = @("-m", "http.server", "$port", "--bind", "127.0.0.1", "--directory", $httpRoot)
                    PassThru = $true
                }
                # -WindowStyle 在 Linux/macOS 的 PowerShell 上不支持。
                if ($env:OS -eq "Windows_NT") { $srvArgs.WindowStyle = "Hidden" }
                $srv = Start-Process @srvArgs
                $ready = $false
                for ($i = 0; $i -lt 20; $i++) {
                    Start-Sleep -Milliseconds 250
                    try {
                        $c = New-Object System.Net.Sockets.TcpClient
                        $c.Connect("127.0.0.1", $port)
                        $c.Close()
                        $ready = $true
                        break
                    }
                    catch { }
                }
                if (-not $ready) {
                    Write-Host "[跳过] HTTP 索引：静态服务 2 秒内没就绪"
                    $script:skip++
                }
                else {
                    $appHttp = Join-Path $httpRoot "应用"
                    $toml = @"
[包]
名字 = "应用"
版本 = "1.0.0"

[依赖]
工具 = { 版本 = "1.0.0" }
"@
                    New-Pkg $appHttp $toml '打印(工具.版本())'
                    $savedNoProxy = $env:NO_PROXY
                    $env:NO_PROXY = "127.0.0.1,localhost"
                    $io = (& $micc install --目录 $appHttp --索引 ("http://127.0.0.1:" + $port + "/index.toml") 2>&1 | Out-String)
                    $installCode = $LASTEXITCODE
                    $env:NO_PROXY = $savedNoProxy

                    $lockFile = Join-Path $appHttp ".砾/锁.toml"
                    $lockText = if (Test-Path $lockFile) { [IO.File]::ReadAllText($lockFile) } else { "<缺少锁文件>" }
                    $cached = Join-Path $appHttp ".砾/包/工具-1.0.0/主.jsh"
                    $r = Invoke-Pack $appHttp -Offline
                    $out = Run-Jmb (Join-Path $appHttp "应用.jmb")
                    Write-Host ("[信息] HTTP 索引 1 个条目；归档 " + $zipBytes + " 字节；锁文件：" + ($lockText -replace "`r`n", " | "))
                    Check "HTTP 索引：curl 下载 + tar 解包 + 哈希校验 + 离线打包运行" (($installCode -eq 0) -and ($lockText.Contains('版本 = "1.0.0"')) -and (Test-Path $cached) -and ($r.code -eq 0) -and ($out -eq "1.0.0")) ($io + $r.out + "`n缓存存在：" + (Test-Path $cached) + "`n实际输出：" + $out + "`n锁文件：" + $lockText)
                }
            }
            finally {
                if ($srv -and -not $srv.HasExited) { Stop-Process -Id $srv.Id -Force }
            }
        }
    }

    # ---------- 19. H4b：归档（--归档）+ 二进制包 + micc verify ----------
    $arcDir = Join-Path $sandbox "归档包"
    $toml = @"
[包]
名字 = "归档包"
版本 = "1.0.0"
"@
    New-Pkg $arcDir $toml '打印("归档", 1 + 1)'
    $arcZip = Join-Path $arcDir "归档包-1.0.0.zip"
    $o = (& $micc pack --目录 $arcDir --归档 2>&1 | Out-String)
    $arcOk = ($LASTEXITCODE -eq 0) -and (Test-Path $arcZip) -and
             (Test-Path (Join-Path $arcDir "清单.toml")) -and
             (Test-Path (Join-Path $arcDir "归档包.jmb"))
    Check "归档：产出 zip + 清单.toml + 产物" $arcOk $o

    $v = (& $micc verify $arcZip 2>&1 | Out-String)
    Check "verify 归档：校验通过" (($LASTEXITCODE -eq 0) -and $v.Contains("校验通过") -and $v.Contains("fnv1a64:")) $v

    $plain = Join-Path $sandbox "归档对照.jmb"
    & $micc pack --目录 $arcDir -o $plain | Out-Null
    $same = $false
    if ((Test-Path $plain) -and (Test-Path (Join-Path $arcDir "归档包.jmb"))) {
        $a = [IO.File]::ReadAllBytes($plain)
        $b = [IO.File]::ReadAllBytes((Join-Path $arcDir "归档包.jmb"))
        $same = ($a.Length -eq $b.Length) -and ([Convert]::ToBase64String($a) -eq [Convert]::ToBase64String($b))
    }
    Check "归档内产物与不带 --归档 的 .jmb 逐字节一致" $same ""

    # 篡改产物：校验必须拦住
    $pj = Join-Path $arcDir "归档包.jmb"
    $bytes = [IO.File]::ReadAllBytes($pj)
    $bytes[$bytes.Length - 1] = $bytes[$bytes.Length - 1] -bxor 0xFF
    [IO.File]::WriteAllBytes($pj, $bytes)
    $o = (& $micc verify $arcDir 2>&1 | Out-String)
    $code = $LASTEXITCODE
    Check-Error "篡改产物：verify 目录报 E137 校验不符" @{ code = $code; out = $o } "E137" "产物校验不符"

    # 重新归档恢复，再删清单
    & $micc pack --目录 $arcDir --归档 | Out-Null
    Remove-Item (Join-Path $arcDir "清单.toml") -Force
    $o = (& $micc verify $arcDir 2>&1 | Out-String)
    $code = $LASTEXITCODE
    Check-Error "缺清单：verify 目录报 E137" @{ code = $code; out = $o } "E137" "没有"

    # 清单被改（大小不符）
    & $micc pack --目录 $arcDir --归档 | Out-Null
    $listPath = Join-Path $arcDir "清单.toml"
    $listText = [IO.File]::ReadAllText($listPath)
    $listText = $listText -replace "产物大小 = \d+", "产物大小 = 1"
    [IO.File]::WriteAllText($listPath, $listText, (New-Object System.Text.UTF8Encoding($false)))
    $o = (& $micc verify $arcDir 2>&1 | Out-String)
    $code = $LASTEXITCODE
    Check-Error "清单被改：verify 报 E137 大小不符" @{ code = $code; out = $o } "E137" "产物大小不符"

    # 二进制包：产物字段 + 预编译 .jmb，没有源码
    $binDir = Join-Path $sandbox "二进制包"
    New-Item -ItemType Directory -Path $binDir -Force | Out-Null
    $toml = @"
[包]
名字 = "二进制包"
版本 = "0.2.0"
产物 = "二进制包.jmb"

[导出]
名字 = ["加一"]
"@
    [IO.File]::WriteAllText((Join-Path $binDir "砾包.toml"), $toml, (New-Object System.Text.UTF8Encoding($true)))
    Copy-Item $plain (Join-Path $binDir "二进制包.jmb") -Force
    $o = (& $micc pack --目录 $binDir 2>&1 | Out-String)
    $code = $LASTEXITCODE
    Check-Error "二进制包不带 --归档：明确拒绝" @{ code = $code; out = $o } "E125" "二进制包"

    $o = (& $micc pack --目录 $binDir --归档 2>&1 | Out-String)
    $binZip = Join-Path $binDir "二进制包-0.2.0.zip"
    Check "二进制包 --归档：产出分发件" (($LASTEXITCODE -eq 0) -and (Test-Path $binZip)) $o
    $v = (& $micc verify $binZip 2>&1 | Out-String)
    Check "verify 二进制包：通过且标注二进制包" (($LASTEXITCODE -eq 0) -and $v.Contains("二进制包") -and $v.Contains("校验通过")) $v

    # ---------- 20. H4b：接口清单（micc interface）与导出校验 ----------
    $h4Root = Join-Path $sandbox "H4b接口"
    $libDir = Join-Path $h4Root "库"
    $toml = @"
[包]
名字 = "库"
版本 = "1.2.0"

[导出]
名字 = ["加一", "问候"]
"@
    New-Pkg $libDir $toml @"
函数 加一(数)：
    返回 数 + 1

函数 问候(名)：
    返回 "你好，" + 名
"@
    $o = (& $micc interface --目录 $libDir 2>&1 | Out-String)
    $ifPath = Join-Path $libDir "接口.toml"
    $ifText = if (Test-Path $ifPath) { [IO.File]::ReadAllText($ifPath) } else { "" }
    Check "interface：生成接口清单（函数 + 参数个数）" `
        (($LASTEXITCODE -eq 0) -and $ifText.Contains("加一 = 1") -and $ifText.Contains("问候 = 1") -and
         $ifText.Contains('包 = "库"')) ($o + "`n" + $ifText)

    & $micc pack --目录 $libDir --归档 | Out-Null
    $libZip = Join-Path $libDir "库-1.2.0.zip"
    $v = (& $micc verify $libZip 2>&1 | Out-String)
    Check "归档带上接口：verify 归档通过" (($LASTEXITCODE -eq 0) -and $v.Contains("校验通过")) $v

    # 接口说错参数个数：目录侧必须拦住（归档里仍是旧接口，不受影响）
    $badIface = $ifText -replace "加一 = 1", "加一 = 2"
    [IO.File]::WriteAllText($ifPath, $badIface, (New-Object System.Text.UTF8Encoding($false)))
    $o = (& $micc verify $libDir 2>&1 | Out-String)
    $code = $LASTEXITCODE
    Check-Error "接口参数个数不符：E137" @{ code = $code; out = $o } "E137" "参数个数不符"
    $v = (& $micc verify $libZip 2>&1 | Out-String)
    Check "归档内接口未改：zip 仍通过" (($LASTEXITCODE -eq 0) -and $v.Contains("校验通过")) $v

    # 接口列了产物里没有的函数
    [IO.File]::WriteAllText($ifPath, ($ifText -replace "问候 = 1", "不存在 = 1"), (New-Object System.Text.UTF8Encoding($false)))
    $o = (& $micc verify $libDir 2>&1 | Out-String)
    $code = $LASTEXITCODE
    Check-Error "接口列了不存在的函数：E137" @{ code = $code; out = $o } "E137" "没有这个代码对象"

    # 接口 ABI 不符
    [IO.File]::WriteAllText($ifPath, ($ifText -replace "原生ABI = 2", "原生ABI = 3"), (New-Object System.Text.UTF8Encoding($false)))
    $o = (& $micc verify $libDir 2>&1 | Out-String)
    $code = $LASTEXITCODE
    Check-Error "接口 ABI 不符：E137" @{ code = $code; out = $o } "E137" "原生ABI"

    # 复原后目录校验重新通过
    & $micc interface --目录 $libDir | Out-Null
    $v = (& $micc verify $libDir 2>&1 | Out-String)
    Check "重新生成接口后目录校验恢复通过" (($LASTEXITCODE -eq 0) -and $v.Contains("校验通过")) $v

    # ---------- 21. H4b：源码归档（pack --源码）+ 本地归档作为 install 来源 ----------
    $srcRoot = Join-Path $sandbox "H4b源码归档"
    $lib2 = Join-Path $srcRoot "库"
    $toml = @"
[包]
名字 = "库"
版本 = "1.0.0"

[导出]
名字 = ["版本"]
"@
    New-Pkg $lib2 $toml @"
函数 版本()：
    返回 "1.0.0"
"@
    # 先取目录哈希（归档里只有 砾包.toml + .jsh，解包后必须与之一致）
    $hSrc = Get-PkgHash $lib2
    $o = (& $micc pack --目录 $lib2 --源码 2>&1 | Out-String)
    $srcZip = Join-Path $lib2 "库-1.0.0-源码.zip"
    Check "源码归档：产出 <包名>-<版本>-源码.zip" (($LASTEXITCODE -eq 0) -and (Test-Path $srcZip)) $o

    $o = (& $micc verify $srcZip 2>&1 | Out-String)
    $code = $LASTEXITCODE
    Check-Error "源码归档不是产物归档：verify 明确提示" @{ code = $code; out = $o } "E137" "源码归档"

    $idx2 = Join-Path $srcRoot "砾索引.toml"
    $idx2Text = @"
索引版本 = 1

[包]
"库@1.0.0" = { 来源 = "file:库/库-1.0.0-源码.zip", 校验 = "$hSrc" }
"@
    [IO.File]::WriteAllText($idx2, $idx2Text, (New-Object System.Text.UTF8Encoding($false)))
    $app21 = Join-Path $srcRoot "应用"
    $toml = @"
[包]
名字 = "应用"
版本 = "1.0.0"

[依赖]
库 = { 版本 = "^1.0.0" }
"@
    New-Pkg $app21 $toml '打印(库.版本())'
    $io = (& $micc install --目录 $app21 --索引 $idx2 2>&1 | Out-String)
    $installed21 = ($LASTEXITCODE -eq 0) -and (Test-Path (Join-Path $app21 ".砾/包/库-1.0.0/主.jsh"))
    Check "install：索引来源指向本地源码归档（zip）" $installed21 $io

    $r = Invoke-Pack $app21 -Offline
    $out = Run-Jmb (Join-Path $app21 "应用.jmb")
    Check "本地归档安装后：离线打包运行" (($r.code -eq 0) -and ($out -eq "1.0.0")) ($r.out + "`n实际输出：" + $out)

    # 索引里的 校验 写错：解包成功但目录哈希不符，install 必须拒绝
    $badIdx = Join-Path $srcRoot "砾索引-坏校验.toml"
    [IO.File]::WriteAllText($badIdx, ($idx2Text -replace $hSrc, "fnv1a64:0000000000000000"), (New-Object System.Text.UTF8Encoding($false)))
    $app22 = Join-Path $srcRoot "应用2"
    New-Pkg $app22 $toml '打印(库.版本())'
    $o = (& $micc install --目录 $app22 --索引 $badIdx 2>&1 | Out-String)
    $code = $LASTEXITCODE
    Check-Error "归档内容与索引校验不符：install 报 E136" @{ code = $code; out = $o } "E136" "校验"

    # 归档本身被改坏：解包阶段就要拒绝
    $bytes = [IO.File]::ReadAllBytes($srcZip)
    $bytes[$bytes.Length - 30] = $bytes[$bytes.Length - 30] -bxor 0xFF
    [IO.File]::WriteAllBytes($srcZip, $bytes)
    $app23 = Join-Path $srcRoot "应用3"
    New-Pkg $app23 $toml '打印(库.版本())'
    $o = (& $micc install --目录 $app23 --索引 $idx2 2>&1 | Out-String)
    $code = $LASTEXITCODE
    Check-Error "本地归档损坏：install 报 E135 解包失败" @{ code = $code; out = $o } "E135" "解包"

    # ---------- 22. P2/N7：publish 写目录式仓库 + 静态索引 ----------
    $p2Root = Join-Path $sandbox "P2发布"
    $p2lib = Join-Path $p2Root "源包"
    $toml = @"
[包]
名字 = "工具"
版本 = "1.2.0"

[导出]
名字 = ["版本"]
"@
    New-Pkg $p2lib $toml @"
函数 版本()：
    返回 "1.2.0"
"@
    $p2repo = Join-Path $p2Root "仓库"
    $o = (& $micc publish --目录 $p2lib --仓库 $p2repo 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $p2idx = Join-Path $p2repo "砾索引.toml"
    $p2zip = Join-Path $p2repo "工具/工具-1.2.0.zip"
    $idxText = if (Test-Path $p2idx) { [IO.File]::ReadAllText($p2idx, [Text.Encoding]::UTF8) } else { "" }
    $hPub = Get-PkgHash $p2lib
    Check "publish：产出归档与索引条目" (($code -eq 0) -and (Test-Path $p2zip) -and $idxText.Contains('"工具@1.2.0"') -and $idxText.Contains($hPub) -and $idxText.Contains('来源 = "工具/工具-1.2.0.zip"')) $o

    $o = (& $micc search 工具 --索引 $p2idx 2>&1 | Out-String)
    $code = $LASTEXITCODE
    Check "search：按名字命中并打印版本/来源/校验" (($code -eq 0) -and $o.Contains("工具") -and $o.Contains("1.2.0") -and $o.Contains("工具/工具-1.2.0.zip") -and $o.Contains("fnv1a64:")) $o

    $o = (& $micc search 查无此包 --索引 $p2idx 2>&1 | Out-String)
    $code = $LASTEXITCODE
    Check "search：无匹配退出码 1" (($code -eq 1) -and $o.Contains("没有匹配的包")) ("退出码 " + $code + "：`n" + $o)

    # publish 的条目能被现有 install 直接消费
    $p2app = Join-Path $p2Root "引用方"
    $toml = @"
[包]
名字 = "引用方"
版本 = "1.0.0"

[依赖]
工具 = { 版本 = "^1.0.0" }
"@
    New-Pkg $p2app $toml '打印(工具.版本())'
    $io = (& $micc install --目录 $p2app --索引 $p2idx 2>&1 | Out-String)
    $r = Invoke-Pack $p2app -Offline
    $out = Run-Jmb (Join-Path $p2app "引用方.jmb")
    Check "publish 的条目：install --索引 后离线打包运行" (($r.code -eq 0) -and ($out -eq "1.2.0")) ($io + $r.out + "`n实际输出：" + $out)

    # 同版本重复发布：幂等（归档覆盖，索引仍 1 条）
    $o = (& $micc publish --目录 $p2lib --仓库 $p2repo 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $idxText = [IO.File]::ReadAllText($p2idx, [Text.Encoding]::UTF8)
    $n = ($idxText -split "`n" | Where-Object { $_ -match '^\s*"' }).Count
    Check "publish：同版本重复发布幂等（索引仍 1 条）" (($code -eq 0) -and ($n -eq 1)) ("条目数 " + $n + "：`n" + $o)

    # 第二个版本：索引累计 2 条，检索按版本从高到低
    $p2lib2 = Join-Path $p2Root "源包14"
    $toml = @"
[包]
名字 = "工具"
版本 = "1.4.0"

[导出]
名字 = ["版本"]
"@
    New-Pkg $p2lib2 $toml @"
函数 版本()：
    返回 "1.4.0"
"@
    $o = (& $micc publish --目录 $p2lib2 --仓库 $p2repo 2>&1 | Out-String)
    $o2 = (& $micc search 工具 --索引 $p2idx 2>&1 | Out-String)
    $idxText = [IO.File]::ReadAllText($p2idx, [Text.Encoding]::UTF8)
    $n = ($idxText -split "`n" | Where-Object { $_ -match '^\s*"' }).Count
    $i14 = $o2.IndexOf("1.4.0")
    $i12 = $o2.IndexOf("1.2.0")
    Check "publish：第二版本累加，检索高版本在前" (($n -eq 2) -and $o2.Contains("命中 2 条") -and ($i14 -ge 0) -and ($i14 -lt $i12)) ("条目数 " + $n + "：`n" + $o + $o2)

    # 二进制包不能进索引（install 消费不了）
    $p2bin = Join-Path $p2Root "二进制包"
    $toml = @"
[包]
名字 = "二进制包"
版本 = "1.0.0"
产物 = "二进制包.jmb"
"@
    New-Pkg $p2bin $toml '打印("x")'
    $o = (& $micc publish --目录 $p2bin --仓库 $p2repo 2>&1 | Out-String)
    $code = $LASTEXITCODE
    Check-Error "publish：二进制包明确拒绝（E138）" @{ code = $code; out = $o } "E138" "二进制包"

    # HTTP 索引只读：发布必须拒绝
    $o = (& $micc publish --目录 $p2lib --索引 "https://example.com/li/砾索引.toml" 2>&1 | Out-String)
    $code = $LASTEXITCODE
    Check-Error "publish：HTTP 索引拒绝（E138）" @{ code = $code; out = $o } "E138" "HTTP"

    # 只给 --索引（不给 --仓库）：仓库取索引所在目录
    $p2repo2 = Join-Path $p2Root "仓库2"
    New-Item -ItemType Directory -Path $p2repo2 -Force | Out-Null
    $p2idx2 = Join-Path $p2repo2 "砾索引.toml"
    $o = (& $micc publish --目录 $p2lib --索引 $p2idx2 2>&1 | Out-String)
    $code = $LASTEXITCODE
    Check "publish：只给 --索引 时仓库取索引所在目录" (($code -eq 0) -and (Test-Path (Join-Path $p2repo2 "工具/工具-1.2.0.zip"))) $o

    # ---------- 26. 索引签名与撤销（LI026） ----------
    # 用系统 ssh-keygen 签/验（不自造密码学）；撤销靠 allowed_signers 的 @revoked。
    $ssh = Get-Command ssh-keygen -ErrorAction SilentlyContinue
    if ($null -eq $ssh) {
        Write-Host "[跳过] 索引签名：本机没有 ssh-keygen"
        $script:skip++
    }
    else {
        $signRoot = Join-Path $sandbox "sign"
        New-Item -ItemType Directory -Path $signRoot -Force | Out-Null
        $key = Join-Path $signRoot "key"
        # 空口令：PowerShell 5.1 会把 -N '' 当成缺参数（于是交互式提问，CI 上会挂住），
        # 必须写成 '""'；pwsh 6+ 则正好相反，'' 才是空串。按版本分开写，管道 $null 兜底。
        $psMajor = $PSVersionTable.PSVersion.Major
        if ($psMajor -ge 6) {
            $null | & ssh-keygen -q -t ed25519 -N '' -f $key 2>&1 | Out-Null
        }
        else {
            $null | & ssh-keygen -q -t ed25519 -N '""' -f $key 2>&1 | Out-Null
        }
        Check "签名密钥：ssh-keygen 生成 ed25519 无口令密钥" ((Test-Path $key) -and (Test-Path ($key + ".pub"))) "密钥生成失败"

        $signLib = Join-Path $signRoot "lib"
        New-Pkg $signLib "[包]`n名字 = ""库""`n版本 = ""1.0.0""`n入口 = ""主.jsh""`n" "函数 版本()：`n    返回 ""1.0.0""`n"
        $signRepo = Join-Path $signRoot "repo"
        New-Item -ItemType Directory -Path $signRepo -Force | Out-Null
        $signIdx = Join-Path $signRepo "砾索引.toml"
        $o = (& $micc publish --目录 $signLib --仓库 $signRepo --签名密钥 $key 2>&1 | Out-String)
        Check "publish --签名密钥：产出索引与 .sig" (($LASTEXITCODE -eq 0) -and (Test-Path $signIdx) -and (Test-Path ($signIdx + ".sig"))) $o

        $pub = (Get-Content ($key + ".pub") -Raw).Trim()
        $utf8 = New-Object System.Text.UTF8Encoding($false)
        $allowed = Join-Path $signRoot "allowed"
        [IO.File]::WriteAllText($allowed, ("li " + $pub + "`n"), $utf8)
        $revokedList = Join-Path $signRoot "revoked"
        [IO.File]::WriteAllText($revokedList, ("@revoked * " + $pub + "`n"), $utf8)

        $appToml = "[包]`n名字 = ""应用""`n版本 = ""1.0.0""`n入口 = ""主.jsh""`n`n[依赖]`n库 = { 版本 = ""^1.0.0"" }`n"
        $appSrc = '打印(库.版本())'

        $app1 = Join-Path $signRoot "app1"
        New-Pkg $app1 $appToml $appSrc
        $o = (& $micc install --目录 $app1 --索引 $signIdx --公钥 $allowed 2>&1 | Out-String)
        $signOk = ($LASTEXITCODE -eq 0)
        $r = Invoke-Pack $app1 -Offline
        $out = Run-Jmb (Join-Path $app1 "应用.jmb")
        Check "install --公钥：签名通过并安装运行" ($signOk -and ($r.code -eq 0) -and ($out -eq "1.0.0")) ($o + $r.out + "`n实际输出：" + $out)

        $app2 = Join-Path $signRoot "app2"
        New-Pkg $app2 $appToml $appSrc
        $o = (& $micc install --目录 $app2 --索引 $signIdx 2>&1 | Out-String)
        Check "不带 --公钥：保持旧行为（只做哈希校验）" ($LASTEXITCODE -eq 0) $o

        $app3 = Join-Path $signRoot "app3"
        New-Pkg $app3 $appToml $appSrc
        $o = (& $micc install --目录 $app3 --索引 $signIdx --公钥 $allowed --签名身份 "别人" 2>&1 | Out-String)
        Check-Error "签名身份不匹配 → E145" @{ code = $LASTEXITCODE; out = $o } "E145" "签名"

        Add-Content -Path $signIdx -Value "# 改一行" -Encoding UTF8
        $app4 = Join-Path $signRoot "app4"
        New-Pkg $app4 $appToml $appSrc
        $o = (& $micc install --目录 $app4 --索引 $signIdx --公钥 $allowed 2>&1 | Out-String)
        Check-Error "签名后改索引 → E145" @{ code = $LASTEXITCODE; out = $o } "E145" "签名"

        # 重新发布会重写索引（去掉刚才那行注释）并重新签名
        $o = (& $micc publish --目录 $signLib --仓库 $signRepo --签名密钥 $key 2>&1 | Out-String)
        $app5 = Join-Path $signRoot "app5"
        New-Pkg $app5 $appToml $appSrc
        $o = (& $micc install --目录 $app5 --索引 $signIdx --公钥 $revokedList 2>&1 | Out-String)
        Check-Error "允许列表 @revoked → E145" @{ code = $LASTEXITCODE; out = $o } "E145" "签名"

        Remove-Item ($signIdx + ".sig") -Force
        $app6 = Join-Path $signRoot "app6"
        New-Pkg $app6 $appToml $appSrc
        $o = (& $micc install --目录 $app6 --索引 $signIdx --公钥 $allowed 2>&1 | Out-String)
        Check-Error "缺少 .sig → E145" @{ code = $LASTEXITCODE; out = $o } "E145" "签名"

        # search 与 install 共用同一条校验路径
        $o = (& $micc publish --目录 $signLib --仓库 $signRepo --签名密钥 $key 2>&1 | Out-String)
        $o = (& $micc search --索引 $signIdx --公钥 $allowed 2>&1 | Out-String)
        Check "search --公钥：签名通过并列出条目" (($LASTEXITCODE -eq 0) -and ($o -match "库 1\.0\.0")) $o
    }

    # ---------- 27. 外置包站读取同一份索引（LI028） ----------
    # 站点只消费 `micc search --json` 与 `砾索引.toml`，不维护第二套包目录。
    $siteRoot = Join-Path $sandbox "site"
    $siteRepo = Join-Path $siteRoot "repo"
    New-Item -ItemType Directory -Path $siteRepo -Force | Out-Null
    New-Pkg (Join-Path $siteRoot "甲") "[包]`n名字 = ""甲""`n版本 = ""1.0.0""`n入口 = ""主.jsh""`n" "打印(""甲"")`n"
    New-Pkg (Join-Path $siteRoot "乙") "[包]`n名字 = ""乙""`n版本 = ""2.1.0""`n入口 = ""主.jsh""`n" "打印(""乙"")`n"
    $o1 = (& $micc publish --目录 (Join-Path $siteRoot "甲") --仓库 $siteRepo 2>&1 | Out-String)
    $o2 = (& $micc publish --目录 (Join-Path $siteRoot "乙") --仓库 $siteRepo 2>&1 | Out-String)
    $siteIdx = Join-Path $siteRepo "砾索引.toml"
    Check "包站夹具：发布两个包" (($LASTEXITCODE -eq 0) -and (Test-Path $siteIdx)) ($o1 + $o2)

    $json = (& $micc search --json --索引 $siteIdx 2>&1 | Out-String).Trim()
    $data = $null
    try { $data = $json | ConvertFrom-Json } catch { }
    Check "search --json：可解析、条数与字段齐全" `
        (($null -ne $data) -and ($data.'条数' -eq 2) -and (@($data.'包').Count -eq 2) -and
         (@($data.'包' | Where-Object { (-not $_.'名字') -or (-not $_.'版本') -or (-not $_.'来源') -or
             ($_.'校验' -notmatch '^fnv1a64:[0-9a-f]{16}$') }).Count -eq 0)) $json
    $linksOk = $true
    foreach ($p in @($data.'包')) {
        $archive = Join-Path $siteRepo ([string]$p.'来源').Replace('/', [IO.Path]::DirectorySeparatorChar)
        if (-not (Test-Path $archive)) { $linksOk = $false }
    }
    Check "search --json：来源都能落到仓库里的归档" $linksOk $json

    $one = (& $micc search --json 甲 --索引 $siteIdx 2>&1 | Out-String)
    $oneData = $null
    try { $oneData = $one | ConvertFrom-Json } catch { }
    Check "search --json：关键词过滤只留 1 条" (($null -ne $oneData) -and ($oneData.'条数' -eq 1)) $one
    $none = (& $micc search --json 不存在 --索引 $siteIdx 2>&1 | Out-String)
    $noneCode = $LASTEXITCODE
    $noneData = $null
    try { $noneData = $none | ConvertFrom-Json } catch { }
    Check "search --json：无命中仍是合法 JSON（退出码 1）" `
        (($noneCode -eq 1) -and ($null -ne $noneData) -and ($noneData.'条数' -eq 0)) $none

    # ---------- 27b. LI079：索引记原生/目标板 + search --板 ----------
    $bRoot = Join-Path $sandbox "按板索引"
    $bRepo = Join-Path $bRoot "repo"
    New-Item -ItemType Directory -Path $bRepo -Force | Out-Null
    New-Pkg (Join-Path $bRoot "灯") `
        "[包]`n名字 = ""灯""`n版本 = ""1.0.0""`n入口 = ""主.jsh""`n原生 = [""引脚""]`n" `
        "导入 引脚`n打印(1)`n"
    New-Pkg (Join-Path $bRoot "蓝牙包") `
        "[包]`n名字 = ""蓝牙包""`n版本 = ""1.0.0""`n入口 = ""主.jsh""`n原生 = [""蓝牙""]`n目标板 = [""esp32c3""]`n" `
        "导入 蓝牙`n打印(1)`n"
    New-Pkg (Join-Path $bRoot "通用") `
        "[包]`n名字 = ""通用""`n版本 = ""1.0.0""`n入口 = ""主.jsh""`n" `
        "打印(1)`n"
    $bo = ""
    foreach ($n in @("灯", "蓝牙包", "通用")) {
        $bo += (& $micc publish --目录 (Join-Path $bRoot $n) --仓库 $bRepo 2>&1 | Out-String)
    }
    $bIdx = Join-Path $bRepo "砾索引.toml"
    $bText = [IO.File]::ReadAllText($bIdx, [Text.Encoding]::UTF8)
    Check "publish：索引条目写入 原生/目标板" `
        (($LASTEXITCODE -eq 0) -and $bText.Contains('原生 = ["引脚"]') -and
         $bText.Contains('原生 = ["蓝牙"]') -and $bText.Contains('目标板 = ["esp32c3"]')) $bo

    $o = (& $micc search --索引 $bIdx 2>&1 | Out-String)
    Check "search：文本输出带可运行板（未知写「板：未知」）" `
        (($o -match "板：host、f103、esp32c3") -and ($o -match "板：esp32c3") -and ($o -match "板：未知")) $o

    $o = (& $micc search --板 f103 --索引 $bIdx 2>&1 | Out-String)
    Check "search --板 f103：只留能在 f103 跑的包" `
        (($o -match "灯 1\.0\.0") -and ($o -notmatch "蓝牙包") -and ($o -match "通用")) $o
    $o = (& $micc search --板 esp32c3 --索引 $bIdx 2>&1 | Out-String)
    Check "search --板 esp32c3：三块包的适配都列出来" `
        (($o -match "灯 1\.0\.0") -and ($o -match "蓝牙包 1\.0\.0") -and ($o -match "通用 1\.0\.0")) $o
    $o = (& $micc search --板 host --索引 $bIdx 2>&1 | Out-String)
    Check "search --板 host：蓝牙包（仅 c3）被排除" `
        (($o -match "灯 1\.0\.0") -and ($o -notmatch "蓝牙包")) $o
    $o = (& $micc search --板 gd32 --索引 $bIdx 2>&1 | Out-String)
    Check-Error "search --板：未知板 → E125" @{ code = $LASTEXITCODE; out = $o } "E125" "esp32c3"

    $bJson = (& $micc search --json --板 f103 --索引 $bIdx 2>&1 | Out-String)
    $bData = $null
    try { $bData = $bJson | ConvertFrom-Json } catch { }
    $blue = @($bData.'包' | Where-Object { $_.'名字' -eq "蓝牙包" })
    Check "search --json：带 原生/目标板 数组，按板过滤后无蓝牙包" `
        (($null -ne $bData) -and ($bData.'条数' -eq 2) -and ($blue.Count -eq 0) -and
         (@($bData.'包' | Where-Object { $_.'名字' -eq "灯" })[0].'原生' -contains "引脚")) $bJson

    # 旧索引：没有 原生/目标板 的条目按未知处理（不报错、不被 --板 误杀），重写时字段保持原样
    $oldRepo = Join-Path $bRoot "旧仓库"
    New-Item -ItemType Directory -Path $oldRepo -Force | Out-Null
    $oldIdx = Join-Path $oldRepo "砾索引.toml"
    $oldText = "索引版本 = 1`n`n[包]`n""旧包@0.0.1"" = { 来源 = ""旧包.zip"", 校验 = ""fnv1a64:0000000000000000"" }`n"
    [IO.File]::WriteAllText($oldIdx, $oldText, (New-Object System.Text.UTF8Encoding($false)))
    $o = (& $micc search --板 f103 --索引 $oldIdx 2>&1 | Out-String)
    Check "旧索引：缺字段的条目按未知处理，--板 不误杀" `
        (($LASTEXITCODE -eq 0) -and ($o -match "旧包 0\.0\.1") -and ($o -match "板：未知")) $o
    $o = (& $micc publish --目录 (Join-Path $bRoot "灯") --仓库 $oldRepo 2>&1 | Out-String)
    $oldAfter = [IO.File]::ReadAllText($oldIdx, [Text.Encoding]::UTF8)
    Check "旧索引：重写后旧条目字段不变、新条目带 原生" `
        (($LASTEXITCODE -eq 0) -and $oldAfter.Contains('"旧包@0.0.1" = { 来源 = "旧包.zip", 校验 = "fnv1a64:0000000000000000" }') -and
         $oldAfter.Contains('原生 = ["引脚"]')) $o


    $siteOut = Join-Path $siteRoot "站"
    $siteJsonPath = Join-Path $siteOut "index.json"
    $siteHtmlPath = Join-Path $siteOut "index.html"
    $o = (& (Join-Path $PSScriptRoot "index-site.ps1") -Index $siteIdx -Out $siteOut 2>&1 | Out-String)
    Check "index-site：生成 index.html + index.json" `
        ((Test-Path $siteJsonPath) -and (Test-Path $siteHtmlPath)) $o
    $siteData = $null
    try { $siteData = (Get-Content $siteJsonPath -Raw -Encoding UTF8) | ConvertFrom-Json } catch { }
    Check "index-site：JSON 与索引同源（2 条、未验签）" `
        (($null -ne $siteData) -and ($siteData.'条数' -eq 2) -and (@($siteData.'包').Count -eq 2) -and
         ($siteData.'已验签' -eq $false)) ($o + "`n" + (Get-Content $siteJsonPath -Raw -Encoding UTF8 -ErrorAction SilentlyContinue))
    $firstLink = @($siteData.'包')[0].'链接'
    $linkPath = [IO.Path]::GetFullPath((Join-Path $siteOut $firstLink))
    Check "index-site：链接从站点目录指向真实归档" (Test-Path $linkPath) ("链接：" + $firstLink)
    $html = Get-Content $siteHtmlPath -Raw -Encoding UTF8
    Check "index-site：HTML 列出两个包并声明索引来源" `
        (($html -match '甲') -and ($html -match '乙') -and ($html -match '砾索引\.toml')) ""

    if (($null -ne $ssh) -and (Test-Path $allowed) -and (Test-Path ($signIdx + ".sig"))) {
        $siteSigned = Join-Path $siteRoot "站-签名"
        $o = (& (Join-Path $PSScriptRoot "index-site.ps1") -Index $signIdx -Out $siteSigned -Pubkey $allowed 2>&1 | Out-String)
        $signedData = $null
        try { $signedData = (Get-Content (Join-Path $siteSigned "index.json") -Raw -Encoding UTF8) | ConvertFrom-Json } catch { }
        Check "index-site -Pubkey：签名通过并标记已验签" `
            (($null -ne $signedData) -and ($signedData.'已验签' -eq $true) -and ($signedData.'条数' -eq 1)) $o
        $signedHtml = Get-Content (Join-Path $siteSigned "index.html") -Raw -Encoding UTF8 -ErrorAction SilentlyContinue
        Check "index-site -Pubkey：HTML 显示已验签" ($signedHtml -match '已验签') ""

        $revokedOut = Join-Path $siteRoot "站-撤销"
        $revokedFailed = $false
        try {
            & (Join-Path $PSScriptRoot "index-site.ps1") -Index $signIdx -Out $revokedOut -Pubkey $revokedList *> $null
        }
        catch {
            $revokedFailed = $true
        }
        Check "index-site -Pubkey 撤销：拒绝生成" `
            ($revokedFailed -and (-not (Test-Path (Join-Path $revokedOut "index.html")))) ""
    }
    else {
        Write-Host "[跳过] 包站签名：本节签名夹具不可用"
        $script:skip++
    }

    # ---------- 24. LI039：依赖管理 add / remove / update ----------
    $depRoot = Join-Path $sandbox "依赖管理"
    $depArt = Join-Path $depRoot "工件"
    New-Item -ItemType Directory -Path $depArt -Force | Out-Null
    $toolDirs = @{}
    foreach ($v in @("1.0.0", "1.2.0", "2.0.0")) {
        $toml = @"
[包]
名字 = "工具"
版本 = "$v"

[导出]
名字 = ["版本"]
"@
        $dir = Join-Path $depArt ("工具-" + $v)
        New-Pkg $dir $toml ("函数 版本()：`n    返回 `"$v`"`n")
        $toolDirs[$v] = $dir
    }
    $upperToml = @"
[包]
名字 = "上层"
版本 = "1.0.0"

[依赖]
工具 = { 版本 = "^2.0.0" }
"@
    New-Pkg (Join-Path $depArt "上层") $upperToml "打印(工具.版本())`n"
    $h100 = Get-PkgHash $toolDirs["1.0.0"]
    $h120 = Get-PkgHash $toolDirs["1.2.0"]
    $h200 = Get-PkgHash $toolDirs["2.0.0"]
    $hUpper = Get-PkgHash (Join-Path $depArt "上层")
    $depIdx = Join-Path $depRoot "砾索引.toml"
    $depIdxText = @"
索引版本 = 1

[包]
"工具@1.0.0" = { 来源 = "file:工件/工具-1.0.0", 校验 = "$h100" }
"工具@1.2.0" = { 来源 = "file:工件/工具-1.2.0", 校验 = "$h120" }
"工具@2.0.0" = { 来源 = "file:工件/工具-2.0.0", 校验 = "$h200" }
"上层@1.0.0" = { 来源 = "file:工件/上层", 校验 = "$hUpper" }
"@
    [IO.File]::WriteAllText($depIdx, $depIdxText, (New-Object System.Text.UTF8Encoding($false)))

    $depApp = Join-Path $depRoot "应用"
    $depAppToml = @"
[包]
名字 = "应用"
版本 = "1.0.0"
"@
    New-Pkg $depApp $depAppToml "打印(工具.版本())`n"
    $depManifest = Join-Path $depApp "砾包.toml"
    $depLock = Join-Path $depApp ".砾/锁.toml"

    # add 不带约束：按索引取最高版，写 ^2.0.0 并装 2.0.0
    $o = (& $micc add 工具 --目录 $depApp --索引 $depIdx 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $text = [IO.File]::ReadAllText($depManifest, [Text.Encoding]::UTF8)
    $lock = [IO.File]::ReadAllText($depLock, [Text.Encoding]::UTF8)
    $bomBytes = [IO.File]::ReadAllBytes($depManifest)
    $bomKept = ($bomBytes.Length -ge 3) -and ($bomBytes[0] -eq 0xEF) -and ($bomBytes[1] -eq 0xBB) -and ($bomBytes[2] -eq 0xBF)
    Check "add：不带约束选最高版并写 ^2.0.0" `
        (($code -eq 0) -and $text.Contains('工具 = { 版本 = "^2.0.0" }') -and $lock.Contains('版本 = "2.0.0"')) $o
    Check "add：保留 UTF-8 BOM" $bomKept ("首字节：" + ($bomBytes[0..2] -join ","))

    # 再 add 一次改约束：^1.0.0 → 1.2.0，清单里只留一行
    $o = (& $micc add '工具@^1.0.0' --目录 $depApp --索引 $depIdx 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $text = [IO.File]::ReadAllText($depManifest, [Text.Encoding]::UTF8)
    $lock = [IO.File]::ReadAllText($depLock, [Text.Encoding]::UTF8)
    $toolLines = ($text -split "`n" | Where-Object { $_ -match '^\s*工具\s*=' }).Count
    Check "add：改约束 ^1.0.0 选中 1.2.0 且只留一行" `
        (($code -eq 0) -and ($toolLines -eq 1) -and $text.Contains('版本 = "^1.0.0"') -and $lock.Contains('版本 = "1.2.0"')) ($o + "`n" + $text)

    # 精确版本 + 离线打包运行
    $o = (& $micc add '工具@1.0.0' --目录 $depApp --索引 $depIdx 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $r = Invoke-Pack $depApp -Offline
    $out = Run-Jmb (Join-Path $depApp "应用.jmb")
    Check "add：精确 1.0.0，离线打包运行输出 1.0.0" `
        (($code -eq 0) -and ($r.code -eq 0) -and ($out -eq "1.0.0")) ($o + $r.out + "`n实际输出：" + $out)

    # 冲突：上层要求 工具 ^2.0.0，与根的精确 1.0.0 冲突；清单与锁必须原样回滚
    $beforeText = [IO.File]::ReadAllText($depManifest, [Text.Encoding]::UTF8)
    $beforeLock = [IO.File]::ReadAllText($depLock, [Text.Encoding]::UTF8)
    $o = (& $micc add 上层 --目录 $depApp --索引 $depIdx 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $afterText = [IO.File]::ReadAllText($depManifest, [Text.Encoding]::UTF8)
    $afterLock = [IO.File]::ReadAllText($depLock, [Text.Encoding]::UTF8)
    Check-Error "add：版本冲突 → E126" @{ code = $code; out = $o } "E126" "版本冲突"
    Check "add 冲突：清单与锁原样回滚" `
        (($beforeText -eq $afterText) -and ($beforeLock -eq $afterLock)) ($beforeText + "`n---`n" + $afterText)

    # 放宽到 ^2.0.0 后，上层 可以装上；锁里同时有两个包
    $o = (& $micc add '工具@^2.0.0' --目录 $depApp --索引 $depIdx 2>&1 | Out-String)
    $o2 = (& $micc add 上层 --目录 $depApp --索引 $depIdx 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $lock = [IO.File]::ReadAllText($depLock, [Text.Encoding]::UTF8)
    Check "add：放宽约束后 上层 成功，锁含两包" `
        (($code -eq 0) -and $lock.Contains('上层 =') -and $lock.Contains('工具 =') -and $lock.Contains('版本 = "2.0.0"')) ($o + $o2)

    # remove 在线：清单与锁同时去掉 上层，工具仍在
    $o = (& $micc remove 上层 --目录 $depApp --索引 $depIdx 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $text = [IO.File]::ReadAllText($depManifest, [Text.Encoding]::UTF8)
    $lock = [IO.File]::ReadAllText($depLock, [Text.Encoding]::UTF8)
    Check "remove：清单与锁同时移除 上层" `
        (($code -eq 0) -and ($text -notmatch '上层') -and ($lock -notmatch '上层') -and $lock.Contains('版本 = "2.0.0"')) ($o + "`n" + $lock)

    # remove --离线：锁剪成空，install --离线 通过
    $o = (& $micc remove 工具 --目录 $depApp --离线 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $text = [IO.File]::ReadAllText($depManifest, [Text.Encoding]::UTF8)
    $lock = [IO.File]::ReadAllText($depLock, [Text.Encoding]::UTF8)
    $off = (& $micc install --目录 $depApp --离线 2>&1 | Out-String)
    $offCode = $LASTEXITCODE
    Check "remove --离线：锁剪成空，install --离线 通过" `
        (($code -eq 0) -and ($text -notmatch '工具 =') -and ($lock -notmatch '工具 =') -and ($offCode -eq 0) -and $off.Contains('0 个包')) ($o + $off)

    # add --离线：锁里没有这个包 → E126，清单回滚
    $beforeText = [IO.File]::ReadAllText($depManifest, [Text.Encoding]::UTF8)
    $o = (& $micc add '工具@1.0.0' --目录 $depApp --离线 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $afterText = [IO.File]::ReadAllText($depManifest, [Text.Encoding]::UTF8)
    Check-Error "add --离线：锁里没有 → E126" @{ code = $code; out = $o } "E126" "离线模式缺包"
    Check "add --离线 失败：清单回滚" ($beforeText -eq $afterText) ($beforeText + "`n---`n" + $afterText)

    # 重新在线加回，再 update --离线：不访问索引，锁仍 1.2.0
    & $micc add '工具@^1.0.0' --目录 $depApp --索引 $depIdx | Out-Null
    $o = (& $micc update --目录 $depApp --离线 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $lock = [IO.File]::ReadAllText($depLock, [Text.Encoding]::UTF8)
    Check "update --离线：不访问索引，锁仍 1.2.0" `
        (($code -eq 0) -and $o.Contains('离线') -and $lock.Contains('版本 = "1.2.0"')) $o

    $o = (& $micc update 不存在 --目录 $depApp --离线 2>&1 | Out-String)
    $code = $LASTEXITCODE
    Check-Error "update：依赖树里没有 → E125" @{ code = $code; out = $o } "E125" "依赖树里没有"
    $o = (& $micc remove 不存在 --目录 $depApp 2>&1 | Out-String)
    $code = $LASTEXITCODE
    Check-Error "remove：依赖不存在 → E125" @{ code = $code; out = $o } "E125" "没有"

    # add --路径：写本地路径依赖并安装
    $localLib = Join-Path $depRoot "本地库"
    $localToml = @"
[包]
名字 = "本地库"
版本 = "0.1.0"
"@
    New-Pkg $localLib $localToml '打印("本地")'
    $localApp = Join-Path $depRoot "路径应用"
    New-Pkg $localApp "[包]`n名字 = `"路径应用`"`n版本 = `"1.0.0`"" '打印(本地库.问候())'
    $o = (& $micc add 本地库 --路径 ../本地库 --目录 $localApp 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $text = [IO.File]::ReadAllText((Join-Path $localApp "砾包.toml"), [Text.Encoding]::UTF8)
    Check "add --路径：写本地路径依赖并安装" `
        (($code -eq 0) -and $text.Contains('路径 = "../本地库"') -and(Test-Path (Join-Path $localApp ".砾/包/本地库-0.1.0/主.jsh"))) $o

    # ---------- 25. LI040：包文档生成 ----------
    $docRoot = Join-Path $sandbox "包文档"
    $docLib = Join-Path $docRoot "文档库"
    $docToml = @"
[包]
名字 = "文档库"
版本 = "1.0.0"
原生 = ["引脚"]

[导出]
名字 = ["描述"]
类型 = ["计数器", "状态"]
"@
    $docSrc = @"
类 计数器:
    令 值 = 0
    函数 初始化(起点):
        本.值 = 起点
    函数 加(n):
        本.值 = 本.值 + n
        返回 本.值

枚举 状态:
    空闲
    运行

函数 描述():
    返回 "库"
"@
    New-Pkg $docLib $docToml $docSrc
    $card = Join-Path $root "spec/langcard.json"
    $o = (& $micc doc --目录 $docLib --语言卡 $card 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $mdPath = Join-Path $docLib "文档.md"
    $md = [IO.File]::ReadAllText($mdPath, [Text.Encoding]::UTF8)
    Check "doc：Markdown 覆盖函数/类/字段/方法/枚举" `
        (($code -eq 0) -and $md.Contains("## 函数（1）") -and $md.Contains("| ``描述`` | 0 |") -and
         $md.Contains("### ``计数器``") -and $md.Contains("字段：``值``") -and $md.Contains("| ``加`` | 1 |") -and
         $md.Contains("### ``状态``") -and $md.Contains("成员：``空闲``、``运行``")) ($o + "`n" + $md)
    Check "doc：语言卡原生模块说明并入" `
        ($md.Contains("## 原生模块（1）") -and $md.Contains("### ``引脚``（``f103_board``）") -and
         $md.Contains("``引脚写``") -and $md.Contains("推挽输出")) ""
    # LI077：原生模块小节要写清「哪些板支持」，读者不必回仓库翻能力矩阵。
    Check "doc：原生模块带支持板（LI077）" `
        ($md.Contains("支持：主机（jmrun）、STM32F103C8T6、ESP32-C3")) ""

    $o = (& $micc doc --目录 $docLib --格式 html --语言卡 $card 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $html = [IO.File]::ReadAllText((Join-Path $docLib "文档.html"), [Text.Encoding]::UTF8)
    Check "doc：HTML 自带样式并覆盖类/枚举/原生模块" `
        (($code -eq 0) -and ($html -match '<!DOCTYPE html>') -and $html.Contains("计数器") -and
         $html.Contains("状态") -and $html.Contains("引脚写") -and $html.Contains("micc doc") -and
         $html.Contains("支持：主机（jmrun）")) $o

    # 接口清单漂移：改了导出函数参数个数但没重新生成，doc 必须拒绝
    & $micc interface --目录 $docLib | Out-Null
    $o = (& $micc doc --目录 $docLib --语言卡 $card 2>&1 | Out-String)
    $okCode = $LASTEXITCODE
    $docSrcPath = Join-Path $docLib "主.jsh"
    $srcText = [IO.File]::ReadAllText($docSrcPath, [Text.Encoding]::UTF8)
    [IO.File]::WriteAllText(
        $docSrcPath,
        $srcText.Replace("函数 描述():", "函数 描述(前缀):"),
        (New-Object System.Text.UTF8Encoding($false)))
    $o2 = (& $micc doc --目录 $docLib --语言卡 $card 2>&1 | Out-String)
    $badCode = $LASTEXITCODE
    Check "doc：接口未变时通过" ($okCode -eq 0) $o
    Check-Error "doc：接口清单漂移 → E146" @{ code = $badCode; out = $o2 } "E146" "漂移"
    & $micc interface --目录 $docLib | Out-Null
    $o3 = (& $micc doc --目录 $docLib --语言卡 $card 2>&1 | Out-String)
    Check "doc：重新生成接口后恢复" ($LASTEXITCODE -eq 0) $o3

    # publish 生成 HTML 文档 + 索引 文档 字段；包站显示链接
    $docRepo = Join-Path $docRoot "仓库"
    $o = (& $micc publish --目录 $docLib --仓库 $docRepo 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $docIdx = Join-Path $docRepo "砾索引.toml"
    $docIdxText = [IO.File]::ReadAllText($docIdx, [Text.Encoding]::UTF8)
    $docFile = Join-Path $docRepo "文档库/文档库-1.0.0.html"
    Check "publish：生成 HTML 文档并写索引 文档 字段" `
        (($code -eq 0) -and (Test-Path $docFile) -and
         $docIdxText.Contains('文档 = "文档库/文档库-1.0.0.html"')) $o

    $docSite = Join-Path $docRoot "站"
    $o = (& (Join-Path $PSScriptRoot "index-site.ps1") -Index $docIdx -Out $docSite 2>&1 | Out-String)
    $docJson = $null
    try {
        $docJson = (Get-Content (Join-Path $docSite "index.json") -Raw -Encoding UTF8) | ConvertFrom-Json
    }
    catch { }
    $docHtml = Get-Content (Join-Path $docSite "index.html") -Raw -Encoding UTF8
    $docLink = if ($null -ne $docJson) { [string]$docJson.'包'[0].'文档' } else { "" }
    $docTarget = if ($docLink) { [IO.Path]::GetFullPath((Join-Path $docSite $docLink)) } else { "" }
    Check "包站：索引 文档 字段变成可用链接" `
        (($docLink -ne "") -and ($docHtml -match 'API 文档') -and (Test-Path $docTarget)) `
        ($o + "`n文档链接：" + $docLink)

    # ---------- 28. LI062：跨包调用嵌套 + 标准库/断言库 ----------
    # 回归点：`甲.加一(甲.加一(1))` 这种实参里的跨包调用以前不会被改写，运行期报 E004。
    $nestRoot = Join-Path $sandbox "嵌套跨包"
    $nestDep = Join-Path $nestRoot "甲"
    $nestApp = Join-Path $nestRoot "应用"
    New-Pkg $nestDep "[包]`n名字 = ""甲""`n版本 = ""1.0.0""`n入口 = ""主.jsh""`n`n[导出]`n名字 = [""加一""]`n" "函数 加一(x):`n    返回 x + 1`n"
    New-Pkg $nestApp "[包]`n名字 = ""应用""`n版本 = ""1.0.0""`n入口 = ""主.jsh""`n`n[依赖]`n甲 = { 路径 = ""../甲"", 版本 = ""^1.0.0"" }`n" `
        "打印(甲.加一(甲.加一(1)))`n"
    & $micc pack --目录 $nestApp -o (Join-Path $nestRoot "应用.jmb") | Out-Null
    $nestOut = ((& $jmrun (Join-Path $nestRoot "应用.jmb") 2>&1 | Out-String).TrimEnd() -replace "`r`n", "`n")
    Check "跨包：实参里的嵌套调用被正确改写" `
        (($LASTEXITCODE -eq 0) -and ($nestOut -eq "3")) $nestOut

    $assertDep = (Join-Path $root "标准库/断言库") -replace '\\', '/'
    $assertApp = Join-Path $nestRoot "断言应用"
    New-Pkg $assertApp "[包]`n名字 = ""断言应用""`n版本 = ""1.0.0""`n入口 = ""主.jsh""`n`n[依赖]`n断言库 = { 路径 = ""$assertDep"", 版本 = ""^0.1.0"" }`n" `
        ("断言库.相等(1 + 1, 2)`n" + "断言库.不等(1, 2)`n" + "断言库.近似(3.14, 3.1416, 0.01)`n" + "打印(""断言库：通过"")`n")
    & $micc pack --目录 $assertApp -o (Join-Path $nestRoot "断言应用.jmb") | Out-Null
    $assertOut = ((& $jmrun (Join-Path $nestRoot "断言应用.jmb") 2>&1 | Out-String).TrimEnd() -replace "`r`n", "`n")
    Check "标准库/断言库：相等/不等/近似在固件同款字节码下通过" `
        (($LASTEXITCODE -eq 0) -and ($assertOut -eq "断言库：通过")) $assertOut

    $failApp = Join-Path $nestRoot "断言失败"
    New-Pkg $failApp "[包]`n名字 = ""断言失败""`n版本 = ""1.0.0""`n入口 = ""主.jsh""`n`n[依赖]`n断言库 = { 路径 = ""$assertDep"", 版本 = ""^0.1.0"" }`n" `
        "断言库.相等(1, 2)`n"
    & $micc pack --目录 $failApp -o (Join-Path $nestRoot "断言失败.jmb") | Out-Null
    $failOut = (& $jmrun (Join-Path $nestRoot "断言失败.jmb") 2>&1 | Out-String)
    $failCode = $LASTEXITCODE
    Check "标准库/断言库：失败带消息与「于 文件:行」" `
        (($failCode -ne 0) -and ($failOut -match "E027") -and ($failOut -match "期望 2，实际 1") -and
         ($failOut -match "于 .*主\.jsh:\d+")) $failOut

    Write-Host ("包用例：共 " + $script:total + " 个，失败 " + $script:fail + " 个，跳过 " + $script:skip + " 个")
    if ($script:fail -gt 0) { exit 1 }
    exit 0
}
finally {
    # 用 .NET 直接删临时目录：临时夹具不值得进回收站，也更少受策略拦截。
    if ($sandbox -and (Test-Path $sandbox)) {
        try { [IO.Directory]::Delete($sandbox, $true) } catch { }
    }
    Pop-Location
}
