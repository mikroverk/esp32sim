// How many instructions retire after a store to UART_INT_ENA that enables an already raised source before the
// CPU takes the interrupt (classic ESP32). Source: UART2 TXFIFO_EMPTY, raised while the TX FIFO is empty.
// After the INT_ENA store, markers 1..8 are stored one instruction each, then 9..64 every two instructions;
// the ISR records the last marker stored.
#include <stdio.h>
#include <string.h>
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "esp_intr_alloc.h"
#include "esp_attr.h"
#include "soc/uart_reg.h"
#include "soc/soc.h"
#include "soc/periph_defs.h"
#include "soc/rtc.h"
#include "esp_private/periph_ctrl.h"
#include "esp_rom_sys.h"

#define U 2
#define RUNS 1000
static volatile uint32_t g_marker, g_seen, g_hits;

static void IRAM_ATTR isr(void *arg) {
    g_seen = g_marker; g_hits++;
    WRITE_PERI_REG(UART_INT_ENA_REG(U), 0);
    WRITE_PERI_REG(UART_INT_CLR_REG(U), 0xffffffff);
}

static void IRAM_ATTR __attribute__((noinline)) probe(void) {
    uint32_t addr = UART_INT_ENA_REG(U), ena = UART_TXFIFO_EMPTY_INT_ENA;
    volatile uint32_t *m = &g_marker;
    __asm__ volatile(
        "movi a5, 1\n movi a6, 2\n movi a7, 3\n movi a8, 4\n movi a9, 5\n movi a10, 6\n movi a11, 7\n movi a12, 8\n movi a13, 8\n"
        "memw\n"
        "s32i %1, %0, 0\n"
        "s32i a5, %2, 0\n"
        "s32i a6, %2, 0\n"
        "s32i a7, %2, 0\n"
        "s32i a8, %2, 0\n"
        "s32i a9, %2, 0\n"
        "s32i a10, %2, 0\n"
        "s32i a11, %2, 0\n"
        "s32i a12, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        "addi a13, a13, 1\n s32i a13, %2, 0\n"
        :: "r"(addr), "r"(ena), "r"(m) : "a5", "a6", "a7", "a8", "a9", "a10", "a11", "a12", "a13", "memory");
}

static uint16_t hist[4][66];
static uint32_t missing[4], notraw[4];

static void measure(int slot) {
    for (int r = 0; r < RUNS; r++) {
        int spin = 0;
        while (!(READ_PERI_REG(UART_INT_RAW_REG(U)) & UART_TXFIFO_EMPTY_INT_RAW) && spin < 10000) spin++;
        if (spin == 10000) notraw[slot]++;
        g_marker = 0; g_seen = 0xff; uint32_t hits = g_hits;
        probe();
        for (volatile int i = 0; i < 100; i++) {}
        if (g_hits == hits) { missing[slot]++; WRITE_PERI_REG(UART_INT_ENA_REG(U), 0); continue; }
        hist[slot][g_seen <= 64 ? g_seen : 65]++;
    }
}

void app_main(void) {
    periph_module_enable(PERIPH_UART2_MODULE);
    WRITE_PERI_REG(UART_INT_ENA_REG(U), 0);
    WRITE_PERI_REG(UART_INT_CLR_REG(U), 0xffffffff);
    intr_handle_t h;
    ESP_ERROR_CHECK(esp_intr_alloc(ETS_UART2_INTR_SOURCE, ESP_INTR_FLAG_LEVEL1 | ESP_INTR_FLAG_IRAM, isr, NULL, &h));
    vTaskDelay(pdMS_TO_TICKS(500));
    printf("ENA_LATENCY start raw=%#lx conf1=%#lx\n", (unsigned long)READ_PERI_REG(UART_INT_RAW_REG(U)), (unsigned long)READ_PERI_REG(UART_CONF1_REG(U)));
    rtc_cpu_freq_config_t orig, cfg;
    rtc_clk_cpu_freq_get_config(&orig);
    const int mhz[4] = {240, 160, 80, 40};
    for (int s = 0; s < 4; s++) {
        if (!rtc_clk_cpu_freq_mhz_to_config(mhz[s], &cfg)) { printf("no config for %d MHz\n", mhz[s]); continue; }
        vTaskSuspendAll();
        rtc_clk_cpu_freq_set_config(&cfg);
        measure(s);
        rtc_clk_cpu_freq_set_config(&orig);
        xTaskResumeAll();
        vTaskDelay(pdMS_TO_TICKS(50));
    }
    for (int s = 0; s < 4; s++) {
        printf("ENA_LATENCY cpu=%d MHz runs=%d no_irq=%lu raw_not_set=%lu markers:", mhz[s], RUNS, (unsigned long)missing[s], (unsigned long)notraw[s]);
        for (int k = 0; k < 66; k++) if (hist[s][k]) printf(" %d:%u", k, hist[s][k]);
        printf("\n");
    }
    printf("ENA_LATENCY done\n");
}
