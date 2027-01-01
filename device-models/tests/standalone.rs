//! What another simulator does: hold a model as a `device_api::I2cDevice` and pass it a bus's bytes.
//! This crate depends only on `device-api`, so the test stops compiling if a model needs a chip.
use device_api::I2cDevice;
use device_models::{Bmp280, BMP280_ADDRESS};

#[test]
fn a_model_answers_a_host_that_is_not_esp32sim() {
    let mut bus: Vec<(u8, Box<dyn I2cDevice>)> = vec![(BMP280_ADDRESS, Box::new(Bmp280::new()))];
    let (at, dev) = &mut bus[0];
    assert!(!dev.start_address(*at, 0x10, false), "another device's address");
    assert!(dev.start_address(*at, BMP280_ADDRESS, false) && dev.write(0xD0), "select the ID register");
    assert!(dev.start_address(*at, BMP280_ADDRESS, true), "repeated start, read");
    assert_eq!(dev.read(), 0x58, "chip ID, BST-BMP280-DS001 table 18");
    dev.stop();
}
