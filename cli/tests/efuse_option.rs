// `--efuse-user-data` and `--efuse-hmac-key` reject what does not fit the eFuse block, and the chips
// without them, before any firmware is needed.
#[test]
fn invalid_efuse_options_exit_as_usage_errors() {
    let key = "0".repeat(64);
    let (long, no_block, block_6, short, not_hex) = ("x".repeat(33), key.clone(), format!("6:{key}"), format!("0:{}", &key[2..]), format!("0:{}é", &key[2..]));
    for (args, why) in [
        (vec!["--efuse-user-data", ""], "1 to 32 bytes"),
        (vec!["--efuse-user-data", &long], "1 to 32 bytes"),
        (vec!["--efuse-hmac-key", &no_block], "expected N:HEX"),
        (vec!["--efuse-hmac-key", &block_6], "expected N:HEX"),
        (vec!["--efuse-hmac-key", &short], "expected N:HEX"),
        (vec!["--efuse-hmac-key", &not_hex], "expected N:HEX"),
        (vec!["--chip", "c3", "--efuse-user-data", "SN1"], "only on the S3"),
    ] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_esp32sim")).args(&args).output().unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}: {stderr}");
        assert!(stderr.contains(why) && !stderr.contains("panicked"), "{args:?}: {stderr}");
    }
}
