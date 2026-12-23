//! `--display-rotate` on the command line: what it takes, where it is refused, and the picture
//! `--tft-png` saves with it. No ROM and no firmware: an app of one instruction, on the C6 board
//! whose panel is 172×320.
use std::process::{Command, Output};

fn run(args: &[&str]) -> Output { Command::new(env!("CARGO_BIN_EXE_esp32sim")).args(args).output().unwrap() }

#[test]
fn other_angles_and_boards_without_a_panel_are_refused() {
    for (args, want) in [
        (&["--display-rotate", "45"][..], "--display-rotate: \"45\": expected 0, 90, 180 or 270"),
        (&["--display-rotate", "360"], "--display-rotate: \"360\": expected 0, 90, 180 or 270"),
        (&["--display-rotate", "-90"], "--display-rotate: \"-90\": expected 0, 90, 180 or 270"),
        (&["--board", "none", "--display-rotate", "90"], "--display-rotate: board 'none' has no display"),
        (&["--board", "waveshare-cam", "--display-rotate", "0"], "--display-rotate: board 'waveshare-cam' has no display"),
        (&["--board", "custom", "--device", "0:0x76:bmp280", "--display-rotate", "90"], "--display-rotate: board 'custom' has no display"),
        (&["--chip", "c3", "--display-rotate", "90"], "--display-rotate: board 'none' has no display"),
        (&["--board", "tcp:127.0.0.1:1", "--display-rotate", "90"], "--display-rotate: needs a board model in the emulator, not --board socket:/tcp:"),
    ] {
        let output = run(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert_eq!(String::from_utf8(output.stderr).unwrap().trim_end(), want, "{args:?}");
    }
}

#[test]
fn the_saved_display_is_turned() {
    let dir = std::env::temp_dir().join(format!("esp32sim-display-rotate-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (app, png) = (dir.join("app.bin"), dir.join("display.png"));
    // One segment of four bytes at the entry point, in HP SRAM: `j .`
    let mut image = vec![0xe9, 1, 0, 0];
    image.extend_from_slice(&0x4080_0000u32.to_le_bytes());
    image.resize(24, 0);
    for word in [0x4080_0000u32, 4, 0x0000_006f] { image.extend_from_slice(&word.to_le_bytes()); }
    std::fs::write(&app, &image).unwrap();
    let save = |rotate: &[&str]| {
        let mut args = vec!["--chip", "c6", "--board", "waveshare-c6-lcd147", "--boot", "app", "--app", app.to_str().unwrap(),
                            "--tft-png", png.to_str().unwrap(), "--max-insns", "10", "--no-dump"];
        args.extend(rotate);
        let output = run(&args);
        assert!(output.status.success(), "{rotate:?}: {}", String::from_utf8_lossy(&output.stderr));
        let png = std::fs::read(&png).unwrap();
        let field = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());   // IHDR's width and height
        ((field(16), field(20)), png)
    };
    let (size, plain) = save(&[]);
    assert_eq!(size, (3 * 172, 3 * 320));
    assert_eq!(save(&["--display-rotate", "0"]).1, plain);
    for (degrees, size) in [("90", (3 * 320, 3 * 172)), ("180", (3 * 172, 3 * 320)), ("270", (3 * 320, 3 * 172))] {
        assert_eq!(save(&["--display-rotate", degrees]).0, size, "{degrees}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
