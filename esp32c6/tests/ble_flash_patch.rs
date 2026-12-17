//! ESP-IDF v5.5.4's unchanged Bluedroid `gatt_server` on the C6 with the virtual BLE controller.
//! While the guest advertises, the host writes a new app image over the running one (an update
//! written by a test harness), whose bytes differ only under `--ble`'s trampoline, with the image's
//! checksum and SHA-256 to match. The guest keeps serving; after a chip reset the bootloader
//! verifies the new image, and the guest advertises and serves again.
use esp_soc::SocBus as _;

const APP: usize = 0x1_0000;
const ADVERTISING: &str = "advertising name=\"ESP_GATTS_DEMO\"";
const READ: &str = "read handle=0x002a value=deedbeef";

/// Run until `done` holds for the `[ble]` lines since `lines` was cleared; 3 s of guest time at most.
fn run_until(m: &mut esp32c6::Machine, lines: &mut String, done: impl Fn(&str) -> bool) {
    while !done(lines) {
        assert!(m.seconds() < 3.0, "no match by t={:.3}s in {lines:?}", m.seconds());
        let stop = m.run(1_000_000);
        if let Some(text) = m.bus.ble_log_take() { lines.push_str(&text); }
        assert!(matches!(stop, esp_soc::Stop::MaxInsns), "stopped at t={:.3}s: {stop:?}\n{}", m.seconds(),
            String::from_utf8_lossy(&m.console.all));
    }
}

/// FIPS 180-4 SHA-256, for the digest an ESP-IDF app image ends with.
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01,
        0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc,
        0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147,
        0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08,
        0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
        0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2];
    let mut h: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 { msg.push(0); }
    msg.extend((data.len() as u64 * 8).to_be_bytes());
    for block in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 { w[i] = u32::from_be_bytes(block[i * 4..i * 4 + 4].try_into().unwrap()); }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..64 {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let t1 = v[7].wrapping_add(s1).wrapping_add((v[4] & v[5]) ^ (!v[4] & v[6])).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let t2 = s0.wrapping_add((v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]));
            v = [t1.wrapping_add(t2), v[0], v[1], v[2], v[3].wrapping_add(t1), v[4], v[5], v[6]];
        }
        for (a, b) in h.iter_mut().zip(v) { *a = a.wrapping_add(b); }
    }
    let mut out = [0; 32];
    for (i, word) in h.iter().enumerate() { out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes()); }
    out
}

/// `image` with `bytes` at `at`, inside a segment's data, and the checksum and the appended SHA-256
/// made to match (ESP-IDF's app image format: the checksum is the last byte of the 16-byte-aligned
/// segment data, the digest covers everything before it).
fn replace_in_image(image: &[u8], at: usize, bytes: &[u8]) -> Vec<u8> {
    assert!(image[0] == 0xe9 && image[23] == 1, "an app image with its SHA-256 appended");
    let mut end = 24;
    for _ in 0..image[1] { end += 8 + u32::from_le_bytes(image[end + 4..end + 8].try_into().unwrap()) as usize; }
    let checksum = (end + 16) & !15;
    assert!(at >= 24 && at + bytes.len() < end && image.len() == checksum + 32);
    assert_eq!(sha256(&image[..checksum]), image[checksum..], "the image's own digest");
    let mut out = image.to_vec();
    let xor = |b: &[u8]| b.iter().fold(0, |x, y| x ^ y);
    out[checksum - 1] ^= xor(&image[at..at + bytes.len()]) ^ xor(bytes);
    out[at..at + bytes.len()].copy_from_slice(bytes);
    let digest = sha256(&out[..checksum]);
    out[checksum..].copy_from_slice(&digest);
    out
}

#[test]
#[ignore = "set ESP32SIM_C6_GATT_SERVER to an ESP-IDF v5.5.4 examples/bluetooth/bluedroid/ble/gatt_server build directory for the C6; needs esp32c6_rev0_rom.elf (ESP32SIM_ROM_DIR or ESP-IDF)"]
fn external_c6_gatt_server_boots_an_image_written_over_its_ble_trampoline() {
    let build = std::path::PathBuf::from(std::env::var_os("ESP32SIM_C6_GATT_SERVER")
        .expect("ESP32SIM_C6_GATT_SERVER must name the C6 gatt_server build directory (gatt_server_demos.elf, .bin)"));
    let read = |name: &str| std::fs::read(build.join(name)).unwrap_or_else(|e| panic!("ESP32SIM_C6_GATT_SERVER/{name}: {e}"));
    let rom = esp_soc::rom::require("esp32c6_rev0_rom.elf");
    // As the CLI sets up `--chip c6 --flash-mb 2`: the JEDEC capacity follows the size.
    let mut m = esp32c6::machine([2, 0, 0, 0, 0, 1], 2 << 20);
    m.bus.set_flash_size(2 << 20);
    m.console.capture = true;
    m.load_rom(&std::fs::read(rom).expect("readable esp32c6_rev0_rom.elf")).unwrap();
    m.write_flash(0, &read("bootloader/bootloader.bin")).unwrap();
    m.write_flash(0x8000, &read("partition_table/partition-table.bin")).unwrap();
    let image = read("gatt_server_demos.bin");
    m.write_flash(APP, &image).unwrap();
    let elf_bytes = read("gatt_server_demos.elf");
    m.add_symbols(&elf_bytes).unwrap();
    m.bus.enable_ble(&esp_soc::elf::parse(&elf_bytes).unwrap()).unwrap();
    m.bus.ble_keep_log();
    m.boot_rom();
    let mut lines = String::new();
    run_until(&mut m, &mut lines, |l| l.contains(ADVERTISING));
    let (off, guest) = m.bus.flash_patch().map(|(off, bytes)| (off, bytes.to_vec())).expect("the trampoline is in");
    assert_eq!(guest, image[off - APP..off - APP + guest.len()], "the copy is the app's code");
    let trampoline = m.read_flash(off, guest.len()).unwrap().to_vec();
    println!("advertising at t={:.6}s; trampoline at flash {off:#x}, {} bytes", m.seconds(), guest.len());

    // The new image differs under the trampoline only: the guest's controller init there, which the
    // hooks replace, so the guest runs no differently with it.
    let written: Vec<u8> = (0..guest.len()).map(|i| 0xa5 ^ i as u8).collect();
    let update = replace_in_image(&image, off - APP, &written);
    m.write_flash(APP, &update).unwrap();
    assert_eq!(m.read_flash(off, written.len()), Some(&trampoline[..]), "the hooks are live: the trampoline stays");
    assert_eq!(m.bus.flash_patch(), Some((off, &written[..])));
    assert_eq!(&m.flash_image().unwrap()[APP..APP + update.len()], &update[..], "a saved image is the new one");
    m.bus.ble_command("connect").unwrap();
    m.bus.ble_command("read 0x002a").unwrap();
    lines.clear();
    run_until(&mut m, &mut lines, |l| l.contains(READ));
    println!("served a read after the write at t={:.6}s", m.seconds());
    m.bus.ble_command("disconnect").unwrap();
    lines.clear();
    run_until(&mut m, &mut lines, |l| l.contains(ADVERTISING));

    m.bus.request_reset(0x3);
    let stop = m.run(1_000_000);
    assert!(matches!(stop, esp_soc::Stop::SwReset), "{stop:?}");
    m.reboot();
    assert_eq!(m.read_flash(APP, update.len()), Some(&update[..]), "a reset puts the new image's bytes in");
    assert_eq!(m.bus.flash_patch(), None);
    lines.clear();
    run_until(&mut m, &mut lines, |l| l.contains(ADVERTISING));
    assert_eq!(m.read_flash(off, written.len()), Some(&trampoline[..]), "the next boot patches it again");
    assert_eq!(m.bus.flash_patch(), Some((off, &written[..])), "over the new image's bytes");
    m.bus.ble_command("connect").unwrap();
    m.bus.ble_command("read 0x002a").unwrap();
    lines.clear();
    run_until(&mut m, &mut lines, |l| l.contains(READ));
    println!("advertising and served a read after the reset at t={:.6}s", m.seconds());
    let console = String::from_utf8_lossy(&m.console.all);
    assert!(!console.contains("Checksum failed") && !console.contains("not bootable"), "{console}");
}
