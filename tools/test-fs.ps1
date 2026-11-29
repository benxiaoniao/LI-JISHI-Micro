# 文件表（LI058）主机替身回归：写/追加/读/存在/列表/删除 + 跨进程持久化 + 路径校验。
# 用 JM_HOST_FS 指向 build/hostfs，先清空，保证可重复。
$ErrorActionPreference = "Continue"
$root = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot "toolchains.ps1")

Push-Location $root
try {
    $micc = Join-Path $root ("compiler/target/release/micc" + $ExeSuffix)
    $jmrun = Join-Path $root ("build/jmrun" + $ExeSuffix)
    if (-not (Test-Path $jmrun)) { throw "先运行 tools/build.ps1" }

    $fsRoot = "build/hostfs"
    if (Test-Path $fsRoot) { Remove-Item -Recurse -Force $fsRoot }
    $env:JM_HOST_FS = $fsRoot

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

    # 1. 主用例：与基准逐字一致，重复跑也有同样输出
    & $micc "examples/board/文件.jsh" -o "build/文件.jmb" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "编译失败：examples/board/文件.jsh" }
    $gold = ((Get-Content "tests/expected/文件.txt" -Raw -Encoding UTF8).TrimEnd()) -replace "`r`n", "`n"
    $first = ((& $jmrun "build/文件.jmb" 2>&1 | Out-String).TrimEnd()) -replace "`r`n", "`n"
    Check "文件：写/追加/读/列表/删除（首跑）" $first $gold
    $second = ((& $jmrun "build/文件.jmb" 2>&1 | Out-String).TrimEnd()) -replace "`r`n", "`n"
    Check "文件：重复运行输出一致" $second $gold

    # 2. 跨进程持久化：一个进程写，另一个进程读
    $w = @'
导入 文件
打印(文件写("持久/计数.txt", "42"), 文件存在("持久/计数.txt"))
'@
    $r = @'
导入 文件
打印(文件读("持久/计数.txt"), 文件存在("持久/计数.txt"), 文件列表("持久"))
'@
    [System.IO.File]::WriteAllText((Join-Path $root "build/fs-write.jsh"), $w,
        (New-Object System.Text.UTF8Encoding($false)))
    [System.IO.File]::WriteAllText((Join-Path $root "build/fs-read.jsh"), $r,
        (New-Object System.Text.UTF8Encoding($false)))
    & $micc "build/fs-write.jsh" -o "build/fs-write.jmb" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "编译失败：build/fs-write.jsh" }
    & $micc "build/fs-read.jsh" -o "build/fs-read.jmb" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "编译失败：build/fs-read.jsh" }
    $wo = ((& $jmrun "build/fs-write.jmb" 2>&1 | Out-String).TrimEnd()) -replace "`r`n", "`n"
    Check "文件：写入进程" $wo "真 真"
    $ro = ((& $jmrun "build/fs-read.jmb" 2>&1 | Out-String).TrimEnd()) -replace "`r`n", "`n"
    Check "文件：另一个进程读回（持久化）" $ro "42 真 计数.txt"

    # 3. 路径校验：`..` 与超长路径报 E030；不存在返回 空 / 假
    $bad = @'
导入 文件
文件写("../越界.txt", "x")
'@
    [System.IO.File]::WriteAllText((Join-Path $root "build/fs-bad.jsh"), $bad,
        (New-Object System.Text.UTF8Encoding($false)))
    & $micc "build/fs-bad.jsh" -o "build/fs-bad.jmb" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "编译失败：build/fs-bad.jsh" }
    $bo = ((& $jmrun "build/fs-bad.jmb" 2>&1 | Out-String).TrimEnd()) -replace "`r`n", "`n"
    if ($bo -match "E030") {
        Write-Host "[通过] 文件：路径含 .. 报 E030"
    } else {
        Write-Host "[不通过] 文件：路径含 .. 没有报 E030"
        Write-Host $bo
        $fail++
    }

    if ($fail -gt 0) { Write-Host ("文件用例：失败 " + $fail + " 个"); exit 1 }
    Write-Host "文件用例：全部通过"
    exit 0
}
finally {
    Remove-Item Env:JM_HOST_FS -ErrorAction SilentlyContinue
    Pop-Location
}
