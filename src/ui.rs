use crate::{backing::Way, behind::{around, differs, Later}, stage::{Bars, Entry, Paper, Stage}};
use livepixel_motion::{Motion, Spring};
use livepixel_shapes::color;
use windows::Win32::Foundation::RECT;
use crate::{
    activity::{self, count, Feed},
    alerts::*,
    capture,
    clock::*,
    draw::*,
    mixer, monitor,
    ring::Ring,
    shell,
    system::*,
};
use std::{
    cell::Cell,
    time::{Duration, Instant},
};
use windows::Win32::Foundation::{HWND, POINT};

/// The open island. The band of actions around the page is 48 wide.
pub const WIDTH: f32 = 684.;
pub const HEIGHT: f32 = 228.;
/// The page.
const INNER: f32 = WIDTH - 96.;

/// Pages, in the order of the tabs.
pub const MUSIC: usize = 0;
pub const MIXER: usize = 1;
pub const SHELF: usize = 2;
pub const TIMER: usize = 3;
const SYSTEM: usize = 4;
const AI: usize = 5;
const TABS: [(&str, &str); 6] = [
    ("\u{e90b}", "Music"),
    ("\u{e767}", "Mixer"),
    ("\u{e8b7}", "File shelf"),
    ("\u{e917}", "Timer"),
    ("\u{e9d9}", "System"),
    // With the marks of both.
    ("", "AI"),
];
/// In the order of Model::feeds.
const MAKERS: [&str; 2] = ["Codex", "Claude"];
/// From one tab to the next.
const TAB: f32 = 46.;
/// What one AI at work takes in the compact view.
const WORK: f32 = 114.;
/// And a timer.
const COUNT: f32 = 105.;
/// The compact view with music, and without.
const SONG: f32 = 225.;
const IDLE: f32 = 339.;
/// Where the bars of the music are in it.
const FEW: f32 = 197.;
/// The middle of the open island, where the pages change: left, top, right, bottom.
const MIDDLE: [f32; 4] = [48., 42., WIDTH - 48., 182.];
/// Where every slider of the mixer starts in its column.
const MIX_X: f32 = 52.;
/// How long they are.
const MIX_W: f32 = 200.;
/// Apps below the master, and files, stand side by side.
pub const COLUMNS: usize = 2;
const COLUMN: f32 = 270.;
const MIX_ROWS: usize = 3;
/// As many at once.
pub const SHOWN: usize = COLUMNS * MIX_ROWS;
/// Start and length of the sliders on the music page.
const SEEK: [f32; 2] = [206., 304.];
const LOUD: [f32; 2] = [352., 158.];
/// Left edge of the bars of the music, from one to the next, and how wide one is.
const WAVE: [f32; 3] = [456., 9., 5.];
/// The buttons of the timer: the first one, from one to the next, their width.
const CHOICE: [f32; 3] = [212., 55., 50.];
/// Top of the master's row.
const MIX_TOP: f32 = 44.;
/// From one row to the next.
const MIX_STEP: f32 = 33.;
/// How often CPU and RAM are read while they are on screen.
const STATS: Duration = Duration::from_millis(200);
const PLAY: &str = "\u{e768}";
const PAUSE: &str = "\u{e769}";
const MUTE: &str = "\u{e74f}";
const SOUND: &str = "\u{e767}";
const RESET: &str = "\u{e72c}";
const PREV: &str = "\u{e892}";
const NEXT: &str = "\u{e893}";

pub enum Alert {
    Meter(&'static str, String, u8),
    Note(Notification),
    Message(String),
}
pub struct Model {
    /// Of Codex and of Claude.
    pub feeds: [Feed; 2],
    activity: [std::sync::mpsc::Receiver<Feed>; 2],
    working: [bool; 2],
    pub incoming: std::sync::mpsc::Receiver<String>,
    pub sys: Services,
    pub track: Track,
    wave: crate::wave::Wave,
    levels: [f32; 13],
    pub cover: Option<Cover>,
    pub audio: Option<Audio>,
    pub brightness: Option<u8>,
    pub battery: Power,
    pub stats: Usage,
    monitor: monitor::Monitor,
    pub more: monitor::Reading,
    /// The whole system tab was on screen, not only the small view.
    full: Cell<bool>,
    pub timer: Timer,
    pub files: Vec<String>,
    pub rows: Vec<mixer::Row>,
    pub ring: Ring,
    pub event: Option<(Alert, Instant)>,
    pub listen: Option<ListenerTask>,
    pub track_time: Instant,
    pub sampled: Instant,
    measured: Instant,
    /// CPU and RAM were on screen since the last poll.
    seen: Cell<bool>,
    /// What the time itself changes on screen: the clock, the timer, tasks gone quiet and limits that ran out.
    minute: String,
    left: u64,
    aged: (usize, usize),
    pub revision: u64,
    pub hidden: bool,
    /// The computer is locked, or its display is off.
    pub away: bool,
    pub reload: bool,
    pub percent: bool,
    pub request: Option<(String, String)>,
    clock: crate::shared::Shared,
    pub prefs: livepixel::Prefs,
}
impl Model {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            feeds: Default::default(),
            activity: [activity::watch(), activity::watch_claude()],
            working: [false; 2],
            incoming: capture::watch(),
            sys: Services::start(),
            track: Track::default(),
            wave: crate::wave::Wave::new(),
            levels: [0.; 13],
            cover: None,
            audio: None,
            brightness: None,
            battery: power(),
            stats: Usage::default(),
            monitor: monitor::Monitor::new(),
            more: monitor::Reading::default(),
            full: Cell::new(false),
            timer: Timer::default(),
            files: vec![],
            rows: vec![],
            ring: Ring::new(),
            event: None,
            listen: None,
            track_time: now,
            sampled: now - Duration::from_secs(2),
            measured: now - STATS,
            seen: Cell::new(true),
            minute: String::new(),
            left: 0,
            aged: (0, 0),
            revision: 1,
            hidden: false,
            away: false,
            request: None,
            clock: crate::shared::Shared::default(),
            prefs: livepixel::Prefs::load(),
            reload: false,
            percent: std::fs::read_to_string(Self::prefs()).is_ok_and(|v| v.trim() == "percent"),
        }
    }
    /// Listen for notifications, or stop, as the settings say.
    pub fn notices(&mut self) {
        if !self.prefs.previews {
            self.listen = None;
            if matches!(self.event, Some((Alert::Note(_), _))) {
                self.event = None
            }
        } else if self.listen.is_none() {
            self.listen = crate::alerts::start();
            if self.listen.is_none() {
                self.message("Notification access unavailable")
            }
        }
    }
    pub fn alert(&mut self, a: Alert, ms: u64) {
        self.event = Some((a, Instant::now() + Duration::from_millis(ms)));
        self.revision += 1
    }
    pub fn message(&mut self, s: &str) {
        self.alert(Alert::Message(s.into()), 3000)
    }
    pub fn poll(&mut self, now: Instant, mixing: bool) {
        let levels = self
            .wave
            .get(if self.track.playing && self.prefs.bars && !self.hidden && !self.away {
                &self.track.source
            } else {
                ""
            });
        // While it plays the bars are redrawn anyway. This is for the moment they drop.
        if !self.track.playing && levels != self.levels {
            self.revision += 1
        }
        self.levels = levels;
        while let Ok(file) = self.incoming.try_recv() {
            self.files.retain(|old| *old != file);
            self.files.insert(0, file);
            self.revision += 1;
            if self.prefs.shelf_alerts && !matches!(self.event, Some((Alert::Note(_), _))) {
                self.message("OpenCapture  ·  Added to shelf")
            }
        }
        for (i, done) in ["Codex  ·  Task updated", "Claude  ·  Task updated"].iter().enumerate() {
            while let Ok(feed) = self.activity[i].try_recv() {
                self.feeds[i] = if self.prefs.codex { feed } else { Feed::default() };
                // A long step without news is not the end of it.
                let running = self.feeds[i].tasks.iter().any(|t| t.status == "Running");
                if std::mem::replace(&mut self.working[i], running) && !running && self.prefs.codex {
                    self.message(done)
                }
                self.revision += 1;
            }
        }
        if self.event.as_ref().is_some_and(|e| now >= e.1) {
            self.event = None;
            self.revision += 1
        }
        while let Ok(v) = self.sys.updates.try_recv() {
            match v {
                Update::Media(t) => {
                    if t.title != self.track.title || t.artist != self.track.artist {
                        self.track_time = now
                    }
                    Cover::update(&mut self.cover, &t.art);
                    self.track = t;
                }
                Update::Audio(a) => {
                    if self.audio.is_some() && self.audio != Some(a) {
                        self.alert(
                            Alert::Meter(
                                if a.muted { MUTE } else { SOUND },
                                if a.muted {
                                    "Muted".into()
                                } else {
                                    format!("{}%", a.volume)
                                },
                                if a.muted { 0 } else { a.volume },
                            ),
                            1300,
                        )
                    }
                    self.audio = Some(a)
                }
                Update::Bright(v) => {
                    if self.brightness.is_some() {
                        self.alert(Alert::Meter("\u{e706}", format!("{v}%"), v), 1400)
                    }
                    self.brightness = Some(v)
                }
            }
            self.revision += 1
        }
        if let Some(n) = self.listen.as_ref().and_then(|l| l.rx.try_recv().ok()) {
            if let Some(n) = n {
                self.alert(Alert::Note(n), 5500)
            } else {
                self.listen = None;
                self.message("Notification access unavailable")
            }
        }
        if self.seen.replace(false) && now.duration_since(self.measured) >= STATS {
            // Whole steps, so that slow ticks still average the same rate.
            self.measured += STATS;
            if now.duration_since(self.measured) >= STATS {
                self.measured = now
            }
            if self.stats.sample() {
                self.revision += 1
            }
            if self.full.replace(false) {
                let more = self.monitor.look(&self.prefs.stats);
                if more != self.more {
                    self.more = more;
                    self.revision += 1
                }
            }
        }
        if now.duration_since(self.sampled) >= Duration::from_secs(1) {
            self.sampled = now;
            self.monitor.list(&self.prefs.stats);
            if mixing {
                let rows = mixer::rows().unwrap_or_default();
                if rows != self.rows {
                    self.revision += 1
                }
                self.rows = rows
            }
            let p = power();
            if let Some(v) = p.battery {
                if self.battery.plugged != p.plugged
                    || (p.battery != self.battery.battery
                        && ((!p.plugged && [5, 10, 20].contains(&v)) || v == 100))
                {
                    let state = if v == 100 && p.plugged {
                        "Fully charged"
                    } else if p.charging {
                        "Charging"
                    } else if p.plugged {
                        "Plugged in"
                    } else if v <= 20 {
                        "Low battery"
                    } else {
                        "On battery"
                    };
                    self.alert(Alert::Message(format!("{state}  ·  {v}%")), 2400);
                }
            }
            self.battery = p;
            let unix = activity::epoch();
            let limits = self.feeds.iter().flat_map(|f| f.limits.iter().flatten());
            let aged = (
                self.feeds.iter().map(Feed::running).sum(),
                limits.filter(|l| l.reset <= unix).count(),
            );
            if aged != self.aged {
                self.aged = aged;
                self.revision += 1
            }
        }
        if let Some(t) = self.clock.changed() {
            // The taskbar may notice the end a moment earlier.
            let over = t.is_none() && self.timer.watch.start.is_some() && self.timer.left(now) <= 1;
            self.timer.adopt(t.as_ref(), now);
            if over {
                self.alert(Alert::Message("Timer finished".into()), 6000)
            }
            self.revision += 1
        }
        if self.timer.tick(now) {
            self.clock.publish(None);
            self.alert(Alert::Message("Timer finished".into()), 6000)
        }
        let (minute, left) = (time(), self.timer.left(now));
        if minute != self.minute || left != self.left {
            self.minute = minute;
            self.left = left;
            self.revision += 1
        }
    }
    fn prefs() -> std::path::PathBuf {
        std::env::current_exe()
            .unwrap_or_default()
            .with_file_name("LivePixel.ram.txt")
    }
    /// Tell the taskbar about a timer that was changed here.
    pub fn share_timer(&mut self, now: Instant) {
        self.clock.publish(self.timer.shared(now));
        self.revision += 1
    }
    /// Read the shared timer at once instead of at the next look.
    pub fn timer_changed(&mut self) {
        self.clock.look_now()
    }
    /// What the wheel does on the timer page: one minute a notch, also while it runs.
    pub fn wind(&mut self, notches: i64, now: Instant) {
        if self.timer.wind(notches, now) {
            self.share_timer(now)
        }
    }
    /// A running or paused timer has a place in the compact view.
    fn countdown(&self) -> bool {
        self.timer.active()
    }
    /// Nothing on it goes away or counts down by itself.
    pub fn calm(&self) -> bool {
        self.event.is_none() && self.timer.watch.start.is_none()
    }
    pub fn toggle_ram(&mut self) {
        self.percent = !self.percent;
        if std::fs::write(Self::prefs(), if self.percent { "percent" } else { "gb" }).is_err() {
            self.message("RAM setting changed for this session")
        }
    }
    /// One entry of the system tab.
    fn stat(&self, key: &str) -> Stat {
        let r = &self.more;
        let part = |v: f32| (format!("{:.0}%", v * 100.), Some(v));
        let none = || ("–".to_string(), Some(0.));
        let bytes = |(used, total): (u64, u64)| {
            let v = used as f32 / total.max(1) as f32;
            let gb = used as f64 / 1_073_741_824.;
            (if self.percent { part(v).0 } else if gb < 99.5 { format!("{gb:.1} GB") } else { format!("{gb:.0} GB") }, Some(v))
        };
        let (mut second, mut heat, mut color) = (None, None, INK);
        // The same pictures as on the taskbar.
        let icon = match key {
            "cpu" => "cpu",
            "gpu" | "vram" => "graphics-card",
            "ram" => "server",
            "network" => "network",
            "disk" | "activity" => "hard-drive",
            "battery" => "battery-full",
            _ => "clock",
        };
        let (name, (value, level)) = match key {
            "cpu" => {
                heat = r.cpu_heat;
                // The number belongs to the end of the graph.
                let v = r.cpu.unwrap_or(self.stats.cpu as f32 / 100.);
                color = signal(v * 100., 75., 90., INK);
                ("CPU", part(v))
            }
            "gpu" => {
                heat = r.gpu_heat;
                color = signal(r.gpu.unwrap_or(0.) * 100., 75., 90., INK);
                ("GPU", r.gpu.map_or_else(none, part))
            }
            "vram" => ("VRAM", r.vram.map_or_else(none, bytes)),
            "ram" => ("RAM", (self.stats.memory(self.percent), Some(self.stats.ram as f32 / 100.))),
            "network" => {
                second = Some(monitor::speed(r.up));
                ("Network", (monitor::speed(r.down), None))
            }
            "disk" => (
                "Storage",
                r.disk.map_or_else(none, |(used, total)| {
                    let left = total.saturating_sub(used) as f64 / 1_073_741_824.;
                    if left < 50.5 {
                        color = signal(100., 1., 2., INK)
                    }
                    (format!("{left:.0} GB left"), Some(used as f32 / total.max(1) as f32))
                }),
            ),
            "activity" => ("Disk use", r.busy.map_or_else(none, part)),
            "battery" => ("Battery", self.battery.battery.map_or_else(none, |v| part(v as f32 / 100.))),
            _ => ("Uptime", (monitor::uptime(unsafe { windows::Win32::System::SystemInformation::GetTickCount64() }), None)),
        };
        Stat { name, icon, value, level, second, heat, color }
    }
    /// Which AI is working right now, and the tokens of what it is doing.
    fn at_work(&self) -> impl Iterator<Item = (usize, u64)> + '_ {
        self.feeds.iter().enumerate().filter(|(_, f)| f.running() > 0).map(|(i, f)| {
            let tokens = f.tasks.iter().filter(|t| t.running()).map(|t| if t.turn_tokens > 0 { t.turn_tokens } else { t.tokens }).sum();
            (i, tokens)
        })
    }
    /// What the bars of the music are painted in: the colours of the cover, or `calm` without any.
    fn tones(&self, calm: u32) -> [u32; 2] {
        let Some(tones) = self.cover.as_ref().and_then(|c| c.tones) else {
            return [crate::glass::neutral(calm) & 0xffffff; 2];
        };
        tones.map(|c| {
            let c = if crate::glass::dark() { c } else { color::dusky(c) };
            [c.r, c.g, c.b].iter().fold(0, |all, v| all << 8 | (v.clamp(0., 1.) * 255.).round() as u32)
        })
    }
    pub fn compact_size(&self) -> (f32, f32) {
        match self.event {
            Some((Alert::Note(_), _)) => (540., 82.),
            Some((Alert::Meter(..), _)) => (336., 40.),
            Some((Alert::Message(_), _)) => (459., 42.),
            None => {
                let base = if self.track.title.is_empty() { IDLE } else { SONG };
                let activity = WORK * self.at_work().count() as f32;
                let timer = if self.countdown() { COUNT } else { 0. };
                (base + activity + timer, 36.)
            }
        }
    }
}

struct Stat {
    name: &'static str,
    icon: &'static str,
    value: String,
    /// 0-1, for the bar.
    level: Option<f32>,
    /// What goes out, in place of the bar; `value` is what comes in.
    second: Option<String>,
    /// Degrees Celsius.
    heat: Option<f32>,
    color: u32,
}
/// Columns and rows of the system tab.
fn grid(n: usize) -> (usize, usize) {
    let cols = match n {
        4 => 2,
        _ => n.min(3),
    };
    (cols, n.div_ceil(cols))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Hit {
    #[default]
    None,
    Tab(usize),
    Slot(usize),
    Back,
    Forward,
    Toggle,
    Seek,
    Volume,
    Mute,
    Set(u64),
    Less,
    More,
    Start,
    Reset,
    Row(usize),
    Silence(usize),
    File(usize),
    Up,
    Down,
    Output,
    Notice,
}
impl Hit {
    pub fn slider(self) -> bool {
        matches!(self, Self::Volume | Self::Seek | Self::Row(_))
    }
    /// What it changes around the page, and what on the page.
    fn parts(self) -> [Self; 2] {
        match self {
            Self::Slot(_) | Self::Tab(_) => [self, Self::None],
            // A button on the page, with its name above.
            Self::Output => [self; 2],
            _ => [Self::None, self],
        }
    }
}
pub struct View {
    pub hwnd: HWND,
    shape: crate::glass::Shape,
    pub screen: shell::Screen,
    pub page: usize,
    pub offset: usize,
    pub hover: Hit,
    pub w: f32,
    pub h: f32,
    pub opened: bool,
    pub shown: bool,
    pub press: Option<(Hit, POINT)>,
    velocity: (f32, f32),
    last: Instant,
    inside: Instant,
    last_draw: Instant,
    stamp: u64,
    /// The state of the glass it was painted with.
    look: u64,
    pub pinned: bool,
    /// The mouse belongs to a game on this screen.
    pub ignores: bool,
    back: crate::backing::Backing,
    stage: Option<Stage>,
    /// Open or not, the page, and the size the glass is going to.
    goal: Option<(bool, usize, (f32, f32))>,
    /// How much glow the ink needs on what is behind, and when that was looked at.
    glow: f32,
    looked: Option<Instant>,
    looking: Option<Later<f32>>,
    /// A title too long for its place, how far it was moved, and when.
    title: Option<(f32, f32)>,
    rolled: f32,
    last_roll: Instant,
    /// The bars of the music are on their way.
    dances: bool,
    /// How far the song was when it was painted.
    second: u64,
    /// The bubble of the quick actions could not be made, so it is painted.
    still: bool,
    /// The quick actions it was painted with.
    slots: Vec<String>,
}
/// The glass on its way: opening lands softly and hardly swings, closing never does.
fn journey(open: bool, m: &Model) -> Option<Spring> {
    m.prefs.motion.then(|| if open { Spring::new(13.5, 0.9) } else { Spring::new(17., 1.) })
}
/// From page to page.
const SIDEWAYS: Spring = Spring::new(19., 1.);
/// A piece of a painted surface.
fn piece((w, h, px): (u32, u32, Vec<u8>), [left, top, right, bottom]: [f32; 4], scale: f32) -> Paper {
    let edge = |v: f32, most: u32| ((v * scale).round() as u32).min(most) as usize;
    let (x0, x1, y0, y1) = (edge(left, w), edge(right, w), edge(top, h), edge(bottom, h));
    let mut out = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
    for y in y0..y1 {
        let row = y * w as usize;
        out.extend_from_slice(&px[(row + x0) * 4..(row + x1) * 4])
    }
    Paper { frame: None, body: ((x1 - x0) as u32, (y1 - y0) as u32, out), at: (x0 as f32, y0 as f32) }
}
fn spring(value: &mut f32, velocity: &mut f32, target: f32, dt: f32) {
    let step = dt / 4.;
    for _ in 0..4 {
        *velocity += ((target - *value) * 765. - *velocity * 43.) * step;
        *value += *velocity * step;
    }
    if (*value - target).abs() < 0.18 && velocity.abs() < 5. {
        *value = target;
        *velocity = 0.
    }
}
impl View {
    pub fn new(hwnd: HWND, screen: shell::Screen) -> Self {
        let now = Instant::now();
        Self {
            hwnd,
            shape: crate::glass::Shape::default(),
            screen,
            page: 0,
            offset: 0,
            hover: Hit::None,
            w: SONG,
            h: 36.,
            opened: false,
            shown: false,
            press: None,
            velocity: (0., 0.),
            last: now,
            inside: now,
            last_draw: now,
            stamp: 0,
            look: 0,
            pinned: false,
            ignores: false,
            back: Default::default(),
            stage: None,
            goal: None,
            glow: 0.,
            looked: None,
            looking: None,
            title: None,
            rolled: 0.,
            last_roll: now,
            dances: false,
            second: 0,
            still: false,
            slots: vec![],
        }
    }
    pub fn monitor(&self) -> windows::Win32::Graphics::Gdi::HMONITOR {
        shell::screen_at(POINT { x: self.screen.center, y: self.screen.top })
    }
    pub fn ignore(&mut self, on: bool) {
        if std::mem::replace(&mut self.ignores, on) == on {
            return;
        }
        shell::untouchable(self.hwnd, on);
        if on && self.press.take().is_some() {
            unsafe {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
            }
        }
    }
    /// Open on this page, long enough for the pointer to get there.
    pub fn show(&mut self, page: usize) {
        (self.page, self.offset, self.opened) = (page, 0, true);
        self.inside = Instant::now() + Duration::from_secs(3);
    }
    pub fn pos(&self) -> POINT {
        POINT {
            x: self.screen.center - (self.w * self.screen.scale * 0.5).round() as i32,
            y: self.screen.top,
        }
    }
    pub fn local(&self, p: POINT) -> (f32, f32) {
        let o = self.pos();
        (
            (p.x - o.x) as f32 / self.screen.scale,
            (p.y - o.y) as f32 / self.screen.scale,
        )
    }
    pub fn expanded(&self) -> bool {
        self.w > WIDTH - 11. && self.h > HEIGHT - 10.
    }
    /// Its title has to be moved along, or without a compositor all of it painted again.
    pub fn rolls(&self) -> bool {
        self.title.is_some() || !crate::glass::live()
    }
    pub fn hit(&self, p: POINT, m: &Model) -> Hit {
        let (x, y) = self.local(p);
        if !self.expanded() {
            return if matches!(m.event, Some((Alert::Note(_), _))) {
                Hit::Notice
            } else {
                Hit::None
            };
        }
        hit(x, y, self.page, self.offset, m)
    }
    pub fn update(&mut self, now: Instant, p: POINT, m: &Model, paint: &Painter) -> bool {
        let (x, y) = self.local(p);
        let inside = crate::glass::contains(x, y, self.w, self.h)
            || (m.prefs.top == 0 && y >= 0. && y <= 1. && x >= 0. && x <= self.w);
        let note = matches!(m.event, Some((Alert::Note(_), _)));
        if note && self.press.is_none() {
            self.opened = false;
            self.inside = now;
        } else if inside || self.press.is_some() || self.pinned {
            self.inside = now;
            if !self.opened && !note {
                self.opened = true;
                self.page = MUSIC;
                self.offset = 0;
            }
        } else if now.duration_since(self.inside)
            >= Duration::from_millis(m.prefs.close_delay as u64)
        {
            self.opened = false
        }
        if self.page == MIXER {
            self.offset = self.offset.min(last(m.rows.len()))
        }
        if self.page == SHELF {
            self.offset = self.offset.min(last(m.files.len()))
        }
        let silent = m.track.title.is_empty();
        let stats = if self.opened {
            self.page == SYSTEM || (self.page == MUSIC && silent)
        } else {
            silent && m.event.is_none()
        };
        if stats {
            m.seen.set(true);
            if self.opened {
                m.full.set(true)
            }
        }
        let target = if self.opened {
            (WIDTH, HEIGHT)
        } else {
            m.compact_size()
        };
        let dt = now.duration_since(self.last).as_secs_f32().min(0.04);
        self.last = now;
        if crate::glass::live() {
            // The mouse goes by where the glass is heading. How it gets there is the compositor's business.
            (self.w, self.h) = target;
            self.velocity = (0., 0.);
            let hover = if inside { self.hit(p, m) } else { Hit::None };
            let active = if self.opened { self.page == MUSIC && m.track.playing } else { !silent && m.event.is_none() };
            return self.glide(now, dt, m, paint, hover, active);
        }
        (self.stage, self.goal) = (None, None);
        let moving = (self.w, self.h) != target;
        if moving && !m.prefs.motion {
            (self.w, self.h) = target;
            self.velocity = (0., 0.);
        } else if moving {
            spring(&mut self.w, &mut self.velocity.0, target.0, dt);
            spring(&mut self.h, &mut self.velocity.1, target.1, dt)
        }
        let hover = if inside { self.hit(p, m) } else { Hit::None };
        let active = if self.opened {
            self.page == MUSIC && m.track.playing
        } else {
            !silent && m.event.is_none()
        };
        let look = crate::glass::revision();
        let redraw = self.hover != hover
            || self.stamp != m.revision
            || self.look != look
            || !self.shown
            || moving
            || (active && now.duration_since(self.last_draw).as_millis() >= 48);
        self.hover = hover;
        if redraw {
            if let Some(c) = paint.surface(self.w, self.h, self.screen.scale) {
                c.pill(self.w, self.h);
                if self.expanded() {
                    c.shift((self.w - WIDTH) / 2., (self.h - HEIGHT) / 2.);
                    self.panel(&c, m, now)
                } else {
                    let (cw, ch) = m.compact_size();
                    if self.w >= cw - 3. && self.h >= ch - 3. {
                        c.shift((self.w - cw) / 2., (self.h - ch) / 2.);
                        compact(&c, m, now)
                    }
                }
                if c.present(self.hwnd, self.pos()) {
                    self.back.place(
                        self.hwnd,
                        self.pos(),
                        (self.w, self.h),
                        (self.h / 2.).min(crate::glass::RADIUS),
                        self.screen.scale,
                    );
                    self.shape
                        .sync(self.hwnd, self.w, self.h, self.screen.scale);
                    self.last_draw = now;
                    self.stamp = m.revision;
                    self.look = look;
                }
            }
        }
        moving
    }
    /// What it covers on the desktop when it is this large.
    fn room(&self, (w, h): (f32, f32)) -> RECT {
        let (s, k) = (self.screen, self.screen.scale);
        let half = (w * k / 2.) as i32;
        RECT { left: s.center - half, top: s.top, right: s.center + half, bottom: s.top + (h * k) as i32 }
    }
    /// Look at what is behind now and then, and just before opening. True when the glow has to change.
    /// Something that `moves` does not wait for the answer: it sets out with the glow it has, and is hardly there yet
    /// when that changes.
    fn look_behind(&mut self, now: Instant, fresh: bool, moves: bool) -> bool {
        let was_open = self.goal.is_some_and(|g| g.0);
        let opening = self.opened && !was_open && fresh;
        // Without a hand on the mouse or the keyboard hardly anything changes there but a film.
        let due = self.looking.is_none() && self.looked.is_none_or(|t| {
            let since = now.duration_since(t).as_secs_f32();
            since > 1.2 && (since > 5. || livepixel_platform::util::idle_seconds() as f32 <= since)
        });
        // Open it covers what it would have to look at, and so does the glass while it still gets smaller.
        let there = || self.back.glass().is_none_or(|g| g.settled(now));
        let mut light = None;
        if opening || (!self.opened && !fresh && due && there()) {
            let size = (self.w, self.h);
            let (small, whole) = if opening { (self.room(self.goal.map_or((IDLE, 36.), |g| g.2)), Some(self.room(size))) } else { (self.room(size), None) };
            self.looked = Some(now);
            if opening && !moves {
                self.looking = None;
                light = Some(around(small, whole))
            } else {
                self.looking = Some(Later::ask(move || around(small, whole)))
            }
        }
        if let Some(answer) = self.looking.as_ref().and_then(Later::get) {
            self.looking = None;
            light = Some(answer)
        }
        let Some(light) = light else { return false };
        let want = light.map_or(0., |l| crate::behind::need(l, crate::glass::dark()));
        let change = differs(self.glow, want);
        if change {
            self.glow = want
        }
        change
    }
    /// On live glass: set the movement off once, and paint only when something on the page changes. True while it moves.
    fn glide(&mut self, now: Instant, dt: f32, m: &Model, paint: &Painter, hover: Hit, active: bool) -> bool {
        let look = crate::glass::revision();
        let goal = (self.opened, if self.opened { self.page } else { 0 }, (self.w, self.h));
        let anew = self.look != look || !self.shown || self.stage.is_none();
        let fresh = anew || self.goal != Some(goal);
        let lit = self.look_behind(now, fresh, m.prefs.motion);
        let scale = self.screen.scale;
        // The bars move by themselves, and so does a long title on a layer of its own: along with them, or some 20
        // times a second like one that has to be painted.
        let elapsed = now.duration_since(m.track_time).as_secs_f32();
        let rolled = |t: Option<(f32, f32)>| t.map_or(0., |(full, wide)| (crate::draw::title_offset(full, wide, elapsed) * scale).round());
        let along = self.dances && self.stage.as_ref().is_some_and(Stage::has_title);
        let due = active && (along || now.duration_since(self.last_roll).as_millis() >= 48) && rolled(self.title) != self.rolled;
        if due {
            (self.rolled, self.last_roll) = (rolled(self.title), now)
        }
        // Without a layer for it the page has to be painted again.
        let rolls = due && !self.stage.as_ref().is_some_and(|s| s.roll(self.rolled));
        // The page and what is around it change for different reasons, and most often only the page does.
        let ([_, was_on], [_, on]) = (self.hover.parts(), hover.parts());
        let news = self.stamp != m.revision;
        let around = self.opened && (fresh || lit || self.hover.parts()[0] != hover.parts()[0] || (news && self.slots != m.ring.slots));
        let ticks = active && self.opened && self.second != m.track.now() as u64;
        let within = fresh || lit || news || rolls || ticks || was_on != on;
        self.hover = hover;
        if around || within {
            let was = self.goal;
            let resized = anew || was.is_none_or(|g| g.2 != goal.2);
            if resized {
                let Some(c) = paint.surface(self.w, self.h, scale) else { return false };
                c.touch();
                if !c.present(self.hwnd, self.pos()) {
                    return false;
                }
                self.shape.sync(self.hwnd, self.w, self.h, scale);
                let way = Way {
                    anchor: (0.5, 0.),
                    from: None,
                    spring: journey(self.opened, m),
                };
                if !self.back.glide(self.hwnd, self.pos(), (self.w, self.h), (self.h / 2.).min(crate::glass::RADIUS), scale, way) {
                    self.stage = None;
                    return false;
                }
            }
            if self.stage.as_ref().is_none_or(|s| s.stale(&self.back)) {
                self.stage = Stage::new(&self.back)
            }
            let mut frame = None;
            if around {
                let Some(c) = paint.surface(self.w, self.h, scale) else { return false };
                self.frame(&c, m, self.still);
                frame = Some(c.lit(self.glow));
                self.slots.clone_from(&m.ring.slots)
            }
            if !within {
                if let (Some(s), Some(px)) = (&self.stage, &frame) {
                    if s.frame(px).is_err() {
                        self.lost()
                    }
                }
                return self.keep_going(now, dt, m);
            }
            let Some(c) = paint.surface(self.w, self.h, scale) else { return false };
            // The bars move on a layer of their own, so what they need is laid down here.
            if m.prefs.bars && !m.track.title.is_empty() {
                if self.opened && self.page == MUSIC {
                    c.bed(48. + WAVE[0], 61., 13. * WAVE[1], 30., 0.22)
                } else if !self.opened && m.event.is_none() {
                    c.bed(FEW, 11., 20., 14., 0.22)
                }
            }
            c.apart.set(self.stage.is_some());
            if self.opened {
                c.shift(MIDDLE[0], 0.);
                self.middle(&c, m, now)
            } else {
                compact(&c, m, now)
            }
            self.title = c.rolls.get();
            self.rolled = rolled(self.title);
            let roll = c.roll.take();
            self.second = m.track.now() as u64;
            let ink = c.lit(self.glow);
            drop(c);
            let area = if self.opened { MIDDLE } else { [0., 0., self.w + 1., self.h + 1.] };
            let paper = Paper { frame, ..piece(ink, area, scale) };
            let light = resized.then(|| paint.surface(self.w, self.h, scale)).flatten().map(|c| {
                c.pill(self.w, self.h);
                c.pixels()
            });
            if let Some(s) = &mut self.stage {
                let turned = was.filter(|g| !anew && !resized && g.0 && self.opened && g.1 != self.page);
                let done = if let Some((_, from, _)) = turned {
                    s.slide(&paper, if self.page > from { 1. } else { -1. }, m.prefs.motion.then_some(SIDEWAYS))
                } else if fresh {
                    let time = |ms| Duration::from_millis(if m.prefs.motion { ms } else { 0 });
                    let was_open = was.is_some_and(|g| g.0);
                    // Opening, the page grows along with the glass; closing lets the glass get small first.
                    let entry = match (was_open, self.opened) {
                        (false, true) => Entry { enter: time(260), leave: time(120), after: time(30), from: 0.92, spring: journey(true, m) },
                        (true, false) => Entry { enter: time(180), leave: time(110), after: time(90), from: 1., spring: None },
                        _ => Entry { enter: time(150), leave: time(80), after: Duration::ZERO, from: 1., spring: None },
                    };
                    s.turn(&self.back, &paper, light.as_ref(), &entry)
                } else {
                    s.paint(&paper)
                };
                let glow = self.glow;
                if done.and_then(|_| s.title(roll, (glow.to_bits(), look), self.rolled, |r| paint.strip(r, scale, glow))).is_err() {
                    self.lost()
                }
            }
            if anew && !self.opened {
                self.rehearse(paint, m)
            }
            self.goal = Some(goal);
            self.last_draw = now;
            self.stamp = m.revision;
            self.look = look;
        }
        self.keep_going(now, dt, m)
    }
    /// The graphics device went away: all of it is made again.
    fn lost(&mut self) {
        if let Some(g) = crate::backing::gfx() {
            g.recover();
        }
        self.stage = None
    }
    /// What moves without being painted. True while something does.
    fn keep_going(&mut self, now: Instant, dt: f32, m: &Model) -> bool {
        let scale = self.screen.scale;
        let mut dancing = false;
        if let Some(s) = &mut self.stage {
            let music = m.prefs.bars && !m.track.title.is_empty();
            let bars = |x: f32, middle: f32, tall: f32, step: f32, wide: f32, n, calm| Bars { x: x * scale, middle: middle * scale, tall: tall * scale, step: step * scale, wide: wide * scale, n, tones: m.tones(calm) };
            let want = match (self.opened, self.page, music) {
                (true, MUSIC, true) => Some(bars(48. + WAVE[0], 76., 54., WAVE[1], WAVE[2], 13, INK)),
                (false, _, true) if m.event.is_none() => Some(bars(FEW, 18., 21., 4., 2.5, 5, ACCENT)),
                _ => None,
            };
            let _ = s.wave(want);
            let slot = match self.hover {
                Hit::Slot(i) if self.opened && !self.still => Some((i, m.ring.slots.len())),
                _ => None,
            };
            if s.choose(slot, scale, Motion { reduced: !m.prefs.motion, ..Default::default() }).is_err() {
                self.still = true;
                self.goal = None
            }
            dancing = if self.opened { s.levels(&m.levels, dt) } else { s.levels(&crate::wave::few(&m.levels), dt) }
        }
        self.dances = dancing;
        let moving = self.back.follow(now, scale);
        let fading = self.stage.as_mut().is_some_and(|s| s.tidy(now));
        moving || fading || dancing
    }
    /// Above other topmost windows, with the glass right behind.
    pub fn raise(&self) {
        shell::top(self.hwnd);
        self.back.under(self.hwnd)
    }
    pub fn hide(&mut self) {
        self.back.hide()
    }
    /// Paints the open island once for nobody. Its edge, fonts and icons are made then, not while it opens.
    fn rehearse(&self, paint: &Painter, m: &Model) {
        if let Some(c) = paint.surface(WIDTH, HEIGHT, self.screen.scale) {
            c.pill(WIDTH, HEIGHT);
            self.panel(&c, m, Instant::now());
            c.lit(self.glow);
        }
    }
    fn panel(&self, c: &Canvas, m: &Model, now: Instant) {
        self.frame(c, m, true);
        self.middle(c, m, now)
    }
    /// What stays from page to page: the actions around the edge and the tabs. Leaves the canvas at the middle.
    /// With `bubble` the one of the quick actions is painted, for want of one that moves.
    fn frame(&self, c: &Canvas, m: &Model, bubble: bool) {
        // Continuous U-shaped surround. Space the actions along the two arcs and three straight segments.
        c.inset();
        let n = m.ring.slots.len();
        for i in 0..n {
            let (x, y, _, _) = band((i as f32 + 0.5) / n as f32);
            let on = self.hover == Hit::Slot(i);
            let (_, icon) = m.ring.info(i);
            if on && bubble {
                let (outer, inner) = section(i, n);
                c.segment(&outer, &inner, crate::bubble::corner(n));
            }
            c.icon(
                icon,
                x,
                y,
                if n > 16 { 17. } else { 19. },
                if on { ACCENT } else { INK },
            );
            if i > 0 {
                let (x, y, a, b) = band(i as f32 / n as f32);
                c.line(
                    x - a * 10.,
                    y - b * 10.,
                    x + a * 10.,
                    y + b * 10.,
                    0x302b4058,
                    1.15,
                );
                c.line(
                    x - a * 10. + b,
                    y - b * 10. - a,
                    x + a * 10. + b,
                    y + b * 10. - a,
                    0xc9ffffff,
                    1.,
                );
            }
        }
        c.shift(48., 0.);
        for (i, (icon, _)) in TABS.iter().enumerate() {
            let x = 9. + TAB * i as f32;
            if self.page == i || self.hover == Hit::Tab(i) {
                c.lens(x, 7., TAB - 6., 30., 13.);
            }
            let color = if self.page == i { ACCENT } else { INK };
            let middle = x + (TAB - 6.) / 2.;
            if i == AI {
                mark(c, 0, middle - 9., 22., 15., color);
                mark(c, 1, middle + 9., 22., 15., color)
            } else {
                c.icon(icon, middle, 22., 16., color)
            }
        }
        // The pictures alone may not say it: what the pointer is on, or else the page.
        let (title, color) = match self.hover {
            Hit::Slot(i) => (m.ring.info(i).0.to_string(), ACCENT),
            Hit::Output => ("Output settings".into(), ACCENT),
            Hit::Tab(i) => (TABS[i].1.into(), ACCENT),
            _ => (TABS[self.page].1.into(), DIM),
        };
        c.right(&title, INNER - 16., 22., INNER - 40. - TAB * TABS.len() as f32, 13., BOLD, color);
    }
    /// The page itself.
    fn middle(&self, c: &Canvas, m: &Model, now: Instant) {
        match self.page {
            MUSIC => self.music(c, m, now),
            MIXER => self.mixer(c, m),
            SHELF => self.shelf(c, m),
            TIMER => self.timing(c, m, now),
            AI => {
                for i in 0..2 {
                    agent(c, i, &m.feeds[i], 16. + INNER / 2. * i as f32)
                }
                c.line(INNER / 2., 50., INNER / 2., 172., FAINT, 1.);
            }
            _ => self.stats(c, m),
        }
    }
    fn button(&self, c: &Canvas, hit: Hit, cx: f32, cy: f32, s: &str, major: bool) {
        let size = if major { 36. } else { 30. };
        let hot = self.hover == hit;
        if major || hot {
            c.lens(cx - size / 2., cy - size / 2., size, size, size / 2.);
        }
        c.icon(
            s,
            cx,
            cy,
            if major { 17. } else { 15. },
            if hot { ACCENT } else { INK },
        );
    }
    fn music(&self, c: &Canvas, m: &Model, now: Instant) {
        let t = &m.track;
        let a = m.audio.unwrap_or_default();
        if t.title.is_empty() {
            self.stats(c, m);
            return;
        }
        c.art(&m.cover, 16., 51., 118.);
        let phase = now.duration_since(m.track_time).as_secs_f32();
        let wide = if m.prefs.bars { WAVE[0] - 170. } else { INNER - 170. };
        c.marquee(&t.title, 154., if t.artist.is_empty() { 76. } else { 66. }, wide, phase, 19.);
        c.text(&t.artist, 154., 90., wide, 13.5, REG, DIM, false);
        for i in 0..if m.prefs.bars && !crate::glass::live() { 13 } else { 0 } {
            let p = i as f32;
            let height = 3. + 51. * m.levels[i];
            c.rect_raw(WAVE[0] + p * WAVE[1], 76. - height / 2., WAVE[2], height, WAVE[2] / 2., blend(m.tones(INK), p / 12.));
        }
        let done = if t.duration > 0. { (t.now() / t.duration) as f32 } else { 0. };
        c.bar(SEEK[0], 119., SEEK[1], done, ACCENT, t.seek && self.hover == Hit::Seek);
        for (x, v) in [(146., t.now()), (516., t.duration)] {
            c.text(&format_time(v as u64), x, 119., 54., 12., REG, DIM, true);
        }
        self.button(c, Hit::Back, 169., 152., PREV, false);
        self.button(c, Hit::Toggle, 212., 152., if t.playing { PAUSE } else { PLAY }, true);
        self.button(c, Hit::Forward, 255., 152., NEXT, false);
        self.button(c, Hit::Mute, 326., 152., if a.muted { MUTE } else { SOUND }, false);
        let level = if a.muted { 0. } else { a.volume as f32 / 100. };
        c.bar(LOUD[0], 152., LOUD[1], level, INK, true);
        let value = if a.muted { "Muted".into() } else { format!("{}%", a.volume) };
        c.text(&value, 516., 152., 54., 12., REG, DIM, true);
    }
    fn stats(&self, c: &Canvas, m: &Model) {
        let list = &m.prefs.stats;
        if list.is_empty() {
            c.text("Choose what to show in Settings", 10., 110., INNER - 20., 13., REG, DIM, true);
            return;
        }
        // The processor and the graphics card have graphs; the others stand beside them.
        let (graphs, list): (Vec<_>, Vec<_>) = list.iter().partition(|k| matches!(k.as_str(), "cpu" | "gpu"));
        let few = list.len() <= 4;
        let (cols, rows) = match (graphs.len(), list.len()) {
            (0, n) => grid(n),
            (1, n) if !few => (2, n.div_ceil(2)),
            (_, n) => if few { (1, n.max(1)) } else { (2, n.div_ceil(2)) },
        };
        const GAP: f32 = 24.;
        let start = match (graphs.len(), list.len()) {
            (0, _) => 18.,
            (_, 0) => INNER + 10.,
            _ => if few { 412. } else { 236. },
        };
        let trail = if graphs.is_empty() { vec![] } else { m.monitor.trail() };
        let n = graphs.len().max(1) as f32;
        // Next to each other, or one above the other where the rest needs two columns.
        let (over, wide, tall) = if few { (0., (start - 44. - 18. * (n - 1.)) / n, 126.) } else { (1., start - 44., (126. - 10. * (n - 1.)) / n) };
        for (i, key) in graphs.iter().enumerate() {
            let i = i as f32;
            let place = [18. + (wide + 18.) * i * (1. - over), 46. + (tall + 10.) * i * over, wide, tall];
            card(c, &m.stat(key), &trail, usize::from(*key == "gpu"), place)
        }
        let wide = (INNER - 18. - start - GAP * (cols - 1) as f32) / cols as f32;
        let step = 58f32.min(134. / rows as f32);
        let top = 110. - step * rows as f32 / 2.;
        for (i, key) in list.iter().enumerate() {
            let x = start + (wide + GAP) * (i % cols) as f32;
            let y = top + step * (i / cols) as f32;
            let s = m.stat(key);
            c.icon(s.icon, x + 7., y + 11., 14., DIM);
            c.text(s.name, x + 18., y + 11., wide * 0.5, 13., BOLD, DIM, false);
            match &s.second {
                Some(second) => {
                    for (v, y, down) in [(&s.value, y + 10., true), (second, y + 25., false)] {
                        arrow(c, x + wide - 73., y, down, if down { ACCENT } else { MINT });
                        c.right(v, x + wide, y, 70., 12., BOLD, INK)
                    }
                }
                None => c.right(&s.value, x + wide, y + 11., wide - 66., 13., BOLD, s.color),
            }
            if let Some(t) = s.heat {
                c.right(&format!("{t:.0} °C"), x + wide - 50., y + 11., 60., 13., BOLD, signal(t, 60., 80., DIM));
            }
            if let Some(v) = s.level {
                c.bar(x, y + 27., wide, v.clamp(0., 1.), if s.color != INK { s.color } else if i % 2 == 0 { ACCENT } else { MINT }, false)
            }
        }
    }
    fn timing(&self, c: &Canvas, m: &Model, now: Instant) {
        let running = m.timer.watch.start.is_some();
        c.text(
            &format_time(m.timer.left(now)),
            16.,
            110.,
            188.,
            46.,
            BOLD,
            if m.timer.finished { MINT } else { INK },
            true,
        );
        if m.timer.active() {
            c.bar(
                CHOICE[0],
                110.,
                4. * CHOICE[1] + CHOICE[2],
                m.timer.left(now) as f32 / m.timer.seconds.max(1) as f32,
                ACCENT,
                false,
            )
        } else {
            for (i, s) in ["−", "5 min", "15 min", "25 min", "+"].iter().enumerate() {
                let x = CHOICE[0] + i as f32 * CHOICE[1];
                let k = match i {
                    0 => Hit::Less,
                    4 => Hit::More,
                    _ => Hit::Set([0, 5, 15, 25][i]),
                };
                if self.hover == k {
                    c.lens(x, 93., CHOICE[2], 34., 13.);
                } else {
                    c.rect(x, 93., CHOICE[2], 34., 13., 0x48ffffff)
                }
                c.text(s, x, 110., CHOICE[2], 13., BOLD, INK, true);
            }
        }
        self.button(
            c,
            Hit::Start,
            508.,
            110.,
            if running { PAUSE } else { PLAY },
            true,
        );
        self.button(c, Hit::Reset, 553., 110., RESET, false);
    }
    fn pages(&self, c: &Canvas, n: usize) {
        if self.offset > 0 {
            self.button(c, Hit::Up, INNER - 27., 64., "\u{e70e}", false)
        }
        if self.offset + SHOWN < n {
            self.button(c, Hit::Down, INNER - 27., 151., "\u{e70d}", false)
        }
    }
    fn shelf(&self, c: &Canvas, m: &Model) {
        if m.files.is_empty() {
            c.icon("\u{e8b7}", INNER / 2., 96., 26., ACCENT);
            c.text(
                "Drop files here",
                10.,
                131.,
                INNER - 20.,
                15.,
                BOLD,
                INK,
                true,
            );
            return;
        }
        for (i, file) in m.files.iter().enumerate().skip(self.offset).take(SHOWN) {
            let n = i - self.offset;
            let (x, cy) = (COLUMN * (n % COLUMNS) as f32, 64. + (n / COLUMNS) as f32 * 42.);
            if self.hover == Hit::File(i) {
                c.rect(x + 12., cy - 18., COLUMN - 16., 36., 11., FAINT)
            }
            let name = std::path::Path::new(file)
                .file_name()
                .and_then(|f| f.to_str())
                .unwrap_or(file);
            c.icon("\u{e8a5}", x + 31., cy, 17., ACCENT);
            c.text(name, x + 49., cy, COLUMN - 62., 13., BOLD, INK, false);
        }
        self.pages(c, m.files.len())
    }
    fn mixer(&self, c: &Canvas, m: &Model) {
        let master = m.audio.unwrap_or_default();
        self.channel(c, (0., 0), "Master", master, &None, Hit::Mute);
        let shown = m.rows.iter().enumerate().skip(self.offset).take(SHOWN);
        for (n, (i, row)) in shown.enumerate() {
            let a = Audio {
                volume: row.level,
                muted: row.muted,
            };
            self.channel(c, (COLUMN * (n % COLUMNS) as f32, n / COLUMNS + 1), &row.name, a, row.icon, Hit::Silence(i));
        }
        if m.rows.is_empty() {
            c.text("Nothing is playing", 10., 126., INNER - 20., 13., REG, DIM, true)
        }
        self.button(c, Hit::Output, INNER - 27., 107., "\u{e713}", false);
        self.pages(c, m.rows.len());
    }
    /// One row of the mixer. Its picture is the mute button.
    fn channel(&self, c: &Canvas, (x, n): (f32, usize), name: &str, a: Audio, icon: &Option<Cover>, mute: Hit) {
        let y = mix_top(n);
        let long = if n == 0 { MASTER } else { MIX_W };
        if a.muted || self.hover == mute || icon.is_none() {
            let glyph = if a.muted { MUTE } else { SOUND };
            self.button(c, mute, x + 30., y + 16., glyph, false);
        } else {
            c.art(icon, x + 18., y + 4., 24.);
        }
        c.text(name, x + MIX_X - 2., y + 9., MIX_W - 40., 12., BOLD, INK, false);
        // Text is not measured here, but digits are all equally wide.
        let (value, wide) = if a.muted {
            ("Muted".into(), 32.)
        } else {
            let s = format!("{}%", a.volume);
            let wide = 9. + 6. * (s.len() - 1) as f32;
            (s, wide)
        };
        c.text(&value, x + MIX_X + long - wide - 8., y + 9., wide + 16., 11., REG, DIM, true);
        let level = if a.muted { 0. } else { a.volume as f32 / 100. };
        c.bar(x + MIX_X, y + 24., long, level, ACCENT, true);
    }
}
/// The master's slider ends where the last column does.
const MASTER: f32 = COLUMN * (COLUMNS - 1) as f32 + MIX_W;
/// The last place a list of so many can be scrolled to, in whole rows.
pub fn last(n: usize) -> usize {
    n.saturating_sub(SHOWN).div_ceil(COLUMNS) * COLUMNS
}
/// Which column this is in, and where in it.
fn column(x: f32) -> Option<(usize, f32)> {
    let n = (x / COLUMN).floor();
    (0. ..COLUMNS as f32).contains(&n).then_some((n as usize, x - n * COLUMN))
}
/// How far along a slider the pointer is.
pub fn along(k: Hit, page: usize, x: f32) -> f32 {
    let [from, long] = match k {
        Hit::Seek => SEEK,
        // Lists scroll by whole rows, so an app stays in its column.
        Hit::Row(i) => [COLUMN * (i % COLUMNS) as f32 + MIX_X, MIX_W],
        _ if page == MIXER => [MIX_X, MASTER],
        _ => LOUD,
    };
    ((x - 48. - from) / long).clamp(0., 1.)
}
/// Top of a row of the mixer: 0 is the master, the apps follow.
fn mix_top(n: usize) -> f32 {
    MIX_TOP + MIX_STEP * n as f32
}
/// The row at this height.
fn mix_row(y: f32) -> Option<usize> {
    let n = ((y - MIX_TOP) / MIX_STEP).floor();
    (0. ..=MIX_ROWS as f32).contains(&n).then_some(n as usize)
}
/// Up or down, drawn as on the taskbar.
fn arrow(c: &Canvas, x: f32, y: f32, down: bool, color: u32) {
    let way = if down { 5. } else { -5. };
    c.line(x, y - way, x, y + way, color, 1.3);
    for side in [-3.4, 3.4] {
        c.line(x + side, y + way * 0.35, x, y + way, color, 1.3)
    }
}
/// Between two colours.
fn blend([a, b]: [u32; 2], t: f32) -> u32 {
    let part = |s: u32| ((a >> s & 255) as f32 + ((b >> s & 255) as f32 - (a >> s & 255) as f32) * t).round() as u32;
    0xff000000 | part(16) << 16 | part(8) << 8 | part(0)
}
/// How high amber and red are in every graph, whatever it measures. The same as on the taskbar.
const MARKS: [f32; 2] = [0.58, 0.84];
/// Stretch a reading in percent so that its own marks come to those heights: then one pair of lines goes for both.
fn level(v: f32, amber: f32, red: f32) -> f32 {
    let [low, high] = MARKS;
    let v = v.clamp(0., 100.);
    if v < amber {
        v / amber * low
    } else if v < red {
        low + (v - amber) / (red - amber) * (high - low)
    } else {
        high + (v - red) / (100. - red) * (1. - high)
    }
}
/// The processor or the graphics card: load, temperature and the last minute of both.
fn card(c: &Canvas, s: &Stat, trail: &[monitor::Moment], which: usize, [x, top, wide, tall]: [f32; 4]) {
    let (right, y) = (x + wide, top + 9.);
    c.icon(s.icon, x + 7., y, 15., DIM);
    c.text(s.name, x + 18., y, 40., 13.5, BOLD, INK, false);
    c.right(&s.value, right, y, 50., 14., BOLD, s.color);
    if let Some(t) = s.heat {
        c.right(&format!("{t:.0} °C"), right - 48., y, 60., 13., BOLD, signal(t, 60., 80., DIM));
    }
    let model = if which == 0 { livepixel_platform::stats::processor() } else { livepixel_platform::gpu::model() };
    // The whole name or none: in the same line, else in one of its own where the graph can spare it.
    let long = model.map_or(0., |n| c.measure(n, 11.5, REG));
    let mut head = 22.;
    if let Some(name) = model.filter(|_| long < wide - 158.) {
        c.text(name, x + 51., y + 0.5, wide - 154., 11.5, REG, DIM, false)
    } else if let Some(name) = model.filter(|_| tall > 100. && long < wide) {
        c.text(name, x, y + 18., wide + 4., 11.5, REG, DIM, false);
        head = 38.
    }
    let area = [x, top + head, wide, tall - head];
    c.rect(x, area[1], wide, area[3], 9., 0x1effffff);
    let Some(end) = trail.last().map(|m| m.at) else { return };
    let place = |at: Instant| 1. - end.duration_since(at).as_secs_f32() / monitor::SPAN.as_secs_f32();
    let load: Vec<_> = trail.iter().filter_map(|m| m.load[which].map(|v| (place(m.at), level(v * 100., 75., 90.)))).collect();
    let heat: Vec<_> = trail
        .iter()
        .filter_map(|m| m.heat[which].map(|t| {
            let color = crate::glass::neutral(signal(t, 60., 80., INK));
            let strength = if t.round() < 60. { 0x26000000 } else { 0x80000000 };
            (place(m.at), level(t, 60., 80.), color & 0xffffff | strength)
        }))
        .collect();
    c.graph(area, &load, &heat, MARKS)
}
/// What one half of the AI page has, and one of its two limits.
const HALF: f32 = INNER / 2. - 32.;
const SPAN: f32 = (HALF - 20.) / 2.;
/// Everything Codex or Claude does. Today and the last 30 days count the same.
fn agent(c: &Canvas, i: usize, f: &Feed, x: f32) {
    let right = x + HALF;
    mark(c, i, x + 9., 57., 18., INK);
    c.text(MAKERS[i], x + 23., 57., 120., 14.5, BOLD, INK, false);
    if f.tasks.is_empty() && f.month.tokens == 0 {
        c.text("No activity", x, 112., HALF, 14., BOLD, DIM, true);
        return;
    }
    let running = match f.running() {
        0 => "No task running".to_string(),
        1 => "1 task running".into(),
        n => format!("{n} tasks running"),
    };
    c.right(&running, right, 57., 150., 12., BOLD, if f.running() > 0 { MINT } else { DIM });
    let edge = x + 178.;
    c.right("tokens", edge, 77., 90., 11., REG, DIM);
    c.right("API cost", right, 77., 80., 11., REG, DIM);
    for (y, name, sum) in [(93., "Today", &f.today), (113., "Last 30 days", &f.month)] {
        c.text(name, x, y, 90., 12.5, BOLD, DIM, false);
        c.right(&count(sum.tokens), edge, y, 96., 16., BOLD, INK);
        c.right(&sum.money(), right, y, 82., 16., BOLD, INK);
    }
    for (n, l) in f.limits.iter().enumerate() {
        let (x, y) = (x + (SPAN + 20.) * n as f32, 137.);
        let Some(l) = l else {
            c.text(if n == 0 { "5 h limit not known" } else { "Week limit not known" }, x, y + 8., SPAN + 6., 12., REG, DIM, false);
            continue;
        };
        let left = l.left();
        let color = if left.is_some_and(|v| v <= 15.) { signal(100., 1., 2., INK) } else { INK };
        c.text(&l.name(), x, y, 50., 12.5, BOLD, INK, false);
        c.right(&l.share(), x + SPAN, y, 80., 12.5, BOLD, color);
        c.bar(x + 2., y + 14., SPAN - 3., left.unwrap_or(0.) as f32 / 100., if color == INK { ACCENT } else { color }, false);
        c.text(&l.reset_time(), x, y + 29., SPAN + 6., 11.5, REG, DIM, false);
    }
}
/// The mark of Codex or Claude, as on the taskbar.
fn mark(c: &Canvas, maker: usize, x: f32, y: f32, px: f32, color: u32) {
    let picture = if maker == 0 { mixer::codex() } else { mixer::claude() };
    if picture.is_some() {
        c.art(picture, (x - px / 2.).round(), (y - px / 2.).round(), px)
    } else if maker == 1 {
        c.spark(x, y, px, color)
    } else {
        c.icon("\u{e99a}", x, y, px, color)
    }
}
fn compact(c: &Canvas, m: &Model, now: Instant) {
    if m.event.is_none() && m.countdown() {
        // At the far end, after the Codex count.
        let x = m.compact_size().0 - COUNT;
        c.line(x, 10., x, 26., 0x5522374c, 1.);
        c.icon("\u{e917}", x + 13., 18., 12., INK);
        c.text(
            &format_time(m.timer.left(now)),
            x + 21.,
            18.,
            46.,
            12.,
            BOLD,
            if m.timer.watch.start.is_some() { INK } else { DIM },
            false,
        );
        let start = if m.timer.left(now) < 3600 { 61. } else { 74. };
        c.bar(x + start, 18., COUNT - 14. - start, m.timer.left(now) as f32 / m.timer.seconds.max(1) as f32, ACCENT, false);
    }
    if m.event.is_none() {
        for (n, (maker, tokens)) in m.at_work().enumerate() {
            let x = if m.track.title.is_empty() { IDLE } else { SONG } - 2. + WORK * n as f32;
            c.rect(x, 8., 1., 20., 0.5, FAINT);
            mark(c, maker, x + 14., 18., 14., MINT);
            let tokens = match tokens {
                0 => "Active".into(),
                // Next to the name there is no room for the decimals.
                100_000_000..=999_999_999 => format!("{}M", tokens / 1_000_000),
                n => count(n),
            };
            c.text(MAKERS[maker], x + 24., 18., 46., 11.5, BOLD, INK, false);
            c.right(&tokens, x + WORK - 7., 18., 48., 11.5, BOLD, DIM);
        }
    }
    match &m.event {
        Some((Alert::Note(n), _)) => {
            c.text(&n.app, 17., 17., 507., 11., BOLD, ACCENT, false);
            c.text(&n.title, 17., 39., 507., 14., BOLD, INK, false);
            c.text(&n.body, 17., 61., 507., 12., REG, DIM, false)
        }
        Some((Alert::Meter(icon, label, v), _)) => {
            c.icon(icon, 24., 20., 16., INK);
            c.bar(45., 20., 220., *v as f32 / 100., ACCENT, false);
            c.text(label, 273., 20., 55., 12., BOLD, INK, true)
        }
        Some((Alert::Message(label), _)) => c.text(label, 8., 21., 443., 14., BOLD, INK, true),
        None if !m.track.title.is_empty() => {
            c.art(&m.cover, 7., 6., 24.);
            let elapsed = now.duration_since(m.track_time).as_secs_f32();
            let wide = if m.prefs.bars { 154. } else { 178. };
            // The artist too, where both fit.
            let both = format!("{}  ·  {}", m.track.title, m.track.artist);
            let fits = !m.track.artist.is_empty() && c.measure(&both, 12., BOLD) < wide - 6.;
            c.marquee(if fits { &both } else { &m.track.title }, 36., 18., wide, elapsed, 12.);
            let few = crate::wave::few(&m.levels);
            for i in 0..if m.prefs.bars && !crate::glass::live() { 5 } else { 0 } {
                let height = 2.6 + 18.4 * few[i];
                c.rect_raw(FEW + i as f32 * 4., 18. - height / 2., 2.5, height, 1.25, blend(m.tones(ACCENT), i as f32 / 4.))
            }
        }
        _ => {
            c.text(&time(), 8., 18., 54., 14., BOLD, INK, true);
            c.text(&day(), 71., 18., 90., 12.5, BOLD, DIM, true);
            for x in [66., 166., 244.] {
                c.line(x, 11., x, 25., 0x5522374c, 1.);
                c.line(x + 1., 11., x + 1., 25., 0xc8ffffff, 1.);
            }
            for (x, right, icon, value) in [(183., 233., "cpu", format!("{}%", m.stats.cpu)), (261., 325., "server", m.stats.memory(m.percent))] {
                c.icon(icon, x, 18., 14., DIM);
                c.right(&value, right, 18., 60., 12.5, BOLD, INK);
            }
        }
    }
}
// Unit normal and centre along the U. The inverse projection shares the same arc lengths.
const ARC: f32 = 48. * std::f32::consts::FRAC_PI_2;
const LEG: f32 = 152.;
pub const TOTAL: f32 = 2. * (LEG + ARC) + WIDTH - 144.;
fn band(t: f32) -> (f32, f32, f32, f32) {
    let mirror = t > 0.5;
    let d = if mirror { 1. - t } else { t } * TOTAL;
    let (x, y, a, b) = if d < LEG {
        (24., 4. + d, 1., 0.)
    } else if d < LEG + ARC {
        let angle = (d - LEG) / 48.;
        let (s, c) = angle.sin_cos();
        (72. - 48. * c, 156. + 48. * s, c, -s)
    } else {
        (72. + d - LEG - ARC, 204., 0., -1.)
    };
    if mirror {
        (WIDTH - x, y, -a, b)
    } else {
        (x, y, a, b)
    }
}
fn band_index(x: f32, y: f32, n: usize) -> Option<usize> {
    let mirror = x > WIDTH / 2.;
    let x = if mirror { WIDTH - x } else { x };
    let d = if y < 156. {
        if x >= 48. {
            return None;
        }
        (y - 4.).max(0.)
    } else if x < 72. {
        if (72. - x).hypot(y - 156.) < 24. {
            return None;
        }
        LEG + (y - 156.).atan2(72. - x) * 48.
    } else {
        if y < 180. {
            return None;
        }
        LEG + ARC + x - 72.
    };
    let distance = if mirror { TOTAL - d } else { d };
    Some(((distance / TOTAL * n as f32) as usize).min(n - 1))
}
type Side = Vec<(f32, f32)>;
/// The two long sides of a whole section, from the pill's outline to the lip of the middle.
fn section(i: usize, n: usize) -> (Side, Side) {
    let (from, to) = span(i, n);
    stretch(from, to, ((to - from) * TOTAL / 3.).ceil().max(28.) as usize)
}
/// Where a section begins and ends on the band.
pub fn span(i: usize, n: usize) -> (f32, f32) {
    // A little air next to the dividers. The two ends go on up to the top edge.
    let (gap, end) = (1.5 / TOTAL, 2. / TOTAL);
    let from = if i == 0 { -end } else { i as f32 / n as f32 + gap };
    let to = if i + 1 == n { 1. + end } else { (i + 1) as f32 / n as f32 - gap };
    (from, to)
}
/// The two long sides of any stretch of the band.
pub fn stretch(from: f32, to: f32, steps: usize) -> (Side, Side) {
    (0..=steps)
        .map(|k| {
            let (x, y, a, b) = band(from + (to - from) * k as f32 / steps as f32);
            let at = |reach: f32| (x + a * reach, y + b * reach);
            // The outline is nearer at the top corners and further out at the bottom ones.
            let (mut inside, mut outside) = (21., -48.);
            for _ in 0..12 {
                let middle = (inside + outside) / 2.;
                let p = at(middle);
                if crate::glass::contains(p.0 - 1.5, p.1 - 1.5, WIDTH - 3., HEIGHT - 3.) {
                    inside = middle
                } else {
                    outside = middle
                }
            }
            (at(inside), at(21.))
        })
        .unzip()
}
fn hit(x: f32, y: f32, page: usize, off: usize, m: &Model) -> Hit {
    if let Some(i) = band_index(x, y, m.ring.slots.len()) {
        return Hit::Slot(i);
    }
    let x = x - 48.;
    if y < 41. {
        return if (9.0..9. + TAB * TABS.len() as f32).contains(&x) {
            Hit::Tab(((x - 9.) / TAB) as usize)
        } else {
            Hit::None
        };
    }
    match page {
        0 if !m.track.title.is_empty() => {
            if (108.0..132.).contains(&y) && (SEEK[0] - 8. ..SEEK[0] + SEEK[1] + 8.).contains(&x) && m.track.seek {
                return Hit::Seek;
            }
            if y > 132. {
                return match x as i32 {
                    148..=190 => Hit::Back,
                    191..=233 => Hit::Toggle,
                    234..=276 => Hit::Forward,
                    307..=343 => Hit::Mute,
                    344..=518 => Hit::Volume,
                    _ => Hit::None,
                };
            }
        }
        MIXER | SHELF => {
            let n = if page == MIXER {
                m.rows.len()
            } else {
                m.files.len()
            };
            if x > INNER - 45. {
                return if y < 85. && off > 0 {
                    Hit::Up
                } else if y > 130. && off + SHOWN < n {
                    Hit::Down
                } else if page == MIXER && (85.0..=130.).contains(&y) {
                    Hit::Output
                } else {
                    Hit::None
                };
            }
            let Some((col, inside)) = column(x) else { return Hit::None };
            if page == SHELF {
                let i = off + ((y - 43.) / 42.).max(0.) as usize * COLUMNS + col;
                if i < n && i < off + SHOWN {
                    return Hit::File(i);
                }
            } else if let Some(row) = mix_row(y) {
                let x = if row == 0 { x } else { inside };
                let picture = x < 48.;
                if !picture && y < mix_top(row) + 15. {
                    return Hit::None;
                }
                if row == 0 {
                    return if picture { Hit::Mute } else { Hit::Volume };
                }
                let i = off + (row - 1) * COLUMNS + col;
                if i < n {
                    return if picture { Hit::Silence(i) } else { Hit::Row(i) };
                }
            }
        }
        TIMER => {
            if (87.0..134.).contains(&y) {
                if (486.0..531.).contains(&x) {
                    return Hit::Start;
                }
                if (531.0..576.).contains(&x) {
                    return Hit::Reset;
                }
            }
            if !m.timer.active()
                && (90.0..130.).contains(&y)
                && (CHOICE[0]..CHOICE[0] + 5. * CHOICE[1]).contains(&x)
            {
                return [
                    Hit::Less,
                    Hit::Set(5),
                    Hit::Set(15),
                    Hit::Set(25),
                    Hit::More,
                ][((x - CHOICE[0]) / CHOICE[1]) as usize];
            }
        }
        _ => {}
    }
    Hit::None
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memory_modes() {
        let mut usage = Usage::default();
        usage.used_bytes = 20 * 1_073_741_824;
        usage.ram = 62;
        assert_eq!(usage.memory(false), "20.0 GB");
        assert_eq!(usage.memory(true), "62%");
    }
    #[test]
    fn spring_settles() {
        let (mut w, mut v) = (150., 0.);
        for _ in 0..50 {
            spring(&mut w, &mut v, WIDTH, 0.016);
            assert!(w < WIDTH * 1.04)
        }
        assert_eq!(w, WIDTH);
    }
    #[test]
    fn band_segments_do_not_overlap() {
        for n in 1..=20 {
            for i in 0..n {
                let (x, y, a, b) = band((i as f32 + 0.5) / n as f32);
                for r in [-15., 0., 15.] {
                    assert_eq!(band_index(x + r * a, y + r * b, n), Some(i));
                }
            }
            assert_eq!(band_index(WIDTH / 2., 110., n), None);
        }
    }
    #[test]
    fn highlight_fills_its_section() {
        for n in 1..=20 {
            let (mut left, mut top) = (WIDTH, HEIGHT);
            for i in 0..n {
                let (outer, inner) = section(i, n);
                assert_eq!(outer.len(), inner.len());
                for (one, other) in outer.iter().zip(&inner) {
                    // Pulled in a little from both sides.
                    for k in [0.02, 0.98] {
                        let x = one.0 + (other.0 - one.0) * k;
                        let y = one.1 + (other.1 - one.1) * k;
                        assert!(crate::glass::contains(x, y, WIDTH, HEIGHT));
                        assert_eq!(band_index(x, y, n), Some(i), "{i} of {n} at {x}, {y}");
                    }
                    left = left.min(one.0);
                    top = top.min(one.1);
                }
            }
            assert!(left < 2. && top < 2.5);
        }
    }
    #[test]
    fn mixer_rows_match_their_hits() {
        for n in 0..=MIX_ROWS {
            assert_eq!(mix_row(mix_top(n) + 0.5), Some(n));
            assert_eq!(mix_row(mix_top(n) + MIX_STEP - 0.5), Some(n));
        }
        assert_eq!(mix_row(MIX_TOP - 1.), None);
        assert_eq!(mix_row(mix_top(MIX_ROWS + 1) + 0.5), None);
        assert!(mix_top(MIX_ROWS + 1) <= 180.);
    }
    #[test]
    fn the_marks_of_load_and_heat_meet() {
        let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-5, "{a} {b}");
        for (amber, red) in [(75., 90.), (60., 80.)] {
            near(level(amber, amber, red), MARKS[0]);
            near(level(red, amber, red), MARKS[1]);
            near(level(0., amber, red), 0.);
            near(level(130., amber, red), 1.);
        }
    }
    #[test]
    fn sliders_answer_where_they_are_drawn() {
        let mut m = Model::new();
        m.rows = (0..14).map(|i| mixer::Row::sample("App", i)).collect();
        m.track = Track { title: "a".into(), seek: true, ..Default::default() };
        assert_eq!([0, 6, 7, 8, 9].map(last), [0, 0, 2, 2, 4]);
        // Below the second row of apps, in the last column, after scrolling by one row.
        let x = 48. + COLUMN + MIX_X + MIX_W / 2.;
        let k = hit(x, mix_top(2) + 24., MIXER, 2, &m);
        assert_eq!(k, Hit::Row(5));
        assert!((along(k, MIXER, x) - 0.5).abs() < 1e-3);
        assert_eq!(hit(48. + COLUMN + 30., mix_top(1) + 16., MIXER, 0, &m), Hit::Silence(1));
        for (page, y, k, [from, long]) in [(MIXER, mix_top(0) + 24., Hit::Volume, [MIX_X, MASTER]), (MUSIC, 152., Hit::Volume, LOUD), (MUSIC, 119., Hit::Seek, SEEK)] {
            for part in [0.02, 0.6, 1.] {
                let x = 48. + from + long * part;
                assert_eq!(hit(x, y, page, 0, &m), k);
                assert!((along(k, page, x) - part).abs() < 1e-3);
            }
        }
        assert!(48. + COLUMN + MIX_X + MIX_W < WIDTH - 48. - 45.);
        for i in 0..TABS.len() {
            assert_eq!(hit(48. + 9. + TAB * (i as f32 + 0.5), 22., MUSIC, 0, &m), Hit::Tab(i));
        }
    }
}
#[test]
#[ignore = "Renders test fixtures with the Windows graphics stack"]
fn render_fixtures() {
    unsafe {
        use windows::Win32::{Graphics::GdiPlus::*, System::Ole::*};
        OleInitialize(None).unwrap();
        let mut token = 0;
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        assert_eq!(
            GdiplusStartup(&mut token, &input, std::ptr::null_mut()).0,
            0
        );
        {
            let paint = Painter::new();
            crate::fill::fixture(&paint);
            crate::candidates::fixture(&paint);
            let mut m = Model::new();
            let now = Instant::now();
            let sum = |tokens, cost| crate::usage::Sum { tokens, cost, more: false };
            let limit = |used, minutes, after: u64, about| Some(crate::usage::Limit { used: Some(used), minutes, reset: activity::epoch() + after, about, guess: about, seen: activity::epoch() });
            let task = |status: &str, turn_tokens| activity::Task { status: status.into(), turn_tokens, tokens: turn_tokens, updated: activity::epoch(), ..Default::default() };
            m.feeds = [
                Feed { tasks: vec![task("Running", 47_200), task("Done", 9_000)], limits: [limit(22., 300, 4400, false), limit(17., 10080, 345_600, false)], today: sum(72_341_105, 21.4), month: sum(393_200_000, 118.62) },
                Feed { tasks: vec![task("Running", 12_400_000), task("Running", 900_000)], limits: [limit(88., 300, 9000, true), limit(14., 10080, 500_000, true)], today: sum(115_300_000, 133.83), month: sum(1_221_400_000, 1187.66) },
            ];
            crate::editor::fixture(&paint);
            let mut v = View::new(
                HWND::default(),
                shell::Screen {
                    center: 0,
                    top: 0,
                    scale: 1.,
                },
            );
            m.levels = [
                0.08, 0.36, 0.65, 0.79, 0.45, 0.7, 1., 0.52, 0.26, 0.54, 0.83, 0.61, 0.32,
            ];
            m.track = Track {
                title: "Blue hour in the city".into(),
                artist: "Example artist".into(),
                playing: true,
                position: 74.,
                duration: 207.,
                seek: true,
                ..Default::default()
            };
            m.audio = Some(Audio {
                volume: 62,
                muted: false,
            });
            m.rows = mixer::rows().unwrap_or_default();
            for (i, name) in ["Spotify", "Google Chrome", "Discord", "A program with quite a long name indeed", "Game"].iter().enumerate() {
                m.rows.push(mixer::Row::sample(name, 100 - 17 * i as u8))
            }
            m.files = (1..=11).map(|i| format!("C:\\Example\\Screenshot 2026-12-30 number {i}.png")).collect();
            m.stats.sample();
            m.more = monitor::Reading {
                gpu: Some(0.37),
                vram: Some((6_550_000_000, 12_880_000_000)),
                down: 4_620_000.,
                up: 318_000.,
                disk: Some((512_000_000_000, 1_000_000_000_000)),
                busy: Some(0.12),
                cpu: Some(0.34),
                turn: 1,
                cpu_heat: Some(84.),
                gpu_heat: Some(66.),
            };
            let begin = Instant::now();
            m.monitor.pretend((0..=300u32).map(|i| {
                let t = i as f32;
                monitor::Moment {
                    at: begin + Duration::from_millis(200) * i,
                    load: [Some((0.3 + 0.2 * (t * 0.35).sin().abs() + if (90..150).contains(&i) { 0.42 } else { 0. }).min(1.)), Some(0.2 + 0.25 * (t * 0.1).sin().abs())],
                    heat: [Some(66. + 19. * (t * 0.012).sin()), Some(52. + 14. * t / 300.)],
                }
            }).collect());
            m.timer.preset(15);
            for (theme, dark) in [("light", false), ("dark", true)] {
                crate::glass::preview(dark, true);
                for page in 0..TABS.len() {
                    v.page = page;
                    v.hover = [Hit::Slot(5), Hit::Tab(0), Hit::Slot(0), Hit::Set(15), Hit::Slot(3), Hit::None][page];
                    let c = paint.surface(WIDTH, HEIGHT, 1.5).unwrap();
                    c.pill(WIDTH, HEIGHT);
                    v.panel(&c, &m, now);
                    c.save(&format!("page{page}-{theme}.bmp"))
                }
                m.prefs.stats = livepixel::STATS.map(str::to_string).into();
                v.page = SYSTEM;
                let c = paint.surface(WIDTH, HEIGHT, 1.5).unwrap();
                c.pill(WIDTH, HEIGHT);
                v.panel(&c, &m, now);
                c.save(&format!("stats-{theme}.bmp"));
                m.prefs.stats = livepixel::Prefs::default().stats;
                let c = paint.surface(320., 320., 1.5).unwrap();
                crate::wheel::fixture(&c);
                c.save(&format!("wheel-{theme}.bmp"));
            }
            crate::glass::preview(false, true);
            m.timer.toggle(now);
            let draw = |m: &Model, name: &str| {
                let (cw, ch) = m.compact_size();
                let c = paint.surface(cw, ch, 1.5).unwrap();
                c.pill(cw, ch);
                compact(&c, m, now);
                c.save(name)
            };
            draw(&m, "ai.bmp");
            m.feeds = Default::default();
            draw(&m, "small0.bmp");
            m.track = Track::default();
            draw(&m, "small1.bmp");
        }
        GdiplusShutdown(token);
        OleUninitialize();
    }
}
/// What painting costs: see `cost_of_logs`.
#[test]
#[ignore = "Times the painting"]
fn cost_of_painting() {
    let super_time = time;
    unsafe {
        use crate::cost::time;
        use windows::Win32::{Graphics::GdiPlus::*, System::Ole::*};
        OleInitialize(None).unwrap();
        let mut token = 0;
        let input = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        assert_eq!(GdiplusStartup(&mut token, &input, std::ptr::null_mut()).0, 0);
        {
            let paint = Painter::new();
            let mut m = Model::new();
            m.stats.sample();
            let begin = Instant::now();
            m.monitor.pretend((0..=300u32).map(|i| monitor::Moment { at: begin + Duration::from_millis(200) * i, load: [Some(0.3 + 0.2 * (i as f32 * 0.35).sin()), Some(0.2)], heat: [Some(66.), Some(52. + 14. * i as f32 / 300.)] }).collect());
            crate::glass::preview(false, true);
            let screen = shell::Screen { center: 0, top: 0, scale: 1.5 };
            let mut v = View::new(HWND::default(), screen);
            {
                let c = paint.surface(IDLE, 36., 1.5).unwrap();
                time("one text", 200, || c.text("37%", 20., 18., 60., 12.5, BOLD, INK, true));
                time("one text to the right", 200, || c.right("37%", 80., 18., 60., 12.5, BOLD, INK));
                time("one icon", 200, || c.icon("cpu", 120., 18., 14., DIM));
                time("one line", 200, || c.line(166., 11., 166., 25., 0x5522374c, 1.));
                time("one bar", 200, || c.bar(200., 18., 60., 0.4, ACCENT, false));
                time("one lens", 200, || c.lens(200., 3., 60., 30., 13.));
                time("one mark", 200, || mark(&c, 0, 150., 18., 14., MINT));
                time("the time", 200, || drop(super_time()));
                time("the day", 200, || drop(day()));
                time("inset", 50, || c.inset());
                time("the slice under the pointer", 50, || drop(section(3, 8)));
            }
            for title in ["", "Blue hour in the city"] {
                m.track = Track { title: title.into(), artist: "Example".into(), playing: true, duration: 200., ..Default::default() };
                let name = if title.is_empty() { "clock" } else { "song" };
                let (w, h) = m.compact_size();
                time(&format!("small, {name}: an empty surface"), 50, || drop(paint.surface(w, h, 1.5)));
                time(&format!("small, {name}: painted"), 50, || compact(&paint.surface(w, h, 1.5).unwrap(), &m, Instant::now()));
                for glow in [0., 0.78] {
                    time(&format!("small, {name}: painted, glow {glow}"), 50, || {
                        let c = paint.surface(w, h, 1.5).unwrap();
                        compact(&c, &m, Instant::now());
                        drop(piece(c.lit(glow), [0., 0., w + 1., h + 1.], 1.5))
                    });
                }
            }
            time("open: an empty surface", 50, || drop(paint.surface(WIDTH, HEIGHT, 1.5)));
            time("open: its picture without a glow", 50, || drop(paint.surface(WIDTH, HEIGHT, 1.5).unwrap().lit(0.)));
            for glow in [0., 0.78] {
                time(&format!("open: the frame, glow {glow}"), 30, || {
                    let c = paint.surface(WIDTH, HEIGHT, 1.5).unwrap();
                    v.frame(&c, &m, false);
                    drop(c.lit(glow))
                });
            }
            for (page, tab) in TABS.iter().enumerate() {
                v.page = page;
                time(&format!("open: {}", tab.1), 30, || {
                    let c = paint.surface(WIDTH, HEIGHT, 1.5).unwrap();
                    c.shift(MIDDLE[0], 0.);
                    v.middle(&c, &m, Instant::now());
                    drop(piece(c.lit(0.), MIDDLE, 1.5))
                });
            }
            time("a look at the news", 200, || m.poll(Instant::now(), false));
            time("the mixer's list", 5, || drop(mixer::rows()));
        }
        GdiplusShutdown(token);
        OleUninitialize();
    }
}
/// An island as in `main`, but outside the screen. What goes on in this computer stays out of it, but for the readings.
#[cfg(test)]
const FAR: i32 = -20_000;
#[cfg(test)]
pub fn outside(act: impl FnOnce(&Painter, &mut View, &mut Model)) {
    unsafe {
        use windows::Win32::{Graphics::GdiPlus::*, System::Ole::*};
        std::env::set_var("LIVEPIXEL_TEST", "1");
        assert!(shell::register());
        OleInitialize(None).unwrap();
        let mut token = 0;
        let input = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        assert_eq!(GdiplusStartup(&mut token, &input, std::ptr::null_mut()).0, 0);
        assert!(crate::backing::start(), "live glass");
        {
            let paint = Painter::new();
            let mut v = View::new(shell::window(FAR, FAR).unwrap(), shell::Screen { center: FAR, top: FAR, scale: 1.5 });
            let mut m = Model::new();
            m.prefs = livepixel::Prefs { close_delay: 0, ..Default::default() };
            crate::glass::apply(&m.prefs);
            let (_media, none) = std::sync::mpsc::channel();
            m.sys.updates = none;
            let (_one, none) = std::sync::mpsc::channel();
            let (_other, nothing) = std::sync::mpsc::channel();
            m.activity = [none, nothing];
            println!();
            act(&paint, &mut v, &mut m);
            v.hide();
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(v.hwnd);
        }
        crate::backing::finish();
        GdiplusShutdown(token);
        OleUninitialize();
    }
}
/// Lets the windows do their work for that long.
#[cfg(test)]
pub fn pump(ms: u64, each: &mut dyn FnMut()) {
    use windows::Win32::UI::WindowsAndMessaging::*;
    let (until, mut msg) = (Instant::now() + Duration::from_millis(ms), MSG::default());
    while Instant::now() < until {
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
        }
        each();
        std::thread::sleep(Duration::from_millis(3));
    }
}
/// What each thing costs that happens again and again while nothing changes.
#[test]
#[ignore = "measures, for someone to read"]
fn cost_of_a_step() {
    outside(|paint, v, m| unsafe {
        use crate::cost::time;
        let away = POINT { x: FAR - 5000, y: FAR };
        for _ in 0..40 {
            m.poll(Instant::now(), false);
            v.update(Instant::now(), away, m, paint);
            v.shown = true;
            std::thread::sleep(Duration::from_millis(20))
        }
        let n = 200;
        time("where the pointer is", n, || { shell::cursor(); });
        time("whether a game wants the pointer", n, || { crate::shortcuts::excluded("pointer"); });
        time("whether the screen is frozen", n, || { livepixel::companion::frozen(); });
        time("which window is in front", n, || { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow(); });
        let mut chinese = crate::pinyin::Chinese::default();
        time("Chinese input", n, || { chinese.tick(&m.prefs, paint); });
        let mut keys = crate::shortcuts::Bindings::sample(vec![]);
        time("shortcuts", n, || { keys.update(); keys.watch(None) });
        time("which screen", n, || { v.monitor(); });
        time("poll", n, || m.poll(Instant::now(), false));
        time("  the time as a text", n, || drop(crate::system::time()));
        time("  bars of the music", n, || { m.wave.get(""); });
        time("  the battery", n, || { power(); });
        time("  processor and memory", n, || { m.stats.sample(); });
        time("  all readings", 20, || { m.monitor.look(&m.prefs.stats); });
        time("  the list of readings", n, || m.monitor.list(&m.prefs.stats));
        m.stats = Default::default();
        time("update, nothing new", n, || { v.update(Instant::now(), away, m, paint); });
        time("  how light it is behind", 40, || { crate::behind::around(RECT { left: 1000, top: 0, right: 1400, bottom: 60 }, None); });
        time("  where the glass is", n, || { v.back.follow(Instant::now(), 1.5); });
        time("  what follows without painting", n, || { v.keep_going(Instant::now(), 0.02, m); });
        for (name, glow) in [("update, something new", 0.), ("  the same with a glow", 0.78)] {
            (v.glow, v.looked) = (glow, Some(Instant::now()));
            time(name, 40, || { m.revision += 1; v.update(Instant::now(), away, m, paint); });
            let c = paint.surface(v.w, v.h, 1.5).unwrap();
            time("    a page to paint on", 40, || drop(paint.surface(v.w, v.h, 1.5)));
            time("    what is on it", 40, || compact(&c, m, Instant::now()));
            time("    its pixels", 40, || { c.lit(glow); });
            let paper = Paper { frame: None, ..piece(c.lit(glow), [0., 0., v.w + 1., v.h + 1.], 1.5) };
            time("    putting it on the screen", 40, || v.stage.as_ref().unwrap().paint(&paper).unwrap());
        }
        time("above everything", n, || v.raise());
    });
}
/// What the island costs while it is there.
#[test]
#[ignore = "Runs the island for half a minute"]
fn cost_of_showing() {
    outside(|paint, v, m| unsafe {
            use crate::cost::cycles;
            use windows::Win32::UI::WindowsAndMessaging::*;
            let (out, inside) = (POINT { x: FAR - 5000, y: FAR }, POINT { x: FAR, y: FAR + 45 });
            let mut run = |name: &str, ms: u64, page: Option<usize>, song: &str, at: &dyn Fn(f32) -> POINT| {
                m.track = Track { title: song.into(), artist: if song.is_empty() { "" } else { "Example artist" }.into(), playing: !song.is_empty(), position: 74., duration: 207., seek: true, ..Default::default() };
                m.revision += 1;
                for (count, secs) in [(false, 0.8), (true, 2.4)] {
                    let (start, before) = (Instant::now(), cycles());
                    let (mut worst, mut ticks) = (0f32, 0);
                    while start.elapsed().as_secs_f32() < secs {
                        let mut msg = MSG::default();
                        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                            DispatchMessageW(&msg);
                        }
                        let now = Instant::now();
                        let t = start.elapsed().as_secs_f32();
                        m.poll(now, false);
                        if !song.is_empty() {
                            m.levels = std::array::from_fn(|i| 0.5 + 0.5 * (t * 7. + i as f32).sin())
                        }
                        v.update(now, at(t), m, paint);
                        if let Some(p) = page {
                            v.page = p
                        }
                        if !v.shown {
                            let _ = ShowWindow(v.hwnd, SW_SHOWNOACTIVATE);
                            v.raise();
                            v.shown = true;
                        }
                        worst = worst.max(now.elapsed().as_secs_f32() * 1000.);
                        ticks += 1;
                        std::thread::sleep(Duration::from_millis(ms));
                    }
                    let after = cycles();
                    if count {
                        let each = |i: usize| (after[i] - before[i]) as f64 / 1e6 / start.elapsed().as_secs_f64();
                        println!("{name:<44}{:>8.1} M cycles a second{:>8.1} in all, slowest of {ticks} steps {worst:.1} ms", each(0), each(1));
                    }
                }
            };
            let long = "A rather long title that does not fit into its place at all, remastered";
            run("small, clock", 80, None, "", &|_| out);
            run("small, short title", 30, None, "Blue hour", &|_| out);
            run("small, long title", 30, None, long, &|_| out);
            run("open, music, short title", 20, Some(MUSIC), "Blue hour", &|_| inside);
            run("open, music, long title", 20, Some(MUSIC), long, &|_| inside);
            run("open, timer", 20, Some(TIMER), "", &|_| inside);
            run("open, system", 20, Some(SYSTEM), "", &|_| inside);
            run("open, AI", 20, Some(AI), "", &|_| inside);
            // From one quick action to the next, ten a second.
            let seats: Vec<_> = (0..8).map(|i| band((i as f32 + 0.5) / 8.)).map(|(x, y, _, _)| POINT { x: FAR + ((x - WIDTH / 2.) * 1.5) as i32, y: FAR + (y * 1.5) as i32 }).collect();
            run("open, system, along the quick actions", 15, Some(SYSTEM), "", &|t| seats[(t * 10.) as usize % 8]);
            run("opening and closing every half second", 15, None, "Blue hour", &|t| if (t * 2.) as usize % 2 == 0 { inside } else { out });
    });
}
/// The island sets out with the glow it has, and what it needs on the way comes a moment later.
#[test]
#[ignore = "Opens an island a few times"]
fn the_glow_catches_up() {
    use crate::behind::need;
    outside(|paint, _, m| unsafe {
        let screen = shell::screens()[0];
        let mut v = View::new(shell::window(screen.center, screen.top).unwrap(), screen);
        let (away, inside) = (POINT { x: screen.center, y: screen.top + 1200 }, POINT { x: screen.center, y: screen.top + 20 });
        for motion in [true, false] {
            m.prefs.motion = motion;
            for wrong in [0., 0.78] {
                pump(700, &mut || { v.update(Instant::now(), away, m, paint); v.shown = true });
                assert!(!v.opened);
                let small = v.room(v.goal.unwrap().2);
                let want = need(around(small, Some(v.room((WIDTH, HEIGHT)))).unwrap(), crate::glass::dark());
                v.glow = wrong;
                let (t, mut right) = (Instant::now(), None);
                pump(400, &mut || {
                    v.update(Instant::now(), inside, m, paint);
                    if v.opened && !differs(v.glow, want) {
                        right.get_or_insert(t.elapsed());
                    }
                });
                println!("needs {want:.2}, had {wrong:.2}, right after {right:.0?}");
                assert!(right.is_some_and(|t| t < Duration::from_millis(150)), "the glow stays {}", v.glow);
            }
        }
        v.hide();
        let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(v.hwnd);
    });
}
/// The radial menu from the press until it is on its way, and from one action to the next.
#[test]
#[ignore = "Opens the radial menu a few times"]
fn cost_of_the_menu() {
    outside(|paint, v, m| unsafe {
        use crate::cost::{cycles, time};
        let bindings = crate::shortcuts::Bindings::sample(crate::wheel::sample());
        let mut wheel = crate::wheel::Wheel::new(shell::window(0, 0).unwrap());
        let (middle, prefs) = (POINT { x: 900, y: 700 }, livepixel::Prefs::default());
        // By the time it gets ready, the island has been there for a while.
        for (i, p) in [FAR - 5000, FAR].into_iter().enumerate() {
            v.opened = i == 1;
            pump(400, &mut || { v.update(Instant::now(), POINT { x: p, y: FAR + 10 }, m, paint); v.shown = true });
        }
        let small = livepixel::Prefs { wheel_scale: 80, ..livepixel::Prefs::default() };
        for (what, prefs) in [("getting ready", &prefs), ("  a second time", &prefs), ("  for another scale", &small), ("  and back", &prefs), ("  and there again", &small), ("  and back", &prefs)] {
            let t = Instant::now();
            wheel.ready_at(middle, prefs, paint, &bindings);
            println!("{what}: {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
            pump(300, &mut || {});
        }
        for i in 0..8 {
            let (t, before) = (Instant::now(), cycles());
            wheel.start_at(middle, &prefs, paint, &bindings);
            let (took, after) = (t.elapsed().as_secs_f64() * 1e3, cycles());
            print!("press {i}: on its way after {took:5.1} ms, {:5.1} M cycles, {:5.1} in all | along the ring", (after[0] - before[0]) as f64 / 1e6, (after[1] - before[1]) as f64 / 1e6);
            pump(700, &mut || {});
            for k in 1..5 {
                let a = k as f32 * std::f32::consts::FRAC_PI_4 - std::f32::consts::FRAC_PI_2;
                let t = Instant::now();
                wheel.update(POINT { x: middle.x + (a.cos() * 150.) as i32, y: middle.y + (a.sin() * 150.) as i32 }, paint, &bindings);
                print!(" {:4.1}", t.elapsed().as_secs_f64() * 1e3);
                pump(60, &mut || {});
            }
            let t = Instant::now();
            wheel.close(&bindings, false);
            println!(" ms, closed in {:3.1} ms", t.elapsed().as_secs_f64() * 1e3);
            pump(400, &mut || { wheel.leaving(paint); });
            std::thread::sleep(Duration::from_secs(std::env::var("PAUSE").ok().and_then(|v| v.parse().ok()).unwrap_or(0)));
        }
        time("the settings", 20, || drop(livepixel::Prefs::load()));
        time("the screen behind", 10, || drop(crate::behind::Behind::look(RECT { left: 660, top: 460, right: 1140, bottom: 940 })));
        time("a page as large as the menu", 20, || drop(paint.surface(320., 320., 1.5)));
        time("  with the light on it", 20, || { let c = paint.surface(320., 320., 1.5).unwrap(); c.pill(320., 320.); drop(c.pixels()) });
        time("  its pixels", 20, || drop(paint.surface(320., 320., 1.5).unwrap().pixels()));
        time("  the wedge", 20, || { let c = paint.surface(320., 320., 1.5).unwrap(); c.wedge(0, 8); drop(c.pixels()) });
        time("  putting it on a layer", 20, || { let gfx = crate::backing::gfx().unwrap(); let c = paint.surface(320., 320., 1.5).unwrap(); let px = c.pixels(); drop(crate::backing::picture(&gfx, &px)) });
        let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(wheel.hwnd);
    });
}
/// 64 × 64, more teal than orange.
#[cfg(test)]
fn two_coloured_bmp() -> Vec<u8> {
    let mut v = b"BM".to_vec();
    for n in [54 + 64 * 64 * 4, 0, 54, 40, 64, 64, 1 | 32 << 16, 0, 0, 0, 0, 0, 0u32] {
        v.extend(n.to_le_bytes())
    }
    for i in 0..64 * 64 {
        v.extend(if i % 64 < 40 { [0xb0u8, 0xb0, 0x20, 0xff] } else { [0x20, 0x80, 0xf0, 0xff] })
    }
    v
}
/// Plays the radial menu and the opening of the island on a plain window of its own and takes pictures on the way.
#[test]
#[ignore = "Shows windows for a few seconds"]
fn live_motion() {
    unsafe {
        use windows::Win32::{Graphics::GdiPlus::*, System::Ole::*, UI::WindowsAndMessaging::*};
        std::env::set_var("LIVEPIXEL_TEST", "1");
        assert!(shell::register());
        OleInitialize(None).unwrap();
        let mut token = 0;
        let input = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        assert_eq!(GdiplusStartup(&mut token, &input, std::ptr::null_mut()).0, 0);
        assert!(crate::backing::start(), "live glass");
        {
            let paint = Painter::new();
            let screen = shell::screens()[0];
            let k = screen.scale;
            let (w, h) = ((1240. * k) as i32, (440. * k) as i32);
            let at = POINT { x: screen.center - w / 2, y: screen.top + (260. * k) as i32 };
            let area = RECT { left: at.x, top: at.y, right: at.x + w, bottom: at.y + h };
            let pump = |until: Instant, each: &mut dyn FnMut()| {
                let mut msg = MSG::default();
                while Instant::now() < until {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&msg);
                    }
                    each();
                    std::thread::sleep(Duration::from_millis(3));
                }
            };
            let ground = shell::window(at.x, at.y).unwrap();
            let bindings = crate::shortcuts::Bindings::sample(crate::wheel::sample());
            let mut m = Model::new();
            m.prefs = livepixel::Prefs { opacity: 10, ..Default::default() };
            crate::glass::apply(&m.prefs);
            m.track = Track { title: "Blue hour in the city".into(), artist: "Example artist".into(), playing: true, position: 74., duration: 207., ..Default::default() };
            m.levels = [0.08, 0.36, 0.65, 0.79, 0.45, 0.7, 1., 0.52, 0.26, 0.54, 0.83, 0.61, 0.32];
            Cover::update(&mut m.cover, &Some(std::sync::Arc::new(two_coloured_bmp())));
            let [a, b] = m.cover.as_ref().unwrap().tones.unwrap().map(|c| c.hsl().0);
            assert!((165. ..195.).contains(&a) && (15. ..45.).contains(&b), "{a} {b}");
            for (name, color) in [("white", 0xffffffffu32), ("dark", 0xff2a3a4a)] {
                let c = paint.surface(w as f32, h as f32, 1.).unwrap();
                c.wash(color);
                assert!(c.present(ground, at));
                let _ = ShowWindow(ground, SW_SHOWNOACTIVATE);
                shell::top(ground);
                pump(Instant::now() + Duration::from_millis(120), &mut || {});
                let mut wheel = crate::wheel::Wheel::new(shell::window(0, 0).unwrap());
                let middle = POINT { x: at.x + w / 2, y: at.y + h / 2 };
                let t = Instant::now();
                wheel.start_at(middle, &m.prefs, &paint, &bindings);
                println!("{name}: radial menu set off in {:.1} ms", t.elapsed().as_secs_f32() * 1000.);
                for ms in [70u64, 140, 220, 330, 1000] {
                    pump(t + Duration::from_millis(ms), &mut || wheel.update(middle, &paint, &bindings));
                    crate::behind::shoot(area, &format!("live-wheel-{name}-{ms:04}.bmp"));
                }
                wheel.update(POINT { x: middle.x + (110. * k) as i32, y: middle.y }, &paint, &bindings);
                pump(t + Duration::from_millis(1500), &mut || {});
                crate::behind::shoot(area, &format!("live-wheel-{name}-pick.bmp"));
                wheel.close(&bindings, false);
                pump(Instant::now() + Duration::from_millis(250), &mut || {
                    wheel.leaving(&paint);
                });
                let _ = DestroyWindow(wheel.hwnd);
                let mut v = View::new(shell::window(at.x, at.y).unwrap(), shell::Screen { center: middle.x, top: at.y + (20. * k) as i32, scale: k });
                let out = POINT { x: at.x, y: at.y + h };
                m.prefs.close_delay = 0;
                let step = |v: &mut View, p: POINT| {
                    let t = Instant::now();
                    v.update(Instant::now(), p, &m, &paint);
                    if !v.shown {
                        let _ = ShowWindow(v.hwnd, SW_SHOWNOACTIVATE);
                        v.raise();
                        v.shown = true;
                    }
                    t.elapsed().as_secs_f32() * 1000.
                };
                pump(Instant::now() + Duration::from_millis(400), &mut || {
                    step(&mut v, out);
                });
                let look = |v: &View, file: &str| match v.back.window().filter(|_| std::env::var_os("LIVEPIXEL_WINDOW_SHOTS").is_some()) {
                    Some(h) => crate::behind::shoot_window(h, file),
                    None => crate::behind::shoot(area, file),
                };
                look(&v, &format!("live-island-{name}-0000.bmp"));
                let t = Instant::now();
                let mut worst = 0f32;
                let inside = POINT { x: middle.x, y: at.y + (30. * k) as i32 };
                for ms in [60u64, 120, 200, 320, 900] {
                    pump(t + Duration::from_millis(ms), &mut || worst = worst.max(step(&mut v, inside)));
                    look(&v, &format!("live-island-{name}-{ms:04}.bmp"));
                }
                println!("{name}: slowest step of the island while opening {worst:.1} ms");
                // From page to page and back, then closed.
                for (go, page) in [("next", SYSTEM), ("back", MIXER)] {
                    v.page = page;
                    let t = Instant::now();
                    let mut worst = 0f32;
                    for ms in [70u64, 140, 220, 500] {
                        pump(t + Duration::from_millis(ms), &mut || worst = worst.max(step(&mut v, inside)));
                        look(&v, &format!("live-slide-{name}-{go}-{ms:04}.bmp"));
                    }
                    println!("{name}: slowest step while sliding {worst:.1} ms");
                }
                // Along the quick actions, round a corner, and back before it has arrived.
                let seat = |i: usize| {
                    let n = m.ring.slots.len();
                    let (x, y, _, _) = band((i as f32 + 0.5) / n as f32);
                    POINT { x: middle.x + ((x - WIDTH / 2.) * k) as i32, y: at.y + ((20. + y) * k) as i32 }
                };
                for (go, slot) in [("a", 1usize), ("b", 3), ("c", 0), ("d", m.ring.slots.len() - 1)] {
                    let t = Instant::now();
                    let mut worst = 0f32;
                    for ms in [30u64, 70, 120, 200].into_iter().chain((go != "b").then_some(500)) {
                        pump(t + Duration::from_millis(ms), &mut || worst = worst.max(step(&mut v, seat(slot))));
                        look(&v, &format!("live-slot-{name}-{go}-{ms:04}.bmp"));
                    }
                    println!("{name}: slowest step while the bubble moves {worst:.1} ms");
                }
                let t = Instant::now();
                for ms in [60u64, 140, 260, 600] {
                    pump(t + Duration::from_millis(ms), &mut || {
                        step(&mut v, out);
                    });
                    look(&v, &format!("live-shut-{name}-{ms:04}.bmp"));
                }
                v.hide();
                let _ = DestroyWindow(v.hwnd);
            }
            let _ = DestroyWindow(ground);
        }
        crate::backing::finish();
        GdiplusShutdown(token);
        OleUninitialize();
    }
}
