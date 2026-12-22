// Receive-interrupt count for a burst through the ESP-IDF v5.5.5 UART driver.
//
// Each round installs the driver (rxfifo_full_thrhd 120 and the RXFIFO_FULL / RXFIFO_TOUT interrupts, the driver's
// defaults), sets uart_set_rx_timeout(tout) and counts the driver's UART_DATA events, one per receive interrupt that
// moved bytes (timeout_flag set when RXFIFO_TOUT was among its causes), until the line has been quiet for 300 ms.
// Rounds 1-3 loop UART1 back to itself (CONF0.loopback) and send the burst with uart_write_bytes: a back-to-back
// stream on silicon (the emulator does not model the loopback). Rounds 4-6 receive on UART0, the console: the host
// sends the burst after "READY<round>". Built with the console on USB-Serial/JTAG (the C6 farm board), only rounds 1-3
// run.
#include <stdio.h>
#include <string.h>
#include "freertos/FreeRTOS.h"
#include "freertos/queue.h"
#include "driver/uart.h"
#include "hal/uart_ll.h"
#include "soc/uart_struct.h"

static uint8_t buf[1024];
static char burst[1001];

static void round_(int n, uart_port_t port, int tout, int len) {
    QueueHandle_t q;
    if (port == UART_NUM_1) {
        uart_config_t cfg = { .baud_rate = 115200, .data_bits = UART_DATA_8_BITS, .parity = UART_PARITY_DISABLE,
                              .stop_bits = UART_STOP_BITS_1, .flow_ctrl = UART_HW_FLOWCTRL_DISABLE, .source_clk = UART_SCLK_DEFAULT };
        ESP_ERROR_CHECK(uart_param_config(port, &cfg));
    }
    ESP_ERROR_CHECK(uart_driver_install(port, 2048, port == UART_NUM_1 ? 2048 : 0, 64, &q, 0));
    ESP_ERROR_CHECK(uart_set_rx_timeout(port, tout));
    if (port == UART_NUM_1) {
        uart_ll_set_loop_back(UART_LL_GET_HW(1), true);
#if !(CONFIG_IDF_TARGET_ESP32 || CONFIG_IDF_TARGET_ESP32S3 || CONFIG_IDF_TARGET_ESP32C3)
        uart_ll_update(UART_LL_GET_HW(1));
#endif
        uart_write_bytes(port, burst, len);
    } else {
        printf("READY%d\n", n);
        fflush(stdout);
        uart_wait_tx_done(UART_NUM_0, pdMS_TO_TICKS(100));
    }
    int events = 0, touts = 0, bytes = 0, other = 0;
    uart_event_t ev;
    TickType_t wait = port == UART_NUM_1 ? pdMS_TO_TICKS(1000) : pdMS_TO_TICKS(20000);
    while (xQueueReceive(q, &ev, wait)) {
        if (ev.type == UART_DATA) {
            events++; touts += ev.timeout_flag; bytes += uart_read_bytes(port, buf, ev.size, 0);
        } else other++;
        wait = pdMS_TO_TICKS(300);
    }
    uart_driver_delete(port);
    printf("RXSTAT round=%d port=%d tout=%d sent=%d bytes=%d events=%d tout_events=%d other=%d\n", n, port, tout, len, bytes, events, touts, other);
}

void app_main(void) {
    for (int i = 0; i < 1000; i++) burst[i] = "0123456789abcdefghijklmnopqrstuvwxyz"[i % 36];
    printf("RXCOUNT target=%s\n", CONFIG_IDF_TARGET);
    round_(1, UART_NUM_1, 1, 1000);
    round_(2, UART_NUM_1, 10, 1000);
    round_(3, UART_NUM_1, 10, 2);
#if CONFIG_ESP_CONSOLE_UART   // a board reached only through USB-Serial/JTAG has no host on UART0
    round_(4, UART_NUM_0, 1, 1000);
    round_(5, UART_NUM_0, 10, 1000);
    round_(6, UART_NUM_0, 10, 2);
#endif
    printf("DONE\n");
}
