#include "jishim.h"
#include "esp32c3_port.h"
#include "esp32c3_native.h"

/* 由构建脚本从 .jmb 生成（micc --emit-blob） */
extern const unsigned char jm_app_jmb[];
extern const uint32_t jm_app_jmb_len;

void app_main(void)
{
    port_init();

    port_log("\r\n砾（LI）运行时 · ESP32-C3（骨架）\r\n");
    port_log("系统时钟: ");
    port_log_u32(port_sysclk());
    port_log(" Hz\r\n");
    port_log("内嵌程序: ");
    port_log_u32(jm_app_jmb_len);
    port_log(" 字节\r\n");

    if (esp32c3_native_register() != 0) {
        port_log("[原生] 登记失败\r\n");
    } else {
        port_log("[原生] 网络 / 蓝牙 / 系统 / 引脚 / ADC / 定时器 / 总线\r\n");
    }

    port_log("\r\n[砾] 开始执行\r\n");
    if (jm_run(jm_app_jmb, (size_t)jm_app_jmb_len) == 0) {
        port_log("\r\n[砾] 程序正常结束\r\n");
    } else {
        port_log("\r\n[砾] 运行失败: ");
        port_log(jm_last_error());
        port_log("\r\n");
    }

    for (;;) {
        port_delay_ms(1000);
    }
}
