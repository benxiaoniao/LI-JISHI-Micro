//! 板级原生函数表的编译期规格。
//!
//! 这是「导入 模块」与 C 侧 `JmNativeEntry` 表的**唯一事实来源**：
//! - `micc` 编译 `.jsh` 时据此做名字存在性、导入状态与参数个数的静态检查；
//! - `micc --emit-native-header` 据此生成 `runtime/include/jm_native_table.h`，
//!   C 侧不再手写名字表（名字、参数个数、C 函数名都从同一份规格来）；
//!   板级（`f103_native.c`）与主机端口（`jm_host_native.c`）展开同一份宏；
//! - `micc --check-native` 校验入库的生成头与规格一致，防止有人只改一侧。
//!
//! 运行期仍然只按名字绑定：`.jmb` 里只有名字，`jm_native_bind_name` 在 `jm_run`
//! 时把它接到登记过的 native 表项。编译期检查与运行期分派因此不会各有一份名字表。

use std::collections::HashSet;
use std::path::PathBuf;

/// Native ABI 版本，与 `runtime/include/jm_native.h` 的 `JM_NATIVE_ABI_VERSION` 一致。
/// 语言卡与打包都校验这一处；`micc --check-langcard` 会比对两边是否漂移。
pub const NATIVE_ABI_VERSION: u8 = 2;

/// ISR-safe 子集：只有这些表项可以由 `jm_native_isr_call` 在中断上下文直接调用。
///
/// 逐项准入审计见 `docs/设计-ABI-v2-中断直调.md` §5；这里是**唯一清单**，
/// 生成表头时据此写出 `JM_NATIVE_ISR_SAFE` 标志位。
pub const ISR_SAFE_ENTRIES: &[&str] = &[
    "引脚读",
    "引脚写",
    "引脚翻转",
    "定时器计数",
    "PWM占空比",
];

pub fn is_isr_safe(name: &str) -> bool {
    ISR_SAFE_ENTRIES.contains(&name)
}

pub struct NativeEntrySpec {
    pub name: &'static str,
    pub min_args: u8,
    pub max_args: u8,
    pub c_fn: &'static str,
    pub doc: &'static str,
}

pub struct NativeModuleSpec {
    /// `导入` 后面写的模块名。
    pub name: &'static str,
    /// 运行期登记的表名（`jm_native_register` 的那张表）。
    pub table: &'static str,
    /// 生成头文件里宏的前缀，例如 `F103_NATIVE`。
    pub c_prefix: &'static str,
    /// 哪些板支持这张表，以及各自的硬边界（引脚范围/位宽/缓冲区上限）。
    /// LI072：能力矩阵的唯一事实来源，`micc --caps` 与 `--check-caps` 都读这里。
    pub support: &'static [BoardSupport],
    pub entries: &'static [NativeEntrySpec],
}

/// 一块板在上层眼里的身份。`id` 同时是 `--caps` 的列名与 JSON 字段值。
pub struct BoardSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub note: &'static str,
}

/// 某块板对某个模块的支持情况；`limits` 写硬边界，没有限制就写主要语义。
pub struct BoardSupport {
    pub board: &'static str,
    pub limits: &'static str,
}

/// 能力矩阵里的三块板。新增板时只改这里 + 各模块的 `support`。
pub const BOARDS: &[BoardSpec] = &[
    BoardSpec {
        id: "host",
        name: "主机（jmrun）",
        note: "开发机上的宿主端口：同名替身表，用于不插板跑同一份 .jsh。",
    },
    BoardSpec {
        id: "f103",
        name: "STM32F103C8T6",
        note: "Cortex-M3，64 KB Flash / 20 KB SRAM，JMK 协作式内核。",
    },
    BoardSpec {
        id: "esp32c3",
        name: "ESP32-C3",
        note: "RISC-V 单核，FreeRTOS，Wi-Fi / BLE / OTA 与 LittleFS。",
    },
];

pub const MODULES: &[NativeModuleSpec] = &[
    NativeModuleSpec {
        name: "引脚",
        table: "f103_board",
        c_prefix: "F103_NATIVE",
        support: &[
            BoardSupport { board: "host", limits: "引脚 0–47 替身：写记电平，读回最后一次写入值" },
            BoardSupport { board: "f103", limits: "引脚 0–47（PA/PB/PC 各 16 脚）；首次写配成推挽 2 MHz，无内部上拉" },
            BoardSupport { board: "esp32c3", limits: "引脚 0–21（11–17 是片内 Flash）；首次写配成输入输出" },
        ],
        entries: &[
            NativeEntrySpec {
                name: "引脚写",
                min_args: 2,
                max_args: 2,
                c_fn: "n_pin_write",
                doc: "向指定引脚写电平；引脚 0–47（0–15=PA0–PA15，16–31=PB0–PB15，32–47=PC0–PC15），电平 0/1。首次写会把该脚配成推挽输出 2 MHz。PC13 是板载 LED，低电平点亮。ESP32-C3 上引脚号就是 GPIO 号 0–21（11–17 为片内 Flash，不可用），首次写配成输入输出模式。",
            },
            NativeEntrySpec {
                name: "引脚读",
                min_args: 1,
                max_args: 1,
                c_fn: "n_pin_read",
                doc: "读指定引脚的输入寄存器值（0/1）；引脚编码 0–47。不改变引脚模式：脚被本程序写成输出时读到的是驱动电平，未配置时读到的是悬空/外部电平。ESP32-C3 上引脚号就是 GPIO 号 0–21。",
            },
            NativeEntrySpec {
                name: "引脚翻转",
                min_args: 1,
                max_args: 1,
                c_fn: "n_pin_toggle",
                doc: "把该脚按「最后一次写入的电平」取反（从未写过按 0 处理），并配成推挽输出；引脚编码 0–47。PC13 翻转即板载 LED 亮灭切换。ESP32-C3 上引脚号就是 GPIO 号 0–21。",
            },
            NativeEntrySpec {
                name: "串口写",
                min_args: 1,
                max_args: 1,
                c_fn: "n_uart_write",
                doc: "直接写 USART1（115200 8N1），不换行、不加前缀。ESP32-C3 上写的是 USB-Serial/JTAG 控制台（非阻塞，没开串口终端时丢字）。",
            },
            NativeEntrySpec {
                name: "等待毫秒",
                min_args: 1,
                max_args: 1,
                c_fn: "n_delay",
                doc: "忙等 0–60000 毫秒；SysTick 中断仍在跑，调度器不参与。",
            },
        ],
    },
    NativeModuleSpec {
        name: "ADC",
        table: "f103_adc",
        c_prefix: "F103_ADC",
        support: &[
            BoardSupport { board: "host", limits: "通道 0–7；返回 8 点模拟波形" },
            BoardSupport { board: "f103", limits: "通道 0–7（PA0–PA7）；12 位，参考 VDDA" },
            BoardSupport { board: "esp32c3", limits: "通道 0–4（GPIO0–GPIO4）；12 位、12 dB 衰减" },
        ],
        entries: &[
            NativeEntrySpec {
                name: "ADC初始化",
                min_args: 0,
                max_args: 0,
                c_fn: "n_adc_init",
                doc: "上电并校准 ADC1；PA0–PA7 对应通道 0–7，参考电压 VDDA（3.3V）。",
            },
            NativeEntrySpec {
                name: "ADC读",
                min_args: 1,
                max_args: 1,
                c_fn: "n_adc_read",
                doc: "对指定通道（0–7，对应 PA0–PA7）做一次单次转换，返回 0–4095（12 位）。ESP32-C3 上通道 0–4 对应 GPIO0–GPIO4，12 位、12 dB 衰减。",
            },
        ],
    },
    NativeModuleSpec {
        name: "定时器",
        table: "f103_timer",
        c_prefix: "F103_TIMER",
        support: &[
            BoardSupport { board: "host", limits: "计数按真实毫秒差（16 位回绕）；PWM 只校验参数" },
            BoardSupport { board: "f103", limits: "计数 0–65535 ms（65.5 s 回绕）；PWM 引脚 22–25、1–10000 Hz、0–1000‰" },
            BoardSupport { board: "esp32c3", limits: "计数为微秒（低 28 位、约 4.5 分钟回绕）；PWM 任意 GPIO、10 位" },
        ],
        entries: &[
            NativeEntrySpec {
                name: "定时器初始化",
                min_args: 0,
                max_args: 0,
                c_fn: "n_timer_init",
                doc: "启动毫秒基准（SysTick 1 kHz 计数）；TIM2 另配为 1 MHz 自由运行。不调用也能延时/计数，但请按约定先初始化。",
            },
            NativeEntrySpec {
                name: "定时器延时",
                min_args: 1,
                max_args: 1,
                c_fn: "n_timer_delay",
                doc: "按 1 ms 实时计数忙等 0–60000 毫秒；需先调用 定时器初始化。",
            },
            NativeEntrySpec {
                name: "定时器计数",
                min_args: 0,
                max_args: 0,
                c_fn: "n_timer_count",
                doc: "板特定：F103 与主机返回毫秒（0–65535，约 65.5 秒回绕，取自 SysTick 1 ms 计数）；ESP32-C3 返回自「定时器初始化」起的微秒数（只暴露低 28 位，约 4.5 分钟回绕，与 `时基` 同一口径）。**跨板测量请改用 `时基.毫秒计数` / `时基.微秒计数`（LI075，单位一致），或先问 `板.时基单位()`。**",
            },
            NativeEntrySpec {
                name: "PWM启动",
                min_args: 3,
                max_args: 3,
                c_fn: "n_pwm_start",
                doc: "PWM启动(引脚, 频率赫兹, 占空比千分比)；引脚 22–25（PB6–PB9，对应 TIM4_CH1–CH4），频率 1–10000 Hz，占空比 0–1000（千分比，0=常低，1000=常高）。板上用 TIM4，不占 TIM2 毫秒基准；PC13 没有定时器通道，不能 PWM。ESP32-C3 上可用任意 GPIO（0–21，11–17 除外），由 LEDC 输出，10 位分辨率。",
            },
            NativeEntrySpec {
                name: "PWM占空比",
                min_args: 1,
                max_args: 1,
                c_fn: "n_pwm_set_duty",
                doc: "PWM占空比(千分比)，范围 0–1000；需先调用 PWM启动，未启动报 E033。改占空比不改变频率。",
            },
            NativeEntrySpec {
                name: "PWM停止",
                min_args: 0,
                max_args: 0,
                c_fn: "n_pwm_stop",
                doc: "关闭 PWM 输出并把引脚拉低；需先调用 PWM启动，未启动报 E033。",
            },
        ],
    },
    NativeModuleSpec {
        name: "队列",
        table: "ipc_queue",
        c_prefix: "JM_QUEUE",
        support: &[
            BoardSupport { board: "host", limits: "槽数 1–8；项固定 32 位整数；超时 0–60000 ms" },
            BoardSupport { board: "f103", limits: "槽数 1–8；项固定 32 位整数；超时 0–60000 ms" },
        ],
        entries: &[
            NativeEntrySpec {
                name: "队列创建",
                min_args: 1,
                max_args: 1,
                c_fn: "n_queue_create",
                doc: "队列创建(槽数)，槽数 1–8；返回整数句柄（1 起）。队列项固定是 32 位整数。",
            },
            NativeEntrySpec {
                name: "队列发送",
                min_args: 2,
                max_args: 3,
                c_fn: "n_queue_send",
                doc: "队列发送(句柄, 整数[, 超时毫秒])；成功返回 真，队列满且超时返回 假。超时默认 0（不等待），范围 0–60000。",
            },
            NativeEntrySpec {
                name: "队列接收",
                min_args: 1,
                max_args: 2,
                c_fn: "n_queue_recv",
                doc: "队列接收(句柄[, 超时毫秒])；有数据返回整数，超时返回 空。超时默认 0。",
            },
            NativeEntrySpec {
                name: "队列数量",
                min_args: 1,
                max_args: 1,
                c_fn: "n_queue_count",
                doc: "返回队列里当前的整数条数。",
            },
            NativeEntrySpec {
                name: "队列销毁",
                min_args: 1,
                max_args: 1,
                c_fn: "n_queue_destroy",
                doc: "队列销毁(句柄)；成功释放该队列控制块并返回 真，句柄无效或已销毁返回 假。正在等待它的任务按“未成功”返回（发送/接收表现为超时）。槽位缓冲归调用方，不随队列释放。",
            },
        ],
    },
    NativeModuleSpec {
        name: "信号量",
        table: "ipc_sem",
        c_prefix: "JM_SEM",
        support: &[
            BoardSupport { board: "host", limits: "初值与上限 0–255；等待超时 0–60000 ms" },
            BoardSupport { board: "f103", limits: "初值与上限 0–255；等待超时 0–60000 ms" },
        ],
        entries: &[
            NativeEntrySpec {
                name: "信号量创建",
                min_args: 1,
                max_args: 2,
                c_fn: "n_sem_create",
                doc: "信号量创建(初值[, 上限])；上限默认 1（二值信号量），两者都在 0–255；返回整数句柄（1 起）。",
            },
            NativeEntrySpec {
                name: "信号量等待",
                min_args: 1,
                max_args: 2,
                c_fn: "n_sem_wait",
                doc: "信号量等待(句柄[, 超时毫秒])；计数大于 0 时减一并返回 真，超时返回 假。超时默认 0。",
            },
            NativeEntrySpec {
                name: "信号量给出",
                min_args: 1,
                max_args: 1,
                c_fn: "n_sem_post",
                doc: "计数加一或唤醒一个等待者；已到上限返回 假。",
            },
        ],
    },
    NativeModuleSpec {
        name: "外部中断",
        table: "f103_exti",
        c_prefix: "JM_IRQ",
        support: &[
            BoardSupport { board: "host", limits: "引脚 0–47，软件模拟投递" },
            BoardSupport { board: "f103", limits: "引脚 0–47；EXTI 线 = 引脚 % 16" },
        ],
        entries: &[
            NativeEntrySpec {
                name: "中断绑定",
                min_args: 2,
                max_args: 3,
                c_fn: "n_irq_bind",
                doc: "中断绑定(引脚, 队列句柄[, 边沿])；引脚 0–47（0–15=PA0–PA15，16–31=PB0–PB15，32–47=PC0–PC15），EXTI 线号 = 引脚 % 16；线 0–4 走 IRQ6–10，线 5–9 走 IRQ23，线 10–15 走 IRQ40。边沿 0=上升（默认）/1=下降/2=双沿。同一条线只能选一个端口，换绑会解绑同线的旧引脚。中断里只把引脚号投进队列，不执行砾代码。",
            },
            NativeEntrySpec {
                name: "中断触发",
                min_args: 1,
                max_args: 1,
                c_fn: "n_irq_trigger",
                doc: "中断触发(引脚)，软件触发该 EXTI 线一次（板上写 SWIER，主机直接模拟投递）；已绑定返回 真，未绑定返回 假。引脚编码同 中断绑定。",
            },
            NativeEntrySpec {
                name: "中断计数",
                min_args: 1,
                max_args: 1,
                c_fn: "n_irq_count",
                doc: "返回该引脚自绑定以来进入中断服务函数的次数。引脚编码同 中断绑定。",
            },
            NativeEntrySpec {
                name: "中断解除",
                min_args: 1,
                max_args: 1,
                c_fn: "n_irq_unbind",
                doc: "取消该引脚的绑定并关闭这条 EXTI 线（同组还有别的线在用时只关本线），之后 中断触发 返回 假。引脚编码同 中断绑定。",
            },
        ],
    },
    NativeModuleSpec {
        name: "总线",
        table: "f103_bus",
        c_prefix: "F103_BUS",
        support: &[
            BoardSupport { board: "host", limits: "I2C 探测 0x3C 为真；SPI 回环" },
            BoardSupport { board: "f103", limits: "I2C 10–400 kHz；SPI1 分频 2–256" },
            BoardSupport { board: "esp32c3", limits: "硬件 I2C（内部上拉可选）；SPI2 分频 2–256" },
        ],
        entries: &[
            NativeEntrySpec {
                name: "I2C初始化",
                min_args: 3,
                max_args: 3,
                c_fn: "n_i2c_init",
                doc: "I2C初始化(SCL引脚, SDA引脚, 速率千赫兹)；引脚编码 0–47（0–15=PA0–PA15，16–31=PB0–PB15，32–47=PC0–PC15）。SCL=26 / SDA=27（PB10/PB11）走硬件 I2C2；其它组合退回软件位翻转（开漏输出，依赖外部上拉）。速率 10–400 kHz，硬件按 APB1 时钟算 CCR/TRISE。返回 真=硬件通道，假=软件模拟。ESP32-C3 上引脚号就是 GPIO 号 0–21，走硬件 I2C（内部上拉可选），返回恒为 真。",
            },
            NativeEntrySpec {
                name: "I2C写",
                min_args: 3,
                max_args: 3,
                c_fn: "n_i2c_write",
                doc: "I2C写(设备地址, 控制字节, 数据字节)；一次完整写事务：START + 地址(写) + 控制 + 数据 + STOP。地址 0–127，控制/数据 0–255。SSD1306 用 控制 0x00 发命令、0x40 发显存数据。",
            },
            NativeEntrySpec {
                name: "I2C写块",
                min_args: 3,
                max_args: 8,
                c_fn: "n_i2c_write_block",
                doc: "I2C写块(设备地址, 控制字节, 数据1[, 数据2 … 数据5])；在同一次事务里连续写 1–5 个数据字节（参数上限 8 个），适合初始化命令段与成段显存写入。参数语义同 I2C写。",
            },
            NativeEntrySpec {
                name: "I2C探测",
                min_args: 1,
                max_args: 1,
                c_fn: "n_i2c_probe",
                doc: "I2C探测(设备地址)：只发地址并等应答，返回 真/假，用于扫描 0x00–0x7F 找设备。主机端口对 0x3C 返回 真（模拟 SSD1306）。",
            },
            NativeEntrySpec {
                name: "SPI初始化",
                min_args: 4,
                max_args: 4,
                c_fn: "n_spi_init",
                doc: "SPI初始化(SCK引脚, MISO引脚, MOSI引脚, 分频)；引脚编码 0–47（0–15=PA0–PA15，16–31=PB0–PB15，32–47=PC0–PC15），三个引脚不能重复。SCK=5 / MISO=6 / MOSI=7（PA5/PA6/PA7）走硬件 SPI1（主机模式 0、MSB 先行、NSS 软件），分频只能是 2/4/8/16/32/64/128/256；其它引脚组合退回软件位翻转（模式 0）。返回 真=硬件通道，假=软件模拟。ESP32-C3 上引脚号就是 GPIO 号 0–21，走 SPI2 主机（模式 0、无片选），分频同为 2–256，返回恒为 真。",
            },
            NativeEntrySpec {
                name: "SPI收发",
                min_args: 1,
                max_args: 1,
                c_fn: "n_spi_transfer",
                doc: "SPI收发(数据字节)：一次全双工交换，发出 0–255 并返回同时收到的字节。需先 SPI初始化，未初始化报 E033。主机端口做回环模拟（返回发出的字节）。",
            },
            NativeEntrySpec {
                name: "SPI写块",
                min_args: 1,
                max_args: 5,
                c_fn: "n_spi_write_block",
                doc: "SPI写块(数据1[, 数据2 … 数据5])：连续发送 1–5 个字节并丢弃收回的数据，适合初始化命令段与成段写入。数据范围 0–255；未初始化报 E033。",
            },
        ],
    },
    NativeModuleSpec {
        name: "网络",
        table: "esp32c3_net",
        c_prefix: "ESP32C3_NET",
        support: &[
            BoardSupport { board: "host", limits: "替身：2 个固定热点、192.0.2.10、固定正文 32 B" },
            BoardSupport { board: "esp32c3", limits: "只支持 2.4G；HTTP 正文 1–512 B；扫描超时 1000–60000 ms" },
        ],
        entries: &[
            NativeEntrySpec {
                name: "网络扫描",
                min_args: 1,
                max_args: 1,
                c_fn: "n_net_scan",
                doc: "网络扫描(超时毫秒)：扫描周围 2.4G 热点，返回发现的数量；超时 1000–60000 毫秒。结果按序号 0..数量-1 供 热点名称/热点信号 读取，下次扫描覆盖。仅 ESP32-C3 实现；其它板报「未知原生函数」。",
            },
            NativeEntrySpec {
                name: "热点名称",
                min_args: 1,
                max_args: 1,
                c_fn: "n_net_ap_name",
                doc: "热点名称(序号)：返回上次 网络扫描 里该序号热点的 SSID 文本；序号越界返回空文本。",
            },
            NativeEntrySpec {
                name: "热点信号",
                min_args: 1,
                max_args: 1,
                c_fn: "n_net_ap_rssi",
                doc: "热点信号(序号)：返回上次 网络扫描 里该序号热点的信号强度（dBm，通常 -90..-30）；序号越界返回 0。",
            },
            NativeEntrySpec {
                name: "网络连接",
                min_args: 2,
                max_args: 2,
                c_fn: "n_net_connect",
                doc: "网络连接(名称, 密码)：以 STA 身份连接指定热点，阻塞直到拿到 IP 或超时 20 秒。返回 0 成功；1 超时未连上；2 参数/状态错误。",
            },
            NativeEntrySpec {
                name: "网络状态",
                min_args: 0,
                max_args: 0,
                c_fn: "n_net_status",
                doc: "网络状态()：已联网返回 真（拿到 IP），否则返回 假。",
            },
            NativeEntrySpec {
                name: "网络地址",
                min_args: 0,
                max_args: 0,
                c_fn: "n_net_ip",
                doc: "网络地址()：返回本机 IPv4 文本（例如 192.168.1.23）；未联网返回空文本。",
            },
            NativeEntrySpec {
                name: "网络获取",
                min_args: 2,
                max_args: 2,
                c_fn: "n_net_http_get",
                doc: "网络获取(网址, 最大字节)：对 http://主机[:端口]/路径 发一次 HTTP/1.1 GET（Connection: close），默认超时 8 秒，返回响应体前「最大字节」个字节的文本（1–512）。支持 Transfer-Encoding: chunked；失败返回空文本。",
            },
            NativeEntrySpec {
                name: "网络请求",
                min_args: 4,
                max_args: 4,
                c_fn: "n_net_http_request",
                doc: "网络请求(网址, 最大字节, 超时毫秒, 重试次数)：与 网络获取 相同，但可指定单次超时（0=8000，范围 500–30000 毫秒）与重试次数（0–3；只对连接失败或空响应重试）。用于不稳定的接口与需要复现重试行为的实验。",
            },
            NativeEntrySpec {
                name: "网络断开",
                min_args: 0,
                max_args: 0,
                c_fn: "n_net_disconnect",
                doc: "网络断开()：断开当前热点连接并释放 IP，返回 0。",
            },
        ],
    },
    NativeModuleSpec {
        name: "蓝牙",
        table: "esp32c3_ble",
        c_prefix: "ESP32C3_BLE",
        support: &[
            BoardSupport { board: "esp32c3", limits: "设备名 1–20 B；特征读写 1–180 B；配对密码 0–999999" },
        ],
        entries: &[
            NativeEntrySpec {
                name: "蓝牙启动",
                min_args: 1,
                max_args: 1,
                c_fn: "n_ble_start",
                doc: "蓝牙启动(设备名)：初始化 BLE 并以该名字开始广播，设备名 1–20 字节。GATT 服务 UUID 6e400001-b5a3-f393-e0a9-e50e24dcca9e，特征 6e400002 可写、6e400003 可读可通知。返回 0 成功，非 0 失败（重复启动直接返回 0）。仅 ESP32-C3 实现。",
            },
            NativeEntrySpec {
                name: "蓝牙已连接",
                min_args: 0,
                max_args: 0,
                c_fn: "n_ble_connected",
                doc: "蓝牙已连接()：有中心设备连上返回 真，否则 假。",
            },
            NativeEntrySpec {
                name: "蓝牙写入",
                min_args: 1,
                max_args: 1,
                c_fn: "n_ble_write",
                doc: "蓝牙写入(文本)：把文本写进可读特征（6e400003）并通知已订阅的中心设备，1–180 字节。未连接返回 1；未启动返回 2；成功 0。",
            },
            NativeEntrySpec {
                name: "蓝牙读取",
                min_args: 0,
                max_args: 0,
                c_fn: "n_ble_read",
                doc: "蓝牙读取()：返回中心设备最近一次写入「可写特征」的文本；没有则空文本。",
            },
            NativeEntrySpec {
                name: "蓝牙配对",
                min_args: 1,
                max_args: 1,
                c_fn: "n_ble_pair",
                doc: "蓝牙配对(静态密码)：开启配对/绑定并要求加密（LE Secure Connections + MITM），静态密码 0–999999，手机端输入同值。需在 蓝牙启动 之后调用；已连接时立即发起加密请求。返回 0；未启动返回 2；参数越界报错。",
            },
            NativeEntrySpec {
                name: "蓝牙加密",
                min_args: 0,
                max_args: 0,
                c_fn: "n_ble_encrypted",
                doc: "蓝牙加密()：当前连接已完成配对/加密返回 真，否则 假（未连接、未启用配对也是 假）。",
            },
            NativeEntrySpec {
                name: "蓝牙状态",
                min_args: 1,
                max_args: 1,
                c_fn: "n_ble_status",
                doc: "蓝牙状态(文本)：更新「设备状态特征」（服务 6e400010-…，特征 6e400011-…，可读 + 通知），已订阅时推送通知。1–180 字节。返回 0；未连接返回 1；未启动返回 2。",
            },
            NativeEntrySpec {
                name: "蓝牙状态读",
                min_args: 0,
                max_args: 0,
                c_fn: "n_ble_status_read",
                doc: "蓝牙状态读()：返回本机最近一次 蓝牙状态 设置的文本（供砾程序自己回读）。",
            },
            NativeEntrySpec {
                name: "蓝牙停止",
                min_args: 0,
                max_args: 0,
                c_fn: "n_ble_stop",
                doc: "蓝牙停止()：停止广播并反初始化 BLE，返回 0。",
            },
        ],
    },
    NativeModuleSpec {
        name: "系统",
        table: "esp32c3_sys",
        c_prefix: "ESP32C3_SYS",
        support: &[
            BoardSupport { board: "esp32c3", limits: "延时 0–60000 ms；light sleep 1–60000 ms；deep sleep 0–3600 s；深睡唤醒脚仅 GPIO0–5" },
        ],
        entries: &[
            NativeEntrySpec {
                name: "延时毫秒",
                min_args: 1,
                max_args: 1,
                c_fn: "n_sys_delay",
                doc: "延时毫秒(毫秒)：让出 CPU 睡眠指定时长，0–60000 毫秒；与「等待毫秒」的区别是这里会把时间片交给系统任务，适合轮询类实验。仅 ESP32-C3 实现。",
            },
            NativeEntrySpec {
                name: "休眠毫秒",
                min_args: 1,
                max_args: 1,
                c_fn: "n_sys_light_sleep",
                doc: "休眠毫秒(毫秒)：进入 light sleep，定时唤醒（1–60000 毫秒）。RAM 与 VM 状态保留；返回 0 正常唤醒，4 进入失败。Wi-Fi/蓝牙活动期间不保证可用，做省电实验前先断开。",
            },
            NativeEntrySpec {
                name: "深睡秒",
                min_args: 1,
                max_args: 1,
                c_fn: "n_sys_deep_sleep",
                doc: "深睡秒(秒)：进入 deep sleep（0–3600 秒）。正数=定时唤醒，并覆盖 深睡唤醒定时 设的时长；0=不定时，只等已配置的唤醒源（没配就靠复位/EN 键）。RAM 不保留，唤醒等价于复位：本函数不返回，砾程序从头开始。返回 4 表示没能进入深睡。",
            },
            NativeEntrySpec {
                name: "深睡唤醒脚",
                min_args: 2,
                max_args: 2,
                c_fn: "n_sys_wake_pin",
                doc: "深睡唤醒脚(引脚, 电平)：登记一个深睡唤醒引脚，电平 0=低电平唤醒、1=高电平唤醒。ESP32-C3 只有 GPIO0–5 支持深睡唤醒；内部上下拉由芯片按电平自动配置。返回 0 成功、4 硬件拒绝。多脚时电平以最后一次为准；登记后还要调 深睡秒 才会睡下去。",
            },
            NativeEntrySpec {
                name: "深睡唤醒定时",
                min_args: 1,
                max_args: 1,
                c_fn: "n_sys_wake_timer",
                doc: "深睡唤醒定时(秒)：登记定时唤醒 1–3600 秒，和 深睡唤醒脚 可以同时用（先醒者为准）。登记后调 深睡秒(0) 才按这个时长睡；深睡秒(正数) 会覆盖它。返回 0 成功、4 硬件拒绝。",
            },
            NativeEntrySpec {
                name: "唤醒原因",
                min_args: 0,
                max_args: 0,
                c_fn: "n_sys_wake_reason",
                doc: "唤醒原因()：0=定时唤醒、1=引脚唤醒、2=其他（上电、看门狗/软件复位、从没睡过）。深睡唤醒等价于复位，所以砾程序重头跑时先问一次这个就知道是谁叫醒的。",
            },
        ],
    },
    NativeModuleSpec {
        name: "时间",
        table: "esp32c3_time",
        c_prefix: "ESP32C3_TIME",
        support: &[
            BoardSupport { board: "host", limits: "软件计时（编译时刻 + 开机时长），不做 SNTP" },
            BoardSupport { board: "f103", limits: "软件计时（编译时刻 + 开机时长），不做 SNTP" },
            BoardSupport { board: "esp32c3", limits: "SNTP 对时；时区 -12..14；超时 1000–30000 ms" },
        ],
        entries: &[
            NativeEntrySpec {
                name: "时间设置",
                min_args: 1,
                max_args: 2,
                c_fn: "n_time_set",
                doc: "时间设置(时区小时[, 超时毫秒])：记下时区（-12..14），ESP32-C3 上同时做一次 SNTP 对时（默认超时 5000，范围 1000–30000）。返回 0 成功；1 超时（已联网但没拿到时间）；2 未联网（先 网络连接）；3 参数越界。F103 与主机只有软件计时：只记时区，直接返回 0。",
            },
            NativeEntrySpec {
                name: "时间戳",
                min_args: 0,
                max_args: 0,
                c_fn: "n_time_stamp",
                doc: "时间戳()：返回自 2026-01-01 00:00:00 UTC（砾纪元）起的秒数。对过时就是真实时间；没对时退回「编译时刻 + 开机时长」。29 位整数上限约 8.5 年（到 2034-06），超出会溢出。",
            },
            NativeEntrySpec {
                name: "格式化时间",
                min_args: 0,
                max_args: 2,
                c_fn: "n_time_format",
                doc: "格式化时间([时间戳][, 时区小时])：把砾纪元秒格式化成 `2026-11-29 13:45:07`。省略时间戳取当前时间，省略时区用 时间设置 记下的值。时区 -12..14，越界报 E030。",
            },
            NativeEntrySpec {
                name: "时区偏移",
                min_args: 0,
                max_args: 0,
                c_fn: "n_time_zone",
                doc: "时区偏移()：返回 时间设置 记下的小时偏移（默认 8）。",
            },
        ],
    },
    NativeModuleSpec {
        name: "文件",
        table: "esp32c3_fs",
        c_prefix: "ESP32C3_FS",
        support: &[
            BoardSupport { board: "host", limits: "build/hostfs 同语义（真实文件）" },
            BoardSupport { board: "esp32c3", limits: "LittleFS 64 KB；读 ≤2048 B、写 ≤1024 B；路径 ≤60 B" },
        ],
        entries: &[
            NativeEntrySpec {
                name: "文件读",
                min_args: 1,
                max_args: 2,
                c_fn: "n_fs_read",
                doc: "文件读(路径[, 最大字节])：按 UTF-8 文本读文件，返回前「最大字节」个字节（默认 512，范围 1–2048）；文件不存在或读失败返回 空。路径是相对存储根的相对路径：不带前导 `/`、不能含 `..`、≤60 字节。ESP32-C3 上存储根是 LittleFS 的 `/littlefs`（分区 `storage`，首次使用自动格式化）；F103 不登记该表。",
            },
            NativeEntrySpec {
                name: "文件写",
                min_args: 2,
                max_args: 2,
                c_fn: "n_fs_write",
                doc: "文件写(路径, 内容)：整体覆盖写入，文件不存在则创建；成功返回 真，失败返回 假。内容 ≤1024 字节，超长报 E030。",
            },
            NativeEntrySpec {
                name: "文件追加",
                min_args: 2,
                max_args: 2,
                c_fn: "n_fs_append",
                doc: "文件追加(路径, 内容)：把内容追加到文件末尾，文件不存在则创建；成功返回 真，失败返回 假。内容 ≤1024 字节，超长报 E030。",
            },
            NativeEntrySpec {
                name: "文件存在",
                min_args: 1,
                max_args: 1,
                c_fn: "n_fs_exists",
                doc: "文件存在(路径)：路径存在（文件或目录）返回 真，否则 假。",
            },
            NativeEntrySpec {
                name: "文件列表",
                min_args: 1,
                max_args: 1,
                c_fn: "n_fs_list",
                doc: "文件列表(目录)：列出该目录下的名字（文件与子目录），每行一个、按字节序排序；目录写成空文本时列存储根。目录不存在或不是目录返回 空。",
            },
            NativeEntrySpec {
                name: "文件删除",
                min_args: 1,
                max_args: 1,
                c_fn: "n_fs_remove",
                doc: "文件删除(路径)：删除文件；成功返回 真，不存在或失败返回 假。删除目录请先清空里面的文件（只删空目录以外的内容）。",
            },
        ],
    },
    NativeModuleSpec {
        name: "消息",
        table: "esp32c3_mqtt",
        c_prefix: "ESP32C3_MQTT",
        support: &[
            BoardSupport { board: "esp32c3", limits: "主题 1–63 B；正文 ≤256 B；接收超时 0–60000 ms" },
        ],
        entries: &[
            NativeEntrySpec {
                name: "消息连接",
                min_args: 2,
                max_args: 2,
                c_fn: "n_mqtt_connect",
                doc: "消息连接(地址, 客户端编号)：启动 MQTT 客户端，地址形如 mqtt://主机:1883 或 mqtts://主机:8883（TLS 用芯片内置根证书包）。连接是异步的，用 消息状态 轮询。返回 0 已启动；1 已在运行；2 参数错误；3 初始化失败；4 未联网。仅 ESP32-C3 实现。",
            },
            NativeEntrySpec {
                name: "消息状态",
                min_args: 0,
                max_args: 0,
                c_fn: "n_mqtt_status",
                doc: "消息状态()：与 broker 已连接返回 真，否则 假（含断线重连期间）。",
            },
            NativeEntrySpec {
                name: "消息订阅",
                min_args: 1,
                max_args: 1,
                c_fn: "n_mqtt_subscribe",
                doc: "消息订阅(主题)：订阅一个主题（QoS 1，主题 1–63 字节），已连接时立即订阅，断线重连后自动重订；只保留最近一次订阅。返回 0；未启动返回 2。",
            },
            NativeEntrySpec {
                name: "消息接收",
                min_args: 1,
                max_args: 1,
                c_fn: "n_mqtt_receive",
                doc: "消息接收(超时毫秒)：最多等待指定毫秒（0–60000）收取一条已订阅消息，返回消息正文（最多 256 字节，超出截断）；超时返回空文本。短于 256 字节的消息一次收全。",
            },
            NativeEntrySpec {
                name: "消息发布",
                min_args: 2,
                max_args: 2,
                c_fn: "n_mqtt_publish",
                doc: "消息发布(主题, 正文)：向主题发布一条 QoS 1 消息（正文 ≤256 字节）。成功返回 0；未连接返回 1；未启动返回 2；发送失败返回 3。",
            },
            NativeEntrySpec {
                name: "消息断开",
                min_args: 0,
                max_args: 0,
                c_fn: "n_mqtt_disconnect",
                doc: "消息断开()：停止并销毁 MQTT 客户端，返回 0（未启动也返回 0）。",
            },
        ],
    },
    NativeModuleSpec {
        name: "升级",
        table: "esp32c3_ota",
        c_prefix: "ESP32C3_OTA",
        support: &[
            BoardSupport { board: "host", limits: "替身：槽号 0、升级返回 0、升级重启不重启" },
            BoardSupport { board: "esp32c3", limits: "双 OTA 槽（各 0x1F0000）；http/https 镜像" },
        ],
        entries: &[
            NativeEntrySpec {
                name: "升级网址",
                min_args: 1,
                max_args: 1,
                c_fn: "n_ota_url",
                doc: "升级网址(网址)：用 esp_https_ota 从 http:// 或 https:// 下载应用镜像（构建产物的 .ota.bin），写入非运行槽并把启动槽切过去；https 用芯片内置根证书包。返回 0 成功（未重启）；1 未联网；2 下载/校验失败；3 参数错误。成功后用 升级重启 生效。仅 ESP32-C3 实现。",
            },
            NativeEntrySpec {
                name: "升级确认",
                min_args: 0,
                max_args: 0,
                c_fn: "n_ota_confirm",
                doc: "升级确认()：把当前运行槽标记为有效并取消回滚（CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE 下，新固件首次启动是 pending-verify）。普通固件由 main 自动确认，只有 -NoConfirm 构建才需要砾代码手动调用。返回 0。",
            },
            NativeEntrySpec {
                name: "升级回滚",
                min_args: 0,
                max_args: 0,
                c_fn: "n_ota_rollback",
                doc: "升级回滚()：把当前槽标记为无效并立即重启，回到升级前的槽。断电回滚也走同一机制（未确认就复位）。正常情况不返回；失败返回 4。",
            },
            NativeEntrySpec {
                name: "升级分区",
                min_args: 0,
                max_args: 0,
                c_fn: "n_ota_slot",
                doc: "升级分区()：返回当前运行的 OTA 槽号（0 = ota_0，1 = ota_1），用于升级前后对比。",
            },
            NativeEntrySpec {
                name: "升级重启",
                min_args: 0,
                max_args: 0,
                c_fn: "n_ota_reboot",
                doc: "升级重启()：立即重启，让刚写入并切换的槽生效。正常情况不返回。",
            },
        ],
    },
    NativeModuleSpec {
        name: "板",
        table: "board_info",
        c_prefix: "BOARD_INFO",
        support: &[
            BoardSupport {
                board: "host",
                limits: "板名 主机；板载灯 8（替身）；时基单位 毫秒",
            },
            BoardSupport {
                board: "f103",
                limits: "板名 STM32F103C8T6；板载灯 PC13 = 45；时基单位 毫秒",
            },
            BoardSupport {
                board: "esp32c3",
                limits: "板名 ESP32-C3；板载灯 GPIO8 = 8；时基单位 微秒",
            },
        ],
        entries: &[
            NativeEntrySpec {
                name: "板名",
                min_args: 0,
                max_args: 0,
                c_fn: "n_board_name",
                doc: "板名()：返回这块板的名字——主机 / `STM32F103C8T6` / `ESP32-C3`，用于打印与按板分支（`如果 板名() == \"ESP32-C3\":`）。",
            },
            NativeEntrySpec {
                name: "板载灯",
                min_args: 0,
                max_args: 0,
                c_fn: "n_board_led",
                doc: "板载灯()：返回板载 LED 的引脚号，可直接传给 引脚写/引脚读——ESP32-C3 是 8（GPIO8），F103 是 45（PC13），主机替身返回 8。教程与示例用它就不必按板改数字。",
            },
            NativeEntrySpec {
                name: "时基单位",
                min_args: 0,
                max_args: 0,
                c_fn: "n_board_tick_unit",
                doc: "时基单位()：返回 定时器计数 的单位文本——F103 与主机是 `毫秒`，ESP32-C3 是 `微秒`。需要换算时先问它，别按板写死。",
            },
            NativeEntrySpec {
                name: "能力",
                min_args: 1,
                max_args: 1,
                c_fn: "n_board_has",
                doc: "能力(模块名)：这块板上有没有这个原生模块，等价于 有模块(模块名)（LI073）；放在 板 模块里是为了和 板名/板载灯 一起读。名字写错或没登记都返回 `假`。",
            },
        ],
    },
    NativeModuleSpec {
        name: "时基",
        table: "clock",
        c_prefix: "CLOCK",
        support: &[
            BoardSupport {
                board: "host",
                limits: "毫秒计数 0–268435455（约 3.1 天回绕）、分辨 1 ms；微秒计数 = 毫秒×1000（1 ms 分辨率，约 4.5 分钟回绕）",
            },
            BoardSupport {
                board: "f103",
                limits: "毫秒计数 0–268435455（约 3.1 天回绕）、分辨 1 ms；微秒计数 = 毫秒×1000（1 ms 分辨率，约 4.5 分钟回绕）",
            },
            BoardSupport {
                board: "esp32c3",
                limits: "毫秒计数 0–268435455（约 3.1 天回绕）；微秒计数是真微秒（约 4.5 分钟回绕）",
            },
        ],
        entries: &[
            NativeEntrySpec {
                name: "毫秒计数",
                min_args: 0,
                max_args: 0,
                c_fn: "n_clock_ms",
                doc: "毫秒计数()：从开机起的毫秒数。语言整数是 29 位有符号，装不下完整 32 位，所以只暴露低 28 位：范围 0–268435455，约 3.1 天回绕。三块板语义与回绕一致，跨板测量用它，别用 `定时器计数`（那个单位随板变）。",
            },
            NativeEntrySpec {
                name: "微秒计数",
                min_args: 0,
                max_args: 0,
                c_fn: "n_clock_us",
                doc: "微秒计数()：从开机起的微秒数，同样只暴露低 28 位（0–268435455，约 4.5 分钟回绕）。ESP32-C3 是真微秒；F103 与主机由毫秒×1000 得来，分辨率 1 ms。用差值测量，间隔务必短于回绕周期。",
            },
        ],
    },
];

pub const NATIVE_HEADER_PATH: &str = "runtime/include/jm_native_table.h";

pub fn module(name: &str) -> Option<&'static NativeModuleSpec> {
    MODULES.iter().find(|m| m.name == name)
}

pub fn entry(name: &str) -> Option<(&'static NativeModuleSpec, &'static NativeEntrySpec)> {
    for m in MODULES {
        for e in m.entries {
            if e.name == name {
                return Some((m, e));
            }
        }
    }
    None
}

pub fn module_names() -> String {
    MODULES
        .iter()
        .map(|m| m.name)
        .collect::<Vec<_>>()
        .join("、")
}

/// 板 id 的显示名（`--板` 的错误提示与矩阵表头用）；未知 id 返回 None。
pub fn board_name(id: &str) -> Option<&'static str> {
    BOARDS.iter().find(|b| b.id == id).map(|b| b.name)
}

/// 全部板 id（按规格顺序），用于「可用：…」提示。
pub fn board_ids() -> String {
    BOARDS.iter().map(|b| b.id).collect::<Vec<_>>().join("、")
}

/// 这块板是否支持某个原生模块。LI076：`micc --板` 的编译期门禁读这里，
/// 与 `--caps` / 能力矩阵 / 板级登记走同一份 `support`。
pub fn module_supported_on(module_name: &str, board: &str) -> bool {
    module(module_name)
        .map(|m| m.support.iter().any(|s| s.board == board))
        .unwrap_or(false)
}

/// 这块板支持的原生模块名（保持规格顺序），用于「这块板支持：…」提示。
pub fn supported_module_names(board: &str) -> String {
    MODULES
        .iter()
        .filter(|m| m.support.iter().any(|s| s.board == board))
        .map(|m| m.name)
        .collect::<Vec<_>>()
        .join("、")
}

/// 在已导入的模块里找与 `name` 只差一个字的函数，用于拼错提示。
pub fn suggest(
    name: &str,
    imported: &HashSet<String>,
) -> Option<(&'static NativeModuleSpec, &'static NativeEntrySpec)> {
    if name.chars().count() < 3 {
        return None;
    }
    let mut best: Option<(usize, &'static NativeModuleSpec, &'static NativeEntrySpec)> = None;
    for m in MODULES {
        if !m.entries.iter().any(|e| imported.contains(e.name)) {
            continue;
        }
        for e in m.entries {
            let d = edit_distance(name, e.name);
            if d <= 1 && best.as_ref().map(|(bd, _, _)| d < *bd).unwrap_or(true) {
                best = Some((d, m, e));
            }
        }
    }
    best.map(|(_, m, e)| (m, e))
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

fn validate() -> Result<(), String> {
    let mut module_names_seen = HashSet::new();
    let mut entry_names_seen = HashSet::new();
    let mut isr_names_seen = HashSet::new();
    for name in ISR_SAFE_ENTRIES {
        if !isr_names_seen.insert(*name) {
            return Err(format!("ISR-safe 清单里「{}」重复", name));
        }
        if entry(name).is_none() {
            return Err(format!("ISR-safe 清单里的「{}」不是已登记的原生函数", name));
        }
    }
    for m in MODULES {
        if !module_names_seen.insert(m.name) {
            return Err(format!("模块名「{}」重复", m.name));
        }
        if m.entries.is_empty() {
            return Err(format!("模块「{}」没有任何原生函数", m.name));
        }
        for e in m.entries {
            if !entry_names_seen.insert(e.name) {
                return Err(format!("原生函数名「{}」在多个模块里重复", e.name));
            }
            if e.c_fn.is_empty() {
                return Err(format!("原生函数「{}」缺少 C 函数名", e.name));
            }
            if e.min_args > e.max_args || e.max_args > 8 {
                return Err(format!(
                    "原生函数「{}」的参数个数范围不合法：{}..{}",
                    e.name, e.min_args, e.max_args
                ));
            }
        }
    }
    Ok(())
}

/// 生成原生表头（`runtime/include/jm_native_table.h`）。
/// 每个模块生成独立的一组宏：`<前缀>_TABLE_NAME` / `_ENTRY_COUNT` / `_TABLE_INIT`。
/// 板级与主机端口都包含这一份头文件，只展开各自需要的表。
pub fn render_c_header() -> Result<String, String> {
    validate()?;

    let mut s = String::new();
    s.push_str("/* 本文件由 `micc --emit-native-header` 从 compiler/src/native_spec.rs 生成，不要手改。 */\n");
    for m in MODULES {
        let guard = format!("{}_TABLE_H", m.c_prefix);
        s.push_str(&format!(
            "/* 原生表 {}：{} 项 */\n",
            m.table,
            m.entries.len()
        ));
        s.push_str(&format!("#ifndef {}\n", guard));
        s.push_str(&format!("#define {}\n\n", guard));
        s.push_str(&format!(
            "#define {}_TABLE_NAME \"{}\"\n",
            m.c_prefix, m.table
        ));
        s.push_str(&format!(
            "#define {}_ENTRY_COUNT {}u\n\n",
            m.c_prefix,
            m.entries.len()
        ));
        s.push_str("/* 在 JmNativeEntry 数组初始化处展开；名字、参数个数、C 函数名都来自同一份规格。 */\n");
        s.push_str(&format!("#define {}_TABLE_INIT \\\n", m.c_prefix));
        let n = m.entries.len();
        for (i, e) in m.entries.iter().enumerate() {
            let flags = if is_isr_safe(e.name) {
                "JM_NATIVE_ISR_SAFE"
            } else {
                "0u"
            };
            s.push_str(&format!(
                "    {{\"{}\", {}, {}u, {}u, {}, 0u}}{}\n",
                e.name,
                e.c_fn,
                e.min_args,
                e.max_args,
                flags,
                if i + 1 < n { ", \\" } else { "" }
            ));
        }
        s.push_str(&format!("\n#endif /* {} */\n\n", guard));
    }

    // ---- LI073：能力探测用的两张表（同一个来源，不再手写） ----
    let total: usize = MODULES.iter().map(|m| m.entries.len()).sum();
    s.push_str("/* ---- LI073：能力探测 ----\n");
    s.push_str(" * `JM_NATIVE_MODULE_PROBES`：模块名 + 该模块的第一个函数名；\n");
    s.push_str(" * 表是整体登记、不会半截，探到一个函数就说明这块板有整张表。 */\n");
    s.push_str(&format!("#define JM_NATIVE_MODULE_COUNT {}u\n", MODULES.len()));
    s.push_str("#define JM_NATIVE_MODULE_PROBES \\\n");
    let nmod = MODULES.len();
    for (i, m) in MODULES.iter().enumerate() {
        s.push_str(&format!(
            "    {{\"{}\", \"{}\"}}{}\n",
            m.name,
            m.entries[0].name,
            if i + 1 < nmod { ", \\" } else { "" }
        ));
    }
    s.push_str("\n/* 规格里的全部原生函数名（按模块分组）与对应的模块下标：\n");
    s.push_str(" * 读/调用未定义名字时，用它把「拼错了」和「这块板没登记」分开。 */\n");
    s.push_str(&format!("#define JM_NATIVE_KNOWN_COUNT {}u\n", total));
    s.push_str("#define JM_NATIVE_KNOWN_NAMES \\\n");
    let mut n = 0usize;
    for m in MODULES {
        for e in m.entries {
            n += 1;
            s.push_str(&format!(
                "    \"{}\"{}\n",
                e.name,
                if n < total { ", \\" } else { "" }
            ));
        }
    }
    s.push_str("\n#define JM_NATIVE_KNOWN_MODULE_IDX \\\n");
    let mut n = 0usize;
    for (mi, m) in MODULES.iter().enumerate() {
        for _ in m.entries {
            n += 1;
            s.push_str(&format!(
                "    {}{}\n",
                mi,
                if n < total { ", \\" } else { "" }
            ));
        }
    }
    Ok(s)
}

fn header_path() -> PathBuf {
    crate::langcard::repo_root().join(NATIVE_HEADER_PATH)
}

fn first_diff(expected: &str, actual: &str) -> String {
    for (i, (a, b)) in expected.lines().zip(actual.lines()).enumerate() {
        if a != b {
            return format!("第 {} 行不一致\n  期望：{}\n  实际：{}", i + 1, a, b);
        }
    }
    let (e, a) = (expected.lines().count(), actual.lines().count());
    format!("行数不一致：期望 {} 行，实际 {} 行", e, a)
}

/// `--check-native`：CI 防漂移。
pub fn check() -> Result<(), String> {
    let path = header_path();
    let want = render_c_header()?;
    let got = std::fs::read_to_string(&path)
        .map_err(|e| format!("读不了原生表头 {}：{}", path.display(), e))?
        .replace("\r\n", "\n");
    if got != want {
        return Err(format!(
            "{} 与 compiler/src/native_spec.rs 不一致：{}\n请运行 `micc --emit-native-header > {}` 重新生成",
            path.display(),
            first_diff(&want, &got),
            NATIVE_HEADER_PATH
        ));
    }
    println!("原生表头通过校验：{} 与规格一致", path.display());
    Ok(())
}
