# LI064：堆 / 环泄漏评估的复现脚本。
# 用 heap_probe 跑 tests/bench/heap 下的夹具，打印「堆总量 / 运行后仍占用」；
# 仍占用 = 引用计数回收不掉的部分（环泄漏），对照直链用例应接近 0。
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot "toolchains.ps1")

Push-Location $root
try {
    $micc = Join-Path $root ("compiler/target/release/micc" + $ExeSuffix)
    if (-not (Test-Path $micc)) { throw "先构建 micc：$micc" }
    if (-not $HostGcc) { throw "没有主机 gcc" }

    $stdFlag = if ($ExeSuffix -eq "") { "-std=gnu99" } else { "-std=c99" }
    New-Item -ItemType Directory -Force -Path "build/heap" | Out-Null
    & $HostGcc $stdFlag -Wall -Wextra -O2 `
        -I "runtime/include" -I "runtime/src" `
        "runtime/src/jm_heap.c" "runtime/src/jm_vm.c" "runtime/src/jm_builtin.c" `
        "runtime/src/jm_loader.c" "runtime/src/jm_error.c" "runtime/src/jm_native.c" `
        "runtime/src/jm_debug.c" "runtime/port/host/jm_port_host.c" `
        "tests/bench/heap_probe.c" `
        -o ("build/heap/heap_probe" + $ExeSuffix)
    if ($LASTEXITCODE -ne 0) { throw "heap_probe 构建失败" }

    $probe = Join-Path $root ("build/heap/heap_probe" + $ExeSuffix)
    # 编译与运行都用 ASCII 文件名：CI 上原生程序拿到的中文路径会被转成 "?"（与固件构建里的 ASCII 暂存目录同理）。
    $i = 0
    Get-ChildItem "tests/bench/heap" -Filter "*.jsh" | Sort-Object Name | ForEach-Object {
        $i++
        $name = $_.BaseName
        $src = "build/heap/case$i.jsh"
        $jmb = "build/heap/case$i.jmb"
        Copy-Item $_.FullName $src -Force
        & $micc $src -o $jmb | Out-Null
        if ($LASTEXITCODE -ne 0) { throw ("编译失败：" + $_.Name) }
        $line = (& $probe $jmb 2>&1 | Out-String).Trim()
        Write-Host ("  " + $name.PadRight(10) + " " + $line)
    }
}
finally {
    Pop-Location
}
