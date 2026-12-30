use super::*;

#[test]
fn stopwatch_memory_defaults_preserve_other_boards_and_explicit_overrides() {
    for (board, flash, psram) in [("stopwatch", 16, 8), ("waveshare-amoled18-v2", 8, 2)] {
        let options = parse(&["esp32sim".into(), "--board".into(), board.into()], "esp32s3");
        let machine = setup_s3(&options);
        assert_eq!(machine.bus.flash.len(), flash << 20);
        assert_eq!(machine.bus.psram.len(), psram << 20);
    }
    let options = parse(&["esp32sim".into(), "--board".into(), "stopwatch".into(), "--flash-mb".into(), "8".into(), "--psram-mb".into(), "2".into()], "esp32s3");
    let machine = setup_s3(&options);
    assert_eq!(machine.bus.flash.len(), 8 << 20);
    assert_eq!(machine.bus.psram.len(), 2 << 20);
}

#[test]
fn efuse_options_reach_the_s3_efuse() {
    let (key_0, key_5) = (format!("0:{}", "11".repeat(32)), format!("5:{}{}", "00".repeat(31), "a5"));
    let args = ["esp32sim", "--efuse-user-data", "SN1234", "--efuse-hmac-key", &key_0, "--efuse-hmac-key", &key_5].map(String::from);
    let mut machine = setup_s3(&parse(&args, "esp32s3"));
    let mut last = [0; 32];
    last[31] = 0xa5;
    assert_eq!(machine.bus.read32(0x6000_707c).unwrap().to_le_bytes(), *b"SN12");
    assert_eq!(machine.bus.read32(0x6000_7080).unwrap().to_le_bytes(), *b"34\0\0");
    assert_eq!(machine.bus.periph.efuse.key(0), (8, [0x11; 32]));
    assert_eq!(machine.bus.periph.efuse.key(5), (8, last));
    assert_eq!(machine.bus.periph.efuse.key(1), (0, [0; 32]), "a block not named stays blank");
}

#[test]
fn custom_board_wires_devices_from_flags() {
    let args = [
        "esp32sim", "--board", "custom",
        "--device", "0:0x76:bmp280",
        "--device", "1:0x38:ft5x06",
    ].map(String::from);
    let options = parse(&args, "esp32s3");
    let machine = setup_s3(&options);
    assert_eq!(machine.bus.board.name(), "custom");
    assert!(machine.bus.periph.i2c[0].has_device(0x76), "BMP280 not attached on I2C0");
    assert!(machine.bus.periph.i2c[1].has_device(0x38), "FT5X06 not attached on I2C1");
    assert!(!machine.bus.periph.i2c[0].has_device(0x38), "nothing should be on I2C0:0x38");
}

#[test]
fn the_c6_takes_a_custom_board_with_a_ds18b20() {
    let args = ["esp32sim", "--board", "custom", "--device", "2:21.5:ds18b20"].map(String::from);
    let options = parse(&args, "esp32c6");
    assert_eq!(validate_timing(&options), Ok(()));
    let machine = setup_c6(&options);
    assert_eq!((machine.bus.board.name(), machine.bus.board.rmt_level_pins()), ("custom", 1 << 2));
    assert!(validate_timing(&parse(&args, "esp32c3")).unwrap_err().contains("require --chip s3 or c6"));
}

#[test]
fn custom_board_wires_rda5807m() {
    use esp_soc::board::{DeviceSpec, validate_specs};
    let radio = DeviceSpec::parse("0:0x10:rda5807m").unwrap();
    let other = DeviceSpec::parse("0:0x11:bmp280").unwrap();
    assert!(validate_specs(&[radio.clone(), other.clone()]).is_err());
    assert!(validate_specs(&[other, radio]).is_err());
    assert!(DeviceSpec::parse("0:0x12:rda5807m").is_err());
    let args = ["esp32sim", "--board", "custom", "--device", "0:0x10:rda5807m"].map(String::from);
    let machine = setup_s3(&parse(&args, "esp32s3"));
    assert!(machine.bus.periph.i2c[0].has_device(0x10));
}

#[test]
fn custom_board_wires_pcf8523() {
    let args = ["esp32sim", "--board", "custom", "--device", "0:0x68:pcf8523"].map(String::from);
    let machine = setup_s3(&parse(&args, "esp32s3"));
    assert!(machine.bus.periph.i2c[0].has_device(0x68));
    assert!(!machine.bus.periph.i2c[1].has_device(0x68));
}

#[test]
fn custom_board_wires_serlcd() {
    let args = ["esp32sim", "--board", "custom", "--device", "0:0x72:serlcd"].map(String::from);
    let machine = setup_s3(&parse(&args, "esp32s3"));
    assert!(machine.bus.periph.i2c[0].has_device(0x72));
    assert!(!machine.bus.periph.i2c[1].has_device(0x72));
}

#[test]
fn custom_board_wires_pn532() {
    let args = ["esp32sim", "--board", "custom", "--device", "0:0x24:pn532"].map(String::from);
    let machine = setup_s3(&parse(&args, "esp32s3"));
    assert!(machine.bus.periph.i2c[0].has_device(0x24));
}

#[test]
fn custom_board_wires_vl6180x() {
    let args = ["esp32sim", "--board", "custom", "--device", "0:0x30:vl6180x"].map(String::from);
    let machine = setup_s3(&parse(&args, "esp32s3"));
    assert!(machine.bus.periph.i2c[0].has_device(0x30));
    assert!(!machine.bus.periph.i2c[0].has_device(0x29));
    assert!(!machine.bus.periph.i2c[1].has_device(0x30));
}

#[test]
fn custom_board_wires_lis2mdl() {
    let args = ["esp32sim", "--board", "custom", "--device", "0:0x1e:lis2mdl"].map(String::from);
    let machine = setup_s3(&parse(&args, "esp32s3"));
    assert!(machine.bus.periph.i2c[0].has_device(0x1e));
}

#[test]
fn custom_board_wires_tcs34725() {
    let args = ["esp32sim", "--board", "custom", "--device", "0:0x29:tcs34725"].map(String::from);
    let machine = setup_s3(&parse(&args, "esp32s3"));
    assert!(machine.bus.periph.i2c[0].has_device(0x29));
    assert!(!machine.bus.periph.i2c[1].has_device(0x29));
}

#[test]
fn custom_board_wires_adxl345() {
    let args = ["esp32sim", "--board", "custom", "--device", "0:0x53:adxl345", "--device", "1:0x1d:adxl345"].map(String::from);
    let machine = setup_s3(&parse(&args, "esp32s3"));
    assert!(machine.bus.periph.i2c[0].has_device(0x53));
    assert!(machine.bus.periph.i2c[1].has_device(0x1d));
    assert!(!machine.bus.periph.i2c[1].has_device(0x53));
}

#[test]
fn custom_board_wires_mpu6500() {
    for model in ["mpu6500", "mpu6886", "mpu9250"] {
        let spec = format!("1:0x68:{model}");
        let args = ["esp32sim", "--board", "custom", "--device", &spec].map(String::from);
        let machine = setup_s3(&parse(&args, "esp32s3"));
        assert!(machine.bus.periph.i2c[1].has_device(0x68));
        assert!(!machine.bus.periph.i2c[0].has_device(0x68));
    }
}

#[test]
fn custom_board_rejects_mpu9250_compass_address_collision() {
    use esp_soc::board::{DeviceSpec, validate_specs};
    let imu = DeviceSpec::parse("0:0x68:mpu9250").unwrap();
    let other = DeviceSpec::parse("0:0x0c:bmp280").unwrap();
    assert!(validate_specs(&[imu.clone(), other.clone()]).is_err());
    assert!(validate_specs(&[other, imu]).is_err());
}

#[test]
fn custom_board_wires_ak8963_with_mpu9250() {
    let args = ["esp32sim", "--board", "custom", "--device", "1:0x68:mpu9250"].map(String::from);
    let machine = setup_s3(&parse(&args, "esp32s3"));
    assert!(machine.bus.periph.i2c[1].has_device(0x0c));
    assert!(!machine.bus.periph.i2c[0].has_device(0x0c));
}

#[test]
fn custom_board_wires_bmi160() {
    let args = ["esp32sim", "--board", "custom", "--device", "0:0x68:bmi160", "--device", "1:0x69:bmi160"].map(String::from);
    let machine = setup_s3(&parse(&args, "esp32s3"));
    assert!(machine.bus.periph.i2c[0].has_device(0x68));
    assert!(machine.bus.periph.i2c[1].has_device(0x69));
    assert!(!machine.bus.periph.i2c[0].has_device(0x69));
}

#[test]
fn custom_board_wires_bma400() {
    let args = ["esp32sim", "--board", "custom", "--device", "0:0x14:bma400", "--device", "1:0x15:bma400"].map(String::from);
    let machine = setup_s3(&parse(&args, "esp32s3"));
    assert!(machine.bus.periph.i2c[0].has_device(0x14));
    assert!(machine.bus.periph.i2c[1].has_device(0x15));
    assert!(!machine.bus.periph.i2c[0].has_device(0x15));
}

#[test]
fn custom_board_wires_qmc5883() {
    let args = ["esp32sim", "--board", "custom", "--device", "0:0x0d:qmc5883l", "--device", "1:0x2c:qmc5883p"].map(String::from);
    let machine = setup_s3(&parse(&args, "esp32s3"));
    assert!(machine.bus.periph.i2c[0].has_device(0x0d));
    assert!(machine.bus.periph.i2c[1].has_device(0x2c));
}

#[test]
fn custom_board_wires_st_accel() {
    for model in ["lis3dh", "lis2dw12"] {
        for addr in [0x18, 0x19] {
            let spec = format!("0:{addr:#x}:{model}");
            let args = ["esp32sim", "--board", "custom", "--device", &spec].map(String::from);
            let machine = setup_s3(&parse(&args, "esp32s3"));
            assert!(machine.bus.periph.i2c[0].has_device(addr));
            assert!(!machine.bus.periph.i2c[1].has_device(addr));
        }
    }
}

#[test]
fn custom_board_wires_lsm303dlhc() {
    let args = ["esp32sim", "--board", "custom", "--device", "0:0x19:lsm303dlhc-accel", "--device", "0:0x1e:lsm303dlhc-mag"].map(String::from);
    let machine = setup_s3(&parse(&args, "esp32s3"));
    assert!(machine.bus.periph.i2c[0].has_device(0x19));
    assert!(machine.bus.periph.i2c[0].has_device(0x1e));
    assert!(!machine.bus.periph.i2c[1].has_device(0x19));
    assert!(!machine.bus.periph.i2c[1].has_device(0x1e));
}

#[test]
fn custom_board_wires_ina226() {
    let args = ["esp32sim", "--board", "custom", "--device", "0:0x40:ina226"].map(String::from);
    let machine = setup_s3(&parse(&args, "esp32s3"));
    assert!(machine.bus.periph.i2c[0].has_device(0x40));
    assert!(!machine.bus.periph.i2c[1].has_device(0x40));
}

#[test]
fn custom_board_wires_amg8833() {
    let args = ["esp32sim", "--board", "custom", "--device", "0:0x69:amg8833"].map(String::from);
    let machine = setup_s3(&parse(&args, "esp32s3"));
    assert!(machine.bus.periph.i2c[0].has_device(0x69));
    assert!(!machine.bus.periph.i2c[1].has_device(0x69));
}

#[test]
fn custom_board_wires_max30102() {
    let args = ["esp32sim", "--board", "custom", "--device", "0:0x57:max30102"].map(String::from);
    let machine = setup_s3(&parse(&args, "esp32s3"));
    assert!(machine.bus.periph.i2c[0].has_device(0x57));
    assert!(!machine.bus.periph.i2c[1].has_device(0x57));
}

#[test]
fn custom_board_wires_ms56xx() {
    for (model, addr) in [("ms5611", "0x77"), ("ms5837", "0x76")] {
        let spec = format!("0:{addr}:{model}");
        let args = ["esp32sim".to_string(), "--board".into(), "custom".into(), "--device".into(), spec];
        let machine = setup_s3(&parse(&args, "esp32s3"));
        let addr = u8::from_str_radix(&addr[2..], 16).unwrap();
        assert!(machine.bus.periph.i2c[0].has_device(addr));
        assert!(!machine.bus.periph.i2c[1].has_device(addr));
    }
}

#[test]
fn custom_board_wires_max30100() {
    let args = ["esp32sim", "--board", "custom", "--device", "0:0x57:max30100"].map(String::from);
    let machine = setup_s3(&parse(&args, "esp32s3"));
    assert!(machine.bus.periph.i2c[0].has_device(0x57));
    assert!(!machine.bus.periph.i2c[1].has_device(0x57));
}

#[test]
fn custom_board_wires_bmp180() {
    let args = ["esp32sim", "--board", "custom", "--device", "0:0x77:bmp180"].map(String::from);
    let machine = setup_s3(&parse(&args, "esp32s3"));
    assert!(machine.bus.periph.i2c[0].has_device(0x77));
    assert!(!machine.bus.periph.i2c[1].has_device(0x77));
}

#[test]
fn custom_board_wires_ili948x() {
    for model in ["ili9486", "ili9488"] {
        let spec = format!("2:1:41:40:{model}");
        let args = ["esp32sim", "--board", "custom", "--device", &spec].map(String::from);
        let machine = setup_s3(&parse(&args, "esp32s3"));
        let (width, height, pixels, _) = machine.bus.board.display().unwrap();
        assert_eq!((width, height, pixels.len()), (320, 480, 320 * 480));
        let label = if model == "ili9486" { "ILI9486 320×480 (SPI)" } else { "ILI9488 320×480 (SPI)" };
        assert_eq!(machine.bus.board.display_label(0), label);
        assert!(machine.bus.board.uses_gpio_edges());
    }
}

#[test]
fn custom_board_wires_spi_and_gpio_without_i2c_addresses() {
    let args = [
        "esp32sim", "--board", "custom",
        "--device", "8:12:ws2812",
        "--device", "2:1:41:40:st7735",
        "--device", "2:368:448:16:co5300",
    ].map(String::from);
    let options = parse(&args, "esp32s3");
    let machine = setup_s3(&options);
    assert_eq!(machine.bus.board.name(), "custom");
    assert!(!machine.bus.periph.i2c[0].has_device(0x76), "SPI/GPIO specs must not land on I2C");
    assert!(machine.bus.board.leds().is_some(), "the WS2812 strip is attached");
    assert!(machine.bus.board.display().is_some(), "a panel is attached");
}

#[test]
fn custom_board_wires_thermometers() {
    let args = ["esp32sim", "--board", "custom", "--device", "0:0x48:tmp102", "--device", "1:0x48:max30205"].map(String::from);
    let options = parse(&args, "esp32s3");
    let machine = setup_s3(&options);
    assert!(machine.bus.periph.i2c[0].has_device(0x48));
    assert!(machine.bus.periph.i2c[1].has_device(0x48));
}

#[test]
fn custom_board_wires_bmp3_variants_on_both_buses() {
    let args = ["esp32sim", "--board", "custom", "--device", "0:0x76:bmp388", "--device", "1:0x77:bmp390"].map(String::from);
    let machine = setup_s3(&parse(&args, "esp32s3"));
    assert!(machine.bus.periph.i2c[0].has_device(0x76));
    assert!(machine.bus.periph.i2c[1].has_device(0x77));
}

#[test]
fn custom_board_wires_aht20_and_lsm6ds3_on_their_buses() {
    let args = [
        "esp32sim", "--board", "custom",
        "--device", "0:0x38:aht20",
        "--device", "1:0x6a:lsm6ds3",
    ].map(String::from);
    let options = parse(&args, "esp32s3");
    let machine = setup_s3(&options);
    assert_eq!(machine.bus.board.name(), "custom");
    assert!(machine.bus.periph.i2c[0].has_device(0x38), "AHT20 not attached on I2C0");
    assert!(machine.bus.periph.i2c[1].has_device(0x6a), "LSM6DS3 not attached on I2C1");
    assert!(!machine.bus.periph.i2c[0].has_device(0x6a), "LSM6DS3 belongs on I2C1");
}

#[test]
fn custom_board_wires_gpio_expander_variants() {
    for (model, address) in [("pcf8574", "0x20"), ("pcf8574a", "0x38"), ("mcp23008", "0x20"), ("mcp23017", "0x20")] {
        let device = format!("0:{address}:{model}");
        let args = ["esp32sim", "--board", "custom", "--device", &device].map(String::from);
        let machine = setup_s3(&parse(&args, "esp32s3"));
        let addr = u8::from_str_radix(&address[2..], 16).unwrap();
        assert!(machine.bus.periph.i2c[0].has_device(addr), "{model} not attached");
    }
}

#[test]
fn custom_board_wires_cardkb2() {
    let args = ["esp32sim", "--board", "custom", "--device", "0:0x5f:cardkb2"].map(String::from);
    let machine = setup_s3(&parse(&args, "esp32s3"));
    assert!(machine.bus.periph.i2c[0].has_device(0x5f));
}

#[test]
fn custom_board_wires_drv2605l() {
    let args = ["esp32sim", "--board", "custom", "--device", "0:0x5a:drv2605l"].map(String::from);
    let machine = setup_s3(&parse(&args, "esp32s3"));
    assert!(machine.bus.periph.i2c[0].has_device(0x5a));
}

#[test]
fn custom_board_wires_sht2x_variants() {
    for model in ["htu21d", "sht21", "si7021"] {
        let device = format!("0:0x40:{model}");
        let args = ["esp32sim", "--board", "custom", "--device", &device].map(String::from);
        let machine = setup_s3(&parse(&args, "esp32s3"));
        assert!(machine.bus.periph.i2c[0].has_device(0x40), "{model} not attached");
    }
}

#[test]
fn custom_board_wires_aht_variants() {
    for (model, address) in [("aht10", "0x38"), ("aht10", "0x39"), ("aht21", "0x38")] {
        let spec = format!("0:{address}:{model}");
        let args = ["esp32sim", "--board", "custom", "--device", &spec].map(String::from);
        let machine = setup_s3(&parse(&args, "esp32s3"));
        assert!(machine.bus.periph.i2c[0].has_device(u8::from_str_radix(&address[2..], 16).unwrap()));
    }
}

#[test]
fn custom_board_accepts_scripted_sensor_motion() {
    let args = [
        "esp32sim", "--board", "custom",
        "--device", "0:0x38:aht20",
        "--device", "1:0x6a:lsm6ds3",
        "--imu-motion", "1",
    ].map(String::from);
    let options = parse(&args, "esp32s3");
    let mut machine = setup_s3(&options);
    assert_eq!(machine.bus.board.imu_motion(), 1, "--imu-motion 1 must reach a custom board");
    assert!(machine.bus.board.set_imu_motion(0));
    assert_eq!(machine.bus.board.imu_motion(), 0);
    assert!(!machine.bus.board.set_imu_motion(9), "only modes 0 and 1 exist");
}

#[test]
fn custom_board_wires_the_two_mono_panels() {
    let args = [
        "esp32sim", "--board", "custom",
        "--device", "0:0x3c:sh1106",
        "--device", "2:1:41:40:nt7534",
    ].map(String::from);
    let options = parse(&args, "esp32s3");
    let machine = setup_s3(&options);
    assert!(machine.bus.periph.i2c[0].has_device(0x3c), "SH1106 not attached on I2C0");
    assert_eq!(machine.bus.board.display().map(|d| (d.0, d.1)), Some((128, 64)));
}

#[test]
fn ble_is_opt_in_and_requires_a_supported_adapter_and_symbols() {
    assert!(!parse(&["esp32sim".into()], "esp32s3").ble);
    assert!(parse(&["esp32sim".into(), "--ble".into()], "esp32s3").ble);
    let symbols = esp_soc::elf::Elf::default();
    assert!(esp32s3::machine([0; 6]).bus.enable_ble(&symbols).is_err());
    assert!(esp32c3::machine([0; 6], 4 << 20).bus.enable_ble(&symbols).is_err());
    assert!(esp32c6::machine([0; 6], 4 << 20).bus.enable_ble(&symbols).is_err());
}


#[test]
fn function_trace_patterns_share_prefix_and_exact_matching() {
    let mut m = esp32c6::machine([0; 6], 4 << 20);
    m.symbols.extend([(1, "foo".into()), (2, "foobar".into()), (3, "other".into())]);
    assert_eq!(m.trace_fns("foo"), 2);
    assert_eq!(m.fn_probes.len(), 2);
    assert!(m.fn_probes.contains_key(&1));
    assert!(m.fn_probes.contains_key(&2));
    m.fn_probes.clear();
    assert_eq!(m.trace_fns("foo$"), 1);
    assert_eq!(m.fn_probes.keys().copied().collect::<Vec<_>>(), [1]);
    assert_eq!(m.trace_fns("missing$"), 0);
}

#[test]
fn stub_values_are_explicit() {
    for (spec, expected) in [("func", 0), ("func=0", 0), ("func=true", 1), ("func=false", 0), ("func=42", 42), ("func=0x2a", 42)] {
        assert_eq!(stub_spec(spec), Ok(("func", expected)));
    }
    for spec in ["func=typo", "func=", "func=-1", "func=4294967296"] {
        assert!(stub_spec(spec).is_err(), "{spec}");
    }
}

#[test]
fn reset_loop_spends_one_run_budget() {
    let mut m = esp32c6::machine([0; 6], 4 << 20);
    // lui t0,0x600b1; lui t1,0x10000; sw t1,0x38(t0): request CPU reset.
    let program: Vec<u8> = [0x600b12b7u32, 0x10000337, 0x0262ac23].into_iter().flat_map(u32::to_le_bytes).collect();
    m.bus.load_bytes(0x4000_0000, &program).unwrap();
    // A watchdog for the regression itself: the old per-boot budget reaches this cap.
    m.max_cycles = 10_000;
    assert!(matches!(run_with_reboots(&mut m, 10, true, false, false), Stop::MaxInsns));
    assert!(m.reboots > 0 && m.reboots < 10, "reboots: {}", m.reboots);
    assert!(m.insns() < 100, "instructions: {}", m.insns());
}

/// A C6 with a one-segment app image at the usual offset: an instruction that jumps to itself, in
/// HP SRAM, entered by `boot_app` the way `--boot app` does it.
fn app_mode_machine() -> esp32c6::Machine {
    let mut m = esp32c6::machine([0; 6], 4 << 20);
    let mut image = vec![0xe9, 1, 0, 0];
    image.extend_from_slice(&0x4080_0000u32.to_le_bytes());              // entry
    image.resize(24, 0);
    image.extend_from_slice(&0x4080_0000u32.to_le_bytes());              // the segment: load address, length, data
    image.extend_from_slice(&4u32.to_le_bytes());
    image.extend_from_slice(&0x0000_006fu32.to_le_bytes());              // j .
    m.bus.write_flash(0x10000, &image).unwrap();
    m.boot_app(0x10000).unwrap();
    m.web = Some(esp_soc::web::WebServer::queued());
    m.max_cycles = 100_000;                                              // a test that never ends is not a result
    m
}

/// The page's Restart on an app-mode run, which is the S3's default boot: the chip resets and the
/// app is entered again. It used to end the run, because only a ROM-booted run was brought back up.
#[test]
fn the_pages_restart_brings_an_app_mode_run_back_up() {
    let mut m = app_mode_machine();
    m.web_restart = true;
    m.web.as_ref().unwrap().push_incoming(r#"{"t":"reset"}"#.into());
    let stop = run_with_reboots(&mut m, 2000, false, true, false);
    assert!(!matches!(stop, Stop::SwReset), "the run ended at the reset: {stop:?}");
    assert_eq!(m.reboots, 1, "one chip reset, then the app again");
    assert_eq!(m.cores[0].pc(), 0x4080_0000, "back in the app");
}

/// With `--no-reboot` the front-end does not offer a restart, and the message is ignored: the page
/// cannot end a run that is meant to stop at a chip reset. A reset the firmware asks for still ends
/// an app-mode run, as before.
#[test]
fn a_run_that_cannot_restart_ignores_the_pages_restart() {
    let mut m = app_mode_machine();
    m.web.as_ref().unwrap().push_incoming(r#"{"t":"reset"}"#.into());
    assert!(matches!(run_with_reboots(&mut m, 2000, false, true, false), Stop::MaxInsns));
    assert_eq!(m.reboots, 0);

    let mut m = app_mode_machine();
    m.web_restart = true;
    esp_soc::SocBus::request_reset(&mut m.bus, esp_periph::RST_SW_CPU);   // not the button: the firmware
    assert!(matches!(run_with_reboots(&mut m, 2000, false, true, false), Stop::SwReset));
}

#[test]
fn approximate_options_reject_unsupported_combinations() {
    for chip in ["c3", "c6", "esp32c3", "esp32c6"] {
        for flag in ["--approximate-timing", "--approximate-cache", "--approximate-memory"] {
            let mut args = vec!["esp32sim".into(), flag.into()];
            if flag == "--approximate-memory" { args.push("3".into()); }
            assert!(validate_timing(&parse(&args, chip)).unwrap_err().contains("require --chip s3"));
        }
    }
    let mut o = Opts { chip: "s3".into(), memory_contention: true, ..Default::default() };
    assert!(validate_timing(&o).unwrap_err().contains("requires --approximate-memory"));
    o.approximate_timing = true;
    o.approximate_memory = Some(3);
    assert!(validate_timing(&o).unwrap_err().contains("requires --boot rom"));
    o.boot = Some("rom".into());
    assert!(validate_timing(&o).is_ok());
}

#[test]
fn timing_cycle_values_report_usage_errors() {
    for name in ["--approximate-memory", "ESP32SIM_CACHE_FILL", "ESP32SIM_CACHE_WRITEBACK"] {
        for value in ["", "wrong", "-1", "4294967296"] {
            assert!(timing_cycles(value, name).unwrap_err().starts_with(name));
        }
        assert_eq!(timing_cycles("0", name), Ok(0));
        assert_eq!(timing_cycles("4294967295", name), Ok(u32::MAX));
    }
}

#[test]
fn ble_scripts_validate_commands_and_require_enable_at_parse_time() {
    let mut m = esp32c3::machine([0; 6], 4 << 20);
    assert!(m.load_script("0 ble connect").unwrap_err().contains("--ble"));
    for command in ["conect", "read", "read 0", "read 65536", "write 3 zz", "write 3 f", "discover extra"] {
        let error = m.load_script(&format!("0 ble {command}")).unwrap_err();
        assert!(error.contains("line 1"));
        assert!(!error.contains("--ble"), "syntax must be checked independently of enable state");
    }
}

#[test]
fn pwm_pins_are_observation_options() {
    let o = parse(&["esp32sim".into(), "--pwm".into(), "4".into(), "--pwm".into(), "21".into()], "s3");
    assert_eq!(o.pwm_pins, [4, 21]);
}

#[test]
fn adc_pins_and_raw_counts_are_host_options() {
    use emu_core::Bus;
    let o = parse(&["esp32sim".into(), "--adc".into(), "1".into(), "--adc".into(), "20".into(),
        "--adc-raw".into(), "1=1234".into(), "--adc-raw".into(), "20=4095".into()], "s3");
    assert_eq!(o.adc_pins, [1, 20]);
    assert_eq!(o.adc_raw, [(1, 1234), (20, 4095)]);
    let mut m = setup_s3(&o);
    apply_adc_raw(&mut m, &o.adc_raw);
    m.bus.write32(0x6000_880c, 1 << 19).unwrap();
    m.bus.write32(0x6000_880c, (1 << 19) | (1 << 17)).unwrap();
    let s = m.bus.adc_observation(1).unwrap();
    assert_eq!(s.raw, 1234);
    assert_eq!(s.generation, 1);
}

#[test]
fn hostfwd_is_repeatable_and_kept_with_wifi() {
    let o = parse(&["esp32sim".into(), "--wifi".into(), "ssid=demo".into(),
        "--hostfwd".into(), "tcp:127.0.0.1:0-:80".into(),
        "--hostfwd".into(), "tcp::0-:443".into()], "s3");
    assert_eq!(o.hostfwd, ["tcp:127.0.0.1:0-:80", "tcp::0-:443"]);
}

#[test]
fn analog_scripts_validate_inputs_and_keep_panel_touch_separate() {
    use esp_soc::ScriptAction;
    let mut m = esp32::machine([0; 6], 4 << 20);
    m.load_script("0.30 adc 34 1.650 # volts\n0 touchpad 4 0\n0.20 touchpad 4 1 # touched\n0.40 touch 450 30 1").unwrap();
    assert!(matches!(m.script.events[0], (0, ScriptAction::TouchPad(4, false))));
    assert!(matches!(m.script.events[1], (48_000_000, ScriptAction::TouchPad(4, true))));
    assert!(matches!(m.script.events[2], (72_000_000, ScriptAction::Analog(34, esp_periph::AnalogSource::Const(1.650)))));
    assert!(matches!(m.script.events[3], (96_000_000, ScriptAction::Touch(450, 30, true))));
    m.load_script("0.1 touch 10 20 1 0\n0.2 touch 30 40 1 1\n0.3 touch 30 40 0 1").unwrap();
    assert!(matches!(m.script.events[..], [(_, ScriptAction::Touch(10, 20, true)), (_, ScriptAction::TouchContact(1, 30, 40, true)), (_, ScriptAction::TouchContact(1, 30, 40, false))]));
    assert!(m.load_script("0 touch 10 20 1 second").is_err());
    for command in ["adc 34", "adc 34 nope", "adc 256 1", "adc -1 1", "touchpad 4", "touchpad 4 2", "touchpad 4 1 extra", "touchpad 64 0", "touchpad 5 1", "touchpad 34 1"] {
        assert!(m.load_script(&format!("0 {command}")).is_err(), "accepted {command}");
    }
    assert!(esp32s3::machine([0; 6]).load_script("0 touchpad 4 1").is_err());
    assert!(esp32c3::machine([0; 6], 4 << 20).load_script("0 touchpad 4 1").is_err());
    assert!(esp32c6::machine([0; 6], 4 << 20).load_script("0 touchpad 4 1").is_err());
    m.load_script("0 adc 34 0\n0 adc 35 3.3\n0 adc 36 1.6504").unwrap();
    assert!(matches!(m.script.events[0].1, ScriptAction::Analog(34, esp_periph::AnalogSource::Const(0.0))));
    assert!(matches!(m.script.events[1].1, ScriptAction::Analog(35, esp_periph::AnalogSource::Const(3.3))));
    assert!(matches!(m.script.events[2].1, ScriptAction::Analog(36, esp_periph::AnalogSource::Const(1.6504))));
}

#[test]
fn cardputer_scripts_schedule_named_keypad_edges() {
    use esp_soc::{soc::SocBus, ScriptAction};
    let mut m = esp32s3::machine([0; 6]);
    m.bus.board = esp32s3::board::make_board("cardputer-adv").unwrap();
    m.load_script("0 keypad Fn down\n0.2 keypad a down\n0.3 keypad A up # release A\n0.4 keypad fn up").unwrap();
    assert!(matches!(m.script.events[0], (0, ScriptAction::Keypad(28, true))));
    assert!(matches!(m.script.events[1], (48_000_000, ScriptAction::Keypad(30, true))));
    assert!(matches!(m.script.events[2], (72_000_000, ScriptAction::Keypad(30, false))));
    assert!(matches!(m.script.events[3], (96_000_000, ScriptAction::Keypad(28, false))));
    for command in ["keypad", "keypad A", "keypad A 1", "keypad A up extra", "keypad F12 down"] {
        assert!(m.load_script(&format!("0 {command}")).is_err(), "accepted {command}");
    }
    assert_eq!(m.bus.board_ref().keypad_key("Aa"), Some(29));
    assert!(esp32s3::machine([0; 6]).load_script("0 keypad A down").is_err());
}

#[test]
fn touch_scripts_allow_trailing_comments_and_validate_contact_ids() {
    use esp_soc::ScriptAction;
    let mut m = setup_s3(&parse(&["esp32sim".into(), "--board".into(), "waveshare-lcd4b".into()], "esp32s3"));
    // Verbatim `test/swipe.txt` from `web/index.html`.
    let swipe = "\
# test/swipe.txt — one action per line, at emulated seconds
3.0  touch 450 240 1      # press near the right edge
3.1  touch 300 240 1      # drag left …
3.2  touch 100 240 1
3.3  touch 100 240 0      # release: the panel swipes to its next page
8.0  stop
";
    m.load_script(swipe).unwrap();
    assert!(matches!(
        m.script.events[..],
        [
            (720_000_000, ScriptAction::Touch(450, 240, true)),
            (744_000_000, ScriptAction::Touch(300, 240, true)),
            (768_000_000, ScriptAction::Touch(100, 240, true)),
            (792_000_000, ScriptAction::Touch(100, 240, false)),
            (1_920_000_000, ScriptAction::Stop),
        ]
    ));
    m.load_script("\
0.1 touch 10 20 1 0 # primary finger
0.2 touch 30 40 1 1 # second finger
0.3 touch 30 40 0 1 #release
0.4 touch 50 60 1 #no-space comment
").unwrap();
    assert!(matches!(
        m.script.events[..],
        [
            (_, ScriptAction::Touch(10, 20, true)),
            (_, ScriptAction::TouchContact(1, 30, 40, true)),
            (_, ScriptAction::TouchContact(1, 30, 40, false)),
            (_, ScriptAction::Touch(50, 60, true)),
        ]
    ));
    for bad in ["0 touch 10 20 1 second", "0 touch 10 20 1 256", "0 touch 10 20 1 -1", "0 touch 10 20 1 1#comment"] {
        assert!(m.load_script(bad).is_err(), "accepted {bad}");
    }
}

#[test]
fn analog_scripts_reach_classic_adc_and_touch_registers() {
    let mut m = esp32::machine([0; 6], 4 << 20);
    m.bus.write32(0x3ff4_8800, 1 << 28).unwrap(); // ADC1 data inversion
    m.bus.write32(0x3ff4_8834, 3 << 12).unwrap(); // channel 6, 11 dB
    m.bus.write32(0x3ff4_8494, 4 << 23).unwrap(); // T0 slope, GPIO mux as configured by IDF 5.5
    m.bus.write32(0x3ff4_888c, 1).unwrap();
    m.bus.write32(0x3ff4_8018, 1 << 23).unwrap(); // touch timer
    for (volts, touched, adc, touch) in [("1.650", 1, 1872, 300), ("0.800", 0, 817, 1000)] {
        m.load_script(&format!("0 adc 34 {volts}\n0 touchpad 4 {touched}\n0 stop")).unwrap();
        assert!(matches!(m.run(1), Stop::Halted));
        let start = (1 << 31) | (1 << 18) | (1 << 25);
        m.bus.write32(0x3ff4_8854, start).unwrap();
        m.bus.write32(0x3ff4_8854, start | (1 << 17)).unwrap();
        assert_eq!(m.bus.read32(0x3ff4_8854).unwrap() & 0xffff, adc);
        assert_eq!(m.bus.read32(0x3ff4_8870).unwrap() >> 16, touch);
    }
}

#[test]
fn rtc_epoch_is_parsed_and_the_amoled175_takes_it() {
    let args = |seconds: &str| -> Vec<String> { ["esp32sim", "--board", "waveshare-amoled175", "--rtc-epoch", seconds].map(String::from).to_vec() };
    // 2000-01-01T00:00:00Z and 2099-12-31T23:59:59Z, the ends of the calendar.
    for seconds in [946_684_800u64, 1_727_176_181, 4_102_444_799] {
        let o = parse(&args(&seconds.to_string()), "esp32s3");
        assert_eq!(o.rtc_epoch, Some(seconds));
        // `setup_s3` exits with a usage error if the board refuses the time.
        assert_eq!(setup_s3(&o).bus.board.name(), "waveshare-amoled175");
    }
    assert_eq!(parse(&["esp32sim".to_string()], "esp32s3").rtc_epoch, None, "no flag, no clock set");
}

#[test]
fn imu_motion_reaches_the_s3_and_s31_imu_boards() {
    let args = |board: &str| -> Vec<String> { ["esp32sim", "--board", board, "--imu-motion", "1"].map(String::from).to_vec() };
    for board in ["waveshare-amoled18-v2", "waveshare-amoled175", "amoled175"] {
        let o = parse(&args(board), "esp32s3");
        assert_eq!(o.imu_motion, Some(1));
        assert_eq!(setup_s3(&o).bus.board.imu_motion(), 1, "{board}");
    }
    let o = parse(&args("mosaico"), "esp32s31");
    assert_eq!(setup_s31(&o).bus.board.imu_motion(), 1);
    // without the flag the IMU stays at rest
    let o = parse(&["esp32sim", "--board", "mosaico"].map(String::from), "esp32s31");
    assert_eq!(setup_s31(&o).bus.board.imu_motion(), 0);
}

#[test]
fn timeout_durations_and_inject_escapes_parse_as_documented() {
    use std::time::Duration;
    assert_eq!(duration("500ms").unwrap(), Duration::from_millis(500));
    assert_eq!(duration("6.5s").unwrap(), Duration::from_millis(6500));
    assert_eq!(duration("2m").unwrap(), Duration::from_secs(120));
    assert_eq!(duration("3").unwrap(), Duration::from_secs(3));
    assert!(duration("soon").is_err() && duration("-1s").is_err() && duration("").is_err());
    assert_eq!(unescape(r"ot state\r\n").unwrap(), "ot state\r\n");
    assert_eq!(unescape(r"a\tb\\c\x41\q").unwrap(), "a\tb\\cA\\q");
    assert!(unescape(r"\x80").is_err() && unescape(r"\x4").is_err() && unescape(r"\x+1").is_err());
}

#[test]
fn script_uart_line_endings_follow_the_cli_flag() {
    use esp_soc::ScriptAction::{Serial, Uart};

    let path = std::env::temp_dir().join(format!("esp32sim-script-uart-{}.txt", std::process::id()));
    std::fs::write(&path, "0 uart0 login\n0 uart1 ping\n0 serial unchanged").unwrap();
    for (extra, expected0, expected1) in [
        (vec![], "login\n", "ping\n"),
        (vec!["--script-uart-crlf"], "login\r\n", "ping\r\n"),
    ] {
        let mut args = vec!["esp32sim".into(), "--script".into(), path.to_string_lossy().into_owned()];
        args.extend(extra.into_iter().map(String::from));
        let o = parse(&args, "c3");
        let mut m = esp32c3::machine([0; 6], 4 << 20);
        load_action_script(&mut m, &o).unwrap();
        assert!(matches!(&m.script.events[..], [(0, Uart(0, a)), (0, Uart(1, b)), (0, Serial(s))] if a == expected0 && b == expected1 && s == "unchanged\n"), "{:?}", m.script.events);
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn inject_pairs_go_on_the_script_timeline_untriggered_first() {
    let o = parse(&["esp32sim".into(), "--inject".into(), "a\\n".into(), "--inject-on".into(), "login:".into(), "--inject".into(), "b".into()], "c3");
    assert_eq!((o.injects.clone(), o.inject_ons.clone()), (vec!["a\n".to_string(), "b".to_string()], vec!["login:".to_string()]));
    let mut m = esp32c3::machine([0; 6], 4 << 20);
    m.add_injections(&inject_plan(&o));
    use esp_soc::ScriptAction::{Uart, WaitUart0};
    let ev: Vec<_> = m.script.events.iter().map(|e| format!("{:?}", e.1)).collect();
    // the first --inject pairs with the only --inject-on; the second has no trigger and goes in at the start
    assert!(matches!(&m.script.events[..], [(0, Uart(0, b)), (0, WaitUart0(t, u64::MAX, 0)), (0, Uart(0, a))] if t == "login:" && a == "a\n" && b == "b"), "{ev:?}");
}

#[test]
fn wroom32_defaults_to_4mb_flash_no_psram_and_rejects_nonzero_psram() {
    for alias in ["wroom32", "esp32-wroom-32"] {
        let o = parse(&["esp32sim", "--chip", "esp32", "--board", alias].map(String::from), "s3");
        let m = setup_esp32(&o);
        assert_eq!(m.bus.board.name(), "wroom32");
        assert!(!m.bus.board.uses_gpio_edges());
        assert_eq!(m.bus.flash.len(), 4 << 20);
        let o0 = parse(&["esp32sim", "--chip", "esp32", "--board", alias, "--psram-mb", "0"].map(String::from), "s3");
        assert_eq!(setup_esp32(&o0).bus.board.name(), "wroom32");
    }
    assert_eq!(validate_esp32_psram("wroom32", 0), Ok(0));
    for mb in [1, 2, 4, 8] {
        assert!(validate_esp32_psram("wroom32", mb).unwrap_err().contains("ESP32-WROOM-32 has no PSRAM"));
    }
    assert_eq!(validate_esp32_psram("none", 4), Ok(4 << 20));
}
