// A worst case for the classic bus's INT_ENA hold: the IDF UART driver enables TXFIFO_EMPTY (a raised source) on
// every uart_write_bytes, and the bus holds each newly enabled bit for ENA_HOLD re-derivations of the lines.
#include <stdio.h>
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "driver/uart.h"

void app_main(void) {
    ESP_ERROR_CHECK(uart_driver_install(UART_NUM_0, 1024, 1024, 0, NULL, 0));
    char buf[48];
    for (int i = 0; i < 20000; i++) {
        int n = snprintf(buf, sizeof buf, "line %d\n", i);
        uart_write_bytes(UART_NUM_0, buf, n);
    }
    uart_wait_tx_done(UART_NUM_0, portMAX_DELAY);
    uart_write_bytes(UART_NUM_0, "UART_STRESS_DONE\n", 17);
    uart_wait_tx_done(UART_NUM_0, portMAX_DELAY);
    for (;;) vTaskDelay(1000);
}
