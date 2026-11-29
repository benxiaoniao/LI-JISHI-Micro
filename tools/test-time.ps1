# 时间表（LI059）主机回归：纪元格式化、时区偏移、默认值、参数校验。
# 时钟本身随机器走，所以只比对「固定时间戳 + 固定偏移」的结果，以及时间戳的范围。
$ErrorActionPreference = "Continue"
$root = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot "toolchains.ps1")

Push-Location $root
try {
    $micc = Join-Path $root ("compiler/target/release/micc" + $ExeSuffix)
    $jmrun = Join-Path $root ("build/jmrun" + $ExeSuffix)
    if (-not (Test-Path $jmrun)) { throw "先运行 tools/build.ps1" }

    $fail = 0
    function Check([string]$name, [string]$actual, [string]$want) {
        if ($actual -eq $want) {
            Write-Host ("[通过] " + $name)
        } else {
            Write-Host ("[不通过] " + $name)
            Write-Host ("  期望：`n" + $want)
            Write-Host ("  实际：`n" + $actual)
            $script:fail++
        }
    }

    function Run([string]$src, [string]$tag) {
        $jsh = "build/time-$tag.jsh"
        $jmb = "build/time-$tag.jmb"
        [System.IO.File]::WriteAllText((Join-Path $root $jsh), $src,
            (New-Object System.Text.UTF8Encoding($false)))
        & $micc $jsh -o $jmb | Out-Null
        if ($LASTEXITCODE -ne 0) { throw ("编译失败：" + $jsh) }
        return ((& $jmrun $jmb 2>&1 | Out-String).TrimEnd()) -replace "`r`n", "`n"
    }

    $main = @'
导入 时间
打印("纪元:", 格式化时间(0, 0))
打印("东八:", 格式化时间(0, 8))
打印("西五:", 格式化时间(0, -5))
打印("偏移默认:", 时区偏移())
打印("设置:", 时间设置(8))
打印("偏移:", 时区偏移())
打印("默认:", 格式化时间(0))
打印("设置西五:", 时间设置(-5))
打印("西五默认:", 格式化时间(0))
打印("时间戳范围:", 时间戳() > 0, 时间戳() < 268435455)
'@
    $want = @'
纪元: 2026-01-01 00:00:00
东八: 2026-01-01 08:00:00
西五: 2025-12-31 19:00:00
偏移默认: 8
设置: 0
偏移: 8
默认: 2026-01-01 08:00:00
设置西五: 0
西五默认: 2025-12-31 19:00:00
时间戳范围: 真 真
'@
    Check "时间：纪元/时区/默认偏移" (Run $main "main") (($want.TrimEnd()) -replace "`r`n", "`n")

    $badTz = @'
导入 时间
令 结果 = 格式化时间(0, 15)
打印(结果)
'@
    $out = Run $badTz "badtz"
    if ($out -match "E030") {
        Write-Host "[通过] 时间：时区越界报 E030"
    } else {
        Write-Host "[不通过] 时间：时区越界没有报 E030"
        Write-Host $out
        $fail++
    }

    $badTimeout = @'
导入 时间
令 结果 = 时间设置(8, 500)
打印(结果)
'@
    $out = Run $badTimeout "badtimeout"
    if ($out -match "E030") {
        Write-Host "[通过] 时间：超时越界报 E030"
    } else {
        Write-Host "[不通过] 时间：超时越界没有报 E030"
        Write-Host $out
        $fail++
    }

    if ($fail -gt 0) { Write-Host ("时间用例：失败 " + $fail + " 个"); exit 1 }
    Write-Host "时间用例：全部通过"
    exit 0
}
finally {
    Pop-Location
}
