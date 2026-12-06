//! Cardputer input routing and TCA8418 event-register behavior.
use super::*;

fn keypad_port(board: &mut CardputerAdv, bus: u8) -> Box<dyn I2cDevice> {
    board.i2c_devices().into_iter()
        .find(|(controller, address, _)| *controller == bus && *address == KEY_ADDRESS)
        .unwrap().2
}

fn select(port: &mut dyn I2cDevice, reg: usize) {
    assert!(port.start(false));
    assert!(port.write(reg as u8));
}

fn write(port: &mut dyn I2cDevice, reg: usize, data: &[u8]) {
    select(port, reg);
    for &value in data { assert!(port.write(value)); }
    port.stop();
}

fn read<const N: usize>(port: &mut dyn I2cDevice, reg: usize) -> [u8; N] {
    select(port, reg);
    assert!(port.start(true));
    let bytes = std::array::from_fn(|_| port.read());
    port.stop();
    bytes
}

fn setup(port: &mut dyn I2cDevice, cfg: u8) {
    write(port, KP_GPIO_1, &[0x7f]);
    write(port, KP_GPIO_2, &[0xff]);
    write(port, CFG, &[cfg]);
}

fn edge(board: &mut CardputerAdv, cycle: VirtualCycle, high: bool) {
    let edges = board.take_edges();
    assert_eq!(edges.len(), 1);
    assert_eq!((edges[0].cycle, edges[0].pin, edges[0].level), (cycle, 11, high));
}

#[test]
fn web_keypad_delivers_press_and_release_to_the_fifo() {
    let mut board = CardputerAdv::new();
    let mut port = keypad_port(&mut board, 0);
    setup(&mut *port, KEY_INT);

    let mut machine = crate::machine([1, 2, 3, 4, 5, 6]);
    machine.bus.board = Box::new(board);
    machine.bus.attach_board_devices();
    machine.cores[0].waiting = true;
    machine.cores[0].ps = 0;
    let web = esp_soc::web::WebServer::queued();
    machine.web = Some(web.clone());

    web.push_incoming(r#"{"t":"keypad","key":"A","down":1}"#.into());
    web.push_incoming(r#"{"t":"keypad","key":"F12","down":1}"#.into());
    web.push_incoming(r#"{"t":"keypad","key":"A","down":2}"#.into());
    machine.run(1);
    assert_eq!(read(&mut *port, KEY_COUNT), [1]);
    assert_eq!(read(&mut *port, KEY_EVENT_A), [0x8d]);

    web.push_incoming(r#"{"t":"keypad","key":"a","down":0}"#.into());
    machine.run(1);
    assert_eq!(read(&mut *port, KEY_COUNT), [1]);
    assert_eq!(read(&mut *port, KEY_EVENT_A), [0x0d]);
}

#[test]
fn all_cardputer_positions_generate_their_press_and_release_codes() {
    // M5Cardputer 1.1.1's remap and the TCA8418 Rev. G key-event table.
    let keys = [
        [1, 5, 11, 15, 21, 25, 31, 35, 41, 45, 51, 55, 61, 65],
        [2, 6, 12, 16, 22, 26, 32, 36, 42, 46, 52, 56, 62, 66],
        [3, 7, 13, 17, 23, 27, 33, 37, 43, 47, 53, 57, 63, 67],
        [4, 8, 14, 18, 24, 28, 34, 38, 44, 48, 54, 58, 64, 68],
    ];
    let mut board = CardputerAdv::new();
    let mut port = keypad_port(&mut board, 0);
    assert_eq!(port.pins(), Some((8, 9)));
    assert_eq!(read(&mut *port, 0), [0xc4]);
    assert_eq!(read(&mut *port, CFG), [0]);
    for reg in GPIO_PULL_3 - 2..=GPIO_PULL_3 { assert_eq!(read(&mut *port, reg), [0]); }
    setup(&mut *port, KEY_INT);
    let mut cycle = 0;
    for (y, row) in keys.into_iter().enumerate() {
        for (x, code) in row.into_iter().enumerate() {
            for (down, event) in [(true, code | 0x80), (false, code)] {
                let key = board.keypad_key(KEY_NAMES[y][x]).unwrap();
                board.keypad_at(cycle, key, down);
                assert_eq!(board.next_deadline(), Some(cycle + 1));
                board.advance_to(cycle + 1);
                edge(&mut board, cycle + 1, false);
                assert_eq!(read(&mut *port, KEY_EVENT_A), [event]);
                assert_eq!(read(&mut *port, INT_STAT), [KEY_INT]);
                write(&mut *port, INT_STAT, &[KEY_INT]);
                board.advance_to(cycle + 2);
                edge(&mut board, cycle + 2, true);
                cycle += 3;
            }
        }
    }
    assert_eq!(board.keypad_key("Fn"), Some(28));
    assert_eq!(board.keypad_key("a"), Some(30));
    assert_eq!(board.keypad_key("F12"), None);
    board.touch_at(cycle, 200, 20, true);
    board.touch_at(cycle, 258, 2, true);
    assert_eq!(board.next_deadline(), None);
    assert_eq!(read(&mut *port, KEY_EVENT_A), [0]);
    assert_eq!(board.named_pin("g0"), Some(0));
}

#[test]
fn overlapping_keys_keep_event_order_and_irq_asserted_until_software_clears_it() {
    let mut board = CardputerAdv::new();
    let mut port = keypad_port(&mut board, 1);
    setup(&mut *port, KEY_INT);
    // Fn and A may overlap. Duplicate host events should not enqueue twice.
    for (cycle, name, down) in [(1, "Fn", true), (2, "A", true), (3, "A", true), (4, "Fn", false), (5, "A", false)] {
        board.keypad_at(cycle, board.keypad_key(name).unwrap(), down);
        board.advance_to(cycle + 1);
    }
    edge(&mut board, 2, false);
    assert_eq!(read(&mut *port, KEY_COUNT), [4]);
    assert_eq!(read(&mut *port, KEY_EVENT_B), [0x8d]);
    assert_eq!(read(&mut *port, KEY_COUNT), [4], "only register A pops");
    write(&mut *port, INT_STAT, &[KEY_INT]);
    board.advance_to(7);
    assert!(board.take_edges().is_empty());
    assert_eq!(read(&mut *port, KEY_EVENT_A), [0x83, 0x8d, 0x03, 0x0d, 0]);
    assert_eq!(read(&mut *port, INT_STAT), [KEY_INT]);
    write(&mut *port, INT_STAT, &[KEY_INT]);
    board.advance_to(8);
    edge(&mut board, 8, true);
}

#[test]
fn io_pointer_wraps_and_stays_shared_across_controllers() {
    let mut board = CardputerAdv::new();
    let mut first = keypad_port(&mut board, 0);
    let mut second = keypad_port(&mut board, 1);
    write(&mut *first, KP_GPIO_1, &[0x7f, 0x3f]);
    assert_eq!(read(&mut *second, KP_GPIO_1), [0x3f, 0x3f]);
    assert_eq!(read(&mut *second, KP_GPIO_2), [0]);

    write(&mut *first, CFG, &[CFG_AUTO_INCREMENT]);
    write(&mut *first, KP_GPIO_1, &[0x7f, 0xff]);
    select(&mut *first, KP_GPIO_1);
    first.stop();
    assert!(second.start(true));
    assert_eq!(second.read(), 0x7f);
    assert_eq!(second.read(), 0xff);
    second.stop();
    select(&mut *first, GPIO_PULL_3);
    assert!(first.start(true));
    first.read();
    assert_eq!(board.keypad.lock().unwrap().reg, 0);
}

#[test]
fn overflow_drop_wrap_and_irq_enable_follow_ti_errata() {
    for wrap in [false, true] {
        let mut board = CardputerAdv::new();
        let mut port = keypad_port(&mut board, 0);
        setup(&mut *port, OVERFLOW | if wrap { CFG_OVERFLOW_WRAP } else { 0 });
        for name in &KEY_NAMES[0][..11] {
            board.keypad_at(0, board.keypad_key(name).unwrap(), true);
        }
        board.advance_to(1);
        if wrap { edge(&mut board, 1, false); } else { assert!(board.take_edges().is_empty()); }
        assert_eq!(read(&mut *port, KEY_COUNT), [10]);
        assert_eq!(read(&mut *port, INT_STAT), [OVERFLOW | KEY_INT]);
        let expected = if wrap {
            [0x85, 0x8b, 0x8f, 0x95, 0x99, 0x9f, 0xa3, 0xa9, 0xad, 0xb3]
        } else {
            [0x81, 0x85, 0x8b, 0x8f, 0x95, 0x99, 0x9f, 0xa3, 0xa9, 0xad]
        };
        assert_eq!(read(&mut *port, KEY_EVENT_A), expected);
        write(&mut *port, INT_STAT, &[OVERFLOW | KEY_INT]);
        board.advance_to(2);
        if wrap { edge(&mut board, 2, true); } else { assert!(board.take_edges().is_empty()); }
    }
}

#[test]
fn interrupt_pulse_mode_reasserts_after_fifty_microseconds_if_keys_remain() {
    let mut board = CardputerAdv::new();
    let mut port = keypad_port(&mut board, 0);
    setup(&mut *port, KEY_INT | CFG_INTERRUPT_PULSE);
    board.keypad_at(0, board.keypad_key("`").unwrap(), true);
    board.advance_to(1);
    edge(&mut board, 1, false);
    write(&mut *port, INT_STAT, &[KEY_INT]);
    let due = 1 + KEY_IRQ_PULSE_CYCLES;
    assert_eq!(board.next_deadline(), Some(due));
    board.advance_to(2);
    edge(&mut board, 2, true);
    board.advance_to(due - 1);
    assert!(board.take_edges().is_empty());
    board.advance_to(due);
    edge(&mut board, due, false);
    assert_eq!(read(&mut *port, KEY_EVENT_A), [0x81]);
    write(&mut *port, INT_STAT, &[KEY_INT]);
    board.advance_to(due + 1);
    edge(&mut board, due + 1, true);
    assert_eq!(board.next_deadline(), None);
}
