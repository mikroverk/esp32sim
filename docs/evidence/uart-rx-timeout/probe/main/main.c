// UART receive-timeout (RXFIFO_TOUT) probe, ESP-IDF v5.5.5.
//
// UART1 runs in internal loopback (CONF0.loopback), so its transmitter drives its own receiver and
// no wire is needed. All UART1 interrupts stay masked: the probe polls INT_RAW and the RX FIFO count
// with interrupts off on this core and timestamps every change with the CPU cycle counter. Times are
// printed in bit times of the configured baud, counted from TX_DONE (the transmitter has sent the
// last stop bit) and from the last RX FIFO count increment.
//
// Each case writes rx_tout_thrhd / rx_tout_en directly (raw register units, not through
// uart_set_rx_timeout), sends N bytes (optionally with a gap), then reacts to every TOUT as `mode`
// says. Output: one "R" line per run, parsed by tools in the evidence directory.
#include <stdio.h>
#include <string.h>
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "driver/uart.h"
#include "hal/uart_ll.h"
#include "soc/uart_struct.h"
#include "esp_cpu.h"
#include "esp_rom_sys.h"
#include "esp_clk_tree.h"
#include "esp_chip_info.h"

#define PORT 1
#define HW (&UART1)
#define MAXEV 8

enum mode {
    M_CLEAR,        // at each TOUT: clear INT_RAW.TOUT, leave the FIFO alone (does TOUT come back?)
    M_KEEP,         // never clear, never read: only the first rise is seen
    M_READ_ALL,     // at TOUT: read the whole FIFO, then clear
    M_READ_ONE,     // at TOUT: read one byte (FIFO stays non-empty), then clear
    M_DRAIN,        // read every byte as soon as the count shows it; clear TOUT when seen
    M_READ_NOCLR,   // at TOUT: read the whole FIFO, do not clear; clear only at the end of the window
};
static const char *mode_name[] = {"clear", "keep", "read_all", "read_one", "drain", "read_noclr"};

typedef struct {
    const char *name;
    uint32_t baud;
    int ref_tick;      // classic only: clock the UART from REF_TICK
    uint32_t thr;      // raw rx_tout_thrhd
    uint32_t thr_h3;   // classic only: MEM_CONF rx_tout_thrhd_h3
    int en;
    int n1, gap_bits, n2;   // n1 bytes, gap (bit times, after the first part's TX_DONE), n2 bytes
    int mode;
    uint32_t window_bits;   // poll this long after the last TX_DONE
} probe_case_t;

static void set_tout(uint32_t thr, uint32_t h3, int en) {
#if CONFIG_IDF_TARGET_ESP32
    HW->conf1.rx_tout_thrhd = thr & 0x7f;
    HW->mem_conf.rx_tout_thrhd_h3 = h3 & 7;
    HW->conf1.rx_tout_en = en;
#elif CONFIG_IDF_TARGET_ESP32S3 || CONFIG_IDF_TARGET_ESP32C3
    (void)h3;
    HW->mem_conf.rx_tout_thrhd = thr;
    HW->conf1.rx_tout_en = en;
#else
    (void)h3;
    HW->tout_conf_sync.rx_tout_thrhd = thr;
    HW->tout_conf_sync.rx_tout_en = en;
    uart_ll_update(HW);
#endif
}

static uint32_t cpu_hz;
static portMUX_TYPE mux = portMUX_INITIALIZER_UNLOCKED;

static void configure(const probe_case_t *c) {
    uart_config_t cfg = {
        .baud_rate = (int)c->baud, .data_bits = UART_DATA_8_BITS, .parity = UART_PARITY_DISABLE,
        .stop_bits = UART_STOP_BITS_1, .flow_ctrl = UART_HW_FLOWCTRL_DISABLE,
#if CONFIG_IDF_TARGET_ESP32
        .source_clk = c->ref_tick ? UART_SCLK_REF_TICK : UART_SCLK_APB,
#else
        .source_clk = UART_SCLK_DEFAULT,
#endif
    };
    ESP_ERROR_CHECK(uart_param_config(PORT, &cfg));
    uart_ll_set_loop_back(HW, true);
    uart_ll_set_rxfifo_full_thr(HW, 100);
    uart_ll_disable_intr_mask(HW, UART_LL_INTR_MASK);
#if !(CONFIG_IDF_TARGET_ESP32 || CONFIG_IDF_TARGET_ESP32S3 || CONFIG_IDF_TARGET_ESP32C3)
    uart_ll_update(HW);
#endif
}

static long BT(int32_t d, uint32_t bit) { return (long)((int64_t)d * 100 / (int64_t)bit); }
static uint8_t sink[160];

static void run(const probe_case_t *c, int rep) {
    configure(c);
    uint32_t actual = 0;
    uart_get_baudrate(PORT, &actual);
    esp_rom_delay_us(2000);
    uart_ll_rxfifo_rst(HW);
    set_tout(c->thr, c->thr_h3, c->en);
    uart_ll_clr_intsts_mask(HW, UART_LL_INTR_MASK);
    const uint32_t bit = cpu_hz / actual;   // CPU cycles per bit
    uint8_t tx[160];
    for (int i = 0; i < (int)sizeof tx; i++) tx[i] = 0x30 + (i % 64);

    uint32_t tout_t[MAXEV], tout_fifo[MAXEV]; int ntout = 0;
    uint32_t full_t = 0; int nfull = 0;
    uint32_t last_rx_t = 0, txdone_t = 0, txdone1_t = 0;
    uint32_t prev_cnt = 0, rx_total = 0;
    int phase = 0;   // 0 sending part 1, 1 gap, 2 part 2 sent, 3 window
    portENTER_CRITICAL(&mux);
    uint32_t t0 = esp_cpu_get_cycle_count();
    uart_ll_clr_intsts_mask(HW, UART_INTR_TX_DONE);
    uart_ll_write_txfifo(HW, tx, c->n1);
    uint32_t limit = 0;
    for (;;) {
        uint32_t now = esp_cpu_get_cycle_count();
        uint32_t raw = uart_ll_get_intraw_mask(HW);
        uint32_t cnt = uart_ll_get_rxfifo_len(HW);
        if (cnt > prev_cnt) { last_rx_t = now; rx_total += cnt - prev_cnt; }
        prev_cnt = cnt;
        if ((raw & UART_INTR_TX_DONE) && phase == 0) {
            txdone1_t = txdone_t = now;
            if (c->n2) { phase = 1; } else { phase = 3; limit = now + c->window_bits * bit; }
        }
        if (phase == 1 && now - txdone1_t >= (uint32_t)c->gap_bits * bit) {
            uart_ll_clr_intsts_mask(HW, UART_INTR_TX_DONE);
            uart_ll_write_txfifo(HW, tx + c->n1, c->n2);
            phase = 2;
        } else if (phase == 2 && (raw & UART_INTR_TX_DONE)) {
            txdone_t = now; phase = 3; limit = now + c->window_bits * bit;
        }
        if ((raw & UART_INTR_RXFIFO_FULL) && nfull == 0) { full_t = now; nfull = 1; }
        if (c->mode == M_DRAIN && cnt) {
            uart_ll_read_rxfifo(HW, sink, cnt); prev_cnt = 0;
        }
        if (raw & UART_INTR_RXFIFO_TOUT) {
            if (c->mode != M_KEEP && c->mode != M_READ_NOCLR) {
                if (ntout < MAXEV) { tout_t[ntout] = now; tout_fifo[ntout] = cnt; }
                ntout++;
                if (c->mode == M_READ_ALL && cnt) { uart_ll_read_rxfifo(HW, sink, cnt); prev_cnt = 0; }
                if (c->mode == M_READ_ONE && cnt) { uart_ll_read_rxfifo(HW, sink, 1); prev_cnt = cnt - 1; }
                uart_ll_clr_intsts_mask(HW, UART_INTR_RXFIFO_TOUT);
            } else if (ntout == 0) {
                tout_t[0] = now; tout_fifo[0] = cnt; ntout = 1;
                if (c->mode == M_READ_NOCLR && cnt) { uart_ll_read_rxfifo(HW, sink, cnt); prev_cnt = 0; }
            }
        }
        if (phase == 3 && (int32_t)(now - limit) >= 0) break;
        if (now - t0 > cpu_hz / 4) break;   // 250 ms hard stop
    }
    uint32_t end_raw = uart_ll_get_intraw_mask(HW);
    uint32_t end_cnt = uart_ll_get_rxfifo_len(HW);
    portEXIT_CRITICAL(&mux);
    // The USB-Serial/JTAG console takes the host for gone after a long critical section (no SOF interrupts seen) and
    // drops what is printed at once; let it see the host again first.
    vTaskDelay(pdMS_TO_TICKS(20));

    // bit times, two decimals, from TX_DONE (of the last part) and from the last RX count increment
    printf("R case=%s rep=%d baud=%lu thr=%lu h3=%lu en=%d n=%d+%d gap=%d mode=%s rx=%lu ntout=%d nfull=%d",
           c->name, rep, (unsigned long)actual, (unsigned long)c->thr, (unsigned long)c->thr_h3, c->en,
           c->n1, c->n2, c->gap_bits, mode_name[c->mode], (unsigned long)rx_total, ntout, nfull);
    printf(" rx_last-txdone=%ld", BT((int32_t)(last_rx_t - txdone_t), bit));
    if (nfull) printf(" full@txdone1=%ld", BT((int32_t)(full_t - txdone1_t), bit));
    printf(" tout@txdone=[");
    for (int i = 0; i < ntout && i < MAXEV; i++) printf("%s%ld", i ? "," : "", BT((int32_t)(tout_t[i] - txdone_t), bit));
    printf("] tout@lastrx=[");
    for (int i = 0; i < ntout && i < MAXEV; i++) printf("%s%ld", i ? "," : "", BT((int32_t)(tout_t[i] - last_rx_t), bit));
    printf("] tout_fifo=[");
    for (int i = 0; i < ntout && i < MAXEV; i++) printf("%s%lu", i ? "," : "", (unsigned long)tout_fifo[i]);
    printf("] end_raw_tout=%d end_cnt=%lu\n", !!(end_raw & UART_INTR_RXFIFO_TOUT), (unsigned long)end_cnt);
}

#define C(...) (probe_case_t){__VA_ARGS__}

void app_main(void) {
    esp_clk_tree_src_get_freq_hz(SOC_MOD_CLK_CPU, ESP_CLK_TREE_SRC_FREQ_PRECISION_EXACT, &cpu_hz);
    esp_chip_info_t info; esp_chip_info(&info);
    printf("PROBE uart_tout target=%s rev=%d cpu_hz=%lu idf=%s\n", CONFIG_IDF_TARGET, info.revision,
           (unsigned long)cpu_hz, esp_get_idf_version());
#ifdef PROBE_REFTICK
    // Second set (build-reftick.sh): the classic chip clocked from REF_TICK, as Arduino-ESP32 3.x configures every
    // UART at or below 250000 baud. One byte, first rise only, so the threshold is not cut short by the next byte.
    const probe_case_t cases[] = {
        C(.name="rt1", .baud=115200, .ref_tick=1, .thr=8,   .en=1, .n1=1, .mode=M_KEEP, .window_bits=2400),
        C(.name="rt1", .baud=115200, .ref_tick=1, .thr=16,  .en=1, .n1=1, .mode=M_KEEP, .window_bits=2400),
        C(.name="rt1", .baud=115200, .ref_tick=1, .thr=40,  .en=1, .n1=1, .mode=M_KEEP, .window_bits=2400),
        C(.name="rt1", .baud=115200, .ref_tick=1, .thr=80,  .en=1, .n1=1, .mode=M_KEEP, .window_bits=2400),
        C(.name="rt1", .baud=115200, .ref_tick=1, .thr=127, .en=1, .n1=1, .mode=M_KEEP, .window_bits=2400),
        C(.name="rt1", .baud=115200, .ref_tick=1, .thr=0, .thr_h3=1, .en=1, .n1=1, .mode=M_KEEP, .window_bits=2400),
        C(.name="rt1", .baud=9600, .ref_tick=1, .thr=8,   .en=1, .n1=1, .mode=M_KEEP, .window_bits=400),
        C(.name="rt1", .baud=9600, .ref_tick=1, .thr=40,  .en=1, .n1=1, .mode=M_KEEP, .window_bits=400),
        C(.name="rt1", .baud=9600, .ref_tick=1, .thr=80,  .en=1, .n1=1, .mode=M_KEEP, .window_bits=400),
        C(.name="rt1", .baud=9600, .ref_tick=1, .thr=127, .en=1, .n1=1, .mode=M_KEEP, .window_bits=400),
        C(.name="rt1", .baud=57600, .ref_tick=1, .thr=80, .en=1, .n1=1, .mode=M_KEEP, .window_bits=2400),
        C(.name="rt1", .baud=19200, .ref_tick=1, .thr=80, .en=1, .n1=1, .mode=M_KEEP, .window_bits=2400),
        // Arduino Serial's own setting at 115200 (timeout 1 symbol: 80), a burst, TOUT cleared at each rise
        C(.name="rt5", .baud=115200, .ref_tick=1, .thr=80, .en=1, .n1=5, .mode=M_CLEAR, .window_bits=2400),
        C(.name="rt5", .baud=115200, .ref_tick=1, .thr=80, .en=1, .n1=120, .mode=M_CLEAR, .window_bits=2400),
    };
#else
    const probe_case_t cases[] = {
        // threshold sweep, short burst (below rxfifo_full_thrhd = 100), TOUT cleared and the FIFO kept
        C(.name="thr", .baud=115200, .thr=1,   .en=1, .n1=5, .mode=M_CLEAR, .window_bits=400),
        C(.name="thr", .baud=115200, .thr=2,   .en=1, .n1=5, .mode=M_CLEAR, .window_bits=400),
        C(.name="thr", .baud=115200, .thr=10,  .en=1, .n1=5, .mode=M_CLEAR, .window_bits=400),
        C(.name="thr", .baud=115200, .thr=20,  .en=1, .n1=5, .mode=M_CLEAR, .window_bits=600),
        C(.name="thr", .baud=115200, .thr=126, .en=1, .n1=5, .mode=M_CLEAR, .window_bits=2400),
        C(.name="one", .baud=115200, .thr=10,  .en=1, .n1=1, .mode=M_CLEAR, .window_bits=400),
        // the same at 9600: does the count follow the baud?
        C(.name="baud9600", .baud=9600, .thr=10, .en=1, .n1=5, .mode=M_CLEAR, .window_bits=400),
        C(.name="baud9600", .baud=9600, .thr=2,  .en=1, .n1=5, .mode=M_CLEAR, .window_bits=400),
        // enable bit off, threshold 0
        C(.name="en0", .baud=115200, .thr=10, .en=0, .n1=5, .mode=M_CLEAR, .window_bits=2400),
        C(.name="thr0", .baud=115200, .thr=0, .en=1, .n1=5, .mode=M_CLEAR, .window_bits=600),
        // reactions at TOUT
        C(.name="keep", .baud=115200, .thr=10, .en=1, .n1=5, .mode=M_KEEP, .window_bits=600),
        C(.name="read_all", .baud=115200, .thr=10, .en=1, .n1=5, .mode=M_READ_ALL, .window_bits=600),
        C(.name="read_one", .baud=115200, .thr=10, .en=1, .n1=5, .mode=M_READ_ONE, .window_bits=600),
        C(.name="read_noclr", .baud=115200, .thr=10, .en=1, .n1=5, .mode=M_READ_NOCLR, .window_bits=600),
        C(.name="drain", .baud=115200, .thr=10, .en=1, .n1=5, .mode=M_DRAIN, .window_bits=600),
        // continuous burst above rxfifo_full_thrhd, and a burst with a gap
        C(.name="long", .baud=115200, .thr=10, .en=1, .n1=120, .mode=M_CLEAR, .window_bits=600),
        C(.name="long_drain", .baud=115200, .thr=10, .en=1, .n1=120, .mode=M_DRAIN, .window_bits=600),
        C(.name="gap", .baud=115200, .thr=10, .en=1, .n1=5, .gap_bits=200, .n2=5, .mode=M_CLEAR, .window_bits=600),
        C(.name="gap_short", .baud=115200, .thr=20, .en=1, .n1=5, .gap_bits=5, .n2=5, .mode=M_CLEAR, .window_bits=600),
#if CONFIG_IDF_TARGET_ESP32
        // the classic chip's high bits and its REF_TICK clock
        C(.name="h3", .baud=115200, .thr=2, .thr_h3=1, .en=1, .n1=5, .mode=M_CLEAR, .window_bits=2400),
        C(.name="reftick", .baud=9600, .ref_tick=1, .thr=10, .en=1, .n1=5, .mode=M_CLEAR, .window_bits=400),
        C(.name="reftick", .baud=9600, .ref_tick=1, .thr=80, .en=1, .n1=5, .mode=M_CLEAR, .window_bits=400),
#endif
    };
#endif
    for (int rep = 0; rep < 5; rep++) {
        for (size_t i = 0; i < sizeof cases / sizeof cases[0]; i++) { run(&cases[i], rep); fflush(stdout); vTaskDelay(pdMS_TO_TICKS(50)); }
    }
    printf("DONE\n");
    for (;;) vTaskDelay(1000);
}
