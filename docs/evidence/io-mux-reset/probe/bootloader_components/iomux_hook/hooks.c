// Snapshot the IO_MUX block before the bootloader touches a pad (only the ROM has run), print it
// after init: a USB-Serial-JTAG host attaches only some time after the reset.
#include <stdint.h>
#include "soc/reg_base.h"
#include "esp_rom_sys.h"
// .data, loaded by the ROM: bootloader_init clears .bss after this hook runs.
static uint32_t snap[64] = {1};
static uint32_t reason = 1;
void bootloader_hooks_include(void) {}
void bootloader_before_init(void) {
    for (int i = 0; i < 64; i++) snap[i] = *(volatile uint32_t *)(DR_REG_IO_MUX_BASE + 4 * i);
    reason = esp_rom_get_reset_reason(0);
}
void bootloader_after_init(void) {
    for (int round = 0; round < 2; round++) {
        esp_rom_delay_us(1500000);
        esp_rom_printf("iomux bl reset %u\n", (unsigned)reason);
        for (int i = 0; i < 64; i++) esp_rom_printf("iomux bl %02x %08x\n", 4 * i, (unsigned)snap[i]);
        esp_rom_printf("iomux bl done\n");
    }
}
