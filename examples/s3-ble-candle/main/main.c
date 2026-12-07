// SPDX-License-Identifier: MIT
// A BLE candle for the unchanged WebBluetoothCG PLAYBULB Candle demo: the demo's GATT layout
// (service 0xFF02, Battery Service), with the colour driving an LED on GPIO 2.
#include <assert.h>
#include <stdio.h>
#include <string.h>
#include "driver/gpio.h"
#include "nvs_flash.h"
#include "nimble/nimble_port.h"
#include "nimble/nimble_port_freertos.h"
#include "host/ble_hs.h"
#include "services/gap/ble_svc_gap.h"
#include "services/gatt/ble_svc_gatt.h"

#define LED GPIO_NUM_2
#define NAME "esp32sim candle"
enum { NAME_ID = 1, COLOR_ID, EFFECT_ID, STATE_ID, BATTERY_ID };

static char name[21] = NAME;
static uint8_t color[4];            // white, red, green, blue
static uint8_t effect[8] = {0, 0, 0, 0, 0xff, 0, 0, 0};   // colour as above, mode (0xff none), 0, speed, 0
static uint8_t battery = 87;
static uint16_t state_handle;

static const ble_uuid16_t candle = BLE_UUID16_INIT(0xff02);

// The candle's state as its notifications carry it: the colour, then the effect's mode and speed.
static void state(uint8_t out[8])
{
    memcpy(out, effect[4] == 0xff ? color : effect, 4);
    memcpy(out + 4, effect + 4, 4);
}
static void show(const char *why)
{
    uint8_t s[8];
    state(s);
    int on = s[0] || s[1] || s[2] || s[3];   // the demo shows "Candle OFF" for black
    gpio_set_level(LED, on);
    printf("candle: %s color=%02x%02x%02x%02x mode=%02x led=%s\n", why, s[0], s[1], s[2], s[3], s[4], on ? "on" : "off");
    ble_gatts_chr_updated(state_handle);
}
static int store(struct os_mbuf *om, void *dst, uint16_t min, uint16_t max, uint16_t *len)
{
    uint16_t n = OS_MBUF_PKTLEN(om);
    if (n < min || n > max) return BLE_ATT_ERR_INVALID_ATTR_VALUE_LEN;
    return ble_hs_mbuf_to_flat(om, dst, max, len) == 0 ? 0 : BLE_ATT_ERR_UNLIKELY;
}
static int access(uint16_t conn, uint16_t attr, struct ble_gatt_access_ctxt *ctx, void *arg)
{
    (void)conn; (void)attr;
    int id = (int)(intptr_t)arg, rc = 0;
    uint16_t len = 0;
    uint8_t s[8];
    if (ctx->op == BLE_GATT_ACCESS_OP_READ_CHR) {
        switch (id) {
        case NAME_ID: rc = os_mbuf_append(ctx->om, name, strlen(name)); break;
        case COLOR_ID: rc = os_mbuf_append(ctx->om, color, sizeof color); break;
        case EFFECT_ID: rc = os_mbuf_append(ctx->om, effect, sizeof effect); break;
        case STATE_ID: state(s); rc = os_mbuf_append(ctx->om, s, sizeof s); break;
        case BATTERY_ID: rc = os_mbuf_append(ctx->om, &battery, 1); break;
        }
        return rc == 0 ? 0 : BLE_ATT_ERR_INSUFFICIENT_RES;
    }
    if (ctx->op != BLE_GATT_ACCESS_OP_WRITE_CHR) return BLE_ATT_ERR_UNLIKELY;
    switch (id) {
    case NAME_ID:
        if ((rc = store(ctx->om, name, 0, sizeof name - 1, &len))) return rc;
        name[len] = 0;
        printf("candle: name=\"%s\"\n", name);
        return 0;
    case COLOR_ID:
        if ((rc = store(ctx->om, color, 4, 4, &len))) return rc;
        effect[4] = 0xff;
        show("color");
        return 0;
    case EFFECT_ID:
        if ((rc = store(ctx->om, effect, 8, 8, &len))) return rc;
        show("effect");
        return 0;
    }
    return BLE_ATT_ERR_WRITE_NOT_PERMITTED;
}
#define CHR(uuid16, id, f, ...) { .uuid = BLE_UUID16_DECLARE(uuid16), .access_cb = access, .arg = (void *)(id), .flags = (f), __VA_ARGS__ }
static const struct ble_gatt_svc_def services[] = {
    {.type = BLE_GATT_SVC_TYPE_PRIMARY, .uuid = &candle.u,
     .characteristics = (const struct ble_gatt_chr_def[]) {
         CHR(0xffff, NAME_ID, BLE_GATT_CHR_F_READ | BLE_GATT_CHR_F_WRITE),
         CHR(0xfffc, COLOR_ID, BLE_GATT_CHR_F_READ | BLE_GATT_CHR_F_WRITE | BLE_GATT_CHR_F_WRITE_NO_RSP),
         CHR(0xfffb, EFFECT_ID, BLE_GATT_CHR_F_READ | BLE_GATT_CHR_F_WRITE),
         CHR(0x2a37, STATE_ID, BLE_GATT_CHR_F_READ | BLE_GATT_CHR_F_NOTIFY, .val_handle = &state_handle),
         {0}}},
    {.type = BLE_GATT_SVC_TYPE_PRIMARY, .uuid = BLE_UUID16_DECLARE(0x180f),
     .characteristics = (const struct ble_gatt_chr_def[]) {
         CHR(0x2a19, BATTERY_ID, BLE_GATT_CHR_F_READ | BLE_GATT_CHR_F_NOTIFY), {0}}},
    {0}
};
static void advertise(void);
static int gap(struct ble_gap_event *event, void *arg)
{
    (void)arg;
    switch (event->type) {
    case BLE_GAP_EVENT_CONNECT:
        printf("candle: connect status=%d\n", event->connect.status);
        if (event->connect.status) advertise();
        break;
    case BLE_GAP_EVENT_DISCONNECT:
        printf("candle: disconnected reason=0x%x\n", event->disconnect.reason);
        advertise();
        break;
    case BLE_GAP_EVENT_SUBSCRIBE:
        printf("candle: subscribe handle=0x%04x notify=%d\n", event->subscribe.attr_handle, event->subscribe.cur_notify);
        break;
    }
    return 0;
}
static void advertise(void)
{
    uint8_t address_type;
    assert(ble_hs_id_infer_auto(0, &address_type) == 0);
    const struct ble_hs_adv_fields fields = {.flags = BLE_HS_ADV_F_DISC_GEN | BLE_HS_ADV_F_BREDR_UNSUP,
        .uuids16 = (ble_uuid16_t *)&candle, .num_uuids16 = 1, .uuids16_is_complete = 1,
        .name = (uint8_t *)NAME, .name_len = sizeof NAME - 1, .name_is_complete = 1};
    assert(ble_gap_adv_set_fields(&fields) == 0);
    const struct ble_gap_adv_params params = {.conn_mode = BLE_GAP_CONN_MODE_UND,
        .disc_mode = BLE_GAP_DISC_MODE_GEN, .itvl_min = 0xa0, .itvl_max = 0xa0, .channel_map = 7};
    assert(ble_gap_adv_start(address_type, NULL, BLE_HS_FOREVER, &params, gap, NULL) == 0);
    puts("candle: advertising");
}
static void host(void *arg)
{
    (void)arg;
    nimble_port_run();
    nimble_port_freertos_deinit();
}
void app_main(void)
{
    gpio_reset_pin(LED);
    gpio_set_direction(LED, GPIO_MODE_OUTPUT);
    gpio_set_level(LED, 0);
    ESP_ERROR_CHECK(nvs_flash_init());
    ESP_ERROR_CHECK(nimble_port_init());
    ble_svc_gap_init();
    ble_svc_gatt_init();
    assert(ble_svc_gap_device_name_set(NAME) == 0);
    assert(ble_gatts_count_cfg(services) == 0);
    assert(ble_gatts_add_svcs(services) == 0);
    ble_hs_cfg.sync_cb = advertise;
    nimble_port_freertos_init(host);
}
