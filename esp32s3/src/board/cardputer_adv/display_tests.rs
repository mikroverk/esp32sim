use super::*;

fn window(board: &mut CardputerAdv, pins: SpiPins, command: u8, data: &[u8]) {
    board.gpio_changes(&[(LCD_DC, false)]);
    board.spi_transfer_pins(3, pins, &[command], 0);
    board.gpio_changes(&[(LCD_DC, true)]);
    board.spi_transfer_pins(3, pins, data, 0);
}

#[test]
fn cardputer_panel_id_follows_the_receive_pin() {
    let mut board = CardputerAdv::new();
    let pins = SpiPins { sclk: 1 << LCD_CLOCK, mosi: 1 << LCD_DATA, miso: Some(LCD_DATA), cs: 1 << LCD_CS };
    window(&mut board, pins, 0x04, &[]);
    assert_eq!(board.spi_transfer_pins(3, SpiPins { mosi: 0, ..pins }, &[], 4), PANEL_ID);
    assert_eq!(board.spi_transfer_pins(3, pins, &[0; 4], 4), PANEL_ID);
    for miso in [None, Some(LCD_DC)] {
        assert_eq!(board.spi_transfer_pins(3, SpiPins { miso, ..pins }, &[0; 4], 4), [0xff; 4]);
    }
}

#[test]
fn cardputer_display_draws_to_the_glass_and_reads_the_same_window() {
    let mut board = CardputerAdv::new();
    let pins = SpiPins { sclk: 1 << LCD_CLOCK, mosi: 1 << LCD_DATA, miso: Some(LCD_DATA), cs: 1 << LCD_CS };

    window(&mut board, pins, 0x11, &[]);
    window(&mut board, pins, 0x29, &[]);
    window(&mut board, pins, 0x36, &[0x6c]);
    window(&mut board, pins, 0x2a, &[0, 40, 0, 41]);
    window(&mut board, pins, 0x2b, &[0, 53, 0, 53]);
    window(&mut board, pins, 0x2c, &[0xf8, 0x00, 0x07, 0xe0]);

    let (width, height, frame, _) = board.display().unwrap();
    assert_eq!((width, height), (240, 135));
    assert_eq!(&frame[..3], &[0xf800, 0x07e0, 0]);
    assert_eq!(frame[WIDTH], 0);

    window(&mut board, pins, 0x2e, &[]);
    let read = SpiPins { mosi: 0, ..pins };
    assert_eq!(board.spi_transfer_pins(3, SpiPins { cs: 0, ..read }, &[], 2), [0xff, 0xff]);
    for miso in [None, Some(LCD_DC)] {
        assert_eq!(board.spi_transfer_pins(3, SpiPins { miso, ..read }, &[], 3), [0xff; 3]);
    }
    assert_eq!(board.spi_transfer_pins(3, read, &[], 3), [0, 0, 248]);
    assert_eq!(board.spi_transfer_pins(3, read, &[], 5), [0, 0, 0, 252, 0]);
}
