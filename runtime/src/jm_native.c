#include "jm_internal.h"
#include "jm_native.h"
#include "jm_native_table.h"

/*
 * 原生函数表（Native ABI v2）的实现。
 * 公开契约在 jm_native.h 与 docs/原生函数表.md；这里只做登记、绑定、分派与值读写。
 */

/* 表数上限只是登记时的防呆：F103 用 9 张（7 张外设 + 板 + 时基），
 * ESP32-C3 与主机各用 13 张（11/12 张 + 板 + 时基）。
 * LI060 加 3 个唤醒源函数后条目到 67，超过原来的 64，登记会被整表拒绝
 * （banner 打「[原生] 登记失败」），故提到 96；LI075 加「时基」表后表数到 13，故上限提到 16。 */
#define JM_NATIVE_MAX_TABLES 16
#define JM_NATIVE_MAX_ENTRIES 96

static const JmNativeEntry *g_entries[JM_NATIVE_MAX_ENTRIES];
static uint8_t g_ntables;
static uint8_t g_nentries;

/* ---------------- 登记 ---------------- */

int jm_native_register(const JmNativeEntry *entries, uint8_t count) {
    if (!entries || count == 0) {
        return -1;
    }
    if (g_ntables >= JM_NATIVE_MAX_TABLES) {
        return -1;
    }
    if ((uint32_t)g_nentries + count > JM_NATIVE_MAX_ENTRIES) {
        return -1;
    }

    /* 先整体校验，避免半截登记 */
    for (uint8_t i = 0; i < count; i++) {
        const JmNativeEntry *e = &entries[i];
        if (!e->name || !e->fn) {
            return -1;
        }
        if (e->max_args > JM_NATIVE_MAX_ARGS || e->min_args > e->max_args) {
            return -1;
        }
        if ((e->flags & (uint8_t)~JM_NATIVE_ISR_SAFE) != 0 || e->reserved != 0) {
            return -1;
        }
        for (uint8_t k = 0; k < g_nentries; k++) {
            if (strcmp(g_entries[k]->name, e->name) == 0) {
                return -1;
            }
        }
        for (uint8_t k = 0; k < i; k++) {
            if (strcmp(entries[k].name, e->name) == 0) {
                return -1;
            }
        }
    }

    for (uint8_t i = 0; i < count; i++) {
        g_entries[g_nentries++] = &entries[i];
    }
    g_ntables++;
    return 0;
}

unsigned jm_native_abi_version(void) {
    return JM_NATIVE_ABI_VERSION;
}

/* ---------------- ISR 直调 ---------------- */

int jm_native_isr_resolve(const char *name, uint8_t *id) {
    if (!name || !id) {
        return JM_NATIVE_ISR_E_PARAM;
    }
    for (uint8_t i = 0; i < g_nentries; i++) {
        if (strcmp(g_entries[i]->name, name) == 0) {
            if ((g_entries[i]->flags & JM_NATIVE_ISR_SAFE) == 0) {
                return JM_NATIVE_ISR_E_NOT_SAFE;
            }
            *id = i;
            return JM_NATIVE_ISR_OK;
        }
    }
    return JM_NATIVE_ISR_E_ID;
}

int jm_native_isr_call(uint8_t id, const JmValue *args, uint8_t nargs,
                       JmValue *out) {
    const JmNativeEntry *e;
    JmValue tmp;
    int rc;

    if (id >= g_nentries) {
        return JM_NATIVE_ISR_E_ID;
    }
    e = g_entries[id];
    if ((e->flags & JM_NATIVE_ISR_SAFE) == 0) {
        return JM_NATIVE_ISR_E_NOT_SAFE;
    }
    if (nargs < e->min_args || nargs > e->max_args) {
        return JM_NATIVE_ISR_E_ARGC;
    }
    if (args == NULL && nargs != 0) {
        return JM_NATIVE_ISR_E_PARAM;
    }

    /* st == NULL 是 ISR 上下文的唯一信号；这里不碰 JmState。 */
    tmp = JM_NIL;
    rc = e->fn(NULL, args, nargs, &tmp);
    if (rc != 0) {
        return rc;
    }
    if (out) {
        *out = tmp;
    }
    return JM_NATIVE_ISR_OK;
}

/* ---------------- 绑定到名字表 ---------------- */

int jm_native_bind_name(JmState *st, uint8_t name_idx, const char *name) {
    for (uint8_t i = 0; i < g_nentries; i++) {
        if (strcmp(g_entries[i]->name, name) == 0) {
            st->globals[name_idx] = jm_v_builtin((uint8_t)(JM_NATIVE_ID_BASE + i));
            return 1;
        }
    }
    return 0;
}

/* ---------------- 分派 ---------------- */

/* 按名字查 native id；找不到返回 0（native id 从 64 起，0 可当「无」）。 */
uint8_t jm_native_find(const char *name) {
    for (uint8_t i = 0; i < g_nentries; i++) {
        if (strcmp(g_entries[i]->name, name) == 0) {
            return (uint8_t)(JM_NATIVE_ID_BASE + i);
        }
    }
    return 0;
}

int jm_native_call(JmState *st, uint8_t id, JmValue *args, uint8_t nargs,
                   JmValue *out) {
    uint8_t idx = (uint8_t)(id - JM_NATIVE_ID_BASE);
    if (idx >= g_nentries) {
        return jm_fail(st, E_NOT_CALLABLE, "未知原生函数");
    }
    const JmNativeEntry *e = g_entries[idx];
    if (nargs < e->min_args || nargs > e->max_args) {
        return jm_fail_aux(st, E_ARGC, "原生函数实参个数不符", (int)nargs);
    }

    JmValue tmp = JM_NIL;
    int rc = e->fn(st, args, nargs, &tmp);
    if (rc != 0) {
        if (!st->has_err) {
            jm_fail(st, JM_NE_STATE, "原生函数失败（未调用 jm_native_fail）");
        }
        return -1;
    }
    *out = tmp;
    return 0;
}

/* ---------------- 值读写 ---------------- */

int jm_value_kind(JmValue v) {
    switch (JM_TAG(v)) {
    case JM_TAG_INT:
        return JM_VK_INT;
    case JM_TAG_TRUE:
    case JM_TAG_FALSE:
        return JM_VK_BOOL;
    case JM_TAG_NIL:
        return JM_VK_NIL;
    case JM_TAG_HEAP:
        return (jm_obj(v)->type == JM_T_STR) ? JM_VK_TEXT : JM_VK_OTHER;
    default:
        return JM_VK_OTHER;
    }
}

int jm_value_to_int(JmValue v, int32_t *out) {
    if (!out || JM_TAG(v) != JM_TAG_INT) {
        return -1;
    }
    *out = jm_int(v);
    return 0;
}

int32_t jm_value_get_int(JmValue v) {
    return jm_int(v);
}

int jm_value_text(JmValue v, const char **s, uint32_t *len) {
    if (!s || !len) {
        return -1;
    }
    if (JM_TAG(v) != JM_TAG_HEAP || jm_obj(v)->type != JM_T_STR) {
        return -1;
    }
    JmStr *str = (JmStr *)jm_obj(v);
    *s = (const char *)str->data;
    *len = str->len;
    return 0;
}

JmValue jm_value_int(int32_t v) {
    if (v < JM_INT_MIN || v > JM_INT_MAX) {
        return JM_NIL;   /* 超出 29 位整数范围：契约要求调用方先做范围检查 */
    }
    return jm_v_int(v);
}

JmValue jm_value_bool(int b) {
    return jm_v_bool(b);
}

JmValue jm_value_nil(void) {
    return JM_NIL;
}

int jm_value_make_text(JmStateRef st, const char *s, uint32_t len, JmValue *out) {
    if (!st || !out) {
        return -1;
    }
    return jm_str_new((JmState *)st, s, len, out);
}

void jm_value_retain(JmValue v) {
    jm_retain(v);
}

void jm_value_release(JmValue v) {
    jm_release(v);
}

int jm_native_fail(JmStateRef st, int code, const char *detail) {
    if (!st) {
        return -1;
    }
    return jm_fail((JmState *)st, code, detail);
}

/* ---------------- 能力探测（LI073） ---------------- */

/* 两张表都来自 native_spec 生成的 jm_native_table.h：
 * 模块名 + 探针函数、全部原生函数名 + 模块下标。 */
static const struct {
    const char *module;
    const char *probe;
} k_modules[] = { JM_NATIVE_MODULE_PROBES };

static const char *const k_known_names[] = { JM_NATIVE_KNOWN_NAMES };
static const uint8_t k_known_module[] = { JM_NATIVE_KNOWN_MODULE_IDX };

#define K_MODULE_COUNT ((uint32_t)(sizeof(k_modules) / sizeof(k_modules[0])))
#define K_KNOWN_COUNT ((uint32_t)(sizeof(k_known_names) / sizeof(k_known_names[0])))

int jm_native_has_module(const char *name) {
    if (!name) {
        return 0;
    }
    for (uint32_t i = 0; i < K_MODULE_COUNT; i++) {
        if (strcmp(k_modules[i].module, name) == 0) {
            return jm_native_find(k_modules[i].probe) != 0;
        }
    }
    return 0;
}

int jm_native_has_function(const char *name) {
    return name != NULL && jm_native_find(name) != 0;
}

static void cap_put(char **p, char *end, const char *s) {
    while (*s && *p < end) {
        *(*p)++ = *s++;
    }
}

static void cap_quoted(char **p, char *end, const char *s) {
    cap_put(p, end, "「");
    cap_put(p, end, s);
    cap_put(p, end, "」");
}

/* 未定义名字：若它其实是规格里的原生函数，说明这块板没登记这张表，报 E_CAP。 */
void jm_native_undefined(JmState *st, const char *name) {
    static char detail[128];
    char *p = detail;
    char *end = detail + sizeof(detail) - 1;

    for (uint32_t i = 0; i < K_KNOWN_COUNT; i++) {
        if (strcmp(k_known_names[i], name) != 0) {
            continue;
        }
        uint32_t mi = k_known_module[i];
        cap_quoted(&p, end, name);
        if (mi < K_MODULE_COUNT) {
            cap_put(&p, end, "属");
            cap_quoted(&p, end, k_modules[mi].module);
            cap_put(&p, end, "模块，板子未登记");
        }
        cap_put(&p, end, "（先 有模块 判断）");
        *p = 0;
        (void)jm_fail(st, E_CAP, detail);
        return;
    }
    (void)jm_fail(st, E_NAME, name);
}

/* ---------------- 板描述（LI074） ---------------- */

/* 四个函数三块板共用；板名/灯脚/时基单位由端口的 jm_port_board_* 提供。 */
static int n_board_name(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    const char *s = jm_port_board_name();
    (void)args;
    (void)nargs;
    if (jm_value_make_text(st, s, (uint32_t)strlen(s), out) != 0) {
        return jm_native_fail(st, JM_NE_NOMEM, "文本分配失败");
    }
    return JM_NATIVE_OK;
}

static int n_board_led(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    *out = jm_value_int(jm_port_board_led());
    return JM_NATIVE_OK;
}

static int n_board_tick_unit(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    const char *s = jm_port_board_tick_unit();
    (void)args;
    (void)nargs;
    if (jm_value_make_text(st, s, (uint32_t)strlen(s), out) != 0) {
        return jm_native_fail(st, JM_NE_NOMEM, "文本分配失败");
    }
    return JM_NATIVE_OK;
}

/* 能力(模块名) = 有模块(模块名)，只是挪到 板 模块里一起用。 */
static int n_board_has(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    const char *s = NULL;
    uint32_t len = 0;
    char name[40];
    if (nargs != 1) {
        return jm_native_fail(st, JM_NE_PARAM, "能力() 要 1 个参数：模块名");
    }
    if (jm_value_text(args[0], &s, &len) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "能力() 的模块名必须是文本");
    }
    if (len >= sizeof(name)) {
        *out = jm_value_bool(0);
        return JM_NATIVE_OK;
    }
    memcpy(name, s, len);
    name[len] = 0;
    *out = jm_value_bool(jm_native_has_module(name));
    return JM_NATIVE_OK;
}

static const JmNativeEntry k_board_info[] = { BOARD_INFO_TABLE_INIT };

int jm_native_register_board_info(void) {
    return jm_native_register(k_board_info, (uint8_t)BOARD_INFO_ENTRY_COUNT);
}

/* ---------------- 时基（LI075） ---------------- */

/* 两个计数三块板语义一致，差异只在端口的 jm_port_millis32 / jm_port_micros32。
 * 语言整数是 29 位有符号（0–268435455），装不下完整 32 位计数：只暴露低 28 位，
 * 保证结果永远是非负整数；回绕周期因此是 2^28（毫秒约 3.1 天、微秒约 4.5 分钟）。
 * 测量一律取差值，间隔短于回绕周期就正确。 */
#define JM_CLOCK_MASK 0x0FFFFFFFu

static int n_clock_ms(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    *out = jm_value_int((int32_t)(jm_port_millis32() & JM_CLOCK_MASK));
    return JM_NATIVE_OK;
}

static int n_clock_us(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    *out = jm_value_int((int32_t)(jm_port_micros32() & JM_CLOCK_MASK));
    return JM_NATIVE_OK;
}

static const JmNativeEntry k_clock[] = { CLOCK_TABLE_INIT };

int jm_native_register_clock(void) {
    return jm_native_register(k_clock, (uint8_t)CLOCK_ENTRY_COUNT);
}
