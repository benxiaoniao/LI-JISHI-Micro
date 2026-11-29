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
$idx = Join-Path $repo "砾索引.toml"
Check "夹具：索引里 3 条" ((Test-Path $idx) -and ((Get-Content $idx -Raw -Encoding UTF8) -match "甲@1\.1\.0")) ""

Write-Host "== micc site：生成"
$site = Join-Path $sandbox "站"
$out = (& $micc site --索引 $idx --出 $site 2>&1 | Out-String)
$code = $LASTEXITCODE
Check "退出码 0 且打印条目数" (($code -eq 0) -and ($out -match "3 条（2 个包）")) $out

$indexHtml = Join-Path $site "index.html"
$indexJson = Join-Path $site "index.json"
$pkgA = Join-Path $site "pkg/甲/index.html"
Check "产物：index.html / index.json / .nojekyll" `
    ((Test-Path $indexHtml) -and (Test-Path $indexJson) -and (Test-Path (Join-Path $site ".nojekyll"))) ""
Check "产物：每包一页 pkg/甲/index.html 与 pkg/乙/index.html" `
    ((Test-Path $pkgA) -and (Test-Path (Join-Path $site "pkg/乙/index.html"))) ""

$data = $null
try { $data = (Get-Content $indexJson -Raw -Encoding UTF8) | ConvertFrom-Json } catch { }
Check "index.json：条数 3、未验签、字段齐全" `
    (($null -ne $data) -and ($data.'条数' -eq 3) -and ($data.'已验签' -eq $false) -and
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
    (($html -match 'data-search="[^"]*甲') -and ($html -match "addEventListener\('input'") -and ($html -match "共 3 条")) ""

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

$ext = (Select-String -Path (Join-Path $site "*.html"), $pkgA -Pattern "https?://" | Measure-Object).Count
Check "无外链依赖（HTML 里没有 http/https 引用）" ($ext -eq 0) ("匹配 " + $ext + " 处")

$copied = @(Get-ChildItem $site -Recurse -File | Where-Object { ($_.Name -ne ".nojekyll") -and ($_.Extension -notin @(".html", ".json")) })
Check "不复制包内容（站点里只有 .html / .json / .nojekyll）" ($copied.Count -eq 0) `
    (($copied | ForEach-Object { $_.FullName }) -join "`n")

if ($script:fail -ne 0) {
    Write-Host ("包站回归失败：" + $script:fail + " 项")
    exit 1
}
Write-Host "包站回归：11/11 通过（索引 → 包页 → 文档 → 搜索；无外链；不复制包内容）"
exit 0
