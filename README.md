<p align="center"><img src="icon/砾-icon.svg" width="128" height="128" alt="砾"></p>

# 砾（LI）

> **基石语言（JISHI）面向单片机的分支。**
> 仓库名：`LI-JISHI-Micro` · 语言名：**砾** · 许可证：[MIT-0](LICENSE)
> 最新版本：**[v0.1.5](https://github.com/benxiaoniao/LI-JISHI-Micro/releases/tag/v0.1.5)**（2026-12-13）

砾保留基石的中文关键字与缩进写法，但把「值、指令、内存、错误」全部重新设计成能在
**STM32F103C8T6（Cortex-M3，64 KB Flash / 20 KB SRAM）** 上活下来的尺寸：

```
PC 上：  .jsh 源码 ──micc──▶  .jmb 微字节码
芯片上：.jmb ──libjishim（C99）──▶ 虚拟机 ──▶ JMK 任务内核
```

本文面向第一次拿到仓库的人：先说什么能用，再说怎么构建、怎么烧、怎么看串口，最后列目录与限制。
设计取舍见 [docs/路径图.md](docs/路径图.md)，字节码契约见 [docs/微字节码规格.md](docs/微字节码规格.md)。

---

## 1. 现在有什么

| 组成 | 内容 |
|------|------|
| 编译器 `micc` | Rust 实现，`.jsh → .jmb`；词法（中文标识符 / 全角归一化 / 4 空格缩进）、语法、作用域、代码生成、反汇编（`--dump`） |
| 字节码 | `.jmb`（JMB v8，加载器同时接受 v5/v6/v7/v8 旧包），变长指令 1/2/3 字节，4 字节值 + 29 位整数；小数是 Q12 定点堆对象；闭包是带捕获表的堆对象；异常用 `TRY/TRY_END/THROW`；类表（字段/方法名、`初始化` 代码与父类下标）随包存放；`+= / -=` 常量拆成超指令（`ADD_GLOBAL_IMM` / `ADD_LOCAL_IMM`），零参顶层函数可静态调用（`CALL_STATIC`，名字被赋值过就自动退回动态），字段/局部累加合成 `ADD_FIELD_LOCAL` / `ADD_LOCAL_LOCAL`，默认开启、`--no-super` 可关；文件尾可选语句级调试段（可剥离） |
| 运行时 `libjishim` | C99、零依赖：`jm_loader`（读包）/ `jm_heap`（静态堆 + 引用计数）/ `jm_vm`（栈机）/ `jm_builtin`（内建）/ `jm_native`（原生绑定）/ `jm_error`（错误码） |
| 语言能力 | `令`/赋值/复合赋值、`如果/否则如果/否则`、`当`、`循环 N 次`、`遍历`（容器与闭区间 `起..止`，实例可自定义 `迭代()`/`下一个()`）、`中断/继续`、`函数/返回/递归`、闭包（值捕获、只读）、`抛出/抛出 码, 消息`（捕获块里用 `错误码()` 读回）/`尝试/捕获/确保`/`表达式?`（捕获块里原样重抛）、`匹配`（整数/区间/枚举/列表解构 `[甲, 乙]`/字典解构 `{键: 值}`，可嵌套）、类（`类`/`新建`/`本`/字段与方法/单继承 `继承`，方法可覆写，`超.方法(...)` 静态调父类实现，`最终` 禁止继承/覆写）、轻量记录 `记录`（值语义、编译期展开成连续局部槽，不进堆）、类型标注（默认忽略，`--strict-type` 校验）、顶层 `私有` 修饰、空值合并 `??` 与安全访问 `?.` / `?[`；列表、字典、文本（UTF-8 码点）、小数（Q12 定点） |
| 内建 | `打印 文本 整数 小数 长度 范围 类型 总和 最大 最小 绝对值 错误码 是实例` |
| 标准库模块 | `导入 文本`：子串/查找/替换/分割/连接/去空白/转大写/转小写；`导入 列表`：追加/插入/移除/切片/反转/排序/查找；`导入 字典`：键列表/包含/合并/移除键/默认值。未导入时名字不存在（E112） |
| 标准库源码包 | `标准库/集合`（0.1.0）：`映射/过滤/归约/任意/全部`；`标准库/JSON`（0.1.0）：`编码/解码`（对象、数组、转义、`\uXXXX` 与代理对、真/假/空；小数按 Q12）；`标准库/数学`（0.1.0）：`阶乘/整数幂/最大公约数/最小公倍数/质数判定`（越界抛错）；`标准库/随机`（0.1.0）：`设种子/下一个/取值/区间`（LCG，同种子可复现）；`标准库/格式化`（0.1.0）：`补零/千分位/百分比`；`标准库/断言库`（0.1.0）：`相等/不等/近似/应抛错`（包名不能叫 `断言`——它是关键字）；`标准库/校验`（0.1.0）：`CRC16/CRC16十六进制/校验和/异或校验`；`标准库/日期`（0.1.0）：`闰年/每月天数/日期时间转时间戳/时间戳转日期/加天数/日期差/星期/星期名称/格式化日期`（砾纪元 2026-01-01 UTC）；`标准库/环形缓冲`（0.1.0）：类 `环形缓冲`（定长 FIFO，满时覆盖最旧值）。纯砾源码、随包合并进调用方 `.jmb`，固件常驻 0 B |
| JMK 内核 | 抢占式固定优先级调度（PendSV 切换）、SysTick 1 kHz、6 个用户任务 + 空闲任务、4 档优先级、动态栈池（默认 3200 B）或静态 6×512 B、信号量、消息队列、毫秒延时/让出 |
| 板级原生表 | `引脚`（5 项）、`ADC`（2 项）、`定时器`（3 项）、`任务`（2 项）、`队列`（4 项）、`信号量`（3 项）、`外部中断`（4 项）；由 `compiler/src/native_spec.rs` 单一事实来源生成 `runtime/include/jm_native_table.h`，板级与主机端口共用 |
| ESP32-C3 原生表 | `网络`（9 项，含 HTTP 超时/重试/分块）、`消息`（6 项，MQTT + TLS）、`升级`（5 项，OTA + 双槽回滚）、`蓝牙`（9 项，UART + 状态双服务、配对/加密）、`系统`（3 项），以及名字与 F103 一致的基础外设 `引脚/ADC/定时器/总线`；只在 `boards/esp32c3` 登记 |
| 语言卡 | [docs/语言卡.md](docs/语言卡.md) + [spec/langcard.json](spec/langcard.json)，由操作码/原生表/内建/错误码渲染；`--check-langcard` 防漂移 |
| 规范校验 | `--check-native`、`--check-langcard` 进构建链路，头文件或语言卡落后于规范即失败 |
| 可复现工具链 | `tools/toolchains/toolchain.lock.json` + `tools/fetch-toolchain.ps1`，按锁文件哈希安装 |
| 语言服务器 | `micc lsp`（stdio JSON-RPC）：诊断、语言卡补全、跳转到定义、格式化；宿主侧 0 B，编辑器只做客户端 |
| 调试适配器 | `micc dap`（stdio DAP）：断点/条件断点/变量/调用栈/单步/继续；后端仍是 `jmrun --dbg --事件流`，宿主侧 0 B |
| 编辑器扩展 | `editors/vscode`（可选）：高亮、LSP 诊断/补全/定义/格式化、`F5` 运行、`F9` 多断点 / `Shift+F9` 条件断点 / `--task` 过滤；有断点时走 DAP 调试会话（变量与调用栈面板）；只调 `micc` / `jmrun`，不占固件空间 |

上板验证记录在 [docs/verification/](docs/verification/)：ADC 零点（PA0 接 GND）、
ADC 满量程（PA0 接 3V3）、以及第四轮读到 4094 触发 E023 的故障与修复对照。

---

## 2. 构建

需要：Rust（构建 `micc`）、主机 C 编译器（构建 `jmrun`）、`arm-none-eabi-gcc`（构建固件）、
Node.js 18+（仅编辑器扩展需要）。

```powershell
# 一次装好 ARM 工具链（按锁文件哈希校验；默认装到 ASCII 缓存目录）
powershell -ExecutionPolicy Bypass -File tools\fetch-toolchain.ps1
```

已装过时脚本会提示「目录已存在，跳过」并正常退出（退出码 0）；要强制重装加 `-Force`，
要装进仓库自己的 `tools\toolchains\`（方便随仓库拷贝）加 `-Bundle`。
Rust、主机 gcc 的下载地址与版本要求见 [docs/工具链.md](docs/工具链.md) 第 1–3 步。

工具链解析顺序与路径覆盖见 [tools/toolchains.ps1](tools/toolchains.ps1) 与 [docs/工具链.md](docs/工具链.md)：
包内 `tools/toolchains/<名字>/bin` → 外部缓存（`%LOCALAPPDATA%\jishi\toolchains`）→
环境变量 `JM_HOST_GCC` / `JM_ARM_GCC` / `JM_ARM_SIZE` → `PATH`。
仓库路径含中文时，工具链必须放外部缓存（MinGW 版 gcc/ld 用 ANSI 文件 API，中文目录下会找不到 crt/lib）。

### 2.1 主机构建 + 回归

```powershell
powershell -ExecutionPolicy Bypass -File tools\build.ps1
```

脚本依次做：构建 `micc` → 校验原生表头 → 生成 `runtime/include/jm_opcodes.h` →
构建 `build\jmrun.exe` → ABI v2 与 native 表运行期主机回归 → 编译 `examples\*.jsh` → 跑回归
（[test.ps1](tools/test.ps1) 输出用例、[test-errors.ps1](tools/test-errors.ps1) 错误码用例、
[test-lsp.js](tools/test-lsp.js) 语言服务器用例（需 node）、
[test-native-import.ps1](tools/test-native-import.ps1) 原生导入用例、
[test-packages.ps1](tools/test-packages.ps1) 包用例、
[test-debug.ps1](tools/test-debug.ps1) 调试表用例、
[test-arduino.ps1](tools/test-arduino.ps1) Arduino 库验收）。
只想构建不跑回归时加 `-SkipTests`；CI 拆成 `windows`（主机回归 + F103 固件）、`esp32c3`（ESP-IDF 固件）、`packages`、`cross-platform`（Ubuntu、macOS）四个 job，本地可用 `-SkipPackages` 跳过 `test-packages`。

单独编译/运行/反汇编：

```powershell
compiler\target\release\micc.exe examples\你好.jsh -o build\你好.jmb
build\jmrun.exe build\你好.jmb
compiler\target\release\micc.exe examples\斐波那契.jsh --dump
```

### 2.2 固件构建

```powershell
powershell -ExecutionPolicy Bypass -File tools\build-firmware.ps1 -Example 你好
powershell -ExecutionPolicy Bypass -File tools\build-firmware.ps1 -Example board\ADC采样
```

`-Example` 是相对 `examples\` 的路径（不带 `.jsh`）。默认 `-Board f103`，产物在 `build\stm32\`；
脚本会内嵌字节码、交叉编译运行时 + 板级端口 + JMK 内核，并打印 Flash/RAM 占用。
仓库里还留着一份 GD32F407 的板级骨架（`-Board gd32f407`），但它不在路线图内、也不参与任何验证。
第二块板的验证由 ESP32-C3 承担，见下。

#### ESP32-C3（RISC-V，LI044–LI051）

```powershell
# 一次性装 ESP-IDF（仓库外，约 2–3 GB）；版本与 CI 一致为 v5.4.4
git clone -b v5.4.4 --recursive https://github.com/espressif/esp-idf.git D:\esp\esp-idf
D:\esp\esp-idf\install.ps1 esp32c3

powershell -ExecutionPolicy Bypass -File tools\build-firmware-esp32c3.ps1 -Example 你好
powershell -ExecutionPolicy Bypass -File tools\build-firmware-esp32c3.ps1 -Example board\网络实验
powershell -ExecutionPolicy Bypass -File tools\build-firmware-esp32c3.ps1 -Example board\蓝牙实验
```

- 板级在 `boards\esp32c3`（ESP-IDF 工程，`boards\esp32c3\main` 内是端口、原生表和 `app_main`）。
- 控制台走芯片内置 USB-Serial/JTAG：插 Type-C 后电脑上出现的那个串口，波特率随便写（USB 虚拟串口）。
- Wi-Fi 只支持 **2.4 GHz**：5G SSID 连不上，联调请用 2.4G 热点。
- 时基用 `esp_timer`，延时/让出直接交 FreeRTOS；不移植 JMK 的 Cortex-M 切换汇编。
- 原生模块：`网络`（扫描/连接/状态/地址/HTTP GET/断开）、`蓝牙`（BLE 广播 + GATT 读写与通知）、
  `系统`（延时毫秒、休眠/深睡与唤醒源）、`时基`（毫秒计数、微秒计数，三块板同一语义）、`文件`（读写/追加/存在/列表/删除，LittleFS）、
  `时间`（SNTP 对时、格式化、时区偏移）。
  规格在 [compiler/src/native_spec.rs](compiler/src/native_spec.rs)，头文件与语言卡同源生成。
- 基础外设（LI047）：`导入 引脚 / ADC / 定时器 / 总线` 与 F103 同名同参数，引脚号直接用 GPIO 号 0–21
  （11–17 是片内 Flash）；自检示例 `examples\board\外设自检.jsh` 覆盖 GPIO 回读、定时器、ADC、I2C 扫描与 SPI 回环。
- 联网应用层（LI049）：`网络请求` 支持超时、重试与 `chunked`；`导入 消息` 是 MQTT 客户端（`mqtt://` 与
  `mqtts://`，TLS 用芯片内置根证书包）；JSON 用纯砾源码包 `标准库/JSON`（编码/解码，固件 0 B）。
  示例 `examples\board\消息实验.jsh`、`examples\board\HTTP请求.jsh`。
- 分区与 OTA（LI050）：`boards\esp32c3\partitions.csv` 是**双 OTA 槽**（`ota_0` / `ota_1` 各 0x1F0000 ≈ 1.94 MB，
  nvs 16 KB + otadata 8 KB + phy_init 4 KB），并开启 `CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE`。
  构建同时产出 `jishi_esp32c3.ota.bin` 与 `ota.json`（长度、sha256）；`导入 升级` 用 `升级网址` 下载镜像、
  `升级重启` 生效、`升级回滚` 回旧槽。断电回滚用 `-NoConfirm` 构建（镜像保持 pending-verify，复位即回滚）。
  示例 `examples\board\OTA实验.jsh`、`examples\board\OTA回滚.jsh`。
  上板实测（2026-11-28）：A（ota_0）经 HTTPS 升级到 ota_1 并固定；`-NoConfirm` 镜像复位后回滚到 ota_0，
  串口摘录见 [docs/verification/2026-11-28-li049-li050-serial.txt](docs/verification/2026-11-28-li049-li050-serial.txt)。
- BLE 应用扩展（LI051）：两个 GATT 服务——UART 型（`6e400001`，写 `…002`、读/通知 `…003`）与状态服务
  （`6e400010`，可读/可通知 `…011`）。`蓝牙配对` 开 LE Secure Connections + MITM + 绑定（静态密码 0–999999），
  `蓝牙加密` 查当前连接是否已加密，`蓝牙状态` 更新状态特征并推送通知。示例 `board/蓝牙状态`、`board/蓝牙吞吐`。
  电脑蓝牙实测（nRF/bleak 客户端）：配对码 123456 配对成功，连接期间板端 `加密=真`，读到状态并连续收到 8 条通知；
  吞吐 200 条 × 20 字节在 2.203 s 内收齐（≈1816 B/s 载荷）。
  手机实测（LI063，Redmi Note 13 Pro + nRF Connect）：LE Secure Connections + 绑定成功（首次因没及时输 PIN 超时，
  重连后通过），手机写入 `手机你好` 被 `蓝牙读取` 读到，订阅 `6e400011` 后通知到达；5 轮 × 200 条 × 20 字节
  每轮约 2.0 s（板侧 10 ms 节奏）。日志见 [docs/verification/2026-11-29-li063-phone-ble.txt](docs/verification/2026-11-29-li063-phone-ble.txt)。
- 休眠语义（LI052）：`休眠毫秒` 是 light sleep（RAM/VM 保留，定时唤醒），`深睡秒` 是 deep sleep
  （RAM 不保留，唤醒等价于复位，函数不返回）。只承诺这两种语义，不做长跑/电流验收。
  上板实测（2026-11-28）：`休眠毫秒(3000)` 返回 0，前后时基差 6000 ms / 6 000 411 µs，列表与长度原样保留
  并继续执行到结束；`深睡秒(5)` 连跑 30 轮，每轮都是完整启动横幅且脚本从头开始，端口消失到重新枚举
  5.37 s / 5.36 s。日志见 [docs/verification/2026-11-28-li052-sleep.txt](docs/verification/2026-11-28-li052-sleep.txt)。
  注意：深睡紧贴的最后一行打印会随 USB 掉电压掉，取证要看时间线。
- 低功耗事件模型（LI060）：在 `休眠毫秒`/`深睡秒` 之上补唤醒源——`深睡唤醒脚(引脚, 电平)`（C3 只有
  GPIO0–5）、`深睡唤醒定时(秒)`、`唤醒原因()`（0 定时 / 1 引脚 / 2 其他）。`深睡秒(0)` 表示不定时、
  只等已登记的唤醒源。示例 `examples\board\唤醒.jsh`；上板实测定时 8 秒一轮 `唤醒原因: 0`，
  把 GPIO3 接 3V3 后每轮 4.4 秒、`唤醒原因: 1`，拔线自动回到 8 秒节奏。
  日志见 [docs/verification/2026-11-29-li060-wake.txt](docs/verification/2026-11-29-li060-wake.txt)。
- 持久化存储（LI058）：`导入 文件` 提供 `文件读/文件写/文件追加/文件存在/文件列表/文件删除`，
  存储区是分区表里的 `storage`（64 KB，LittleFS；`joltwallet/littlefs` 组件）。路径写相对路径
  （不带前导 `/`、不能含 `..`、≤60 字节），写入会自动建父目录；内容 ≤1024 字节、单次最多读 2048 字节。
  F103 固件不登记这张表（调用会落到运行时「名字未定义」），主机端口用 `JM_HOST_FS`（默认 `build/hostfs`）做替身，
  同一份 `.jsh` 在主机与板上逐字同输出。示例 `examples\board\文件.jsh`、`examples\board\文件持久.jsh`；
  上板实测每次复位计数 +1（`第 2 → 3 → 4 次开机`），整片重烧应用后文件仍在。
  日志见 [docs/verification/2026-11-29-li058-serial.txt](docs/verification/2026-11-29-li058-serial.txt)。
- 时间（LI059）：`导入 时间` 提供 `时间设置(时区[, 超时])`（C3 上做 SNTP 对时）、`时间戳()`、
  `格式化时间([时间戳][, 时区])`、`时区偏移()`。时间用**砾纪元** `2026-01-01 UTC`
  （29 位整数装不下 Unix 秒，约到 2034-06 溢出）；没对时退回「编译时刻 + 开机时长」，
  编译时刻按 UTC 解释。F103 与主机只记时区、读软件时钟。示例 `examples/board/时间.jsh`。
  上板实测（真实 2.4G 热点）：`时间设置(8, 8000)` 返回 0，约 0.8 秒；本地 `15:05:36` 与 UTC `07:05:36` 相差 8 小时；
  未联网返回 2，超时返回 1（用不可达 NTP 地址本地注入复现，注入代码未提交）。
  日志见 [docs/verification/2026-11-29-li059-serial.txt](docs/verification/2026-11-29-li059-serial.txt)。
- 板上性能基线（LI046 → LI054）：`examples\board\性能板测.jsh` 用 `微秒计数` 跑与 `tests/bench` 同构的三个负载。
  160 MHz 单核 RISC-V 实测：LI046 时 循环 30 万次 2.54 s、fib(23) 0.84 s、类 10 万次方法调用 1.53 s（约 1.6–2.0 MIPS）；
  LI053 的 IRAM + 跳转表与 LI054 的内联引用计数 + 计算跳转 + `-O3` 之后为 **1.79 s / 0.61 s / 1.16 s
  （相对 LI046 1.42× / 1.40× / 1.32×）**，仍未到 2×，原因与下一步见 [docs/性能基准.md](docs/性能基准.md) §4.3。
- 体积基线（LI048 起，LI054 更新）：`外设自检` 应用镜像 **1 730 288 B / 2 031 616 B 单槽（85.17%，每槽 0x1F0000）**，
  静态 RAM **77 540 B**（含 1 KB 计算跳转派发表，片内 400 KB 由 IDF 动态分配）；
  基线入库在 `tools\size-baseline\esp32c3.json`，对比命令 `tools\size-report.ps1 -Board esp32c3`。
  MQTT + TLS 让镜像比 LI048 的 1 462 640 B 增加约 196 KB，OTA（esp_https_ota）再加约 49 KB；
  LI053/LI054 把解释器热点搬进 IRAM 并重写分派（`.iram0.text` 146 482 B），换回三个基准负载 1.4× 左右；
  LI058 接 LittleFS（`storage` 64 KB）后为 **1 773 312 B（87.29%）/ 82 172 B**，应用分区仍余 258 304 B。
- 运行时可靠性（LI069）：启动横幅打印**复位原因**（中文 + 原始码，共 16 种），`app_main` 每次跑完打印
  **任务栈余量**（<512 B 追加告警）；`-StackDiag` 构建额外打印 VM **值栈峰值**（`jm_stack_hw`，≥90% 告警），
  `-FaultStack` / `-FaultWdt` 是故障注入开关（默认全关，正常固件不编入，CI 只做编译覆盖）。
  任务栈溢出由 FreeRTOS 金丝雀 + `vApplicationStackOverflowHook` 兜底，C3 上实际先由芯片**硬件栈保护**命中
  （`Stack protection fault`，日志带任务名）→ panic 复位、下一轮横幅报 `异常/panic（4）`；
  看门狗 1 s 不喂狗 → `Aborting` → 横幅报 `任务看门狗（6）`。代价 **Flash +64 B（1 783 664 B，87.80%）、
  静态 RAM 0 B（82 412 B）**。
  三类故障的上板日志见 [docs/verification/2026-12-05-li069-reliability.txt](docs/verification/2026-12-05-li069-reliability.txt)。
- 构建脚本会把源码镜像到纯 ASCII 暂存目录再编译：riscv32-esp-elf-gcc 在 Windows 上不接受含中文的绝对路径
  （命令行和 `.ninja_deps`/`.rsp` 都一样），ccache 也会因此崩，脚本已关掉 ccache。
- 产物：`build\esp32c3\jishi_esp32c3.bin`（应用）、`jishi_esp32c3.elf/.map`、`bootloader.bin`、`partition-table.bin`；
  烧录加 `-Flash -Port COM6`（等价于下面 §3.2 的 esptool 命令）。
- ESP-IDF 默认找 `D:\esp\esp-idf`，也可以先设 `IDF_PATH` 或用 `-IdfPath` 指定；版本与 CI 一致为 **v5.4.4**。
- 实测（2026-11-26）：`你好` 输出「你好，世界！/基石 微 3」；Wi-Fi 扫描列出真实热点；BLE 客户端写入
  `hello-砾` 后，板子读特征返回并通知 `已收到`。

### 2.3 规范同步校验

语言卡、原生表头与板能力矩阵都是生成物，改完规范来源要重新生成，再让校验通过：

```powershell
compiler\target\release\micc.exe --langcard          # 生成 docs\语言卡.md 与 spec\langcard.json
compiler\target\release\micc.exe --check-langcard    # 校验语言卡没漂移
compiler\target\release\micc.exe --check-native      # 校验 runtime\include\jm_native_table.h 没漂移
compiler\target\release\micc.exe --emit-header       # 重新导出 runtime\include\jm_opcodes.h
compiler\target\release\micc.exe --emit-native-header
compiler\target\release\micc.exe --caps              # 打印板能力矩阵（--格式 json 给工具读）
compiler\target\release\micc.exe --emit-caps         # 生成 docs\能力矩阵.md 与 spec\capabilities.json
compiler\target\release\micc.exe --check-caps        # 校验能力矩阵没漂移
```

规范来源：操作码在 [compiler/src/opcodes.rs](compiler/src/opcodes.rs)，板级原生函数在
[compiler/src/native_spec.rs](compiler/src/native_spec.rs)（含每张表**哪块板支持、硬边界是什么**），
内建与错误码在运行时 C 侧。能力矩阵见 [docs/能力矩阵.md](docs/能力矩阵.md)：主机 / F103 / C3 三列，
标出每块板登记了哪些表、引脚范围、位宽与缓冲区上限；按板看的是 [docs/板能力.md](docs/板能力.md)
（每块板一节：支持哪些模块、硬边界、缺哪些）。`tools/test-caps.ps1` 还会拿它们和
三块板的 `jm_native_register` 次数、原生表头的 `ENTRY_COUNT` 对一遍，防止板级偷偷多登记。

语言侧用两个内建查同一份矩阵：`有模块("网络")`、`有函数("网络获取")`（查运行期已登记的原生表，
名字写错或这块板没有都返回 `假`）。同一份源码可以先问再调用，不必按板写死分支；
不查就调用未登记的原生函数，运行期报 **E040**（消息带函数名与模块名），不再是笼统的 `E004`。
示例见 [examples/能力探测.jsh](examples/能力探测.jsh)：主机 **11/14**（蓝牙 假、队列 真），
C3 **11/14**（蓝牙 真、队列 假）。

板级差异再往上收一层：`导入 板` 提供 `板名()`、`板载灯()`（C3 = GPIO8，F103 = PC13 = 45，主机 = 8 替身）、
`时基单位()`（F103/主机 = `毫秒`，C3 = `微秒`）与 `能力(名字)`（= `有模块`）。教程 01/02/04 已改成
先问别名再操作，**同一份源码在两块板与主机上都不用改引脚号或单位**；
教程 [07-多板适配](教程/07-多板适配/主.jsh) 把「别名 + 时基 + 能力分支 + `--板` 门禁」放在一起演示。

编译期也能按板验收：`micc 输入.jsh --板 host|f103|esp32c3` 会拿同一份能力矩阵校验顶层 `导入`，
这块板没有的模块报 **E154**（不写 `--板` 仍是跨板通用字节码）；`micc pack --板` 把同一道门禁带进包，
`砾包.toml` 可写 `目标板 = [...]`，不写 `--板` 就按声明逐板校验、声明外打包报 E125。
`tools/test-board-matrix.ps1`
对 `examples/` 与 `examples/board/` 的 76 个示例各编译三次，输出「示例 × 板」表并比对入库快照，
当前 **通用 55 / 板专用 21**，已进 `build.ps1` 与 CI。

同一份能力数据也进了文档与站点：`micc site` 生成 `板/<id>.html` 每板一页（索引页有入口），
`micc doc` 的原生模块小节写「支持：主机、F103、C3」，包站上的文档页因此自带板信息。
索引侧也记了板：`micc publish` 把 `原生` / `目标板` 写进索引条目（旧索引缺字段按「未知」处理），
`micc search --板 f103` 只列能在该板跑的包，包站索引页带三个按板筛选按钮、包页每个版本显示可运行板。

### 2.4 调试信息（JM10）

默认编译在 `.jmb` 末尾追加语句级调试段（`flags` 的 bit0 = 1），记录「代码对象偏移 → 源文件:行」：

```powershell
# 指令位置 → 文件:行
compiler\target\release\micc.exe --line-of build\类.jmb 5 42
# 源码行 → 该行对应的指令范围（可跨代码对象）
compiler\target\release\micc.exe --lines-of build\类.jmb examples\类.jsh 20
compiler\target\release\micc.exe --lines-of build\类.jmb "*" 20
# 查看文件表、代码目录与全部行记录
compiler\target\release\micc.exe --debug-dump build\类.jmb

# 发布/烧录时剥离：去掉整段并把 flags.bit0 清零
compiler\target\release\micc.exe examples\类.jsh --strip-debug -o build\类-发布.jmb
```

- 体积上限只按**剥离调试段后**的长度计算（E111 / E130），调试段单独报数，自身超过 64 KB 报 E131。
- 加载器与固件**默认不解析**该段；旧文件、剥离文件、损坏段一律按「无调试信息」处理，不影响运行。
- 编译器成功输出会同时给出 `剥离调试段后 M 字节，调试段 K 字节`。
- 多包（`nfiles > 1`）时行记录自带 1 B 文件标签（`flags.bit1`），依赖包顶层 `令` 的行号指向依赖包自己的文件；单文件不置位，零额外开销。
- 主机 `jmrun` 已最小接入：运行期错误在错误码与偏移之后追加 `于 文件:行`（无调试段时退回原输出）；`jmrun --break <文件>:<行>` 在目标行首个指令前停下并打印当前行，仅用于验证行映射，不是完整调试器。Windows 上 `argv` 是系统 ANSI（中文系统为 GBK），`jmrun` 打印前统一转 UTF-8，中文路径与断点提示不再乱码。
- 格式与取舍见 [docs/JMB调试表设计.md](docs/JMB调试表设计.md)，字节码层约定见
  [docs/微字节码规格.md](docs/微字节码规格.md) 的「2.7 尾部可选调试段」。

### 2.5 源码包（H4 最小切分）

`砾包.toml` 声明包，`micc pack` 递归解析依赖并在源码层合并成一个 `.jmb`；
`micc install` 生成 `.砾/锁.toml` 与 `.砾/包` 缓存，`--离线` 只读锁与缓存；
`micc add` / `micc remove` / `micc update` 直接改 `[依赖]` 并按约束重选版本、重写锁（失败时清单与锁回滚）。
`micc doc` 从接口数据 + 语言卡生成 Markdown/HTML API 文档；`micc publish` 会同时生成 HTML 文档、写进索引，包站显示「API 文档」链接。
`micc site` 一份索引生成静态包站（索引页 + `pkg/<包名>/index.html` 包页 + 内联静态搜索 + `.nojekyll`），
样式与脚本全部内联、无外链依赖，产物可直接推 GitHub Pages；只链接归档与文档，不复制包内容。
索引条目可选 `原生 = [...]` / `目标板 = [...]`；`micc search --板` 与站点按同一套「声明 ∩ 模块能力」规则判定可运行板。
顶层声明默认公开：可 `新建 包名.类名(...)`、在类型标注里写 `参数: 包名.类名`、读取 `包名.枚举名.成员`；
在声明前加 `私有` 就只在包内可见。`[导出] 名字/类型` 是可选的跨包白名单。
`micc interface` 会生成公开类/字段/方法与枚举轮廓，并跳过私有声明。
标准库用 `导入 文本/列表/字典`，这些模块不需要写进 `[包] 原生`。
包内可以拆成多个 `.jsh`：`导入 数学` 按「当前文件目录 → 包根」找 `数学.jsh` 或 `数学/主.jsh`，
编译期并入同一个包（入口仍是单个 `.jmb`），循环导入报 E112。
规范见 [docs/包规范.md](docs/包规范.md)，可运行示例在 [examples/packages](examples/packages/说明.md)。

```powershell
compiler\target\release\micc.exe pack --目录 examples\packages\应用 -o build\packages-示例.jmb
build\jmrun.exe build\packages-示例.jmb

compiler\target\release\micc.exe install --目录 examples\packages\应用   # 生成锁与缓存
compiler\target\release\micc.exe pack --目录 examples\packages\应用 --离线
```

### 2.6 测试框架（`micc test`）

`micc test [过滤...]` 把目录里的 `.jsh` 当用例跑：编译 → `jmrun` → 对照期望。默认目录 `tests/cases`，默认 `jmrun` 是 `build/jmrun.exe`。

用例顶部用注释声明期望（可组合）：

```jsh
# @期望输出: 你好          # 可重复，按顺序拼成完整 stdout
# @期望错误: E027           # 编译期或运行期错误码；E109 等编译错误也可
# @超时: 3000               # 毫秒；默认 5000
# @名称: 别名               # 过滤与报告里用的名字
打印("你好")
```

- 断言用语言自带的 `断言 条件[, 消息]`，或 `标准库/断言库` 的 `相等/不等/近似/应抛错`；不写 `@期望错误` 时，断言失败会让用例不通过。
- 失败详情带 `位置：文件:行`（取自 `jmrun` 的 `于 文件:行`，需要 `.jmb` 带调试段）；`[不通过]` 行同时标出用例路径。
- 用例可以是单个 `.jsh`，也可以是**带 `砾包.toml` 的目录**：目录整体算一个用例，用 `micc pack` 编译，因此能带 `标准库/断言库` 这类依赖（`tests/cases/断言相等`、`tests/cases/日期` 都是这种）。
- 名称过滤：`micc test 阶乘 断言` 只跑名字或相对路径包含任一关键词的用例。
- `--列出` 只打印名称与文件，不执行；`--jmrun` 指定运行器；`--超时` 改全局默认。
- 超时进程会被终止并计为失败；退出码 0 仅当所有选中用例通过。
- 独立回归：`tools/test-micctest.ps1`（正/负/期望输出/编译错误/超时/过滤/列出/位置/包用例）。

### 2.7 编辑器扩展（H3）

[editors/vscode](editors/vscode/README.md) 是独立的 VS Code 外壳。诊断、补全、定义、格式化统一由 `micc lsp`（stdio JSON-RPC）提供，扩展只做 LSP 客户端，不复制语言逻辑：

- 语法高亮；编译诊断由 `micc lsp` 在打开/输入/保存时推送，问题面板直接显示错误码与行列。
- 补全来自语言卡（关键字、内建、原生模块与已导入模块的函数）。
- 跳转到定义：本文件符号、`包名.函数` 的依赖入口、`导入 模块` 的语言卡声明；未保存的缓冲区也按当前文本解析。
- `micc --format` 与 LSP 格式化是同一份 Rust 实现（`Shift+Alt+F`），CLI 可单独验证。
- 运行期错误标红：解析 `jmrun` 输出的 `于 文件:行`，在该行画诊断并可点击定位；没有调试段时优雅退回错误码诊断，不报错。
- `F5`：无断点时以当前文件为入口跑 `micc` + `jmrun`，输出进「砾」频道，错误同时进问题面板；有断点时启动 VS Code 原生调试会话（`micc dap`）。
- `F9`：在当前行切换断点，每个文档可设多个（合计 ≤8），调试启动时随 `breaks` 传给适配器；命中后打开并定位到该行。
- `Shift+F9`：给当前行设条件（`名字 比较符 字面量`，如 `k == 3`；留空=普通断点），拼成 `--break "文件:行 if …"`；装饰悬停显示条件。
- 调试会话由 `micc dap` 翻译为标准 DAP：VS Code 的调试工具栏、变量面板、调用栈面板可用；`F10` 下一行、`Ctrl+F10` 步过、`F5` 继续、`Shift+F5` 停止都保留；「砾：调试任务过滤」仍映射到 `--task N`。
- 格式化：`Shift+Alt+F` 由 `micc lsp` 完成（缩进 4 空格、运算符两侧空格），字符串/注释/空行原样保留，重复格式化结果不变。

编辑器侧验证不依赖板子：`node tools/test-lsp.js` 用 JSON-RPC 覆盖诊断/补全/定义/格式化/退出（9 项）；
`node tools/test-dap.js` 直接驱动 `micc dap` 覆盖断点/条件/栈/变量/单步/停止（21 项）；
`node editors/vscode/test/verify.js` 覆盖符号/包/输出解析、断点判定与格式化（44 项）；
`editors/vscode/test/run-it.ps1` 用 VS Code 扩展宿主跑真实命令（14 项，含 LSP 定义、DAP 断点与单步）。

### 2.8 性能基准（LI042）

`jmrun --统计` 输出执行指令数与高精度耗时；`tools/bench.ps1` 编译 `tests/bench/*.jsh`，每个跑 3 次取最快：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/bench.ps1
```

优化（不改 JMB / 操作码 / ABI）：

- 无 `--dbg` / `--break` 时跳过每条指令的断点与调试钩子调用（仅宿主构建）。
- `OP_BINOP` 的 `+ - *` 与 `OP_CMP` 的六种比较增加整数快速路径（宿主与固件共享）。

同机实测（3 次取最快）：

| 工作负载 | 改前 | 改后 | 耗时变化 | 吞吐变化 |
|---|---:|---:|---:|---:|
| 函数 fib(23) | 11.128 ms | 6.786 ms | −39.0% | 125 → 205 MIPS |
| 类（10 万次方法调用） | 17.434 ms | 10.484 ms | −39.9% | 149 → 248 MIPS |
| 循环（30 万次迭代） | 39.283 ms | 15.454 ms | −60.7% | 130 → 330 MIPS |

固件 `类` 55 500 B Flash / 17 412 B RAM（+296 B / +0 B）。板上计时改在 ESP32-C3 上补测，见 [docs/性能基准.md](docs/性能基准.md) §4.1 与 LI046。

### 2.9 入门教程（LI071）

[教程/说明.md](教程/说明.md) 是「第一次上手」的七步递进：**点灯 → 按键 → 串口 → 定时 → 联网 → 空中升级 → 多板适配**。
每一步是 `教程/<步骤>/` 下的一个源码包（`砾包.toml` + `主.jsh`），文件头写着预期输出与排查清单。

```powershell
# 主机上先跑（不用板子）
compiler\target\release\micc.exe pack --目录 教程\01-点灯 -o build\01.jmb
build\jmrun.exe build\01.jmb

# ESP32-C3 上跑（教程不在 examples\ 下，用 -ExampleFile）
powershell -ExecutionPolicy Bypass -File tools\build-firmware-esp32c3.ps1 `
    -ExampleFile 教程\01-点灯\主.jsh -Flash -Port COM6

# 第 7 步的板级验收（同一份源码三块板都过编译门禁）
compiler\target\release\micc.exe pack --目录 教程\07-多板适配 --板 host
compiler\target\release\micc.exe pack --目录 教程\07-多板适配 --板 f103
compiler\target\release\micc.exe pack --目录 教程\07-多板适配 --板 esp32c3
```

主机的 `引脚` / `定时器` / `网络` / `升级` 是替身（记电平、模拟计数、固定热点与 `192.0.2.10`、固定槽号），
所以 PC 上的输出是确定的；七个教程都进 `test.ps1`（83 个用例），也都进包站回归
（`test-site.ps1` 把七个包 publish 后检查包页与文档页）。替身细节见 [docs/原生函数表.md](docs/原生函数表.md) §13。

---

## 3. 烧录与串口

两块板的烧录方式不同：F103 走 SWD（ST-LINK），ESP32-C3 走芯片内置 USB-Serial/JTAG + esptool。

### 3.1 SWD 烧录（STM32F103C8T6）

```powershell
powershell -ExecutionPolicy Bypass -File tools\flash-firmware.ps1          # 只预览命令
powershell -ExecutionPolicy Bypass -File tools\flash-firmware.ps1 -Apply   # 实际写入
```

约束：**只写 + 校验 + 软复位**，不整片擦除、不动选项字节、不开 GDB Server。
需要擦除的扇区由下载过程按需处理。脚本默认指向本机的 STM32CubeIDE 插件路径；换机器时优先设环境变量
`STM32_PROGRAMMER_CLI` 指向 `STM32_Programmer_CLI.exe`，或改 [tools/flash-firmware.ps1](tools/flash-firmware.ps1) 顶部的 `$cli`。
CLI 随 **STM32CubeProgrammer**（或 STM32CubeIDE）安装，下载与路径见 [docs/工具链.md](docs/工具链.md) 第 5 步。

### 3.2 esptool 烧录（ESP32-C3）

先构建（产物在 `build\esp32c3\`），再按偏移写三个文件；`-Flash -Port COM6` 是同一件事的封装：

```powershell
powershell -ExecutionPolicy Bypass -File tools\build-firmware-esp32c3.ps1 -Example board\外设自检

python -m esptool -c esp32c3 -p COM6 -b 460800 `
  --before default_reset --after hard_reset write_flash `
  --flash_mode dio --flash_size 4MB --flash_freq 80m `
  0x0 build\esp32c3\bootloader.bin `
  0x8000 build\esp32c3\partition-table.bin `
  0xd000 build\esp32c3\ota_data_initial.bin `
  0x10000 build\esp32c3\jishi_esp32c3.bin
```

- 双 OTA 布局下 `0xd000` 的 otadata 决定从哪一槽启动；空片烧录要写 `ota_data_initial.bin`（构建已带出）。

- 片内 Flash 只能 **DIO**（QIO 在二级引导 `ets_loader` 处复位），所以固定 `--flash_mode dio`。
- 串口就是插 Type-C 后出现的那个 USB 虚拟串口，波特率只影响烧录，不影响程序输出。
- Release 页的附件按板卡命名：`jishi-f103-class.{bin,hex,elf,map}`、
  `jishi-esp32c3-periph.{bin,elf,map,ota.bin}`、`jishi-esp32c3-ota.json`、`jishi-esp32c3-bootloader.bin`、
  `jishi-esp32c3-partition-table.bin`、`jishi-esp32c3-otadata.bin`；
  文件名里的 `class` / `periph` 对应内嵌示例 `类` 与 `board/外设自检`。
- OTA 升级（LI050）：电脑上起一个静态服务 `python -m http.server 8000 --directory build\esp32c3`，
  把 `examples\board\OTA实验.jsh` 的地址改成电脑 IP、热点改成板子能连的 Wi-Fi，烧进去后运行；
  升级成功会重启到另一槽。断电回滚验证用 `tools\build-firmware-esp32c3.ps1 -NoConfirm` 构建的新镜像，
  升级后直接断电/复位，bootloader 会回到旧槽（串口横幅的「运行分区」会变化）。

### 3.3 接线

| 板子 | 连接 |
|------|------|
| STM32F103C8T6 | PA9（USART1_TX）→ CH340 的 RXD；PA10（USART1_RX）→ TXD；GND 共地 |
| ESP32-C3 | 只用一根 Type-C：内置 USB-Serial/JTAG，同时承担烧录与串口 |

F103 串口参数固定 **115200 8N1**，输出为 UTF-8 中文。
其他板载资源：PC13 = LED（低电平点亮）；PA0–PA7 = ADC1 通道 0–7（12 位，VDDA = 3.3 V）。
ESP32-C3 的引脚直接用 GPIO 号 0–21（11–17 是片内 Flash），ADC 通道 0–4 对应 GPIO0–4。

### 3.4 抓串口

先确认实际端口（CH340 常见 COM3–COM8，别照抄示例里的 COM3）：

```powershell
[System.IO.Ports.SerialPort]::GetPortNames()
powershell -ExecutionPolicy Bypass -File tools\capture-serial.ps1 -Port COM4 -Seconds 60
```

行为：先打开端口开始录制 → 观察 2 秒并打印实际收到的字节数（收到 0 字节会明确告警）→
提示按复位 → 持续落盘到 `build\uart\uart-<时间戳>.log`（共享读，录制中也能打开）→
每 10 秒打印进度 → 收 0 字节时退出码 2。
注意：打开端口后 2 秒自检收到的字节可能来自**复位前**仍在运行的旧程序；只有按过复位、
看到启动横幅之后的数据才是本次运行的输出。

脚本是同步阻塞式读取，**必须在前台或工具托管的常驻后台运行**。
不要用 `Start-Process` 起子进程：子进程会随宿主终端被回收，表现是端口开了、
只写了驱动缓冲区里的旧数据，看起来在录其实没有听众。

---

## 4. 目录结构

```
compiler/                  Rust 编译器 micc
  src/lexer.rs               词法：全角归一化 / 缩进 / 中文标识符
  src/parser.rs              语法（砾 Core 子集）
  src/codegen.rs             作用域分析与代码生成
  src/opcodes.rs             操作码唯一事实来源（导出 jm_opcodes.h）
  src/native_spec.rs         原生表唯一事实来源（导出 runtime/include/jm_native_table.h）
  src/langcard.rs            语言卡生成器
  src/error.rs               编译期错误码与文案
  src/writer.rs              .jmb 写出与反汇编
  src/debug.rs               .jmb 调试段解析与行号双向查询
runtime/                   C99 运行时（不依赖 HAL，可移植）
  include/                   jishim.h / jm_native.h / jm_port.h / jm_opcodes.h / jm_native_table.h（后两者生成）
  src/                       vm / heap / builtin / loader / native / error
  port/host/                 PC 端口（stdout、任务表）与 jmrun 入口
boards/                    板级目录（LI043 起）
  f103/                      STM32F103C8T6 板级
    startup_stm32f103c8.s      启动与向量表
    stm32f103c8.ld             64 KB Flash / 20 KB RAM 链接脚本
    stm32f103_port.c / .h      USART1 / SysTick / GPIO / ADC1 / TIM2
    f103_native.c             原生函数实现（展开 runtime/include/jm_native_table.h）
    main.c                     启动横幅、注册原生表、把内嵌字节码放进 JMK 任务运行
  esp32c3/                  ESP32-C3 板级（ESP-IDF 工程，第二块板）
    CMakeLists.txt             IDF 工程入口
    sdkconfig.defaults         控制台 USB-Serial/JTAG、蓝牙、-O2
    main/                     端口、原生表与 app_main
      esp32c3_port.c / .h        USB CDC 非阻塞控制台 / esp_timer 时基 / FreeRTOS 延时
      esp32c3_native.c / .h      网络（Wi-Fi）/ 蓝牙（BLE GATT）/ 系统 原生实现
      main.c                     启动横幅、注册原生表、运行内嵌字节码
  gd32f407/                 GD32F407VET6 板级骨架（不在路线图内，仅保留）
    startup_gd32f407.s         启动与向量表（Cortex-M4）
    gd32f407.ld                512 KB Flash / 192 KB RAM 链接脚本
    gd32f407_port.c / .h       USART0 / SysTick / GPIO（骨架）
    gd32f407_native.c / .h     空原生表
    main.c                     启动横幅、直接运行内嵌字节码
  common/                   JMK 任务内核（与板卡无关）
    jmk.c / jmk.h / jmk_port_cm3.s
    jmk_latency.c / .h        LI029 延迟取证（仅 f103 -Latency 构建）
examples/                  砾源码示例（board/ 下是上板示例）
tests/expected/            主机回归基准输出
tests/errors/              编译期 / 运行期错误用例
tests/arduino/             Arduino 库的主机验收（Arduino.h 兼容桩 + main）
integrations/arduino/      STM32duino 库模板（library.properties / 包装头 / 端口 / 示例草图）
tools/                     构建、测试、烧录、串口、工具链定位、Arduino 库打包
editors/vscode/            VS Code 扩展（可选，宿主机工具链，不进固件）
  src/core.ts                符号/包/运行输出解析与跳转判定（纯函数，可命令行测试）
  test/verify.js             编辑器逻辑回归
  test/run-it.ps1            扩展宿主集成测试
spec/langcard.json         语言卡机器可读版本（生成物）
docs/                      路径图、字节码规格、原生函数表、调度模型、语言卡、工具链、验证日志
```

## 5. 常用脚本

| 脚本 | 用途 |
|------|------|
| [tools/build.ps1](tools/build.ps1) | 主机构建 + 六套回归（`-SkipTests` 跳过回归，`-SkipPackages` 跳过包用例） |
| [tools/build-firmware.ps1](tools/build-firmware.ps1) | 交叉编译固件（`-Example 名字` 切换示例；`-Latency` 生成 DWT 延迟取证构建） |
| [tools/build-firmware-esp32c3.ps1](tools/build-firmware-esp32c3.ps1) | ESP32-C3 固件（`-Example` / `-Flash -Port`；自动带出 bootloader、分区表与 OTA 镜像；`-NoConfirm` 出断电回滚取证镜像） |
| [tools/flash-firmware.ps1](tools/flash-firmware.ps1) | SWD 烧录（默认预览，`-Apply` 才写） |
| [tools/capture-serial.ps1](tools/capture-serial.ps1) | 串口录制到 `build\uart\`（`-Port` / `-Seconds` / `-Out`） |
| [tools/test.ps1](tools/test.ps1) | 输出回归（逐字节对比 `tests\expected`，含 `教程\` 七例与第 7 步的三次 `--板` 编译，83/83） |
| [tools/test-errors.ps1](tools/test-errors.ps1) | 错误码回归（104/104） |
| [tools/test-lsp.js](tools/test-lsp.js) | 语言服务器回归（诊断/补全/定义/格式化/退出，9/9，需 node） |
| [tools/test-native-import.ps1](tools/test-native-import.ps1) | 原生导入回归（引脚 / ADC / 定时器 / 队列 / 信号量 / 外部中断各三类错误 + 任务 + 正确用例，37/37） |
| [tools/test-caps.ps1](tools/test-caps.ps1) | 能力矩阵回归（JSON 结构 / 三块板 `jm_native_register` 次数 / 表头 `ENTRY_COUNT` / 语言卡模块 / Markdown 一致 / `--check-caps`，8/8） |
| [tools/test-packages.ps1](tools/test-packages.ps1) | 包用例回归（单包/双包/菱形/离线/预算/跨包类型/公开私有/标准库源码包（集合、JSON、数学、随机、格式化、断言库、校验、日期、环形缓冲）/包内多文件/接口/签名/包站/嵌套跨包，130/130） |
| [tools/test-debug.ps1](tools/test-debug.ps1) | 调试表回归（双向查询/跨函数/跨包/剥离/损坏/旧文件，54/54） |
| [tools/test-arduino.ps1](tools/test-arduino.ps1) | Arduino 库验收（生成库 + Arduino 兼容桩编译/运行，14/14） |
| [tools/pack-arduino.ps1](tools/pack-arduino.ps1) | 生成 STM32duino 库目录与 zip（`-Example 名字` 换内嵌程序，`-NoZip` 只出目录） |
| [tools/index-site.ps1](tools/index-site.ps1) | 静态包站的薄封装，转发到 `micc site`（`-Index` / `-Out` / `-Pubkey`） |
| [tools/test-site.ps1](tools/test-site.ps1) | 包站回归（现场 publish 四个条目 → 索引页/包页/文档链接/静态搜索/按板筛选/无外链/不复制包内容；另把 `教程\` 七包 publish 后查包页与文档页，23/23） |
| [tools/bench-heap.ps1](tools/bench-heap.ps1) | 堆/环泄漏数据（编译 `tests/bench/heap_probe.c`，跑 `tests/bench/heap/*.jsh`，打印 `HEAP total/used_after`） |
| [tools/size-report.ps1](tools/size-report.ps1) | 固件 Flash/RAM 体积报告与基线对比（`-Board f103\|esp32c3`，`-Label` 命名，`-WriteBaseline` 更新本板基线） |
| [tools/toolchains.ps1](tools/toolchains.ps1) | 工具链定位与版本自检 |
| [tools/fetch-toolchain.ps1](tools/fetch-toolchain.ps1) | 按锁文件下载并校验 ARM 工具链 |

---

## 6. 当前状态与已知限制

**资源预算**：64 KB Flash / 20 KB SRAM。含 JMK 内核、ADC/定时器驱动、闭包/异常/类运行时的当前固件
`类` 示例实测 **55 488 B Flash（84.67%）**、**17 412 B RAM（85.02%）**；Flash 余量 **10 048 B**，
RAM 余量 **3 068 B**（= 20 480 − 17 412），是最紧的约束，再加功能前先看 `jishim.map`。

**已上板验证**：USART1 输出、PC13 点灯、JMK 调度与栈池、ADC 零点（PA0 接 GND 读 0 / 0 mV）、
ADC 满量程（PA0 接 3V3 读 4095 / 3300 mV，末位 4094 属正常抖动）、SysTick 1 ms 毫秒计数（`定时器计数` / `定时器延时` 的时基）。
原始日志见 [docs/verification/](docs/verification/)。

**还没验证或做不到的**：

- ADC 中间量程线性度未测。蓝板上没有板载电位器；需外接电位器，或用两个等值电阻分压后再测。
- PWM 方波不能直接当 ADC 源：ADC 采的是瞬时电压，方波会读到 0 或满码。需要 RC 滤波成直流，或改用电阻分压。
- ADC 是 12 位、单次阻塞转换、239.5 周期采样（ADC 时钟 12 MHz），不适合高速连续采样。
- `定时器计数` 是 SysTick 1 ms 计数的低 16 位，约 65.5 秒回绕；跨回绕的差值要自己处理（示例里的 `毫秒差` 已处理）。TIM2 只做 1 MHz 自由运行计数，不参与毫秒。
- 整数只有 29 位（±268,435,455）；小数是 Q12 定点（值域约 ±524288，精度 1/4096），
  不是软浮点。闭包按值捕获、捕获变量只读；`类` 支持字段、方法、`本`、`新建`、**单继承**
  （`类 子 继承 父:`，字段按父在前扁平继承、方法可覆写，父方法里的 `本.方法` 走运行期派发）
  与 `超.方法(...)`（编译期静态调到父类实现，不能当值、不能写 `超.初始化`），
  以及 `最终 类` / `最终 函数`（禁止继承与覆写），但方法不能当值取出来单独调用。
  子类构造会自动先跑父类初始化，因此父类 `初始化` 必须零形参，否则报 E140。
- 类型标注默认**只记录、不检查**。`micc --strict-type`（`micc pack --strict-type` 同）会校验类型名、
  直接调用/`本.方法`/`超.方法`/`新建` 中能静态看出的实参，以及 `返回` 值；整数可当小数、子类实例可给父类标注。
  变量、字段、下标、内建返回值与“所有分支都返回”等复杂情况不推断、不报错（报 E143 的只是能确定的情况）。
- 顶层声明默认公开；`私有 令/函数/类/枚举` 只在包内可见（跨包报 E128）。`私有` 只能写模块顶层，
  写在类体/函数体、重复写或与 `[导出]` 冲突都报 E144。可跨包的是 `新建 包名.类名(...)`、
  类型标注 `包名.类名` 与枚举成员 `包名.枚举名.成员`。**跨包继承不做**（父类仍要求同一模块，E140）。
- 标准库模块目前只做**编译期按需可见**：未 `导入` 时名字不存在（E112），但运行期内建表仍全量编译，
  没有按导入做 C 侧条件编译裁剪（Flash 不因少导入而变小）。详见语言卡「标准库模块」。
- 异常只有一条路径：显式 `抛出` 才能被 `捕获`。除零（E007）、堆耗尽（E017）等 VM 故障，
  以及原生函数返回的 E030/E031/E033 都是终止性错误，`捕获` 拦不住；未捕获的抛出会以
  `[砾] 运行失败: 错误[E027] 未捕获的异常：<值>` 结束。`尝试` 后可跟 `捕获`（最多一个）
  和/或 `确保`（最多一个，`捕获` 在前）：`确保` 在正常结束、`抛出`、`返回`/`中断`/`继续`
  离开时都会执行，编译期展开、不新增操作码；只有 `确保` 时异常会先执行确保再原样重抛。
  `捕获`/`确保` 里可以用后缀 `?`：错误码非 0 就把该值原样重抛（码保留），为 0 时值照常可用
  ——它只认错误码，不带码的 `抛出` 不会被 `?` 传播，请直接 `抛出 原因`；`?` 写在其它位置报 E109。
  try 栈按任务独立，根任务 8 层、子任务 4 层，超过报 E028。详见语言卡与
  [examples/异常.jsh](examples/异常.jsh)、[examples/确保.jsh](examples/确保.jsh)、
  [examples/错误传播.jsh](examples/错误传播.jsh)、
  [examples/跨任务异常.jsh](examples/跨任务异常.jsh)。
- 闭包是引用计数的堆对象；闭包与列表/字典互相引用成环时不会回收（没有 GC），
  反复创建会耗尽堆并报 `E017`。详见语言卡与 [examples/闭包.jsh](examples/闭包.jsh)。
  环泄漏的量化与「要不要做 GC」的结论见 [docs/内存管理评估.md](docs/内存管理评估.md)：
  实例 1 字段 20 B、闭包 1 捕获 20 B、环泄漏 **40 B/轮**（12 KB 堆约 307 轮耗尽），
  不成环 10 万轮零增长；**结论是不实施通用 GC**，触发条件与将来优先方案写在报告 §4。
  数据复现：`tools\bench-heap.ps1`（宿主）+ `tests/bench/heap/*.jsh`。
- `遍历` 除了内建容器，也认**自定义迭代协议**：类里写 `函数 迭代()` 返回迭代器，
  迭代器写 `函数 下一个()`，每轮返回 `[真, 值]`、结束返回 `[假]`。类型看得出是实例时只发两次方法调用，
  看不出（形参等）时运行期用内建 `是实例()` 分流，内建容器仍走 `GET_ITER`/`FOR_ITER` 快速路径。
  缺 `迭代()` 报 E037、`迭代()` 返回非实例报 E036、`下一个()` 返回非列表报 E013。
  详见语言卡与 [examples/自定义遍历.jsh](examples/自定义遍历.jsh)、
  [examples/自定义遍历树.jsh](examples/自定义遍历树.jsh)。
- 整数/整数的 `/` 是**真除法**：结果必须整除，否则运行期报 `E023`。只要有一个操作数是小数，
  `/` 就返回小数，例如 `原始值 / 4095.0 * 3300` 得到 `3299.1943`，不再需要 `//`。
  纯整数缩放仍可用 `原始值 * 3300 // 4095`；需要四舍五入时写成 `(原始值 * 3300 + 2047) // 4095`。
- 小数值域不是无限的：`4094 * 3300.0` 会得到 13,510,200 并报 `E009`，换算时先除后乘。
  打印固定 4 位小数、去尾零但至少保留 1 位（`5.0`、`3299.1943`）。
  详见语言卡「常见错误」与 [examples/小数.jsh](examples/小数.jsh)。
- `标准库/JSON`：小数按 Q12 定点（解码最多保留 4 位小数），不支持指数记法（`1e3` 直接报错），
  超出 29 位整数或 ±524288 小数由内建转换报溢出；编码保持字典插入顺序，控制字符转成 `\u00XX`。
- ESP32-C3 的 `消息`（MQTT）：单条正文最多 256 字节，只保留最近一次订阅，TLS 只提供芯片内置根证书包
  （不做自定义 CA 与双向认证），不支持遗嘱/保留消息参数；`0` 超时不是「永远等」，`消息接收(0)` 是不阻塞取一次。
- ESP32-C3 的 HTTP 客户端：只支持 `http://`（不做 HTTPS），重试只针对连接失败或空响应；
  正文上限 512 字节，超出截断，分块响应按解码后的正文字节计。
- ESP32-C3 的 `升级`：只做整包应用镜像（`.ota.bin`），不做差分与版本比对；`升级网址` 支持 `http://` 与
  `https://`，但没有自定义签名校验（只依赖 ESP-IDF 的镜像校验与槽校验），生产环境要另加签名或走 HTTPS 固定证书。
- ESP32-C3 的 BLE：只保留一个静态配对密码，换密码要重启后重设；绑定信息存在 NVS，砾侧没有删除绑定的接口；
  状态特征的通知不排队，手机未订阅时只更新可读值，订阅后才推送。
- ESP32-C3 的休眠：light sleep 期间 USB-Serial/JTAG 会掉线（串口消失，唤醒后重新枚举），板测时不要依赖
  串口连续输出；Wi-Fi/蓝牙开启时 light sleep 不保证可用。deep sleep 会复位，砾程序从头开始、RAM 不保留。

---

## 7. 与基石的关系

- **语法同源**：中文关键字、缩进、全角标点归一化、显示规则都对齐基石。
- **语义是子集**：基石有、砾 v0 没有的写法在**编译期报专门错误码**，不静默降级。
- **实现不共享**：砾有自己的 `.jmb` 与 C 虚拟机，不复用基石那套 24 字节指令 / 宿主回调模型。

## 许可证

**MIT-0（MIT No Attribution）**：可商用、可修改、可再分发，**不要求保留版权声明**。
完整原文见 [LICENSE](LICENSE)。
