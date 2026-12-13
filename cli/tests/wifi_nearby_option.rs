// `--wifi-nearby` puts its networks around the access point of `--wifi` on every chip with a
// radio while the machine is set up: each one kept is named, and one with the access point's own
// SSID is left out with the reason. The S31 took the option and dropped it. No firmware is given,
// so the run stops after the setup; the status says nothing here.
#[test]
fn wifi_nearby_reaches_every_chip_with_a_radio() {
    for chip in ["s3", "c3", "c6", "esp32", "s31"] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_esp32sim"))
            .args(["--chip", chip, "--wifi", "ssid=lab", "--wifi-nearby", "ssid=Workshop,chan=11,rssi=-67", "--wifi-nearby", "ssid=lab"])
            .args(["--max-insns", "1", "--no-dump"]).output().unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains("[emu] network around: 'Workshop' bssid 02:4c:78:d1:1c:63 channel 11 -67 dBm (WPA2-PSK)"), "{chip}: {stderr}");
        assert!(stderr.contains("[emu] --wifi-nearby 'lab' left out: it has the access point's SSID"), "{chip}: {stderr}");
    }
}
