#include <string.h>
#include <stdio.h>
#include <stdlib.h>
#include <stdbool.h>

#include "freertos/FreeRTOS.h"
#include "freertos/event_groups.h"
#include "freertos/task.h"

#include "esp_err.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "esp_event.h"
#include "esp_netif.h"
#include "esp_wifi.h"
#include "nvs_flash.h"

#include "lwip/sockets.h"
#include "lwip/netdb.h"

#include "esp_bt.h"
#include "esp_bt_main.h"
#include "esp_gap_ble_api.h"
#include "esp_gatts_api.h"
#include "esp_gatt_common_api.h"

#include "jm_native.h"
#include "jm_native_table.h"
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

/* 极简 HTTP/1.0 GET：只取响应体前 max 字节，不做分块解码与重定向。 */
static int n_net_http_get(JmStateRef st, const JmValue *args, uint8_t nargs, JmValue *out) {
    const char *url = NULL;
    uint32_t url_len = 0;
    int32_t max_bytes = 0;
    static char rx[3072];

    if (nargs != 2) {
        return jm_native_fail(st, JM_NE_PARAM, "网络获取需要两个参数：网址, 最大字节");
    }
    if (jm_value_text(args[0], &url, &url_len) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "网络获取的网址必须是文本");
    }
    if (jm_value_to_int(args[1], &max_bytes) != 0) {
        return jm_native_fail(st, JM_NE_TYPE, "网络获取的最大字节必须是整数");
    }
    if (max_bytes < 1 || max_bytes > 512) {
        return jm_native_fail(st, JM_NE_PARAM, "最大字节范围 1–512");
    }
    if (!s_got_ip) {
        return make_text(st, "", 0, out);
    }

    /* 解析 http://主机[:端口]/路径 */
    const char *p = url;
    if (url_len < 7 || strncmp(p, "http://", 7) != 0) {
        return jm_native_fail(st, JM_NE_PARAM, "只支持 http:// 网址");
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
        return jm_native_fail(st, JM_NE_PARAM, "网址缺少主机名");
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
        snprintf(path, sizeof(path), "/");
    }

    struct addrinfo hints;
    struct addrinfo *res = NULL;
    memset(&hints, 0, sizeof(hints));
    hints.ai_family = AF_INET;
    hints.ai_socktype = SOCK_STREAM;
    char port_str[8];
    snprintf(port_str, sizeof(port_str), "%u", (unsigned)port);
    if (getaddrinfo(host, port_str, &hints, &res) != 0 || res == NULL) {
        return make_text(st, "", 0, out);
    }

    int sock = socket(res->ai_family, res->ai_socktype, res->ai_protocol);
    if (sock < 0) {
        freeaddrinfo(res);
        return make_text(st, "", 0, out);
    }
    struct timeval tv;
    tv.tv_sec = 5;
    tv.tv_usec = 0;
    setsockopt(sock, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
    setsockopt(sock, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));

    if (connect(sock, res->ai_addr, res->ai_addrlen) != 0) {
        close(sock);
        freeaddrinfo(res);
        return make_text(st, "", 0, out);
    }
    freeaddrinfo(res);

    char req[192];
    int req_len = snprintf(req, sizeof(req),
                           "GET %s HTTP/1.0\r\nHost: %s\r\nConnection: close\r\n\r\n", path, host);
    if (send(sock, req, (size_t)req_len, 0) < 0) {
        close(sock);
        return make_text(st, "", 0, out);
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

    char *body = strstr(rx, "\r\n\r\n");
    body = (body != NULL) ? body + 4 : rx;
    uint32_t body_len = (uint32_t)(total - (int)(body - rx));
    if (body_len > (uint32_t)max_bytes) {
        body_len = (uint32_t)max_bytes;
    }
    return make_text(st, body, body_len, out);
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

static const uint16_t s_uuid_pri = ESP_GATT_UUID_PRI_SERVICE;
static const uint16_t s_uuid_char_decl = ESP_GATT_UUID_CHAR_DECLARE;
static const uint16_t s_uuid_ccc = ESP_GATT_UUID_CHAR_CLIENT_CONFIG;
static const uint8_t s_prop_rx = ESP_GATT_CHAR_PROP_BIT_WRITE;
static const uint8_t s_prop_tx = ESP_GATT_CHAR_PROP_BIT_READ | ESP_GATT_CHAR_PROP_BIT_NOTIFY;

static uint8_t s_tx_value[BLE_VALUE_MAX];
static uint8_t s_rx_value[BLE_VALUE_MAX];
static uint8_t s_ccc_value[2] = {0x00, 0x00};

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
static volatile uint16_t s_rx_len;
static volatile uint16_t s_tx_len;

static void ble_start_adv(void) {
    if (s_ble_adv_on) {
        return;
    }
    esp_ble_gap_start_advertising(&s_adv_params);
}

static void gap_cb(esp_gap_ble_cb_event_t event, esp_ble_gap_cb_param_t *param) {
    (void)param;
    if (event == ESP_GAP_BLE_ADV_DATA_SET_COMPLETE_EVT) {
        ble_start_adv();
    } else if (event == ESP_GAP_BLE_ADV_START_COMPLETE_EVT) {
        s_ble_adv_on = true;
    }
}

static void gatts_cb(esp_gatts_cb_event_t event, esp_gatt_if_t gatts_if,
                     esp_ble_gatts_cb_param_t *param) {
    switch (event) {
    case ESP_GATTS_REG_EVT: {
        s_gatts_if = gatts_if;
        esp_ble_gap_set_device_name(s_ble_name);
        esp_ble_gatts_create_attr_tab(s_gatt_db, gatts_if, IDX_NB, 0);
        esp_ble_gap_config_adv_data(&s_adv_data);
        break;
    }
    case ESP_GATTS_CREAT_ATTR_TAB_EVT:
        if (param->add_attr_tab.status == ESP_GATT_OK && param->add_attr_tab.num_handle == IDX_NB) {
            memcpy(s_handles, param->add_attr_tab.handles, sizeof(s_handles));
            esp_ble_gatts_start_service(s_handles[IDX_SVC]);
        }
        break;
    case ESP_GATTS_CONNECT_EVT:
        s_gatts_if = gatts_if;
        s_conn_id = param->connect.conn_id;
        s_ble_connected = true;
        s_ble_adv_on = false;
        break;
    case ESP_GATTS_DISCONNECT_EVT:
        s_ble_connected = false;
        s_ble_adv_on = false;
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

int esp32c3_native_register(void) {
    if (jm_native_register(NET_TABLE, (uint8_t)ESP32C3_NET_ENTRY_COUNT) != 0) {
        return -1;
    }
    if (jm_native_register(BLE_TABLE, (uint8_t)ESP32C3_BLE_ENTRY_COUNT) != 0) {
        return -1;
    }
    if (jm_native_register(SYS_TABLE, (uint8_t)ESP32C3_SYS_ENTRY_COUNT) != 0) {
        return -1;
    }
    return 0;
}
