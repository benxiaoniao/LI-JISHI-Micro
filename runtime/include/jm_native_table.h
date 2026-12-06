/* 本文件由 `micc --emit-native-header` 从 compiler/src/native_spec.rs 生成，不要手改。 */
/* 原生表 f103_board：5 项 */
#ifndef F103_NATIVE_TABLE_H
#define F103_NATIVE_TABLE_H

#define F103_NATIVE_TABLE_NAME "f103_board"
#define F103_NATIVE_ENTRY_COUNT 5u

/* 在 JmNativeEntry 数组初始化处展开；名字、参数个数、C 函数名都来自同一份规格。 */
#define F103_NATIVE_TABLE_INIT \
    {"引脚写", n_pin_write, 2u, 2u, JM_NATIVE_ISR_SAFE, 0u}, \
    {"引脚读", n_pin_read, 1u, 1u, JM_NATIVE_ISR_SAFE, 0u}, \
    {"引脚翻转", n_pin_toggle, 1u, 1u, JM_NATIVE_ISR_SAFE, 0u}, \
    {"串口写", n_uart_write, 1u, 1u, 0u, 0u}, \
    {"等待毫秒", n_delay, 1u, 1u, 0u, 0u}

#endif /* F103_NATIVE_TABLE_H */

/* 原生表 f103_adc：2 项 */
#ifndef F103_ADC_TABLE_H
#define F103_ADC_TABLE_H

#define F103_ADC_TABLE_NAME "f103_adc"
#define F103_ADC_ENTRY_COUNT 2u

/* 在 JmNativeEntry 数组初始化处展开；名字、参数个数、C 函数名都来自同一份规格。 */
#define F103_ADC_TABLE_INIT \
    {"ADC初始化", n_adc_init, 0u, 0u, 0u, 0u}, \
    {"ADC读", n_adc_read, 1u, 1u, 0u, 0u}

#endif /* F103_ADC_TABLE_H */

/* 原生表 f103_timer：6 项 */
#ifndef F103_TIMER_TABLE_H
#define F103_TIMER_TABLE_H

#define F103_TIMER_TABLE_NAME "f103_timer"
#define F103_TIMER_ENTRY_COUNT 6u

/* 在 JmNativeEntry 数组初始化处展开；名字、参数个数、C 函数名都来自同一份规格。 */
#define F103_TIMER_TABLE_INIT \
    {"定时器初始化", n_timer_init, 0u, 0u, 0u, 0u}, \
    {"定时器延时", n_timer_delay, 1u, 1u, 0u, 0u}, \
    {"定时器计数", n_timer_count, 0u, 0u, JM_NATIVE_ISR_SAFE, 0u}, \
    {"PWM启动", n_pwm_start, 3u, 3u, 0u, 0u}, \
    {"PWM占空比", n_pwm_set_duty, 1u, 1u, JM_NATIVE_ISR_SAFE, 0u}, \
    {"PWM停止", n_pwm_stop, 0u, 0u, 0u, 0u}

#endif /* F103_TIMER_TABLE_H */

/* 原生表 ipc_queue：5 项 */
#ifndef JM_QUEUE_TABLE_H
#define JM_QUEUE_TABLE_H

#define JM_QUEUE_TABLE_NAME "ipc_queue"
#define JM_QUEUE_ENTRY_COUNT 5u

/* 在 JmNativeEntry 数组初始化处展开；名字、参数个数、C 函数名都来自同一份规格。 */
#define JM_QUEUE_TABLE_INIT \
    {"队列创建", n_queue_create, 1u, 1u, 0u, 0u}, \
    {"队列发送", n_queue_send, 2u, 3u, 0u, 0u}, \
    {"队列接收", n_queue_recv, 1u, 2u, 0u, 0u}, \
    {"队列数量", n_queue_count, 1u, 1u, 0u, 0u}, \
    {"队列销毁", n_queue_destroy, 1u, 1u, 0u, 0u}

#endif /* JM_QUEUE_TABLE_H */

/* 原生表 ipc_sem：3 项 */
#ifndef JM_SEM_TABLE_H
#define JM_SEM_TABLE_H

#define JM_SEM_TABLE_NAME "ipc_sem"
#define JM_SEM_ENTRY_COUNT 3u

/* 在 JmNativeEntry 数组初始化处展开；名字、参数个数、C 函数名都来自同一份规格。 */
#define JM_SEM_TABLE_INIT \
    {"信号量创建", n_sem_create, 1u, 2u, 0u, 0u}, \
    {"信号量等待", n_sem_wait, 1u, 2u, 0u, 0u}, \
    {"信号量给出", n_sem_post, 1u, 1u, 0u, 0u}

#endif /* JM_SEM_TABLE_H */

/* 原生表 f103_exti：4 项 */
#ifndef JM_IRQ_TABLE_H
#define JM_IRQ_TABLE_H

#define JM_IRQ_TABLE_NAME "f103_exti"
#define JM_IRQ_ENTRY_COUNT 4u

/* 在 JmNativeEntry 数组初始化处展开；名字、参数个数、C 函数名都来自同一份规格。 */
#define JM_IRQ_TABLE_INIT \
    {"中断绑定", n_irq_bind, 2u, 3u, 0u, 0u}, \
    {"中断触发", n_irq_trigger, 1u, 1u, 0u, 0u}, \
    {"中断计数", n_irq_count, 1u, 1u, 0u, 0u}, \
    {"中断解除", n_irq_unbind, 1u, 1u, 0u, 0u}

#endif /* JM_IRQ_TABLE_H */

/* 原生表 f103_bus：7 项 */
#ifndef F103_BUS_TABLE_H
#define F103_BUS_TABLE_H

#define F103_BUS_TABLE_NAME "f103_bus"
#define F103_BUS_ENTRY_COUNT 7u

/* 在 JmNativeEntry 数组初始化处展开；名字、参数个数、C 函数名都来自同一份规格。 */
#define F103_BUS_TABLE_INIT \
    {"I2C初始化", n_i2c_init, 3u, 3u, 0u, 0u}, \
    {"I2C写", n_i2c_write, 3u, 3u, 0u, 0u}, \
    {"I2C写块", n_i2c_write_block, 3u, 8u, 0u, 0u}, \
    {"I2C探测", n_i2c_probe, 1u, 1u, 0u, 0u}, \
    {"SPI初始化", n_spi_init, 4u, 4u, 0u, 0u}, \
    {"SPI收发", n_spi_transfer, 1u, 1u, 0u, 0u}, \
    {"SPI写块", n_spi_write_block, 1u, 5u, 0u, 0u}

#endif /* F103_BUS_TABLE_H */

/* 原生表 esp32c3_net：9 项 */
#ifndef ESP32C3_NET_TABLE_H
#define ESP32C3_NET_TABLE_H

#define ESP32C3_NET_TABLE_NAME "esp32c3_net"
#define ESP32C3_NET_ENTRY_COUNT 9u

/* 在 JmNativeEntry 数组初始化处展开；名字、参数个数、C 函数名都来自同一份规格。 */
#define ESP32C3_NET_TABLE_INIT \
    {"网络扫描", n_net_scan, 1u, 1u, 0u, 0u}, \
    {"热点名称", n_net_ap_name, 1u, 1u, 0u, 0u}, \
    {"热点信号", n_net_ap_rssi, 1u, 1u, 0u, 0u}, \
    {"网络连接", n_net_connect, 2u, 2u, 0u, 0u}, \
    {"网络状态", n_net_status, 0u, 0u, 0u, 0u}, \
    {"网络地址", n_net_ip, 0u, 0u, 0u, 0u}, \
    {"网络获取", n_net_http_get, 2u, 2u, 0u, 0u}, \
    {"网络请求", n_net_http_request, 4u, 4u, 0u, 0u}, \
    {"网络断开", n_net_disconnect, 0u, 0u, 0u, 0u}

#endif /* ESP32C3_NET_TABLE_H */

/* 原生表 esp32c3_ble：9 项 */
#ifndef ESP32C3_BLE_TABLE_H
#define ESP32C3_BLE_TABLE_H

#define ESP32C3_BLE_TABLE_NAME "esp32c3_ble"
#define ESP32C3_BLE_ENTRY_COUNT 9u

/* 在 JmNativeEntry 数组初始化处展开；名字、参数个数、C 函数名都来自同一份规格。 */
#define ESP32C3_BLE_TABLE_INIT \
    {"蓝牙启动", n_ble_start, 1u, 1u, 0u, 0u}, \
    {"蓝牙已连接", n_ble_connected, 0u, 0u, 0u, 0u}, \
    {"蓝牙写入", n_ble_write, 1u, 1u, 0u, 0u}, \
    {"蓝牙读取", n_ble_read, 0u, 0u, 0u, 0u}, \
    {"蓝牙配对", n_ble_pair, 1u, 1u, 0u, 0u}, \
    {"蓝牙加密", n_ble_encrypted, 0u, 0u, 0u, 0u}, \
    {"蓝牙状态", n_ble_status, 1u, 1u, 0u, 0u}, \
    {"蓝牙状态读", n_ble_status_read, 0u, 0u, 0u, 0u}, \
    {"蓝牙停止", n_ble_stop, 0u, 0u, 0u, 0u}

#endif /* ESP32C3_BLE_TABLE_H */

/* 原生表 esp32c3_sys：6 项 */
#ifndef ESP32C3_SYS_TABLE_H
#define ESP32C3_SYS_TABLE_H

#define ESP32C3_SYS_TABLE_NAME "esp32c3_sys"
#define ESP32C3_SYS_ENTRY_COUNT 6u

/* 在 JmNativeEntry 数组初始化处展开；名字、参数个数、C 函数名都来自同一份规格。 */
#define ESP32C3_SYS_TABLE_INIT \
    {"延时毫秒", n_sys_delay, 1u, 1u, 0u, 0u}, \
    {"休眠毫秒", n_sys_light_sleep, 1u, 1u, 0u, 0u}, \
    {"深睡秒", n_sys_deep_sleep, 1u, 1u, 0u, 0u}, \
    {"深睡唤醒脚", n_sys_wake_pin, 2u, 2u, 0u, 0u}, \
    {"深睡唤醒定时", n_sys_wake_timer, 1u, 1u, 0u, 0u}, \
    {"唤醒原因", n_sys_wake_reason, 0u, 0u, 0u, 0u}

#endif /* ESP32C3_SYS_TABLE_H */

/* 原生表 esp32c3_time：4 项 */
#ifndef ESP32C3_TIME_TABLE_H
#define ESP32C3_TIME_TABLE_H

#define ESP32C3_TIME_TABLE_NAME "esp32c3_time"
#define ESP32C3_TIME_ENTRY_COUNT 4u

/* 在 JmNativeEntry 数组初始化处展开；名字、参数个数、C 函数名都来自同一份规格。 */
#define ESP32C3_TIME_TABLE_INIT \
    {"时间设置", n_time_set, 1u, 2u, 0u, 0u}, \
    {"时间戳", n_time_stamp, 0u, 0u, 0u, 0u}, \
    {"格式化时间", n_time_format, 0u, 2u, 0u, 0u}, \
    {"时区偏移", n_time_zone, 0u, 0u, 0u, 0u}

#endif /* ESP32C3_TIME_TABLE_H */

/* 原生表 esp32c3_fs：6 项 */
#ifndef ESP32C3_FS_TABLE_H
#define ESP32C3_FS_TABLE_H

#define ESP32C3_FS_TABLE_NAME "esp32c3_fs"
#define ESP32C3_FS_ENTRY_COUNT 6u

/* 在 JmNativeEntry 数组初始化处展开；名字、参数个数、C 函数名都来自同一份规格。 */
#define ESP32C3_FS_TABLE_INIT \
    {"文件读", n_fs_read, 1u, 2u, 0u, 0u}, \
    {"文件写", n_fs_write, 2u, 2u, 0u, 0u}, \
    {"文件追加", n_fs_append, 2u, 2u, 0u, 0u}, \
    {"文件存在", n_fs_exists, 1u, 1u, 0u, 0u}, \
    {"文件列表", n_fs_list, 1u, 1u, 0u, 0u}, \
    {"文件删除", n_fs_remove, 1u, 1u, 0u, 0u}

#endif /* ESP32C3_FS_TABLE_H */

/* 原生表 esp32c3_mqtt：6 项 */
#ifndef ESP32C3_MQTT_TABLE_H
#define ESP32C3_MQTT_TABLE_H

#define ESP32C3_MQTT_TABLE_NAME "esp32c3_mqtt"
#define ESP32C3_MQTT_ENTRY_COUNT 6u

/* 在 JmNativeEntry 数组初始化处展开；名字、参数个数、C 函数名都来自同一份规格。 */
#define ESP32C3_MQTT_TABLE_INIT \
    {"消息连接", n_mqtt_connect, 2u, 2u, 0u, 0u}, \
    {"消息状态", n_mqtt_status, 0u, 0u, 0u, 0u}, \
    {"消息订阅", n_mqtt_subscribe, 1u, 1u, 0u, 0u}, \
    {"消息接收", n_mqtt_receive, 1u, 1u, 0u, 0u}, \
    {"消息发布", n_mqtt_publish, 2u, 2u, 0u, 0u}, \
    {"消息断开", n_mqtt_disconnect, 0u, 0u, 0u, 0u}

#endif /* ESP32C3_MQTT_TABLE_H */

/* 原生表 esp32c3_ota：5 项 */
#ifndef ESP32C3_OTA_TABLE_H
#define ESP32C3_OTA_TABLE_H

#define ESP32C3_OTA_TABLE_NAME "esp32c3_ota"
#define ESP32C3_OTA_ENTRY_COUNT 5u

/* 在 JmNativeEntry 数组初始化处展开；名字、参数个数、C 函数名都来自同一份规格。 */
#define ESP32C3_OTA_TABLE_INIT \
    {"升级网址", n_ota_url, 1u, 1u, 0u, 0u}, \
    {"升级确认", n_ota_confirm, 0u, 0u, 0u, 0u}, \
    {"升级回滚", n_ota_rollback, 0u, 0u, 0u, 0u}, \
    {"升级分区", n_ota_slot, 0u, 0u, 0u, 0u}, \
    {"升级重启", n_ota_reboot, 0u, 0u, 0u, 0u}

#endif /* ESP32C3_OTA_TABLE_H */

/* 原生表 board_info：4 项 */
#ifndef BOARD_INFO_TABLE_H
#define BOARD_INFO_TABLE_H

#define BOARD_INFO_TABLE_NAME "board_info"
#define BOARD_INFO_ENTRY_COUNT 4u

/* 在 JmNativeEntry 数组初始化处展开；名字、参数个数、C 函数名都来自同一份规格。 */
#define BOARD_INFO_TABLE_INIT \
    {"板名", n_board_name, 0u, 0u, 0u, 0u}, \
    {"板载灯", n_board_led, 0u, 0u, 0u, 0u}, \
    {"时基单位", n_board_tick_unit, 0u, 0u, 0u, 0u}, \
    {"能力", n_board_has, 1u, 1u, 0u, 0u}

#endif /* BOARD_INFO_TABLE_H */

/* 原生表 clock：2 项 */
#ifndef CLOCK_TABLE_H
#define CLOCK_TABLE_H

#define CLOCK_TABLE_NAME "clock"
#define CLOCK_ENTRY_COUNT 2u

/* 在 JmNativeEntry 数组初始化处展开；名字、参数个数、C 函数名都来自同一份规格。 */
#define CLOCK_TABLE_INIT \
    {"毫秒计数", n_clock_ms, 0u, 0u, 0u, 0u}, \
    {"微秒计数", n_clock_us, 0u, 0u, 0u, 0u}

#endif /* CLOCK_TABLE_H */

/* ---- LI073：能力探测 ----
 * `JM_NATIVE_MODULE_PROBES`：模块名 + 该模块的第一个函数名；
 * 表是整体登记、不会半截，探到一个函数就说明这块板有整张表。 */
#define JM_NATIVE_MODULE_COUNT 16u
#define JM_NATIVE_MODULE_PROBES \
    {"引脚", "引脚写"}, \
    {"ADC", "ADC初始化"}, \
    {"定时器", "定时器初始化"}, \
    {"队列", "队列创建"}, \
    {"信号量", "信号量创建"}, \
    {"外部中断", "中断绑定"}, \
    {"总线", "I2C初始化"}, \
    {"网络", "网络扫描"}, \
    {"蓝牙", "蓝牙启动"}, \
    {"系统", "延时毫秒"}, \
    {"时间", "时间设置"}, \
    {"文件", "文件读"}, \
    {"消息", "消息连接"}, \
    {"升级", "升级网址"}, \
    {"板", "板名"}, \
    {"时基", "毫秒计数"}

/* 规格里的全部原生函数名（按模块分组）与对应的模块下标：
 * 读/调用未定义名字时，用它把「拼错了」和「这块板没登记」分开。 */
#define JM_NATIVE_KNOWN_COUNT 83u
#define JM_NATIVE_KNOWN_NAMES \
    "引脚写", \
    "引脚读", \
    "引脚翻转", \
    "串口写", \
    "等待毫秒", \
    "ADC初始化", \
    "ADC读", \
    "定时器初始化", \
    "定时器延时", \
    "定时器计数", \
    "PWM启动", \
    "PWM占空比", \
    "PWM停止", \
    "队列创建", \
    "队列发送", \
    "队列接收", \
    "队列数量", \
    "队列销毁", \
    "信号量创建", \
    "信号量等待", \
    "信号量给出", \
    "中断绑定", \
    "中断触发", \
    "中断计数", \
    "中断解除", \
    "I2C初始化", \
    "I2C写", \
    "I2C写块", \
    "I2C探测", \
    "SPI初始化", \
    "SPI收发", \
    "SPI写块", \
    "网络扫描", \
    "热点名称", \
    "热点信号", \
    "网络连接", \
    "网络状态", \
    "网络地址", \
    "网络获取", \
    "网络请求", \
    "网络断开", \
    "蓝牙启动", \
    "蓝牙已连接", \
    "蓝牙写入", \
    "蓝牙读取", \
    "蓝牙配对", \
    "蓝牙加密", \
    "蓝牙状态", \
    "蓝牙状态读", \
    "蓝牙停止", \
    "延时毫秒", \
    "休眠毫秒", \
    "深睡秒", \
    "深睡唤醒脚", \
    "深睡唤醒定时", \
    "唤醒原因", \
    "时间设置", \
    "时间戳", \
    "格式化时间", \
    "时区偏移", \
    "文件读", \
    "文件写", \
    "文件追加", \
    "文件存在", \
    "文件列表", \
    "文件删除", \
    "消息连接", \
    "消息状态", \
    "消息订阅", \
    "消息接收", \
    "消息发布", \
    "消息断开", \
    "升级网址", \
    "升级确认", \
    "升级回滚", \
    "升级分区", \
    "升级重启", \
    "板名", \
    "板载灯", \
    "时基单位", \
    "能力", \
    "毫秒计数", \
    "微秒计数"

#define JM_NATIVE_KNOWN_MODULE_IDX \
    0, \
    0, \
    0, \
    0, \
    0, \
    1, \
    1, \
    2, \
    2, \
    2, \
    2, \
    2, \
    2, \
    3, \
    3, \
    3, \
    3, \
    3, \
    4, \
    4, \
    4, \
    5, \
    5, \
    5, \
    5, \
    6, \
    6, \
    6, \
    6, \
    6, \
    6, \
    6, \
    7, \
    7, \
    7, \
    7, \
    7, \
    7, \
    7, \
    7, \
    7, \
    8, \
    8, \
    8, \
    8, \
    8, \
    8, \
    8, \
    8, \
    8, \
    9, \
    9, \
    9, \
    9, \
    9, \
    9, \
    10, \
    10, \
    10, \
    10, \
    11, \
    11, \
    11, \
    11, \
    11, \
    11, \
    12, \
    12, \
    12, \
    12, \
    12, \
    12, \
    13, \
    13, \
    13, \
    13, \
    13, \
    14, \
    14, \
    14, \
    14, \
    15, \
    15
