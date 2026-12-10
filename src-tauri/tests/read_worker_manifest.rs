#[cfg(all(windows, not(feature = "desktop")))]
#[test]
fn read_worker_manifest_declares_per_monitor_v2_and_common_controls_6() {
    let bytes = std::fs::read(env!("CARGO_BIN_EXE_projectpane-read-worker")).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("PerMonitorV2"));
    assert!(text.contains("Microsoft.Windows.Common-Controls"));
    assert!(text.contains("version=\"6.0.0.0\""));
    assert!(text.contains("level=\"asInvoker\""));
}
