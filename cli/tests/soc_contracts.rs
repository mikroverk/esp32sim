//! Host contracts that must agree across chips, independent of firmware or ROM assets.
use esp_soc::{Soc, SocBus};

const FLASH_SIZE: usize = 0x20000;

fn buses() -> [Box<dyn SocBus>; 4] {
    [
        Box::new(esp32c3::bus::SocBus::new(FLASH_SIZE, [0; 6])),
        Box::new(esp32c6::bus::SocBus::new(FLASH_SIZE, [0; 6])),
        Box::new(esp32s3::bus::SocBus::new(FLASH_SIZE, 0, [0; 6])),
        Box::new(esp32p4::bus::SocBus::new(FLASH_SIZE, [0; 6], (1, 0))),
    ]
}

fn image(addr: u32, len: usize) -> Vec<u8> {
    let mut bytes = vec![0xa5; 32 + len];
    bytes[0] = 0xe9;
    bytes[1] = 1;
    bytes[4..8].copy_from_slice(&addr.to_le_bytes());
    bytes[24..28].copy_from_slice(&addr.to_le_bytes());
    bytes[28..32].copy_from_slice(&(len as u32).to_le_bytes());
    bytes
}

#[test]
fn flash_and_app_offsets_are_checked_on_every_chip() {
    for mut bus in buses() {
        assert!(bus.write_flash(FLASH_SIZE, &[]).is_ok());
        assert!(bus.write_flash(FLASH_SIZE - 1, &[0x55]).is_ok());
        assert!(bus.write_flash(FLASH_SIZE, &[0x55]).is_err());
        assert!(bus.write_flash(FLASH_SIZE + 1, &[]).is_err());
        assert!(bus.write_flash(usize::MAX, &[1, 2]).is_err());
        assert!(bus.boot_app(FLASH_SIZE + 1).is_err());
        assert!(bus.boot_app(usize::MAX).is_err());
    }
}

fn check_last_flash_page(bus: &mut dyn SocBus, window_end: u32, page_size: usize) {
    let addr = window_end - page_size as u32 + 32;
    bus.write_flash(0, &image(addr, page_size)).unwrap();
    assert!(bus.boot_app(0).unwrap_err().contains("flash window"));
    // A rejected segment must not leave its first page mapped.
    assert!(bus.read8(addr).is_err());
    bus.write_flash(0, &image(addr, page_size - 32)).unwrap();
    assert_eq!(bus.boot_app(0), Ok(addr));
    assert_eq!(bus.read8(addr), Ok(0xa5));
    assert_eq!(bus.read8(window_end - 1), Ok(0xa5));
}

#[test]
fn mapped_segments_must_fit_the_whole_virtual_window() {
    let ends = [esp32c3::bus::IBUS_HIGH, esp32c6::bus::FLASH_HIGH, esp32s3::bus::IBUS_HIGH, esp32p4::bus::FLASH_HIGH];
    for (mut bus, end) in buses().into_iter().zip(ends) {
        check_last_flash_page(&mut *bus, end, 0x10000);
    }
    for size_bits in 1..=3 {
        let mut bus = esp32c6::bus::SocBus::new(FLASH_SIZE, [0; 6]);
        bus.mmu_power_ctrl = size_bits << 3;
        let page_size = 1 << bus.page_shift();
        let end = esp32c6::bus::FLASH_LOW + esp32c6::bus::MMU_ENTRIES as u32 * page_size;
        check_last_flash_page(&mut bus, end, page_size as usize);
    }
}

#[test]
fn c3_console_preserves_uart1_output() {
    let mut bus = esp32c3::bus::SocBus::new(1, [0; 6]);
    bus.periph.uart[1].tx_out.extend_from_slice(b"uart1");
    assert_eq!(bus.console_take()[2], b"uart1");
    assert!(bus.console_take()[2].is_empty());
}

#[test]
fn c3_host_input_reaches_the_shared_interrupt_arbiter() {
    let mut bus = esp32c3::bus::SocBus::new(1, [0; 6]);
    let source = esp32c3::periph::src::USB_SERIAL_JTAG as u32;
    bus.periph.intc.write(source * 4, 3);
    bus.periph.intc.write(0x104, 1 << 3);
    bus.periph.intc.write(0x114 + 3 * 4, 1);
    bus.periph.intc.write(0x194, 1);
    bus.periph.usb.int_ena = 1 << 2;
    bus.irq_dirty = false;
    bus.serial_input(b"a");
    assert!(bus.irq_dirty);
    bus.refresh_irq();
    let mut pending = [None];
    esp32c3::C3::irqs(&bus, &mut pending);
    assert_eq!(pending, [Some(3)]);
    bus.irq_dirty = false;
    bus.gpio_set_input(0, false);
    assert!(bus.irq_dirty);
}

#[test]
fn c6_plic_and_intpri_share_host_input_interrupt_state() {
    let mut bus = esp32c6::bus::SocBus::new(1, [0; 6]);
    let source = esp32c6::periph::src::USB_SERIAL_JTAG as u32;
    bus.periph.intmtx.write(source * 4, 3);
    bus.periph.intc.plic_write(0, 1 << 3);
    bus.periph.intc.intpri_write(0x0c + 3 * 4, 1);
    bus.periph.intc.plic_write(0x90, 1);
    bus.periph.usb.int_ena = 1 << 2;
    bus.irq_dirty = false;
    bus.serial_input(b"a");
    assert!(bus.irq_dirty);
    bus.refresh_irq();
    let mut pending = [None];
    esp32c6::C6::irqs(&bus, &mut pending);
    assert_eq!(pending, [Some(3)]);
    assert_eq!(bus.periph.intc.plic_read(0x94), 3);
    assert_eq!(bus.periph.intc.intpri_read(0x08), 1 << 3);
    bus.irq_dirty = false;
    bus.gpio_set_input(0, false);
    assert!(bus.irq_dirty);
}

/// Reading the array back is what `--flash-file` and `--flash-out` save, so every chip must report the
/// bytes it accepted, its full size, and nothing past the end.
#[test]
fn flash_reads_back_what_was_written_on_every_chip() {
    let buses: [Box<dyn SocBus>; 6] = [
        Box::new(esp32::bus::SocBus::new(FLASH_SIZE, [0; 6])),
        Box::new(esp32c3::bus::SocBus::new(FLASH_SIZE, [0; 6])),
        Box::new(esp32c6::bus::SocBus::new(FLASH_SIZE, [0; 6])),
        Box::new(esp32s3::bus::SocBus::new(FLASH_SIZE, 0, [0; 6])),
        Box::new(esp32p4::bus::SocBus::new(FLASH_SIZE, [0; 6], (1, 0))),
        Box::new(esp32s31::SocBus::new(FLASH_SIZE, [0; 6])),
    ];
    for mut bus in buses {
        assert_eq!(bus.flash_len(), FLASH_SIZE);
        assert_eq!(bus.read_flash(0, FLASH_SIZE).map(|f| f.len()), Some(FLASH_SIZE));
        assert!(bus.read_flash(0, FLASH_SIZE + 1).is_none(), "past the end");
        assert!(bus.read_flash(FLASH_SIZE, 1).is_none(), "past the end");
        assert!(bus.read_flash(FLASH_SIZE + 1, 0).is_none(), "past the end, even empty");
        assert_eq!(bus.read_flash(FLASH_SIZE, 0), Some(&[][..]), "an empty range at the end is inside");
        bus.write_flash(0x100, &[0x11, 0x22, 0x33]).unwrap();
        assert_eq!(bus.read_flash(0x100, 3), Some(&[0x11, 0x22, 0x33][..]), "what was written");
        assert_eq!(bus.read_flash(0x101, 2), Some(&[0x22, 0x33][..]), "at any offset");
        assert_eq!(bus.read_flash(0x100, 4), Some(&[0x11, 0x22, 0x33, 0xff][..]), "an unwritten cell reads 0xff");
    }
}

/// The P4's sources reach each core's CLIC through its interrupt matrix, and the CLIC's candidate
/// is presented to the core as line, level and the hardware-vectoring attribute.
#[test]
fn p4_host_input_reaches_the_core_through_the_clic() {
    let mut bus = esp32p4::bus::SocBus::new(1, [0; 6], (1, 0));
    let source = esp32p4::periph::src::USB_SERIAL_JTAG as u32;
    bus.periph.write32(0x500d_6000 + source * 4, 16 + 3);
    bus.periph.write32(0x2080_1000 + (16 + 3) * 4, 1 << 8 | 1 << 16 | 1 << 29);
    bus.periph.usb.int_ena = 1 << 2;
    bus.irq_dirty = false;
    bus.serial_input(b"a");
    assert!(bus.irq_dirty);
    bus.refresh_irq();
    let mut pending = [None, None];
    esp32p4::P4::irqs(&bus, &mut pending);
    assert_eq!(pending, [Some(3 | 0x3f << 8 | 1 << 16), None]);
    assert_eq!(bus.irq_sources_of(0, 3), [source as usize]);
}

/// Host bytes the USB-Serial/JTAG console had no room for are counted and named on the end-of-run
/// report, on every chip that has it; a run that dropped none prints nothing about it. The count
/// is for the whole run: a chip reset keeps it.
#[test]
fn dropped_usb_serial_input_shows_in_the_report() {
    let s31: Box<dyn SocBus> = Box::new(esp32s31::SocBus::new(FLASH_SIZE, [0; 6]));
    for mut bus in buses().into_iter().chain([s31]) {
        bus.serial_input(b"a");
        assert!(!bus.report().contains("usb-serial-jtag"), "{}", bus.report());
        bus.serial_input(&vec![b'x'; esp_periph::usb_serial_jtag::RX_QUEUE_MAX * 2]);
        let report = bus.report();
        let line = report.lines().find(|l| l.starts_with("[emu] usb-serial-jtag: ")).unwrap_or_else(|| panic!("no drop line in:\n{report}"));
        let n: u64 = line["[emu] usb-serial-jtag: ".len()..].split(' ').next().unwrap().parse().unwrap();
        assert!(n > 0 && n <= esp_periph::usb_serial_jtag::RX_QUEUE_MAX as u64 * 2, "{line}");
        let line = line.to_string();
        bus.reboot([0; 6]);
        assert!(bus.report().lines().any(|l| l == line), "{line} gone after a reset:\n{}", bus.report());
    }
}

/// A host line longer than one USB packet reaches the guest whole on every chip, packet after
/// packet as the guest reads them out, and nothing about it shows on the report. The S31 used to
/// refuse every packet but the first, since the host sends them all before the guest can read.
#[test]
fn a_long_usb_serial_line_arrives_whole() {
    let s31: Box<dyn SocBus> = Box::new(esp32s31::SocBus::new(FLASH_SIZE, [0; 6]));
    let bases = [0x6004_3000, 0x6000_f000, 0x6003_8000, 0x500d_2000, 0x2039_1000];
    for (mut bus, base) in buses().into_iter().chain([s31]).zip(bases) {
        let mut line: Vec<u8> = (0..200).map(|i| b'a' + (i % 26) as u8).collect();
        line.push(b'\n');
        bus.serial_input(&line);
        let mut got = Vec::new();
        while bus.read32(base + 4).unwrap() & 1 << 2 != 0 && got.len() < 1000 { got.push(bus.read32(base).unwrap() as u8); }
        assert_eq!(String::from_utf8_lossy(&got), String::from_utf8_lossy(&line), "base {base:#x}");
        assert!(!bus.report().contains("usb-serial-jtag"), "base {base:#x}: {}", bus.report());
    }
}

/// `uart_link_input` (`--uart1-link`) puts bytes on a wire: on every chip that takes them, a bus that runs to its
/// deadlines as an idle core does sees each arrive one byte time after the one before, from the first. The S31 has no
/// input for its UART1 and says so.
#[test]
fn link_bytes_arrive_at_the_line_rate_on_every_chip() {
    // the bus, UART1's base, the CPU clock (the classic chip counts it from the crystal at reset); no baud is set, so the
    // line runs at 115200
    let buses: [(&str, Box<dyn SocBus>, u32, u64); 6] = [
        ("esp32", Box::new(esp32::bus::SocBus::new(FLASH_SIZE, [0; 6])), 0x3ff5_0000, 40_000_000),
        ("c3", Box::new(esp32c3::bus::SocBus::new(FLASH_SIZE, [0; 6])), 0x6001_0000, 160_000_000),
        ("c5", Box::new(esp32c5::bus::SocBus::new(FLASH_SIZE, [0; 6])), 0x6000_1000, 240_000_000),
        ("c6", Box::new(esp32c6::bus::SocBus::new(FLASH_SIZE, [0; 6])), 0x6000_1000, 160_000_000),
        ("p4", Box::new(esp32p4::bus::SocBus::new(FLASH_SIZE, [0; 6], (1, 0))), 0x500c_b000, 360_000_000),
        ("s3", Box::new(esp32s3::bus::SocBus::new(FLASH_SIZE, 0, [0; 6])), 0x6001_0000, 240_000_000),
    ];
    for (chip, mut bus, uart, hz) in buses {
        assert_eq!(bus.uart_link_input(1, b"abc"), Some(3), "{chip}");
        assert_eq!(bus.uart_link_input(7, b"abc"), None, "{chip}: no UART 7");
        let count = |bus: &mut dyn SocBus| bus.read32(uart + 0x1c).unwrap() & 0xff;
        assert_eq!(count(&mut *bus), 0, "{chip}: nothing at once");
        let (mut arrived, mut ran) = (Vec::new(), 0);
        while arrived.len() < 3 && ran < 1_000_000 {
            let step = bus.next_deadline().unwrap_or(1000).clamp(1, 1000);
            bus.tick(step as u32);
            ran += step;
            while (arrived.len() as u32) < count(&mut *bus) { arrived.push(ran); }
        }
        assert_eq!(arrived.len(), 3, "{chip}");
        let byte = hz * 10 / 115_200;
        for (i, at) in arrived.iter().enumerate() { assert!(at.abs_diff(byte * (i as u64 + 1)) <= 4, "{chip}: {arrived:?}"); }
    }
    assert_eq!(esp32s31::SocBus::new(FLASH_SIZE, [0; 6]).uart_link_input(1, &[]), None);
}

/// `uart_input_room` answers for the UART that `uart_input` feeds, on every chip that queues host input: what
/// `--uart-tcp` and `--uart1-tcp` read from their socket depends on it.
#[test]
fn uart_input_room_follows_the_uart_that_is_fed() {
    const ROOM: usize = (64 << 10) + 128; // esp_periph::uart's HOST_QUEUE_MAX plus the 128-byte RX FIFO
    let buses: [(&str, Box<dyn SocBus>); 5] = [
        ("esp32", Box::new(esp32::bus::SocBus::new(FLASH_SIZE, [0; 6]))),
        ("c3", Box::new(esp32c3::bus::SocBus::new(FLASH_SIZE, [0; 6]))),
        ("c6", Box::new(esp32c6::bus::SocBus::new(FLASH_SIZE, [0; 6]))),
        ("p4", Box::new(esp32p4::bus::SocBus::new(FLASH_SIZE, [0; 6], (1, 0)))),
        ("s3", Box::new(esp32s3::bus::SocBus::new(FLASH_SIZE, 0, [0; 6]))),
    ];
    for (chip, mut bus) in buses {
        let room = |bus: &dyn SocBus| (bus.uart_input_room(0), bus.uart_input_room(1));
        assert_eq!(room(&*bus), (ROOM, ROOM), "{chip}: empty");
        assert_eq!(bus.uart_input_room(7), 0, "{chip}: no UART 7");
        bus.uart_input(1, &[0x55; 1000]);
        assert_eq!(room(&*bus), (ROOM, ROOM - 1000), "{chip}: 1000 bytes into UART1");
        bus.uart_input(0, &[0x55; 300]);
        assert_eq!(room(&*bus), (ROOM - 300, ROOM - 1000), "{chip}: then 300 into UART0");
    }
}
