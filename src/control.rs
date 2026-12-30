//! Settings are validated before the overlay sees them. Never launch a target from an editor preview.
use crate::picker;
use livepixel::{
    actions::{self, Entries},
    local, replace, vault, Prefs, APPEARANCE, BAND, SETTINGS_CHANGED, SHORTCUTS, UNITS,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::PathBuf,
};
use windows::{
    core::w,
    Win32::{
        Foundation::*,
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
};
type Answer<T> = Result<T, String>;
#[derive(Clone, Serialize, Deserialize, PartialEq)]
struct Values {
    prefs: Prefs,
    percent: bool,
    band: Entries,
    wheel: Entries,
    keys: Entries,
    trigger: String,
    oc: Value,
}
fn load_text(name: &str, fallback: &str) -> Answer<String> {
    match fs::read_to_string(local(name)) {
        Ok(v) => Ok(v),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(fallback.into()),
        Err(_) => Err(format!(
            "Cannot read {name}. Your original settings were kept."
        )),
    }
}
fn oc_signal(command: usize) -> bool {
    std::env::var_os("LIVEPIXEL_CAPTURE_DATA").is_none() && livepixel::companion::ask(command, 4000) == Some(1)
}
/// How starting OpenCapture is going: nothing while it is under way, then what went wrong, if anything did.
static STARTING: std::sync::Mutex<Option<Result<(), &'static str>>> = std::sync::Mutex::new(Some(Ok(())));
fn oc_start(again: bool) {
    // Tests leave the installed one alone.
    if std::env::var_os("LIVEPIXEL_CAPTURE_DATA").is_some() {
        return;
    }
    if let Ok(mut state) = STARTING.lock() {
        if state.take().is_none() {
            return;
        }
    }
    std::thread::spawn(move || {
        let done = livepixel::companion::ready(again);
        if let Ok(mut state) = STARTING.lock() {
            *state = Some(done);
        }
    });
}
fn oc_read() -> Value {
    if !oc_signal(0) {
        return Value::Null;
    }
    fs::read(livepixel::capture_data().join("state.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}
fn oc_apply(value: &Value) -> Answer<()> {
    let root = livepixel::capture_data();
    let request = root.join("request.json");
    replace(
        &request,
        &serde_json::to_vec(value).map_err(|e| e.to_string())?,
    )
    .map_err(|_| "Cannot send settings to OpenCapture.")?;
    let ok = oc_signal(1);
    let _ = fs::remove_file(request);
    if ok {
        return Ok(());
    }
    Err(fs::read_to_string(root.join("error.txt"))
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "OpenCapture is unavailable. Start it, then choose Refresh.".into()))
}
impl Values {
    fn load() -> Answer<Self> {
        let lines = load_text(BAND, include_str!("../LivePixel.actions.txt"))?;
        let band = actions::band(&lines)
            .ok_or("Unable to load your quick actions. No files were changed.")?
            .into_iter()
            .map(|s| match s.split_once('\t') {
                Some((a, b)) => (a.into(), b.into()),
                None => (String::new(), s),
            })
            .collect();
        let (trigger, wheel, keys) = actions::parse(&load_text(SHORTCUTS, actions::DEFAULT)?)
            .ok_or("Unable to load your shortcuts. No files were changed.")?;
        let prefs: Prefs = serde_json::from_str(&load_text(APPEARANCE, "{}")?)
            .map_err(|_| "LivePixel settings could not be read. No files were changed.")?;
        Ok(Self {
            prefs: prefs.normalized(),
            percent: load_text(UNITS, "gb")?.trim() == "percent",
            band,
            wheel,
            keys,
            trigger,
            oc: oc_read(),
        })
    }
    /// Not the same on disk; OpenCapture's settings are its own.
    fn differs(&self, other: &Self) -> bool {
        self.band != other.band
            || self.wheel != other.wheel
            || self.keys != other.keys
            || self.trigger != other.trigger
            || self.prefs != other.prefs
            || self.percent != other.percent
    }
    fn fill_ids(&self) -> HashSet<String> {
        self.band
            .iter()
            .chain(&self.wheel)
            .chain(&self.keys)
            .filter_map(|(_, v)| vault::key(v).map(|_| v.clone()))
            .collect()
    }
    fn validate(&self, old: &Self) -> Answer<()> {
        if !(1..=20).contains(&self.band.len()) || !(1..=16).contains(&self.wheel.len()) {
            return Err("Keep 1–20 quick actions and 1–16 radial actions.".into());
        }
        if self.prefs.exclusions.iter().any(|(key, name)| {
            key.is_empty()
                || name.trim().is_empty()
                || name.contains(['\\', '/', '*', '?', '\n', '\r'])
        }) {
            return Err(
                "Choose an application or enter its executable name for each exclusion.".into(),
            );
        }
        let mut inputs = HashSet::new();
        for (sequence, word) in &self.prefs.preferred {
            if sequence.is_empty()
                || sequence.len() > 48
                || !sequence.bytes().all(|b| b.is_ascii_lowercase())
                || !inputs.insert(sequence)
                || word.trim().is_empty()
                || word.chars().count() > 72
                || word.chars().any(char::is_control)
            {
                return Err(
                    "Use unique Pinyin inputs with letters A–Z and a non-empty suggestion.".into(),
                );
            }
        }
        let mut ids = HashSet::new();
        for (section, items) in [
            ("Quick actions", &self.band),
            ("Radial menu", &self.wheel),
            ("Shortcuts", &self.keys),
        ] {
            for (i, (label, action)) in items.iter().enumerate() {
                if (label.trim().is_empty() && section != "Quick actions")
                    || label.contains(['\n', '\r', '\t', '=', '\0'])
                    || label.starts_with(['#', '['])
                {
                    return Err(format!("{section} · slot {} needs a valid name.", i + 1));
                }
                if action.is_empty()
                    || action.contains(['\n', '\r', '\t', '\0'])
                    || action.starts_with('#')
                    || action.len() > 32767
                    || action.starts_with("fill:") && vault::key(action).is_none()
                {
                    return Err(format!("{section} · check the action in slot {}.", i + 1));
                }
                if vault::key(action).is_some() && !ids.insert(action) {
                    return Err("Each Fill text field action needs its own saved text.".into());
                }
                if action.contains('|')
                    || action.starts_with("keys:")
                    || action.starts_with("text:")
                    || action.starts_with("wait:")
                    || action.starts_with("open:")
                {
                    for step in action.split('|').map(str::trim) {
                        let good = if let Some(combo) = step.strip_prefix("keys:") {
                            combo.split('+').all(|s| actions::key(s).is_some())
                        } else if let Some(delay) = step.strip_prefix("wait:") {
                            delay.trim().parse::<u64>().is_ok_and(|v| v <= 60_000)
                        } else if let Some((name, target)) = step.split_once(':') {
                            matches!(name, "text" | "open") && !target.trim().is_empty()
                        } else {
                            matches!(step, "captures" | "videos")
                        };
                        if !good {
                            return Err(format!("{section} · check the steps in slot {}.", i + 1));
                        }
                    }
                }
            }
        }
        let side = match self.trigger.to_ascii_lowercase().as_str() {
            "xbutton1" => "M:8388608",
            "xbutton2" => "M:16777216",
            _ => "",
        };
        if !side.is_empty() && ["zone", "colour"].iter().any(|k| self.oc[k]["code"] == side) {
            return Err("The radial menu and OpenCapture use the same mouse button. Choose another for one of them.".into());
        }
        let mut used = HashSet::new();
        let combos = |s: &Self| {
            s.keys
                .iter()
                .map(|v| v.0.clone())
                .chain(std::iter::once(s.trigger.clone()).filter(|s| {
                    !matches!(
                        s.to_ascii_lowercase().as_str(),
                        "xbutton1" | "xbutton2" | "off"
                    )
                }))
                .collect::<Vec<_>>()
        };
        let existing = combos(old);
        for key in combos(self) {
            let Some((mods, v)) = actions::chord(&key) else {
                return Err(format!("Check the shortcut “{key}”."));
            };
            if !used.insert((mods.0, v.0)) {
                return Err(format!("“{key}” is already assigned."));
            }
            if let Some(owner) = taken_by_taskbar(&self.prefs, mods, v) {
                return Err(format!("“{key}” opens {owner} in the LivePixel taskbar. Choose another shortcut."));
            }
            if !existing
                .iter()
                .any(|s| actions::chord(s) == Some((mods, v)))
            {
                unsafe {
                    if RegisterHotKey(None, 6023, mods, v.0 as u32).is_err() {
                        return Err(format!("Windows or another app is using “{key}”."));
                    }
                    let _ = UnregisterHotKey(None, 6023);
                }
            }
        }
        Ok(())
    }
}
/// The taskbar answers these before a registered shortcut would hear of them.
fn taken_by_taskbar(p: &Prefs, mods: HOT_KEY_MODIFIERS, key: VIRTUAL_KEY) -> Option<&'static str> {
    if !p.taskbar || mods.0 & !MOD_NOREPEAT.0 != MOD_WIN.0 {
        return None;
    }
    match key {
        VK_A if p.action_centre => Some("the action centre"),
        VK_Q | VK_S if p.win_key => Some("Search"),
        VK_V if p.bar_clipboard => Some("the clipboard history"),
        _ => None,
    }
}
// Retain comments and examples from previous versions when updating just the assignments.
fn encode_band(entries: &Entries, old: &str) -> String {
    let mut lines: Vec<String> = old
        .lines()
        .map(|s| s.trim_start_matches('\u{feff}'))
        .filter(|s| s.trim_start().starts_with('#'))
        .map(String::from)
        .collect();
    lines.extend(entries.iter().map(|(a, b)| {
        if a.is_empty() {
            b.clone()
        } else {
            format!("{a}\t{b}")
        }
    }));
    lines.join("\r\n") + "\r\n"
}
fn encode_keys(data: &Values, old: &str) -> String {
    let mut comments = [vec![], vec![], vec![]];
    let mut section = 0;
    for line in old.lines() {
        match line.trim() {
            "[wheel]" => section = 1,
            "[hotkeys]" => section = 2,
            s if s.starts_with('#') => comments[section].push(line),
            _ => {}
        }
    }
    let mut lines = comments[0]
        .iter()
        .map(|s| s.to_string())
        .collect::<Vec<_>>();
    lines.push(format!("trigger = {}", data.trigger));
    for (name, items, i) in [("wheel", &data.wheel, 1), ("hotkeys", &data.keys, 2)] {
        lines.push(format!("\r\n[{name}]"));
        lines.extend(comments[i].iter().map(|s| s.to_string()));
        lines.extend(items.iter().map(|(a, b)| format!("{a} = {b}")));
    }
    lines.join("\r\n") + "\r\n"
}
struct Changes {
    restore: Vec<(PathBuf, Option<Vec<u8>>)>,
    secrets: Vec<(String, String)>,
    committed: bool,
}
impl Changes {
    fn set(&mut self, name: &str, text: &str) -> Answer<()> {
        let path = local(name);
        let previous = match fs::read(&path) {
            Ok(s) => Some(s),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(_) => return Err(format!("Could not read {name}.")),
        };
        replace(&path, text.as_bytes())
            .map_err(|_| format!("Could not save {name}. Check folder permissions."))?;
        self.restore.push((path, previous));
        Ok(())
    }
    fn text(&mut self, key: &str, value: &str) -> Answer<()> {
        let previous = vault::read(key).map_err(|_| "Could not unlock saved text.")?;
        if previous != value {
            vault::write(key, value).map_err(|_| {
                "Could not protect saved text. Limit each action to 8,192 characters."
            })?;
            self.secrets.push((key.into(), previous));
        }
        Ok(())
    }
}
impl Drop for Changes {
    fn drop(&mut self) {
        if !self.committed {
            for (path, prev) in self.restore.iter().rev() {
                let _ = if let Some(bytes) = prev {
                    replace(path, bytes)
                } else {
                    fs::remove_file(path)
                };
            }
            for (key, text) in self.secrets.iter().rev() {
                let _ = vault::write(key, text);
            }
        }
    }
}
#[derive(Default)]
pub struct Session {
    loaded: Option<Values>,
}
impl Session {
    fn save(&mut self, req: &Value) -> Answer<Value> {
        let old = self.loaded.as_ref().ok_or("Reopen this window first.")?;
        let mut data: Values = serde_json::from_value(req["data"].clone())
            .map_err(|_| "Please check the setting values.")?;
        data.prefs = data.prefs.normalized();
        data.validate(old)?;
        let secrets: HashMap<String, String> =
            serde_json::from_value(req["fills"].clone()).map_err(|_| "Invalid saved text.")?;
        let ids = data.fill_ids();
        let before = Values::load()?;
        if old.differs(&before)
            || old.oc != before.oc && old.oc != data.oc
        {
            return Err("Settings changed elsewhere. Close and reopen this window before saving.".into());
        }
        let mut tx = Changes {
            restore: vec![],
            secrets: vec![],
            committed: false,
        };
        for (key, value) in secrets {
            if ids.contains(&key) {
                tx.text(&key, &value)?
            }
        }
        for removed in old.fill_ids().difference(&ids) {
            tx.text(removed, "")?
        }
        if data.prefs != old.prefs {
            tx.set(
                APPEARANCE,
                &serde_json::to_string_pretty(&data.prefs).map_err(|e| e.to_string())?,
            )?;
        }
        if data.percent != old.percent {
            tx.set(UNITS, if data.percent { "percent" } else { "gb" })?;
        }
        if data.band != old.band {
            tx.set(BAND, &encode_band(&data.band, &load_text(BAND, "")?))?;
        }
        if data.wheel != old.wheel || data.trigger != old.trigger || data.keys != old.keys {
            tx.set(
                SHORTCUTS,
                &encode_keys(&data, &load_text(SHORTCUTS, actions::DEFAULT)?),
            )?;
        }
        if data.oc != old.oc {
            oc_apply(&data.oc)?;
        }
        tx.committed = true;
        let running = Self::tell();
        data.oc = oc_read();
        self.loaded = Some(data.clone());
        Ok(json!({"data":data,"running":running}))
    }
    /// LivePixel reads its files again. False: it is not running.
    fn tell() -> bool {
        std::env::var_os("LIVEPIXEL_TEST").is_none()
            && unsafe {
                FindWindowW(w!("LivePixel.Overlay.1"), None).is_ok_and(|h| {
                    PostMessageW(Some(h), SETTINGS_CHANGED, WPARAM(0), LPARAM(0)).is_ok()
                })
            }
    }
    /// Somebody else has changed the files since this window read them.
    pub fn stale(&self) -> bool {
        match (&self.loaded, Values::load()) {
            (Some(old), Ok(now)) => old.differs(&now),
            _ => false,
        }
    }
    pub fn handle(&mut self, h: HWND, req: &Value) -> Answer<Value> {
        match req["op"].as_str().unwrap_or("") {
            "load" => {
                let data = Values::load()?;
                self.loaded = Some(data.clone());
                Ok(json!({"data":data,"options":actions::OPTIONS,"blockable":&livepixel::BLOCKABLE[..],"defaults":Prefs::default()}))
            }
            "browse" => Ok(json!(unsafe { picker::browse(h, req["folder"] == true) })),
            "read" => {
                let id = req["action"].as_str().unwrap_or("");
                if self
                    .loaded
                    .as_ref()
                    .is_none_or(|v| !v.fill_ids().contains(id))
                {
                    return Ok(json!(""));
                }
                vault::read(id)
                    .map(Value::String)
                    .map_err(|_| "Windows could not unlock this action.".into())
            }
            "save" => self.save(req),
            "forgetWords" => {
                match std::fs::remove_file(local(livepixel::WORDS)) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                        return Err("The learned words could not be deleted.".into())
                    }
                    _ => Self::tell(),
                };
                Ok(Value::Null)
            }
            "startOC" => {
                oc_start(req["again"] == true);
                Ok(Value::Null)
            }
            // The page asks until it is over, so the window never stands still.
            "startedOC" => match STARTING.lock().map(|s| *s).unwrap_or(Some(Ok(()))) {
                None => Ok(json!(false)),
                Some(done) => done.map(|_| json!(true)).map_err(Into::into),
            },
            "reloadOC" => {
                let state = oc_read();
                if let Some(s) = &mut self.loaded {
                    s.oc = state.clone()
                };
                Ok(state)
            }
            "apps" => Ok(json!(livepixel::catalog::settings_items())),
            "restore" => {
                if std::env::var_os("LIVEPIXEL_TEST").is_none() {
                    let status = std::process::Command::new(local("LivePixel.exe"))
                        .arg("--restore-taskbar")
                        .status()
                        .map_err(|_| "LivePixel.exe is missing.")?;
                    if !status.success() {
                        return Err("Windows taskbar recovery could not be confirmed.".into());
                    }
                }
                if let Some(values) = &mut self.loaded {
                    values.prefs.taskbar = false;
                }
                Ok(Value::Null)
            }
            _ => Err("Unknown settings request.".into()),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Values {
        let (trigger, wheel, keys) = actions::parse(actions::DEFAULT).unwrap();
        Values {
            trigger,
            wheel,
            keys,
            prefs: Prefs::default(),
            band: vec![
                ("".into(), "spotify:".into()),
                ("Name".into(), "fill:test".into()),
            ],
            oc: Value::Null,
            percent: false,
        }
    }
    #[test]
    fn config_roundtrip() {
        let mut v = fixture();
        v.keys.push(("Ctrl+Alt+N".into(), "open:calc.exe".into()));
        v.wheel[2].1 = "fill:three".into();
        let out = encode_keys(&v, actions::DEFAULT);
        assert!(out.contains("# Ctrl+Alt+N"));
        let (t, w, k) = actions::parse(&out).unwrap();
        assert_eq!(
            (t, w, k),
            (v.trigger.clone(), v.wheel.clone(), v.keys.clone())
        );
        assert_eq!(
            actions::band(&encode_band(&v.band, "# keep")).unwrap(),
            vec!["spotify:", "Name\tfill:test"]
        );
        v.validate(&v).unwrap();
    }
    #[test]
    fn isolated_editor_round_trip() {
        // Cargo places this test in a separate test binary, never the user's install.
        let guarded = local(APPEARANCE);
        let files = [
            APPEARANCE,
            BAND,
            SHORTCUTS,
            "LivePixel.fill-test-field.dat",
            "LivePixel.fill-test-radial.dat",
        ];
        assert!(files.iter().all(|name| !local(name).exists()));
        struct Cleanup;
        impl Drop for Cleanup {
            fn drop(&mut self) {
                for name in [
                    APPEARANCE,
                    BAND,
                    SHORTCUTS,
                    "LivePixel.fill-test-field.dat",
                    "LivePixel.fill-test-radial.dat",
                ] {
                    let _ = std::fs::remove_file(local(name));
                }
            }
        }
        let _cleanup = Cleanup;
        std::env::set_var("LIVEPIXEL_TEST", "1");
        std::env::set_var("LIVEPIXEL_CAPTURE_DATA", guarded.parent().unwrap());
        let mut session = Session::default();
        let mut v = session
            .handle(HWND::default(), &json!({"op":"load"}))
            .unwrap()["data"]
            .clone();
        let original = v.clone();
        v["prefs"]["exclusions"] = json!([
            ["radial", "TestGame.exe"],
            ["key:Ctrl+Alt+F9", "Example.exe"]
        ]);
        v["prefs"]["customFavourites"] = json!(true);
        v["prefs"]["favourites"] = json!(["shell:AppsFolder\\fixture"]);
        v["prefs"]["barGap"] = json!(15);
        v["band"][0] = json!(["Address", "fill:test-field"]);
        v["wheel"][2] = json!(["Reply", "fill:test-radial"]);
        v["keys"] = json!([["Ctrl+Alt+F9", "keys:Ctrl+A | wait:60 | text:Hello"]]);
        let mut fills = serde_json::Map::new();
        for id in ["fill:test-field", "fill:test-radial"] {
            fills.insert(id.to_owned(), json!(format!("Reusable\n你好 · {id}")));
        }
        let saved = session
            .handle(
                HWND::default(),
                &json!({"op":"save","data":v,"fills":fills}),
            )
            .unwrap();
        assert_eq!(saved["data"], v);
        for name in files {
            let bytes = std::fs::read(local(name)).unwrap();
            assert!(!bytes.windows(8).any(|chunk| chunk == b"Reusable"));
        }
        let mut fresh = Session::default();
        let after = fresh
            .handle(HWND::default(), &json!({"op":"load"}))
            .unwrap();
        assert_eq!(after["data"], v);
        for id in ["fill:test-field", "fill:test-radial"] {
            assert_eq!(
                fresh
                    .handle(HWND::default(), &json!({"op":"read","action":id}))
                    .unwrap(),
                fills[id]
            );
        }
        assert!(livepixel::blocked(
            &Prefs::load().exclusions,
            "radial",
            "testgame.exe"
        ));
        assert!(!livepixel::blocked(
            &Prefs::load().exclusions,
            "radial",
            "example.exe"
        ));
        fresh
            .handle(
                HWND::default(),
                &json!({"op":"save","data":original,"fills":{}}),
            )
            .unwrap();
        assert!(!local("LivePixel.fill-test-radial.dat").exists());
        assert!(!local("LivePixel.fill-test-field.dat").exists());
    }
    #[test]
    fn keys_of_the_taskbar() {
        let old = fixture();
        let mut v = old.clone();
        v.prefs.taskbar = true;
        v.prefs.action_centre = true;
        for key in ["Win+A", "Win+Shift+A"] {
            let (mods, k) = actions::chord(key).unwrap();
            assert_eq!(taken_by_taskbar(&v.prefs, mods, k).is_some(), key == "Win+A");
        }
        v.keys.push(("Win+A".into(), "open:calc.exe".into()));
        assert!(v.validate(&old).unwrap_err().contains("action centre"));
        let mut v = old.clone();
        v.oc = json!({"zone": {"code": "M:16777216"}, "colour": {"code": "K:131072:67"}});
        assert!(v.validate(&old).unwrap_err().contains("same mouse button"));
    }
    #[test]
    fn bad_edits() {
        let v = fixture();
        for bad in [
            "keys:BadKey",
            "wait:60001",
            "fill:../x",
            "url\nother",
            "text:",
        ] {
            let mut m = v.clone();
            m.band[0].1 = bad.into();
            assert!(m.validate(&v).is_err(), "{bad}");
        }
    }
}
