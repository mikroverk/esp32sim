//! Device models that are not tied to a chip: the things a board wires to the pins, fed with
//! what the SoC model already decoded (GPIO levels, SPI bytes, RMT bit streams). A board owns
//! them and adds what is module-specific — pin numbers, the visible window of a glass, where
//! each LED of a chain sits physically.
pub mod aht20;
pub mod ak8963;
pub mod bmi160;
pub mod bma400;
pub mod amg8833;
pub mod bmi270;
pub mod qmc5883;
pub mod bmm150;
pub mod bmp180;
pub mod ms56xx;
pub mod bmp280;
pub mod bmp3;
pub mod co5300;
pub mod dcs_panel;
pub mod ft5x06;
pub mod icm20948;
pub mod imu_motion;
pub mod ina219;
pub mod lis2mdl;
pub mod lsm303dlhc;
pub mod ina226;
pub mod lsm6ds3;
pub mod mpu6500;
pub mod st_accel;
pub mod max30102;
pub mod max30100;
pub mod mono_lcd;
pub mod pointer_thermometer;
pub mod sht2x;
pub mod spi_bitbang;
pub mod st3215;
pub mod ssd1306;
pub mod tcs34725;
pub mod ws2812;

pub use aht20::{Aht20, AhtVariant, AHT20_ADDRESS};
pub use bmi270::{Bmi270, BMI270_ADDRESS};
pub use lsm6ds3::{Lsm6ds3, LSM6DS3_ADDRESS};
pub use pointer_thermometer::PointerThermometer;
pub use mono_lcd::{MonoPanel, Nt7534, Sh1106, SH1106_ADDRESS};
pub use bmm150::{Bmm150, Bmm150Trim};
pub use bmp180::{Bmp180, BMP180_ADDRESS};
pub use bmp280::{Bmp280, BMP280_ADDRESS};
pub use bmp3::{Bmp3, Bmp3Variant};
pub use dcs_panel::DcsPanel;
pub use ft5x06::{Ft5x06, Ft5x06Points, FT5X06_ADDRESS};
pub use icm20948::{Icm20948, Icm20948Input, Icm20948Pose, ICM20948_ADDRESS};
pub use ina219::{Ina219, Ina219Input, Ina219Shared};
pub use sht2x::{Sht2x, Sht2xVariant, SHT2X_ADDRESS};
pub use spi_bitbang::SpiBitBang;
pub use st3215::{St3215, St3215Bus};
pub use ssd1306::{Ssd1306, Ssd1306Shared, Ssd1306State, SSD1306_ADDRESS};
pub use tcs34725::{Tcs34725, TCS34725_ADDRESS};
pub use ws2812::Ws2812Chain;
