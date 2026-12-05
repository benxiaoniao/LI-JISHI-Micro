#include "jm_internal.h"
#include "jm_native.h"
#include "jm_debug.h"

/* 计算跳转（GCC/Clang 的 label-as-value）：热指令各有独立入口，省掉 switch
 * 的跳转表查找与共享出口。调试构建（宿主断点 / 调试钩子）仍走 switch，
 * 保持逐指令钩子的语义；不支持的编译器也退回 switch。 */
#ifndef JM_THREADED
#if (defined(__GNUC__) || defined(__clang__)) && !defined(JM_HOST_DEBUG) && !JM_DEBUG_HOOKS
#define JM_THREADED 1
#else
#define JM_THREADED 0
#endif
#endif

/* 热指令处理体的统一下一跳：回到循环顶部的派发点。 */
#define VM_CONTINUE() goto L_dispatch

JmState jm_state;

#ifdef JM_HOST_DEBUG
/* 主机基准：`jmrun --统计` 打开后按指令累加；固件不编这一段。 */
unsigned long long jm_instr_count = 0;
int jm_host_measure = 0;
#ifdef JM_PROFILE
/* LI066 画像：按操作码直方图，只在 `jmrun-profile`（-DJM_PROFILE）里编进去，
 * 普通 jmrun 与固件都是 0 B / 0 开销。 */
unsigned long long jm_op_count[256];
int jm_host_profile = 0;
#endif
/* 只有 --dbg 才置 1：普通运行跳过每指令的断点/调试钩子调用。 */
extern int jm_host_debug_active;
/* 有 `--break`（含非调试单断点）或 --dbg 时置 1。 */
extern int jm_host_break_active;
#endif

#if JM_STACK_WATERMARK
/* 值栈高水位：本次 jm_run 里 sp 达到过的最大槽数（见 jm_internal.h 的开关说明）。 */
uint16_t jm_stack_hw = 0;
#endif

#ifdef JM_HOST_DEBUG
/* 由主机端口（runtime/port/host/jm_main.c）实现；返回非 0 表示命中断点。 */
int jm_host_break_hit(uint8_t code_idx, uint16_t ip);

int jm_last_error_site(uint8_t *code_idx, uint16_t *ip) {
    if (!jm_state.has_err || !code_idx || !ip) {
        return -1;
    }
    *code_idx = (uint8_t)jm_state.err.code_idx;
    *ip = (uint16_t)jm_state.err.ip;
    return 0;
}
#endif

int jm_fail(JmState *st, int code, const char *detail) {
    return jm_fail_aux(st, code, detail, 0);
}

int jm_fail_aux(JmState *st, int code, const char *detail, int aux) {
    if (!st->has_err) {
        st->err.code = code;
        st->err.detail = detail;
        st->err.aux = aux;
        st->has_err = 1;
    }
    return -1;
}

/* 未捕获抛出的显示缓冲：共 64 字节 = 60 字节正文 + 3 字节「…」 + 1 字节 NUL。
 * 正文放不下时截断并以「…」结尾，明确提示还有内容没显示。 */
#define UNCAUGHT_BODY 60u

/* 把抛出值渲染进 JmState 的固定显示缓冲（超长截断）。 */
typedef struct {
    char *buf;
    uint32_t cap;
    uint32_t len;
    int truncated;
} ThrowSink;

static int throw_sink(void *ctx, const char *s, uint32_t n) {
    ThrowSink *b = (ThrowSink *)ctx;
    uint32_t room = b->cap - 1u - b->len;
    if (n > room) {
        n = room;
        b->truncated = 1;
    }
    for (uint32_t i = 0; i < n; i++) {
        b->buf[b->len++] = s[i];
    }
    return 0;
}

/* 截断点可能落在 UTF-8 字符中间：退回到完整的字符边界，避免半个汉字。 */
static uint32_t utf8_trim_tail(const char *buf, uint32_t len) {
    uint32_t run = 0;
    uint32_t p = len;
    while (p > 0 && run < 3 && ((uint8_t)buf[p - 1] & 0xC0) == 0x80) {
        p--;
        run++;
    }
    if (p > 0) {
        uint8_t c = (uint8_t)buf[p - 1];
        uint32_t need = 1;
        if (c >= 0xF0) {
            need = 4;
        } else if (c >= 0xE0) {
            need = 3;
        } else if (c >= 0xC0) {
            need = 2;
        }
        if (run + 1u < need) {
            return p - 1u; /* 头字节的后续被截掉了，整字符丢掉 */
        }
    }
    return len;
}

JM_HOT static uint16_t rd16(const uint8_t *p) {
    return (uint16_t)((uint16_t)p[0] | ((uint16_t)p[1] << 8));
}
JM_HOT static uint32_t rd32(const uint8_t *p) {
    return (uint32_t)p[0] | ((uint32_t)p[1] << 8) | ((uint32_t)p[2] << 16) |
           ((uint32_t)p[3] << 24);
}

JM_HOT static const uint8_t *const_entry(JmState *st, uint8_t i) {
    return st->base + st->const_start + (uint32_t)i * 8u;
}
JM_HOT static const uint8_t *code_entry(JmState *st, uint8_t i) {
    return st->base + st->code_start + (uint32_t)i * 10u;
}

/* 代码对象 i 的捕获表起始偏移（捕获表紧跟在全部代码表项之后）。 */
static uint32_t cap_offset(JmState *st, uint8_t i) {
    uint32_t off = st->code_start + (uint32_t)st->ncodes * 10u;
    for (uint8_t k = 0; k < i; k++) {
        off += (uint32_t)code_entry(st, k)[8] * 2u;
    }
    return off;
}
JM_HOT static const char *name_at(JmState *st, uint8_t i) {
    uint16_t off = rd16(st->base + st->name_start + (uint32_t)i * 2u);
    return (const char *)(st->base + off);
}

/* 类记录：10 B，偏移都相对 class_start。
 * [0]=name_idx [1]=nfields [2]=nmethods [3]=init_code [4..5]=fields_off [6..7]=methods_off [8]=parent_idx */
static const uint8_t *class_entry(JmState *st, uint8_t i) {
    return st->base + st->class_start + (uint32_t)i * 10u;
}

/* 按名字表下标查字段槽位；返回 -1 表示没有。字段数组已在编译期按父链扁平化。 */
JM_HOT static int class_field_slot(JmState *st, uint8_t ci, uint8_t ni) {
    const uint8_t *e = class_entry(st, ci);
    uint32_t off = st->class_start + rd16(e + 4);
    for (uint8_t k = 0; k < e[1]; k++) {
        if (st->base[off + k] == ni) {
            return (int)k;
        }
    }
    return -1;
}

/* 按名字表下标查方法代码对象下标；沿父链上溯，子类同名方法优先（覆写）。 */
JM_HOT static int class_method_code(JmState *st, uint8_t ci, uint8_t ni) {
    uint8_t hops = 0;
    while (ci != 0xFF) {
        const uint8_t *e = class_entry(st, ci);
        uint32_t off = st->class_start + rd16(e + 6);
        for (uint8_t k = 0; k < e[2]; k++) {
            const uint8_t *m = st->base + off + (uint32_t)k * 2u;
            if (m[0] == ni) {
                return (int)m[1];
            }
        }
        if (hops++ >= st->nclasses) {
            return -1;
        }
        ci = e[8];
    }
    return -1;
}

/* 实例的类是否等于目标类或是它的子孙（构造链沿父类上溯）。 */
static int class_is_a(JmState *st, uint8_t ci, uint8_t target) {
    uint8_t hops = 0;
    while (ci != 0xFF) {
        if (ci == target) {
            return 1;
        }
        if (hops++ >= st->nclasses) {
            return 0;
        }
        ci = class_entry(st, ci)[8];
    }
    return 0;
}

JM_HOT static int load_const(JmState *st, uint8_t idx, JmValue *out) {
    if (idx >= st->nconsts) {
        return jm_fail(st, E_CONST, "常量下标越界");
    }
    const uint8_t *e = const_entry(st, idx);
    switch (e[0]) {
    case K_INT: {
        int32_t v = (int32_t)rd32(e + 4);
        if (v < JM_INT_MIN || v > JM_INT_MAX) {
            return jm_fail(st, E_CONST, "整数常量超出 29 位");
        }
        *out = jm_v_int(v);
        return 0;
    }
    case K_STR: {
        if (st->const_cache[idx] != JM_UNDEF) {
            *out = st->const_cache[idx];
            jm_retain_fast(*out);
            return 0;
        }
        uint16_t len = rd16(e + 2);
        uint32_t off = rd32(e + 4);
        if (off + len > st->len) {
            return jm_fail(st, E_FILE, "字符串常量越界");
        }
        JmValue v;
        if (jm_str_new(st, (const char *)(st->base + off), len, &v)) {
            return -1;
        }
        st->const_cache[idx] = v; /* 缓存持有一份 */
        jm_retain_fast(v);
        *out = v;
        return 0;
    }
    case K_DEC: {
        if (st->const_cache[idx] != JM_UNDEF) {
            *out = st->const_cache[idx];
            jm_retain_fast(*out);
            return 0;
        }
        int32_t raw = (int32_t)rd32(e + 4);
        if (raw < JM_DEC_RAW_MIN || raw > JM_DEC_RAW_MAX) {
            return jm_fail(st, E_CONST, "小数常量超出 Q12 值域");
        }
        JmValue v;
        if (jm_dec_new(st, raw, &v)) {
            return -1;
        }
        st->const_cache[idx] = v;
        jm_retain_fast(v);
        *out = v;
        return 0;
    }
    case K_NIL:
        *out = JM_NIL;
        return 0;
    case K_TRUE:
        *out = JM_TRUE;
        return 0;
    case K_FALSE:
        *out = JM_FALSE;
        return 0;
    default:
        return jm_fail(st, E_CONST, "未知常量种类");
    }
}

JM_HOT int jm_truthy(JmValue v) {
    switch (JM_TAG(v)) {
    case JM_TAG_INT:
        return jm_int(v) != 0;
    case JM_TAG_NIL:
    case JM_TAG_FALSE:
    case JM_TAG_UNDEF:
        return 0;
    case JM_TAG_TRUE:
    case JM_TAG_FUNC:
    case JM_TAG_BUILTIN:
        return 1;
    case JM_TAG_HEAP: {
        JmObj *o = jm_obj(v);
        switch (o->type) {
        case JM_T_STR:
            return ((JmStr *)o)->len != 0;
        case JM_T_LIST:
            return ((JmList *)o)->len != 0;
        case JM_T_DICT:
            return ((JmDict *)o)->len != 0;
        case JM_T_RANGE:
            return ((JmRange *)o)->len != 0;
        case JM_T_DEC:
            return ((JmDec *)o)->raw != 0;
        default:
            return 1;
        }
    }
    default:
        return 1;
    }
}

JM_HOT int jm_equal(JmValue a, JmValue b) {
    uint8_t ta = JM_TAG(a), tb = JM_TAG(b);
    if (ta == JM_TAG_INT && tb == JM_TAG_INT) {
        return jm_int(a) == jm_int(b);
    }
    /* 整数与小数按数值比较：整数 × 4096 对齐到 Q12。 */
    if (ta == JM_TAG_INT && jm_is_dec(b)) {
        return (int64_t)jm_int(a) * JM_DEC_SCALE == (int64_t)jm_dec_raw(b);
    }
    if (tb == JM_TAG_INT && jm_is_dec(a)) {
        return (int64_t)jm_int(b) * JM_DEC_SCALE == (int64_t)jm_dec_raw(a);
    }
    if (ta != tb) {
        return 0;
    }
    switch (ta) {
    case JM_TAG_NIL:
    case JM_TAG_FALSE:
    case JM_TAG_TRUE:
    case JM_TAG_UNDEF:
        return 1;
    case JM_TAG_FUNC:
    case JM_TAG_BUILTIN:
        return JM_PAYLOAD(a) == JM_PAYLOAD(b);
    case JM_TAG_HEAP: {
        if (a == b) {
            return 1;
        }
        JmObj *oa = jm_obj(a);
        JmObj *ob = jm_obj(b);
        if (oa->type != ob->type) {
            return 0;
        }
        if (oa->type == JM_T_STR) {
            JmStr *sa = (JmStr *)oa;
            JmStr *sb = (JmStr *)ob;
            return sa->len == sb->len &&
                   (sa->len == 0 || memcmp(sa->data, sb->data, sa->len) == 0);
        }
        if (oa->type == JM_T_BYTES) {
            JmBytes *ba = (JmBytes *)oa;
            JmBytes *bb = (JmBytes *)ob;
            return ba->len == bb->len &&
                   (ba->len == 0 || memcmp(ba->data, bb->data, ba->len) == 0);
        }
        if (oa->type == JM_T_DEC && ob->type == JM_T_DEC) {
            return ((JmDec *)oa)->raw == ((JmDec *)ob)->raw;
        }
        if (oa->type == JM_T_LIST) {
            JmList *la = (JmList *)oa;
            JmList *lb = (JmList *)ob;
            if (la->len != lb->len) {
                return 0;
            }
            for (uint32_t i = 0; i < la->len; i++) {
                if (!jm_equal(la->items[i], lb->items[i])) {
                    return 0;
                }
            }
            return 1;
        }
        return 0;
    }
    default:
        return 0;
    }
}

int jm_type_name(JmValue v, const char **name) {
    switch (JM_TAG(v)) {
    case JM_TAG_INT:
        *name = "整数";
        return 0;
    case JM_TAG_NIL:
        *name = "空";
        return 0;
    case JM_TAG_FALSE:
    case JM_TAG_TRUE:
        *name = "布尔";
        return 0;
    case JM_TAG_FUNC:
    case JM_TAG_BUILTIN:
        *name = "函数";
        return 0;
    case JM_TAG_UNDEF:
        *name = "未定义";
        return 0;
    case JM_TAG_HEAP: {
        JmObj *o = jm_obj(v);
        switch (o->type) {
        case JM_T_STR:
            *name = "文本";
            return 0;
        case JM_T_LIST:
            *name = "列表";
            return 0;
        case JM_T_DICT:
            *name = "字典";
            return 0;
        case JM_T_RANGE:
            *name = "范围";
            return 0;
        case JM_T_ITER:
            *name = "迭代器";
            return 0;
        case JM_T_DEC:
            *name = "小数";
            return 0;
        case JM_T_CLOSURE:
            *name = "函数";
            return 0;
        case JM_T_INSTANCE:
            *name = "实例";
            return 0;
        case JM_T_SET:
            *name = "集合";
            return 0;
        case JM_T_BYTES:
            *name = "字节";
            return 0;
        default:
            *name = "对象";
            return 0;
        }
    }
    default:
        *name = "对象";
        return 0;
    }
}

static int int_range_ok(int64_t v) {
    return v >= JM_INT_MIN && v <= JM_INT_MAX;
}

/* 数值统一取 Q12 raw：整数 × 4096，小数直接取 raw。 */
static int num_raw(JmValue v, int64_t *raw) {
    if (JM_TAG(v) == JM_TAG_INT) {
        *raw = (int64_t)jm_int(v) * JM_DEC_SCALE;
        return 1;
    }
    if (jm_is_dec(v)) {
        *raw = (int64_t)jm_dec_raw(v);
        return 1;
    }
    return 0;
}

static int dec_raw_ok(int64_t raw) {
    return raw >= JM_DEC_RAW_MIN && raw <= JM_DEC_RAW_MAX;
}

/* 四舍五入（远离零），d 必须为正。 */
static int64_t round_div(int64_t n, int64_t d) {
    if (n >= 0) {
        return (n + d / 2) / d;
    }
    return -(((-n) + d / 2) / d);
}

static int64_t floor_div64(int64_t a, int64_t b) {
    int64_t q = a / b;
    int64_t m = a % b;
    if (m != 0 && ((m < 0) != (b < 0))) {
        q--;
    }
    return q;
}

/* 64 位乘法：先判断是否越界，避免 C 的有符号乘法回绕。
 * a、b 的绝对值都远小于 INT64_MAX；预留舍入用的半个除数。 */
static int mul_guard(int64_t a, int64_t b, int64_t *out) {
    if (a == 0 || b == 0) {
        *out = 0;
        return 1;
    }
    int64_t aa = a < 0 ? -a : a;
    int64_t bb = b < 0 ? -b : b;
    if (aa > (INT64_MAX - JM_DEC_SCALE / 2) / bb) {
        return 0;
    }
    *out = a * b;
    return 1;
}

static int dec_result(JmState *st, int64_t raw, JmValue *out) {
    if (!dec_raw_ok(raw)) {
        return jm_fail(st, E_OVERFLOW, "小数溢出（Q12 值域约 ±524288）");
    }
    return jm_dec_new(st, (int32_t)raw, out);
}

JM_HOT int jm_binop(JmState *st, uint8_t sub, JmValue l, JmValue r, JmValue *out) {
    /* 位运算只接受整数：提前拦下，避免落进小数路径。 */
    if (sub >= BIN_BAND && sub <= BIN_SHR) {
        if (JM_TAG(l) != JM_TAG_INT || JM_TAG(r) != JM_TAG_INT) {
            return jm_fail(st, E_TYPE, "位运算只接受整数（小数、文本、容器都不行）");
        }
    }
    if (JM_TAG(l) == JM_TAG_INT && JM_TAG(r) == JM_TAG_INT) {
        int64_t a = jm_int(l);
        int64_t b = jm_int(r);
        int64_t res = 0;
        switch (sub) {
        case BIN_ADD:
            res = a + b;
            break;
        case BIN_SUB:
            res = a - b;
            break;
        case BIN_MUL:
            res = a * b;
            break;
        case BIN_DIV:
            if (b == 0) {
                return jm_fail(st, E_ZERO_DIV, "除以零");
            }
            if (a % b != 0) {
                return jm_fail(st, E_DIV_NONINT,
                               "整数真除法结果不是整数；改用 // 或写成小数（如 3300.0）");
            }
            res = a / b;
            break;
        case BIN_FLOORDIV: {
            if (b == 0) {
                return jm_fail(st, E_ZERO_DIV, "除以零");
            }
            int64_t q = a / b;
            int64_t m = a % b;
            if (m != 0 && ((m < 0) != (b < 0))) {
                q--;
            }
            res = q;
            break;
        }
        case BIN_MOD: {
            if (b == 0) {
                return jm_fail(st, E_ZERO_MOD, "取模零");
            }
            int64_t m = a % b;
            if (m != 0 && ((m < 0) != (b < 0))) {
                m += b;
            }
            res = m;
            break;
        }
        case BIN_POW: {
            if (b < 0) {
                return jm_fail(st, E_POW, "幂指数不能是负数");
            }
            res = 1;
            for (int64_t i = 0; i < b; i++) {
                res *= a;
                if (!int_range_ok(res)) {
                    return jm_fail(st, E_OVERFLOW, "整数溢出");
                }
            }
            break;
        }
        case BIN_BAND:
            res = a & b;
            break;
        case BIN_BOR:
            res = a | b;
            break;
        case BIN_BXOR:
            res = a ^ b;
            break;
        case BIN_SHL: {
            if (b < 0 || b >= 32) {
                return jm_fail(st, E_TYPE, "移位次数必须是 0..31 的整数");
            }
            uint32_t ur = ((uint32_t)(int32_t)a) << (uint32_t)b;
            res = (int64_t)(int32_t)ur;
            break;
        }
        case BIN_SHR: {
            if (b < 0 || b >= 32) {
                return jm_fail(st, E_TYPE, "移位次数必须是 0..31 的整数");
            }
            int32_t sa = (int32_t)a;
            uint32_t sh = (uint32_t)b;
            /* 算术右移：负数高位补 1，不依赖编译器对有符号右移的实现定义行为。 */
            if (sa < 0) {
                res = (int64_t)(int32_t)(~(((uint32_t)(~sa)) >> sh));
            } else {
                res = (int64_t)((uint32_t)sa >> sh);
            }
            break;
        }
        default:
            return jm_fail(st, E_TYPE, "未知运算");
        }
        if (!int_range_ok(res)) {
            return jm_fail(st, E_OVERFLOW, "整数溢出");
        }
        *out = jm_v_int((int32_t)res);
        return 0;
    }

    /* 小数路径：任一操作数是小数，结果按 Q12 计算（/ 不再要求整除）。 */
    {
        int64_t A = 0, B = 0;
        if ((jm_is_dec(l) || jm_is_dec(r)) && num_raw(l, &A) && num_raw(r, &B)) {
            int64_t raw = 0;
            switch (sub) {
            case BIN_ADD:
                raw = A + B;
                break;
            case BIN_SUB:
                raw = A - B;
                break;
            case BIN_MUL: {
                int64_t prod;
                if (!mul_guard(A, B, &prod)) {
                    return jm_fail(st, E_OVERFLOW, "小数溢出（Q12 值域约 ±524288）");
                }
                raw = round_div(prod, JM_DEC_SCALE);
                break;
            }
            case BIN_DIV: {
                if (B == 0) {
                    return jm_fail(st, E_ZERO_DIV, "除以零");
                }
                int64_t n = A * JM_DEC_SCALE;
                int64_t d = B;
                if (d < 0) {
                    d = -d;
                    n = -n;
                }
                raw = round_div(n, d);
                break;
            }
            case BIN_FLOORDIV: {
                if (B == 0) {
                    return jm_fail(st, E_ZERO_DIV, "除以零");
                }
                int64_t q = floor_div64(A, B);
                if (!int_range_ok(q)) {
                    return jm_fail(st, E_OVERFLOW, "整数溢出");
                }
                *out = jm_v_int((int32_t)q);
                return 0;
            }
            case BIN_MOD: {
                if (B == 0) {
                    return jm_fail(st, E_ZERO_MOD, "取模零");
                }
                int64_t q = floor_div64(A, B);
                raw = A - B * q;
                break;
            }
            case BIN_POW: {
                int64_t e;
                if (JM_TAG(r) == JM_TAG_INT) {
                    e = jm_int(r);
                } else if (jm_is_dec(r) && jm_dec_raw(r) % JM_DEC_SCALE == 0) {
                    e = jm_dec_raw(r) / JM_DEC_SCALE;
                } else {
                    return jm_fail(st, E_POW, "幂指数必须是整数");
                }
                if (e < 0) {
                    return jm_fail(st, E_POW, "幂指数不能是负数");
                }
                int64_t acc = JM_DEC_SCALE; /* 1.0 */
                for (int64_t i = 0; i < e; i++) {
                    int64_t prod;
                    if (!mul_guard(acc, A, &prod)) {
                        return jm_fail(st, E_OVERFLOW, "小数溢出");
                    }
                    acc = round_div(prod, JM_DEC_SCALE);
                    if (!dec_raw_ok(acc)) {
                        return jm_fail(st, E_OVERFLOW, "小数溢出");
                    }
                }
                raw = acc;
                break;
            }
            default:
                return jm_fail(st, E_TYPE, "未知运算");
            }
            return dec_result(st, raw, out);
        }
    }

    if (sub == BIN_ADD && JM_TAG(l) == JM_TAG_HEAP && JM_TAG(r) == JM_TAG_HEAP) {
        JmObj *oa = jm_obj(l);
        JmObj *ob = jm_obj(r);
        if (oa->type == JM_T_STR && ob->type == JM_T_STR) {
            JmStr *sa = (JmStr *)oa;
            JmStr *sb = (JmStr *)ob;
            JmStr *res = jm_str_new_obj(NULL, sa->len + sb->len);
            if (!res) {
                return jm_fail(st, E_OOM, "拼接文本失败");
            }
            memcpy(res->data, sa->data, sa->len);
            memcpy(res->data + sa->len, sb->data, sb->len);
            *out = jm_heap_value(res);
            return 0;
        }
        if (oa->type == JM_T_BYTES && ob->type == JM_T_BYTES) {
            JmBytes *ba = (JmBytes *)oa;
            JmBytes *bb = (JmBytes *)ob;
            JmBytes *res = jm_bytes_new_obj(NULL, ba->len + bb->len);
            if (!res) {
                return jm_fail(st, E_OOM, "拼接字节失败");
            }
            memcpy(res->data, ba->data, ba->len);
            memcpy(res->data + ba->len, bb->data, bb->len);
            *out = jm_heap_value(res);
            return 0;
        }
        if (oa->type == JM_T_LIST && ob->type == JM_T_LIST) {
            JmList *la = (JmList *)oa;
            JmList *lb = (JmList *)ob;
            JmList *res = jm_list_new_obj();
            if (!res) {
                return jm_fail(st, E_OOM, "拼接列表失败");
            }
            JmValue lv = jm_heap_value(res);
            if (jm_list_reserve(st, res, la->len + lb->len)) {
                jm_release_fast(lv);
                return -1;
            }
            for (uint32_t i = 0; i < la->len; i++) {
                res->items[i] = la->items[i];
                jm_retain_fast(la->items[i]);
            }
            for (uint32_t i = 0; i < lb->len; i++) {
                res->items[la->len + i] = lb->items[i];
                jm_retain_fast(lb->items[i]);
            }
            res->len = la->len + lb->len;
            *out = lv;
            return 0;
        }
    }
    return jm_fail(st, E_TYPE, "类型不支持该运算");
}

JM_HOT int jm_compare(JmState *st, uint8_t sub, JmValue l, JmValue r, JmValue *out) {
    if (sub == CMP_EQ || sub == CMP_NE) {
        int eq = jm_equal(l, r);
        *out = jm_v_bool(sub == CMP_EQ ? eq : !eq);
        return 0;
    }
    if (JM_TAG(l) == JM_TAG_INT && JM_TAG(r) == JM_TAG_INT) {
        int32_t a = jm_int(l), b = jm_int(r);
        switch (sub) {
        case CMP_LT:
            *out = jm_v_bool(a < b);
            return 0;
        case CMP_GT:
            *out = jm_v_bool(a > b);
            return 0;
        case CMP_LE:
            *out = jm_v_bool(a <= b);
            return 0;
        case CMP_GE:
            *out = jm_v_bool(a >= b);
            return 0;
        }
    }
    {
        int64_t A = 0, B = 0;
        if ((jm_is_dec(l) || jm_is_dec(r)) && num_raw(l, &A) && num_raw(r, &B)) {
            switch (sub) {
            case CMP_LT:
                *out = jm_v_bool(A < B);
                return 0;
            case CMP_GT:
                *out = jm_v_bool(A > B);
                return 0;
            case CMP_LE:
                *out = jm_v_bool(A <= B);
                return 0;
            case CMP_GE:
                *out = jm_v_bool(A >= B);
                return 0;
            }
        }
    }
    if (JM_TAG(l) == JM_TAG_HEAP && JM_TAG(r) == JM_TAG_HEAP) {
        JmObj *oa = jm_obj(l);
        JmObj *ob = jm_obj(r);
        if (oa->type == JM_T_STR && ob->type == JM_T_STR) {
            JmStr *sa = (JmStr *)oa;
            JmStr *sb = (JmStr *)ob;
            uint32_t n = sa->len < sb->len ? sa->len : sb->len;
            int c = n ? memcmp(sa->data, sb->data, n) : 0;
            if (c == 0) {
                if (sa->len < sb->len) c = -1;
                else if (sa->len > sb->len) c = 1;
            }
            switch (sub) {
            case CMP_LT:
                *out = jm_v_bool(c < 0);
                return 0;
            case CMP_GT:
                *out = jm_v_bool(c > 0);
                return 0;
            case CMP_LE:
                *out = jm_v_bool(c <= 0);
                return 0;
            case CMP_GE:
                *out = jm_v_bool(c >= 0);
                return 0;
            }
        }
    }
    return jm_fail(st, E_TYPE, "类型不支持比较");
}

static uint32_t utf8_next(const uint8_t *s, uint32_t len, uint32_t pos) {
    if (pos >= len) {
        return pos;
    }
    uint8_t c = s[pos];
    uint32_t n = 1;
    if ((c & 0x80) == 0) {
        n = 1;
    } else if ((c & 0xE0) == 0xC0) {
        n = 2;
    } else if ((c & 0xF0) == 0xE0) {
        n = 3;
    } else if ((c & 0xF8) == 0xF0) {
        n = 4;
    }
    if (pos + n > len) {
        return len;
    }
    return pos + n;
}

static uint32_t utf8_count(const uint8_t *s, uint32_t len) {
    uint32_t i = 0, n = 0;
    while (i < len) {
        i = utf8_next(s, len, i);
        n++;
    }
    return n;
}

static int dict_find(JmDict *d, JmValue key, uint32_t *idx) {
    for (uint32_t i = 0; i < d->len; i++) {
        if (jm_equal(d->entries[i].key, key)) {
            *idx = i;
            return 1;
        }
    }
    return 0;
}

JM_HOT int jm_getitem(JmState *st, JmValue obj, JmValue idx, JmValue *out) {
    if (JM_TAG(obj) != JM_TAG_HEAP) {
        return jm_fail(st, E_INDEX_TYPE, "这个值不能取下标");
    }
    JmObj *o = jm_obj(obj);
    if (o->type == JM_T_LIST) {
        if (JM_TAG(idx) != JM_TAG_INT) {
            return jm_fail(st, E_INDEX_TYPE, "列表下标必须是整数");
        }
        JmList *l = (JmList *)o;
        int32_t i = jm_int(idx);
        if (i < 0) {
            i += (int32_t)l->len;
        }
        if (i < 0 || (uint32_t)i >= l->len) {
            return jm_fail(st, E_INDEX, "列表下标越界");
        }
        *out = l->items[i];
        jm_retain_fast(*out);
        return 0;
    }
    if (o->type == JM_T_STR) {
        if (JM_TAG(idx) != JM_TAG_INT) {
            return jm_fail(st, E_INDEX_TYPE, "文本下标必须是整数");
        }
        JmStr *s = (JmStr *)o;
        int32_t i = jm_int(idx);
        if (i < 0) {
            i += (int32_t)utf8_count(s->data, s->len);
        }
        if (i < 0) {
            return jm_fail(st, E_INDEX, "文本下标越界");
        }
        uint32_t pos = 0;
        for (int32_t k = 0; k < i; k++) {
            if (pos >= s->len) {
                return jm_fail(st, E_INDEX, "文本下标越界");
            }
            pos = utf8_next(s->data, s->len, pos);
        }
        if (pos >= s->len) {
            return jm_fail(st, E_INDEX, "文本下标越界");
        }
        uint32_t end = utf8_next(s->data, s->len, pos);
        return jm_str_new(st, (const char *)(s->data + pos), end - pos, out);
    }
    if (o->type == JM_T_DICT) {
        uint32_t at;
        if (dict_find((JmDict *)o, idx, &at)) {
            *out = ((JmDict *)o)->entries[at].val;
            jm_retain_fast(*out);
            return 0;
        }
        return jm_fail(st, E_INDEX, "字典里没有这个键");
    }
    if (o->type == JM_T_RANGE) {
        if (JM_TAG(idx) != JM_TAG_INT) {
            return jm_fail(st, E_INDEX_TYPE, "范围下标必须是整数");
        }
        JmRange *r = (JmRange *)o;
        int32_t i = jm_int(idx);
        if (i < 0) {
            i += (int32_t)r->len;
        }
        if (i < 0 || (uint32_t)i >= r->len) {
            return jm_fail(st, E_INDEX, "范围下标越界");
        }
        int64_t v = (int64_t)r->start + (int64_t)r->step * i;
        if (!int_range_ok(v)) {
            return jm_fail(st, E_OVERFLOW, "范围取值溢出");
        }
        *out = jm_v_int((int32_t)v);
        return 0;
    }
    return jm_fail(st, E_INDEX_TYPE, "这个值不能取下标");
}

JM_HOT int jm_setitem(JmState *st, JmValue obj, JmValue idx, JmValue val) {
    if (JM_TAG(obj) != JM_TAG_HEAP) {
        return jm_fail(st, E_INDEX_TYPE, "这个值不能写入下标");
    }
    JmObj *o = jm_obj(obj);
    if (o->type == JM_T_LIST) {
        if (JM_TAG(idx) != JM_TAG_INT) {
            return jm_fail(st, E_INDEX_TYPE, "列表下标必须是整数");
        }
        JmList *l = (JmList *)o;
        int32_t i = jm_int(idx);
        if (i < 0) {
            i += (int32_t)l->len;
        }
        if (i < 0 || (uint32_t)i >= l->len) {
            return jm_fail(st, E_INDEX, "列表下标越界");
        }
        jm_release_fast(l->items[i]);
        l->items[i] = val;
        return 0;
    }
    if (o->type == JM_T_DICT) {
        return jm_dict_set(st, (JmDict *)o, idx, val);
    }
    return jm_fail(st, E_TYPE, "文本/范围不能写入");
}

JM_HOT int jm_iter_new(JmState *st, JmValue obj, JmValue *out) {
    if (JM_TAG(obj) != JM_TAG_HEAP) {
        return jm_fail(st, E_NOT_ITER, "这个值不能遍历");
    }
    JmObj *o = jm_obj(obj);
    uint32_t kind;
    switch (o->type) {
    case JM_T_LIST:
        kind = 0;
        break;
    case JM_T_STR:
        kind = 1;
        break;
    case JM_T_DICT:
        kind = 2;
        break;
    case JM_T_RANGE:
        kind = 3;
        break;
    case JM_T_SET:
        kind = 4;
        break;
    case JM_T_BYTES:
        kind = 5;
        break;
    default:
        return jm_fail(st, E_NOT_ITER, "这个值不能遍历");
    }
    JmIter *it = jm_iter_new_obj(obj, kind);
    if (!it) {
        return jm_fail(st, E_OOM, "创建迭代器失败");
    }
    *out = jm_heap_value(it);
    return 0;
}

JM_HOT int jm_iter_next(JmState *st, JmValue iter, int *done, JmValue *out) {
    if (JM_TAG(iter) != JM_TAG_HEAP || jm_obj(iter)->type != JM_T_ITER) {
        return jm_fail(st, E_ITER, "不是迭代器");
    }
    JmIter *it = (JmIter *)jm_obj(iter);
    JmValue c = it->container;
    JmObj *o = jm_obj(c);
    *done = 0;
    switch (it->kind) {
    case 0: {
        JmList *l = (JmList *)o;
        if (it->idx >= l->len) {
            *done = 1;
            return 0;
        }
        *out = l->items[it->idx++];
        jm_retain_fast(*out);
        return 0;
    }
    case 1: {
        JmStr *s = (JmStr *)o;
        if (it->idx >= s->len) {
            *done = 1;
            return 0;
        }
        uint32_t end = utf8_next(s->data, s->len, it->idx);
        uint32_t start = it->idx;
        it->idx = end;
        return jm_str_new(st, (const char *)(s->data + start), end - start, out);
    }
    case 2: {
        JmDict *d = (JmDict *)o;
        if (it->idx >= d->len) {
            *done = 1;
            return 0;
        }
        *out = d->entries[it->idx++].key;
        jm_retain_fast(*out);
        return 0;
    }
    case 3: {
        JmRange *r = (JmRange *)o;
        if (it->idx >= r->len) {
            *done = 1;
            return 0;
        }
        int64_t v = (int64_t)r->start + (int64_t)r->step * (int64_t)it->idx;
        it->idx++;
        if (!int_range_ok(v)) {
            return jm_fail(st, E_OVERFLOW, "范围取值溢出");
        }
        *out = jm_v_int((int32_t)v);
        return 0;
    }
    case 4: {
        JmSet *s = (JmSet *)o;
        if (it->idx >= s->len) {
            *done = 1;
            return 0;
        }
        *out = s->items[it->idx++];
        jm_retain_fast(*out);
        return 0;
    }
    case 5: {
        JmBytes *b = (JmBytes *)o;
        if (it->idx >= b->len) {
            *done = 1;
            return 0;
        }
        *out = jm_v_int((int32_t)b->data[it->idx++]);
        return 0;
    }
    default:
        return jm_fail(st, E_ITER, "未知迭代器");
    }
}

/* ---------------- 绿色任务调度 ---------------- */

/* 切到任务 t：把解释器在用的三个栈切片与 sp/fp/tp 换成 t 的。 */
static void jm_green_swap_in(JmState *st, uint8_t t) {
    JmGreenTask *g = &st->tasks[t];
    st->current = t;
    st->stack = g->stack;
    st->stack_cap = g->stack_cap;
    st->frames = g->frames;
    st->frames_cap = g->frames_cap;
    st->tries = g->tries;
    st->tries_cap = g->tries_cap;
    st->sp = (int)g->sp;
    st->fp = (int)g->fp;
    st->tp = (int)g->tp;
}

/* 从当前任务切走：把 sp/fp/tp 存回任务槽。 */
static void jm_green_swap_out(JmState *st) {
    JmGreenTask *g = &st->tasks[st->current];
    g->sp = (uint16_t)st->sp;
    g->fp = (uint8_t)st->fp;
    g->tp = (uint8_t)st->tp;
}

static int jm_green_any_ready(JmState *st, uint8_t except) {
    for (uint8_t t = 0; t < st->ntask; t++) {
        if (t != except && st->tasks[t].state == JM_TASK_READY) {
            return 1;
        }
    }
    return 0;
}

/* 选下一个可运行任务：从 current+1 起按槽位轮转。没有就绪任务时，
 * 让 vm 睡到最近一个睡眠任务的唤醒点，再重新扫描；返回 -1 表示无法推进。 */
static int jm_green_pick(JmState *st) {
    for (;;) {
        if (st->tasks[0].state == JM_TASK_DEAD) {
            return -1;
        }
        for (uint8_t k = 1; k <= st->ntask; k++) {
            uint8_t t = (uint8_t)((st->current + k) % st->ntask);
            if (st->tasks[t].state == JM_TASK_READY) {
                st->tasks[t].state = JM_TASK_RUNNING;
                return (int)t;
            }
        }
        uint32_t now = jm_port_millis();
        int have = 0;
        uint32_t best = 0;
        for (uint8_t t = 0; t < st->ntask; t++) {
            JmGreenTask *g = &st->tasks[t];
            if (g->state != JM_TASK_SLEEPING) {
                continue;
            }
            if (!have || (int32_t)(g->wake_tick - best) < 0) {
                best = g->wake_tick;
                have = 1;
            }
        }
        if (!have) {
            return -1;
        }
        int32_t wait = (int32_t)(best - now);
        if (wait > 0) {
            jm_port_sleep_ms((uint32_t)wait);
        }
        now = jm_port_millis();
        for (uint8_t t = 0; t < st->ntask; t++) {
            JmGreenTask *g = &st->tasks[t];
            if (g->state == JM_TASK_SLEEPING && (int32_t)(g->wake_tick - now) <= 0) {
                g->state = JM_TASK_READY;
            }
        }
    }
}

/* 建一帧：普通调用与任务体共用。cl 非空时填捕获槽。
 * `pce` 回传该代码对象的表项，调用方不必再查一次（LI066）。 */
static int jm_green_push_frame(JmState *st, uint8_t idx, uint8_t argc,
                               JmClosure *cl, const uint8_t **pce) {
    if (idx >= st->ncodes) {
        return jm_fail(st, E_CODE, "代码对象越界");
    }
    const uint8_t *nce = code_entry(st, idx);
    if (pce) {
        *pce = nce;
    }
    uint8_t nparams = nce[5];
    uint8_t nl = nce[6];
    if (argc != nparams) {
        return jm_fail(st, E_ARGC, "实参个数与形参不符");
    }
    if (cl) {
        if (nce[8] != cl->ncap) {
            return jm_fail(st, E_CODE, "闭包捕获数与代码对象不符");
        }
        uint32_t capoff = cap_offset(st, idx);
        for (uint8_t k = 0; k < nce[8]; k++, capoff += 2u) {
            uint8_t cslot = st->base[capoff + 1];
            if (cslot < nparams || cslot >= nl) {
                return jm_fail(st, E_CODE, "闭包捕获槽越界");
            }
        }
    }
    if (st->fp + 1 >= (int)st->frames_cap) {
        return jm_fail(st, E_FRAMES, "调用层数太深");
    }
    st->fp++;
    JmFrame *nf = &st->frames[st->fp];
    nf->code_idx = idx;
    nf->ip = 0;
    nf->base = (uint16_t)(st->sp - argc);
    for (uint8_t i = nparams; i < nl; i++) {
        if (st->sp >= (int)st->stack_cap) {
            return jm_fail(st, E_STACK, st->current ? "任务值栈溢出" : "值栈溢出");
        }
        st->stack[st->sp++] = JM_UNDEF;
    }
    if (cl) {
        uint32_t capoff = cap_offset(st, idx);
        for (uint8_t k = 0; k < cl->ncap; k++, capoff += 2u) {
            JmValue cv = cl->caps[k];
            jm_retain_fast(cv);
            st->stack[nf->base + st->base[capoff + 1]] = cv;
        }
    }
    JM_HW_NOTE(st);
    return 0;
}

JM_HOT int jm_execute(JmState *st) {
    uint8_t cur_code = 0;
#if defined(JM_HOST_DEBUG) || JM_DEBUG_HOOKS
    uint16_t cur_ip = 0;
#endif

#define VM_FAIL(code_, detail_)                                                    \
    do {                                                                           \
        st->err.code_idx = cur_code;                                               \
        st->err.ip = (uint16_t)(ip - 1); /* 指令起点附近，供调试段映射到行 */        \
        jm_fail(st, (code_), (detail_));                                           \
        goto fault;                                                                \
    } while (0)
/* LI073：未定义名字可能是「规格里有、这块板没登记」的原生函数，交给 native 层区分。 */
#define VM_FAIL_NAME(name_)                                                        \
    do {                                                                           \
        st->err.code_idx = cur_code;                                               \
        st->err.ip = (uint16_t)(ip - 1);                                           \
        jm_native_undefined(st, (name_));                                          \
        goto fault;                                                                \
    } while (0)
#define PUSH_V(v_)                                                                 \
    do {                                                                           \
        if (st->sp >= (int)st->stack_cap) {                                        \
            VM_FAIL(E_STACK, st->current ? "任务值栈溢出" : "值栈溢出");             \
        }                                                                          \
        st->stack[st->sp++] = (v_);                                                \
        JM_HW_NOTE(st);                                                            \
    } while (0)
#define POP_V(dst_)                                                                \
    do {                                                                           \
        if (st->sp < 1) {                                                          \
            VM_FAIL(E_UNDERFLOW, "值栈下溢");                                       \
        }                                                                          \
        (dst_) = st->stack[--st->sp];                                              \
    } while (0)

    uint16_t ip = 0;

#if JM_THREADED
    /* 一次性建好 256 项派发表：操作码是 1 字节，用 256 项免掉每次越界判断，
     * 热指令指向各自标签，其余（含非法值）统一进 L_slow。占 1 KB 静态 RAM。 */
    static void *s_disp[256];
    static int s_disp_ready;
    if (!s_disp_ready) {
        for (int i = 0; i < 256; i++) {
            s_disp[i] = &&L_slow;
        }
        s_disp[OP_CONST] = &&L_const;
        s_disp[OP_LOAD_LOCAL] = &&L_load_local;
        s_disp[OP_STORE_LOCAL] = &&L_store_local;
        s_disp[OP_LOAD_GLOBAL] = &&L_load_global;
        s_disp[OP_STORE_GLOBAL] = &&L_store_global;
        s_disp[OP_BINOP] = &&L_binop;
        s_disp[OP_ADD_GLOBAL_IMM] = &&L_add_global_imm;
        s_disp[OP_ADD_LOCAL_IMM] = &&L_add_local_imm;
        s_disp[OP_ADD_FIELD_LOCAL] = &&L_add_field_local;
        s_disp[OP_ADD_LOCAL_LOCAL] = &&L_add_local_local;
        s_disp[OP_CALL] = &&L_call;
        s_disp[OP_CALL_STATIC] = &&L_call_static;
        s_disp[OP_RETURN] = &&L_return;
        s_disp[OP_CMP] = &&L_cmp;
        s_disp[OP_JUMP] = &&L_jump;
        s_disp[OP_JUMP_IF_FALSE] = &&L_jump_if_false;
        s_disp[OP_JUMP_IF_TRUE] = &&L_jump_if_true;
        s_disp_ready = 1;
    }
#endif

    while (1) {
        int t = jm_green_pick(st);
        if (t < 0) {
            if (st->tasks[0].state == JM_TASK_DEAD) {
                goto done;
            }
            VM_FAIL(E_TASK_STATE, "没有可运行的任务");
        }
        jm_green_swap_in(st, (uint8_t)t);
        JmFrame *f = &st->frames[st->fp];
        cur_code = f->code_idx;
        const uint8_t *ce = code_entry(st, cur_code);
        const uint8_t *code = st->base + rd16(ce + 0);
        uint16_t clen = rd16(ce + 2);
        uint8_t cur_nlocals = ce[6];
        ip = f->ip;
        int switched = 0;

    while (!switched) {
L_dispatch:
        /* 热指令直接跳回这里，必须自己补上原 while 的退出判断。 */
        if (switched) {
            goto L_frame_end;
        }
#if defined(JM_HOST_DEBUG) || JM_DEBUG_HOOKS
        cur_ip = ip;
#endif
#ifdef JM_HOST_DEBUG
        if (jm_host_break_active) {
            if (jm_host_break_hit(cur_code, cur_ip)) {
                st->tasks[st->current].sp = (uint16_t)st->sp;
                goto done;
            }
        }
#endif
#if JM_DEBUG_HOOKS
        /* 调试钩子：命中即暂停并保留现场。不能走 done:（那里会释放全部任务栈），
         * 也不能改任务状态为 DEAD；置 READY 后由 jm_dbg_resume 重新调度。 */
#ifdef JM_HOST_DEBUG
        if (jm_host_debug_active)
#endif
        if (jm_host_dbg_tick(cur_code, cur_ip, (uint8_t)st->fp)) {
            f->ip = cur_ip;
            st->tasks[st->current].state = JM_TASK_READY;
            jm_green_swap_out(st);
            jm_dbg_mark_paused(st->current);
            return 1;
        }
#endif
        if (ip >= clen) {
            VM_FAIL(E_OPCODE, "指令流越界");
        }
        uint8_t op = code[ip++];
#ifdef JM_HOST_DEBUG
        if (jm_host_measure) {
            jm_instr_count++;
        }
#ifdef JM_PROFILE
        if (jm_host_profile) {
            jm_op_count[op]++;
        }
#endif
#endif
#if JM_THREADED
        goto *s_disp[op];
L_slow:
        op = code[ip - 1];
#endif
        switch (op) {
        /* 热指令：switch 里只留一行跳转，实现在本循环末尾的 L_* 标签。 */
        case OP_CONST: goto L_const;
        case OP_LOAD_LOCAL: goto L_load_local;
        case OP_STORE_LOCAL: goto L_store_local;
        case OP_LOAD_GLOBAL: goto L_load_global;
        case OP_STORE_GLOBAL: goto L_store_global;
        case OP_BINOP: goto L_binop;
        case OP_ADD_GLOBAL_IMM: goto L_add_global_imm;
        case OP_ADD_LOCAL_IMM: goto L_add_local_imm;
        case OP_ADD_FIELD_LOCAL: goto L_add_field_local;
        case OP_ADD_LOCAL_LOCAL: goto L_add_local_local;
        case OP_CMP: goto L_cmp;
        case OP_JUMP: goto L_jump;
        case OP_JUMP_IF_FALSE: goto L_jump_if_false;
        case OP_JUMP_IF_TRUE: goto L_jump_if_true;
        case OP_HALT:
            st->tasks[st->current].sp = (uint16_t)st->sp;
            st->tasks[st->current].state = JM_TASK_DEAD;
            if (st->current == 0) {
                goto done;
            }
            switched = 1;
            break;

        case OP_POP: {
            JmValue v;
            POP_V(v);
            jm_release_fast(v);
            break;
        }
        case OP_DUP: {
            if (st->sp < 1) {
                VM_FAIL(E_UNDERFLOW, "值栈下溢");
            }
            JmValue v = st->stack[st->sp - 1];
            jm_retain_fast(v);
            PUSH_V(v);
            break;
        }
        case OP_SWAP: {
            if (st->sp < 2) {
                VM_FAIL(E_UNDERFLOW, "值栈下溢");
            }
            JmValue t = st->stack[st->sp - 1];
            st->stack[st->sp - 1] = st->stack[st->sp - 2];
            st->stack[st->sp - 2] = t;
            break;
        }
        case OP_NEG: {
            JmValue v;
            POP_V(v);
            if (jm_is_dec(v)) {
                int64_t n = -(int64_t)jm_dec_raw(v);
                jm_release_fast(v);
                if (!dec_raw_ok(n)) {
                    VM_FAIL(E_OVERFLOW, "小数溢出");
                }
                JmValue out;
                if (jm_dec_new(st, (int32_t)n, &out)) {
                    VM_FAIL(E_OOM, "创建小数失败");
                }
                PUSH_V(out);
                break;
            }
            if (JM_TAG(v) != JM_TAG_INT) {
                jm_release_fast(v);
                VM_FAIL(E_TYPE, "只有整数或小数能取负");
            }
            int64_t n = -(int64_t)jm_int(v);
            jm_release_fast(v);
            if (!int_range_ok(n)) {
                VM_FAIL(E_OVERFLOW, "整数溢出");
            }
            PUSH_V(jm_v_int((int32_t)n));
            break;
        }
        case OP_NOT: {
            JmValue v;
            POP_V(v);
            int t = jm_truthy(v);
            jm_release_fast(v);
            PUSH_V(jm_v_bool(!t));
            break;
        }
        case OP_JUMP_IF_FALSE_OR_POP: {
            uint16_t tgt = rd16(code + ip);
            ip += 2;
            if (st->sp < 1) {
                VM_FAIL(E_UNDERFLOW, "值栈下溢");
            }
            if (!jm_truthy(st->stack[st->sp - 1])) {
                ip = tgt;
            } else {
                JmValue v;
                POP_V(v);
                jm_release_fast(v);
            }
            break;
        }
        case OP_JUMP_IF_TRUE_OR_POP: {
            uint16_t tgt = rd16(code + ip);
            ip += 2;
            if (st->sp < 1) {
                VM_FAIL(E_UNDERFLOW, "值栈下溢");
            }
            if (jm_truthy(st->stack[st->sp - 1])) {
                ip = tgt;
            } else {
                JmValue v;
                POP_V(v);
                jm_release_fast(v);
            }
            break;
        }
        case OP_CALL: goto L_call;
        case OP_CALL_STATIC: goto L_call_static;
        case OP_RETURN: goto L_return;
        case OP_RETURN_METHOD: {
            JmValue ret;
            POP_V(ret);
            while (st->tp > 0 && st->tries[st->tp - 1].frame_idx == (uint8_t)st->fp) {
                st->tp--;
            }
            if (st->fp == 0) {
                jm_release_fast(ret);
                JmGreenTask *g = &st->tasks[st->current];
                if (st->current == 0) {
                    g->sp = (uint16_t)st->sp;
                    g->state = JM_TASK_DEAD;
                    goto done;
                }
                while (st->sp > 0) {
                    st->sp--;
                    jm_release_fast(st->stack[st->sp]);
                }
                st->tp = 0;
                g->sp = 0;
                g->fp = 0;
                g->tp = 0;
                g->state = JM_TASK_DEAD;
                jm_release_fast(g->body);
                g->body = JM_UNDEF;
                switched = 1;
                break;
            }
            for (uint16_t i = 1; i < cur_nlocals; i++) {
                jm_release_fast(st->stack[f->base + i]);
            }
            uint16_t slot0 = f->base;
            jm_release_fast(st->stack[slot0]);
            st->stack[slot0] = ret;
            st->sp = (int)slot0 + 1;
            st->fp--;
            f = &st->frames[st->fp];
            cur_code = f->code_idx;
            ce = code_entry(st, cur_code);
            code = st->base + rd16(ce + 0);
            clen = rd16(ce + 2);
            cur_nlocals = ce[6];
            ip = f->ip;
            break;
        }
        case OP_NEW_INSTANCE: {
            uint8_t ci = code[ip++];
            if (ci >= st->nclasses) {
                VM_FAIL(E_TYPE, "类下标越界");
            }
            uint8_t nfields = class_entry(st, ci)[1];
            JmInstance *in = jm_instance_new_obj(ci, nfields);
            if (!in) {
                VM_FAIL(E_OOM, "创建实例失败");
            }
            PUSH_V(jm_heap_value(in));
            break;
        }
        case OP_GET_FIELD: {
            uint8_t ni = code[ip++];
            if (ni >= st->nnames) {
                VM_FAIL(E_NAMES, "名字下标越界");
            }
            JmValue rcv;
            POP_V(rcv);
            if (JM_TAG(rcv) != JM_TAG_HEAP || jm_obj(rcv)->type != JM_T_INSTANCE) {
                jm_release_fast(rcv);
                VM_FAIL(E_NOT_INSTANCE, "只能对实例取字段");
            }
            JmInstance *in = (JmInstance *)jm_obj(rcv);
            if (in->class_idx >= st->nclasses) {
                jm_release_fast(rcv);
                VM_FAIL(E_FIELD, "实例的类下标越界");
            }
            int fi = class_field_slot(st, in->class_idx, ni);
            if (fi < 0) {
                jm_release_fast(rcv);
                VM_FAIL(E_FIELD, "实例没有这个字段");
            }
            JmValue fv = in->fields[fi];
            jm_retain_fast(fv);
            jm_release_fast(rcv);
            PUSH_V(fv);
            break;
        }
        case OP_SET_FIELD: {
            uint8_t ni = code[ip++];
            if (ni >= st->nnames) {
                VM_FAIL(E_NAMES, "名字下标越界");
            }
            JmValue val, rcv;
            POP_V(val);
            POP_V(rcv);
            if (JM_TAG(rcv) != JM_TAG_HEAP || jm_obj(rcv)->type != JM_T_INSTANCE) {
                jm_release_fast(val);
                jm_release_fast(rcv);
                VM_FAIL(E_NOT_INSTANCE, "只能对实例写字段");
            }
            JmInstance *in = (JmInstance *)jm_obj(rcv);
            if (in->class_idx >= st->nclasses) {
                jm_release_fast(val);
                jm_release_fast(rcv);
                VM_FAIL(E_FIELD, "实例的类下标越界");
            }
            int fi = class_field_slot(st, in->class_idx, ni);
            if (fi < 0) {
                jm_release_fast(val);
                jm_release_fast(rcv);
                VM_FAIL(E_FIELD, "实例没有这个字段");
            }
            jm_release_fast(in->fields[fi]);
            in->fields[fi] = val;
            jm_release_fast(rcv);
            break;
        }
        case OP_CALL_METHOD: {
            uint8_t ni = code[ip++];
            uint8_t argc = code[ip++];
            if (ni >= st->nnames) {
                VM_FAIL(E_NAMES, "名字下标越界");
            }
            if (st->sp < (int)argc + 1) {
                VM_FAIL(E_UNDERFLOW, "调用时值栈不足");
            }
            JmValue rcv = st->stack[st->sp - argc - 1];
            if (JM_TAG(rcv) != JM_TAG_HEAP || jm_obj(rcv)->type != JM_T_INSTANCE) {
                VM_FAIL(E_NOT_INSTANCE, "只能对实例调方法");
            }
            JmInstance *in = (JmInstance *)jm_obj(rcv);
            if (in->class_idx >= st->nclasses) {
                VM_FAIL(E_METHOD, "实例的类下标越界");
            }
            int idx = class_method_code(st, in->class_idx, ni);
            if (idx < 0) {
                VM_FAIL(E_METHOD, "实例没有这个方法");
            }
            const uint8_t *nce = code_entry(st, (uint8_t)idx);
            uint8_t nparams = nce[5];
            uint8_t nl = nce[6];
            if ((uint16_t)argc + 1u != nparams) {
                VM_FAIL(E_ARGC, "实参个数与形参不符");
            }
            if (st->fp + 1 >= JM_MAX_FRAMES) {
                VM_FAIL(E_FRAMES, "调用层数太深");
            }
            f->ip = ip;
            st->fp++;
            JmFrame *nf = &st->frames[st->fp];
            nf->code_idx = (uint8_t)idx;
            nf->ip = 0;
            nf->base = (uint16_t)(st->sp - argc - 1);
            for (uint8_t i = nparams; i < nl; i++) {
                PUSH_V(JM_UNDEF);
            }
            f = nf;
            cur_code = (uint8_t)idx;
            cur_nlocals = nl;
            ce = nce;
            code = st->base + rd16(ce + 0);
            clen = rd16(ce + 2);
            ip = 0;
            break;
        }
        case OP_CALL_INIT: {
            uint8_t ci = code[ip++];
            uint8_t argc = code[ip++];
            if (ci >= st->nclasses) {
                VM_FAIL(E_TYPE, "类下标越界");
            }
            if (st->sp < (int)argc + 1) {
                VM_FAIL(E_UNDERFLOW, "构造时值栈不足");
            }
            JmValue rcv = st->stack[st->sp - argc - 1];
            if (JM_TAG(rcv) != JM_TAG_HEAP || jm_obj(rcv)->type != JM_T_INSTANCE) {
                VM_FAIL(E_NOT_INSTANCE, "构造的目标不是实例");
            }
            JmInstance *in = (JmInstance *)jm_obj(rcv);
            if (!class_is_a(st, in->class_idx, ci)) {
                VM_FAIL(E_OBJ, "构造接收者与类不符");
            }
            uint8_t idx = class_entry(st, ci)[3];
            if (idx >= st->ncodes) {
                VM_FAIL(E_CODE, "初始化代码对象越界");
            }
            const uint8_t *nce = code_entry(st, idx);
            uint8_t nparams = nce[5];
            uint8_t nl = nce[6];
            if ((uint16_t)argc + 1u != nparams) {
                VM_FAIL(E_ARGC, "实参个数与初始化形参不符");
            }
            if (st->fp + 1 >= JM_MAX_FRAMES) {
                VM_FAIL(E_FRAMES, "调用层数太深");
            }
            f->ip = ip;
            st->fp++;
            JmFrame *nf = &st->frames[st->fp];
            nf->code_idx = idx;
            nf->ip = 0;
            nf->base = (uint16_t)(st->sp - argc - 1);
            for (uint8_t i = nparams; i < nl; i++) {
                PUSH_V(JM_UNDEF);
            }
            f = nf;
            cur_code = idx;
            cur_nlocals = nl;
            ce = nce;
            code = st->base + rd16(ce + 0);
            clen = rd16(ce + 2);
            ip = 0;
            break;
        }
        case OP_CALL_SUPER: {
            uint8_t idx = code[ip++];
            uint8_t argc = code[ip++];
            if (idx >= st->ncodes) {
                VM_FAIL(E_CODE, "父类方法代码对象越界");
            }
            if (st->sp < (int)argc + 1) {
                VM_FAIL(E_UNDERFLOW, "调用时值栈不足");
            }
            JmValue rcv = st->stack[st->sp - argc - 1];
            if (JM_TAG(rcv) != JM_TAG_HEAP || jm_obj(rcv)->type != JM_T_INSTANCE) {
                VM_FAIL(E_NOT_INSTANCE, "只能对实例调方法");
            }
            const uint8_t *nce = code_entry(st, idx);
            uint8_t nparams = nce[5];
            uint8_t nl = nce[6];
            if ((uint16_t)argc + 1u != nparams) {
                VM_FAIL(E_ARGC, "实参个数与形参不符");
            }
            if (st->fp + 1 >= JM_MAX_FRAMES) {
                VM_FAIL(E_FRAMES, "调用层数太深");
            }
            f->ip = ip;
            st->fp++;
            JmFrame *nf = &st->frames[st->fp];
            nf->code_idx = idx;
            nf->ip = 0;
            nf->base = (uint16_t)(st->sp - argc - 1);
            for (uint8_t i = nparams; i < nl; i++) {
                PUSH_V(JM_UNDEF);
            }
            f = nf;
            cur_code = idx;
            cur_nlocals = nl;
            ce = nce;
            code = st->base + rd16(ce + 0);
            clen = rd16(ce + 2);
            ip = 0;
            break;
        }
        case OP_BUILD_LIST: {
            uint8_t n = code[ip++];
            JmValue lv;
            if (jm_list_new(st, &lv)) {
                goto fault;
            }
            JmList *l = (JmList *)jm_obj(lv);
            if (jm_list_reserve(st, l, n)) {
                jm_release_fast(lv);
                goto fault;
            }
            for (uint8_t i = 0; i < n; i++) {
                l->items[i] = st->stack[st->sp - n + i];
            }
            l->len = n;
            st->sp -= n;
            PUSH_V(lv);
            break;
        }
        case OP_BUILD_DICT: {
            uint8_t n = code[ip++];
            JmDict *d = jm_dict_new_obj();
            if (!d) {
                VM_FAIL(E_OOM, "创建字典失败");
            }
            JmValue dv = jm_heap_value(d);
            for (uint8_t i = 0; i < n; i++) {
                JmValue k = st->stack[st->sp - 2 * n + 2 * i];
                JmValue v = st->stack[st->sp - 2 * n + 2 * i + 1];
                if (jm_dict_set(st, d, k, v)) {
                    jm_release_fast(dv);
                    goto fault;
                }
            }
            st->sp -= 2 * n;
            PUSH_V(dv);
            break;
        }
        case OP_GET_ITEM: {
            JmValue idx, obj, out;
            POP_V(idx);
            POP_V(obj);
            int rc = jm_getitem(st, obj, idx, &out);
            jm_release_fast(obj);
            jm_release_fast(idx);
            if (rc) {
                goto fault;
            }
            PUSH_V(out);
            break;
        }
        case OP_SET_ITEM: {
            JmValue val, idx, obj;
            POP_V(val);
            POP_V(idx);
            POP_V(obj);
            /* 字典按键存储并接管键的引用：这里把弹栈的这份再 retain 一次交给字典，
               调用结束后再释放弹栈的那份。列表下标是整数，没有引用计数。 */
            int dict_key = (JM_TAG(obj) == JM_TAG_HEAP) && (jm_obj(obj)->type == JM_T_DICT);
            if (dict_key) {
                jm_retain_fast(idx);
            }
            int rc = jm_setitem(st, obj, idx, val);
            jm_release_fast(obj);
            jm_release_fast(idx);
            if (rc) {
                if (dict_key) {
                    jm_release_fast(idx);
                }
                jm_release_fast(val);
                goto fault;
            }
            break;
        }
        case OP_GET_ITER: {
            JmValue obj, itv;
            POP_V(obj);
            int rc = jm_iter_new(st, obj, &itv);
            jm_release_fast(obj);
            if (rc) {
                goto fault;
            }
            PUSH_V(itv);
            break;
        }
        case OP_FOR_ITER: {
            uint16_t tgt = rd16(code + ip);
            ip += 2;
            if (st->sp < 1) {
                VM_FAIL(E_UNDERFLOW, "值栈下溢");
            }
            JmValue itv = st->stack[st->sp - 1];
            int done;
            JmValue elem;
            if (jm_iter_next(st, itv, &done, &elem)) {
                goto fault;
            }
            if (done) {
                st->sp--;
                jm_release_fast(itv);
                ip = tgt;
            } else {
                PUSH_V(elem);
            }
            break;
        }
        case OP_MAKE_FUNCTION: {
            uint8_t a = code[ip++];
            if (a >= st->ncodes) {
                VM_FAIL(E_CODE, "代码对象越界");
            }
            PUSH_V(jm_v_func(a));
            break;
        }
        case OP_MAKE_CLOSURE: {
            uint8_t a = code[ip++];
            if (a >= st->ncodes) {
                VM_FAIL(E_CODE, "代码对象越界");
            }
            const uint8_t *nce = code_entry(st, a);
            uint8_t ncap = nce[8];
            if (ncap == 0) {
                PUSH_V(jm_v_func(a));
                break;
            }
            JmClosure *cl = jm_closure_new_obj(a, ncap);
            if (!cl) {
                VM_FAIL(E_OOM, "创建闭包失败");
            }
            uint32_t capoff = cap_offset(st, a);
            for (uint8_t k = 0; k < ncap; k++, capoff += 2u) {
                uint8_t pslot = st->base[capoff];
                if (pslot >= cur_nlocals) {
                    jm_release_fast(jm_heap_value(cl));
                    VM_FAIL(E_CODE, "捕获的父槽越界");
                }
                JmValue v = st->stack[f->base + pslot];
                if (v == JM_UNDEF) {
                    jm_release_fast(jm_heap_value(cl));
                    VM_FAIL(E_LOCAL, "捕获了尚未初始化的局部变量");
                }
                cl->caps[k] = v;
                jm_retain_fast(v);
            }
            PUSH_V(jm_heap_value(cl));
            break;
        }
        case OP_TRY: {
            uint16_t tgt = rd16(code + ip);
            ip += 2;
            if (st->tp >= (int)st->tries_cap) {
                VM_FAIL(E_TRY_DEPTH, st->tries_cap == JM_MAX_TRY_DEPTH
                                          ? "尝试嵌套超过 8 层"
                                          : "尝试嵌套超过 4 层（子任务）");
            }
            JmTry *r = &st->tries[st->tp++];
            r->frame_idx = (uint8_t)st->fp;
            r->sp = (uint16_t)st->sp;
            r->handler_ip = tgt;
            /* 进入新的 `尝试`：上一层的错误码不再对本次捕获有效。 */
            st->has_catch_code = 0u;
            st->catch_code_pending = 0u;
            break;
        }
        case OP_TRY_END:
            if (st->tp <= 0 || st->tries[st->tp - 1].frame_idx != (uint8_t)st->fp) {
                VM_FAIL(E_TRY_STATE, "尝试栈与帧不匹配（编译器 bug）");
            }
            st->tp--;
            break;
        case OP_THROW: {
            JmValue v;
            POP_V(v);
            /* `抛出 码, 消息` 的码由紧邻的 `错误码(码)` 写入；
             * 不带码的抛出要清掉旧码，避免捕获块读到上一次的残留。 */
            if (!st->catch_code_pending) {
                st->has_catch_code = 0u;
            }
            st->catch_code_pending = 0u;
            if (st->tp <= 0) {
                ThrowSink tb = {st->uncaught, UNCAUGHT_BODY, 0u, 0};
                st->uncaught[0] = 0;
                jm_repr(st, v, 0, throw_sink, &tb, 0);
                if (tb.truncated) {
                    /* 以「…」收尾，避免让人误以为内容只有这么多。 */
                    tb.len = utf8_trim_tail(st->uncaught, tb.len);
                    st->uncaught[tb.len++] = (char)0xE2;
                    st->uncaught[tb.len++] = (char)0x80;
                    st->uncaught[tb.len++] = (char)0xA6;
                }
                st->uncaught[tb.len] = 0;
                jm_release_fast(v);
                VM_FAIL(E_UNCAUGHT, st->uncaught);
            }
            JmTry rec = st->tries[--st->tp];
            /* 栈展开：丢掉被展开帧（含当前帧）在 `尝试` 之后的全部栈项
             * （操作数临时值、被调用值、局部槽/捕获槽都各占一项），
             * 然后恢复到处理器所在帧。 */
            st->fp = (int)rec.frame_idx;
            while (st->sp > (int)rec.sp) {
                st->sp--;
                jm_release_fast(st->stack[st->sp]);
            }
            PUSH_V(v);
            f = &st->frames[st->fp];
            cur_code = f->code_idx;
            ce = code_entry(st, cur_code);
            code = st->base + rd16(ce + 0);
            clen = rd16(ce + 2);
            cur_nlocals = ce[6];
            ip = rec.handler_ip;
            break;
        }
        case OP_TASK_SPAWN: {
            if (st->sp < 1) {
                VM_FAIL(E_UNDERFLOW, "创建：缺少任务体");
            }
            JmValue body = st->stack[st->sp - 1];
            uint8_t idx;
            JmClosure *cl = 0;
            if (JM_TAG(body) == JM_TAG_FUNC) {
                idx = (uint8_t)JM_PAYLOAD(body);
            } else if (JM_TAG(body) == JM_TAG_HEAP &&
                       jm_obj(body)->type == JM_T_CLOSURE) {
                cl = (JmClosure *)jm_obj(body);
                idx = cl->code_idx;
            } else {
                VM_FAIL(E_TYPE, "任务体必须是函数");
            }
            if (idx >= st->ncodes) {
                VM_FAIL(E_CODE, "代码对象越界");
            }
            const uint8_t *bce = code_entry(st, idx);
            if (bce[5] != 0) {
                VM_FAIL(E_ARGC, "任务体不能带形参");
            }
            uint8_t nl = bce[6];
            if (nl > JM_CHILD_STACK_SLOTS) {
                VM_FAIL(E_STACK, "任务局部变量过多");
            }
            if (cl && bce[8] != cl->ncap) {
                VM_FAIL(E_CODE, "闭包捕获数与代码对象不符");
            }
            uint8_t slot = 0;
            for (uint8_t t = 1; t < JM_MAX_GREEN_TASKS; t++) {
                if (st->tasks[t].state == JM_TASK_FREE) {
                    slot = t;
                    break;
                }
            }
            if (slot == 0) {
                VM_FAIL(E_TASK_LIMIT, "任务数超过上限 4");
            }
            JmGreenTask *g = &st->tasks[slot];
            memset(g, 0, sizeof(*g));
            g->stack = &st->child_stack[slot - 1u][0];
            g->stack_cap = JM_CHILD_STACK_SLOTS;
            g->frames = &st->child_frames[slot - 1u][0];
            g->frames_cap = JM_CHILD_FRAMES;
            g->tries = &st->child_tries[slot - 1u][0];
            g->tries_cap = JM_CHILD_TRIES;
            g->state = JM_TASK_READY;
            g->slot = slot;
            g->frames[0].code_idx = idx;
            g->frames[0].ip = 0;
            g->frames[0].base = 0;
            for (uint8_t i = 0; i < nl; i++) {
                g->stack[g->sp++] = JM_UNDEF;
            }
            if (cl) {
                uint32_t capoff = cap_offset(st, idx);
                for (uint8_t k = 0; k < cl->ncap; k++, capoff += 2u) {
                    uint8_t cslot = st->base[capoff + 1];
                    if (cslot >= nl) {
                        VM_FAIL(E_CODE, "闭包捕获槽越界");
                    }
                    JmValue cv = cl->caps[k];
                    jm_retain_fast(cv);
                    g->stack[cslot] = cv;
                }
            }
            g->body = body;
            jm_retain_fast(body);
            if ((uint8_t)(slot + 1u) > st->ntask) {
                st->ntask = (uint8_t)(slot + 1u);
            }
            st->sp--;        /* 弹出任务体 */
            jm_release_fast(body);/* 父任务让出这份引用 */
            PUSH_V(jm_v_int((int32_t)slot));
            break;
        }
        case OP_TASK_KILL: {
            JmValue hv;
            POP_V(hv);
            if (JM_TAG(hv) != JM_TAG_INT) {
                VM_FAIL(JM_NE_TYPE, "删除需要一个整数任务句柄");
            }
            int32_t h = jm_int(hv);
            /* 句柄 1..3；当前任务不能删自己（任务以“返回”结束）。 */
            if (h <= 0 || h >= (int32_t)JM_MAX_GREEN_TASKS ||
                (uint8_t)h == st->current ||
                st->tasks[h].state == JM_TASK_FREE ||
                st->tasks[h].state == JM_TASK_DEAD) {
                PUSH_V(jm_v_bool(0));
                break;
            }
            JmGreenTask *victim = &st->tasks[h];
            while (victim->sp > 0) {
                victim->sp--;
                jm_release_fast(victim->stack[victim->sp]);
            }
            victim->fp = 0;
            victim->tp = 0;
            victim->wake_tick = 0;
            victim->deadline_tick = 0;
            victim->wait_kind = 0;
            victim->wait_native = 0;
            victim->state = JM_TASK_DEAD;
            jm_release_fast(victim->body);
            victim->body = JM_UNDEF;
            /* 槽位不复用：与子任务自然退出保持同一口径，ntask 不回退。 */
            PUSH_V(jm_v_bool(1));
            break;
        }
        case OP_TASK_YIELD:
            if (jm_green_any_ready(st, st->current)) {
                st->tasks[st->current].state = JM_TASK_READY;
                switched = 1;
            } else {
                jm_port_yield();
            }
            PUSH_V(JM_NIL); /* 调用结果：空（语句形式会被编译器 POP 掉） */
            break;
        case OP_TASK_SLEEP: {
            JmValue mv;
            POP_V(mv);
            if (JM_TAG(mv) != JM_TAG_INT) {
                VM_FAIL(JM_NE_TYPE, "延时需要一个整数毫秒值");
            }
            int32_t ms = jm_int(mv);
            if (ms < 0 || ms > 60000) {
                VM_FAIL(JM_NE_PARAM, "延时范围 0–60000");
            }
            JmGreenTask *g = &st->tasks[st->current];
            g->wake_tick = jm_port_millis() + (uint32_t)ms;
            g->state = JM_TASK_SLEEPING;
            PUSH_V(JM_NIL); /* 调用结果：空 */
            switched = 1;
            break;
        }
        case OP_TASK_WAIT: {
            uint16_t wait_ip = (uint16_t)(ip - 1); /* 本指令起点：超时醒来后重试 */
            uint8_t kind = code[ip++];
            if (kind > 2) {
                VM_FAIL(E_TASK_STATE, "未知的等待种类");
            }
            uint8_t nargs = (kind == 1) ? 3u : 2u;
            if (st->sp < (int)nargs) {
                VM_FAIL(E_UNDERFLOW, "等待时值栈不足");
            }
            JmValue h = st->stack[st->sp - nargs];
            JmValue tv = st->stack[st->sp - 1];
            if (JM_TAG(h) != JM_TAG_INT) {
                VM_FAIL(JM_NE_TYPE, "队列/信号量句柄必须是整数");
            }
            if (JM_TAG(tv) != JM_TAG_INT) {
                VM_FAIL(JM_NE_TYPE, "超时参数必须是整数");
            }
            int32_t tms = jm_int(tv);
            if (tms < 0 || tms > 60000) {
                VM_FAIL(JM_NE_PARAM, "超时范围 0–60000");
            }
            JmGreenTask *g = &st->tasks[st->current];
            if (g->wait_kind == 0) {
                g->deadline_tick = jm_port_millis() + (uint32_t)tms;
                g->wait_kind = (uint8_t)(kind + 1u);
            }
            uint8_t id = st->wait_native[kind];
            if (id == 0) {
                VM_FAIL(E_NOT_CALLABLE, "未知原生函数");
            }
            JmValue args[3];
            for (uint8_t i = 0; i < nargs; i++) {
                args[i] = st->stack[st->sp - nargs + i];
            }
            args[nargs - 1] = jm_v_int(0); /* 只探测一次，不阻塞 */
            JmValue out;
            if (jm_native_call(st, id, args, nargs, &out)) {
                goto fault;
            }
            int timed_out = (kind == 0) ? (out == JM_NIL) : (out == JM_FALSE);
            if (!timed_out ||
                (int32_t)(jm_port_millis() - g->deadline_tick) >= 0) {
                for (uint8_t i = 0; i < nargs; i++) {
                    jm_release_fast(st->stack[st->sp - nargs + i]);
                }
                st->sp -= nargs;
                g->wait_kind = 0;
                PUSH_V(out);
                break;
            }
            g->wake_tick = jm_port_millis() + 1u;
            g->state = JM_TASK_SLEEPING;
            ip = wait_ip; /* 回退到本条指令起点，醒来重探 */
            switched = 1;
            break;
        }
        case OP_IMPORT:
            VM_FAIL(E_IMPORT, "模块导入尚未支持");
        default:
            VM_FAIL(E_OPCODE, "未知指令");
        }
        /* 冷指令（走完 switch）继续下一条。 */
        goto L_dispatch;

    /* ---------------- 热指令处理体（计算跳转目标） ---------------- */

    L_const: {
        uint8_t a = code[ip++];
        JmValue v;
        if (load_const(st, a, &v)) {
            goto fault;
        }
        PUSH_V(v);
        VM_CONTINUE();
    }
    L_load_local: {
        uint8_t a = code[ip++];
        if (a >= cur_nlocals) {
            VM_FAIL(E_LOCAL, "局部槽越界");
        }
        JmValue v = st->stack[f->base + a];
        if (v == JM_UNDEF) {
            VM_FAIL(E_LOCAL, "读取未初始化的局部变量");
        }
        jm_retain_fast(v);
        PUSH_V(v);
        VM_CONTINUE();
    }
    L_store_local: {
        uint8_t a = code[ip++];
        if (a >= cur_nlocals) {
            VM_FAIL(E_LOCAL, "局部槽越界");
        }
        JmValue v;
        POP_V(v);
        jm_release_fast(st->stack[f->base + a]);
        st->stack[f->base + a] = v;
        VM_CONTINUE();
    }
    L_load_global: {
        uint8_t a = code[ip++];
        if (a >= st->nnames) {
            VM_FAIL(E_NAMES, "名字下标越界");
        }
        JmValue v = st->globals[a];
        if (v == JM_UNDEF) {
            VM_FAIL_NAME(name_at(st, a));
        }
        jm_retain_fast(v);
        PUSH_V(v);
        VM_CONTINUE();
    }
    L_store_global: {
        uint8_t a = code[ip++];
        if (a >= st->nnames) {
            VM_FAIL(E_NAMES, "名字下标越界");
        }
        JmValue v;
        POP_V(v);
        jm_release_fast(st->globals[a]);
        st->globals[a] = v;
        VM_CONTINUE();
    }
    L_binop: {
        uint8_t sub = code[ip++];
        /* 整数四则的快速路径：常见循环/递归里全是 整数+整数。 */
        if (st->sp >= 2) {
            JmValue r = st->stack[st->sp - 1];
            JmValue l = st->stack[st->sp - 2];
            if (JM_TAG(l) == JM_TAG_INT && JM_TAG(r) == JM_TAG_INT) {
                int64_t a = jm_int(l);
                int64_t b = jm_int(r);
                int64_t res = 0;
                int handled = 1;
                switch (sub) {
                case BIN_ADD:
                    res = a + b;
                    break;
                case BIN_SUB:
                    res = a - b;
                    break;
                case BIN_MUL:
                    res = a * b;
                    break;
                default:
                    handled = 0;
                    break;
                }
                if (handled) {
                    if (!int_range_ok(res)) {
                        VM_FAIL(E_OVERFLOW, "整数溢出");
                    }
                    st->sp -= 2;
                    PUSH_V(jm_v_int((int32_t)res));
                    VM_CONTINUE();
                }
            }
        }
        JmValue r, l, out;
        POP_V(r);
        POP_V(l);
        if (jm_binop(st, sub, l, r, &out)) {
            jm_release_fast(l);
            jm_release_fast(r);
            goto fault;
        }
        jm_release_fast(l);
        jm_release_fast(r);
        PUSH_V(out);
        VM_CONTINUE();
    }
    /* LI065 超指令：`全局 += 整数常量`（U8 名字下标, U8 常量下标）。
     * 合并 LOAD_GLOBAL+CONST+BINOP+STORE_GLOBAL 四条指令，少 3 次分派与栈往返。 */
    L_add_global_imm: {
        uint8_t g = code[ip++];
        uint8_t k = code[ip++];
        if (g >= st->nnames) {
            VM_FAIL(E_NAMES, "名字下标越界");
        }
        JmValue cur = st->globals[g];
        if (cur == JM_UNDEF) {
            VM_FAIL_NAME(name_at(st, g));
        }
        /* 快速路径：全局是整数、常量也是整数（编译期已保证），直接算出新值。 */
        if (k < st->nconsts && JM_TAG(cur) == JM_TAG_INT) {
            const uint8_t *e = const_entry(st, k);
            int32_t imm = (int32_t)rd32(e + 4);
            if (e[0] == K_INT) {
                if (imm < JM_INT_MIN || imm > JM_INT_MAX) {
                    VM_FAIL(E_CONST, "整数常量超出 29 位");
                }
                int64_t res = (int64_t)jm_int(cur) + (int64_t)imm;
                if (!int_range_ok(res)) {
                    VM_FAIL(E_OVERFLOW, "整数溢出");
                }
                st->globals[g] = jm_v_int((int32_t)res);
                VM_CONTINUE();
            }
        }
        /* 慢路径：非常量/非整数时退回通用加法，语义与四条指令完全一致。 */
        JmValue r, out;
        if (load_const(st, k, &r)) {
            goto fault;
        }
        jm_retain_fast(cur);
        if (jm_binop(st, BIN_ADD, cur, r, &out)) {
            jm_release_fast(cur);
            jm_release_fast(r);
            goto fault;
        }
        jm_release_fast(cur);
        jm_release_fast(r);
        jm_release_fast(st->globals[g]);
        st->globals[g] = out;
        VM_CONTINUE();
    }
    /* LI065 超指令：`局部 += 整数常量`（U8 局部槽, U8 常量下标）。与全局版同构。 */
    L_add_local_imm: {
        uint8_t a = code[ip++];
        uint8_t k = code[ip++];
        if (a >= cur_nlocals) {
            VM_FAIL(E_LOCAL, "局部槽越界");
        }
        JmValue cur = st->stack[f->base + a];
        if (cur == JM_UNDEF) {
            VM_FAIL(E_LOCAL, "读取未初始化的局部变量");
        }
        if (k < st->nconsts && JM_TAG(cur) == JM_TAG_INT) {
            const uint8_t *e = const_entry(st, k);
            int32_t imm = (int32_t)rd32(e + 4);
            if (e[0] == K_INT) {
                if (imm < JM_INT_MIN || imm > JM_INT_MAX) {
                    VM_FAIL(E_CONST, "整数常量超出 29 位");
                }
                int64_t res = (int64_t)jm_int(cur) + (int64_t)imm;
                if (!int_range_ok(res)) {
                    VM_FAIL(E_OVERFLOW, "整数溢出");
                }
                st->stack[f->base + a] = jm_v_int((int32_t)res);
                VM_CONTINUE();
            }
        }
        JmValue r, out;
        if (load_const(st, k, &r)) {
            goto fault;
        }
        jm_retain_fast(cur);
        if (jm_binop(st, BIN_ADD, cur, r, &out)) {
            jm_release_fast(cur);
            jm_release_fast(r);
            goto fault;
        }
        jm_release_fast(cur);
        jm_release_fast(r);
        jm_release_fast(st->stack[f->base + a]);
        st->stack[f->base + a] = out;
        VM_CONTINUE();
    }
    /* LI067 超指令：`对象.字段 = 对象.字段 + 局部`（U8 对象槽, U8 字段名下标, U8 值槽）。
     * 对象与值都在局部槽里，省掉 3 次压栈/弹栈与 4 次分派。 */
    L_add_field_local: {
        uint8_t os = code[ip++];
        uint8_t ni = code[ip++];
        uint8_t vs = code[ip++];
        if (os >= cur_nlocals || vs >= cur_nlocals) {
            VM_FAIL(E_LOCAL, "局部槽越界");
        }
        if (ni >= st->nnames) {
            VM_FAIL(E_NAMES, "名字下标越界");
        }
        JmValue rcv = st->stack[f->base + os];
        if (rcv == JM_UNDEF) {
            VM_FAIL(E_LOCAL, "读取未初始化的局部变量");
        }
        JmValue val = st->stack[f->base + vs];
        if (val == JM_UNDEF) {
            VM_FAIL(E_LOCAL, "读取未初始化的局部变量");
        }
        if (JM_TAG(rcv) != JM_TAG_HEAP || jm_obj(rcv)->type != JM_T_INSTANCE) {
            VM_FAIL(E_NOT_INSTANCE, "只能对实例取字段");
        }
        JmInstance *in = (JmInstance *)jm_obj(rcv);
        if (in->class_idx >= st->nclasses) {
            VM_FAIL(E_FIELD, "实例的类下标越界");
        }
        int fi = class_field_slot(st, in->class_idx, ni);
        if (fi < 0) {
            VM_FAIL(E_FIELD, "实例没有这个字段");
        }
        JmValue cur = in->fields[fi];
        /* 快速路径：字段与增量都是整数，直接算并写回。 */
        if (JM_TAG(cur) == JM_TAG_INT && JM_TAG(val) == JM_TAG_INT) {
            int64_t res = (int64_t)jm_int(cur) + (int64_t)jm_int(val);
            if (!int_range_ok(res)) {
                VM_FAIL(E_OVERFLOW, "整数溢出");
            }
            in->fields[fi] = jm_v_int((int32_t)res);
            VM_CONTINUE();
        }
        /* 慢路径：交给通用加法（文本拼接等），语义与六条指令完全一致。
         * 局部槽与字段各自持有引用，GC 期间都可达；这里按原路径的引用计数配对。 */
        JmValue out;
        jm_retain_fast(cur);
        jm_retain_fast(val);
        if (jm_binop(st, BIN_ADD, cur, val, &out)) {
            jm_release_fast(cur);
            jm_release_fast(val);
            goto fault;
        }
        jm_release_fast(cur);
        jm_release_fast(val);
        jm_release_fast(in->fields[fi]);
        in->fields[fi] = out;
        VM_CONTINUE();
    }
    /* LI067 超指令：`局部 = 局部 + 局部`（U8 目标槽, U8 值槽）。 */
    L_add_local_local: {
        uint8_t a = code[ip++];
        uint8_t v = code[ip++];
        if (a >= cur_nlocals || v >= cur_nlocals) {
            VM_FAIL(E_LOCAL, "局部槽越界");
        }
        JmValue cur = st->stack[f->base + a];
        JmValue val = st->stack[f->base + v];
        if (cur == JM_UNDEF || val == JM_UNDEF) {
            VM_FAIL(E_LOCAL, "读取未初始化的局部变量");
        }
        if (JM_TAG(cur) == JM_TAG_INT && JM_TAG(val) == JM_TAG_INT) {
            int64_t res = (int64_t)jm_int(cur) + (int64_t)jm_int(val);
            if (!int_range_ok(res)) {
                VM_FAIL(E_OVERFLOW, "整数溢出");
            }
            st->stack[f->base + a] = jm_v_int((int32_t)res);
            VM_CONTINUE();
        }
        JmValue out;
        jm_retain_fast(cur);
        jm_retain_fast(val);
        if (jm_binop(st, BIN_ADD, cur, val, &out)) {
            jm_release_fast(cur);
            jm_release_fast(val);
            goto fault;
        }
        jm_release_fast(cur);
        jm_release_fast(val);
        jm_release_fast(st->stack[f->base + a]);
        st->stack[f->base + a] = out;
        VM_CONTINUE();
    }
    /* LI066：调用/返回也走计算跳转（fib 这类程序里两者合计占一成以上指令）。
     * 处理体从 switch 搬到这里，`break` 统一换成 VM_CONTINUE()。 */
    L_call: {
        uint8_t argc = code[ip++];
        if (st->sp < (int)argc + 1) {
            VM_FAIL(E_UNDERFLOW, "调用时值栈不足");
        }
        JmValue callee = st->stack[st->sp - argc - 1];
        if (JM_TAG(callee) == JM_TAG_BUILTIN) {
            JmValue out;
            if (jm_builtin_call(st, (uint8_t)JM_PAYLOAD(callee),
                                &st->stack[st->sp - argc], argc, &out)) {
                goto fault;
            }
            for (uint8_t i = 0; i < argc; i++) {
                jm_release_fast(st->stack[st->sp - argc + i]);
            }
            st->sp -= argc;
            st->sp -= 1; /* 弹出被调用值 */
            jm_release_fast(callee);
            PUSH_V(out);
            VM_CONTINUE();
        }
        if (JM_TAG(callee) == JM_TAG_FUNC) {
            uint8_t idx = (uint8_t)JM_PAYLOAD(callee);
            const uint8_t *nce = 0;
            f->ip = ip;
            if (jm_green_push_frame(st, idx, argc, 0, &nce)) {
                goto fault;
            }
            f = &st->frames[st->fp];
            cur_code = idx;
            ce = nce;
            cur_nlocals = ce[6];
            code = st->base + rd16(ce + 0);
            clen = rd16(ce + 2);
            ip = 0;
            VM_CONTINUE();
        }
        if (JM_TAG(callee) == JM_TAG_HEAP && jm_obj(callee)->type == JM_T_CLOSURE) {
            JmClosure *cl = (JmClosure *)jm_obj(callee);
            uint8_t idx = cl->code_idx;
            const uint8_t *nce = 0;
            f->ip = ip;
            if (jm_green_push_frame(st, idx, argc, cl, &nce)) {
                goto fault;
            }
            f = &st->frames[st->fp];
            cur_code = idx;
            ce = nce;
            cur_nlocals = ce[6];
            code = st->base + rd16(ce + 0);
            clen = rd16(ce + 2);
            ip = 0;
            VM_CONTINUE();
        }
        VM_FAIL(E_NOT_CALLABLE, "这个值不能调用");
    }
    /* LI066：静态调用顶层函数（U8 代码对象下标, U8 实参数）。
     * 编译期已证明名字不会被重新赋值，栈上直接就是实参，不需要函数值。 */
    L_call_static: {
        uint8_t idx = code[ip++];
        uint8_t argc = code[ip++];
        const uint8_t *nce = 0;
        /* RETURN 约定「base-1 是接收者槽」；静态调用没有接收者值，
         * 把实参整体后移一格，空出的槽放立即数占位（release 无副作用）。 */
        if (st->sp >= (int)st->stack_cap) {
            VM_FAIL(E_STACK, st->current ? "任务值栈溢出" : "值栈溢出");
        }
        for (int k = (int)argc; k >= 1; k--) {
            st->stack[st->sp - (int)argc + k] = st->stack[st->sp - (int)argc + k - 1];
        }
        st->stack[st->sp - argc] = jm_v_int(0);
        st->sp++;
        JM_HW_NOTE(st);
        f->ip = ip;
        if (jm_green_push_frame(st, idx, argc, 0, &nce)) {
            goto fault;
        }
        f = &st->frames[st->fp];
        cur_code = idx;
        ce = nce;
        cur_nlocals = ce[6];
        code = st->base + rd16(ce + 0);
        clen = rd16(ce + 2);
        ip = 0;
        VM_CONTINUE();
    }
    L_return: {
        JmValue ret;
        POP_V(ret);
        /* 正常路径编译器已发 TRY_END；这里兜底丢掉本帧遗留的尝试记录。 */
        while (st->tp > 0 && st->tries[st->tp - 1].frame_idx == (uint8_t)st->fp) {
            st->tp--;
        }
        if (st->fp == 0) {
            jm_release_fast(ret);
            JmGreenTask *g = &st->tasks[st->current];
            if (st->current == 0) {
                g->sp = (uint16_t)st->sp;
                g->state = JM_TASK_DEAD;
                goto done;
            }
            /* 子任务退出：释放整片值栈与任务体，切走；槽位不复用。 */
            while (st->sp > 0) {
                st->sp--;
                jm_release_fast(st->stack[st->sp]);
            }
            st->tp = 0;
            g->sp = 0;
            g->fp = 0;
            g->tp = 0;
            g->state = JM_TASK_DEAD;
            jm_release_fast(g->body);
            g->body = JM_UNDEF;
            switched = 1;
            VM_CONTINUE();
        }
        for (uint16_t i = 0; i < cur_nlocals; i++) {
            jm_release_fast(st->stack[f->base + i]);
        }
        uint16_t pos = (uint16_t)(f->base - 1);
        jm_release_fast(st->stack[pos]);
        st->stack[pos] = ret;
        st->sp = f->base;
        st->fp--;
        f = &st->frames[st->fp];
        cur_code = f->code_idx;
        ce = code_entry(st, cur_code);
        code = st->base + rd16(ce + 0);
        clen = rd16(ce + 2);
        cur_nlocals = ce[6];
        ip = f->ip;
        VM_CONTINUE();
    }
    L_cmp: {
        uint8_t sub = code[ip++];
        /* 整数比较走快速路径：循环条件与递归出口主要用它。 */
        if (st->sp >= 2) {
            JmValue r = st->stack[st->sp - 1];
            JmValue l = st->stack[st->sp - 2];
            if (JM_TAG(l) == JM_TAG_INT && JM_TAG(r) == JM_TAG_INT) {
                int32_t a = jm_int(l);
                int32_t b = jm_int(r);
                int handled = 1;
                int t = 0;
                switch (sub) {
                case CMP_EQ:
                    t = a == b;
                    break;
                case CMP_NE:
                    t = a != b;
                    break;
                case CMP_LT:
                    t = a < b;
                    break;
                case CMP_GT:
                    t = a > b;
                    break;
                case CMP_LE:
                    t = a <= b;
                    break;
                case CMP_GE:
                    t = a >= b;
                    break;
                default:
                    handled = 0;
                    break;
                }
                if (handled) {
                    st->sp -= 2;
                    PUSH_V(t ? JM_TRUE : JM_FALSE);
                    VM_CONTINUE();
                }
            }
        }
        JmValue r, l, out;
        POP_V(r);
        POP_V(l);
        if (jm_compare(st, sub, l, r, &out)) {
            jm_release_fast(l);
            jm_release_fast(r);
            goto fault;
        }
        jm_release_fast(l);
        jm_release_fast(r);
        PUSH_V(out);
        VM_CONTINUE();
    }
    L_jump: {
        ip = rd16(code + ip);
        VM_CONTINUE();
    }
    L_jump_if_false: {
        uint16_t tgt = rd16(code + ip);
        ip += 2;
        JmValue v;
        POP_V(v);
        int t = jm_truthy(v);
        jm_release_fast(v);
        if (!t) {
            ip = tgt;
        }
        VM_CONTINUE();
    }
    L_jump_if_true: {
        uint16_t tgt = rd16(code + ip);
        ip += 2;
        JmValue v;
        POP_V(v);
        int t = jm_truthy(v);
        jm_release_fast(v);
        if (t) {
            ip = tgt;
        }
        VM_CONTINUE();
    }
    }
L_frame_end:
        f->ip = ip;
        jm_green_swap_out(st);
    }

done:
    /* root 结束即整程序结束：子任务切片里的引用一并释放（堆随下一次 jm_run 重置）。 */
    for (uint8_t t = 0; t < st->ntask; t++) {
        JmGreenTask *g = &st->tasks[t];
        while (g->sp > 0) {
            g->sp--;
            jm_release_fast(g->stack[g->sp]);
        }
        jm_release_fast(g->body);
        g->body = JM_UNDEF;
    }
    st->sp = 0;
    st->tp = 0;
    return 0;

fault:
    st->err.code_idx = cur_code;
#if defined(JM_HOST_DEBUG) || JM_DEBUG_HOOKS
    st->err.ip = cur_ip;
#else
    /* 热路径不再逐指令记录 cur_ip；这里用当前 ip 近似指令起点（同一行）。 */
    st->err.ip = (uint16_t)(ip - 1);
#endif
    return -1;

#undef VM_FAIL
#undef PUSH_V
#undef POP_V
}
