//! Explicit native gate; never launches without an authorized packaged executable.
#[test]
#[ignore = "requires packaged release and synthetic profile root; see docs/gpui/README.md"]
fn native_close_pending_work_and_present_outcomes() {
    let package = std::env::var("YTM_GPUI_TEST_PACKAGE").expect("set YTM_GPUI_TEST_PACKAGE");
    let evidence = std::env::var("YTM_GPUI_TEST_EVIDENCE").expect("set YTM_GPUI_TEST_EVIDENCE");
    let status = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/native.ps1"))
        .args(["-Package", &package, "-Evidence", &evidence])
        .status()
        .unwrap();
    assert!(status.success(), "native gate failed: {status}");
}
