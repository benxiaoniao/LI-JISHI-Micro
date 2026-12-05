set(JM_ROOT "${CMAKE_CURRENT_LIST_DIR}/../../..")

# 内嵌字节码数组由构建脚本生成后用 -DJISHI_BLOB_C=<绝对路径> 传进来。
set(JM_BLOB "${JISHI_BLOB_C}")
if(NOT JM_BLOB)
    set(JM_BLOB "${CMAKE_CURRENT_LIST_DIR}/jm_blob.c")
endif()

idf_component_register(
    SRCS
        "main.c"
        "esp32c3_port.c"
        "esp32c3_native.c"
        "${JM_ROOT}/runtime/src/jm_heap.c"
        "${JM_ROOT}/runtime/src/jm_vm.c"
        "${JM_ROOT}/runtime/src/jm_builtin.c"
        "${JM_ROOT}/runtime/src/jm_loader.c"
        "${JM_ROOT}/runtime/src/jm_error.c"
        "${JM_ROOT}/runtime/src/jm_native.c"
        "${JM_ROOT}/runtime/src/jm_debug.c"
        "${JM_BLOB}"
    INCLUDE_DIRS
        "."
        "${JM_ROOT}/runtime/include"
        "${JM_ROOT}/runtime/src"
    REQUIRES
        esp_timer
        esp_driver_gpio
        esp_driver_usb_serial_jtag
        esp_driver_ledc
        esp_driver_i2c
        esp_driver_spi
        esp_adc
        esp_hw_support
        esp_wifi
        esp_netif
        esp_event
        nvs_flash
        lwip
        mqtt
        esp-tls
        mbedtls
        app_update
        esp_https_ota
        esp_http_client
        bt
)

# 断电回滚取证：-DJM_OTA_NO_CONFIRM=1 时 main 不自动确认新固件，
# 镜像保持 pending-verify，复位后 bootloader 会回到旧槽。
if(JM_OTA_NO_CONFIRM)
    target_compile_definitions(${COMPONENT_LIB} PRIVATE JM_OTA_NO_CONFIRM=1)
endif()

# LI069 可靠性观测：记录并打印 VM 值栈峰值（热路径多一次比较，默认关）。
if(JM_STACK_DIAG)
    target_compile_definitions(${COMPONENT_LIB} PRIVATE JM_STACK_WATERMARK=1)
endif()
# LI069 故障注入（只在取证构建里打开）：
#   JM_FAULT_STACK  起一个小栈任务并写穿它，验证金丝雀检测与重启
#   JM_FAULT_WDT    把主任务挂到看门狗上再不喂狗，验证复位原因
if(JM_FAULT_STACK)
    target_compile_definitions(${COMPONENT_LIB} PRIVATE JM_FAULT_STACK=1)
endif()
if(JM_FAULT_WDT)
    target_compile_definitions(${COMPONENT_LIB} PRIVATE JM_FAULT_WDT=1)
endif()

# ESP-IDF 默认给每个组件加 -fno-jump-tables -fno-tree-switch-conversion。
# 解释器 jm_execute 的 switch 有 100 多个分支，关掉跳转表后会退化成比较树，
# 每条字节码都多付出十几次比较与分支。这里只对本组件（运行时 + 板级端口）
# 改回跳转表；其它组件保持 IDF 默认，体积不受影响。
target_compile_options(${COMPONENT_LIB} PRIVATE -fjump-tables -ftree-switch-conversion -O3)
