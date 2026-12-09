//! GPIO probes used by M5GFX 0.3.1 to identify the Cardputer ADV at boot.
use super::*;

#[derive(Default)]
struct ProbePins {
    board: CardputerAdv,
    cycle: VirtualCycle,
    enabled: u64,
    output: u64,
    edges: Vec<BoardEdge>,
}

impl ProbePins {
    fn drive(&mut self, pin: u8, level: Option<bool>) {
        let mask = 1 << pin;
        let previous = self.enabled & self.output & mask != 0;
        self.enabled = (self.enabled & !mask) | (u64::from(level.is_some()) << pin);
        self.output = (self.output & !mask) | (u64::from(level == Some(true)) << pin);
        let high = level == Some(true);
        let change = (high != previous).then_some((pin, high));
        self.cycle += 1;
        self.board.gpio_output_at(self.cycle, change.as_slice(), self.enabled, self.output);
        self.edges.extend(self.board.take_edges());
    }

    fn sample(&self, pin: u8) -> bool {
        self.edges.iter().rev().find(|edge| edge.pin == pin).is_none_or(|edge| edge.level)
    }

    fn spi_clock(&mut self) {
        self.drive(LCD_CLOCK, Some(true));
        self.drive(LCD_CLOCK, Some(false));
    }

    // Open-drain I2C lines go high when the master releases them.
    fn i2c_ack(&mut self, address: u8) -> bool {
        self.drive(I2C_SDA, Some(false)); // START, with SCL released
        self.drive(I2C_SCL, Some(false));
        for bit in (0..8).rev() {
            let low = ((address << 1) & (1 << bit)) == 0;
            self.drive(I2C_SDA, low.then_some(false));
            self.drive(I2C_SCL, None);
            self.drive(I2C_SCL, Some(false));
        }
        self.drive(I2C_SDA, None);
        self.drive(I2C_SCL, None);
        let ack = !self.sample(I2C_SDA);
        self.drive(I2C_SCL, Some(false));
        self.drive(I2C_SDA, Some(false));
        self.drive(I2C_SCL, None);
        self.drive(I2C_SDA, None); // STOP
        assert!(self.sample(I2C_SDA), "SDA released after STOP");
        ack
    }
}

#[test]
fn gpio_rddid_matches_the_cardputer_family_probe() {
    let mut pins = ProbePins::default();
    pins.drive(LCD_CLOCK, Some(false));
    pins.drive(LCD_CS, Some(true));
    pins.drive(LCD_DC, Some(true));
    pins.drive(LCD_CS, Some(false));
    pins.drive(LCD_DC, Some(false));
    for bit in (0..8).rev() {
        pins.drive(LCD_DATA, Some(0x04 & (1 << bit) != 0));
        pins.spi_clock();
    }
    pins.drive(LCD_DC, Some(true));
    pins.drive(LCD_DATA, None);
    pins.spi_clock(); // M5GFX skips one dummy bit before sampling the ID.
    let id = u32::from_le_bytes(std::array::from_fn(|_| {
        let mut byte = 0;
        for _ in 0..8 {
            byte = (byte << 1) | u8::from(pins.sample(LCD_DATA));
            pins.spi_clock();
        }
        byte
    }));
    pins.drive(LCD_CS, Some(true));
    assert_eq!(id & 0xFB, 0x81);
    assert_eq!(pins.board.released_inputs(), [LCD_DATA]);
}

#[test]
fn gpio_i2c_ack_distinguishes_the_adv_keypad_from_an_empty_address() {
    let mut pins = ProbePins::default();
    assert!(pins.i2c_ack(0x34), "the ADV detector expects a keypad at 0x34");
    assert!(!pins.i2c_ack(0x35), "an unpopulated address must leave SDA high");
}
