#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <dirent.h>
#include <sys/stat.h>
#ifdef _WIN32
#include <direct.h>
#endif
#include "jm_native.h"
#include "jm_native_table.h"
#include "jm_port.h"
#include "jm_timefmt.h"

/*
 * 主机端「队列」「信号量」原生表：与板级同一份 ABI（jm_native_table.h 由 native_spec.rs 生成）。
 * 语言层的「任务」不再是原生表：创建/让出/延时/等待都在 VM 绿色调度器里完成，
 * 所以这里没有任务表，也不要主机自己的 yield/sleep 实现（统一走 jm_port_*）。
 */

/* 有 JmState 时走 VM 错误通道；ISR 上下文（st == NULL）直接返回正数错误码。 */
static int n_fail(JmStateRef st, int code, const char *detail) {
    if (!st) {
        return code;
    }
    return jm_native_fail(st, code, detail);
}

/* ---- 主机端「队列」「信号量」：与板级同句柄编号、同可见语义 ----
 * 主机只有一个执行流，没有别的任务能在这期间发送/给出，所以“等不到”时
 * 睡满超时再返回 假 / 空；超时为 0 则立即返回。同一份 .jsh 的输出因此与
 * 板上逐字一致（板上若真有对端任务，也只是更快拿到数据）。
 */
#define HOST_IPC_SLOTS       3u
#define HOST_QUEUE_DEPTH     8u

typedef struct {
    int32_t buf[HOST_QUEUE_DEPTH];
    uint32_t cap;
    uint32_t head;
    uint32_t tail;
    uint32_t count;
    uint8_t used;
} HostQueue;

typedef struct {
    int32_t count;
    int32_t max;
    uint8_t used;
} HostSem;

static HostQueue g_host_queue[HOST_IPC_SLOTS];
static HostSem g_host_sem[HOST_IPC_SLOTS];

static HostQueue *host_queue_of(int32_t handle) {
    if (handle < 1 || handle > (int32_t)HOST_IPC_SLOTS) {
        return 0;
    }
    if (!g_host_queue[handle - 1].used) {
        return 0;
    }
    return &g_host_queue[handle - 1];
}

static HostSem *host_sem_of(int32_t handle) {
    if (handle < 1 || handle > (int32_t)HOST_IPC_SLOTS) {
        return 0;
    }
    if (!g_host_sem[handle - 1].used) {
        return 0;
    }
    return &g_host_sem[handle - 1];
}

static int arg_timeout(JmStateRef st, const JmValue *args, uint8_t nargs,
                            uint8_t index, uint32_t *out) {
    int32_t ms = 0;
    *out = 0u;
    if (nargs <= index) {
        return 0;
    }
    if (jm_value_to_int(args[index], &ms) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "超时参数必须是整数");
    }
    if (ms < 0 || ms > 60000) {
        return jm_native_fail(st, JM_NE_PARAM, "超时范围 0–60000 毫秒");
    }
    *out = (uint32_t)ms;
    return 0;
}

static int n_queue_create(JmStateRef st, const JmValue *args, uint8_t nargs,
                               JmValue *out) {
    int32_t cap = 0;
    uint8_t i;
    if (nargs != 1) {
        return jm_native_fail(st, JM_NE_PARAM, "队列创建需要一个参数：槽数");
    }
    if (jm_value_to_int(args[0], &cap) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "队列创建：槽数必须是整数");
    }
    if (cap < 1 || cap > (int32_t)HOST_QUEUE_DEPTH) {
        return jm_native_fail(st, JM_NE_PARAM, "槽数范围 1–8");
    }
    for (i = 0; i < HOST_IPC_SLOTS; i++) {
        if (g_host_queue[i].used) {
            continue;
        }
        g_host_queue[i].cap = (uint32_t)cap;
        g_host_queue[i].head = 0u;
        g_host_queue[i].tail = 0u;
        g_host_queue[i].count = 0u;
        g_host_queue[i].used = 1u;
        *out = jm_value_int((int32_t)i + 1);
        return JM_NATIVE_OK;
    }
    return jm_native_fail(st, JM_NE_NOMEM, "队列对象已用完（最多 3 个）");
}

static int n_queue_send(JmStateRef st, const JmValue *args, uint8_t nargs,
                             JmValue *out) {
    int32_t handle = 0;
    int32_t value = 0;
    uint32_t timeout = 0u;
    HostQueue *q;
    if (nargs < 2 || jm_value_to_int(args[0], &handle) != 0 ||
        jm_value_to_int(args[1], &value) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "队列发送：句柄与值必须是整数");
    }
    if (arg_timeout(st, args, nargs, 2, &timeout) != 0) {
        return -1;
    }
    q = host_queue_of(handle);
    if (!q) {
        return jm_native_fail(st, JM_NE_PARAM, "队列句柄无效");
    }
    if (q->count < q->cap) {
        q->buf[q->tail] = value;
        q->tail = (q->tail + 1u) % q->cap;
        q->count++;
        *out = jm_value_bool(1);
        return JM_NATIVE_OK;
    }
    if (timeout > 0u) {
        jm_port_sleep_ms(timeout);
    }
    *out = jm_value_bool(0);
    return JM_NATIVE_OK;
}

static int n_queue_recv(JmStateRef st, const JmValue *args, uint8_t nargs,
                             JmValue *out) {
    int32_t handle = 0;
    uint32_t timeout = 0u;
    HostQueue *q;
    if (nargs < 1 || jm_value_to_int(args[0], &handle) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "队列接收：句柄必须是整数");
    }
    if (arg_timeout(st, args, nargs, 1, &timeout) != 0) {
        return -1;
    }
    q = host_queue_of(handle);
    if (!q) {
        return jm_native_fail(st, JM_NE_PARAM, "队列句柄无效");
    }
    if (q->count > 0u) {
        *out = jm_value_int(q->buf[q->head]);
        q->head = (q->head + 1u) % q->cap;
        q->count--;
        return JM_NATIVE_OK;
    }
    if (timeout > 0u) {
        jm_port_sleep_ms(timeout);
    }
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

static int n_queue_count(JmStateRef st, const JmValue *args, uint8_t nargs,
                              JmValue *out) {
    int32_t handle = 0;
    HostQueue *q;
    if (nargs != 1 || jm_value_to_int(args[0], &handle) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "队列数量需要一个参数：句柄");
    }
    q = host_queue_of(handle);
    if (!q) {
        return jm_native_fail(st, JM_NE_PARAM, "队列句柄无效");
    }
    *out = jm_value_int((int32_t)q->count);
    return JM_NATIVE_OK;
}

static int n_queue_destroy(JmStateRef st, const JmValue *args, uint8_t nargs,
                                JmValue *out) {
    int32_t handle = 0;
    HostQueue *q;
    (void)st;
    if (nargs != 1 || jm_value_to_int(args[0], &handle) != 0) {
        *out = jm_value_bool(0);
        return JM_NATIVE_OK;
    }
    q = host_queue_of(handle);
    if (!q) {
        *out = jm_value_bool(0);
        return JM_NATIVE_OK;
    }
    q->cap = 0u;
    q->head = 0u;
    q->tail = 0u;
    q->count = 0u;
    q->used = 0u;
    *out = jm_value_bool(1);
    return JM_NATIVE_OK;
}

static int n_sem_create(JmStateRef st, const JmValue *args, uint8_t nargs,
                             JmValue *out) {
    int32_t initial = 0;
    int32_t max = 1;
    uint8_t i;
    if (nargs < 1 || jm_value_to_int(args[0], &initial) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "信号量创建：初值必须是整数");
    }
    if (nargs > 1 && jm_value_to_int(args[1], &max) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "信号量创建：上限必须是整数");
    }
    if (initial < 0 || initial > 255 || max < 1 || max > 255) {
        return jm_native_fail(st, JM_NE_PARAM, "初值 0–255，上限 1–255");
    }
    if (initial > max) {
        return jm_native_fail(st, JM_NE_PARAM, "初值不能大于上限");
    }
    for (i = 0; i < HOST_IPC_SLOTS; i++) {
        if (g_host_sem[i].used) {
            continue;
        }
        g_host_sem[i].count = initial;
        g_host_sem[i].max = max;
        g_host_sem[i].used = 1u;
        *out = jm_value_int((int32_t)i + 1);
        return JM_NATIVE_OK;
    }
    return jm_native_fail(st, JM_NE_NOMEM, "信号量对象已用完（最多 3 个）");
}

static int n_sem_wait(JmStateRef st, const JmValue *args, uint8_t nargs,
                           JmValue *out) {
    int32_t handle = 0;
    uint32_t timeout = 0u;
    HostSem *s;
    if (nargs < 1 || jm_value_to_int(args[0], &handle) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "信号量等待：句柄必须是整数");
    }
    if (arg_timeout(st, args, nargs, 1, &timeout) != 0) {
        return -1;
    }
    s = host_sem_of(handle);
    if (!s) {
        return jm_native_fail(st, JM_NE_PARAM, "信号量句柄无效");
    }
    if (s->count > 0) {
        s->count--;
        *out = jm_value_bool(1);
        return JM_NATIVE_OK;
    }
    if (timeout > 0u) {
        jm_port_sleep_ms(timeout);
    }
    *out = jm_value_bool(0);
    return JM_NATIVE_OK;
}

static int n_sem_post(JmStateRef st, const JmValue *args, uint8_t nargs,
                           JmValue *out) {
    int32_t handle = 0;
    HostSem *s;
    if (nargs != 1 || jm_value_to_int(args[0], &handle) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "信号量给出需要一个参数：句柄");
    }
    s = host_sem_of(handle);
    if (!s) {
        return jm_native_fail(st, JM_NE_PARAM, "信号量句柄无效");
    }
    if (s->count < s->max) {
        s->count++;
        *out = jm_value_bool(1);
        return JM_NATIVE_OK;
    }
    *out = jm_value_bool(0);
    return JM_NATIVE_OK;
}

static const JmNativeEntry HOST_QUEUE_TABLE[] = {
    JM_QUEUE_TABLE_INIT
};

/* ---- 主机端「中断」：与板级同名同语义 ----
 * PC 上没有 EXTI，中断触发() 直接模拟“中断把引脚号投进队列”这一步；
 * 板上的真实路径是 EXTI_IRQHandler → jmk_queue_send_from_isr → 同一队列。
 * 两边可见结果一致：投递顺序、计数、解除后不再触发。
 */
/* 编码引脚 0–15 = PA，16–31 = PB，32–47 = PC；与板上 EXTI 线号 = 引脚 % 16 一致 */
#define HOST_IRQ_LINES 48u

static HostQueue *g_host_irq_queue[HOST_IRQ_LINES];
static int32_t g_host_irq_count[HOST_IRQ_LINES];

static int n_irq_bind(JmStateRef st, const JmValue *args, uint8_t nargs,
                      JmValue *out) {
    int32_t pin = 0;
    int32_t handle = 0;
    int32_t edge = 0;
    HostQueue *q;
    if (nargs < 2) {
        return jm_native_fail(st, JM_NE_PARAM, "中断绑定需要：引脚, 队列句柄[, 边沿]");
    }
    if (jm_value_to_int(args[0], &pin) != 0 || jm_value_to_int(args[1], &handle) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "中断绑定：引脚与队列句柄必须是整数");
    }
    if (nargs > 2 && jm_value_to_int(args[2], &edge) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "中断绑定：边沿必须是整数");
    }
    if (pin < 0 || pin >= (int32_t)HOST_IRQ_LINES) {
        return jm_native_fail(st, JM_NE_PARAM, "引脚范围 0–47（0–15=PA，16–31=PB，32–47=PC）");
    }
    if (edge < 0 || edge > 2) {
        return jm_native_fail(st, JM_NE_PARAM, "边沿：0=上升 1=下降 2=双沿");
    }
    q = host_queue_of(handle);
    if (!q) {
        return jm_native_fail(st, JM_NE_PARAM, "队列句柄无效");
    }
    g_host_irq_queue[pin] = q;
    g_host_irq_count[pin] = 0;
    {
        /* 同一条 EXTI 线只能选一个端口，与板上 AFIO 换线语义一致 */
        uint32_t line = (uint32_t)pin % 16u;
        uint32_t i;
        for (i = line; i < HOST_IRQ_LINES; i += 16u) {
            if (i != (uint32_t)pin) {
                g_host_irq_queue[i] = 0;
            }
        }
    }
    *out = jm_value_bool(1);
    return JM_NATIVE_OK;
}

static int n_irq_trigger(JmStateRef st, const JmValue *args, uint8_t nargs,
                         JmValue *out) {
    int32_t pin = 0;
    HostQueue *q;
    if (nargs != 1) {
        return jm_native_fail(st, JM_NE_PARAM, "中断触发需要一个参数：引脚");
    }
    if (jm_value_to_int(args[0], &pin) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "中断触发：引脚必须是整数");
    }
    if (pin < 0 || pin >= (int32_t)HOST_IRQ_LINES) {
        return jm_native_fail(st, JM_NE_PARAM, "引脚范围 0–47（0–15=PA，16–31=PB，32–47=PC）");
    }
    q = g_host_irq_queue[pin];
    if (!q) {
        *out = jm_value_bool(0);
        return JM_NATIVE_OK;
    }
    g_host_irq_count[pin]++;
    if (q->count < q->cap) {
        q->buf[q->tail] = pin;
        q->tail = (q->tail + 1u) % q->cap;
        q->count++;
    }
    *out = jm_value_bool(1);
    return JM_NATIVE_OK;
}

static int n_irq_count(JmStateRef st, const JmValue *args, uint8_t nargs,
                       JmValue *out) {
    int32_t pin = 0;
    if (nargs != 1) {
        return jm_native_fail(st, JM_NE_PARAM, "中断计数需要一个参数：引脚");
    }
    if (jm_value_to_int(args[0], &pin) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "中断计数：引脚必须是整数");
    }
    if (pin < 0 || pin >= (int32_t)HOST_IRQ_LINES) {
        return jm_native_fail(st, JM_NE_PARAM, "引脚范围 0–47（0–15=PA，16–31=PB，32–47=PC）");
    }
    *out = jm_value_int(g_host_irq_count[pin]);
    return JM_NATIVE_OK;
}

static int n_irq_unbind(JmStateRef st, const JmValue *args, uint8_t nargs,
                        JmValue *out) {
    int32_t pin = 0;
    if (nargs != 1) {
        return jm_native_fail(st, JM_NE_PARAM, "中断解除需要一个参数：引脚");
    }
    if (jm_value_to_int(args[0], &pin) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "中断解除：引脚必须是整数");
    }
    if (pin < 0 || pin >= (int32_t)HOST_IRQ_LINES) {
        return jm_native_fail(st, JM_NE_PARAM, "引脚范围 0–47（0–15=PA，16–31=PB，32–47=PC）");
    }
    g_host_irq_queue[pin] = 0;
    *out = jm_value_bool(1);
    return JM_NATIVE_OK;
}

static const JmNativeEntry HOST_SEM_TABLE[] = {
    JM_SEM_TABLE_INIT
};

static const JmNativeEntry HOST_IRQ_TABLE[] = {
    JM_IRQ_TABLE_INIT
};

/* ---- 主机端 ADC / 定时器替身 ----
 * PC 上没有 ADC 和 TIM2，但同一份 .jsh 要在主机上回归。这里给的是**确定性替身**：
 * ADC读(0) 按固定锯齿波返回，定时器计数 用 jm_port_millis 换算成 16 位毫秒。
 * 板级 f103_native.c 里的同名函数才是真的寄存器驱动；两边名字与参数个数一致。
 */
#define HOST_ADC_STEPS 8u
static const int32_t g_host_adc_wave[HOST_ADC_STEPS] = {
    0, 1024, 2048, 3072, 4095, 3072, 2048, 1024
};
static uint32_t g_host_adc_pos;
static uint32_t g_host_timer_base;

static int n_adc_init(JmStateRef st, const JmValue *args, uint8_t nargs,
                      JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    g_host_adc_pos = 0u;
    *out = jm_value_bool(1);
    return JM_NATIVE_OK;
}

static int n_adc_read(JmStateRef st, const JmValue *args, uint8_t nargs,
                      JmValue *out) {
    int32_t channel = 0;
    (void)nargs;
    if (jm_value_to_int(args[0], &channel) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "ADC读：通道必须是整数");
    }
    if (channel < 0 || channel > 7) {
        return jm_native_fail(st, JM_NE_PARAM, "通道范围 0–7");
    }
    *out = jm_value_int(g_host_adc_wave[g_host_adc_pos % HOST_ADC_STEPS]);
    g_host_adc_pos++;
    return JM_NATIVE_OK;
}

static int n_timer_init(JmStateRef st, const JmValue *args, uint8_t nargs,
                        JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    g_host_timer_base = jm_port_millis();
    *out = jm_value_bool(1);
    return JM_NATIVE_OK;
}

static int n_timer_delay(JmStateRef st, const JmValue *args, uint8_t nargs,
                         JmValue *out) {
    int32_t ms = 0;
    (void)nargs;
    if (jm_value_to_int(args[0], &ms) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "定时器延时：毫秒必须是整数");
    }
    if (ms < 0 || ms > 60000) {
        return jm_native_fail(st, JM_NE_PARAM, "延时范围 0–60000 毫秒");
    }
    jm_port_sleep_ms((uint32_t)ms);
    *out = jm_value_bool(1);
    return JM_NATIVE_OK;
}

static int n_timer_count(JmStateRef st, const JmValue *args, uint8_t nargs,
                         JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    *out = jm_value_int((int32_t)(uint16_t)(jm_port_millis() - g_host_timer_base));
    return JM_NATIVE_OK;
}

/* ---- 主机端 PWM 替身 ----
 * PC 上没有 TIM4 与引脚输出，这里只保存状态并做与板级相同的参数校验；
 * 参数越界、未启动就改占空比/停止，都在主机上以同一套错误码暴露。
 */
static uint8_t g_host_pwm_on = 0u;

static int n_pwm_start(JmStateRef st, const JmValue *args, uint8_t nargs,
                       JmValue *out) {
    int32_t pin = 0;
    int32_t freq = 0;
    int32_t duty = 0;
    if (nargs != 3) {
        return jm_native_fail(st, JM_NE_PARAM,
                              "PWM启动需要三个参数：引脚, 频率赫兹, 占空比千分比");
    }
    if (jm_value_to_int(args[0], &pin) != 0 ||
        jm_value_to_int(args[1], &freq) != 0 ||
        jm_value_to_int(args[2], &duty) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "PWM启动：参数必须是整数");
    }
    if (pin < 22 || pin > 25) {
        return jm_native_fail(st, JM_NE_PARAM, "PWM 引脚只能是 22–25（PB6–PB9）");
    }
    if (freq < 1 || freq > 10000) {
        return jm_native_fail(st, JM_NE_PARAM, "PWM 频率范围 1–10000 Hz");
    }
    if (duty < 0 || duty > 1000) {
        return jm_native_fail(st, JM_NE_PARAM, "PWM 占空比范围 0–1000（千分比）");
    }
    g_host_pwm_on = 1u;
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

static int n_pwm_set_duty(JmStateRef st, const JmValue *args, uint8_t nargs,
                          JmValue *out) {
    int32_t duty = 0;
    if (nargs != 1 || jm_value_to_int(args[0], &duty) != 0) {
        return n_fail(st, JM_NE_TYPE, "PWM占空比需要一个整数参数：千分比");
    }
    if (duty < 0 || duty > 1000) {
        return n_fail(st, JM_NE_PARAM, "PWM 占空比范围 0–1000（千分比）");
    }
    if (g_host_pwm_on == 0u) {
        return n_fail(st, JM_NE_STATE, "PWM 未启动，先调用 PWM启动()");
    }
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

static int n_pwm_stop(JmStateRef st, const JmValue *args, uint8_t nargs,
                      JmValue *out) {
    (void)args;
    if (nargs != 0) {
        return jm_native_fail(st, JM_NE_PARAM, "PWM停止不接受参数");
    }
    if (g_host_pwm_on == 0u) {
        return jm_native_fail(st, JM_NE_STATE, "PWM 未启动，先调用 PWM启动()");
    }
    g_host_pwm_on = 0u;
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

static const JmNativeEntry HOST_ADC_TABLE[] = {
    F103_ADC_TABLE_INIT
};

static const JmNativeEntry HOST_TIMER_TABLE[] = {
    F103_TIMER_TABLE_INIT
};

/* ---- 主机端 I2C 替身 ----
 * PC 上没有 I2C 总线，这里只做两件事：
 *   1) 与板级完全相同的参数校验与错误码；
 *   2) 把「发出去的字节」打到 stdout，供逐条核对 SSD1306 初始化命令序列。
 * 为了让扫描与初始化示例在主机上跑通，模拟 0x3C 有应答（SSD1306 常见地址）。
 */
static uint8_t g_host_i2c_ready = 0u;
static uint8_t g_host_i2c_hw = 0u;

static int n_i2c_init(JmStateRef st, const JmValue *args, uint8_t nargs,
                      JmValue *out) {
    int32_t scl = 0;
    int32_t sda = 0;
    int32_t khz = 0;

    if (nargs != 3) {
        return jm_native_fail(st, JM_NE_PARAM,
                              "I2C初始化需要三个参数：SCL引脚, SDA引脚, 速率千赫兹");
    }
    if (jm_value_to_int(args[0], &scl) != 0 ||
        jm_value_to_int(args[1], &sda) != 0 ||
        jm_value_to_int(args[2], &khz) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "I2C初始化：参数必须是整数");
    }
    if (scl < 0 || scl > 47 || sda < 0 || sda > 47) {
        return jm_native_fail(st, JM_NE_PARAM,
                              "引脚编码 0–47（0–15=PA0–PA15，16–31=PB0–PB15，32–47=PC0–PC15）");
    }
    if (scl == sda) {
        return jm_native_fail(st, JM_NE_PARAM, "SCL 与 SDA 不能是同一个引脚");
    }
    if (khz < 10 || khz > 400) {
        return jm_native_fail(st, JM_NE_PARAM, "I2C 速率范围 10–400 kHz");
    }

    g_host_i2c_hw = (scl == 26 && sda == 27) ? 1u : 0u;
    g_host_i2c_ready = 1u;
    printf("[I2C] 初始化：%s，SCL=%d SDA=%d，%d kHz\n",
           g_host_i2c_hw ? "硬件 I2C2" : "软件位翻转", scl, sda, khz);
    *out = jm_value_bool(g_host_i2c_hw);
    return JM_NATIVE_OK;
}

static int host_i2c_check_addr(JmStateRef st, int32_t addr) {
    if (addr < 0 || addr > 127) {
        return jm_native_fail(st, JM_NE_PARAM, "I2C 设备地址范围 0–127");
    }
    if (g_host_i2c_ready == 0u) {
        return jm_native_fail(st, JM_NE_STATE, "I2C 未初始化，先调用 I2C初始化()");
    }
    if (addr != 0x3C) {
        char msg[96];
        snprintf(msg, sizeof(msg), "I2C 设备 0x%02X 未应答（主机端口只模拟 0x3C）",
                 (unsigned)addr);
        return jm_native_fail(st, JM_NE_HW, msg);
    }
    return 0;
}

static void host_i2c_trace(int32_t addr, uint32_t ctrl, const uint32_t *data,
                           uint8_t count) {
    uint8_t i;
    if (ctrl != 0x00u) {
        return;   /* 0x40 是显存数据，逐字节打印会把输出冲爆 */
    }
    printf("[I2C] 0x%02X 命令：", (unsigned)addr);
    for (i = 0u; i < count; i++) {
        printf(" 0x%02X", (unsigned)data[i]);
    }
    printf("\n");
}

static int n_i2c_write(JmStateRef st, const JmValue *args, uint8_t nargs,
                       JmValue *out) {
    int32_t addr = 0;
    int32_t ctrl = 0;
    int32_t data = 0;
    uint32_t byte;

    if (nargs != 3) {
        return jm_native_fail(st, JM_NE_PARAM,
                              "I2C写需要三个参数：设备地址, 控制字节, 数据字节");
    }
    if (jm_value_to_int(args[0], &addr) != 0 ||
        jm_value_to_int(args[1], &ctrl) != 0 ||
        jm_value_to_int(args[2], &data) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "I2C写：参数必须是整数");
    }
    if (ctrl < 0 || ctrl > 255 || data < 0 || data > 255) {
        return jm_native_fail(st, JM_NE_PARAM, "I2C 控制字节/数据字节范围 0–255");
    }
    if (host_i2c_check_addr(st, addr) != 0) {
        return -1;
    }
    byte = (uint32_t)data;
    host_i2c_trace(addr, (uint32_t)ctrl, &byte, 1u);
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

static int n_i2c_write_block(JmStateRef st, const JmValue *args, uint8_t nargs,
                             JmValue *out) {
    int32_t addr = 0;
    int32_t ctrl = 0;
    uint32_t data[6];
    uint8_t count = 0u;
    uint8_t i;

    if (nargs < 3 || nargs > 8) {
        return jm_native_fail(st, JM_NE_PARAM,
                              "I2C写块需要 3–8 个参数：设备地址, 控制字节, 数据1[, 数据2 … 数据6]");
    }
    if (jm_value_to_int(args[0], &addr) != 0 ||
        jm_value_to_int(args[1], &ctrl) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "I2C写块：地址与控制字节必须是整数");
    }
    if (ctrl < 0 || ctrl > 255) {
        return jm_native_fail(st, JM_NE_PARAM, "I2C 控制字节范围 0–255");
    }
    for (i = 2u; i < nargs; i++) {
        int32_t v = 0;
        if (jm_value_to_int(args[i], &v) != 0) {
            return jm_native_fail(st, JM_NE_TYPE, "I2C 数据字节必须是整数");
        }
        if (v < 0 || v > 255) {
            return jm_native_fail(st, JM_NE_PARAM, "I2C 数据字节范围 0–255");
        }
        data[count] = (uint32_t)v;
        count++;
    }
    if (host_i2c_check_addr(st, addr) != 0) {
        return -1;
    }
    host_i2c_trace(addr, (uint32_t)ctrl, data, count);
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

static int n_i2c_probe(JmStateRef st, const JmValue *args, uint8_t nargs,
                       JmValue *out) {
    int32_t addr = 0;

    if (nargs != 1 || jm_value_to_int(args[0], &addr) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "I2C探测需要一个整数参数：设备地址");
    }
    if (addr < 0 || addr > 127) {
        return jm_native_fail(st, JM_NE_PARAM, "I2C 设备地址范围 0–127");
    }
    if (g_host_i2c_ready == 0u) {
        return jm_native_fail(st, JM_NE_STATE, "I2C 未初始化，先调用 I2C初始化()");
    }
    *out = jm_value_bool(addr == 0x3C);   /* 主机只模拟 SSD1306 的常见地址 */
    return JM_NATIVE_OK;
}

/* ---- 主机端 SPI 替身 ----
 * PC 上没有 SPI 总线，这里做两件事：
 *   1) 与板级完全相同的参数校验与错误码；
 *   2) SPI收发 做回环（返回发出的字节），SPI写块 打印字节轨迹，便于核对命令段。
 */
static uint8_t g_host_spi_ready = 0u;
static uint8_t g_host_spi_hw = 0u;

static int n_spi_init(JmStateRef st, const JmValue *args, uint8_t nargs,
                      JmValue *out) {
    int32_t sck = 0;
    int32_t miso = 0;
    int32_t mosi = 0;
    int32_t div = 0;

    if (nargs != 4) {
        return jm_native_fail(
            st, JM_NE_PARAM,
            "SPI初始化需要四个参数：SCK引脚, MISO引脚, MOSI引脚, 分频");
    }
    if (jm_value_to_int(args[0], &sck) != 0 ||
        jm_value_to_int(args[1], &miso) != 0 ||
        jm_value_to_int(args[2], &mosi) != 0 ||
        jm_value_to_int(args[3], &div) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "SPI初始化：参数必须是整数");
    }
    if (sck < 0 || sck > 47 || miso < 0 || miso > 47 || mosi < 0 || mosi > 47) {
        return jm_native_fail(st, JM_NE_PARAM,
                              "引脚编码 0–47（0–15=PA0–PA15，16–31=PB0–PB15，32–47=PC0–PC15）");
    }
    if (sck == miso || sck == mosi || miso == mosi) {
        return jm_native_fail(st, JM_NE_PARAM,
                              "SCK / MISO / MOSI 三个引脚不能重复");
    }
    if (div != 2 && div != 4 && div != 8 && div != 16 && div != 32 &&
        div != 64 && div != 128 && div != 256) {
        return jm_native_fail(st, JM_NE_PARAM,
                              "SPI 分频只能是 2/4/8/16/32/64/128/256");
    }

    g_host_spi_hw = (sck == 5 && miso == 6 && mosi == 7) ? 1u : 0u;
    g_host_spi_ready = 1u;
    printf("[SPI] 初始化：%s，SCK=%d MISO=%d MOSI=%d，分频 %d\n",
           g_host_spi_hw ? "硬件 SPI1" : "软件位翻转",
           sck, miso, mosi, div);
    *out = jm_value_bool(g_host_spi_hw);
    return JM_NATIVE_OK;
}

static int n_spi_transfer(JmStateRef st, const JmValue *args, uint8_t nargs,
                          JmValue *out) {
    int32_t byte = 0;

    if (nargs != 1 || jm_value_to_int(args[0], &byte) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "SPI收发需要一个整数参数：数据字节");
    }
    if (byte < 0 || byte > 255) {
        return jm_native_fail(st, JM_NE_PARAM, "SPI 数据字节范围 0–255");
    }
    if (g_host_spi_ready == 0u) {
        return jm_native_fail(st, JM_NE_STATE, "SPI 未初始化，先调用 SPI初始化()");
    }
    *out = jm_value_int(byte);          /* 回环：收到的就是发出的 */
    return JM_NATIVE_OK;
}

static int n_spi_write_block(JmStateRef st, const JmValue *args, uint8_t nargs,
                             JmValue *out) {
    uint8_t i;

    if (nargs < 1 || nargs > 5) {
        return jm_native_fail(
            st, JM_NE_PARAM,
            "SPI写块需要 1–5 个参数：数据1[, 数据2 … 数据5]");
    }
    for (i = 0u; i < nargs; i++) {
        int32_t v = 0;
        if (jm_value_to_int(args[i], &v) != 0) {
            return jm_native_fail(st, JM_NE_TYPE, "SPI 数据字节必须是整数");
        }
        if (v < 0 || v > 255) {
            return jm_native_fail(st, JM_NE_PARAM, "SPI 数据字节范围 0–255");
        }
    }
    if (g_host_spi_ready == 0u) {
        return jm_native_fail(st, JM_NE_STATE, "SPI 未初始化，先调用 SPI初始化()");
    }
    printf("[SPI] 写 %d 字节：", (int)nargs);
    for (i = 0u; i < nargs; i++) {
        int32_t v = 0;
        (void)jm_value_to_int(args[i], &v);
        printf(" 0x%02X", (unsigned)v);
    }
    printf("\n");
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

/* ---- 主机端「引脚」替身 ----
 * PC 上没有 GPIO：写只记录电平，读返回最后一次写入的值（从未写过读 0），
 * 让同一份 .jsh 在主机上跑出与板上一致的数值；串口写打到 stdout，等待毫秒真睡。
 * 引脚编码与板上一致：0–15=PA，16–31=PB，32–47=PC。
 */
static uint8_t g_host_pin_level[48];
/* 主机替身：任务上下文「引脚写/引脚翻转」后视为已配成输出；ISR 路径要求先配置。 */
static uint8_t g_host_pin_output[48];

static int host_pin_check(JmStateRef st, int32_t pin) {
    if (pin < 0 || pin > 47) {
        return n_fail(st, JM_NE_PARAM,
                      "引脚编码 0–47（0–15=PA0–PA15，16–31=PB0–PB15，32–47=PC0–PC15）");
    }
    return 0;
}

static int n_pin_write(JmStateRef st, const JmValue *args, uint8_t nargs,
                       JmValue *out) {
    int32_t pin = 0;
    int32_t level = 0;
    int rc;

    if (nargs != 2) {
        return n_fail(st, JM_NE_PARAM, "引脚写需要两个参数：引脚, 电平");
    }
    if (jm_value_to_int(args[0], &pin) != 0 || jm_value_to_int(args[1], &level) != 0) {
        return n_fail(st, JM_NE_TYPE, "引脚写：参数必须是整数");
    }
    rc = host_pin_check(st, pin);
    if (rc != 0) {
        return rc;
    }
    if (level != 0 && level != 1) {
        return n_fail(st, JM_NE_PARAM, "电平只能是 0 或 1");
    }
    if (!st && !g_host_pin_output[pin]) {
        return JM_NE_STATE;
    }
    g_host_pin_output[pin] = 1u;
    g_host_pin_level[pin] = (uint8_t)level;
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

static int n_pin_read(JmStateRef st, const JmValue *args, uint8_t nargs,
                      JmValue *out) {
    int32_t pin = 0;
    int rc;

    if (nargs != 1 || jm_value_to_int(args[0], &pin) != 0) {
        return n_fail(st, JM_NE_TYPE, "引脚读需要一个整数参数：引脚");
    }
    rc = host_pin_check(st, pin);
    if (rc != 0) {
        return rc;
    }
    *out = jm_value_int((int32_t)g_host_pin_level[pin]);
    return JM_NATIVE_OK;
}

static int n_pin_toggle(JmStateRef st, const JmValue *args, uint8_t nargs,
                        JmValue *out) {
    int32_t pin = 0;
    int rc;

    if (nargs != 1 || jm_value_to_int(args[0], &pin) != 0) {
        return n_fail(st, JM_NE_TYPE, "引脚翻转需要一个整数参数：引脚");
    }
    rc = host_pin_check(st, pin);
    if (rc != 0) {
        return rc;
    }
    if (!st && !g_host_pin_output[pin]) {
        return JM_NE_STATE;
    }
    g_host_pin_output[pin] = 1u;
    g_host_pin_level[pin] = (uint8_t)(g_host_pin_level[pin] ? 0u : 1u);
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

static int n_uart_write(JmStateRef st, const JmValue *args, uint8_t nargs,
                        JmValue *out) {
    const char *s = 0;
    uint32_t len = 0;

    if (nargs != 1) {
        return jm_native_fail(st, JM_NE_PARAM, "串口写需要一个参数：文本");
    }
    if (jm_value_text(args[0], &s, &len) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "串口写只接受文本");
    }
    fwrite(s, 1, len, stdout);
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

static int n_delay(JmStateRef st, const JmValue *args, uint8_t nargs,
                   JmValue *out) {
    int32_t ms = 0;

    if (nargs != 1 || jm_value_to_int(args[0], &ms) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "等待毫秒需要一个整数参数：毫秒");
    }
    if (ms < 0 || ms > 60000) {
        return jm_native_fail(st, JM_NE_PARAM, "等待毫秒范围 0–60000");
    }
    jm_port_sleep_ms((uint32_t)ms);
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

/* ---------------- 文件（主机替身：仓库根 build/hostfs） ---------------- */

#define FS_ROOT_DEFAULT "build/hostfs"
#define FS_MAX_PATH 208
#define FS_MAX_CONTENT 1024
#define FS_MAX_READ 2048
#define FS_MAX_NAMES 16
#define FS_NAME_LEN 32

/* 主机侧路径分隔符：统一成 `/`，Windows 的 CRT 也认。 */
static const char *fs_root(void) {
    const char *env = getenv("JM_HOST_FS");
    return (env && *env) ? env : FS_ROOT_DEFAULT;
}

static int host_mkdir(const char *p) {
#ifdef _WIN32
    return _mkdir(p);
#else
    return mkdir(p, 0777);
#endif
}

/* 相对路径校验（与板上同一套规则），并拼成主机路径。 */
static int fs_path(JmStateRef st, JmValue v, char *out, size_t cap, int allow_empty) {
    const char *s = NULL;
    uint32_t n = 0;
    if (jm_value_text(v, &s, &n) != 0) {
        return n_fail(st, JM_NE_TYPE, "路径必须是文本");
    }
    if (n > 60) {
        return n_fail(st, JM_NE_PARAM, "路径最长 60 字节");
    }
    if (!allow_empty && n == 0) {
        return n_fail(st, JM_NE_PARAM, "路径不能是空文本");
    }
    if (n > 0 && s[0] == '/') {
        return n_fail(st, JM_NE_PARAM, "路径要写成相对路径（不要前导 /）");
    }
    for (uint32_t i = 0; i + 1 < n; i++) {
        if (s[i] == '.' && s[i + 1] == '.') {
            return n_fail(st, JM_NE_PARAM, "路径不能含 ..");
        }
    }
    int m = snprintf(out, cap, "%s/%.*s", fs_root(), (int)n, s);
    if (m < 0 || (size_t)m >= cap) {
        return n_fail(st, JM_NE_PARAM, "路径太长");
    }
    return 0;
}

static void fs_mkdirs(char *path) {
    for (char *p = path + 1; *p; p++) {
        if (*p != '/') {
            continue;
        }
        *p = '\0';
        host_mkdir(path);
        *p = '/';
    }
}

static int fs_content(JmStateRef st, JmValue v, const char **s, uint32_t *n) {
    if (jm_value_text(v, s, n) != 0) {
        return n_fail(st, JM_NE_TYPE, "内容必须是文本");
    }
    if (*n > FS_MAX_CONTENT) {
        return n_fail(st, JM_NE_PARAM, "内容最长 1024 字节");
    }
    return 0;
}

static int n_fs_read(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    char path[FS_MAX_PATH];
    int32_t max = 512;
    if (nargs >= 2) {
        if (jm_value_to_int(args[1], &max) != 0) {
            return n_fail(st, JM_NE_TYPE, "最大字节必须是整数");
        }
        if (max < 1 || max > FS_MAX_READ) {
            return n_fail(st, JM_NE_PARAM, "最大字节范围 1–2048");
        }
    }
    if (fs_path(st, args[0], path, sizeof path, 0) != 0) {
        return -1;
    }
    FILE *f = fopen(path, "rb");
    if (!f) {
        *out = jm_value_nil();
        return JM_NATIVE_OK;
    }
    static char buf[FS_MAX_READ];
    size_t got = fread(buf, 1, (size_t)max, f);
    fclose(f);
    if (jm_value_make_text(st, buf, (uint32_t)got, out) != 0) {
        (void)n_fail(st, JM_NE_NOMEM, "文本分配失败");
        return -1;
    }
    return JM_NATIVE_OK;
}

static int fs_write_common(JmStateRef st, const JmValue *args, JmValue *out, const char *mode) {
    char path[FS_MAX_PATH];
    const char *s = NULL;
    uint32_t n = 0;
    if (fs_path(st, args[0], path, sizeof path, 0) != 0) {
        return -1;
    }
    if (fs_content(st, args[1], &s, &n) != 0) {
        return -1;
    }
    fs_mkdirs(path);
    FILE *f = fopen(path, mode);
    if (!f) {
        *out = jm_value_bool(0);
        return JM_NATIVE_OK;
    }
    size_t put = n ? fwrite(s, 1, n, f) : 0;
    int ok = (fclose(f) == 0) && (put == n);
    *out = jm_value_bool(ok);
    return JM_NATIVE_OK;
}

static int n_fs_write(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)nargs;
    return fs_write_common(st, args, out, "wb");
}

static int n_fs_append(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)nargs;
    return fs_write_common(st, args, out, "ab");
}

static int n_fs_exists(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)nargs;
    char path[FS_MAX_PATH];
    if (fs_path(st, args[0], path, sizeof path, 0) != 0) {
        return -1;
    }
    FILE *f = fopen(path, "rb");
    if (f) {
        fclose(f);
        *out = jm_value_bool(1);
        return JM_NATIVE_OK;
    }
    /* 也认目录：目录打不开文件，用 文件列表 的方式探测不可靠，这里按后缀约定不区分。 */
    *out = jm_value_bool(0);
    return JM_NATIVE_OK;
}

static int name_cmp(const void *a, const void *b) {
    return strcmp((const char *)a, (const char *)b);
}

static int n_fs_list(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)nargs;
    char path[FS_MAX_PATH];
    if (fs_path(st, args[0], path, sizeof path, 1) != 0) {
        return -1;
    }
    DIR *d = opendir(path);
    if (!d) {
        *out = jm_value_nil();
        return JM_NATIVE_OK;
    }
    static char names[FS_MAX_NAMES][FS_NAME_LEN];
    int count = 0;
    struct dirent *e;
    while ((e = readdir(d)) != NULL && count < FS_MAX_NAMES) {
        if (e->d_name[0] == '.' &&
            (e->d_name[1] == '\0' || (e->d_name[1] == '.' && e->d_name[2] == '\0'))) {
            continue;
        }
        snprintf(names[count], FS_NAME_LEN, "%.*s", FS_NAME_LEN - 1, e->d_name);
        count++;
    }
    closedir(d);
    qsort(names, (size_t)count, FS_NAME_LEN, name_cmp);
    static char text[FS_MAX_READ];
    uint32_t len = 0;
    for (int i = 0; i < count; i++) {
        uint32_t k = (uint32_t)strlen(names[i]);
        if (len + k + 1 >= sizeof text) {
            break;
        }
        if (i) {
            text[len++] = '\n';
        }
        memcpy(text + len, names[i], k);
        len += k;
    }
    if (jm_value_make_text(st, text, len, out) != 0) {
        (void)n_fail(st, JM_NE_NOMEM, "文本分配失败");
        return -1;
    }
    return JM_NATIVE_OK;
}

static int n_fs_remove(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)nargs;
    char path[FS_MAX_PATH];
    if (fs_path(st, args[0], path, sizeof path, 0) != 0) {
        return -1;
    }
    *out = jm_value_bool(remove(path) == 0);
    return JM_NATIVE_OK;
}

/* ---------------- 时间（主机替身：用系统时钟，不做网络对时） ---------------- */

static int8_t s_tz_hours = 8;

static int n_time_set(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t tz = 0;
    if (jm_value_to_int(args[0], &tz) != 0) {
        return n_fail(st, JM_NE_TYPE, "时区必须是整数小时");
    }
    if (tz < -12 || tz > 14) {
        return n_fail(st, JM_NE_PARAM, "时区范围 -12..14");
    }
    if (nargs >= 2) {
        int32_t timeout = 0;
        if (jm_value_to_int(args[1], &timeout) != 0) {
            return n_fail(st, JM_NE_TYPE, "超时必须是整数毫秒");
        }
        if (timeout < 1000 || timeout > 30000) {
            return n_fail(st, JM_NE_PARAM, "超时范围 1000–30000 毫秒");
        }
    }
    s_tz_hours = (int8_t)tz;
    /* 主机没有 SNTP，只记时区：读时钟对应用层透明。 */
    *out = jm_value_int(0);
    return JM_NATIVE_OK;
}

static uint32_t host_unix_now(void) {
    uint32_t now = (uint32_t)time(NULL);
    if (now >= jm_time_epoch_base()) {
        return now;
    }
    return jm_time_compile_epoch();
}

static int n_time_stamp(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    *out = jm_value_int((int32_t)jm_time_since_epoch(host_unix_now()));
    return JM_NATIVE_OK;
}

static int n_time_format(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t tz = s_tz_hours;
    uint32_t ts = jm_time_since_epoch(host_unix_now());
    if (nargs >= 1) {
        int32_t v = 0;
        if (jm_value_to_int(args[0], &v) != 0) {
            return n_fail(st, JM_NE_TYPE, "时间戳必须是整数");
        }
        ts = (uint32_t)v;
    }
    if (nargs >= 2) {
        if (jm_value_to_int(args[1], &tz) != 0) {
            return n_fail(st, JM_NE_TYPE, "时区必须是整数小时");
        }
        if (tz < -12 || tz > 14) {
            return n_fail(st, JM_NE_PARAM, "时区范围 -12..14");
        }
    }
    char buf[24];
    jm_time_format(ts, (int)tz, buf, sizeof buf);
    if (jm_value_make_text(st, buf, (uint32_t)strlen(buf), out) != 0) {
        (void)n_fail(st, JM_NE_NOMEM, "文本分配失败");
        return -1;
    }
    return JM_NATIVE_OK;
}

static int n_time_zone(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    *out = jm_value_int(s_tz_hours);
    return JM_NATIVE_OK;
}

/* ---- 主机端「网络」「升级」替身（LI071） ----
 * 主机没有 Wi-Fi，也没有 OTA 分区表：这里只给一组固定值，让教程与示例在 PC 上
 * 能把流程走完（与 ADC 的模拟波形、中断的模拟投递是同一套思路）。
 * 替身数据都带「主机替身」字样或使用文档保留网段 192.0.2.0/24，不会被误认成真实结果；
 * 真实行为只在 ESP32-C3 上，见 docs/原生函数表.md 与 boards/esp32c3/main/esp32c3_native.c。
 */
#define HOST_AP_COUNT 2u
static const char *const g_host_ap_names[HOST_AP_COUNT] = {
    "砾-主机替身-甲", "砾-主机替身-乙"
};
static const int32_t g_host_ap_rssi[HOST_AP_COUNT] = { -40, -70 };
static uint32_t g_host_ap_found;
static int g_host_net_joined;
static const char g_host_http_body[] = "<html><body>主机替身：砾</body></html>";

static int n_net_scan(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t timeout = 0;
    if (nargs != 1 || jm_value_to_int(args[0], &timeout) != 0) {
        return n_fail(st, JM_NE_TYPE, "网络扫描需要超时毫秒（整数）");
    }
    if (timeout < 1000 || timeout > 60000) {
        return n_fail(st, JM_NE_PARAM, "扫描超时范围 1000–60000 毫秒");
    }
    g_host_ap_found = HOST_AP_COUNT;
    *out = jm_value_int((int32_t)g_host_ap_found);
    return JM_NATIVE_OK;
}

/* 序号越界返回空文本而不是 空，与板上「序号越界返回空文本」一致。 */
static int n_net_ap_name(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t idx = 0;
    const char *name = "";
    if (nargs != 1 || jm_value_to_int(args[0], &idx) != 0) {
        return n_fail(st, JM_NE_TYPE, "热点名称需要序号（整数）");
    }
    if (idx >= 0 && (uint32_t)idx < g_host_ap_found) {
        name = g_host_ap_names[idx];
    }
    if (jm_value_make_text(st, name, (uint32_t)strlen(name), out) != 0) {
        return n_fail(st, JM_NE_NOMEM, "文本分配失败");
    }
    return JM_NATIVE_OK;
}

static int n_net_ap_rssi(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t idx = 0;
    if (nargs != 1 || jm_value_to_int(args[0], &idx) != 0) {
        return n_fail(st, JM_NE_TYPE, "热点信号需要序号（整数）");
    }
    if (idx < 0 || (uint32_t)idx >= g_host_ap_found) {
        *out = jm_value_int(0);
        return JM_NATIVE_OK;
    }
    *out = jm_value_int(g_host_ap_rssi[idx]);
    return JM_NATIVE_OK;
}

static int n_net_connect(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    const char *name = 0;
    const char *pass = 0;
    uint32_t name_len = 0;
    uint32_t pass_len = 0;
    if (nargs != 2 || jm_value_text(args[0], &name, &name_len) != 0 ||
        jm_value_text(args[1], &pass, &pass_len) != 0) {
        return n_fail(st, JM_NE_TYPE, "网络连接需要：名称, 密码（文本）");
    }
    if (name_len == 0u || name_len > 32u || pass_len > 64u) {
        return n_fail(st, JM_NE_PARAM, "热点名称 1–32 字节、密码 0–64 字节");
    }
    g_host_net_joined = 1;
    *out = jm_value_int(0);
    return JM_NATIVE_OK;
}

static int n_net_status(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)args;
    (void)nargs;
    *out = jm_value_bool(g_host_net_joined);
    (void)st;
    return JM_NATIVE_OK;
}

static int n_net_ip(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    const char *ip = g_host_net_joined ? "192.0.2.10" : "";
    (void)args;
    (void)nargs;
    if (jm_value_make_text(st, ip, (uint32_t)strlen(ip), out) != 0) {
        return n_fail(st, JM_NE_NOMEM, "文本分配失败");
    }
    return JM_NATIVE_OK;
}

/* 网络获取 / 网络请求共用：校验参数后返回固定正文的前 max 字节。 */
static int host_http_body(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out,
                          int check_timeout) {
    const char *url = 0;
    uint32_t url_len = 0;
    int32_t max = 0;
    int32_t timeout = 8000;
    int32_t retries = 0;
    uint32_t body_len = (uint32_t)strlen(g_host_http_body);
    uint8_t need = check_timeout ? 4u : 2u;

    if (nargs != need || jm_value_text(args[0], &url, &url_len) != 0 ||
        jm_value_to_int(args[1], &max) != 0) {
        return n_fail(st, JM_NE_TYPE, check_timeout
            ? "网络请求需要：网址, 最大字节, 超时毫秒, 重试次数"
            : "网络获取需要：网址, 最大字节");
    }
    if (url_len < 7u || strncmp(url, "http://", 7) != 0) {
        return n_fail(st, JM_NE_PARAM, "网址必须以 http:// 开头");
    }
    if (max < 1 || max > 512) {
        return n_fail(st, JM_NE_PARAM, "最大字节范围 1–512");
    }
    if (check_timeout) {
        if (jm_value_to_int(args[2], &timeout) != 0 ||
            jm_value_to_int(args[3], &retries) != 0) {
            return n_fail(st, JM_NE_TYPE, "网络请求：超时与重试次数必须是整数");
        }
        if (timeout != 0 && (timeout < 500 || timeout > 30000)) {
            return n_fail(st, JM_NE_PARAM, "超时范围 0 或 500–30000 毫秒");
        }
        if (retries < 0 || retries > 3) {
            return n_fail(st, JM_NE_PARAM, "重试次数范围 0–3");
        }
    }
    (void)timeout;
    (void)retries;
    if ((uint32_t)max < body_len) {
        body_len = (uint32_t)max;
    }
    if (jm_value_make_text(st, g_host_http_body, body_len, out) != 0) {
        return n_fail(st, JM_NE_NOMEM, "文本分配失败");
    }
    return JM_NATIVE_OK;
}

static int n_net_http_get(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    return host_http_body(st, args, nargs, out, 0);
}

static int n_net_http_request(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    return host_http_body(st, args, nargs, out, 1);
}

static int n_net_disconnect(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    g_host_net_joined = 0;
    *out = jm_value_int(0);
    return JM_NATIVE_OK;
}

/* 升级：主机没有分区表，返回固定槽号与成功码；升级重启 只返回、不真的重启，
 * 让教程在 PC 上还能继续往下跑（板上这一行不会返回，直接重启）。 */
static int32_t g_host_ota_slot;

static int n_ota_url(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    const char *url = 0;
    uint32_t url_len = 0;
    if (nargs != 1 || jm_value_text(args[0], &url, &url_len) != 0) {
        return n_fail(st, JM_NE_TYPE, "升级网址需要网址文本");
    }
    if (url_len < 8u) {
        return n_fail(st, JM_NE_PARAM, "网址太短");
    }
    *out = jm_value_int(0);
    return JM_NATIVE_OK;
}

static int n_ota_confirm(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    *out = jm_value_int(0);
    return JM_NATIVE_OK;
}

static int n_ota_rollback(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    *out = jm_value_int(0);
    return JM_NATIVE_OK;
}

static int n_ota_slot(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    *out = jm_value_int(g_host_ota_slot);
    return JM_NATIVE_OK;
}

static int n_ota_reboot(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

static const JmNativeEntry HOST_NET_TABLE[] = {
    ESP32C3_NET_TABLE_INIT
};

static const JmNativeEntry HOST_OTA_TABLE[] = {
    ESP32C3_OTA_TABLE_INIT
};

static const JmNativeEntry HOST_TIME_TABLE[] = {
    ESP32C3_TIME_TABLE_INIT
};

static const JmNativeEntry HOST_FS_TABLE[] = {
    ESP32C3_FS_TABLE_INIT
};

static const JmNativeEntry HOST_BOARD_TABLE[] = {
    F103_NATIVE_TABLE_INIT
};

static const JmNativeEntry HOST_BUS_TABLE[] = {
    F103_BUS_TABLE_INIT
};

int jm_host_native_register(void) {
    /* LI074：`板` 模块（板名/板载灯/时基单位/能力），三块板共用同一份实现。 */
    if (jm_native_register_board_info() != 0) {
        return -1;
    }
    /* LI075：`时基` 模块（毫秒计数 / 微秒计数），三块板语义一致。 */
    if (jm_native_register_clock() != 0) {
        return -1;
    }
    if (jm_native_register(HOST_BOARD_TABLE, (uint8_t)F103_NATIVE_ENTRY_COUNT) != 0) {
        return -1;
    }
    if (jm_native_register(HOST_QUEUE_TABLE, (uint8_t)JM_QUEUE_ENTRY_COUNT) != 0) {
        return -1;
    }
    if (jm_native_register(HOST_SEM_TABLE, (uint8_t)JM_SEM_ENTRY_COUNT) != 0) {
        return -1;
    }
    if (jm_native_register(HOST_IRQ_TABLE, (uint8_t)JM_IRQ_ENTRY_COUNT) != 0) {
        return -1;
    }
    if (jm_native_register(HOST_ADC_TABLE, (uint8_t)F103_ADC_ENTRY_COUNT) != 0) {
        return -1;
    }
    if (jm_native_register(HOST_TIMER_TABLE, (uint8_t)F103_TIMER_ENTRY_COUNT) != 0) {
        return -1;
    }
    if (jm_native_register(HOST_BUS_TABLE, (uint8_t)F103_BUS_ENTRY_COUNT) != 0) {
        return -1;
    }
    if (jm_native_register(HOST_FS_TABLE, (uint8_t)ESP32C3_FS_ENTRY_COUNT) != 0) {
        return -1;
    }
    if (jm_native_register(HOST_TIME_TABLE, (uint8_t)ESP32C3_TIME_ENTRY_COUNT) != 0) {
        return -1;
    }
    if (jm_native_register(HOST_NET_TABLE, (uint8_t)ESP32C3_NET_ENTRY_COUNT) != 0) {
        return -1;
    }
    if (jm_native_register(HOST_OTA_TABLE, (uint8_t)ESP32C3_OTA_ENTRY_COUNT) != 0) {
        return -1;
    }
    return 0;
}
