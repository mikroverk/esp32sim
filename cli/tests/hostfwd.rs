// `--hostfwd` binds a host TCP or UDP port only when a NAT is attached, and refuses a run that
// could not deliver the SYN or the datagram to a guest.
#[test]
fn hostfwd_requires_wifi_and_nat() {
    let bin = env!("CARGO_BIN_EXE_esp32sim");
    let output = std::process::Command::new(bin)
        .args(["--hostfwd", "tcp:127.0.0.1:0-:80", "--max-insns", "1"]).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8(output.stderr).unwrap().contains("--hostfwd requires --wifi"));

    let output = std::process::Command::new(bin)
        .args(["--wifi", "ssid=demo", "--net", "none", "--hostfwd", "tcp:127.0.0.1:0-:80", "--max-insns", "1"]).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8(output.stderr).unwrap().contains("--hostfwd requires --net nat"));

    let output = std::process::Command::new(bin)
        .args(["--wifi", "ssid=demo", "--hostfwd", "sctp:127.0.0.1:0-:80", "--max-insns", "1"]).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8(output.stderr).unwrap().contains("expected tcp:HOST:HOSTPORT-GUEST:GUESTPORT or udp:"));

    let output = std::process::Command::new(bin)
        .args(["--board", "none", "--wifi", "ssid=demo", "--net", "nat,epoch=1767225600", "--hostfwd", "tcp:127.0.0.1:0-:80", "--max-insns", "1"]).output().unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!stderr.contains("--hostfwd requires"), "{stderr}");
    assert!(stderr.contains("hostfwd tcp 127.0.0.1:"), "{stderr}");
}

#[test]
fn hostfwd_binds_before_the_rom_is_required() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_esp32sim"))
        .args(["--board", "none", "--wifi", "ssid=demo", "--hostfwd", "tcp:127.0.0.1:0-:80", "--max-insns", "1"]).output().unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("hostfwd tcp 127.0.0.1:"), "{stderr}");
    assert!(stderr.contains("-> 10.0.2.15:80"), "{stderr}");
    assert!(!stderr.contains("panicked"), "{stderr}");
}

/// `--net nat,station=` moves the virtual network onto the station address's /24, and a forward
/// with no guest address goes to that station; a guest address given is kept, with a note when it
/// is off that /24. A mode or key `--net` does not know, and an address that cannot be a host on
/// its /24, are refused when the options are read, with or without `--wifi`.
#[test]
fn a_station_address_moves_the_network_and_the_forwards_with_it() {
    let bin = env!("CARGO_BIN_EXE_esp32sim");
    let output = std::process::Command::new(bin)
        .args(["--board", "none", "--wifi", "ssid=demo", "--net", "nat,station=192.168.1.50", "--hostfwd", "tcp:127.0.0.1:0-:80",
               "--hostfwd", "udp:127.0.0.1:0-192.168.1.60:7", "--hostfwd", "udp:127.0.0.1:0-10.0.2.15:9", "--max-insns", "1"]).output().unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    let line = |to: &str| stderr.lines().find(|l| l.starts_with("[emu] hostfwd") && l.contains(to)).unwrap_or_else(|| panic!("no forward to {to}: {stderr}"));
    assert!(stderr.contains("virtual network: station 192.168.1.50, gateway 192.168.1.2 "), "{stderr}");
    assert!(line("-> 192.168.1.50:80").ends_with(":80"), "{stderr}");
    assert!(line("-> 192.168.1.60:7").ends_with(":7"), "a guest address given is kept: {stderr}");
    assert!(line("-> 10.0.2.15:9").ends_with(":9 (not on the station's /24)"), "{stderr}");
    assert!(!stderr.contains("panicked"), "{stderr}");

    for (net, wifi, error) in [
        ("station=192.168.1.50", true, "--net: unknown mode \"station=192.168.1.50\" (nat or none, then ,epoch=S or ,station=A.B.C.D)"),
        ("bogus", true, "--net: unknown mode \"bogus\""),
        ("nat,station=127.0.0.1", true, "--net: invalid station address '127.0.0.1'"),
        ("nat,station=192.168.1", true, "--net: invalid station address '192.168.1'"),
        ("nat,station=192.168.1.255", false, "--net: invalid station address '192.168.1.255'"),
        ("none,mtu=1500", false, "--net: unknown option \"mtu=1500\""),
    ] {
        let mut args = vec!["--board", "none", "--net", net, "--max-insns", "1"];
        if wifi { args.extend(["--wifi", "ssid=demo"]); }
        let output = std::process::Command::new(bin).args(&args).output().unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(2), "{net}: {stderr}");
        assert!(stderr.contains(error), "{net}: {stderr}");
    }
}

#[test]
fn udp_hostfwd_binds_a_host_udp_port() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_esp32sim"))
        .args(["--board", "none", "--wifi", "ssid=demo", "--hostfwd", "udp:127.0.0.1:0-:7", "--hostfwd", "tcp:127.0.0.1:0-:80", "--max-insns", "1"]).output().unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("hostfwd udp 127.0.0.1:") && stderr.contains("-> 10.0.2.15:7"), "{stderr}");
    assert!(stderr.contains("hostfwd tcp 127.0.0.1:"), "{stderr}");
    assert!(!stderr.contains("panicked"), "{stderr}");
}
