#include "gd32f407_port.h"
#include "jmk.h"

/* GD32F407 寄存器（与 STM32F4 同布局的最小集合；不引 CMSIS）。 */
#define RCU_BASE      0x40023800u
#define RCU_AHB1ENR   (*(volatile uint32_t *)(RCU_BASE + 0x30u))
#define RCU_APB2ENR   (*(volatile uint32_t *)(RCU_BASE + 0x44u))

#define GPIOA_BASE    0x40020000u
#define GPIOA_MODER   (*(volatile uint32_t *)(GPIOA_BASE + 0x00u))
#define GPIOA_ODR     (*(volatile uint32_t *)(GPIOA_BASE + 0x14u))
#define GPIOA_AFR1    (*(volatile uint32_t *)(GPIOA_BASE + 0x24u))
#define GPIOA_BSRR    (*(volatile uint32_t *)(GPIOA_BASE + 0x18u))

#define USART0_BASE   0x40011000u
#define USART0_SR     (*(volatile uint32_t *)(USART0_BASE + 0x00u))
#define USART0_DR     (*(volatile uint32_t *)(USART0_BASE + 0x04u))
#define USART0_BRR    (*(volatile uint32_t *)(USART0_BASE + 0x08u))
#define USART0_CR1    (*(volatile uint32_t *)(USART0_BASE + 0x0Cu))

#define SYS_TICK_CTRL (*(volatile uint32_t *)0xE000E010u)
#define SYS_TICK_LOAD (*(volatile uint32_t *)0xE000E014u)
#define SYS_TICK_VAL  (*(volatile uint32_t *)0xE000E018u)

#define SYS_CLK_HZ 16000000u
#define UART_BAUD  115200u
#define LED_PIN    0u

static volatile uint32_t g_ms = 0;

static void uart_putc(char c)
{
    while ((USART0_SR & (1u << 7)) == 0u) {
        /* 等 TXE */
    }
    USART0_DR = (uint8_t)c;
}

void SysTick_Handler(void)
{
    g_ms++;
    jmk_tick();
}

void HardFault_Handler(void)
{
    port_log("\r\n[故障] HardFault（GD32F407 骨架）\r\n");
    for (;;) {
    }
}

void port_init(void)
{
    /* GPIOA 与 USART0 时钟 */
    RCU_AHB1ENR |= (1u << 0);
    RCU_APB2ENR |= (1u << 4);

    /* PA9/PA10 复用功能 AF7（USART0 TX/RX） */
    GPIOA_MODER = (GPIOA_MODER & ~((3u << 18) | (3u << 20))) | (2u << 18) | (2u << 20);
    GPIOA_AFR1 = (GPIOA_AFR1 & ~((0xFu << 4) | (0xFu << 8))) | (7u << 4) | (7u << 8);

    USART0_BRR = (SYS_CLK_HZ + UART_BAUD / 2u) / UART_BAUD; /* 16 MHz / 115200 = 139 */
    USART0_CR1 = (1u << 13) | (1u << 3) | (1u << 2);         /* UE | TE | RE */

    /* PA0 推挽输出，默认低电平 */
    GPIOA_MODER = (GPIOA_MODER & ~3u) | 1u;
    GPIOA_BSRR = (1u << (LED_PIN + 16u));

    /* SysTick 1 ms */
    SYS_TICK_LOAD = (SYS_CLK_HZ / 1000u) - 1u;
    SYS_TICK_VAL = 0u;
    SYS_TICK_CTRL = 0x7u;
}

uint32_t port_sysclk(void)
{
    return SYS_CLK_HZ;
}

void port_log(const char *s)
{
    while (*s != '\0') {
        uart_putc(*s);
        s++;
    }
}

void port_log_u32(uint32_t v)
{
    char buf[11];
    int i = 0;

    if (v == 0u) {
        uart_putc('0');
        return;
    }
    while (v > 0u && i < (int)sizeof(buf)) {
        buf[i++] = (char)('0' + (v % 10u));
        v /= 10u;
    }
    while (i > 0) {
        uart_putc(buf[--i]);
    }
}

void port_log_hex(uint32_t v)
{
    static const char digits[] = "0123456789ABCDEF";
    int shift;

    port_log("0x");
    for (shift = 28; shift >= 0; shift -= 4) {
        uart_putc(digits[(v >> (uint32_t)shift) & 0xFu]);
    }
}

uint32_t port_uptime_ms(void)
{
    return g_ms;
}

void port_led_set(int on)
{
    if (on) {
        GPIOA_BSRR = (1u << LED_PIN);
    } else {
        GPIOA_BSRR = (1u << (LED_PIN + 16u));
    }
}

void port_led_toggle(void)
{
    if ((GPIOA_ODR & (1u << LED_PIN)) != 0u) {
        port_led_set(0);
    } else {
        port_led_set(1);
    }
}

void port_delay_ms(uint32_t ms)
{
    uint32_t start = g_ms;

    while ((uint32_t)(g_ms - start) < ms) {
    }
}

/* ---------------- 运行时端口（jm_port.h） ---------------- */

void jm_port_write(const char *s, uint32_t n)
{
    uint32_t i;

    for (i = 0u; i < n; i++) {
        uart_putc(s[i]);
    }
}

uint32_t jm_port_millis(void)
{
    return g_ms;
}

void jm_port_sleep_ms(uint32_t ms)
{
    if (ms == 0u) {
        return;
    }
    jmk_delay(ms);
}

void jm_port_yield(void)
{
    jmk_yield();
}
