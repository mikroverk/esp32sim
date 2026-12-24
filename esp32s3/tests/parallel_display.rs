//! A `--board custom` 8080 panel driven through the S3's GPIO registers, as TFT_eSPI's parallel mode does.
use emu_core::Bus;
use esp_soc::board::{ConfigurableBoard, DeviceSpec};

// ESP-IDF v5.5.4 components/soc/esp32s3/register/soc/gpio_reg.h: GPIO_OUT_W1TS_REG 0x0008,
// GPIO_OUT_W1TC_REG 0x000c, GPIO_OUT1_W1TS_REG 0x0014, GPIO_OUT1_W1TC_REG 0x0018,
// GPIO_ENABLE_W1TS_REG 0x0024, GPIO_ENABLE_W1TC_REG 0x0028, GPIO_ENABLE1_W1TS_REG 0x0030,
// GPIO_FUNCn_OUT_SEL_CFG_REG 0x0554; io_mux_reg.h: MCU_SEL bits 12..14, FUN_IE bit 9.
// include/soc/gpio_sig_map.h: SIG_GPIO_OUT_IDX 256.
const GPIO: u32 = 0x6000_4000;
const WR: u32 = 1 << 11;
const RS: u32 = 1 << 10;
/// GPIO 38, in the second bank (OUT1).
const CS1: u32 = 1 << (38 - 32);
const D: [u32; 8] = [12, 13, 4, 5, 17, 18, 8, 3];

fn data(byte: u8) -> u32 { (0..8).filter(|i| byte >> i & 1 != 0).map(|i| 1 << D[i]).sum() }

struct Tft<'a>(&'a mut esp32s3::bus::SocBus);
impl Tft<'_> {
    fn w(&mut self, off: u32, v: u32) { self.0.write32(GPIO + off, v).unwrap(); }
    /// TFT_eSPI 2.5.43 Processors/TFT_eSPI_ESP32_S3.h, TFT_PARALLEL_8_BIT, D0 and WR below 32:
    /// `GPIO.out_w1tc = GPIO_DIR_MASK | WR; GPIO.out_w1ts = set_mask(C); WR_H`.
    fn write_8(&mut self, c: u8) { self.w(0x0c, data(0xff) | WR); self.w(0x08, data(c)); self.w(0x08, WR); }
    /// `writecommand`/`writedata`: CS_L (`GPIO.out1_w1tc`), DC_C or DC_D, the bytes, CS_H.
    fn send(&mut self, rs: bool, bytes: &[u8]) {
        self.w(0x18, CS1);
        self.w(if rs { 0x08 } else { 0x0c }, RS);
        for &b in bytes { self.write_8(b); }
        self.w(0x14, CS1);
    }
}

#[test]
fn tft_espi_parallel_gpio_writes_draw_on_a_custom_8080_panel() {
    let mut m = esp32s3::machine([0; 6]);
    m.bus.board = Box::new(ConfigurableBoard::new(vec![DeviceSpec::parse("11:10:38:12:13:4:5:17:18:8:3:ili9488").unwrap()], 1_000_000_000));
    let bus = &mut m.bus;
    for pin in D.iter().copied().chain([11, 10, 38]) {
        bus.write32(0x6000_9004 + 4 * pin, 1 << 12 | 1 << 9).unwrap();
        bus.write32(GPIO + 0x554 + 4 * pin, 256).unwrap();
    }
    let mut tft = Tft(bus);
    // init(): CS, WR and RS high, then every line an output.
    tft.w(0x14, CS1); tft.w(0x08, WR | RS);
    tft.w(0x24, data(0xff) | WR | RS); tft.w(0x30, CS1);
    // ILI9488_Init.h for TFT_PARALLEL_8_BIT: COLMOD 0x55, 16-bit colour; then setRotation(0), MADCTL 0x48.
    for (rs, bytes) in [(false, &[0x11][..]), (false, &[0x3a]), (true, &[0x55]), (false, &[0x29]), (false, &[0x36]), (true, &[0x48]),
                        (false, &[0x2a]), (true, &[0, 0, 0, 1]),
                        (false, &[0x2b]), (true, &[0, 0, 0, 0]), (false, &[0x2c]), (true, &[0xf8, 0x00])] {
        tft.send(rs, bytes);
    }
    // A read releases the data lines (`busDir(.., INPUT)`) and takes them back before writing again.
    tft.w(0x28, data(0xff)); tft.w(0x24, data(0xff));
    tft.send(true, &[0x07, 0xe0]);
    // With CS high the strobes reach nothing.
    tft.w(0x08, RS);
    for b in [0x00, 0x1f] { tft.write_8(b); }
    let (w, h, pixels, version) = m.bus.board.display().unwrap();
    assert_eq!((w, h), (320, 480));
    assert_eq!(&pixels[..3], &[0xf800, 0x07e0, 0], "two 16-bit pixels, the third strobed with CS high");
    assert_eq!(m.bus.board.display_label(0), "ILI9488 320×480 (8080)");
    assert!(version >= 2);
}
