#include "jishim.h"
#include "esp_ota_ops.h"
#include "esp_system.h"
#include "esp_task_wdt.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "esp32c3_port.h"
#include "esp32c3_native.h"

/* 由构建脚本从 .jmb 生成（micc --emit-blob） */
extern const unsigned char jm_app_jmb[];
extern const uint32_t jm_app_jmb_len;

/* LI069：横幅里的复位原因，直接把 ESP-IDF 的枚举翻成中文。 */
static const char *reset_reason_text(esp_reset_reason_t r)
{
    switch (r) {
    case ESP_RST_POWERON:
        return "上电";
    case ESP_RST_EXT:
        return "外部复位";
    case ESP_RST_SW:
        return "软件复位";
    case ESP_RST_PANIC:
        return "异常/panic";
    case ESP_RST_INT_WDT:
        return "中断看门狗";
    case ESP_RST_TASK_WDT:
        return "任务看门狗";
    case ESP_RST_WDT:
        return "其它看门狗";
    case ESP_RST_DEEPSLEEP:
        return "深睡唤醒";
    case ESP_RST_BROWNOUT:
        return "欠压";
    case ESP_RST_SDIO:
        return "SDIO";
    case ESP_RST_USB:
        return "USB";
    case ESP_RST_JTAG:
        return "JTAG";
    case ESP_RST_EFUSE:
        return "efuse 错误";
    case ESP_RST_PWR_GLITCH:
        return "电源毛刺";
    case ESP_RST_CPU_LOCKUP:
        return "CPU 锁死";
    default:
        return "未知";
    }
}

#if JM_FAULT_STACK
/* LI069 故障注入：在小栈任务里递归写穿栈底。
 * 递归一到底就调用 vTaskDelay 让出，让调度器的金丝雀检查发现越界。 */
static void fault_stack_recurse(int n)
{
    volatile unsigned char buf[96];

    buf[0] = (unsigned char)n;
    if (n > 0) {
        fault_stack_recurse(n - 1);
    } else {
        vTaskDelay(1);
    }
    (void)buf[0];
}

static void fault_stack_task(void *arg)
{
    (void)arg;
    fault_stack_recurse(7);
    vTaskDelete(NULL);
}
#endif

void app_main(void)
{
    port_init();

    port_log("\r\n砾（LI）运行时 · ESP32-C3（骨架）\r\n");
    port_log("复位原因: ");
    port_log(reset_reason_text(esp_reset_reason()));
    port_log("（");
    port_log_u32((uint32_t)esp_reset_reason());
    port_log("）\r\n");
    port_log("系统时钟: ");
    port_log_u32(port_sysclk());
    port_log(" Hz\r\n");
    port_log("内嵌程序: ");
    port_log_u32(jm_app_jmb_len);
    port_log(" 字节\r\n");
    const esp_partition_t *running = esp_ota_get_running_partition();
    port_log("运行分区: ");
    port_log(running != NULL ? running->label : "?");
    port_log("\r\n");

#if JM_FAULT_STACK
    /* LI069 故障注入：任务栈溢出（金丝雀检查 → 钩子打印任务名 → 软复位）。 */
    port_log("[注入] 任务栈溢出：768 字节小栈 + 8 层递归\r\n");
    if (xTaskCreate(fault_stack_task, "故障栈", 768, NULL, 5, NULL) != pdPASS) {
        port_log("[注入] 故障任务创建失败\r\n");
    }
#endif

#if JM_FAULT_WDT
    /* LI069 故障注入：主任务挂到看门狗上，再不喂狗。 */
    {
        esp_task_wdt_config_t cfg = {
            .timeout_ms = 1000,
            .idle_core_mask = 0,
            .trigger_panic = true,
        };
        esp_task_wdt_reconfigure(&cfg);
        esp_task_wdt_add(NULL);
        port_log("[注入] 看门狗：主任务 1 秒不喂狗\r\n");
        for (;;) {
            /* 忙等，故意不喂狗也不让出 */
        }
    }
#endif

    if (esp32c3_native_register() != 0) {
        port_log("[原生] 登记失败\r\n");
    } else {
        port_log("[原生] 网络 / 消息 / 蓝牙 / 系统 / 时基 / 板 / 引脚 / ADC / 定时器 / 总线 / 升级 / 文件 / 时间\r\n");
    }

    /* OTA 回滚：新固件启动起来且原生表登记成功就确认有效。
       要验证断电回滚时用 -NoConfirm 构建（定义 JM_OTA_NO_CONFIRM），
       让镜像保持 pending-verify，复位后 bootloader 会回到旧槽。 */
#ifndef JM_OTA_NO_CONFIRM
    esp_ota_mark_app_valid_cancel_rollback();
#endif

    port_log("\r\n[砾] 开始执行\r\n");
    if (jm_run(jm_app_jmb, (size_t)jm_app_jmb_len) == 0) {
        port_log("\r\n[砾] 程序正常结束\r\n");
    } else {
        port_log("\r\n[砾] 运行失败: ");
        port_log(jm_last_error());
        port_log("\r\n");
    }

    /* LI069：任务栈余量（高水位=历史最小剩余），接近见底时告警。 */
    {
        uint32_t left = (uint32_t)uxTaskGetStackHighWaterMark(NULL) * (uint32_t)sizeof(StackType_t);
        port_log("[砾] 任务栈剩余: ");
        port_log_u32(left);
        port_log(" 字节\r\n");
        if (left < 512u) {
            port_log("[告警] 任务栈余量不足 512 字节\r\n");
        }
    }

#if JM_STACK_WATERMARK
    /* LI069：VM 值栈高水位（-StackDiag 观测构建才采集，默认固件不付这份开销）。 */
    {
        extern uint16_t jm_stack_hw;
        uint32_t pct = (uint32_t)jm_stack_hw * 100u / (uint32_t)JM_STACK_SLOTS;
        port_log("[砾] 值栈峰值: ");
        port_log_u32(jm_stack_hw);
        port_log(" 槽 / ");
        port_log_u32(JM_STACK_SLOTS);
        port_log("（");
        port_log_u32(pct);
        port_log("%）\r\n");
        if (pct >= 90u) {
            port_log("[告警] 值栈水位 ");
            port_log_u32(pct);
            port_log("%（≥90%），已经贴近上限\r\n");
        }
    }
#endif

    for (;;) {
        port_delay_ms(1000);
    }
}
