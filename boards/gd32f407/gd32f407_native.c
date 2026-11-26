#include "gd32f407_native.h"

/*
 * LI043 只搭骨架：不登记任何原生表。
 * 依赖 `导入 引脚/ADC/...` 的 .jmb 可以编译、链接、运行，但调用这些原生函数会在运行期报
 * 「未知原生函数」；逐表移植在 LI045。
 */
int gd32f407_native_register(void)
{
    return 0;
}
