/* LI064 堆探针：跑一个 .jmb，打印「堆总量 / 运行结束后仍占用」。
 * 仍占用的字节 = 程序结束后没被引用计数释放掉的量（环泄漏就在这部分）。
 * 与 jmrun 共用同一套运行时源文件编译，不引入新依赖。 */
#include <stdio.h>
#include <stdlib.h>

#include "jishim.h"

int main(int argc, char **argv) {
    if (argc != 2) {
        fprintf(stderr, "用法：heap_probe <x.jmb>\n");
        return 2;
    }
    FILE *f = fopen(argv[1], "rb");
    if (!f) {
        fprintf(stderr, "打不开 %s\n", argv[1]);
        return 2;
    }
    if (fseek(f, 0, SEEK_END) != 0) {
        fclose(f);
        return 2;
    }
    long n = ftell(f);
    if (n <= 0 || fseek(f, 0, SEEK_SET) != 0) {
        fclose(f);
        fprintf(stderr, "文件是空的：%s\n", argv[1]);
        return 2;
    }
    unsigned char *buf = (unsigned char *)malloc((size_t)n);
    if (!buf) {
        fclose(f);
        return 2;
    }
    if (fread(buf, 1, (size_t)n, f) != (size_t)n) {
        fclose(f);
        free(buf);
        return 2;
    }
    fclose(f);

    int rc = jm_run(buf, (size_t)n);
    if (rc != 0) {
        fprintf(stderr, "运行失败：%s\n", jm_last_error());
        free(buf);
        return 1;
    }
    printf("HEAP total=%u used_after=%u\n", (unsigned)jm_heap_total(), (unsigned)jm_heap_used());
    free(buf);
    return 0;
}
