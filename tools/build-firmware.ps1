# 构建砾固件（双板骨架，LI043）：默认 STM32F103C8T6；-Board gd32f407 构 GD32F407VET6 骨架。
# 产物：<输出目录>\jishim.elf、jishim.bin、jishim.hex、jishim.map
# 用法：.\tools\build-firmware.ps1 [-Board f103|gd32f407] [-Example 你好]

param(
    [ValidateSet("f103", "gd32f407")]
    [string]$Board = "f103",
    [string]$Example = "你好",
    # 额外宏，用于体积/观测两档对照，例如 -Define "-DJM_STACK_DIAG=0"
    [string[]]$Define = @(),
    # LI029 延迟取证构建：DWT CYCCNT + PendSV/SysTick/EXTI 插桩，只跑测量演示（仅 f103）
    [switch]$Latency
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot "toolchains.ps1")

if (-not $ArmGcc) { throw "找不到 arm-none-eabi-gcc（设置 JM_ARM_GCC）" }

# specs 要用绝对路径：本机工具链按相对名查找会失败
$tcRoot = Split-Path (Split-Path $ArmGcc)
$NanoSpecs = Join-Path $tcRoot "arm-none-eabi/lib/nano.specs"
$NosysSpecs = Join-Path $tcRoot "arm-none-eabi/lib/nosys.specs"
foreach ($p in @($NanoSpecs, $NosysSpecs)) {
    if (-not (Test-Path $p)) { throw ("找不到 specs 文件：" + $p) }
}

Push-Location $root
try {
    $boardDir = Join-Path "boards" $Board
    $commonDir = "boards/common"
    $isF103 = ($Board -eq "f103")
    if ($Latency -and -not $isF103) {
        throw "-Latency 只支持 f103（GD32F407 的延迟取证在 LI046）"
    }
    if ($isF103) {
        $out = "build/stm32"
        $cpu = "cortex-m3"
        $startup = "$boardDir/startup_stm32f103c8.s"
        $linker = "$boardDir/stm32f103c8.ld"
        $portSrc = "$boardDir/stm32f103_port.c"
        $nativeSrc = "$boardDir/f103_native.c"
        $mainSrc = "$boardDir/main.c"
    }
    else {
        $out = "build/gd32f407"
        $cpu = "cortex-m4"
        $startup = "$boardDir/startup_gd32f407.s"
        $linker = "$boardDir/gd32f407.ld"
        $portSrc = "$boardDir/gd32f407_port.c"
        $nativeSrc = "$boardDir/gd32f407_native.c"
        $mainSrc = "$boardDir/main.c"
    }
    New-Item -ItemType Directory -Force -Path $out | Out-Null

    # 延迟取证：不改仓库里的切换汇编，构建时在 PendSV 入口/出口插入两个 C 调用。
    $asmPort = "$commonDir/jmk_port_cm3.s"
    $extraDefs = @()
    $extraSrc = @()
    if ($Latency) {
        $asmPort = Join-Path $out "jmk_port_cm3_lat.s"
        $text = [IO.File]::ReadAllText((Join-Path $root "$commonDir/jmk_port_cm3.s"))
        $entry = '(PendSV_Handler:\r?\n)(\s*mrs r0, psp)'
        $text = [regex]::Replace(
            $text,
            $entry,
            "`$1    push {r0, lr}`r`n    bl jmk_lat_switch_enter`r`n    pop {r0, lr}`r`n`$2"
        )
        $exit = '(msr psp, r0\r?\n\s*isb\r?\n)(\s*bx lr\s*/\* 异常返回)'
        $text = [regex]::Replace(
            $text,
            $exit,
            "`$1    push {r0, lr}`r`n    bl jmk_lat_switch_exit`r`n    pop {r0, lr}`r`n`$2"
        )
        if (-not $text.Contains("jmk_lat_switch_enter") -or -not $text.Contains("jmk_lat_switch_exit")) {
            throw "PendSV 插桩失败：jmk_port_cm3.s 的入口/出口写法已变化"
        }
        [IO.File]::WriteAllText($asmPort, $text, (New-Object System.Text.UTF8Encoding($false)))
        $extraDefs = @("-DJM_LATENCY_DEMO=1", "-DJMK_IPC_DEMO=0")
        $extraSrc = @("$commonDir/jmk_latency.c")
        Write-Host "== 延迟取证构建：PendSV/SysTick/EXTI 插桩 + DWT CYCCNT"
    }

    Write-Host "== 1/6 构建 micc"
    # cargo 把进度（含 Finished）写到 stderr；Stop 会把任意 stderr 当成致命错误。
    # 这里只看退出码：成功时不打印 cargo 的进度噪声，失败时才把它的输出带出来。
    $savedEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    $cargoLog = & cargo build --release --manifest-path "compiler/Cargo.toml" 2>&1
    $cargoExit = $LASTEXITCODE
    $ErrorActionPreference = $savedEap
    if ($cargoExit -ne 0) {
        $cargoLog | Out-Host
        throw "micc 构建失败"
    }
    $micc = "compiler/target/release/micc" + $ExeSuffix

    Write-Host "== 2/6 校验原生表头（与 compiler/src/native_spec.rs 同源）"
    & $micc --check-native
    if ($LASTEXITCODE -ne 0) { throw "原生表头与规格不一致" }

    Write-Host "== 3/6 编译示例为 .jmb（保留调试段另存，内嵌用剥离版）"
    # app.debug.jmb 只给体积报告算「剥离前/后」两个数，不进固件。
    & $micc ("examples/" + $Example + ".jsh") -o "$out/app.debug.jmb" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw ("编译失败：" + $Example + ".jsh") }
    & $micc ("examples/" + $Example + ".jsh") -o "$out/app.jmb" --strip-debug | Out-Null
    if ($LASTEXITCODE -ne 0) { throw ("编译失败：" + $Example + ".jsh") }

    Write-Host "== 4/6 生成内嵌字节数组"
    # 格式的唯一来源是 `micc --emit-blob`；这里不再内联拼 C 数组，避免两份实现漂移。
    & $micc --emit-blob "$out/app.jmb" -o "$out/jm_blob.c"
    if ($LASTEXITCODE -ne 0) { throw "生成 jm_blob.c 失败" }

    Write-Host "== 5/6 交叉编译并链接"
    $src = @(
        "runtime/src/jm_heap.c", "runtime/src/jm_vm.c", "runtime/src/jm_builtin.c",
        "runtime/src/jm_loader.c", "runtime/src/jm_error.c",
        "runtime/src/jm_native.c",
        "runtime/src/jm_debug.c",
        $portSrc,
        $nativeSrc,
        "$commonDir/jmk.c",
        $mainSrc,
        "$out/jm_blob.c"
    )
    & $ArmGcc `
        "-mcpu=$cpu" -mthumb -std=c99 -Os -g `
        -Wall -Wextra -ffreestanding -fno-common `
        -fdata-sections -ffunction-sections `
        -DJM_HEAP_SIZE=6144 `
        -DJM_THREADED=0 `
        @Define `
        @extraDefs `
        -I "runtime/include" -I "runtime/src" -I $boardDir -I $commonDir `
        -nostartfiles `
        -T $linker `
        "-Wl,--gc-sections" "-Wl,--print-memory-usage" `
        "-Wl,-Map=$out/jishim.map" `
        "-specs=$NanoSpecs" "-specs=$NosysSpecs" `
        $startup `
        $asmPort `
        $src `
        @extraSrc `
        -o "$out/jishim.elf"
    if ($LASTEXITCODE -ne 0) { throw "链接失败" }

    Write-Host "== 6/6 生成 bin / hex 并统计体积"
    $objcopy = Join-Path (Split-Path $ArmGcc) ("arm-none-eabi-objcopy" + $ExeSuffix)
    & $objcopy -O binary "$out/jishim.elf" "$out/jishim.bin"
    & $objcopy -O ihex "$out/jishim.elf" "$out/jishim.hex"
    if ($ArmSize) {
        & $ArmSize "$out/jishim.elf"
    }
    Write-Host ("固件产物：" + (Join-Path $root $out) + "/jishim.{elf,bin,hex}")
}
finally {
    Pop-Location
}
