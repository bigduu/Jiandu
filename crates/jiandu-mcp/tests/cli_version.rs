use std::process::Command;

#[test]
fn version_flags_report_the_mcp_version_without_opening_a_store() {
    let home = tempfile::tempdir().unwrap();
    for flag in ["--version", "-V"] {
        let output = Command::new(env!("CARGO_BIN_EXE_jiandu"))
            .arg(flag)
            .env("HOME", home.path())
            .env("USERPROFILE", home.path())
            .current_dir(home.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "{flag}: {output:?}");
        assert!(output.stderr.is_empty());
        assert_eq!(
            output.stdout,
            concat!("jiandu ", env!("CARGO_PKG_VERSION"), "\n").as_bytes()
        );
        assert!(!home.path().join(".jiandu").exists());
    }
}
