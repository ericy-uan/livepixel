//! Read-only queries of Windows' Applications shell folder and pinned shortcuts.
use crate::actions::Entries;
use std::{
    fs,
    path::{Path, PathBuf},
};
use windows::Win32::{System::Com::*, UI::Shell::*};
unsafe fn display(item: &IShellItem, kind: SIGDN) -> Option<String> {
    let raw = item.GetDisplayName(kind).ok()?;
    let value = raw.to_string().ok();
    CoTaskMemFree(Some(raw.as_ptr().cast()));
    value.filter(|s| !s.is_empty())
}
unsafe fn from_shell() -> windows::core::Result<Entries> {
    let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
    let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
    let mut apps = Vec::new();
    loop {
        let mut result = [None];
        if items.Next(&mut result, None).is_err() {
            break;
        }
        let Some(item) = result[0].take() else { break };
        if let (Some(name), Some(id)) = (
            display(&item, SIGDN_NORMALDISPLAY),
            display(&item, SIGDN_PARENTRELATIVEPARSING),
        ) {
            let path = if Path::new(&id).is_absolute() {
                id
            } else {
                format!("shell:AppsFolder\\{id}")
            };
            apps.push((name, path));
        }
    }
    Ok(apps)
}
fn folder(env: &str, suffix: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(env).unwrap_or_default()).join(suffix)
}
pub fn links(dir: &Path, depth: usize, out: &mut Entries) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() && depth > 0 {
            links(&path, depth - 1, out);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
        {
            out.push((
                label(&path.to_string_lossy()),
                path.to_string_lossy().into_owned(),
            ));
        }
    }
}
pub fn pinned() -> Entries {
    let mut out = Vec::new();
    links(
        &folder(
            "APPDATA",
            r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar",
        ),
        0,
        &mut out,
    );
    if out.is_empty() {
        out.push(("File Explorer".into(), "explorer.exe".into()))
    }
    out
}
pub fn label(target: &str) -> String {
    let s = Path::new(target)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(target);
    if s.eq_ignore_ascii_case("explorer") {
        return "File Explorer".into();
    }
    s.to_string()
}
pub fn installed() -> Entries {
    let mut apps = unsafe { from_shell().unwrap_or_default() };
    if apps.len() < 4 {
        links(
            &folder("APPDATA", r"Microsoft\Windows\Start Menu\Programs"),
            5,
            &mut apps,
        );
        links(
            &folder("ProgramData", r"Microsoft\Windows\Start Menu\Programs"),
            5,
            &mut apps,
        );
    }
    if crate::local("LivePixelSettings.exe").exists() {
        apps.push((
            "LivePixel Settings".into(),
            crate::local("LivePixelSettings.exe")
                .to_string_lossy()
                .into_owned(),
        ));
    }
    apps.sort_by_cached_key(|v| v.0.to_lowercase());
    apps.dedup_by(|a, b| a.0.eq_ignore_ascii_case(&b.0));
    apps
}
pub fn settings_items() -> serde_json::Value {
    serde_json::json!({"apps":installed(),"pins":pinned()})
}
pub const SETTINGS: &[(&str, &str)] = &[
    ("Windows Settings", "ms-settings:"),
    ("Display · Resolution and scaling", "ms-settings:display"),
    ("Sound · Output and microphone", "ms-settings:sound"),
    ("Volume mixer", "ms-settings:apps-volume"),
    ("Bluetooth and devices", "ms-settings:bluetooth"),
    ("Wi-Fi", "ms-settings:network-wifi"),
    ("Network and Internet", "ms-settings:network"),
    ("Personalisation · Colours", "ms-settings:colors"),
    (
        "Background · Wallpaper",
        "ms-settings:personalization-background",
    ),
    ("Power and battery", "ms-settings:batterysaver"),
    ("Windows Update", "ms-settings:windowsupdate"),
    ("Installed apps", "ms-settings:appsfeatures"),
    ("Default apps", "ms-settings:defaultapps"),
    ("Date and time", "ms-settings:dateandtime"),
    ("Language and region", "ms-settings:regionlanguage"),
    ("Accounts · Your info", "ms-settings:yourinfo"),
    ("Sign-in options", "ms-settings:signinoptions"),
    ("Mouse", "ms-settings:mousetouchpad"),
    ("Keyboard", "ms-settings:easeofaccess-keyboard"),
    ("Accessibility", "ms-settings:easeofaccess"),
    ("Notifications", "ms-settings:notifications"),
    ("Storage", "ms-settings:storagesense"),
    ("System · About", "ms-settings:about"),
    ("Startup apps", "ms-settings:startupapps"),
    ("Privacy", "ms-settings:privacy"),
    ("Taskbar", "ms-settings:taskbar"),
    ("Printers and scanners", "ms-settings:printers"),
    ("Windows Security", "windowsdefender:"),
    ("Apps for websites", "ms-settings:appsforwebsites"),
    ("VPN", "ms-settings:network-vpn"),
    ("Night light", "ms-settings:nightlight"),
    ("Clipboard", "ms-settings:clipboard"),
    ("Camera permissions", "ms-settings:privacy-webcam"),
    ("Microphone permissions", "ms-settings:privacy-microphone"),
    ("Focus", "ms-settings:quiethours"),
    ("Themes", "ms-settings:themes"),
    ("Fonts", "ms-settings:fonts"),
    ("Lock screen", "ms-settings:lockscreen"),
];
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Reads the Windows app catalogue"]
    fn finds_apps() {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
            let apps = installed();
            println!(
                "Discovered {} Windows apps and {} pinned links.",
                apps.len(),
                pinned().len()
            );
            for (name, id) in &apps {
                if matches!(
                    name.as_str(),
                    "Calculator" | "Notepad" | "File Explorer" | "Settings"
                ) {
                    println!("{name} -> {id}")
                }
            }
            assert!(apps.len() > 8);
            CoUninitialize();
        }
    }
}
