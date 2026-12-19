# LI061：`micc site` 的站点回归（索引 → 包页 → 文档 → 搜索，且无外链依赖、不复制包内容）。
# 自带夹具：现场 publish 三个条目（甲 1.0.0 / 甲 1.1.0 / 乙 2.1.0），再生成站点逐项检查。
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot "toolchains.ps1")
$micc = Join-Path $root ("compiler/target/release/micc" + $ExeSuffix)

if (-not (Test-Path $micc)) { throw ("先构建 micc：" + $micc) }

$script:fail = 0
function Check([string]$name, [bool]$ok, [string]$detail) {
    if ($ok) {
        Write-Host ("  [PASS] " + $name)
    }
    else {
        Write-Host ("  [FAIL] " + $name)
        if ($detail) { Write-Host $detail }
        $script:fail++
    }
}

$sandbox = Join-Path $root "build/site-test"
if (Test-Path $sandbox) { Remove-Item -Recurse -Force $sandbox }
$repo = Join-Path $sandbox "仓库"
New-Item -ItemType Directory -Force -Path $repo | Out-Null
$enc = New-Object System.Text.UTF8Encoding($false)

Write-Host "== 夹具：发布三个条目"
foreach ($p in @(@{ n = "甲"; v = "1.0.0" }, @{ n = "甲"; v = "1.1.0" }, @{ n = "乙"; v = "2.1.0" })) {
    $dir = Join-Path $sandbox ($p.n + "-" + $p.v)
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    $toml = "[包]`n名字 = ""$($p.n)""`n版本 = ""$($p.v)""`n入口 = ""主.jsh""`n"
    [IO.File]::WriteAllText((Join-Path $dir "砾包.toml"), $toml, $enc)
    [IO.File]::WriteAllText((Join-Path $dir "主.jsh"), ("函数 版本()：`n    返回 ""$($p.v)""`n`n打印(版本())`n"), $enc)
    & $micc publish --目录 $dir --仓库 $repo | Out-Null
    if ($LASTEXITCODE -ne 0) { throw ("publish 失败：" + $p.n + " " + $p.v) }
}
# LI079：一个只声明 c3 的包，用于站点按板筛选与包页可运行板。
$dirC = Join-Path $sandbox "丙-1.0.0"
New-Item -ItemType Directory -Force -Path $dirC | Out-Null
$tomlC = "[包]`n名字 = ""丙""`n版本 = ""1.0.0""`n入口 = ""主.jsh""`n原生 = [""蓝牙""]`n目标板 = [""esp32c3""]`n"
[IO.File]::WriteAllText((Join-Path $dirC "砾包.toml"), $tomlC, $enc)
[IO.File]::WriteAllText((Join-Path $dirC "主.jsh"), "导入 蓝牙`n打印(1)`n", $enc)
& $micc publish --目录 $dirC --仓库 $repo | Out-Null
if ($LASTEXITCODE -ne 0) { throw "publish 失败：丙 1.0.0" }
$idx = Join-Path $repo "砾索引.toml"
Check "夹具：索引里 4 条（含按板声明的丙）" ((Test-Path $idx) -and ((Get-Content $idx -Raw -Encoding UTF8) -match "甲@1\.1\.0") -and
    ((Get-Content $idx -Raw -Encoding UTF8) -match '目标板 = \["esp32c3"\]')) ""

Write-Host "== micc site：生成"
$site = Join-Path $sandbox "站"
$out = (& $micc site --索引 $idx --出 $site 2>&1 | Out-String)
$code = $LASTEXITCODE
Check "退出码 0 且打印条目数" (($code -eq 0) -and ($out -match "4 条（3 个包）")) $out

$indexHtml = Join-Path $site "index.html"
$indexJson = Join-Path $site "index.json"
$pkgA = Join-Path $site "pkg/甲/index.html"
Check "产物：index.html / index.json / .nojekyll" `
    ((Test-Path $indexHtml) -and (Test-Path $indexJson) -and (Test-Path (Join-Path $site ".nojekyll"))) ""
Check "产物：每包一页 pkg/甲/index.html 与 pkg/乙/index.html" `
    ((Test-Path $pkgA) -and (Test-Path (Join-Path $site "pkg/乙/index.html"))) ""

$data = $null
try { $data = (Get-Content $indexJson -Raw -Encoding UTF8) | ConvertFrom-Json } catch { }
Check "index.json：条数 4、未验签、字段齐全" `
    (($null -ne $data) -and ($data.'条数' -eq 4) -and ($data.'已验签' -eq $false) -and
     (@($data.'包' | Where-Object { (-not $_.'名字') -or (-not $_.'版本') -or (-not $_.'链接') -or (-not $_.'包页') }).Count -eq 0)) `
    (Get-Content $indexJson -Raw -Encoding UTF8 -ErrorAction SilentlyContinue)

$linksOk = $true
foreach ($p in @($data.'包')) {
    $target = [IO.Path]::GetFullPath((Join-Path $site ([string]$p.'链接')))
    if (-not (Test-Path $target)) { $linksOk = $false }
}
Check "index.json：链接从站点目录指向真实归档" $linksOk ""

$html = Get-Content $indexHtml -Raw -Encoding UTF8
Check "index.html：列出两个包并声明索引来源" `
    (($html -match "甲") -and ($html -match "乙") -and ($html -match "砾索引\.toml")) ""
Check "index.html：静态搜索（data-search + 内联过滤脚本）" `
    (($html -match 'data-search="[^"]*甲') -and ($html -match "addEventListener\('input'") -and ($html -match "共 4 条")) ""

# ---------- LI079：按板筛选 + 可运行板 ----------
$bc = @($data.'包' | Where-Object { $_.'名字' -eq "丙" })
$bs = @($data.'包' | Where-Object { $_.'名字' -eq "甲" })
Check "index.json：丙 带 原生/目标板/可运行板" `
    (($bc.Count -eq 1) -and ($bc[0].'原生' -contains "蓝牙") -and ($bc[0].'目标板' -contains "esp32c3") -and
     (@($bc[0].'可运行板') -join ",") -eq "esp32c3") (Get-Content $indexJson -Raw -Encoding UTF8)
Check "index.json：未声明的旧条目 可运行板 为 null" `
    (($bs.Count -ge 1) -and ($null -eq $bs[0].'可运行板')) ""
Check "index.html：每行 data-boards + 按板筛选按钮" `
    (($html -match 'data-boards="esp32c3"') -and ($html -match 'data-boards=""') -and
     ($html -match 'data-board="f103"') -and ($html -match "按板筛选")) ""
$pkgC = Get-Content (Join-Path $site "pkg/丙/index.html") -Raw -Encoding UTF8
Check "包页：显示可运行板（esp32c3）" ($pkgC -match "esp32c3") ""

# ---------- LI077：每板一页 ----------
$boardIds = @("host", "f103", "esp32c3")
$missingBoardPages = @($boardIds | Where-Object { -not (Test-Path (Join-Path $site ("板/" + $_ + ".html"))) })
Check "产物：每板一页 板/host|f103|esp32c3.html" ($missingBoardPages.Count -eq 0) ($missingBoardPages -join "、")
$boardPageBad = @()
foreach ($id in $boardIds) {
    $p = Join-Path $site ("板/" + $id + ".html")
    if (-not (Test-Path $p)) { continue }
    $bh = Get-Content $p -Raw -Encoding UTF8
    if (($bh -notmatch "支持 <b>\d+/\d+</b> 个模块") -or ($bh -notmatch 'href="\.\./index\.html"')) { $boardPageBad += $id }
}
Check "板页：写清支持模块数并链回索引" ($boardPageBad.Count -eq 0) ($boardPageBad -join "、")
Check "索引页：三块板页都有入口" `
    (($html -match "板/host\.html") -and ($html -match "板/f103\.html") -and ($html -match "板/esp32c3\.html")) ""

$page = Get-Content $pkgA -Raw -Encoding UTF8
Check "包页：列出两个版本并给出安装命令" `
    (($page -match "1\.0\.0") -and ($page -match "1\.1\.0") -and ($page -match "micc add 甲@1\.1\.0")) ""
$pageLinksOk = $true
$base = Split-Path -Parent $pkgA
foreach ($m in [regex]::Matches($page, 'href="(\.\./[^"]+)"')) {
    $rel = $m.Groups[1].Value
    if (-not (Test-Path ([IO.Path]::GetFullPath((Join-Path $base $rel))))) { $pageLinksOk = $false }
}
Check "包页：归档与文档链接都能落到真实文件" $pageLinksOk ""

$ext = (Select-String -Path (Join-Path $site "*.html"), (Join-Path $site "板/*.html"), $pkgA -Pattern "https?://" | Measure-Object).Count
Check "无外链依赖（HTML 里没有 http/https 引用）" ($ext -eq 0) ("匹配 " + $ext + " 处")

$copied = @(Get-ChildItem $site -Recurse -File | Where-Object { ($_.Name -ne ".nojekyll") -and ($_.Extension -notin @(".html", ".json")) })
Check "不复制包内容（站点里只有 .html / .json / .nojekyll）" ($copied.Count -eq 0) `
    (($copied | ForEach-Object { $_.FullName }) -join "`n")

Write-Host "== LI071/LI080：教程七包发布后进站点（包页 + 文档页）"
$tutorials = @(
    @{ d = "01-点灯"; n = "点灯" },
    @{ d = "02-按键"; n = "按键" },
    @{ d = "03-串口"; n = "串口" },
    @{ d = "04-定时"; n = "定时" },
    @{ d = "05-联网"; n = "联网" },
    @{ d = "06-空中升级"; n = "空中升级" },
    @{ d = "07-多板适配"; n = "多板适配" }
)
$tRepo = Join-Path $sandbox "教程仓库"
New-Item -ItemType Directory -Force -Path $tRepo | Out-Null
foreach ($t in $tutorials) {
    $src = Join-Path $root ("教程/" + $t.d)
    & $micc publish --目录 $src --仓库 $tRepo | Out-Null
    if ($LASTEXITCODE -ne 0) { throw ("publish 教程失败：" + $t.d) }
}
$tIdx = Join-Path $tRepo "砾索引.toml"
$tSite = Join-Path $sandbox "教程站"
$tOut = (& $micc site --索引 $tIdx --出 $tSite 2>&1 | Out-String)
Check "教程：七个包发布后生成站点（7 条 / 7 个包）" `
    (($LASTEXITCODE -eq 0) -and ($tOut -match "7 条（7 个包）")) $tOut

$missingPages = @()
$missingDocs = @()
foreach ($t in $tutorials) {
    $page = Join-Path $tSite ("pkg/" + $t.n + "/index.html")
    if (-not (Test-Path $page)) { $missingPages += $t.n; continue }
    $docTarget = $null
    foreach ($m in [regex]::Matches((Get-Content $page -Raw -Encoding UTF8), 'href="(\.\./[^"]+\.html)"')) {
        $cand = [IO.Path]::GetFullPath((Join-Path (Split-Path -Parent $page) $m.Groups[1].Value))
        if (Test-Path $cand) { $docTarget = $cand; break }
    }
    if ($null -eq $docTarget) { $missingDocs += $t.n }
}
Check "教程：七个包页 pkg/<名字>/index.html 都在" ($missingPages.Count -eq 0) ($missingPages -join "、")
Check "教程：每个包页的文档链接都落到真实文档页" ($missingDocs.Count -eq 0) ($missingDocs -join "、")
$tHtml = Get-Content (Join-Path $tSite "index.html") -Raw -Encoding UTF8
Check "教程：站点索引页列出七个教程" `
    (@($tutorials | Where-Object { $tHtml -notmatch [regex]::Escape($_.n) }).Count -eq 0) ""

if ($script:fail -ne 0) {
    Write-Host ("包站回归失败：" + $script:fail + " 项")
    exit 1
}
Write-Host "包站回归：23/23 通过（索引 → 包页 → 文档 → 搜索；教程七包；每板一页；按板筛选；无外链；不复制包内容）"
exit 0
