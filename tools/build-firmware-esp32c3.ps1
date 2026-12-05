# 构建砾固件（ESP32-C3）：micc 编译 .jmb -> 生成内嵌数组 -> 镜像到 ASCII 目录 -> idf.py 构建。
# 产物：build\esp32c3\jishi_esp32c3.bin / .elf / .map
# 用法：.\tools\build-firmware-esp32c3.ps1 [-Example 你好] [-IdfPath D:\esp\esp-idf] [-Flash -Port COM6]
#
# 为什么要镜像：riscv32-esp-elf-gcc 在 Windows 上不接受含中文的绝对路径
# （命令行和 .rsp 都一样，会报 sdkconfig.h: No such file or directory），
# 而 ESP-IDF 的 CMake 会把构建目录解析回真实路径。这里把需要的源码同步到
# 纯 ASCII 的暂存目录再构建，产物回拷到仓库的 build\esp32c3\。

param(
    [string]$Example = "你好",
    # 直接指定 .jsh 绝对路径（用于带凭据的本地实验，凭据不进仓库）
    [string]$ExampleFile = "",
    [string]$IdfPath = $(if ($env:IDF_PATH) { $env:IDF_PATH } else { "D:\esp\esp-idf" }),
    # ASCII 暂存目录（默认在 TEMP 下：路径纯 ASCII，且允许脚本清理旧配置）
    [string]$Stage = "$env:TEMP\jishi-esp32c3-src",
    # 只生成字节码，不跑 idf.py
    [switch]$NoBuild,
    # OTA 断电回滚取证：不自动确认新固件（镜像保持 pending-verify）
    [switch]$NoConfirm,
    # 构建后直接烧录
    [switch]$Flash,
    [string]$Port = "COM6",
    # 额外传给 micc 的参数（如 -MiccArgs --no-super），用于 A/B 对照实验
    [string[]]$MiccArgs = @(),
    # LI069 诊断/取证构建：
    #   -StackDiag   记录并打印 VM 值栈峰值（热路径多一次比较，默认关）
    #   -FaultStack  注入任务栈溢出（小栈任务写穿栈底，验证金丝雀钩子）
    #   -FaultWdt    注入看门狗超时（主任务不喂狗，验证复位原因上报）
    [switch]$StackDiag,
    [switch]$FaultStack,
    [switch]$FaultWdt
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot

if (-not (Test-Path (Join-Path $IdfPath "export.ps1"))) {
    throw ("找不到 ESP-IDF：$IdfPath（先跑 install.ps1 esp32c3）")
}

function Sync-Tree([string]$src, [string]$dst, [string[]]$xd = @(), [string[]]$xf = @()) {
    New-Item -ItemType Directory -Force -Path $dst | Out-Null
    $args = @($src, $dst, "/E", "/NFL", "/NDL", "/NJH", "/NJS", "/NP", "/R:1", "/W:1")
    if ($xd.Count -gt 0) { $args += "/XD"; $args += $xd }
    if ($xf.Count -gt 0) { $args += "/XF"; $args += $xf }
    & robocopy @args | Out-Null
    if ($LASTEXITCODE -ge 8) { throw ("robocopy 失败：" + $src + " -> " + $dst) }
}

Push-Location $root
try {
    $out = "build/esp32c3"
    New-Item -ItemType Directory -Force -Path $out | Out-Null

    Write-Host "== 1/4 构建 micc"
    $savedEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    $cargoLog = & cargo build --release --manifest-path "compiler/Cargo.toml" 2>&1
    $cargoExit = $LASTEXITCODE
    $ErrorActionPreference = $savedEap
    if ($cargoExit -ne 0) {
        $cargoLog | Out-Host
        throw "micc 构建失败"
    }
    $micc = "compiler/target/release/micc.exe"

    Write-Host "== 2/4 校验原生表头"
    & $micc --check-native
    if ($LASTEXITCODE -ne 0) { throw "原生表头与规格不一致" }

    Write-Host "== 3/4 编译示例并生成内嵌数组"
    $srcJsh = if ($ExampleFile -ne "") { $ExampleFile } else { "examples/" + $Example + ".jsh" }
    & $micc $srcJsh -o "$out/app.jmb" --strip-debug @MiccArgs | Out-Null
    if ($LASTEXITCODE -ne 0) { throw ("编译失败：" + $srcJsh) }
    & $micc --emit-blob "$out/app.jmb" -o "$out/jm_blob.c"
    if ($LASTEXITCODE -ne 0) { throw "生成 jm_blob.c 失败" }

    if ($NoBuild) {
        Write-Host ("字节码与内嵌数组已生成：" + (Join-Path $root $out))
        return
    }

    Write-Host ("== 4/4 同步到 ASCII 暂存目录并构建：" + $Stage)
    Sync-Tree "runtime" (Join-Path $Stage "runtime")
    Sync-Tree "boards/esp32c3" (Join-Path $Stage "boards/esp32c3") @("build") @("sdkconfig")
    New-Item -ItemType Directory -Force -Path (Join-Path $Stage "blob") | Out-Null
    Copy-Item "$out/jm_blob.c" (Join-Path $Stage "blob/jm_blob.c") -Force

    # sdkconfig 一旦生成就不会再读 sdkconfig.defaults；默认配置改过就删掉让它重新生成。
    $stageProj = Join-Path $Stage "boards/esp32c3"
    $stageCfg = Join-Path $stageProj "sdkconfig"
    $stageDef = Join-Path $stageProj "sdkconfig.defaults"
    if ((Test-Path $stageCfg) -and (Test-Path $stageDef) -and
        ((Get-Item $stageDef).LastWriteTime -gt (Get-Item $stageCfg).LastWriteTime)) {
        Remove-Item $stageCfg -Force
        Write-Host "   sdkconfig.defaults 已更新，重建 sdkconfig"
    }

    # export.ps1 用 python 打印激活信息（stderr），在 Stop 策略下会被当成终止错误。
    $savedEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    . (Join-Path $IdfPath "export.ps1") *>&1 | Out-Null
    $ErrorActionPreference = $savedEap
    $env:IDF_TARGET = "esp32c3"
    # 仓库路径含中文时 ccache 的 std::filesystem 也会报 Illegal byte sequence，直接关掉。
    $env:CCACHE_DISABLE = "1"
    $proj = Join-Path $Stage "boards/esp32c3"
    $build = Join-Path $Stage "build/idf"
    $blob = Join-Path $Stage "blob/jm_blob.c"

    & idf.py -C $proj -B $build -D "JISHI_BLOB_C=$blob" -D "IDF_CCACHE_ENABLE=OFF" -D ("JM_OTA_NO_CONFIRM=" + $(if ($NoConfirm) { "1" } else { "0" })) -D ("JM_STACK_DIAG=" + $(if ($StackDiag) { "1" } else { "0" })) -D ("JM_FAULT_STACK=" + $(if ($FaultStack) { "1" } else { "0" })) -D ("JM_FAULT_WDT=" + $(if ($FaultWdt) { "1" } else { "0" })) build
    if ($LASTEXITCODE -ne 0) { throw "idf.py 构建失败" }

    foreach ($name in @("jishi_esp32c3.bin", "jishi_esp32c3.elf", "jishi_esp32c3.map")) {
        $p = Join-Path $build $name
        if (Test-Path $p) { Copy-Item $p (Join-Path $out $name) -Force }
    }
    # 发布/手工烧录还需要引导、分区表与初始 otadata：一起拷到产物目录。
    # 双 OTA 布局下 otadata（0xd000）决定从哪一槽启动，空片必须写入初始值。
    foreach ($pair in @(
        @{ src = "bootloader/bootloader.bin"; dst = "bootloader.bin" },
        @{ src = "partition_table/partition-table.bin"; dst = "partition-table.bin" },
        @{ src = "ota_data_initial.bin"; dst = "ota_data_initial.bin" }
    )) {
        $p = Join-Path $build $pair.src
        if (Test-Path $p) { Copy-Item $p (Join-Path $out $pair.dst) -Force }
    }

    # OTA 镜像：应用镜像原样即 OTA 载荷（写进非运行槽），另出清单记录长度与哈希。
    $appBin = Join-Path $out "jishi_esp32c3.bin"
    if (Test-Path $appBin) {
        $otaBin = Join-Path $out "jishi_esp32c3.ota.bin"
        Copy-Item $appBin $otaBin -Force
        $otaSize = (Get-Item $otaBin).Length
        $manifest = [ordered]@{
            schema = "jishi.ota/1"
            board = "esp32c3"
            file = "jishi_esp32c3.ota.bin"
            size = $otaSize
            sha256 = (Get-FileHash $otaBin -Algorithm SHA256).Hash.ToLower()
            no_confirm = [bool]$NoConfirm
        }
        $json = (($manifest | ConvertTo-Json) -replace "`r`n", "`n") + "`n"
        [System.IO.File]::WriteAllText((Join-Path $out "ota.json"), $json,
            (New-Object System.Text.UTF8Encoding($false)))
        Write-Host ("OTA 镜像：" + $otaBin + "（" + $otaSize + " B）")
    }
    Write-Host ("固件产物：" + (Join-Path $root $out) + "\jishi_esp32c3.bin")

    if ($Flash) {
        Write-Host ("== 烧录到 " + $Port)
        & idf.py -C $proj -B $build -p $Port flash
        if ($LASTEXITCODE -ne 0) { throw "烧录失败" }
    }
}
finally {
    Pop-Location
}
