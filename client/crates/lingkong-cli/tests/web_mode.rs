use std::process::Command;

#[test]
fn web_cli_refuses_desktop_or_relay_arguments_before_accessing_state() {
    let cmd = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_lingkong-cli"));
        command
            .env("LINGKONG_MODE", "web")
            .env("LINGKONG_HOME", "invalid-relative");
        command
    };
    let help = cmd().arg("--help").output().unwrap();
    assert!(help.status.success());
    let text = std::str::from_utf8(&help.stdout).unwrap();
    assert!(text.contains("web status") && text.contains("ssh run"));
    assert!(!text.contains("screenshot"));
    for args in [
        &["devices"][..],
        &["ssh", "status"],
        &["web", "status", "--device", "local"],
        &["web", "status", "--relay", "https://example.invalid"],
        &["web", "other"],
    ] {
        let result = cmd().args(args).output().unwrap();
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        assert!(!result.stderr.is_empty());
    }
}
