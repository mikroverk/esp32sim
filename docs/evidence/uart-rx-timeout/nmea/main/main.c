// A GPS receiver's load: NMEA sentences at 9600 baud into UART1 through the ESP-IDF v5.5.5 UART driver with its
// defaults (rxfifo_full_thrhd 120, rx timeout 10 symbols), read line by line from the driver's event queue as a GPS
// library does. After 12 s it prints the receive-interrupt count (UART_DATA events), bytes and lines.
#include <stdio.h>
#include "freertos/FreeRTOS.h"
#include "freertos/queue.h"
#include "driver/uart.h"
#include "esp_timer.h"

void app_main(void) {
    uart_config_t cfg = { .baud_rate = 9600, .data_bits = UART_DATA_8_BITS, .parity = UART_PARITY_DISABLE,
                          .stop_bits = UART_STOP_BITS_1, .flow_ctrl = UART_HW_FLOWCTRL_DISABLE, .source_clk = UART_SCLK_DEFAULT };
    QueueHandle_t q;
    ESP_ERROR_CHECK(uart_param_config(UART_NUM_1, &cfg));
    ESP_ERROR_CHECK(uart_driver_install(UART_NUM_1, 2048, 0, 64, &q, 0));
    printf("NMEA ready\n");
    static uint8_t buf[512];
    int events = 0, touts = 0, bytes = 0, lines = 0;
    int64_t end = esp_timer_get_time() + 12000000;
    uart_event_t ev;
    while (esp_timer_get_time() < end) {
        if (!xQueueReceive(q, &ev, pdMS_TO_TICKS(100)) || ev.type != UART_DATA) continue;
        events++; touts += ev.timeout_flag;
        int n = uart_read_bytes(UART_NUM_1, buf, ev.size, 0);
        bytes += n;
        for (int i = 0; i < n; i++) lines += buf[i] == '\n';
    }
    printf("NMEA bytes=%d lines=%d events=%d tout_events=%d\n", bytes, lines, events, touts);
    printf("DONE\n");
}
