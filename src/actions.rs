use windows::Win32::UI::Input::KeyboardAndMouse::*;
pub const DEFAULT: &str = include_str!("../LivePixel.shortcuts.txt");
pub const BAND: &str = include_str!("../LivePixel.actions.txt");
pub const OPTIONS: [(&str, &str, &str); 23] = [
    ("Spotify", "\u{e90b}", "spotify:"),
    ("Captures", "\u{e8c6}", "captures"),
    ("Clipboard history", "\u{e77f}", "clipboard"),
    ("File Explorer", "\u{e8b7}", "explorer.exe"),
    ("Calculator", "\u{e8ef}", "calc.exe"),
    ("Notifications", "\u{e91c}", "notifications"),
    ("Sound settings", "\u{e7f6}", "ms-settings:sound"),
    ("Display settings", "\u{e706}", "ms-settings:display"),
    ("Settings", "\u{e713}", "settings"),
    ("Windows Settings", "\u{e713}", "ms-settings:"),
    ("Wi-Fi", "\u{e701}", "ms-settings:network-wifi"),
    ("Bluetooth", "\u{e702}", "ms-settings:bluetooth"),
    ("Task Manager", "\u{e9d9}", "taskmgr.exe"),
    ("Notepad", "\u{e70b}", "notepad.exe"),
    ("Battery settings", "\u{e83e}", "ms-settings:batterysaver"),
    ("Sound mixer", "\u{e767}", "mixer"),
    ("Windows volume mixer", "\u{e767}", "ms-settings:apps-volume"),
    ("Quick settings", "\u{e71d}", "quick"),
    ("Mute / unmute", "\u{e74f}", "mute"),
    ("Show desktop", "\u{e770}", "desktop"),
    ("File shelf", "\u{e8b7}", "shelf"),
    ("OpenCapture capture", "\u{e722}", "opencapture:capture"),
    ("OpenCapture record", "\u{e714}", "opencapture:record"),
];
/// The one icon an action has, in the radial menu, on the band and in the settings.
pub fn glyph(action: &str) -> &'static str {
    let plain = action.strip_prefix("open:").unwrap_or(action);
    if let Some(o) = OPTIONS.iter().find(|o| o.2 == plain) {
        return o.1;
    }
    match action {
        a if a.starts_with("fill:") => "\u{e70f}",
        a if a.contains('|') || a.starts_with("wait:") => "\u{e917}",
        "videos" => "\u{e714}",
        "keys:Win+V" => "\u{e77f}",
        "keys:MediaPlayPause" => "\u{e103}",
        "keys:MediaPrev" => "\u{e892}",
        "keys:MediaNext" => "\u{e893}",
        a if a.starts_with("keys:") => "\u{e765}",
        a if a.starts_with("text:") => "\u{e8c1}",
        _ if plain.starts_with("https://") || plain.starts_with("http://") => "\u{e774}",
        _ => "\u{e8a9}",
    }
}
pub fn band(data: &str) -> Option<Vec<String>> {
    let items: Vec<_> = data
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
        .map(str::to_owned)
        .collect();
    (1..=20).contains(&items.len()).then_some(items)
}
pub fn key(s: &str) -> Option<VIRTUAL_KEY> {
    let s = s.trim().to_ascii_uppercase();
    if s.len() == 1 && s.as_bytes()[0].is_ascii_alphanumeric() {
        return Some(VIRTUAL_KEY(s.as_bytes()[0] as u16));
    }
    if let Some(n) = s
        .strip_prefix('F')
        .and_then(|n| n.parse::<u16>().ok())
        .filter(|n| (1..=24).contains(n))
    {
        return Some(VIRTUAL_KEY(VK_F1.0 + n - 1));
    }
    Some(match s.as_str() {
        "ALT" => VK_MENU,
        "CTRL" | "CONTROL" => VK_CONTROL,
        "SHIFT" => VK_SHIFT,
        "WIN" => VK_LWIN,
        "ESC" | "ESCAPE" => VK_ESCAPE,
        "ENTER" | "RETURN" => VK_RETURN,
        "TAB" => VK_TAB,
        "SPACE" => VK_SPACE,
        "LEFT" => VK_LEFT,
        "RIGHT" => VK_RIGHT,
        "UP" => VK_UP,
        "DOWN" => VK_DOWN,
        "HOME" => VK_HOME,
        "END" => VK_END,
        "BACKSPACE" => VK_BACK,
        "DELETE" | "DEL" => VK_DELETE,
        "INSERT" => VK_INSERT,
        "PGUP" => VK_PRIOR,
        "PGDN" => VK_NEXT,
        "VOLUMEUP" => VK_VOLUME_UP,
        "VOLUMEDOWN" => VK_VOLUME_DOWN,
        "VOLUMEMUTE" => VK_VOLUME_MUTE,
        "MEDIAPLAYPAUSE" => VK_MEDIA_PLAY_PAUSE,
        "MEDIANEXT" => VK_MEDIA_NEXT_TRACK,
        "MEDIAPREV" => VK_MEDIA_PREV_TRACK,
        _ => return None,
    })
}
pub fn chord(s: &str) -> Option<(HOT_KEY_MODIFIERS, VIRTUAL_KEY)> {
    let mut keys = s.split('+').map(key).collect::<Option<Vec<_>>>()?;
    let last = keys.pop()?;
    if [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN].contains(&last) {
        return None;
    }
    let mut mods = MOD_NOREPEAT;
    for k in keys {
        mods |= match k {
            VK_CONTROL => MOD_CONTROL,
            VK_MENU => MOD_ALT,
            VK_SHIFT => MOD_SHIFT,
            VK_LWIN => MOD_WIN,
            _ => return None,
        }
    }
    Some((mods, last))
}
pub type Entries = Vec<(String, String)>;
pub fn parse(data: &str) -> Option<(String, Entries, Entries)> {
    let mut section = "";
    let mut trigger = "XButton2".to_string();
    let (mut wheel, mut hotkeys) = (vec![], vec![]);
    for line in data.lines() {
        let line = line.trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            section = line;
            continue;
        }
        let (a, b) = line.split_once('=')?;
        let pair = (a.trim().to_string(), b.trim().to_string());
        if pair.0.is_empty() || pair.1.is_empty() {
            return None;
        }
        match section {
            "" if pair.0 == "trigger" => trigger = pair.1,
            "[wheel]" => wheel.push(pair),
            "[hotkeys]" => hotkeys.push(pair),
            _ => return None,
        }
    }
    ((1..=16).contains(&wheel.len())).then_some((trigger, wheel, hotkeys))
}
