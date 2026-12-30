use super::{local, APPEARANCE};
use serde::{Deserialize, Serialize};
use std::fs;
/// Keys that can be taken from Windows together with the Windows key. Win+L never reaches a program.
pub const BLOCKABLE: [&str; 33] = [
    "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "M", "N", "O", "P", "Q", "R", "S", "T",
    "U", "V", "W", "X", "Y", "Z", "1-9", "Tab", "Space", "Arrows", "Home", "Period", "Comma", "Pause",
];
/// Left alone unless somebody chooses them: files, the desktop, windows, displays, languages.
const KEPT: [&str; 10] = ["A", "D", "E", "I", "P", "R", "V", "Space", "Arrows", "Tab"];
/// Everything the system tab can show.
pub const STATS: [&str; 9] = [
    "cpu", "gpu", "vram", "ram", "network", "disk", "activity", "battery", "uptime",
];
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Prefs {
    pub scale: u16,
    pub wheel_scale: u16,
    /// The radial menu spirals out of the pointer. Off: it is there at once.
    pub wheel_motion: bool,
    /// How far round its actions come, in degrees.
    pub wheel_turn: u16,
    /// Against the clock.
    pub wheel_reverse: bool,
    pub wheel_speed: u16,
    pub wheel_bounce: u8,
    /// From the first action to the last, in milliseconds.
    pub wheel_gap: u16,
    pub opacity: u8,
    pub edge: u8,
    pub taskbar: bool,
    pub weather: bool,
    pub exclusions: Vec<(String, String)>,
    pub bar_layout: String,
    pub elements: Vec<String>,
    /// What the system tab shows, in this order.
    pub stats: Vec<String>,
    pub action_centre: bool,
    pub alt_tab: bool,
    pub floating_panels: bool,
    pub reserve_space: bool,
    pub bar_clipboard: bool,
    pub screen_time: bool,
    pub bar_ai: bool,
    pub bar_claude: bool,
    pub search_first: bool,
    pub magnify: bool,
    pub notification_button: bool,
    pub pinyin: bool,
    pub chinese_punctuation: bool,
    pub match_prefix: bool,
    /// Remember chosen words, on this computer only.
    pub learn_words: bool,
    /// Suggest the next word after one is sent.
    pub next_words: bool,
    /// Shift alone switches to English for a moment.
    pub shift_switch: bool,
    /// Sounds that are not told apart, such as z-zh.
    pub mixed_sounds: Vec<String>,
    /// Two keys for each syllable: xiaohe, ziranma, microsoft or sogou. Empty: written out.
    pub double_pinyin: String,
    pub traditional: bool,
    /// Choices on a page.
    pub choices: u8,
    /// One below the other.
    pub choices_list: bool,
    pub choices_scale: u16,
    /// Pictures and symbols beside the words they stand for.
    pub symbols: bool,
    pub preferred: Vec<(String, String)>,
    pub bar_scale: u16,
    pub bar_gap: u16,
    pub hide_fullscreen: bool,
    pub all_monitors: bool,
    pub win_key: bool,
    /// Keep the Windows key combinations in `blocked_keys` from Windows.
    pub block_shortcuts: bool,
    pub blocked_keys: Vec<String>,
    /// Answer in Start when nothing matches, with a model that runs on this computer.
    pub ask_ai: bool,
    /// Enable public topic lookup independently of local inference.
    pub ai_web: bool,
    /// Model tag in Ollama. Empty prefers Qwen, then the first available model.
    pub ai_model: String,
    pub custom_pins: bool,
    pub custom_favourites: bool,
    pub pinned: Vec<String>,
    pub favourites: Vec<String>,
    pub top: u16,
    pub close_delay: u16,
    pub motion: bool,
    pub import_images: bool,
    pub import_videos: bool,
    pub shelf_alerts: bool,
    /// Show new Windows notifications in the dynamic island for a moment.
    pub previews: bool,
    pub codex: bool,
    pub bars: bool,
}
impl Default for Prefs {
    fn default() -> Self {
        Self {
            scale: 100,
            wheel_scale: 100,
            wheel_motion: true,
            wheel_turn: 205,
            wheel_reverse: false,
            wheel_speed: 100,
            wheel_bounce: 50,
            wheel_gap: 90,
            opacity: 28,
            edge: 72,
            top: 0,
            taskbar: true,
            weather: true,
            bar_layout: "classic".into(),
            elements: ["network", "disk", "memory", "gpu", "cpu", "status", "pill", "apps"]
                .into_iter()
                .map(str::to_string)
                .collect(),
            stats: ["cpu", "gpu", "ram", "vram", "disk", "network"].map(String::from).into(),
            action_centre: true,
            alt_tab: true,
            floating_panels: false,
            reserve_space: true,
            bar_clipboard: false,
            screen_time: false,
            bar_ai: false,
            bar_claude: false,
            search_first: true,
            magnify: true,
            notification_button: true,
            exclusions: vec![
                ("radial".into(), "VALORANT-Win64-Shipping.exe".into()),
                ("radial".into(), "VALORANT.exe".into()),
                ("pointer".into(), "VALORANT-Win64-Shipping.exe".into()),
                ("pointer".into(), "VALORANT.exe".into()),
            ],
            pinyin: true,
            chinese_punctuation: true,
            match_prefix: true,
            learn_words: true,
            next_words: false,
            shift_switch: true,
            mixed_sounds: Vec::new(),
            double_pinyin: String::new(),
            traditional: false,
            choices: 7,
            choices_list: false,
            choices_scale: 100,
            symbols: true,
            preferred: Vec::new(),
            bar_scale: 100,
            bar_gap: 10,
            hide_fullscreen: true,
            all_monitors: true,
            win_key: true,
            block_shortcuts: false,
            blocked_keys: BLOCKABLE.iter().filter(|k| !KEPT.contains(k)).map(|k| k.to_string()).collect(),
            ask_ai: true,
            ai_web: false,
            ai_model: String::new(),
            custom_pins: false,
            custom_favourites: false,
            pinned: Vec::new(),
            favourites: Vec::new(),
            close_delay: 200,
            motion: true,
            import_images: true,
            import_videos: true,
            shelf_alerts: true,
            previews: true,
            codex: true,
            bars: true,
        }
    }
}
pub fn blocked(rules: &[(String, String)], key: &str, process: &str) -> bool {
    let exe = process.rsplit(['\\', '/']).next().unwrap_or_default();
    let stem = |s: &str| s.to_ascii_lowercase().trim_end_matches(".exe").to_string();
    !exe.is_empty()
        && rules.iter().any(|(action, app)| {
            (action == "all"
                || action.eq_ignore_ascii_case(key)
                || action == "hotkeys" && key.starts_with("key:"))
                && stem(app.trim()) == stem(exe)
        })
}
impl Prefs {
    pub fn normalized(mut self) -> Self {
        self.scale = self.scale.clamp(75, 160);
        self.wheel_scale = self.wheel_scale.clamp(75, 160);
        self.wheel_turn = self.wheel_turn.min(540);
        self.wheel_speed = self.wheel_speed.clamp(50, 200);
        self.wheel_bounce = self.wheel_bounce.min(100);
        self.wheel_gap = self.wheel_gap.min(300);
        self.opacity = self.opacity.clamp(10, 92);
        self.top = self.top.min(100);
        self.close_delay = self.close_delay.min(1000);
        self.edge = self.edge.min(100);
        self.bar_scale = self.bar_scale.clamp(75, 140);
        self.bar_gap = self.bar_gap.min(40);
        let mut seen = Vec::new();
        self.stats.retain(|s| {
            let new = STATS.contains(&s.as_str()) && !seen.contains(s);
            seen.push(s.clone());
            new
        });
        self.choices = self.choices.clamp(3, 9);
        self.choices_scale = self.choices_scale.clamp(80, 160);
        self.blocked_keys.retain(|k| BLOCKABLE.contains(&k.as_str()));
        self.ai_model.retain(|c| c.is_ascii_alphanumeric() || "._:/-".contains(c));
        self
    }
    pub fn load() -> Self {
        fs::read(local(APPEARANCE))
            .ok()
            .and_then(|b| serde_json::from_slice::<Self>(&b).ok())
            .unwrap_or_default()
            .normalized()
    }
}
