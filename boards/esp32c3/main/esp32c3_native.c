#include <string.h>
#include <stdio.h>
#include <stdlib.h>
#include <strings.h>
#include <stdbool.h>

#include "freertos/FreeRTOS.h"
#include "freertos/event_groups.h"
#include "freertos/task.h"
#include "freertos/semphr.h"

#include "esp_err.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "esp_event.h"
#include "esp_netif.h"
#include "esp_wifi.h"
#include "esp_crt_bundle.h"
#include "esp_ota_ops.h"
#include "esp_https_ota.h"
#include "esp_http_client.h"
#include "esp_sleep.h"
#include "esp_sntp.h"
#include <time.h>
#include "jm_timefmt.h"
#include "esp_littlefs.h"
#include <sys/stat.h>
#include <dirent.h>
#include <errno.h>
#include "nvs_flash.h"
#include "mqtt_client.h"

#include "lwip/sockets.h"
#include "lwip/netdb.h"

#include "esp_adc/adc_oneshot.h"
#include "driver/ledc.h"
#include "driver/i2c_master.h"
#include "driver/spi_master.h"

#include "esp_bt.h"
#include "esp_bt_main.h"
#include "esp_gap_ble_api.h"
#include "esp_gatts_api.h"
#include "esp_gatt_common_api.h"

#include "jm_native.h"
#include "jm_native_table.h"
#include "jm_port.h"
#include "esp32c3_native.h"
#include "esp32c3_port.h"

/* ---------------- 参数取值小工具 ---------------- */

static int arg_int(JmStateRef st, const JmValue *args, uint8_t nargs, int32_t *out,
                   const char *msg) {
    if (nargs != 1) {
        return jm_native_fail(st, JM_NE_PARAM, msg);
    }
    if (jm_value_to_int(args[0], out) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, msg);
    }
    return 0;
}

static int make_text(JmStateRef st, const char *s, uint32_t len, JmValue *out) {
    if (jm_value_make_text(st, s, len, out) != 0) {
        return jm_native_fail(st, JM_NE_NOMEM, "文本分配失败");
    }
    return JM_NATIVE_OK;
}

/* ---------------- Wi-Fi ---------------- */

#define WIFI_CONNECTED_BIT BIT0
#define WIFI_FAIL_BIT      BIT1
#define NET_MAX_AP         20

static EventGroupHandle_t s_wifi_evt;
static esp_netif_t *s_sta_netif;
static bool s_wifi_inited;
static bool s_got_ip;
static wifi_ap_record_t s_ap[NET_MAX_AP];
static uint16_t s_ap_count;

static void wifi_event_handler(void *arg, esp_event_base_t base, int32_t id, void *data) {
    (void)arg;
    (void)base;
    if (id == WIFI_EVENT_STA_DISCONNECTED) {
        wifi_event_sta_disconnected_t *ev = (wifi_event_sta_disconnected_t *)data;
        s_got_ip = false;
        /* 排障用：reason 见 esp_wifi_types.h（15=四次握手超时/密码错，201=找不到 AP） */
        ESP_LOGW("jishi_net", "断开 reason=%d rssi=%d", ev != NULL ? ev->reason : -1,
                 ev != NULL ? ev->rssi : 0);
        if (s_wifi_evt) {
            xEventGroupSetBits(s_wifi_evt, WIFI_FAIL_BIT);
        }
    }
}

static void ip_event_handler(void *arg, esp_event_base_t base, int32_t id, void *data) {
    (void)arg;
    (void)base;
    if (id == IP_EVENT_STA_GOT_IP) {
        s_got_ip = true;
        if (s_wifi_evt) {
            xEventGroupSetBits(s_wifi_evt, WIFI_CONNECTED_BIT);
        }
    }
}

static int nvs_init_once(void) {
    static bool done;
    if (done) {
        return 0;
    }
    esp_err_t err = nvs_flash_init();
    if (err == ESP_ERR_NVS_NO_FREE_PAGES || err == ESP_ERR_NVS_NEW_VERSION_FOUND) {
        nvs_flash_erase();
        err = nvs_flash_init();
    }
    if (err != ESP_OK) {
        return -1;
    }
    done = true;
    return 0;
}

static int wifi_init_once(void) {
    if (s_wifi_inited) {
        return 0;
    }

    if (nvs_init_once() != 0) {
        return -1;
    }

    s_wifi_evt = xEventGroupCreate();
    if (s_wifi_evt == NULL) {
        return -1;
    }

    esp_netif_init();
    esp_event_loop_create_default();
    s_sta_netif = esp_netif_create_default_wifi_sta();
    if (s_sta_netif == NULL) {
        return -1;
    }

    wifi_init_config_t cfg = WIFI_INIT_CONFIG_DEFAULT();
    if (esp_wifi_init(&cfg) != ESP_OK) {
        return -1;
    }
    esp_event_handler_instance_register(WIFI_EVENT, ESP_EVENT_ANY_ID, &wifi_event_handler, NULL, NULL);
    esp_event_handler_instance_register(IP_EVENT, IP_EVENT_STA_GOT_IP, &ip_event_handler, NULL, NULL);
    if (esp_wifi_set_mode(WIFI_MODE_STA) != ESP_OK) {
        return -1;
    }
    if (esp_wifi_start() != ESP_OK) {
        return -1;
    }

    s_wifi_inited = true;
    return 0;
}

static int n_net_scan(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t timeout = 0;
    if (arg_int(st, args, nargs, &timeout, "网络扫描需要一个参数：超时毫秒") != 0) {
        return -1;
    }
    if (timeout < 1000 || timeout > 60000) {
        return jm_native_fail(st, JM_NE_PARAM, "网络扫描超时范围 1000–60000 毫秒");
    }
    if (wifi_init_once() != 0) {
        return jm_native_fail(st, JM_NE_HW, "Wi-Fi 初始化失败");
    }

    wifi_scan_config_t scan = {0};
    scan.show_hidden = true;
    /* 先关掉可能正在进行的连接，否则扫描会直接失败 */
    esp_wifi_disconnect();
    esp_err_t err = esp_wifi_scan_start(&scan, true);
    if (err != ESP_OK) {
        return jm_native_fail(st, JM_NE_HW, "扫描启动失败");
    }

    uint16_t num = 0;
    esp_wifi_scan_get_ap_num(&num);
    if (num > NET_MAX_AP) {
        num = NET_MAX_AP;
    }
    if (num > 0) {
        esp_wifi_scan_get_ap_records(&num, s_ap);
    }
    s_ap_count = num;

    *out = jm_value_int((int32_t)num);
    return JM_NATIVE_OK;
}

static int n_net_ap_name(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t idx = 0;
    if (arg_int(st, args, nargs, &idx, "热点名称需要一个参数：序号") != 0) {
        return -1;
    }
    if (idx < 0 || idx >= (int32_t)s_ap_count) {
        return make_text(st, "", 0, out);
    }
    return make_text(st, (const char *)s_ap[idx].ssid, (uint32_t)strlen((const char *)s_ap[idx].ssid), out);
}

static int n_net_ap_rssi(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t idx = 0;
    if (arg_int(st, args, nargs, &idx, "热点信号需要一个参数：序号") != 0) {
        return -1;
    }
    if (idx < 0 || idx >= (int32_t)s_ap_count) {
        *out = jm_value_int(0);
        return JM_NATIVE_OK;
    }
    *out = jm_value_int((int32_t)s_ap[idx].rssi);
    return JM_NATIVE_OK;
}

static int n_net_connect(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    const char *ssid = NULL;
    const char *pass = NULL;
    uint32_t ssid_len = 0;
    uint32_t pass_len = 0;

    if (nargs != 2) {
        return jm_native_fail(st, JM_NE_PARAM, "网络连接需要两个参数：名称, 密码");
    }
    if (jm_value_text(args[0], &ssid, &ssid_len) != 0 ||
        jm_value_text(args[1], &pass, &pass_len) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "网络连接的参数必须是文本");
    }
    if (ssid_len == 0 || ssid_len > 32 || pass_len > 64) {
        return jm_native_fail(st, JM_NE_PARAM, "名称 1–32 字节，密码 ≤64 字节");
    }
    if (wifi_init_once() != 0) {
        return jm_native_fail(st, JM_NE_HW, "Wi-Fi 初始化失败");
    }

    wifi_config_t wc;
    memset(&wc, 0, sizeof(wc));
    memcpy(wc.sta.ssid, ssid, ssid_len);
    memcpy(wc.sta.password, pass, pass_len);
    wc.sta.threshold.authmode = (pass_len == 0) ? WIFI_AUTH_OPEN : WIFI_AUTH_WPA2_PSK;

    xEventGroupClearBits(s_wifi_evt, WIFI_CONNECTED_BIT | WIFI_FAIL_BIT);
    if (esp_wifi_set_config(WIFI_IF_STA, &wc) != ESP_OK) {
        *out = jm_value_int(2);
        return JM_NATIVE_OK;
    }
    esp_wifi_disconnect();
    if (esp_wifi_connect() != ESP_OK) {
        *out = jm_value_int(2);
        return JM_NATIVE_OK;
    }

    EventBits_t bits = xEventGroupWaitBits(s_wifi_evt, WIFI_CONNECTED_BIT | WIFI_FAIL_BIT,
                                           pdFALSE, pdFALSE, pdMS_TO_TICKS(20000));
    if (bits & WIFI_CONNECTED_BIT) {
        *out = jm_value_int(0);
    } else {
        *out = jm_value_int(1);
    }
    return JM_NATIVE_OK;
}

static int n_net_status(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    *out = jm_value_bool(s_got_ip ? 1 : 0);
    return JM_NATIVE_OK;
}

static int n_net_ip(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)args;
    (void)nargs;
    if (!s_got_ip || s_sta_netif == NULL) {
        return make_text(st, "", 0, out);
    }
    esp_netif_ip_info_t ip;
    if (esp_netif_get_ip_info(s_sta_netif, &ip) != ESP_OK) {
        return make_text(st, "", 0, out);
    }
    char buf[16];
    snprintf(buf, sizeof(buf), IPSTR, IP2STR(&ip.ip));
    return make_text(st, buf, (uint32_t)strlen(buf), out);
}

/* 极简 HTTP 客户端：HTTP/1.1 GET（Connection: close），支持 chunked、超时与重试。 */
#define HTTP_RX_MAX             8192
#define HTTP_BODY_MAX           512
#define HTTP_TIMEOUT_DEFAULT_MS 8000

/* 把 chunked 编码的正文解出来；返回解码后的字节数。 */
static int http_decode_chunked(const char *in, int in_len, char *out, int out_cap) {
    int i = 0;
    int o = 0;
    while (i < in_len) {
        int size = 0;
        int digits = 0;
        while (i < in_len) {
            char c = in[i];
            int v;
            if (c >= '0' && c <= '9') {
                v = c - '0';
            } else if (c >= 'a' && c <= 'f') {
                v = c - 'a' + 10;
            } else if (c >= 'A' && c <= 'F') {
                v = c - 'A' + 10;
            } else {
                break;
            }
            size = size * 16 + v;
            digits++;
            i++;
        }
        if (digits == 0) {
            break;
        }
        while (i < in_len && in[i] != '\n') {
            i++; /* 跳过块扩展（;xxx）与 \r */
        }
        i++;
        if (size == 0) {
            break;
        }
        int take = size;
        if (take > in_len - i) {
            take = in_len - i;
        }
        for (int k = 0; k < take && o < out_cap; k++) {
            out[o++] = in[i + k];
        }
        i += take;
        if (i < in_len && in[i] == '\r') {
            i++;
        }
        if (i < in_len && in[i] == '\n') {
            i++;
        }
    }
    return o;
}

/* 头部里是否声明了 Transfer-Encoding: chunked（大小写不敏感）。 */
static bool http_header_has_chunked(const char *rx, const char *hdr_end) {
    for (const char *q = rx; q + 18 <= hdr_end; q++) {
        if (strncasecmp(q, "transfer-encoding:", 18) != 0) {
            continue;
        }
        const char *e = q;
        while (e < hdr_end && *e != '\r') {
            e++;
        }
        for (const char *r = q; r + 7 <= e; r++) {
            if (strncasecmp(r, "chunked", 7) == 0) {
                return true;
            }
        }
        return false;
    }
    return false;
}

/* 一次完整请求；返回正文字节数（0 = 失败或空响应）。 */
static int http_once(const char *host, uint16_t port, const char *path,
                     int timeout_ms, char *out, int out_cap) {
    static char rx[HTTP_RX_MAX];
    struct addrinfo hints;
    struct addrinfo *res = NULL;
    memset(&hints, 0, sizeof(hints));
    hints.ai_family = AF_INET;
    hints.ai_socktype = SOCK_STREAM;
    char port_str[8];
    snprintf(port_str, sizeof(port_str), "%u", (unsigned)port);
    if (getaddrinfo(host, port_str, &hints, &res) != 0 || res == NULL) {
        return 0;
    }
    int sock = socket(res->ai_family, res->ai_socktype, res->ai_protocol);
    if (sock < 0) {
        freeaddrinfo(res);
        return 0;
    }
    struct timeval tv;
    tv.tv_sec = timeout_ms / 1000;
    tv.tv_usec = (timeout_ms % 1000) * 1000;
    setsockopt(sock, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
    setsockopt(sock, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));
    if (connect(sock, res->ai_addr, res->ai_addrlen) != 0) {
        close(sock);
        freeaddrinfo(res);
        return 0;
    }
    freeaddrinfo(res);

    char req[192];
    int req_len = snprintf(req, sizeof(req),
                           "GET %s HTTP/1.1\r\nHost: %s\r\nConnection: close\r\n\r\n",
                           path, host);
    if (send(sock, req, (size_t)req_len, 0) < 0) {
        close(sock);
        return 0;
    }

    int total = 0;
    while (total < (int)sizeof(rx) - 1) {
        int n = recv(sock, rx + total, (size_t)((int)sizeof(rx) - 1 - total), 0);
        if (n <= 0) {
            break;
        }
        total += n;
    }
    close(sock);
    rx[total] = '\0';

    const char *hdr_end = strstr(rx, "\r\n\r\n");
    const char *body = (hdr_end != NULL) ? hdr_end + 4 : rx;
    int body_len = total - (int)(body - rx);
    if (body_len < 0) {
        body_len = 0;
    }
    if (http_header_has_chunked(rx, hdr_end != NULL ? hdr_end : rx + total)) {
        return http_decode_chunked(body, body_len, out, out_cap);
    }
    if (body_len > out_cap) {
        body_len = out_cap;
    }
    if (body_len > 0) {
        memcpy(out, body, (size_t)body_len);
    }
    return body_len;
}

/* 解析 http://主机[:端口]/路径 并按需重试；返回正文长度，-1 表示网址不合法。 */
static int http_fetch(const char *url, uint32_t url_len, int max_bytes,
                      int timeout_ms, int retries, char *out) {
    const char *p = url;
    if (url_len < 7 || strncmp(p, "http://", 7) != 0) {
        return -1;
    }
    p += 7;

    char host[64];
    char path[128];
    uint32_t host_len = 0;
    while (p[host_len] != '\0' && p[host_len] != '/' && p[host_len] != ':' &&
           host_len < sizeof(host) - 1) {
        host[host_len] = p[host_len];
        host_len++;
    }
    host[host_len] = '\0';
    if (host_len == 0) {
        return -1;
    }

    uint16_t port = 80;
    if (p[host_len] == ':') {
        port = (uint16_t)atoi(p + host_len + 1);
        while (p[host_len] != '\0' && p[host_len] != '/') {
            host_len++;
        }
    }
    if (p[host_len] == '/') {
        snprintf(path, sizeof(path), "%s", p + host_len);
    } else {
        snprintf(path, sizeof(path), "%s", "/");
    }

    int attempts = retries + 1;
    if (attempts < 1) {
        attempts = 1;
    }
    if (attempts > 4) {
        attempts = 4;
    }
    int got = 0;
    for (int a = 0; a < attempts; a++) {
        got = http_once(host, port, path, timeout_ms, out, max_bytes);
        if (got > 0) {
            break;
        }
    }
    return got;
}

static int n_net_http_get(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    const char *url = NULL;
    uint32_t url_len = 0;
    int32_t max_bytes = 0;
    static char body[HTTP_BODY_MAX + 1];

    if (nargs != 2) {
        return jm_native_fail(st, JM_NE_PARAM, "网络获取需要两个参数：网址, 最大字节");
    }
    if (jm_value_text(args[0], &url, &url_len) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "网络获取的网址必须是文本");
    }
    if (jm_value_to_int(args[1], &max_bytes) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "网络获取的最大字节必须是整数");
    }
    if (max_bytes < 1 || max_bytes > HTTP_BODY_MAX) {
        return jm_native_fail(st, JM_NE_PARAM, "最大字节范围 1–512");
    }
    if (!s_got_ip) {
        return make_text(st, "", 0, out);
    }
    int n = http_fetch(url, url_len, max_bytes, HTTP_TIMEOUT_DEFAULT_MS, 0, body);
    if (n < 0) {
        return jm_native_fail(st, JM_NE_PARAM, "只支持 http:// 网址");
    }
    return make_text(st, body, (uint32_t)n, out);
}

static int n_net_http_request(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    const char *url = NULL;
    uint32_t url_len = 0;
    int32_t max_bytes = 0;
    int32_t timeout_ms = 0;
    int32_t retries = 0;
    static char body[HTTP_BODY_MAX + 1];

    if (nargs != 4) {
        return jm_native_fail(st, JM_NE_PARAM,
                              "网络请求需要四个参数：网址, 最大字节, 超时毫秒, 重试次数");
    }
    if (jm_value_text(args[0], &url, &url_len) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "网络请求的网址必须是文本");
    }
    if (jm_value_to_int(args[1], &max_bytes) != 0 || jm_value_to_int(args[2], &timeout_ms) != 0 ||
        jm_value_to_int(args[3], &retries) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "网络请求的后三个参数必须是整数");
    }
    if (max_bytes < 1 || max_bytes > HTTP_BODY_MAX) {
        return jm_native_fail(st, JM_NE_PARAM, "最大字节范围 1–512");
    }
    if (timeout_ms == 0) {
        timeout_ms = HTTP_TIMEOUT_DEFAULT_MS;
    }
    if (timeout_ms < 500 || timeout_ms > 30000) {
        return jm_native_fail(st, JM_NE_PARAM, "超时范围 500–30000 毫秒（0 = 8000）");
    }
    if (retries < 0 || retries > 3) {
        return jm_native_fail(st, JM_NE_PARAM, "重试次数范围 0–3");
    }
    if (!s_got_ip) {
        return make_text(st, "", 0, out);
    }
    int n = http_fetch(url, url_len, max_bytes, timeout_ms, retries, body);
    if (n < 0) {
        return jm_native_fail(st, JM_NE_PARAM, "只支持 http:// 网址");
    }
    return make_text(st, body, (uint32_t)n, out);
}

static int n_net_disconnect(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    if (s_wifi_inited) {
        esp_wifi_disconnect();
        s_got_ip = false;
    }
    *out = jm_value_int(0);
    return JM_NATIVE_OK;
}

/* ---------------- MQTT（esp-mqtt，mqtt:// 与 mqtts://） ---------------- */

#define MQTT_TEXT_MAX  256
#define MQTT_TOPIC_MAX 64
#define MQTT_URI_MAX   128
#define MQTT_ID_MAX    32

static esp_mqtt_client_handle_t s_mqtt;
static volatile bool s_mqtt_connected;
static char s_mqtt_uri[MQTT_URI_MAX];
static char s_mqtt_id[MQTT_ID_MAX];
static char s_mqtt_topic[MQTT_TOPIC_MAX];
static char s_mqtt_msg[MQTT_TEXT_MAX];
static volatile int s_mqtt_msg_len;
static SemaphoreHandle_t s_mqtt_sem;
static portMUX_TYPE s_mqtt_mux = portMUX_INITIALIZER_UNLOCKED;

static void mqtt_event_handler(void *handler_args, esp_event_base_t base, int32_t event_id,
                               void *event_data) {
    (void)handler_args;
    (void)base;
    esp_mqtt_event_handle_t ev = (esp_mqtt_event_handle_t)event_data;
    switch ((esp_mqtt_event_id_t)event_id) {
    case MQTT_EVENT_CONNECTED:
        s_mqtt_connected = true;
        if (s_mqtt_topic[0] != '\0') {
            esp_mqtt_client_subscribe(ev->client, s_mqtt_topic, 1);
        }
        break;
    case MQTT_EVENT_DISCONNECTED:
        s_mqtt_connected = false;
        break;
    case MQTT_EVENT_DATA: {
        if (ev->current_data_offset == 0) {
            s_mqtt_msg_len = 0;
        }
        int room = MQTT_TEXT_MAX - s_mqtt_msg_len;
        int take = ev->data_len < room ? ev->data_len : room;
        if (take > 0) {
            memcpy(s_mqtt_msg + s_mqtt_msg_len, ev->data, (size_t)take);
            s_mqtt_msg_len += take;
        }
        if (ev->current_data_offset + ev->data_len >= ev->total_data_len && s_mqtt_sem != NULL) {
            xSemaphoreGive(s_mqtt_sem);
        }
        break;
    }
    default:
        break;
    }
}

static int n_mqtt_connect(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    const char *uri = NULL;
    const char *id = NULL;
    uint32_t uri_len = 0;
    uint32_t id_len = 0;

    if (nargs != 2) {
        return jm_native_fail(st, JM_NE_PARAM, "消息连接需要两个参数：地址, 客户端编号");
    }
    if (jm_value_text(args[0], &uri, &uri_len) != 0 || jm_value_text(args[1], &id, &id_len) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "消息连接的参数必须是文本");
    }
    if (uri_len < 10 || uri_len >= MQTT_URI_MAX || id_len == 0 || id_len >= MQTT_ID_MAX) {
        return jm_native_fail(st, JM_NE_PARAM, "地址 10–127 字节，客户端编号 1–31 字节");
    }
    if (strncmp(uri, "mqtt://", 7) != 0 && strncmp(uri, "mqtts://", 8) != 0) {
        return jm_native_fail(st, JM_NE_PARAM, "只支持 mqtt:// 或 mqtts:// 地址");
    }
    if (s_mqtt != NULL) {
        *out = jm_value_int(1);
        return JM_NATIVE_OK;
    }
    if (!s_got_ip) {
        *out = jm_value_int(4);
        return JM_NATIVE_OK;
    }
    if (s_mqtt_sem == NULL) {
        s_mqtt_sem = xSemaphoreCreateBinary();
        if (s_mqtt_sem == NULL) {
            return jm_native_fail(st, JM_NE_NOMEM, "MQTT 信号量创建失败");
        }
    }
    memcpy(s_mqtt_uri, uri, uri_len);
    s_mqtt_uri[uri_len] = '\0';
    memcpy(s_mqtt_id, id, id_len);
    s_mqtt_id[id_len] = '\0';
    s_mqtt_msg_len = 0;
    s_mqtt_topic[0] = '\0';

    esp_mqtt_client_config_t cfg;
    memset(&cfg, 0, sizeof(cfg));
    cfg.broker.address.uri = s_mqtt_uri;
    cfg.credentials.client_id = s_mqtt_id;
    cfg.session.keepalive = 60;
    cfg.network.reconnect_timeout_ms = 5000;
    cfg.task.stack_size = 6144;
    if (strncmp(uri, "mqtts://", 8) == 0) {
        cfg.broker.verification.crt_bundle_attach = esp_crt_bundle_attach;
    }
    s_mqtt = esp_mqtt_client_init(&cfg);
    if (s_mqtt == NULL) {
        *out = jm_value_int(3);
        return JM_NATIVE_OK;
    }
    esp_mqtt_client_register_event(s_mqtt, ESP_EVENT_ANY_ID, mqtt_event_handler, NULL);
    if (esp_mqtt_client_start(s_mqtt) != ESP_OK) {
        esp_mqtt_client_destroy(s_mqtt);
        s_mqtt = NULL;
        *out = jm_value_int(3);
        return JM_NATIVE_OK;
    }
    *out = jm_value_int(0);
    return JM_NATIVE_OK;
}

static int n_mqtt_status(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    *out = jm_value_bool(s_mqtt != NULL && s_mqtt_connected);
    return JM_NATIVE_OK;
}

static int n_mqtt_subscribe(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    const char *topic = NULL;
    uint32_t topic_len = 0;
    if (nargs != 1) {
        return jm_native_fail(st, JM_NE_PARAM, "消息订阅需要一个参数：主题");
    }
    if (jm_value_text(args[0], &topic, &topic_len) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "消息订阅的主题必须是文本");
    }
    if (topic_len == 0 || topic_len >= MQTT_TOPIC_MAX) {
        return jm_native_fail(st, JM_NE_PARAM, "主题 1–63 字节");
    }
    if (s_mqtt == NULL) {
        *out = jm_value_int(2);
        return JM_NATIVE_OK;
    }
    memcpy(s_mqtt_topic, topic, topic_len);
    s_mqtt_topic[topic_len] = '\0';
    if (s_mqtt_connected) {
        esp_mqtt_client_subscribe(s_mqtt, s_mqtt_topic, 1);
    }
    *out = jm_value_int(0);
    return JM_NATIVE_OK;
}

static int n_mqtt_receive(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t timeout_ms = 0;
    if (nargs != 1) {
        return jm_native_fail(st, JM_NE_PARAM, "消息接收需要一个参数：超时毫秒");
    }
    if (jm_value_to_int(args[0], &timeout_ms) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "消息接收的超时必须是整数");
    }
    if (timeout_ms < 0 || timeout_ms > 60000) {
        return jm_native_fail(st, JM_NE_PARAM, "超时范围 0–60000 毫秒");
    }
    if (s_mqtt == NULL || s_mqtt_sem == NULL) {
        return make_text(st, "", 0, out);
    }
    TickType_t ticks = (timeout_ms == 0) ? 0 : pdMS_TO_TICKS((uint32_t)timeout_ms);
    if (xSemaphoreTake(s_mqtt_sem, ticks) != pdTRUE) {
        return make_text(st, "", 0, out);
    }
    portENTER_CRITICAL(&s_mqtt_mux);
    int len = s_mqtt_msg_len;
    s_mqtt_msg_len = 0;
    portEXIT_CRITICAL(&s_mqtt_mux);
    return make_text(st, s_mqtt_msg, (uint32_t)len, out);
}

static int n_mqtt_publish(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    const char *topic = NULL;
    const char *text = NULL;
    uint32_t topic_len = 0;
    uint32_t text_len = 0;
    if (nargs != 2) {
        return jm_native_fail(st, JM_NE_PARAM, "消息发布需要两个参数：主题, 正文");
    }
    if (jm_value_text(args[0], &topic, &topic_len) != 0 || jm_value_text(args[1], &text, &text_len) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "消息发布的参数必须是文本");
    }
    if (topic_len == 0 || topic_len >= MQTT_TOPIC_MAX) {
        return jm_native_fail(st, JM_NE_PARAM, "主题 1–63 字节");
    }
    if (text_len > MQTT_TEXT_MAX) {
        return jm_native_fail(st, JM_NE_PARAM, "正文最多 256 字节");
    }
    if (s_mqtt == NULL) {
        *out = jm_value_int(2);
        return JM_NATIVE_OK;
    }
    if (!s_mqtt_connected) {
        *out = jm_value_int(1);
        return JM_NATIVE_OK;
    }
    char topic_buf[MQTT_TOPIC_MAX];
    memcpy(topic_buf, topic, topic_len);
    topic_buf[topic_len] = '\0';
    int mid = esp_mqtt_client_publish(s_mqtt, topic_buf, text, (int)text_len, 1, 0);
    *out = jm_value_int(mid < 0 ? 3 : 0);
    return JM_NATIVE_OK;
}

static int n_mqtt_disconnect(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    if (s_mqtt != NULL) {
        esp_mqtt_client_stop(s_mqtt);
        esp_mqtt_client_destroy(s_mqtt);
        s_mqtt = NULL;
    }
    s_mqtt_connected = false;
    s_mqtt_topic[0] = '\0';
    s_mqtt_msg_len = 0;
    *out = jm_value_int(0);
    return JM_NATIVE_OK;
}

/* ---------------- OTA（esp_https_ota + 双槽回滚） ---------------- */

static int n_ota_url(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    const char *url = NULL;
    uint32_t url_len = 0;
    static char url_buf[192];

    if (nargs != 1) {
        return jm_native_fail(st, JM_NE_PARAM, "升级网址需要一个参数：网址");
    }
    if (jm_value_text(args[0], &url, &url_len) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "升级网址的网址必须是文本");
    }
    if (url_len < 8 || url_len >= sizeof(url_buf)) {
        return jm_native_fail(st, JM_NE_PARAM, "网址 8–191 字节");
    }
    if (strncmp(url, "http://", 7) != 0 && strncmp(url, "https://", 8) != 0) {
        return jm_native_fail(st, JM_NE_PARAM, "只支持 http:// 或 https:// 网址");
    }
    if (!s_got_ip) {
        *out = jm_value_int(1);
        return JM_NATIVE_OK;
    }
    memcpy(url_buf, url, url_len);
    url_buf[url_len] = '\0';

    esp_http_client_config_t http_cfg;
    memset(&http_cfg, 0, sizeof(http_cfg));
    http_cfg.url = url_buf;
    http_cfg.timeout_ms = 20000;
    http_cfg.keep_alive_enable = false;
    http_cfg.crt_bundle_attach = esp_crt_bundle_attach;

    esp_https_ota_config_t ota_cfg;
    memset(&ota_cfg, 0, sizeof(ota_cfg));
    ota_cfg.http_config = &http_cfg;

    esp_err_t err = esp_https_ota(&ota_cfg);
    *out = jm_value_int(err == ESP_OK ? 0 : 2);
    return JM_NATIVE_OK;
}

static int n_ota_confirm(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    esp_err_t err = esp_ota_mark_app_valid_cancel_rollback();
    *out = jm_value_int(err == ESP_OK ? 0 : 4);
    return JM_NATIVE_OK;
}

static int n_ota_rollback(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    esp_err_t err = esp_ota_mark_app_invalid_rollback_and_reboot();
    *out = jm_value_int(err == ESP_OK ? 0 : 4);
    return JM_NATIVE_OK;
}

static int n_ota_slot(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    const esp_partition_t *p = esp_ota_get_running_partition();
    int slot = -1;
    if (p != NULL && p->type == ESP_PARTITION_TYPE_APP) {
        if (p->subtype == ESP_PARTITION_SUBTYPE_APP_OTA_0) {
            slot = 0;
        } else if (p->subtype == ESP_PARTITION_SUBTYPE_APP_OTA_1) {
            slot = 1;
        }
    }
    *out = jm_value_int(slot);
    return JM_NATIVE_OK;
}

static int n_ota_reboot(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    esp_restart();
    *out = jm_value_int(0);
    return JM_NATIVE_OK;
}

/* ---------------- BLE（Bluedroid GATT 服务端） ---------------- */

#define BLE_NAME_MAX   20
#define BLE_VALUE_MAX  180

enum {
    IDX_SVC,
    IDX_CHAR_RX_DECL,
    IDX_CHAR_RX_VAL,
    IDX_CHAR_TX_DECL,
    IDX_CHAR_TX_VAL,
    IDX_CHAR_TX_CFG,
    IDX_NB,
};

/* 状态服务（LI051）单独一张属性表：Bluedroid 要求每张表只有一个主服务。 */
enum {
    ST_IDX_SVC,
    ST_IDX_CHAR_DECL,
    ST_IDX_CHAR_VAL,
    ST_IDX_CHAR_CFG,
    ST_IDX_NB,
};

/* 6e400001-b5a3-f393-e0a9-e50e24dcca9e（服务）与 6e400002/6e400003（写/读+通知） */
static const uint8_t s_uuid_svc[16] = {
    0x9e, 0xca, 0xdc, 0x24, 0x0e, 0xe5, 0xa9, 0xe0,
    0x93, 0xf3, 0xa3, 0xb5, 0x01, 0x00, 0x40, 0x6e};
static const uint8_t s_uuid_rx[16] = {
    0x9e, 0xca, 0xdc, 0x24, 0x0e, 0xe5, 0xa9, 0xe0,
    0x93, 0xf3, 0xa3, 0xb5, 0x02, 0x00, 0x40, 0x6e};
static const uint8_t s_uuid_tx[16] = {
    0x9e, 0xca, 0xdc, 0x24, 0x0e, 0xe5, 0xa9, 0xe0,
    0x93, 0xf3, 0xa3, 0xb5, 0x03, 0x00, 0x40, 0x6e};
/* 6e400010-b5a3-f393-e0a9-e50e24dcca9e（状态服务）与 6e400011（状态特征） */
static const uint8_t s_uuid_svc2[16] = {
    0x9e, 0xca, 0xdc, 0x24, 0x0e, 0xe5, 0xa9, 0xe0,
    0x93, 0xf3, 0xa3, 0xb5, 0x10, 0x00, 0x40, 0x6e};
static const uint8_t s_uuid_st[16] = {
    0x9e, 0xca, 0xdc, 0x24, 0x0e, 0xe5, 0xa9, 0xe0,
    0x93, 0xf3, 0xa3, 0xb5, 0x11, 0x00, 0x40, 0x6e};

static const uint16_t s_uuid_pri = ESP_GATT_UUID_PRI_SERVICE;
static const uint16_t s_uuid_char_decl = ESP_GATT_UUID_CHAR_DECLARE;
static const uint16_t s_uuid_ccc = ESP_GATT_UUID_CHAR_CLIENT_CONFIG;
static const uint8_t s_prop_rx = ESP_GATT_CHAR_PROP_BIT_WRITE;
static const uint8_t s_prop_tx = ESP_GATT_CHAR_PROP_BIT_READ | ESP_GATT_CHAR_PROP_BIT_NOTIFY;
static const uint8_t s_prop_st = ESP_GATT_CHAR_PROP_BIT_READ | ESP_GATT_CHAR_PROP_BIT_NOTIFY;

static uint8_t s_tx_value[BLE_VALUE_MAX];
static uint8_t s_rx_value[BLE_VALUE_MAX];
static uint8_t s_ccc_value[2] = {0x00, 0x00};
static uint8_t s_status_value[BLE_VALUE_MAX];
static uint8_t s_status_ccc[2] = {0x00, 0x00};

static const esp_gatts_attr_db_t s_gatt_db[IDX_NB] = {
    [IDX_SVC] = {{ESP_GATT_AUTO_RSP},
                 {ESP_UUID_LEN_16, (uint8_t *)&s_uuid_pri, ESP_GATT_PERM_READ,
                  sizeof(s_uuid_svc), sizeof(s_uuid_svc), (uint8_t *)s_uuid_svc}},

    [IDX_CHAR_RX_DECL] = {{ESP_GATT_AUTO_RSP},
                          {ESP_UUID_LEN_16, (uint8_t *)&s_uuid_char_decl, ESP_GATT_PERM_READ,
                           sizeof(s_prop_rx), sizeof(s_prop_rx), (uint8_t *)&s_prop_rx}},
    [IDX_CHAR_RX_VAL] = {{ESP_GATT_AUTO_RSP},
                         {ESP_UUID_LEN_128, (uint8_t *)s_uuid_rx, ESP_GATT_PERM_WRITE,
                          BLE_VALUE_MAX, 0, s_rx_value}},

    [IDX_CHAR_TX_DECL] = {{ESP_GATT_AUTO_RSP},
                          {ESP_UUID_LEN_16, (uint8_t *)&s_uuid_char_decl, ESP_GATT_PERM_READ,
                           sizeof(s_prop_tx), sizeof(s_prop_tx), (uint8_t *)&s_prop_tx}},
    [IDX_CHAR_TX_VAL] = {{ESP_GATT_AUTO_RSP},
                         {ESP_UUID_LEN_128, (uint8_t *)s_uuid_tx, ESP_GATT_PERM_READ,
                          BLE_VALUE_MAX, 0, s_tx_value}},
    [IDX_CHAR_TX_CFG] = {{ESP_GATT_AUTO_RSP},
                         {ESP_UUID_LEN_16, (uint8_t *)&s_uuid_ccc,
                          ESP_GATT_PERM_READ | ESP_GATT_PERM_WRITE,
                          sizeof(s_ccc_value), sizeof(s_ccc_value), s_ccc_value}},
};

static const esp_gatts_attr_db_t s_gatt_db_st[ST_IDX_NB] = {
    [ST_IDX_SVC] = {{ESP_GATT_AUTO_RSP},
                    {ESP_UUID_LEN_16, (uint8_t *)&s_uuid_pri, ESP_GATT_PERM_READ,
                     sizeof(s_uuid_svc2), sizeof(s_uuid_svc2), (uint8_t *)s_uuid_svc2}},
    [ST_IDX_CHAR_DECL] = {{ESP_GATT_AUTO_RSP},
                          {ESP_UUID_LEN_16, (uint8_t *)&s_uuid_char_decl, ESP_GATT_PERM_READ,
                           sizeof(s_prop_st), sizeof(s_prop_st), (uint8_t *)&s_prop_st}},
    [ST_IDX_CHAR_VAL] = {{ESP_GATT_AUTO_RSP},
                         {ESP_UUID_LEN_128, (uint8_t *)s_uuid_st, ESP_GATT_PERM_READ,
                          BLE_VALUE_MAX, 0, s_status_value}},
    [ST_IDX_CHAR_CFG] = {{ESP_GATT_AUTO_RSP},
                         {ESP_UUID_LEN_16, (uint8_t *)&s_uuid_ccc,
                          ESP_GATT_PERM_READ | ESP_GATT_PERM_WRITE,
                          sizeof(s_status_ccc), sizeof(s_status_ccc), s_status_ccc}},
};

static esp_ble_adv_params_t s_adv_params = {
    .adv_int_min = 0x20,
    .adv_int_max = 0x40,
    .adv_type = ADV_TYPE_IND,
    .own_addr_type = BLE_ADDR_TYPE_PUBLIC,
    .channel_map = ADV_CHNL_ALL,
    .adv_filter_policy = ADV_FILTER_ALLOW_SCAN_ANY_CON_ANY,
};

static esp_ble_adv_data_t s_adv_data = {
    .set_scan_rsp = false,
    .include_name = true,
    .include_txpower = false,
    .min_interval = 0x20,
    .max_interval = 0x40,
    .appearance = 0,
    .manufacturer_len = 0,
    .p_manufacturer_data = NULL,
    .service_data_len = 0,
    .p_service_data = NULL,
    .service_uuid_len = 0,
    .p_service_uuid = NULL,
    .flag = ESP_BLE_ADV_FLAG_GEN_DISC | ESP_BLE_ADV_FLAG_BREDR_NOT_SPT,
};

static char s_ble_name[BLE_NAME_MAX + 1];
static bool s_ble_inited;
static volatile bool s_ble_connected;
static volatile bool s_ble_adv_on;
static esp_gatt_if_t s_gatts_if;
static uint16_t s_conn_id;
static uint16_t s_handles[IDX_NB];
static uint16_t s_handles_st[ST_IDX_NB];
static volatile uint16_t s_rx_len;
static volatile uint16_t s_tx_len;
static volatile uint16_t s_status_len;
static volatile bool s_ble_pairing;
static volatile bool s_ble_encrypted;
static uint32_t s_ble_passkey;
static esp_bd_addr_t s_peer_bda;
static volatile bool s_peer_valid;

static void ble_start_adv(void) {
    if (s_ble_adv_on) {
        return;
    }
    esp_ble_gap_start_advertising(&s_adv_params);
}

static void gap_cb(esp_gap_ble_cb_event_t event, esp_ble_gap_cb_param_t *param) {
    if (event == ESP_GAP_BLE_ADV_DATA_SET_COMPLETE_EVT) {
        ble_start_adv();
    } else if (event == ESP_GAP_BLE_ADV_START_COMPLETE_EVT) {
        s_ble_adv_on = true;
    } else if (event == ESP_GAP_BLE_SEC_REQ_EVT) {
        esp_ble_gap_security_rsp(param->ble_security.ble_req.bd_addr, true);
    } else if (event == ESP_GAP_BLE_PASSKEY_REQ_EVT) {
        esp_ble_passkey_reply(param->ble_security.ble_req.bd_addr, true, s_ble_passkey);
    } else if (event == ESP_GAP_BLE_NC_REQ_EVT) {
        esp_ble_confirm_reply(param->ble_security.ble_req.bd_addr, true);
    } else if (event == ESP_GAP_BLE_AUTH_CMPL_EVT) {
        s_ble_encrypted = param->ble_security.auth_cmpl.success;
    }
}

static void gatts_cb(esp_gatts_cb_event_t event, esp_gatt_if_t gatts_if,
                     esp_ble_gatts_cb_param_t *param) {
    switch (event) {
    case ESP_GATTS_REG_EVT: {
        s_gatts_if = gatts_if;
        esp_ble_gap_set_device_name(s_ble_name);
        /* 一张属性表只能有一个主服务，所以两个服务分两次建表（实例号 0 / 1）。 */
        esp_ble_gatts_create_attr_tab(s_gatt_db, gatts_if, IDX_NB, 0);
        esp_ble_gatts_create_attr_tab(s_gatt_db_st, gatts_if, ST_IDX_NB, 1);
        esp_ble_gap_config_adv_data(&s_adv_data);
        break;
    }
    case ESP_GATTS_CREAT_ATTR_TAB_EVT:
        if (param->add_attr_tab.status != ESP_GATT_OK) {
            break;
        }
        if (param->add_attr_tab.svc_inst_id == 0 && param->add_attr_tab.num_handle == IDX_NB) {
            memcpy(s_handles, param->add_attr_tab.handles, sizeof(s_handles));
            esp_ble_gatts_start_service(s_handles[IDX_SVC]);
        } else if (param->add_attr_tab.svc_inst_id == 1 &&
                   param->add_attr_tab.num_handle == ST_IDX_NB) {
            memcpy(s_handles_st, param->add_attr_tab.handles, sizeof(s_handles_st));
            esp_ble_gatts_start_service(s_handles_st[ST_IDX_SVC]);
        }
        break;
    case ESP_GATTS_CONNECT_EVT:
        s_gatts_if = gatts_if;
        s_conn_id = param->connect.conn_id;
        memcpy(s_peer_bda, param->connect.remote_bda, sizeof(s_peer_bda));
        s_peer_valid = true;
        s_ble_connected = true;
        s_ble_adv_on = false;
        s_ble_encrypted = false;
        if (s_ble_pairing) {
            esp_ble_set_encryption(s_peer_bda, ESP_BLE_SEC_ENCRYPT_MITM);
        }
        break;
    case ESP_GATTS_DISCONNECT_EVT:
        s_ble_connected = false;
        s_ble_adv_on = false;
        s_ble_encrypted = false;
        s_peer_valid = false;
        ble_start_adv();
        break;
    case ESP_GATTS_WRITE_EVT:
        if (param->write.handle == s_handles[IDX_CHAR_RX_VAL] && !param->write.is_prep) {
            uint16_t len = param->write.len;
            if (len > BLE_VALUE_MAX) {
                len = BLE_VALUE_MAX;
            }
            memcpy((void *)s_rx_value, param->write.value, len);
            s_rx_len = len;
        } else if (param->write.handle == s_handles[IDX_CHAR_TX_CFG] && param->write.len == 2) {
            s_ccc_value[0] = param->write.value[0];
            s_ccc_value[1] = param->write.value[1];
        } else if (param->write.handle == s_handles_st[ST_IDX_CHAR_CFG] && param->write.len == 2) {
            s_status_ccc[0] = param->write.value[0];
            s_status_ccc[1] = param->write.value[1];
        }
        break;
    default:
        break;
    }
}

static int n_ble_start(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    const char *name = NULL;
    uint32_t len = 0;

    if (nargs != 1) {
        return jm_native_fail(st, JM_NE_PARAM, "蓝牙启动需要一个参数：设备名");
    }
    if (jm_value_text(args[0], &name, &len) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "蓝牙启动的设备名必须是文本");
    }
    if (len == 0 || len > BLE_NAME_MAX) {
        return jm_native_fail(st, JM_NE_PARAM, "设备名 1–20 字节");
    }
    if (s_ble_inited) {
        *out = jm_value_int(0);
        return JM_NATIVE_OK;
    }

    memcpy(s_ble_name, name, len);
    s_ble_name[len] = '\0';

    if (nvs_init_once() != 0) {
        return jm_native_fail(st, JM_NE_HW, "NVS 初始化失败");
    }

    esp_bt_controller_config_t cfg = BT_CONTROLLER_INIT_CONFIG_DEFAULT();
    if (esp_bt_controller_init(&cfg) != ESP_OK) {
        return jm_native_fail(st, JM_NE_HW, "蓝牙控制器初始化失败");
    }
    if (esp_bt_controller_enable(ESP_BT_MODE_BLE) != ESP_OK) {
        return jm_native_fail(st, JM_NE_HW, "蓝牙控制器使能失败");
    }
    if (esp_bluedroid_init() != ESP_OK) {
        return jm_native_fail(st, JM_NE_HW, "Bluedroid 初始化失败");
    }
    if (esp_bluedroid_enable() != ESP_OK) {
        return jm_native_fail(st, JM_NE_HW, "Bluedroid 使能失败");
    }

    esp_ble_gap_register_callback(gap_cb);
    esp_ble_gatts_register_callback(gatts_cb);
    esp_ble_gatt_set_local_mtu(247);
    esp_ble_gatts_app_register(0);

    s_ble_inited = true;
    *out = jm_value_int(0);
    return JM_NATIVE_OK;
}

static int n_ble_connected(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    *out = jm_value_bool(s_ble_connected ? 1 : 0);
    return JM_NATIVE_OK;
}

static int n_ble_write(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    const char *text = NULL;
    uint32_t len = 0;

    if (nargs != 1) {
        return jm_native_fail(st, JM_NE_PARAM, "蓝牙写入需要一个参数：文本");
    }
    if (jm_value_text(args[0], &text, &len) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "蓝牙写入只接受文本");
    }
    if (len == 0 || len > BLE_VALUE_MAX) {
        return jm_native_fail(st, JM_NE_PARAM, "蓝牙写入 1–180 字节");
    }
    if (!s_ble_inited) {
        *out = jm_value_int(2);
        return JM_NATIVE_OK;
    }
    if (!s_ble_connected) {
        *out = jm_value_int(1);
        return JM_NATIVE_OK;
    }

    memcpy(s_tx_value, text, len);
    s_tx_len = (uint16_t)len;
    esp_ble_gatts_set_attr_value(s_handles[IDX_CHAR_TX_VAL], (uint16_t)len, s_tx_value);
    if ((s_ccc_value[0] & 0x01) != 0) {
        esp_ble_gatts_send_indicate(s_gatts_if, s_conn_id, s_handles[IDX_CHAR_TX_VAL],
                                    (uint16_t)len, s_tx_value, false);
    }
    *out = jm_value_int(0);
    return JM_NATIVE_OK;
}

static int n_ble_read(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)args;
    (void)nargs;
    return make_text(st, (const char *)s_rx_value, s_rx_len, out);
}

static int n_ble_pair(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t key = 0;
    if (nargs != 1) {
        return jm_native_fail(st, JM_NE_PARAM, "蓝牙配对需要一个参数：静态密码");
    }
    if (jm_value_to_int(args[0], &key) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "蓝牙配对的静态密码必须是整数");
    }
    if (key < 0 || key > 999999) {
        return jm_native_fail(st, JM_NE_PARAM, "静态密码范围 0–999999");
    }
    if (!s_ble_inited) {
        *out = jm_value_int(2);
        return JM_NATIVE_OK;
    }
    uint32_t passkey = (uint32_t)key;
    s_ble_passkey = passkey;
    uint8_t auth = ESP_LE_AUTH_REQ_SC_MITM_BOND;
    uint8_t iocap = ESP_IO_CAP_OUT;
    uint8_t key_size = 16;
    uint8_t init_key = ESP_BLE_ENC_KEY_MASK | ESP_BLE_ID_KEY_MASK;
    uint8_t rsp_key = ESP_BLE_ENC_KEY_MASK | ESP_BLE_ID_KEY_MASK;
    esp_ble_gap_set_security_param(ESP_BLE_SM_SET_STATIC_PASSKEY, &passkey, sizeof(passkey));
    esp_ble_gap_set_security_param(ESP_BLE_SM_AUTHEN_REQ_MODE, &auth, sizeof(auth));
    esp_ble_gap_set_security_param(ESP_BLE_SM_IOCAP_MODE, &iocap, sizeof(iocap));
    esp_ble_gap_set_security_param(ESP_BLE_SM_MAX_KEY_SIZE, &key_size, sizeof(key_size));
    esp_ble_gap_set_security_param(ESP_BLE_SM_SET_INIT_KEY, &init_key, sizeof(init_key));
    esp_ble_gap_set_security_param(ESP_BLE_SM_SET_RSP_KEY, &rsp_key, sizeof(rsp_key));
    s_ble_pairing = true;
    if (s_ble_connected && s_peer_valid) {
        esp_ble_set_encryption(s_peer_bda, ESP_BLE_SEC_ENCRYPT_MITM);
    }
    *out = jm_value_int(0);
    return JM_NATIVE_OK;
}

static int n_ble_encrypted(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    *out = jm_value_bool((s_ble_connected && s_ble_encrypted) ? 1 : 0);
    return JM_NATIVE_OK;
}

static int n_ble_status(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    const char *text = NULL;
    uint32_t len = 0;

    if (nargs != 1) {
        return jm_native_fail(st, JM_NE_PARAM, "蓝牙状态需要一个参数：文本");
    }
    if (jm_value_text(args[0], &text, &len) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "蓝牙状态只接受文本");
    }
    if (len == 0 || len > BLE_VALUE_MAX) {
        return jm_native_fail(st, JM_NE_PARAM, "蓝牙状态 1–180 字节");
    }
    if (!s_ble_inited) {
        *out = jm_value_int(2);
        return JM_NATIVE_OK;
    }
    if (!s_ble_connected) {
        *out = jm_value_int(1);
        return JM_NATIVE_OK;
    }
    memcpy(s_status_value, text, len);
    s_status_len = (uint16_t)len;
    esp_ble_gatts_set_attr_value(s_handles_st[ST_IDX_CHAR_VAL], (uint16_t)len, s_status_value);
    if ((s_status_ccc[0] & 0x01) != 0) {
        esp_ble_gatts_send_indicate(s_gatts_if, s_conn_id, s_handles_st[ST_IDX_CHAR_VAL],
                                    (uint16_t)len, s_status_value, false);
    }
    *out = jm_value_int(0);
    return JM_NATIVE_OK;
}

static int n_ble_status_read(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)args;
    (void)nargs;
    return make_text(st, (const char *)s_status_value, s_status_len, out);
}

static int n_ble_stop(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    if (s_ble_inited) {
        esp_ble_gap_stop_advertising();
        esp_bluedroid_disable();
        esp_bluedroid_deinit();
        esp_bt_controller_disable();
        esp_bt_controller_deinit();
        s_ble_inited = false;
        s_ble_connected = false;
        s_ble_adv_on = false;
        s_ble_pairing = false;
        s_ble_encrypted = false;
        s_peer_valid = false;
        s_status_len = 0;
    }
    *out = jm_value_int(0);
    return JM_NATIVE_OK;
}

/* ---------------- 系统 ---------------- */

static int n_sys_delay(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t ms = 0;
    if (arg_int(st, args, nargs, &ms, "延时毫秒需要一个参数：毫秒") != 0) {
        return -1;
    }
    if (ms < 0 || ms > 60000) {
        return jm_native_fail(st, JM_NE_PARAM, "延时毫秒范围 0–60000");
    }
    port_delay_ms((uint32_t)ms);
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

static int n_sys_millis(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    *out = jm_value_int((int32_t)port_uptime_ms());
    return JM_NATIVE_OK;
}

static int n_sys_micros(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    *out = jm_value_int((int32_t)esp_timer_get_time());
    return JM_NATIVE_OK;
}

static int n_sys_light_sleep(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t ms = 0;
    if (nargs != 1) {
        return jm_native_fail(st, JM_NE_PARAM, "休眠毫秒需要一个参数：毫秒");
    }
    if (jm_value_to_int(args[0], &ms) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "休眠毫秒的参数必须是整数");
    }
    if (ms < 1 || ms > 60000) {
        return jm_native_fail(st, JM_NE_PARAM, "休眠范围 1–60000 毫秒");
    }
    esp_err_t err = esp_sleep_enable_timer_wakeup((uint64_t)ms * 1000u);
    if (err == ESP_OK) {
        err = esp_light_sleep_start();
    }
    *out = jm_value_int(err == ESP_OK ? 0 : 4);
    return JM_NATIVE_OK;
}

static int n_sys_deep_sleep(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t sec = 0;
    if (nargs != 1) {
        return jm_native_fail(st, JM_NE_PARAM, "深睡秒需要一个参数：秒");
    }
    if (jm_value_to_int(args[0], &sec) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "深睡秒的参数必须是整数");
    }
    if (sec < 0 || sec > 3600) {
        return jm_native_fail(st, JM_NE_PARAM, "深睡范围 0–3600 秒（0 = 不定时，等已配置的唤醒源）");
    }
    if (sec > 0 && esp_sleep_enable_timer_wakeup((uint64_t)sec * 1000000u) != ESP_OK) {
        *out = jm_value_int(4);
        return JM_NATIVE_OK;
    }
    esp_deep_sleep_start();
    *out = jm_value_int(4);
    return JM_NATIVE_OK;
}

/* ---- 深睡唤醒源（LI060）：C3 的深睡 GPIO 唤醒只支持 GPIO0–5 ---- */

#define WAKE_PIN_MAX 5

static uint64_t s_wake_pin_mask;

static int n_sys_wake_pin(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t pin = 0;
    int32_t level = 0;
    if (nargs != 2) {
        return jm_native_fail(st, JM_NE_PARAM, "深睡唤醒脚需要两个参数：引脚, 电平");
    }
    if (jm_value_to_int(args[0], &pin) != 0 || jm_value_to_int(args[1], &level) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "深睡唤醒脚：参数必须是整数");
    }
    if (pin < 0 || pin > WAKE_PIN_MAX) {
        return jm_native_fail(st, JM_NE_PARAM, "深睡唤醒引脚只能是 0–5（C3 只有 GPIO0–GPIO5 支持深睡唤醒）");
    }
    if (level != 0 && level != 1) {
        return jm_native_fail(st, JM_NE_PARAM, "深睡唤醒电平只能是 0（低）或 1（高）");
    }
    s_wake_pin_mask |= (1ULL << pin);
    esp_err_t err = esp_deep_sleep_enable_gpio_wakeup(
        s_wake_pin_mask,
        level ? ESP_GPIO_WAKEUP_GPIO_HIGH : ESP_GPIO_WAKEUP_GPIO_LOW);
    if (err != ESP_OK) {
        s_wake_pin_mask &= ~(1ULL << pin);
        *out = jm_value_int(4);
        return JM_NATIVE_OK;
    }
    *out = jm_value_int(0);
    return JM_NATIVE_OK;
}

static int n_sys_wake_timer(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t sec = 0;
    if (nargs != 1) {
        return jm_native_fail(st, JM_NE_PARAM, "深睡唤醒定时需要一个参数：秒");
    }
    if (jm_value_to_int(args[0], &sec) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "深睡唤醒定时的参数必须是整数");
    }
    if (sec < 1 || sec > 3600) {
        return jm_native_fail(st, JM_NE_PARAM, "深睡唤醒定时范围 1–3600 秒");
    }
    if (esp_sleep_enable_timer_wakeup((uint64_t)sec * 1000000u) != ESP_OK) {
        *out = jm_value_int(4);
        return JM_NATIVE_OK;
    }
    *out = jm_value_int(0);
    return JM_NATIVE_OK;
}

static int n_sys_wake_reason(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    esp_sleep_wakeup_cause_t cause = esp_sleep_get_wakeup_cause();
    int32_t code = 2;
    if (cause == ESP_SLEEP_WAKEUP_TIMER) {
        code = 0;
    } else if (cause == ESP_SLEEP_WAKEUP_GPIO) {
        code = 1;
    }
    *out = jm_value_int(code);
    return JM_NATIVE_OK;
}

/* ---------------- 基础外设：引脚 / 定时器 / PWM / ADC / 总线 ---------------- */

/*
 * 与 F103 同名同参数：`导入 引脚/ADC/定时器/总线` 的源码不用改。
 * 差别只在引脚编号：ESP32-C3 直接用 GPIO 号 0–21（GPIO11–17 是片内 Flash，禁用）。
 */

#define PIN_MAX        21
#define PIN_FLASH_LO   11
#define PIN_FLASH_HI   17

static bool s_pin_out[PIN_MAX + 1];
static uint8_t s_pin_level[PIN_MAX + 1];
static bool s_timer_ready;
static int64_t s_timer_base;
static bool s_pwm_on;
static ledc_channel_t s_pwm_channel;

static bool pin_bad(int32_t pin) {
    return pin < 0 || pin > PIN_MAX || (pin >= PIN_FLASH_LO && pin <= PIN_FLASH_HI);
}

static void pin_as_output(int32_t pin) {
    gpio_config_t io;
    memset(&io, 0, sizeof(io));
    io.pin_bit_mask = 1ull << pin;
    io.mode = GPIO_MODE_INPUT_OUTPUT;
    io.pull_up_en = GPIO_PULLUP_DISABLE;
    io.pull_down_en = GPIO_PULLDOWN_DISABLE;
    io.intr_type = GPIO_INTR_DISABLE;
    gpio_config(&io);
    s_pin_out[pin] = true;
}

static void pin_as_input(int32_t pin) {
    gpio_config_t io;
    memset(&io, 0, sizeof(io));
    io.pin_bit_mask = 1ull << pin;
    io.mode = GPIO_MODE_INPUT;
    io.pull_up_en = GPIO_PULLUP_DISABLE;
    io.pull_down_en = GPIO_PULLDOWN_DISABLE;
    io.intr_type = GPIO_INTR_DISABLE;
    gpio_config(&io);
    s_pin_out[pin] = false;
}

static int n_pin_write(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t pin = 0;
    int32_t level = 0;
    if (nargs != 2) {
        return jm_native_fail(st, JM_NE_PARAM, "引脚写需要两个参数：引脚, 电平");
    }
    if (jm_value_to_int(args[0], &pin) != 0 || jm_value_to_int(args[1], &level) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "引脚写：参数必须是整数");
    }
    if (pin_bad(pin)) {
        return jm_native_fail(st, JM_NE_PARAM, "引脚范围 0–21（11–17 为片内 Flash 保留）");
    }
    if (level != 0 && level != 1) {
        return jm_native_fail(st, JM_NE_PARAM, "电平只能是 0 或 1");
    }
    if (!s_pin_out[pin]) {
        pin_as_output(pin);
    }
    gpio_set_level((gpio_num_t)pin, level);
    s_pin_level[pin] = (uint8_t)level;
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

static int n_pin_read(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t pin = 0;
    if (arg_int(st, args, nargs, &pin, "引脚读需要一个参数：引脚") != 0) {
        return -1;
    }
    if (pin_bad(pin)) {
        return jm_native_fail(st, JM_NE_PARAM, "引脚范围 0–21（11–17 为片内 Flash 保留）");
    }
    if (!s_pin_out[pin]) {
        pin_as_input(pin);
    }
    *out = jm_value_int(gpio_get_level((gpio_num_t)pin));
    return JM_NATIVE_OK;
}

static int n_pin_toggle(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t pin = 0;
    if (arg_int(st, args, nargs, &pin, "引脚翻转需要一个参数：引脚") != 0) {
        return -1;
    }
    if (pin_bad(pin)) {
        return jm_native_fail(st, JM_NE_PARAM, "引脚范围 0–21（11–17 为片内 Flash 保留）");
    }
    if (!s_pin_out[pin]) {
        pin_as_output(pin);
    }
    s_pin_level[pin] = (uint8_t)(s_pin_level[pin] ? 0 : 1);
    gpio_set_level((gpio_num_t)pin, s_pin_level[pin]);
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

static int n_uart_write(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    const char *s = NULL;
    uint32_t len = 0;
    if (nargs != 1) {
        return jm_native_fail(st, JM_NE_PARAM, "串口写需要一个参数：文本");
    }
    if (jm_value_text(args[0], &s, &len) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "串口写只接受文本");
    }
    jm_port_write(s, len);
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

static void busy_wait_us(int64_t us) {
    int64_t until = esp_timer_get_time() + us;
    while (esp_timer_get_time() < until) {
    }
}

static int n_delay(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t ms = 0;
    if (arg_int(st, args, nargs, &ms, "等待毫秒需要一个参数：毫秒") != 0) {
        return -1;
    }
    if (ms < 0 || ms > 60000) {
        return jm_native_fail(st, JM_NE_PARAM, "等待毫秒范围 0–60000");
    }
    busy_wait_us((int64_t)ms * 1000);
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

static int n_timer_init(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)args;
    if (nargs != 0) {
        return jm_native_fail(st, JM_NE_PARAM, "定时器初始化不接受参数");
    }
    s_timer_base = esp_timer_get_time();
    s_timer_ready = true;
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

static int n_timer_delay(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t ms = 0;
    if (arg_int(st, args, nargs, &ms, "定时器延时需要一个参数：毫秒") != 0) {
        return -1;
    }
    if (ms < 0 || ms > 60000) {
        return jm_native_fail(st, JM_NE_PARAM, "定时器延时范围 0–60000");
    }
    if (!s_timer_ready) {
        return jm_native_fail(st, JM_NE_STATE, "定时器未初始化，先调用 定时器初始化()");
    }
    busy_wait_us((int64_t)ms * 1000);
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

static int n_timer_count(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    if (!s_timer_ready) {
        *out = jm_value_int(0);
        return JM_NATIVE_OK;
    }
    *out = jm_value_int((int32_t)(esp_timer_get_time() - s_timer_base));
    return JM_NATIVE_OK;
}

static int n_pwm_start(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t pin = 0;
    int32_t freq = 0;
    int32_t duty = 0;
    if (nargs != 3) {
        return jm_native_fail(st, JM_NE_PARAM, "PWM启动需要三个参数：引脚, 频率赫兹, 占空比千分比");
    }
    if (jm_value_to_int(args[0], &pin) != 0 || jm_value_to_int(args[1], &freq) != 0 ||
        jm_value_to_int(args[2], &duty) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "PWM启动：参数必须是整数");
    }
    if (pin_bad(pin)) {
        return jm_native_fail(st, JM_NE_PARAM, "引脚范围 0–21（11–17 为片内 Flash 保留）");
    }
    if (freq < 1 || freq > 10000) {
        return jm_native_fail(st, JM_NE_PARAM, "PWM 频率范围 1–10000 Hz");
    }
    if (duty < 0 || duty > 1000) {
        return jm_native_fail(st, JM_NE_PARAM, "占空比范围 0–1000（千分比）");
    }

    ledc_timer_config_t tcfg;
    memset(&tcfg, 0, sizeof(tcfg));
    tcfg.speed_mode = LEDC_LOW_SPEED_MODE;
    tcfg.duty_resolution = LEDC_TIMER_10_BIT;
    tcfg.timer_num = LEDC_TIMER_0;
    tcfg.freq_hz = (uint32_t)freq;
    tcfg.clk_cfg = LEDC_AUTO_CLK;
    if (ledc_timer_config(&tcfg) != ESP_OK) {
        return jm_native_fail(st, JM_NE_HW, "LEDC 定时器配置失败");
    }

    s_pwm_channel = (ledc_channel_t)((uint32_t)pin % LEDC_CHANNEL_MAX);

    ledc_channel_config_t ccfg;
    memset(&ccfg, 0, sizeof(ccfg));
    ccfg.gpio_num = pin;
    ccfg.speed_mode = LEDC_LOW_SPEED_MODE;
    ccfg.channel = s_pwm_channel;
    ccfg.intr_type = LEDC_INTR_DISABLE;
    ccfg.timer_sel = LEDC_TIMER_0;
    ccfg.duty = 0;
    ccfg.hpoint = 0;
    if (ledc_channel_config(&ccfg) != ESP_OK) {
        return jm_native_fail(st, JM_NE_HW, "LEDC 通道配置失败");
    }
    ledc_set_duty(LEDC_LOW_SPEED_MODE, s_pwm_channel, (uint32_t)((duty * 1023) / 1000));
    ledc_update_duty(LEDC_LOW_SPEED_MODE, s_pwm_channel);
    s_pwm_on = true;
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

static int n_pwm_set_duty(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t duty = 0;
    if (arg_int(st, args, nargs, &duty, "PWM占空比需要一个参数：千分比") != 0) {
        return -1;
    }
    if (duty < 0 || duty > 1000) {
        return jm_native_fail(st, JM_NE_PARAM, "占空比范围 0–1000（千分比）");
    }
    if (!s_pwm_on) {
        return jm_native_fail(st, JM_NE_STATE, "PWM 未启动，先调用 PWM启动()");
    }
    ledc_set_duty(LEDC_LOW_SPEED_MODE, s_pwm_channel, (uint32_t)((duty * 1023) / 1000));
    ledc_update_duty(LEDC_LOW_SPEED_MODE, s_pwm_channel);
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

static int n_pwm_stop(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)args;
    if (nargs != 0) {
        return jm_native_fail(st, JM_NE_PARAM, "PWM停止不接受参数");
    }
    if (s_pwm_on) {
        ledc_stop(LEDC_LOW_SPEED_MODE, s_pwm_channel, 0);
        s_pwm_on = false;
    }
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

/* ADC：通道 0–4 对应 GPIO0–GPIO4，12 位、12 dB 衰减 */
static adc_oneshot_unit_handle_t s_adc;
static bool s_adc_ready;

static int n_adc_init(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)args;
    if (nargs != 0) {
        return jm_native_fail(st, JM_NE_PARAM, "ADC初始化不接受参数");
    }
    if (!s_adc_ready) {
        adc_oneshot_unit_init_cfg_t ucfg;
        memset(&ucfg, 0, sizeof(ucfg));
        ucfg.unit_id = ADC_UNIT_1;
        ucfg.ulp_mode = ADC_ULP_MODE_DISABLE;
        if (adc_oneshot_new_unit(&ucfg, &s_adc) != ESP_OK) {
            return jm_native_fail(st, JM_NE_HW, "ADC 单元初始化失败");
        }
        adc_oneshot_chan_cfg_t ccfg;
        memset(&ccfg, 0, sizeof(ccfg));
        ccfg.atten = ADC_ATTEN_DB_12;
        ccfg.bitwidth = ADC_BITWIDTH_12;
        for (int ch = 0; ch <= 4; ch++) {
            adc_oneshot_config_channel(s_adc, (adc_channel_t)ch, &ccfg);
        }
        s_adc_ready = true;
    }
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

static int n_adc_read(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t ch = 0;
    int raw = 0;
    if (arg_int(st, args, nargs, &ch, "ADC读需要一个参数：通道") != 0) {
        return -1;
    }
    if (ch < 0 || ch > 4) {
        return jm_native_fail(st, JM_NE_PARAM, "ADC 通道范围 0–4（GPIO0–GPIO4）");
    }
    if (!s_adc_ready) {
        return jm_native_fail(st, JM_NE_STATE, "ADC 未初始化，先调用 ADC初始化()");
    }
    if (adc_oneshot_read(s_adc, (adc_channel_t)ch, &raw) != ESP_OK) {
        return jm_native_fail(st, JM_NE_HW, "ADC 读取失败");
    }
    *out = jm_value_int((int32_t)raw);
    return JM_NATIVE_OK;
}

/* 总线：I2C（新 master 驱动）与 SPI2 主机 */
static i2c_master_bus_handle_t s_i2c_bus;
static uint32_t s_i2c_hz;
static i2c_master_dev_handle_t s_i2c_dev;
static uint16_t s_i2c_dev_addr;

static int n_i2c_init(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t scl = 0;
    int32_t sda = 0;
    int32_t khz = 0;
    if (nargs != 3) {
        return jm_native_fail(st, JM_NE_PARAM, "I2C初始化需要三个参数：SCL引脚, SDA引脚, 速率千赫兹");
    }
    if (jm_value_to_int(args[0], &scl) != 0 || jm_value_to_int(args[1], &sda) != 0 ||
        jm_value_to_int(args[2], &khz) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "I2C初始化：参数必须是整数");
    }
    if (pin_bad(scl) || pin_bad(sda) || scl == sda) {
        return jm_native_fail(st, JM_NE_PARAM, "I2C 引脚范围 0–21 且不能相同");
    }
    if (khz < 10 || khz > 400) {
        return jm_native_fail(st, JM_NE_PARAM, "I2C 速率范围 10–400 千赫兹");
    }
    if (s_i2c_bus != NULL) {
        i2c_del_master_bus(s_i2c_bus);
        s_i2c_bus = NULL;
        s_i2c_dev = NULL;
    }
    i2c_master_bus_config_t bcfg;
    memset(&bcfg, 0, sizeof(bcfg));
    bcfg.i2c_port = I2C_NUM_0;
    bcfg.sda_io_num = sda;
    bcfg.scl_io_num = scl;
    bcfg.clk_source = I2C_CLK_SRC_DEFAULT;
    bcfg.glitch_ignore_cnt = 7;
    bcfg.flags.enable_internal_pullup = true;
    if (i2c_new_master_bus(&bcfg, &s_i2c_bus) != ESP_OK) {
        s_i2c_bus = NULL;
        return jm_native_fail(st, JM_NE_HW, "I2C 总线初始化失败");
    }
    s_i2c_hz = (uint32_t)khz * 1000u;
    /* 扫描空地址时驱动会每个地址打一条 probe timeout，纯噪声，关掉这个 tag。 */
    esp_log_level_set("i2c.master", ESP_LOG_NONE);
    *out = jm_value_bool(1);
    return JM_NATIVE_OK;
}

static int i2c_dev_for(JmStateRef st, int32_t addr) {
    if (s_i2c_bus == NULL) {
        jm_native_fail(st, JM_NE_STATE, "I2C 未初始化，先调用 I2C初始化()");
        return -1;
    }
    if (addr < 0 || addr > 127) {
        jm_native_fail(st, JM_NE_PARAM, "I2C 设备地址范围 0–127");
        return -1;
    }
    if (s_i2c_dev != NULL && s_i2c_dev_addr == (uint16_t)addr) {
        return 0;
    }
    if (s_i2c_dev != NULL) {
        i2c_master_bus_rm_device(s_i2c_dev);
        s_i2c_dev = NULL;
    }
    i2c_device_config_t dcfg;
    memset(&dcfg, 0, sizeof(dcfg));
    dcfg.dev_addr_length = I2C_ADDR_BIT_LEN_7;
    dcfg.device_address = (uint16_t)addr;
    dcfg.scl_speed_hz = s_i2c_hz;
    if (i2c_master_bus_add_device(s_i2c_bus, &dcfg, &s_i2c_dev) != ESP_OK) {
        s_i2c_dev = NULL;
        jm_native_fail(st, JM_NE_HW, "I2C 设备挂载失败");
        return -1;
    }
    s_i2c_dev_addr = (uint16_t)addr;
    return 0;
}

static int n_i2c_write_block(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    uint8_t buf[6];
    int32_t addr = 0;
    int32_t ctrl = 0;
    uint8_t n;

    if (nargs < 3 || nargs > 8) {
        return jm_native_fail(st, JM_NE_PARAM, "I2C写块需要 3–8 个参数：地址, 控制字节, 数据…");
    }
    if (jm_value_to_int(args[0], &addr) != 0 || jm_value_to_int(args[1], &ctrl) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "I2C写块：地址与控制字节必须是整数");
    }
    buf[0] = (uint8_t)ctrl;
    n = 1;
    for (uint8_t i = 2; i < nargs; i++) {
        int32_t v = 0;
        if (jm_value_to_int(args[i], &v) != 0) {
            return jm_native_fail(st, JM_NE_TYPE, "I2C写块：数据必须是整数");
        }
        if (v < 0 || v > 255) {
            return jm_native_fail(st, JM_NE_PARAM, "I2C 数据字节范围 0–255");
        }
        buf[n++] = (uint8_t)v;
    }
    if (i2c_dev_for(st, addr) != 0) {
        return -1;
    }
    if (i2c_master_transmit(s_i2c_dev, buf, n, 100) != ESP_OK) {
        return jm_native_fail(st, JM_NE_HW, "I2C 写失败（无应答或总线错误）");
    }
    *out = jm_value_bool(1);
    return JM_NATIVE_OK;
}

static int n_i2c_write(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    return n_i2c_write_block(st, args, nargs, out);
}

static int n_i2c_probe(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t addr = 0;
    if (arg_int(st, args, nargs, &addr, "I2C探测需要一个参数：设备地址") != 0) {
        return -1;
    }
    if (addr < 0 || addr > 127) {
        return jm_native_fail(st, JM_NE_PARAM, "I2C 设备地址范围 0–127");
    }
    if (s_i2c_bus == NULL) {
        return jm_native_fail(st, JM_NE_STATE, "I2C 未初始化，先调用 I2C初始化()");
    }
    *out = jm_value_bool(i2c_master_probe(s_i2c_bus, (uint16_t)addr, 100) == ESP_OK ? 1 : 0);
    return JM_NATIVE_OK;
}

static spi_device_handle_t s_spi;
static bool s_spi_ready;

static int n_spi_init(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t sck = 0;
    int32_t miso = 0;
    int32_t mosi = 0;
    int32_t div = 0;
    if (nargs != 4) {
        return jm_native_fail(st, JM_NE_PARAM, "SPI初始化需要四个参数：SCK引脚, MISO引脚, MOSI引脚, 分频");
    }
    if (jm_value_to_int(args[0], &sck) != 0 || jm_value_to_int(args[1], &miso) != 0 ||
        jm_value_to_int(args[2], &mosi) != 0 || jm_value_to_int(args[3], &div) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "SPI初始化：参数必须是整数");
    }
    if (pin_bad(sck) || pin_bad(miso) || pin_bad(mosi)) {
        return jm_native_fail(st, JM_NE_PARAM, "SPI 引脚范围 0–21（11–17 为片内 Flash 保留）");
    }
    if (div != 2 && div != 4 && div != 8 && div != 16 && div != 32 && div != 64 && div != 128 &&
        div != 256) {
        return jm_native_fail(st, JM_NE_PARAM, "SPI 分频只能是 2/4/8/16/32/64/128/256");
    }
    if (s_spi_ready) {
        spi_bus_remove_device(s_spi);
        spi_bus_free(SPI2_HOST);
        s_spi_ready = false;
    }
    spi_bus_config_t bcfg;
    memset(&bcfg, 0, sizeof(bcfg));
    bcfg.mosi_io_num = mosi;
    bcfg.miso_io_num = miso;
    bcfg.sclk_io_num = sck;
    bcfg.quadwp_io_num = -1;
    bcfg.quadhd_io_num = -1;
    bcfg.max_transfer_sz = 16;
    if (spi_bus_initialize(SPI2_HOST, &bcfg, SPI_DMA_DISABLED) != ESP_OK) {
        return jm_native_fail(st, JM_NE_HW, "SPI 总线初始化失败");
    }
    spi_device_interface_config_t dcfg;
    memset(&dcfg, 0, sizeof(dcfg));
    dcfg.clock_speed_hz = 80 * 1000 * 1000 / div;
    dcfg.mode = 0;
    dcfg.spics_io_num = -1;
    dcfg.queue_size = 1;
    if (spi_bus_add_device(SPI2_HOST, &dcfg, &s_spi) != ESP_OK) {
        spi_bus_free(SPI2_HOST);
        return jm_native_fail(st, JM_NE_HW, "SPI 设备挂载失败");
    }
    s_spi_ready = true;
    *out = jm_value_bool(1);
    return JM_NATIVE_OK;
}

static int n_spi_transfer(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t v = 0;
    uint8_t tx[1];
    uint8_t rx[1] = {0};
    if (arg_int(st, args, nargs, &v, "SPI收发需要一个参数：数据字节") != 0) {
        return -1;
    }
    if (v < 0 || v > 255) {
        return jm_native_fail(st, JM_NE_PARAM, "SPI 数据字节范围 0–255");
    }
    if (!s_spi_ready) {
        return jm_native_fail(st, JM_NE_STATE, "SPI 未初始化，先调用 SPI初始化()");
    }
    tx[0] = (uint8_t)v;
    spi_transaction_t t;
    memset(&t, 0, sizeof(t));
    t.length = 8;
    t.tx_buffer = tx;
    t.rx_buffer = rx;
    if (spi_device_polling_transmit(s_spi, &t) != ESP_OK) {
        return jm_native_fail(st, JM_NE_HW, "SPI 收发失败");
    }
    *out = jm_value_int(rx[0]);
    return JM_NATIVE_OK;
}

static int n_spi_write_block(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    uint8_t buf[5];
    if (nargs < 1 || nargs > 5) {
        return jm_native_fail(st, JM_NE_PARAM, "SPI写块需要 1–5 个参数：数据字节…");
    }
    if (!s_spi_ready) {
        return jm_native_fail(st, JM_NE_STATE, "SPI 未初始化，先调用 SPI初始化()");
    }
    for (uint8_t i = 0; i < nargs; i++) {
        int32_t v = 0;
        if (jm_value_to_int(args[i], &v) != 0) {
            return jm_native_fail(st, JM_NE_TYPE, "SPI写块：数据必须是整数");
        }
        if (v < 0 || v > 255) {
            return jm_native_fail(st, JM_NE_PARAM, "SPI 数据字节范围 0–255");
        }
        buf[i] = (uint8_t)v;
    }
    spi_transaction_t t;
    memset(&t, 0, sizeof(t));
    t.length = (size_t)nargs * 8u;
    t.tx_buffer = buf;
    if (spi_device_polling_transmit(s_spi, &t) != ESP_OK) {
        return jm_native_fail(st, JM_NE_HW, "SPI 写失败");
    }
    *out = jm_value_nil();
    return JM_NATIVE_OK;
}

/* ---------------- 时间（SNTP） ---------------- */

/* 时区偏移（小时，默认 8 = 东八区）；对时成功后 time() 就是真实时间。 */
static int8_t s_tz_hours = 8;
static int s_sntp_started;

/* 当前 Unix 秒：对过时用系统时间，没对时退回「编译时刻 + 开机时长」。 */
static uint32_t time_unix_now(void) {
    time_t now = time(NULL);
    if ((uint32_t)now >= jm_time_epoch_base()) {
        return (uint32_t)now;
    }
    return jm_time_compile_epoch() + (uint32_t)(esp_timer_get_time() / 1000000);
}

static int n_time_set(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t tz = 0;
    int32_t timeout = 5000;
    if (jm_value_to_int(args[0], &tz) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "时区必须是整数小时");
    }
    if (tz < -12 || tz > 14) {
        return jm_native_fail(st, JM_NE_PARAM, "时区范围 -12..14");
    }
    if (nargs >= 2) {
        if (jm_value_to_int(args[1], &timeout) != 0) {
            return jm_native_fail(st, JM_NE_TYPE, "超时必须是整数毫秒");
        }
        if (timeout < 1000 || timeout > 30000) {
            return jm_native_fail(st, JM_NE_PARAM, "超时范围 1000–30000 毫秒");
        }
    }
    s_tz_hours = (int8_t)tz;
    if (!s_got_ip) {
        *out = jm_value_int(2); /* 未联网：只记时区，用软件计时 */
        return JM_NATIVE_OK;
    }
    if (!s_sntp_started) {
        esp_sntp_setoperatingmode(ESP_SNTP_OPMODE_POLL);
        esp_sntp_setservername(0, "ntp.aliyun.com");
        esp_sntp_setservername(1, "pool.ntp.org");
        esp_sntp_init();
        s_sntp_started = 1;
    }
    int64_t start = esp_timer_get_time();
    while ((uint32_t)time(NULL) < jm_time_epoch_base()) {
        if ((esp_timer_get_time() - start) / 1000 > timeout) {
            *out = jm_value_int(1); /* 超时 */
            return JM_NATIVE_OK;
        }
        vTaskDelay(pdMS_TO_TICKS(100));
    }
    *out = jm_value_int(0);
    return JM_NATIVE_OK;
}

static int n_time_stamp(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    *out = jm_value_int((int32_t)jm_time_since_epoch(time_unix_now()));
    return JM_NATIVE_OK;
}

static int n_time_format(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    int32_t tz = s_tz_hours;
    uint32_t ts = jm_time_since_epoch(time_unix_now());
    if (nargs >= 1) {
        int32_t v = 0;
        if (jm_value_to_int(args[0], &v) != 0) {
            return jm_native_fail(st, JM_NE_TYPE, "时间戳必须是整数");
        }
        ts = (uint32_t)v;
    }
    if (nargs >= 2) {
        if (jm_value_to_int(args[1], &tz) != 0) {
            return jm_native_fail(st, JM_NE_TYPE, "时区必须是整数小时");
        }
        if (tz < -12 || tz > 14) {
            return jm_native_fail(st, JM_NE_PARAM, "时区范围 -12..14");
        }
    }
    char buf[24];
    jm_time_format(ts, (int)tz, buf, sizeof buf);
    return make_text(st, buf, (uint32_t)strlen(buf), out);
}

static int n_time_zone(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)st;
    (void)args;
    (void)nargs;
    *out = jm_value_int(s_tz_hours);
    return JM_NATIVE_OK;
}

/* ---------------- 文件（LittleFS） ---------------- */

#define FS_BASE "/littlefs"
#define FS_MAX_PATH 80
#define FS_MAX_CONTENT 1024
#define FS_MAX_READ 2048
#define FS_MAX_NAMES 16
#define FS_NAME_LEN 32

/* 0 未尝试，1 已挂载，-1 挂载失败（分区不存在/格式化失败）。 */
static int s_fs_state;

static int fs_mount(void) {
    if (s_fs_state != 0) {
        return s_fs_state == 1 ? 0 : -1;
    }
    esp_vfs_littlefs_conf_t conf = {
        .base_path = FS_BASE,
        .partition_label = "storage",
        .format_if_mount_failed = true,
        .dont_mount = false,
    };
    esp_err_t err = esp_vfs_littlefs_register(&conf);
    if (err != ESP_OK) {
        ESP_LOGE("jishi-fs", "LittleFS 挂载失败：%s", esp_err_to_name(err));
        s_fs_state = -1;
        return -1;
    }
    s_fs_state = 1;
    return 0;
}

/* 校验相对路径并拼成 VFS 绝对路径：无前导 `/`、无 `..`、≤60 字节。 */
static int fs_path(JmStateRef st, JmValue v, char *out, size_t cap, int allow_empty) {
    const char *s = NULL;
    uint32_t n = 0;
    if (jm_value_text(v, &s, &n) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "路径必须是文本");
    }
    if (n > 60) {
        return jm_native_fail(st, JM_NE_PARAM, "路径最长 60 字节");
    }
    if (!allow_empty && n == 0) {
        return jm_native_fail(st, JM_NE_PARAM, "路径不能是空文本");
    }
    if (n > 0 && s[0] == '/') {
        return jm_native_fail(st, JM_NE_PARAM, "路径要写成相对路径（不要前导 /）");
    }
    for (uint32_t i = 0; i + 1 < n; i++) {
        if (s[i] == '.' && s[i + 1] == '.') {
            return jm_native_fail(st, JM_NE_PARAM, "路径不能含 ..");
        }
    }
    int m = snprintf(out, cap, FS_BASE "/%.*s", (int)n, s);
    if (m < 0 || (size_t)m >= cap) {
        return jm_native_fail(st, JM_NE_PARAM, "路径太长");
    }
    return 0;
}

/* 逐级建目录，已存在忽略。 */
static void fs_mkdirs(char *path) {
    for (char *p = path + 1; *p; p++) {
        if (*p != '/') {
            continue;
        }
        *p = '\0';
        mkdir(path, 0777);
        *p = '/';
    }
}

static int fs_read_text_arg(JmStateRef st, JmValue v, const char **s, uint32_t *n) {
    if (jm_value_text(v, s, n) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "内容必须是文本");
    }
    if (*n > FS_MAX_CONTENT) {
        return jm_native_fail(st, JM_NE_PARAM, "内容最长 1024 字节");
    }
    return 0;
}

static int n_fs_read(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    char path[FS_MAX_PATH];
    int32_t max = 512;
    if (nargs >= 2) {
        if (jm_value_to_int(args[1], &max) != 0) {
            return jm_native_fail(st, JM_NE_TYPE, "最大字节必须是整数");
        }
        if (max < 1 || max > FS_MAX_READ) {
            return jm_native_fail(st, JM_NE_PARAM, "最大字节范围 1–2048");
        }
    }
    if (fs_path(st, args[0], path, sizeof path, 0) != 0) {
        return -1;
    }
    if (fs_mount() != 0) {
        return jm_native_fail(st, JM_NE_HW, "存储区挂载失败");
    }
    FILE *f = fopen(path, "rb");
    if (!f) {
        *out = jm_value_nil();
        return JM_NATIVE_OK;
    }
    static char buf[FS_MAX_READ];
    size_t got = fread(buf, 1, (size_t)max, f);
    fclose(f);
    return make_text(st, buf, (uint32_t)got, out);
}

static int fs_write_common(JmStateRef st, const JmValue *args, JmValue *out, const char *mode) {
    char path[FS_MAX_PATH];
    const char *s = NULL;
    uint32_t n = 0;
    if (fs_path(st, args[0], path, sizeof path, 0) != 0) {
        return -1;
    }
    if (fs_read_text_arg(st, args[1], &s, &n) != 0) {
        return -1;
    }
    if (fs_mount() != 0) {
        return jm_native_fail(st, JM_NE_HW, "存储区挂载失败");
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
    if (fs_mount() != 0) {
        return jm_native_fail(st, JM_NE_HW, "存储区挂载失败");
    }
    struct stat sb;
    *out = jm_value_bool(stat(path, &sb) == 0);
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
    if (fs_mount() != 0) {
        return jm_native_fail(st, JM_NE_HW, "存储区挂载失败");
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
    return make_text(st, text, len, out);
}

static int n_fs_remove(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    (void)nargs;
    char path[FS_MAX_PATH];
    if (fs_path(st, args[0], path, sizeof path, 0) != 0) {
        return -1;
    }
    if (fs_mount() != 0) {
        return jm_native_fail(st, JM_NE_HW, "存储区挂载失败");
    }
    *out = jm_value_bool(remove(path) == 0);
    return JM_NATIVE_OK;
}

/* ---------------- 登记 ---------------- */

static const JmNativeEntry NET_TABLE[] = {
    ESP32C3_NET_TABLE_INIT
};

static const JmNativeEntry BLE_TABLE[] = {
    ESP32C3_BLE_TABLE_INIT
};

static const JmNativeEntry SYS_TABLE[] = {
    ESP32C3_SYS_TABLE_INIT
};

static const JmNativeEntry MQTT_TABLE[] = {
    ESP32C3_MQTT_TABLE_INIT
};

static const JmNativeEntry OTA_TABLE[] = {
    ESP32C3_OTA_TABLE_INIT
};

static const JmNativeEntry FS_TABLE[] = {
    ESP32C3_FS_TABLE_INIT
};

static const JmNativeEntry TIME_TABLE[] = {
    ESP32C3_TIME_TABLE_INIT
};

/*
 * 基础外设：名字与参数个数和 compiler/src/native_spec.rs 里的 `引脚/ADC/定时器/总线` 完全一致，
 * 只是实现换成 ESP32-C3 的驱动。这里手写表项（不用生成宏），因为规格里的表名/C 前缀属于 F103 侧。
 */
static const JmNativeEntry GPIO_TABLE[] = {
    {"引脚写", n_pin_write, 2u, 2u, 0u, 0u},
    {"引脚读", n_pin_read, 1u, 1u, 0u, 0u},
    {"引脚翻转", n_pin_toggle, 1u, 1u, 0u, 0u},
    {"串口写", n_uart_write, 1u, 1u, 0u, 0u},
    {"等待毫秒", n_delay, 1u, 1u, 0u, 0u},
};

static const JmNativeEntry ADC_TABLE[] = {
    {"ADC初始化", n_adc_init, 0u, 0u, 0u, 0u},
    {"ADC读", n_adc_read, 1u, 1u, 0u, 0u},
};

static const JmNativeEntry TIMER_TABLE[] = {
    {"定时器初始化", n_timer_init, 0u, 0u, 0u, 0u},
    {"定时器延时", n_timer_delay, 1u, 1u, 0u, 0u},
    {"定时器计数", n_timer_count, 0u, 0u, 0u, 0u},
    {"PWM启动", n_pwm_start, 3u, 3u, 0u, 0u},
    {"PWM占空比", n_pwm_set_duty, 1u, 1u, 0u, 0u},
    {"PWM停止", n_pwm_stop, 0u, 0u, 0u, 0u},
};

static const JmNativeEntry BUS_TABLE[] = {
    {"I2C初始化", n_i2c_init, 3u, 3u, 0u, 0u},
    {"I2C写", n_i2c_write, 3u, 3u, 0u, 0u},
    {"I2C写块", n_i2c_write_block, 3u, 8u, 0u, 0u},
    {"I2C探测", n_i2c_probe, 1u, 1u, 0u, 0u},
    {"SPI初始化", n_spi_init, 4u, 4u, 0u, 0u},
    {"SPI收发", n_spi_transfer, 1u, 1u, 0u, 0u},
    {"SPI写块", n_spi_write_block, 1u, 5u, 0u, 0u},
};

int esp32c3_native_register(void) {
    /* LI074：`板` 模块（板名/板载灯/时基单位/能力），值与实现都在运行时，三块板共用。 */
    if (jm_native_register_board_info() != 0) {
        return -1;
    }
    if (jm_native_register(NET_TABLE, (uint8_t)ESP32C3_NET_ENTRY_COUNT) != 0) {
        return -1;
    }
    if (jm_native_register(BLE_TABLE, (uint8_t)ESP32C3_BLE_ENTRY_COUNT) != 0) {
        return -1;
    }
    if (jm_native_register(SYS_TABLE, (uint8_t)ESP32C3_SYS_ENTRY_COUNT) != 0) {
        return -1;
    }
    if (jm_native_register(MQTT_TABLE, (uint8_t)ESP32C3_MQTT_ENTRY_COUNT) != 0) {
        return -1;
    }
    if (jm_native_register(OTA_TABLE, (uint8_t)ESP32C3_OTA_ENTRY_COUNT) != 0) {
        return -1;
    }
    if (jm_native_register(FS_TABLE, (uint8_t)ESP32C3_FS_ENTRY_COUNT) != 0) {
        return -1;
    }
    if (jm_native_register(TIME_TABLE, (uint8_t)ESP32C3_TIME_ENTRY_COUNT) != 0) {
        return -1;
    }
    if (jm_native_register(GPIO_TABLE, (uint8_t)(sizeof(GPIO_TABLE) / sizeof(GPIO_TABLE[0]))) != 0) {
        return -1;
    }
    if (jm_native_register(ADC_TABLE, (uint8_t)(sizeof(ADC_TABLE) / sizeof(ADC_TABLE[0]))) != 0) {
        return -1;
    }
    if (jm_native_register(TIMER_TABLE, (uint8_t)(sizeof(TIMER_TABLE) / sizeof(TIMER_TABLE[0]))) != 0) {
        return -1;
    }
    if (jm_native_register(BUS_TABLE, (uint8_t)(sizeof(BUS_TABLE) / sizeof(BUS_TABLE[0]))) != 0) {
        return -1;
    }
    return 0;
}
