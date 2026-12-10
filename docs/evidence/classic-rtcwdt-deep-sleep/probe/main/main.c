// RTC watchdog during classic ESP32 deep sleep. Extends ../probe-3boot to five boots.
// Each boot dumps RTC_CNTL before the bootloader (hook) and at app_main entry.
// The boots:
//   boot 1 (power-on): arm the RWDT scenario and a 10 s timer wake, deep sleep
//   boot 2: what the scenario did; arm a 1 s timer wake only, deep sleep (control)
//   boot 3 (cause 5): arm RESET_SYSTEM awake and spin (cause 9)
//   boot 4: arm RESET_RTC awake and spin (cause 16 while running)
//   boot 5: done
#include <inttypes.h>
#include <stdio.h>

#include "esp_attr.h"
#include "esp_err.h"
#include "esp_rom_sys.h"
#include "esp_sleep.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "hal/efuse_hal.h"
#include "hal/wdt_hal.h"
#include "soc/rtc_cntl_reg.h"
#include "soc/soc.h"

static RTC_NOINIT_ATTR unsigned boots;
static RTC_NOINIT_ATTR uint32_t marker;

static void arm(wdt_stage_action_t a0, uint32_t t0, wdt_stage_action_t a1, uint32_t t1, bool in_sleep)
{
    wdt_hal_context_t wdt;
    wdt_hal_init(&wdt, WDT_RWDT, 0, false);
    wdt_hal_write_protect_disable(&wdt);
    if (in_sleep) {
        // The HAL pauses the RWDT in sleep by default. Let it count slow-clock ticks.
        REG_CLR_BIT(RTC_CNTL_WDTCONFIG0_REG, RTC_CNTL_WDT_PAUSE_IN_SLP);
    }
    wdt_hal_config_stage(&wdt, WDT_STAGE0, t0, a0);
    if (a1 != WDT_STAGE_ACTION_OFF) {
        wdt_hal_config_stage(&wdt, WDT_STAGE1, t1, a1);
    }
    wdt_hal_enable(&wdt);
    wdt_hal_write_protect_enable(&wdt);
}

void app_main(void)
{
    uint32_t regs[0xd8 / 4];
    for (int i = 0; i < 0xd8 / 4; ++i) {
        regs[i] = REG_READ(DR_REG_RTCCNTL_BASE + 4 * i);
    }
    int reset = esp_rom_get_reset_reason(0);
    if (reset == RESET_REASON_CHIP_POWER_ON) {
        boots = 0;
        marker = 0;
    }
    ++boots;
    printf("RTCDUMP APP reset=%d", reset);
    for (int i = 0; i < 0xd8 / 4; ++i) {
        printf(" %08" PRIx32, regs[i]);
    }
    printf(" %08" PRIx32 "\n", REG_READ(DR_REG_RTCCNTL_BASE + 0x13c));
    printf("RTCIODUMP APP");
    for (uint32_t off = 0; off <= 0xc8; off += 4) {
        printf(" %08" PRIx32, REG_READ(DR_REG_RTCIO_BASE + off));
    }
    printf("\n");
    // RTC slow-clock counter now: TIME_UPDATE latches it into TIME0/1, VALID is bit 30.
    REG_WRITE(RTC_CNTL_TIME_UPDATE_REG, RTC_CNTL_TIME_UPDATE);
    while (!(REG_READ(RTC_CNTL_TIME_UPDATE_REG) & RTC_CNTL_TIME_VALID)) {
    }
    uint64_t now = (uint64_t)REG_READ(RTC_CNTL_TIME1_REG) << 32 | REG_READ(RTC_CNTL_TIME0_REG);
    printf("PROBE boot=%u reset=%d reset1=%d wake=%d marker=%08" PRIx32 " rev=%u rtc_ticks=%" PRIu64 " SLEEP_EN=%d DG_WRAP_PD_EN=%d\n",
           boots, reset, esp_rom_get_reset_reason(1), (int)esp_sleep_get_wakeup_cause(), marker,
           (unsigned)efuse_hal_chip_revision(), now, !!(regs[0x18 / 4] & RTC_CNTL_SLEEP_EN),
           !!(regs[0x84 / 4] & RTC_CNTL_DG_WRAP_PD_EN));
    marker = 0x5a5a0000 | boots; // RTC slow memory: does the next reset keep it?
    fflush(stdout);
    switch (boots) {
    case 1:
#if CONFIG_PROBE_SYS
        arm(WDT_STAGE_ACTION_RESET_SYSTEM, 150000, WDT_STAGE_ACTION_OFF, 0, true);
#elif CONFIG_PROBE_RTC
        arm(WDT_STAGE_ACTION_RESET_RTC, 150000, WDT_STAGE_ACTION_OFF, 0, true);
#elif CONFIG_PROBE_CPU
        arm(WDT_STAGE_ACTION_RESET_CPU, 150000, WDT_STAGE_ACTION_OFF, 0, true);
#elif CONFIG_PROBE_SYS_RTC
        arm(WDT_STAGE_ACTION_RESET_SYSTEM, 150000, WDT_STAGE_ACTION_RESET_RTC, 300000, true);
#elif CONFIG_PROBE_INT_RTC
        arm(WDT_STAGE_ACTION_INT, 150000, WDT_STAGE_ACTION_RESET_RTC, 300000, true);
#elif CONFIG_PROBE_RTC_PAUSED
        arm(WDT_STAGE_ACTION_RESET_RTC, 150000, WDT_STAGE_ACTION_OFF, 0, false);
#endif
        ESP_ERROR_CHECK(esp_sleep_enable_timer_wakeup(10000000));
        esp_deep_sleep_start();
    case 2:
        ESP_ERROR_CHECK(esp_sleep_enable_timer_wakeup(1000000));
        esp_deep_sleep_start();
    case 3:
        arm(WDT_STAGE_ACTION_RESET_SYSTEM, 75000, WDT_STAGE_ACTION_OFF, 0, false);
        break;
    case 4:
        arm(WDT_STAGE_ACTION_RESET_RTC, 75000, WDT_STAGE_ACTION_OFF, 0, false);
        break;
    default:
        printf("PROBE done\n");
        return;
    }
    for (;;) {
        vTaskDelay(1);
    }
}
