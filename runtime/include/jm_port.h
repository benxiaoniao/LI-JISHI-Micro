#ifndef JM_PORT_H
#define JM_PORT_H

#include <stdint.h>

/* 平台端口：运行时只通过这几个函数与外界打交道。 */

/* 输出一段文本（主机：stdout；STM32：UART）。 */
void jm_port_write(const char *s, uint32_t n);

/* 单调毫秒计数（绿色调度用它算截止时间与最近唤醒点）。 */
uint32_t jm_port_millis(void);

/* 睡眠指定毫秒（主机：Sleep/nanosleep；STM32：jmk_delay）。 */
void jm_port_sleep_ms(uint32_t ms);

/* 让出一次 CPU，给同级/低优先级的其它任务机会（主机：SwitchToThread；
 * STM32：jmk_yield）。绿色任务在没有别的就绪任务时用它。 */
void jm_port_yield(void);

/* LI074：板描述。`导入 板` 的 板名/板载灯/时基单位 直接读这三个值，
 * 教程与示例就不必按板写死引脚号与时间单位。 */
const char *jm_port_board_name(void);
int32_t jm_port_board_led(void);
const char *jm_port_board_tick_unit(void);

/* LI075：统一时基。两个计数在三块板上语义一致（32 位、从开机起算）：
 * 毫秒计数 约 24.8 天回绕；微秒计数 约 71.6 分钟回绕。
 * C3 是真微秒；F103 与主机由毫秒×1000 得来（分辨率 1 ms）。 */
uint32_t jm_port_millis32(void);
uint32_t jm_port_micros32(void);

#endif
