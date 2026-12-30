//! Run the renderer in a child. Failures during process shutdown otherwise
//! happen after the test harness has already announced that the test passed.
#[test]
fn ai_widget_releases_its_graphics_device_before_exit() {
    use std::{fs, process::Command};
    let root = std::env::temp_dir().join(format!("lp-marks-{:032x}", windows::core::GUID::new().unwrap().to_u128()));
    fs::create_dir(&root).unwrap();
    let png = root.join("marks.png");
    let output = Command::new(env!("CARGO_BIN_EXE_LivePixelBar"))
        .env("LIVEPIXEL_BAR_HOME", &root).args(["--render", "widget-ai"]).arg(&png).output().unwrap();
    let painted = fs::metadata(&png).is_ok_and(|m| m.len() > 8);
    let _ = fs::remove_file(png);
    let _ = fs::remove_dir(root);
    assert!(painted && output.status.success(), "{output:?}");
}
