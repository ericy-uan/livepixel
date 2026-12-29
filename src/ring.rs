use crate::shell;
use livepixel::actions::{band, glyph, BAND, OPTIONS};
use std::{borrow::Cow, fs};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

pub struct Ring {
    pub slots: Vec<String>,
}
impl Ring {
    pub fn new() -> Self {
        let slots = fs::read_to_string(livepixel::local(livepixel::BAND))
            .ok()
            .and_then(|data| band(&data))
            .or_else(|| band(BAND))
            .unwrap_or_default();
        Self { slots }
    }
    pub fn target(&self, i: usize) -> &str {
        let slot = &self.slots[i];
        slot.split_once('\t').map(|v| v.1).unwrap_or(slot)
    }
    pub fn info(&self, i: usize) -> (Cow<'_, str>, &str) {
        let (name, glyph) = self.describe(i);
        (
            self.slots[i]
                .split_once('\t')
                .map(|v| Cow::Borrowed(v.0))
                .unwrap_or(name),
            glyph,
        )
    }
    fn describe(&self, i: usize) -> (Cow<'_, str>, &str) {
        let slot = self.target(i);
        if livepixel::vault::key(slot).is_some() {
            return ("Fill text field".into(), "\u{e70f}");
        }
        if slot.starts_with("keys:") {
            return ("Key combination".into(), glyph(slot));
        }
        if slot.starts_with("text:") {
            return ("Text snippet".into(), "\u{e8c1}");
        }
        let slot = slot.strip_prefix("open:").unwrap_or(slot);
        if let Some(o) = OPTIONS.iter().find(|o| o.2 == slot) {
            return (o.0.into(), o.1);
        }
        if slot.starts_with("https://") || slot.starts_with("http://") {
            return (slot.into(), "\u{e774}");
        }
        let stem = std::path::Path::new(slot)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(slot);
        (capitalised(stem), "\u{e71d}")
    }
    pub fn run(&self, i: usize) -> bool {
        match self.target(i) {
            "captures" => shell::open_newest(&crate::capture::folders()[0]),
            "notifications" => shell::notification_centre(),
            "settings" => {
                shell::settings();
            }
            "clipboard" => shell::shortcut(VK_V),
            "desktop" => shell::shortcut(VK_D),
            "quick" => shell::shortcut(VK_A),
            "mute" => return true,
            "videos" => shell::open_newest(&crate::capture::folders()[1]),
            t if livepixel::vault::key(t).is_some() => {}
            t if ["keys:", "open:", "wait:", "text:", "opencapture:", "shelf", "mixer"]
                .iter()
                .any(|prefix| t.starts_with(prefix)) =>
            {
                crate::shortcuts::execute(t.to_string())
            }
            target => shell::open(target),
        }
        false
    }
}
fn capitalised(name: &str) -> Cow<'_, str> {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_lowercase() => {
            format!("{}{}", first.to_uppercase(), chars.as_str()).into()
        }
        _ => name.into(),
    }
}
