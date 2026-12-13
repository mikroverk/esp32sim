#[test]
fn script_uart_crlf_requires_script() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_esp32sim"))
        .arg("--script-uart-crlf").output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--script-uart-crlf requires --script"));
}
