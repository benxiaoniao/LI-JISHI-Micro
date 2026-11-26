/*
 * 砾（LI）GD32F407VET6 启动文件（Cortex-M4，骨架）
 * 职责：建立向量表、复制 .data、清零 .bss、跳转 main。
 * 外部中断默认进 Default_Handler；SysTick/HardFault 由板级端口提供。
 */

    .syntax unified
    .cpu cortex-m4
    .thumb

    .global g_pfnVectors
    .global Reset_Handler

    .word _sidata
    .word _sdata
    .word _edata
    .word _sbss
    .word _ebss

    .section .isr_vector, "a", %progbits
    .type g_pfnVectors, %object
g_pfnVectors:
    .word _estack                 /* 0x00 初始主栈指针 */
    .word Reset_Handler           /* 0x04 复位 */
    .word Default_Handler         /* 0x08 NMI */
    .word HardFault_Handler       /* 0x0C HardFault（板级端口打印现场） */
    .word Default_Handler         /* 0x10 MemManage */
    .word Default_Handler         /* 0x14 BusFault */
    .word Default_Handler         /* 0x18 UsageFault */
    .word 0                       /* 0x1C 保留 */
    .word 0                       /* 0x20 保留 */
    .word 0                       /* 0x24 保留 */
    .word 0                       /* 0x28 保留 */
    .word SVC_Handler             /* 0x2C SVC（共用 Cortex-M 切换代码） */
    .word Default_Handler         /* 0x30 DebugMon */
    .word 0                       /* 0x34 保留 */
    .word PendSV_Handler          /* 0x38 PendSV */
    .word SysTick_Handler         /* 0x3C SysTick（板级端口 1 ms） */
    /* GD32F407 的外部中断暂未移植，统一落到默认死循环。 */
    .rept 90
    .word Default_Handler
    .endr

    .text
    .thumb_func
    .type Reset_Handler, %function
Reset_Handler:
    ldr r0, =_sidata
    ldr r1, =_sdata
    ldr r2, =_edata
    b 2f
1:
    ldr r3, [r0], #4
    str r3, [r1], #4
2:
    cmp r1, r2
    bcc 1b

    ldr r1, =_sbss
    ldr r2, =_ebss
    movs r3, #0
    b 4f
3:
    str r3, [r1], #4
4:
    cmp r1, r2
    bcc 3b

    bl main
5:
    b 5b
    .size Reset_Handler, .-Reset_Handler

    .thumb_func
    .type Default_Handler, %function
Default_Handler:
    b Default_Handler
    .size Default_Handler, .-Default_Handler

    .end
