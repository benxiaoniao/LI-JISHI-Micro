#ifndef ESP32C3_PORT_H
#define ESP32C3_PORT_H

#include <stdint.h>

/*
 * 砾（LI）ESP32-C3 板级端口
 *
 * 输出：USB Serial/JTAG 控制台（sdkconfig.defaults 里已切到 USB 通道），
 *       也就是插在 USB Type-C 上看到的那个串口。
 * 时基：esp_timer 高精度计数器（微秒）折算成毫秒。
 * 延时/让出：直接交给 FreeRTOS，不引入 JMK 内核（ESP32-C3 是 RISC-V，
 *       JMK 的 PendSV 切换是 Cortex-M3 专用汇编）。
 *
 * 板载 LED 暂定 GPIO8（具体板卡若不同，改 ESP32C3_LED_GPIO 即可）。
 */

#define ESP32C3_LED_GPIO 8

void port_init(void);

uint32_t port_sysclk(void);

void port_log(const char *s);
void port_log_u32(uint32_t v);
void port_log_hex(uint32_t v);

uint32_t port_uptime_ms(void);

void port_led_set(int on);
void port_led_toggle(void);

void port_delay_ms(uint32_t ms);

#endif
