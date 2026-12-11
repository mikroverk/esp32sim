// Dumps RTC_CNTL before the second-stage bootloader writes any of it: the state the mask ROM hands over.
#include <stdint.h>
#include "esp_rom_sys.h"
#include "soc/soc.h"

void bootloader_hooks_include(void) {}

void bootloader_before_init(void)
{
    esp_rom_printf("RTCDUMP BL reset=%d", (int)esp_rom_get_reset_reason(0));
    for (uint32_t off = 0; off <= 0xd4; off += 4) {
        esp_rom_printf(" %08x", REG_READ(DR_REG_RTCCNTL_BASE + off));
    }
    esp_rom_printf(" %08x\n", REG_READ(DR_REG_RTCCNTL_BASE + 0x13c));
}
