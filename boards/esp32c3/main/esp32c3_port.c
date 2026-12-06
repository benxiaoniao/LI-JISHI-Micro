#include <stdio.h>
#include <string.h>

#include "esp_private/esp_clk.h"
#include "esp_rom_sys.h"
#include "esp_system.h"
#include "esp_task_wdt.h"
#include "esp_timer.h"
#include "driver/gpio.h"
#include "driver/usb_serial_jtag.h"
#include "driver/usb_serial_jtag_vfs.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"

#include "esp32c3_port.h"

/* 控制台：装 USB Serial/JTAG 驱动后直接写，超时 0 —— 电脑上没开串口终端时
 * 只会丢字，不会把 VM 任务阻塞住（否则「打印」会把后续逻辑拖死）。 */
static void console_write(const char *s, uint32_t n)
{
    uint32_t off = 0;

    while (off < n) {
        int w = usb_serial_jtag_write_bytes(s + off, (size_t)(n - off), 0);
        if (w <= 0) {
            break;
        }
        off += (uint32_t)w;
    }
}

static void console_putc(char c)
{
    console_write(&c, 1u);
}

void port_init(void)
{
    gpio_config_t io;

    usb_serial_jtag_driver_config_t usb_cfg = USB_SERIAL_JTAG_DRIVER_CONFIG_DEFAULT();
    usb_serial_jtag_driver_install(&usb_cfg);
    usb_serial_jtag_vfs_use_driver();

#if CONFIG_ESP_TASK_WDT_EN
    /* 砾的 VM 是长时间不返回的计算循环，不该被空闲任务看门狗当成死锁。
     * 这里只把空闲核从看门狗里摘掉，超时与 panic 行为保持默认。 */
    esp_task_wdt_config_t wdt_cfg = {
        .timeout_ms = (CONFIG_ESP_TASK_WDT_TIMEOUT_S * 1000),
        .idle_core_mask = 0,
        .trigger_panic = false,
    };
    esp_task_wdt_reconfigure(&wdt_cfg);
#endif

    memset(&io, 0, sizeof(io));
    io.pin_bit_mask = 1ull << ESP32C3_LED_GPIO;
    io.mode = GPIO_MODE_OUTPUT;
    io.pull_up_en = GPIO_PULLUP_DISABLE;
    io.pull_down_en = GPIO_PULLDOWN_DISABLE;
    io.intr_type = GPIO_INTR_DISABLE;
    gpio_config(&io);
    gpio_set_level((gpio_num_t)ESP32C3_LED_GPIO, 0);

    /* USB Serial/JTAG 由 ESP-IDF 初始化；这里等它稳定一下，避免横幅丢字。 */
    vTaskDelay(pdMS_TO_TICKS(100));
}

uint32_t port_sysclk(void)
{
    return (uint32_t)esp_clk_cpu_freq();
}

void port_log(const char *s)
{
    console_write(s, (uint32_t)strlen(s));
}

void port_log_u32(uint32_t v)
{
    char buf[11];
    int i = 0;

    if (v == 0u) {
        console_putc('0');
        return;
    }
    while (v > 0u && i < (int)sizeof(buf)) {
        buf[i++] = (char)('0' + (v % 10u));
        v /= 10u;
    }
    while (i > 0) {
        console_putc(buf[--i]);
    }
}

void port_log_hex(uint32_t v)
{
    static const char digits[] = "0123456789ABCDEF";
    int shift;

    port_log("0x");
    for (shift = 28; shift >= 0; shift -= 4) {
        console_putc(digits[(v >> (uint32_t)shift) & 0xFu]);
    }
}

uint32_t port_uptime_ms(void)
{
    return (uint32_t)(esp_timer_get_time() / 1000);
}

void port_led_set(int on)
{
    gpio_set_level((gpio_num_t)ESP32C3_LED_GPIO, on ? 1 : 0);
}

void port_led_toggle(void)
{
    static int level = 0;

    level = level ? 0 : 1;
    gpio_set_level((gpio_num_t)ESP32C3_LED_GPIO, level);
}

void port_delay_ms(uint32_t ms)
{
    if (ms == 0u) {
        return;
    }
    vTaskDelay(pdMS_TO_TICKS(ms));
}

/* ---------------- 运行时端口（jm_port.h） ---------------- */

void jm_port_write(const char *s, uint32_t n)
{
    console_write(s, n);
}

uint32_t jm_port_millis(void)
{
    return port_uptime_ms();
}

void jm_port_sleep_ms(uint32_t ms)
{
    port_delay_ms(ms);
}

void jm_port_yield(void)
{
    taskYIELD();
}

/* LI074：板描述。板载 LED 是 GPIO8；`定时器计数` 返回微秒。 */
const char *jm_port_board_name(void)
{
    return "ESP32-C3";
}

int32_t jm_port_board_led(void)
{
    return ESP32C3_LED_GPIO;
}

const char *jm_port_board_tick_unit(void)
{
    return "微秒";
}

/* LI075：统一时基。esp_timer 是真微秒，毫秒由它除出来（两者一致、不会漂）。 */
uint32_t jm_port_millis32(void)
{
    return (uint32_t)(esp_timer_get_time() / 1000);
}

uint32_t jm_port_micros32(void)
{
    return (uint32_t)esp_timer_get_time();
}

/* LI069：FreeRTOS 栈写穿钩子（sdkconfig 里开了金丝雀检查）。
 * 这里已经处在调度器上下文，不能调用带阻塞的 FreeRTOS API：
 * 直接写控制台 → 忙等让 USB 把字发出去 → 软复位，横幅会带出复位原因。 */
#if CONFIG_FREERTOS_CHECK_STACKOVERFLOW_CANARY
void vApplicationStackOverflowHook(TaskHandle_t xTask, char *pcTaskName)
{
    (void)xTask;
    port_log("\r\n[致命] 任务栈溢出：");
    port_log(pcTaskName != NULL ? pcTaskName : "?");
    port_log("\r\n");
    esp_rom_delay_us(200000u);
    esp_restart();
}
#endif
