// Snapshot the IO_MUX block at app_main, after the ROM, the bootloader and the app's startup.
#include <stdint.h>
#include "soc/reg_base.h"
#include "esp_rom_sys.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
void app_main(void) {
    static uint32_t snap[64];
    for (int i = 0; i < 64; i++) snap[i] = *(volatile uint32_t *)(DR_REG_IO_MUX_BASE + 4 * i);
    for (int round = 0; round < 3; round++) {
        for (int i = 0; i < 64; i++) esp_rom_printf("iomux app %02x %08x\n", 4 * i, (unsigned)snap[i]);
        esp_rom_printf("iomux app done\n");
        vTaskDelay(pdMS_TO_TICKS(1000));
    }
    for (;;) vTaskDelay(1000);
}
