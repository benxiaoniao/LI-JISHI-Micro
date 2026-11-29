# 静态包站（LI061）：实现已收进 `micc site`，这里只保留原来的参数形状给脚本与文档使用。
# 产物：index.html + index.json + pkg/<包名>/index.html + .nojekyll，样式与搜索全部内联，无外链依赖。
param(
    [string]$Index = "砾索引.toml",
    [string]$Out = "build/包站",
    [string]$Pubkey = "",
    [string]$Identity = "li"
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot "toolchains.ps1")
$micc = Join-Path $root ("compiler/target/release/micc" + $ExeSuffix)

if (-not (Test-Path $micc)) {
    throw ("包站生成失败：找不到 " + $micc + "；先运行 tools/build.ps1")
}
if (-not (Test-Path $Index)) {
    throw ("包站生成失败：找不到索引 " + $Index + "（用 -Index 指定）")
}

$argv = @("site", "--索引", (Resolve-Path $Index).Path, "--出", $Out)
if ($Pubkey) {
    if (-not (Test-Path $Pubkey)) {
        throw ("包站生成失败：找不到公钥允许列表 " + $Pubkey)
    }
    $argv += @("--公钥", (Resolve-Path $Pubkey).Path, "--签名身份", $Identity)
}

& $micc @argv
if ($LASTEXITCODE -ne 0) {
    throw "包站生成失败"
}
