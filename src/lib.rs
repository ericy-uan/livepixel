//! Shared on-disk model for the overlay and its separate Windows settings window.
mod options;
pub use options::{blocked, Prefs, BLOCKABLE, STATS};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
pub mod actions;
pub mod catalog;
pub mod companion;
pub mod vault;
pub const SETTINGS_CHANGED: u32 = 0x8000 + 75;
pub const APPEARANCE: &str = "LivePixel.settings.json";
pub const BAND: &str = "LivePixel.actions.txt";
pub const SHORTCUTS: &str = "LivePixel.shortcuts.txt";
pub const UNITS: &str = "LivePixel.ram.txt";
pub fn local(name: &str) -> PathBuf {
    std::env::current_exe()
        .unwrap_or_default()
        .with_file_name(name)
}
pub fn capture_home() -> PathBuf {
    std::env::var_os("OPENCAPTURE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default())
                .join(r"iCloudDrive\OpenCapture")
        })
}
pub fn capture_data() -> PathBuf {
    std::env::var_os("LIVEPIXEL_CAPTURE_DATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("OpenCapture")
        })
}
/// Change one setting in the file and leave everything else in it alone.
pub fn store(key: &str, value: serde_json::Value) -> bool {
    store_in(&local(APPEARANCE), key, value)
}
fn store_in(path: &std::path::Path, key: &str, value: serde_json::Value) -> bool {
    let mut all = match fs::read(path) {
        Ok(b) => match serde_json::from_slice::<serde_json::Value>(&b) {
            Ok(v) if v.is_object() => v,
            // Not readable: better not to write over it.
            _ => return false,
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
        Err(_) => return false,
    };
    all[key] = value;
    serde_json::to_vec_pretty(&all).is_ok_and(|b| replace(path, &b).is_ok())
}
// Replace in the same directory so a hot reload never observes a partial file.
pub fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension(format!(
        "{}.{}.tmp",
        path.extension().unwrap_or_default().to_string_lossy(),
        std::process::id()
    ));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    let res = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = res.and_then(|_| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn foreground_rules() {
        let mut p = Prefs::default();
        assert!(blocked(
            &p.exclusions,
            "radial",
            r"D:\VALORANT\VALORANT-Win64-Shipping.exe"
        ));
        assert!(!blocked(
            &p.exclusions,
            "key:Ctrl+Space",
            "VALORANT-Win64-Shipping.exe"
        ));
        assert!(!blocked(&p.exclusions, "radial", "valorant-installer.exe"));
        assert!(blocked(&p.exclusions, "pointer", "VALORANT-Win64-Shipping.exe"));
        assert!(!blocked(&p.exclusions, "pointer", "Spotify.exe"));
        p.exclusions
            .push(("key:Ctrl+F9".into(), "Calculator".into()));
        assert!(blocked(&p.exclusions, "key:ctrl+f9", "calculator.exe"));
        p.exclusions.push(("all".into(), "other.exe".into()));
        assert!(blocked(&p.exclusions, "pinyin", "other"));
    }
    #[test]
    fn bounds() {
        let p: Prefs = serde_json::from_str(
            r#"{"scale":1,"wheelScale":65000,"opacity":0,"top":500,"tint":"unknown"}"#,
        )
        .unwrap();
        let p = p.normalized();
        assert_eq!(
            (p.scale, p.wheel_scale, p.opacity, p.top),
            (75, 160, 10, 100)
        );
        assert!(p.import_videos);
        assert_eq!(p.edge, 72);
        assert_eq!(p.stats, ["cpu", "gpu", "ram", "vram", "disk", "network"]);
        let p: Prefs = serde_json::from_str(r#"{"wheelTurn":9000,"wheelSpeed":1,"wheelBounce":200,"wheelGap":5000}"#).unwrap();
        let p = p.normalized();
        assert_eq!((p.wheel_turn, p.wheel_speed, p.wheel_bounce, p.wheel_gap), (540, 50, 100, 300));
        assert!(p.wheel_motion && !p.wheel_reverse);
        let p: Prefs = serde_json::from_str(r#"{"stats":["ram","nonsense","ram","uptime"]}"#).unwrap();
        assert_eq!(p.normalized().stats, ["ram", "uptime"]);
    }
}
#[cfg(test)]
mod store_tests {
    use super::*;
    #[test]
    fn previews_are_on_until_switched_off() {
        assert!(Prefs::default().previews);
        assert!(serde_json::from_str::<Prefs>(r#"{"scale":100}"#).unwrap().previews);
        let path = std::env::temp_dir().join(format!("livepixel-prefs-{}.json", std::process::id()));
        fs::write(&path, r#"{"scale":120,"later":7}"#).unwrap();
        assert!(store_in(&path, "previews", false.into()));
        let all: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!((&all["scale"], &all["later"], &all["previews"]), (&120.into(), &7.into(), &false.into()));
        fs::write(&path, "{broken").unwrap();
        assert!(!store_in(&path, "previews", true.into()));
        assert_eq!(fs::read(&path).unwrap(), b"{broken");
        let _ = fs::remove_file(path);
    }
}