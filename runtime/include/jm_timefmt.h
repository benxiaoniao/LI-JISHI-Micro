#ifndef JM_TIMEFMT_H
#define JM_TIMEFMT_H

/*
 * 时间工具（LI059）：编译期基准 + 固定偏移的日历格式化。
 *
 * 三个端口（F103 / 主机 / ESP32-C3）共用这一份实现，保证同一份 .jsh
 * 在板上与主机上打印出完全一样的日期文本；它不依赖时区数据库，
 * 只用「砾纪元 = 2026-01-01 00:00:00 UTC」+ 整数小时偏移。
 *
 * 写成 static inline 是为了不进构建清单：F103 / 主机 / C3 / Arduino
 * 四处的源文件列表都不用改，代码只按实际引用的编译单元增大一点。
 */

#include <stdint.h>
#include <stddef.h>
#include <string.h>

/* 砾纪元：2026-01-01T00:00:00Z（29 位整数装得下的最近整年起点）。 */
#define JM_EPOCH_YEAR 2026

/* 公历日期 → 自 1970-01-01 的天数（Howard Hinnant 的算法）。 */
static inline int64_t jm_time_days_from_civil(int y, unsigned m, unsigned d) {
    y -= m <= 2;
    const int era = (y >= 0 ? y : y - 399) / 400;
    const unsigned yoe = (unsigned)(y - era * 400);
    const unsigned mp = (m > 2u) ? (m - 3u) : (m + 9u);
    const unsigned doy = (153u * mp + 2u) / 5u + d - 1u;
    const unsigned doe = yoe * 365u + yoe / 4u - yoe / 100u + doy;
    return (int64_t)era * 146097 + (int64_t)doe - 719468;
}

/* 自 1970-01-01 的天数 → 公历日期。 */
static inline void jm_time_civil_from_days(int64_t z, int *y, unsigned *m, unsigned *d) {
    z += 719468;
    const int64_t era = (z >= 0 ? z : z - 146096) / 146097;
    const unsigned doe = (unsigned)(z - era * 146097);
    const unsigned yoe = (doe - doe / 1460u + doe / 36524u - doe / 146096u) / 365u;
    const int yy = (int)yoe + (int)era * 400;
    const unsigned doy = doe - (365u * yoe + yoe / 4u - yoe / 100u);
    const unsigned mp = (5u * doy + 2u) / 153u;
    *d = doy - (153u * mp + 2u) / 5u + 1u;
    *m = (mp < 10u) ? (mp + 3u) : (mp - 9u);
    *y = yy + (*m <= 2u ? 1 : 0);
}

/* 砾纪元的 Unix 秒（1767225600）。 */
static inline uint32_t jm_time_epoch_base(void) {
    return (uint32_t)(jm_time_days_from_civil(JM_EPOCH_YEAR, 1u, 1u) * 86400);
}

/* Unix 秒 → 砾纪元秒（早于 2026 的按 0 处理）。 */
static inline uint32_t jm_time_since_epoch(uint32_t unix_sec) {
    uint32_t base = jm_time_epoch_base();
    return (unix_sec > base) ? (unix_sec - base) : 0u;
}

/* 编译时刻，按 UTC 解释成 Unix 秒（`__DATE__` 形如 "Nov 29 2026"）。 */
static inline uint32_t jm_time_compile_epoch(void) {
    static const char mons[] = "JanFebMarAprMayJunJulAugSepOctNovDec";
    const char *d = __DATE__;
    const char *t = __TIME__;
    int mon = 1;
    for (int i = 0; i < 12; i++) {
        if (strncmp(&mons[i * 3], d, 3) == 0) {
            mon = i + 1;
            break;
        }
    }
    int day = (d[4] == ' ') ? (d[5] - '0') : ((d[4] - '0') * 10 + (d[5] - '0'));
    int year = (d[7] - '0') * 1000 + (d[8] - '0') * 100 + (d[9] - '0') * 10 + (d[10] - '0');
    int hh = (t[0] - '0') * 10 + (t[1] - '0');
    int mm = (t[3] - '0') * 10 + (t[4] - '0');
    int ss = (t[6] - '0') * 10 + (t[7] - '0');
    int64_t days = jm_time_days_from_civil(year, (unsigned)mon, (unsigned)day);
    return (uint32_t)(days * 86400 + hh * 3600 + mm * 60 + ss);
}

/* 把 v 按固定宽度写成十进制（右对齐补零）。 */
static inline void jm_time_digits(char *dst, unsigned v, int width) {
    for (int k = width - 1; k >= 0; k--) {
        dst[k] = (char)('0' + (int)(v % 10u));
        v /= 10u;
    }
}

/* 砾纪元秒 + 小时偏移 → "YYYY-MM-DD HH:MM:SS"（buf 至少 20 字节）。
 * 手写格式化：F103 上没有堆，snprintf 会把 newlib 的 _sbrk 拉进链接。 */
static inline void jm_time_format(uint32_t epoch_sec, int offset_hours, char *buf, size_t cap) {
    int64_t secs = (int64_t)epoch_sec + (int64_t)jm_time_epoch_base() +
                   (int64_t)offset_hours * 3600;
    int64_t days = secs / 86400;
    int32_t rem = (int32_t)(secs % 86400);
    if (rem < 0) {
        rem += 86400;
        days -= 1;
    }
    int y = 0;
    unsigned m = 1, d = 1;
    jm_time_civil_from_days(days, &y, &m, &d);
    /* 显式夹紧到 4 位年份、2 位月日时分秒。 */
    unsigned yv = (unsigned)(y < 0 ? 0 : (y > 9999 ? 9999 : y));
    unsigned mv = m % 100u;
    unsigned dv = d % 100u;
    unsigned hh = (unsigned)(rem / 3600) % 100u;
    unsigned mi = (unsigned)((rem % 3600) / 60) % 100u;
    unsigned ss = (unsigned)(rem % 60);
    char out[20];
    jm_time_digits(out, yv, 4);
    out[4] = '-';
    jm_time_digits(out + 5, mv, 2);
    out[7] = '-';
    jm_time_digits(out + 8, dv, 2);
    out[10] = ' ';
    jm_time_digits(out + 11, hh, 2);
    out[13] = ':';
    jm_time_digits(out + 14, mi, 2);
    out[16] = ':';
    jm_time_digits(out + 17, ss, 2);
    out[19] = '\0';
    size_t n = (cap > 0) ? (cap - 1) : 0;
    if (n > 19) {
        n = 19;
    }
    for (size_t i = 0; i < n; i++) {
        buf[i] = out[i];
    }
    if (cap > 0) {
        buf[n] = '\0';
    }
}

#endif /* JM_TIMEFMT_H */
