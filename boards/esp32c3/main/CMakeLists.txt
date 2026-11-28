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
        bt
)
