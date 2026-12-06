/*
 * 砾的 Arduino 端口：只实现运行时要的四个钩子（见 jm_port.h）。
 * 串口输出走 Arduino 的 Serial，时间与让出走 core 的 millis/delay/yield，
 * 这样不与 STM32duino 的时钟、串口初始化抢资源。
 */
#include <Arduino.h>

extern "C" {
#include "jm_port.h"
}

void jm_port_write(const char *s, uint32_t n) {
    Serial.write(reinterpret_cast<const uint8_t *>(s), n);
}

uint32_t jm_port_millis(void) {
    return (uint32_t)millis();
}

void jm_port_sleep_ms(uint32_t ms) {
    delay(ms);
}

void jm_port_yield(void) {
    yield();
}

/* LI074：板描述。Arduino 库跑在 STM32F103（Blue Pill）上，板载 LED 是 PC13 = 引脚 45，
 * `定时器计数` 走毫秒；与 boards/f103 的值保持一致。 */
extern "C" const char *jm_port_board_name(void) {
    return "Arduino（STM32F103）";
}

extern "C" int32_t jm_port_board_led(void) {
    return 45;
}

extern "C" const char *jm_port_board_tick_unit(void) {
    return "毫秒";
}

/* LI075：统一时基。Arduino 的 millis()/micros() 直接对应。 */
extern "C" uint32_t jm_port_millis32(void) {
    return (uint32_t)millis();
}

extern "C" uint32_t jm_port_micros32(void) {
    return (uint32_t)micros();
}
