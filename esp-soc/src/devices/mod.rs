//! Device models that are not tied to a chip: the things a board wires to the pins, fed with
//! what the SoC model already decoded (GPIO levels, SPI bytes, RMT bit streams). A board owns
//! them and adds what is module-specific — pin numbers, the visible window of a glass, where
//! each LED of a chain sits physically.
pub mod co5300;
pub mod dcs_panel;
pub mod i8080;
pub mod ili9225;
pub mod max6675;
pub mod shift_out;
pub mod spi_bitbang;
pub mod st3215;
pub mod ssd1351;
pub mod ssd1677;
pub mod st7920;
pub mod ws2812;

// The I2C models live in the `device-models` crate; these keep their old paths.
pub use device_models::{
    adxl345, aht20, ak8963, amg8833, axp2101, bma400, bmi160, bmi270, bmm150, bmp180, bmp280, bmp3, cardkb2,
    cst92xx, drv2605l, ft5x06, gpio_expander, icm20948, imu_motion, ina219, ina226, lis2mdl, lsm303dlhc,
    lsm6ds3, max30100, max30102, measured, mono_lcd, mpu6500, ms56xx, pcf85063, pcf8523, pn532,
    pointer_thermometer, qmc5883, rda5807m, serlcd, sht2x, si5351, ssd1306, st_accel, tcs34725, vl6180x,
    AHT20_ADDRESS, AXP2101_ADDRESS, Aht20, AhtVariant, Axp2101, Axp2101Shared, Axp2101State, BMI270_ADDRESS,
    BMP180_ADDRESS, BMP280_ADDRESS, Bmi270, Bmm150, Bmm150Trim, Bmp180, Bmp280, Bmp3, Bmp3Variant,
    CARDKB2_ADDRESS, CST9217, CST9220, CST92XX_ADDRESS, CST92XX_CONTACTS, CardKb2, Cst92xx, Cst92xxContacts,
    FT5X06_ADDRESS, Ft5x06, Ft5x06Points, ICM20948_ADDRESS, Icm20948, Icm20948Input, Icm20948Pose, Ina219,
    Ina219Input, Ina219Shared, LSM6DS3_ADDRESS, Lsm6ds3, Measured, MonoPanel, Nt7534, PCF85063_ADDRESS,
    Pcf85063, Pcf85063Shared, Pcf85063State, PointerThermometer, SH1106_ADDRESS, SHT2X_ADDRESS,
    SSD1306_ADDRESS, Sh1106, Sht2x, Sht2xVariant, Ssd1306, Ssd1306Shared, Ssd1306State, TCS34725_ADDRESS,
    Tcs34725, TouchState,
};

pub use dcs_panel::DcsPanel;
pub use i8080::I8080Bus;
pub use spi_bitbang::SpiBitBang;
pub use st3215::{St3215, St3215Bus};
pub use ssd1351::Ssd1351;
pub use ssd1677::{Ssd1677, SSD1677_HEIGHT, SSD1677_WIDTH};
pub use ws2812::Ws2812Chain;
