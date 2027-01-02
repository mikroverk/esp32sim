// UART1 reset values, and the receive timeout uart_driver_install / uart_set_rx_timeout derive from them (ESP-IDF v5.5.x).
//
// REG lines: UART1's non-zero registers after a register reset, before any driver call.
// RXTO lines: the time from the last of 5 bytes entering the FIFO (STATUS polled) to the driver's receive interrupt
// (uart_set_select_notif_callback runs in the ISR), for each order of the driver calls.
// Bytes: after "READY" a host puts "abcde" on UART1 (the emulator's --uart1-tcp); on a board nothing does, so the probe
// also sends them itself through the internal loopback, which the emulator does not model.
// Each case first writes back the register values captured at boot, which on silicon the driver's own register reset
// (uart_module_enable) already restores; case "reinstall" leaves them out to show whether that reset happens.
#include <stdio.h>
#include <string.h>
#include "freertos/FreeRTOS.h"
#include "freertos/queue.h"
#include "driver/uart.h"
#include "driver/uart_select.h"
#include "esp_timer.h"
#include "esp_private/periph_ctrl.h"
#include "hal/uart_ll.h"
#include "soc/uart_reg.h"

#define P UART_NUM_1
#define BYTES 5
#define ROUNDS 3
static volatile int64_t isr_us;
static uint32_t boot[0x40];

static void IRAM_ATTR on_rx(uart_port_t n, uart_select_notif_t w, BaseType_t *hp) { if (w == UART_SELECT_READ_NOTIF && !isr_us) isr_us = esp_timer_get_time(); }
static uint32_t reg(int off) { return REG_READ(REG_UART_BASE(1) + off); }

static void bus_on(bool reset) {
    PERIPH_RCC_ATOMIC() { uart_ll_enable_bus_clock(P, true); if (reset) { uart_ll_reset_register(P); } }
}
static void restore(void) {      // CLKDIV, CONF0, CONF1 as captured at boot
    bus_on(false);
    for (int off = 0x14; off <= 0x24; off += 4) if (off != 0x1c) REG_WRITE(REG_UART_BASE(1) + off, boot[off / 4]);
#ifdef UART_MEM_CONF_REG
    REG_WRITE(UART_MEM_CONF_REG(1), boot[(UART_MEM_CONF_REG(1) - REG_UART_BASE(1)) / 4]);
#endif
}
static const uart_config_t cfg8n1 = { .baud_rate = 115200, .data_bits = UART_DATA_8_BITS, .parity = UART_PARITY_DISABLE,
    .stop_bits = UART_STOP_BITS_1, .flow_ctrl = UART_HW_FLOWCTRL_DISABLE, .source_clk = UART_SCLK_DEFAULT };

static int threshold(void) {     // rx_tout_thrhd as programmed
#if CONFIG_IDF_TARGET_ESP32
    return (reg(0x24) >> 24) & 0x7f;
#elif CONFIG_IDF_TARGET_ESP32S3
    return (reg(0x60) >> 17) & 0x3ff;
#elif CONFIG_IDF_TARGET_ESP32C3
    return (reg(0x60) >> 16) & 0x3ff;
#else
    return (reg(0x64) >> 2) & 0x3ff;
#endif
}

static void measure(const char *name, QueueHandle_t q, esp_err_t err) {
    uint32_t c0 = reg(0x20);
    uart_ll_set_loop_back(UART_LL_GET_HW(1), true);
#if !(CONFIG_IDF_TARGET_ESP32 || CONFIG_IDF_TARGET_ESP32S3 || CONFIG_IDF_TARGET_ESP32C3)
    uart_ll_update(UART_LL_GET_HW(1));
#endif
    uart_flush_input(P); xQueueReset(q);
    uart_set_select_notif_callback(P, on_rx);
    for (int r = 0; r < ROUNDS; r++) {
        uart_event_t ev = { 0 };
        uint8_t buf[64]; int64_t last = 0, end;
        isr_us = 0;
        printf("READY %s %d\n", name, r); fflush(stdout); vTaskDelay(pdMS_TO_TICKS(20));
        uart_write_bytes(P, "abcde", BYTES);
        end = esp_timer_get_time() + 3000000;
        while (!isr_us && esp_timer_get_time() < end) {
            if (!last && uart_ll_get_rxfifo_len(UART_LL_GET_HW(1)) >= BYTES) last = esp_timer_get_time();
        }
        bool got = xQueueReceive(q, &ev, pdMS_TO_TICKS(100));
        int n = uart_read_bytes(P, buf, sizeof buf, 0);
        printf("RXTO %s round=%d err=%s conf0=0x%08lx thr=%d us=%lld event=%d timeout_flag=%d bytes=%d\n", name, r, esp_err_to_name(err),
               (unsigned long)c0, threshold(), last && isr_us ? isr_us - last : -1LL, got ? (int)ev.type : -1, ev.timeout_flag, n);
        vTaskDelay(pdMS_TO_TICKS(20));
    }
    uart_set_select_notif_callback(P, NULL);
    uart_driver_delete(P);
}

void app_main(void) {
    QueueHandle_t q;
    vTaskDelay(pdMS_TO_TICKS(500));
    printf("PROBE target=%s idf=%s\n", CONFIG_IDF_TARGET, IDF_VER);
    printf("UART0 conf0=0x%08lx\n", (unsigned long)REG_READ(REG_UART_BASE(0) + 0x20));
    bus_on(true);
    for (int off = 0x14; off < 0x100; off += 4) { boot[off / 4] = reg(off); if (boot[off / 4]) printf("REG 0x%02x 0x%08lx\n", off, (unsigned long)boot[off / 4]); }

    // install, timeout, then the frame format
    restore();
    ESP_ERROR_CHECK(uart_driver_install(P, 2048, 0, 16, &q, 0));
    esp_err_t e = uart_set_rx_timeout(P, 10);
    ESP_ERROR_CHECK(uart_param_config(P, &cfg8n1));
    measure("timeout_first", q, e);

    // the order of IDF's uart_echo and uart_events: the driver's own default of 10 symbols
    restore();
    ESP_ERROR_CHECK(uart_driver_install(P, 2048, 0, 16, &q, 0));
    ESP_ERROR_CHECK(uart_param_config(P, &cfg8n1));
    measure("install_first", q, ESP_OK);

    // control
    restore();
    ESP_ERROR_CHECK(uart_param_config(P, &cfg8n1));
    ESP_ERROR_CHECK(uart_driver_install(P, 2048, 0, 16, &q, 0));
    e = uart_set_rx_timeout(P, 10);
    measure("control", q, e);

    // never configured: the reset divider and format
    restore();
    ESP_ERROR_CHECK(uart_driver_install(P, 2048, 0, 16, &q, 0));
    e = uart_set_rx_timeout(P, 10);
    measure("no_config", q, e);

    // 5N1, deleted, installed again: uart_module_enable resets the registers
    restore();
    uart_config_t c5 = cfg8n1; c5.data_bits = UART_DATA_5_BITS;
    ESP_ERROR_CHECK(uart_driver_install(P, 2048, 0, 16, &q, 0));
    ESP_ERROR_CHECK(uart_param_config(P, &c5));
    uart_driver_delete(P);
    ESP_ERROR_CHECK(uart_driver_install(P, 2048, 0, 16, &q, 0));
    ESP_ERROR_CHECK(uart_param_config(P, &cfg8n1));
    measure("reinstall", q, ESP_OK);

    // last: divides by CLKDIV
    restore();
    ESP_ERROR_CHECK(uart_driver_install(P, 2048, 0, 16, &q, 0));
    uint32_t baud = 0;
    printf("BAUD...\n"); fflush(stdout); vTaskDelay(pdMS_TO_TICKS(50));
    e = uart_get_baudrate(P, &baud);
    printf("BAUD err=%s baud=%lu\n", esp_err_to_name(e), (unsigned long)baud);
    printf("DONE\n");
}
