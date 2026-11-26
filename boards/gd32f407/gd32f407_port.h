#ifndef GD32F407_PORT_H
#define GD32F407_PORT_H

#include <stdint.h>

/*
 * 砾（LI）GD32F407VET6 板级端口（LI043 骨架）
 * USART0：PA9 = TX，PA10 = RX，115200 8N1（HSI 16 MHz，未启 PLL）
 * 板载 LED：PA0（高电平点亮；具体板卡若不同，在 LI044 调整）
 * 时基：SysTick 1 ms
 *
 * 只提供跑 VM 所需的最小接口；ADC/定时器/PWM/总线等外设在 LI045 移植。
 */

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
