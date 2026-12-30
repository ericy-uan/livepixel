//! The bar: the elements and the pill at rest.
use crate::state::*;
use crate::ui::*;
use livepixel_compose::{painter::Shared, Painter};
use std::collections::VecDeque;

use livepixel_core::agents::Phase;
use livepixel_core::color::{rgb, Color, Palette};
use livepixel_core::config::{Ai, Count, Detail, DiskShows, Element};
use livepixel_core::date::{countdown, minutes, Date};
use livepixel_core::feeds::Sky;
use livepixel_core::i18n::{capital, plural, span, tr};
use livepixel_core::{rect, Rect};

/// The rings and bars of the AI limits and the disks. Nearly opaque, so that no wallpaper changes them.
pub const USAGE_RED: Color = rgb(0xff3b30).alpha(0.97);
/// While there is enough left.
pub const USAGE_FINE: Color = rgb(0xf2f2f4).alpha(0.97);
/// The empty part next to it.
pub const USAGE_TRACK: Color = rgb(0x2c2c30).alpha(0.9);
/// The readings in a chart on the bar: the last 12 seconds.
const RECENT: usize = 60;
/// As wide as any amount of memory or of disk gets.
const WIDEST: u64 = (88.8 * 1073741824.0) as u64;

pub const H: f32 = 40.0;
pub const PILL_H: f32 = 46.0;
pub const SLOT: f32 = 42.0;
/// The sprite of the mark, among those of the apps.
const START: &str = "start:";
/// The picture of a screenshot in the pill.
const SHOT_H: f32 = 34.0;
const SHOT_GAP: f32 = 6.0;
pub const SHOT_ROUND: f32 = 10.0;
pub const CODE_SIZE: (f32, f32) = (400.0, 196.0);

/// Lays things out from left to right. Without a painter it only measures.
struct Flow<'u, 'a, 'p> {
    ui: Option<&'u mut Ui<'a, 'p>>,
    sh: &'u Shared,
    c: Palette,
    x: f32,
    h: f32,
}
impl<'a, 'p> Flow<'_, 'a, 'p> {
    fn add(&mut self, w: f32, f: impl FnOnce(&mut Ui<'a, 'p>, Rect)) {
        let r = rect(self.x, 0.0, w, self.h);
        if let Some(ui) = &mut self.ui {
            f(ui, r);
        }
        self.x += w;
    }
    fn gap(&mut self, w: f32) {
        self.x += w;
    }
    fn text(&mut self, s: &str, size: f32, weight: u16, col: Color) {
        self.sized(s, s, size, weight, col);
    }
    /// Text in the space `like` would take, so that the element does not twitch with every digit.
    fn sized(&mut self, s: &str, like: &str, size: f32, weight: u16, col: Color) {
        let w = self.sh.measure(s, size, weight, None).0.max(self.sh.measure(like, size, weight, None).0).ceil() + 1.0;
        self.add(w, |ui, r| ui.text(s, r, size, weight, col));
    }
    fn icon(&mut self, glyph: char, size: f32, col: Color) {
        self.add(size + 2.0, |ui, r| ui.p.icon(glyph, r, size, col));
    }
}

pub fn size(st: &State, sh: &Shared, ctx: Ctx, i: Element) -> (f32, f32) {
    let h = if i == Element::Pill { pill_height(st) } else { H };
    let mut f = Flow { ui: None, sh, c: st.pal, x: 0.0, h };
    element(&mut f, st, ctx, i);
    (f.x.ceil(), h)
}
pub fn pill_height(st: &State) -> f32 {
    match st.pill() {
        Pill::Toast => 62.0,
        _ => PILL_H,
    }
}
pub fn draw(ui: &mut Ui, i: Element) {
    let (st, ctx, c, h) = (ui.st, ui.ctx, ui.c, ui.p.area().h);
    let sh = ui.p.shared();
    if let Some(whole) = whole(st, i) {
        let a = ui.p.area();
        let s = ui.spot(a, &whole.0, a.h / 2.0, whole.1);
        s.alt = Act::Open(What::Menu(Menu::Bar));
        s.detail = detail(st, i);
        s.take = st.shot.map(|s| s.id).filter(|_| i == Element::Pill && st.pill() == Pill::Shot);
        // Without words on it, it says them when pointed at.
        s.tip = match i {
            Element::Ai if st.cfg.ai.detail == Detail::Rings => Some(s.detail.clone()),
            Element::ShowDesktop => Some(s.label.clone()),
            _ => None,
        };
    }
    element(&mut Flow { ui: Some(ui), sh, c, x: 0.0, h }, st, ctx, i);
}

fn with_heat(load: String, heat: Option<f32>) -> String {
    match heat {
        Some(t) if load.is_empty() => warmth(t),
        Some(t) => format!("{load}, {}", warmth(t)),
        None => load,
    }
}

/// What an element says, in words.
fn detail(st: &State, i: Element) -> String {
    let s = &st.stats;
    match i {
        Element::Memory if s.mem_total > 0 && s.vram.is_some_and(|v| v.1 > 0) => {
            let part = |name, (used, total): (u64, u64)| format!("{name} {}, {}", percent(used as f32 / total as f32), bytes(used));
            format!("{}, {}", part("RAM", (s.mem_used, s.mem_total)), part("VRAM", s.vram.unwrap_or((0, 1))))
        }
        Element::Memory if s.mem_total > 0 => format!("{}, {}", percent(s.mem_used as f32 / s.mem_total as f32), bytes(s.mem_used)),
        Element::Cpu => with_heat(percent(s.cpu), s.cpu_heat),
        Element::Gpu => with_heat(s.gpu.map_or(String::new(), percent), s.gpu_heat),
        Element::Disk => s.disks.first().map_or(String::new(), |d| match st.cfg.bar.disk {
            DiskShows::Free => format!("{}: {}", d.letter, free_space(d.free)),
            DiskShows::Activity => format!("{}: {}", d.letter, tr("{} active").replace("{}", &percent(d.busy))),
        }),
        Element::Network => format!("{} {}, {} {}", tr("Download"), speed(s.down), tr("Upload"), speed(s.up)),
        Element::Ai => {
            let all: Vec<_> = on_bar(st).map(|(p, w)| format!("{} {}", p.name, percent(st.cfg.ai.shown(w.used / 100.0)))).collect();
            let what = if st.cfg.ai.count == Count::Left && !all.is_empty() { format!("{} ", tr("Left:")) } else { String::new() };
            what + &all.join(", ")
        }
        Element::ScreenTime => span(st.screen.total(Date::of(st.now))),
        _ => String::new(),
    }
}

/// Elements that are one big button: what they are called and what they open.
fn whole(st: &State, i: Element) -> Option<(String, Act)> {
    let w = |s: &'static str| Some((tr(s).to_string(), Act::Toggle(What::Widget(i))));
    match i {
        Element::Pill if st.cfg.bar.compact && st.cfg.bar.ip_weather => Some((tr("Weather").to_owned(),Act::Toggle(What::Weather))),
        Element::Pill => Some(match st.pill() {
            Pill::Toast => {
                let t = st.toast.as_ref()?;
                (
                    format!("{}: {}. {}", t.note.app, t.note.title, t.note.body),
                    match &t.to {
                        To::Sender => Act::NoteOpen(t.note.id),
                        To::Thread(id) => Act::Agent(id.clone()),
                        To::Update => Act::Open(What::Update),
                    },
                )
            }
            Pill::Agents => match st.busy_agents()[..] {
                [a] => (format!("{}: {}", a.title, doing(a.phase)), Act::Agent(a.id.clone())),
                _ => ("T3 Code".into(), st.t3().map_or(Act::Toggle(What::Home), |a| Act::App(a.id.clone()))),
            },
            Pill::Shot => (tr("Screenshot").into(), Act::Open(What::Shot)),
            Pill::Code => (format!("{}: {}", tr("Copy"), st.code.as_ref()?.digits), Act::CopyCode),
            Pill::Media => (st.track.as_ref().map(|t| t.title.clone())?, Act::Toggle(What::Home)),
            _ => (tr("Home").to_string(), Act::Toggle(What::Home)),
        }),
        Element::Memory => w("Memory"),
        Element::Cpu => w("Processor"),
        Element::Gpu => w("Graphics"),
        Element::Disk => w("Disks"),
        Element::Network => w("Network"),
        Element::Ai => w("AI limits"),
        Element::Github => w("GitHub"),
        Element::ScreenTime => w("Screen time"),
        Element::Wallpaper => w("Wallpaper"),
        Element::ShowDesktop => Some((super::settings::element_name(i).into(), Act::ShowDesktop)),
        Element::Status | Element::Apps | Element::Tray => None,
    }
}

/// The AI accounts on the bar, each with the limit that stands for it.
fn on_bar(st: &State) -> impl Iterator<Item = (&livepixel_core::usage::Plan, livepixel_core::usage::Window)> {
    let seats = livepixel_core::usage::seats(&st.cfg.ai, &st.accounts);
    st.accounts.iter().zip(seats).filter(|x| x.1 == livepixel_core::config::Seat::Bar).filter_map(|(p, _)| Some((p, p.main(st.cfg.ai.number, utc(st))?)))
}

pub fn percent(v: f32) -> String {
    livepixel_core::i18n::percent((v.clamp(0.0, 1.0) * 100.0).round() as u32)
}
/// A limit with plenty left is bright; red is kept for the last 15%, as the number next to it is rounded.
pub fn left_color(used: f32) -> Color {
    if used >= 0.845 {
        USAGE_RED
    } else {
        USAGE_FINE
    }
}
/// The Claude app writes its limits down only now and then. An old reading is dimmed, as the real one has moved on.
fn limit_color(p: &livepixel_core::usage::Plan, used: f32) -> Color {
    let col = left_color(used);
    if p.id == "claude" && livepixel_platform::util::now() - p.seen > 15 * 60 {
        col.alpha(0.4)
    } else {
        col
    }
}
/// A disk turns red when 50 GB or less are free, however large it is.
pub fn disk_color(free: u64, total: u64) -> Color {
    if total > 0 && free as f64 / 1_073_741_824.0 < 50.5 {
        USAGE_RED
    } else {
        USAGE_FINE
    }
}
pub fn load_color(c: &Palette, v: f32) -> Color {
    if v > 0.92 {
        c.bad
    } else if v > 0.8 {
        c.warn
    } else {
        c.accent
    }
}
/// How far a limit is used, in words.
pub fn limit(ai: &Ai, used: f32) -> String {
    let p = percent(ai.shown(used / 100.0));
    match ai.count {
        Count::Left => tr("{} left").replace("{}", &p),
        Count::Used => p,
    }
}
pub fn speed(v: f64) -> String {
    // Connections are sold and measured in bits, a thousand at a time.
    let bits = v * 8.0;
    let (n, unit) = if bits < 999_500.0 { (format!("{:.0}", bits / 1e3), "Kb") } else if bits < 99_950_000.0 { (format!("{:.1}", bits / 1e6), "Mb") } else { (format!("{:.0}", bits / 1e6), "Mb") };
    format!("{n} {unit}{}", tr("/s"))
}

/// The last `keep` readings in at most as many points as `w` has pixels.
pub fn series(readings: impl Iterator<Item = f32>, keep: usize, w: f32, scale: f32) -> Vec<f32> {
    let all: Vec<f32> = readings.collect();
    let mut v = vec![0.0; keep.saturating_sub(all.len())];
    v.extend_from_slice(&all[all.len().saturating_sub(keep)..]);
    let n = v.len();
    let px = (w * scale).floor().max(2.0) as usize;
    if n <= px {
        return v;
    }
    // Each point averages its neighbourhood, so the curve does not shimmer as it scrolls a reading at a time.
    let step = (n - 1) as f32 / (px - 1) as f32;
    let reach = (n as f32 / px as f32).max(1.0);
    (0..px)
        .map(|j| {
            let at = j as f32 * step;
            let (mut sum, mut weights) = (0.0, 0.0);
            for i in (at - reach).ceil().max(0.0) as usize..=((at + reach).floor() as usize).min(n - 1) {
                let weight = (1.0 - (i as f32 - at).abs() / reach).max(0.0);
                sum += v[i] * weight;
                weights += weight;
            }
            sum / weights
        })
        .collect()
}
/// "Free 296 GB".
pub fn free_space(free: u64) -> String {
    format!("{} {}", capital(tr("{} free").replace("{}", "").trim()), bytes(free))
}

/// The arc that passes for the straight line from `a` to `b`: centre, radius, start and end.
fn bow(a: (f32, f32), b: (f32, f32)) -> (f32, f32, f32, f32, f32) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx.hypot(dy);
    let radius = 60.0 * len;
    // Going clockwise, the centre is off to the right of the way: (-dy, dx) on a screen.
    let off = (radius * radius - len * len / 4.0).sqrt() / len;
    let (x, y) = ((a.0 + b.0) / 2.0 - dy * off, (a.1 + b.1) / 2.0 + dx * off);
    let from = (a.0 - x).atan2(y - a.1) / std::f32::consts::TAU;
    // The chord is a 120th of the radius, just long enough for `arc` to draw it.
    (x, y, radius, from, from + (1.0f32 / 120.0).asin() / std::f32::consts::PI)
}
/// The painter has no straight line with round ends.
fn line(p: &Painter, a: (f32, f32), b: (f32, f32), width: f32, col: Color) {
    let (x, y, radius, from, to) = bow(a, b);
    p.arc(x, y, radius, width, from, to, col);
}
/// An arrow down or up, with the stroke of the other icons.
pub fn arrow(p: &Painter, r: Rect, size: f32, down: bool, col: Color) {
    p.keep(("arrow", size.to_bits(), down, livepixel_compose::shade(col)), r.center(size + 4.0, size + 4.0), |p| {
        let (x, way) = (r.cx(), if down { 1.0 } else { -1.0 });
        let tip = (x, r.cy() + way * size / 2.0);
        let width = (size * 1.16 / 13.0).max(1.3);
        line(p, (x, r.cy() - way * size / 2.0), tip, width, col);
        for side in [-0.32, 0.32] {
            line(p, (x + side * size, tip.1 - way * 0.32 * size), tip, width, col);
        }
    });
}
fn gauge(f: &mut Flow, v: f32, glyph: char, col: Color, track: Color) {
    let c = f.c;
    f.add(24.0, |ui, r| {
        ui.p.ring(r.cx(), r.cy(), 11.0, 2.4, v, col, track);
        ui.p.icon(glyph, r, 10.0, c.dim);
    });
}

/// How strong the line between two halves of one element is.
pub const DIVIDER: f32 = 0.16;
/// A kind of memory: its ring, and how much that is below the percentage, like the temperature of the CPU.
/// Two of them take hardly more room than one did, or the bar would have to leave something out for them.
fn store(f: &mut Flow, used: u64, total: u64, like: &str, icon: impl FnOnce(&mut Ui, Rect, Color)) {
    let c = f.c;
    let v = if total > 0 { used as f32 / total as f32 } else { 0.0 };
    f.add(24.0, |ui, r| {
        ui.p.ring(r.cx(), r.cy(), 11.0, 2.4, v, load_color(&c, v), c.track);
        icon(ui, r, c.dim);
    });
    f.gap(5.0);
    let (number, much) = (percent(v), short(used));
    let wide = |s: &str, size, weight| f.sh.measure(s, size, weight, None).0;
    let w = wide(&number, 12.5, 600).max(wide(&percent(0.88), 12.5, 600)).max(wide(&much, 10.5, 500)).max(wide(like, 10.5, 500)).ceil() + 1.0;
    f.add(w, |ui, r| {
        ui.text(&number, rect(r.x, r.cy() - 16.0, r.w, 17.0), 12.5, 600, c.text);
        ui.text(&much, rect(r.x, r.cy() + 0.5, r.w, 14.0), 10.5, 500, c.dim);
    });
}
/// Gigabytes with a digit after the point only while there are few.
fn short(n: u64) -> String {
    let gb = n as f64 / 1073741824.0;
    let s = if gb < 9.95 { format!("{gb:.1}") } else { format!("{gb:.0}") };
    format!("{} {}", if livepixel_core::i18n::decimal_comma() { s.replace('.', ",") } else { s }, tr("GB"))
}
/// Where something turns amber and where it is red, 0-1.
pub type Marks = (f32, f32);
pub const BUSY: Marks = (0.75, 0.90);
/// Of a hundred degrees.
pub const HEAT: Marks = (0.60, 0.80);
/// How high the two marks are in every graph, whatever it measures.
const AMBER_AT: f32 = 0.58;
const RED_AT: f32 = 0.84;
/// Stretch a reading so that its marks come to those heights: then one pair of lines goes for both.
pub fn level(v: f32, (amber, red): Marks) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v < amber {
        v / amber * AMBER_AT
    } else if v < red {
        AMBER_AT + (v - amber) / (red - amber) * (RED_AT - AMBER_AT)
    } else {
        RED_AT + (v - red) / (1.0 - red) * (1.0 - RED_AT)
    }
}
/// Amber at the first mark, by the number that is shown, and ever redder up to the second.
pub fn mark_color(c: &Palette, v: f32, (amber, red): Marks, calm: Color) -> Color {
    let v = (v * 100.0).round() / 100.0;
    if v < amber - 0.001 {
        calm
    } else {
        c.warn.mix(c.bad, ((v - amber) / (red - amber)).clamp(0.0, 1.0))
    }
}
/// The load as a line over the temperature as an area, with one plain line at amber and one at red.
/// A temperature hardly moves: as a line of its own it would look like one more of those. Each moment
/// of it has the colour of its own reading, the same one as the number, from amber smoothly into red.
pub fn overlay(ui: &Ui, a: Rect, load: &[f32], heat: Option<&[f32]>, width: f32) {
    let c = ui.c;
    let (low, high) = ((AMBER_AT, c.warn), (RED_AT, c.bad));
    let thin = 1.0 / ui.p.scale;
    let scaled = |v: &[f32], marks| v.iter().map(|v| level(*v, marks)).collect::<Vec<_>>();
    ui.p.graph(a, width, |g| {
        if let Some(heat) = heat {
            let cols: Vec<_> = heat.iter().map(|t| if *t < HEAT.0 - 0.005 { c.text.alpha(0.2) } else { mark_color(&c, *t, HEAT, c.text).alpha(0.5) }).collect();
            g.area_timed(a, &scaled(heat, HEAT), &cols);
        }
        for (at, col) in [low, high] {
            let y = ((a.bottom() - at * a.h) * ui.p.scale).round() / ui.p.scale;
            g.fill(rect(a.x, y, a.w, thin), col);
        }
        g.chart_marked(a, &scaled(load, BUSY), width, c.accent, low, high, false);
    });
}
pub fn warmth(t: f32) -> String {
    format!("{:.0} °C", t)
}

/// The CPU and the GPU: what they are at with their temperature below, and the last seconds of both on one scale.
fn meter(f: &mut Flow, v: Option<f32>, readings: &VecDeque<f32>, heat: Option<f32>, heats: &VecDeque<f32>) {
    let c = f.c;
    let number = v.map_or("–".to_string(), percent);
    let number_col = mark_color(&c, v.unwrap_or(0.0), BUSY, c.text);
    match heat {
        Some(t) => {
            let (warm, warm_col) = (warmth(t), mark_color(&c, t / 100.0, HEAT, c.dim));
            let wide = |s: &str, size, weight| f.sh.measure(s, size, weight, None).0;
            let w = wide(&number, 13.0, 600).max(wide(&percent(1.0), 13.0, 600)).max(wide(&warm, 11.0, 500)).max(wide(&warmth(100.0), 11.0, 500)).ceil() + 1.0;
            f.add(w, |ui, r| {
                ui.text(&number, rect(r.x, r.cy() - 16.0, r.w, 17.0), 13.0, 600, number_col);
                ui.text(&warm, rect(r.x, r.cy() + 0.5, r.w, 14.0), 11.0, 500, warm_col);
            });
        }
        None => f.sized(&number, &percent(1.0), 13.0, 600, number_col),
    }
    f.gap(8.0);
    f.add(52.0, |ui, r| {
        let chart = rect(r.x, 7.0, r.w, r.h - 14.0);
        let load = series(readings.iter().copied(), RECENT, chart.w, ui.p.scale);
        let heat = heat.map(|_| series(padded(heats), RECENT, chart.w, ui.p.scale));
        overlay(ui, chart, &load, heat.as_deref(), 1.6);
    });
}
/// A temperature does not start from nothing: before the first reading the line stays level.
pub fn padded(heats: &VecDeque<f32>) -> impl Iterator<Item = f32> + '_ {
    let first = heats.front().copied().unwrap_or(0.0);
    std::iter::repeat_n(first, crate::state::HISTORY.saturating_sub(heats.len())).chain(heats.iter().copied())
}

/// The ring of an AI limit, with the logo of its service in it.
fn service(f: &mut Flow, maker: &str, value: f32, col: Color) {
    f.add(28.0, |ui, r| {
        ui.p.ring(r.cx(), r.cy(), 12.7, 2.6, value, col, USAGE_TRACK);
        crate::logos::logo(ui, maker, r.center(15.0, 15.0));
    });
}

pub fn degrees(st: &State, t: f32) -> String {
    let t = if st.cfg.weather.units == livepixel_core::config::Units::Fahrenheit { t * 1.8 + 32.0 } else { t };
    format!("{}°", t.round() as i32)
}
pub fn net_glyph(st: &State) -> char {
    let n = &st.net;
    if n.name.is_empty() {
        g::OFFLINE
    } else if n.wireless {
        g::WIFI[n.bars.min(4) as usize]
    } else {
        g::ETHERNET
    }
}
pub fn volume_glyph(st: &State) -> char {
    let s = &st.sound;
    match (s.volume * 100.0) as u32 {
        _ if s.muted => g::MUTE,
        0 => g::VOLUME[0],
        1..=33 => g::VOLUME[1],
        34..=66 => g::VOLUME[2],
        _ => g::VOLUME[3],
    }
}
pub fn battery_glyph(b: &livepixel_platform::power::Battery) -> char {
    let i = (b.percent as usize + 5) / 10;
    if b.plugged {
        g::CHARGING[i.min(10)]
    } else {
        g::BATTERY[i.min(10)]
    }
}

/// Green while it is plugged in, red when little is left. Otherwise like everything beside it.
pub fn battery_color(c: &Palette, b: &livepixel_platform::power::Battery) -> Option<Color> {
    if b.plugged {
        Some(c.good)
    } else {
        (b.percent < 15).then_some(c.bad)
    }
}
fn battery_icon(b: &livepixel_platform::power::Battery) -> &'static str {
    match b.percent {
        _ if b.plugged => "battery-charging",
        71.. => "battery-full",
        41.. => "battery-medium",
        11.. => "battery-low",
        _ => "battery-empty",
    }
}

fn pinned_tray(st: &State) -> impl Iterator<Item = usize> + '_ {
    st.cfg.bar.tray_pins.iter().filter_map(|key| st.tray.iter().position(|t| t.available() && t.pin_key == *key))
}

fn tray(f: &mut Flow, st: &State, ctx: Ctx) {
    let pins: Vec<_> = pinned_tray(st).collect();
    if pins.is_empty() {
        return;
    }
    let slots = ((ctx.w * 0.18 / 32.0) as usize).max(2);
    let visible = if pins.len() > slots { slots - 1 } else { pins.len() };
    f.gap(5.0);
    for &i in &pins[..visible] {
        f.add(32.0, |ui, r| super::quick::tray_icon(ui, i, r.center(32.0, 32.0)));
    }
    if visible < pins.len() {
        f.add(36.0, |ui, r| {
            let q = r.center(36.0, 32.0);
            ui.center(&format!("+{}", pins.len() - visible), q, 12.0, 600, ui.c.dim);
            ui.spot(q, tr("In the background"), 11.0, Act::Open(What::Quick(Quick::Main)));
        });
    }
    f.gap(5.0);
}

pub fn sky_icon(s:Sky,day:bool)->&'static str{
    match s{
        Sky::Clear if day=>"sun",Sky::Clear=>"moon",Sky::Partly if day=>"cloud-sun",Sky::Partly=>"cloud-moon",
        Sky::Cloudy=>"cloud",Sky::Fog=>"cloud-fog",Sky::Rain=>"cloud-rain",Sky::Snow=>"cloud-snow",Sky::Storm=>"cloud-lightning"
    }
}
fn weather(f:&mut Flow,st:&State){
    let c=f.c;
    let icon=st.weather.as_ref().map(|w|sky_icon(w.sky,w.day)).unwrap_or("cloud");
    f.add(22.,|ui,r|{ui.p.cool(icon,r,22.,c.text);});
    f.gap(5.);
    let label=st.weather.as_ref().map(|w|format!("{}C",degrees(st,w.temp))).unwrap_or_else(||"–°C".into());
    f.sized(&label,"18°C",13.,600,c.text);
}
fn element(f: &mut Flow, st: &State, ctx: Ctx, i: Element) {
    let c = f.c;
    let day = Date::of(st.now);
    match i {
        Element::Pill if st.cfg.bar.compact && st.cfg.bar.ip_weather => {
            f.gap(13.);
            weather(f,st);
            f.gap(13.);
            return
        }
        Element::Pill => return pill(f, st),
        Element::Apps => return apps(f, st, ctx),
        Element::Tray => return tray(f, st, ctx),
        Element::ShowDesktop => return f.add(H, |ui, r| ui.p.icon(g::SCREEN, r, 18.0, c.text)),
        Element::Status => {
            f.gap(6.0);
            let chunk = |f: &mut Flow, label: &str, detail: String, act: Act, draw: &mut dyn FnMut(&mut Flow)| {
                let from = f.x;
                // The clickable area goes under what is drawn, so reserve it first.
                f.gap(9.0);
                draw(f);
                f.gap(9.0);
                let r = rect(from, 4.0, f.x - from, f.h - 8.0);
                if let Some(ui) = &mut f.ui {
                    let s = ui.spot(r, label, 16.0, act);
                    s.alt = Act::Open(What::Menu(Menu::Bar));
                    s.detail = detail;
                }
            };
            let clock = |f:&mut Flow| {
                let now = livepixel_core::i18n::long_date(day) + ", " + &st.clock(minutes(st.now));
                chunk(f, tr("Home"), now, Act::Toggle(What::Home), &mut |f| {
                    f.sized(&st.clock(minutes(st.now)), "20:00", 13.5, 600, c.text);
                    f.gap(9.0);
                    f.sized(&format!("{:02}/{:02}/{:04}",day.d,day.m,day.y),"20/10/2026",13.,400,c.text);
                });
            };
            if st.cfg.bar.compact {clock(f)}
            if !st.cfg.bar.compact && st.cfg.bar.ip_weather {
                chunk(f,tr("Weather"),st.cfg.weather.town.as_ref().map(|t|t.name.clone()).unwrap_or_default(),Act::Toggle(What::Weather),&mut |f|weather(f,st));
            }
            let now = format!("{}, {}", if st.net.name.is_empty() { tr("Not connected") } else { &st.net.name }, percent(st.sound.volume));
            chunk(f, tr("Quick settings"), now, Act::Toggle(What::Quick(Quick::Main)), &mut |f| {
                if !st.in_use.microphone.is_empty() {
                    f.icon(g::MIC, 13.0, c.warn);
                    f.gap(7.0);
                }
                if !st.in_use.camera.is_empty() {
                    f.icon(g::CAMERA, 13.0, c.good);
                    f.gap(7.0);
                }
                f.icon(net_glyph(st), 15.0, if st.net.online { c.text } else { c.dim });
                f.gap(8.0);
                f.icon(volume_glyph(st), 15.0, if st.sound.muted { c.dim } else { c.text });
                if let Some(b) = &st.battery {
                    f.gap(8.0);
                    let color = battery_color(&c, b);
                    f.add(23.,|ui,r|{ui.p.cool(battery_icon(b),r,23.,color.unwrap_or(c.text));});
                    f.gap(3.0);
                    f.sized(&livepixel_core::i18n::percent(b.percent), "88%", 12.5, 400, color.unwrap_or(c.dim));
                }
            });
            if !st.cfg.bar.compact {clock(f)}
            if st.cfg.bar.notification_button {
                chunk(f,tr("Notifications"),String::new(),Act::NativeNotifications,&mut |f|if st.cfg.alerts.do_not_disturb {f.icon(g::SILENT,16.,c.dim)} else {f.icon(g::BELL,16.,c.text)});
            }
            f.gap(6.0);
            return;
        }
        _ => {}
    }
    f.gap(10.0);
    match i {
        Element::Memory => {
            let s = &st.stats;
            if let Some((used, total)) = s.vram {
                f.x = 9.0;
                store(f, s.mem_used, s.mem_total, "88 GB", |ui, r, col| ui.p.icon(g::MEMORY, r, 10.0, col));
                f.gap(6.0);
                f.add(1.0, |ui, r| ui.p.fill(rect(r.x, 9.0, 1.0, r.h - 18.0), 0.5, c.text.alpha(DIVIDER)));
                f.gap(7.0);
                store(f, used, total, "8.8 GB", |ui, r, col| {
                    ui.p.cool("graphics-card", r, 12.5, col);
                });
                f.gap(8.0);
                return;
            }
            let v = if s.mem_total > 0 { s.mem_used as f32 / s.mem_total as f32 } else { 0.0 };
            gauge(f, v, g::MEMORY, load_color(&c, v), c.track);
            f.gap(8.0);
            f.sized(&percent(v), &percent(1.0), 13.0, 600, c.text);
            f.gap(6.0);
            f.sized(&bytes(s.mem_used), &bytes(WIDEST), 12.5, 400, c.dim);
        }
        Element::Cpu => {
            f.icon(g::CPU, 15.0, c.dim);
            f.gap(7.0);
            meter(f, Some(st.stats.cpu), &st.cpu, st.stats.cpu_heat, &st.cpu_heat);
        }
        Element::Gpu => {
            f.add(19.0, |ui, r| { ui.p.cool("graphics-card", r, 19.0, c.dim); });
            f.gap(7.0);
            meter(f, st.stats.gpu, &st.gpu, st.stats.gpu_heat, &st.gpu_heat);
        }
        Element::Disk => {
            let d = st.stats.disks.first().cloned().unwrap_or_default();
            let (v, label, like) = match st.cfg.bar.disk {
                DiskShows::Free => (if d.total > 0 { 1.0 - d.free as f32 / d.total as f32 } else { 0.0 }, bytes(d.free), bytes(WIDEST)),
                DiskShows::Activity => (d.busy, percent(d.busy), percent(1.0)),
            };
            gauge(f, v, g::DISK, disk_color(d.free, d.total), USAGE_TRACK);
            f.gap(8.0);
            f.sized(&label, &like, 13.0, 600, c.text);
        }
        Element::Network => {
            let widest = speed(888.0e6 / 8.0);
            for (down, v) in [(true, st.stats.down), (false, st.stats.up)] {
                f.gap(if down { 0.0 } else { 10.0 });
                f.add(10.0, |ui, r| arrow(ui.p, r, 13.0, down, if down { c.accent } else { c.good }));
                f.gap(4.0);
                f.sized(&speed(v), &widest, 12.5, 400, c.text);
            }
        }
        Element::Ai => {
            let mut any = false;
            let cfg = &st.cfg.ai;
            if cfg.detail == Detail::Rings && on_bar(st).next().is_some() {
                // As far from the ends as from the top and bottom.
                f.x = (f.h - 28.0) / 2.0;
                for (i, (p, w)) in on_bar(st).take(3).enumerate() {
                    f.gap(if i > 0 { 7.0 } else { 0.0 });
                    service(f, &p.maker, cfg.shown(w.used / 100.0), limit_color(p, w.used / 100.0));
                }
                f.x += (f.h - 28.0) / 2.0;
                return;
            }
            for (p, w) in on_bar(st) {
                let shown = cfg.shown(w.used / 100.0);
                f.gap(if any { 12.0 } else { 0.0 });
                any = true;
                service(f, &p.maker, shown, limit_color(p, w.used / 100.0));
                f.gap(7.0);
                if cfg.detail == Detail::Names {
                    f.text(&p.name, 12.5, 400, c.dim);
                    f.gap(5.0);
                }
                f.sized(&percent(shown), &percent(1.0), 13.0, 600, c.text);
            }
            if !any {
                f.icon(g::BOLT, 14.0, c.dim);
                f.gap(7.0);
                f.text(tr("AI limits"), 12.5, 400, c.dim);
            }
        }
        Element::Github => {
            let today = st.github.iter().find(|d| d.0 == day).map_or(0, |d| d.2);
            f.icon(g::CODE, 14.0, c.dim);
            f.gap(8.0);
            f.text(&today.to_string(), 13.0, 600, c.text);
            f.gap(5.0);
            f.text(&capital(tr("today")), 12.5, 400, c.dim);
            f.gap(9.0);
            for i in (0..7).rev() {
                let level = st.github.iter().find(|d| d.0 == day.add(-i)).map_or(0, |d| d.1);
                f.add(10.0, |ui, r| ui.p.fill(r.center(10.0, 10.0), 3.0, level_color(&c, level)));
                f.gap(if i > 0 { 3.0 } else { 0.0 });
            }
        }
        Element::ScreenTime => {
            for (id, _) in st.screen.top(day, 3) {
                f.add(20.0, |ui, r| ui.picture(&IconRef::App(id), r.center(20.0, 20.0)));
                f.gap(3.0);
            }
            f.gap(5.0);
            f.text(&span(st.screen.total(day)), 13.0, 600, c.text);
        }
        Element::Wallpaper => {
            f.x = 5.0;
            f.add(74.0, |ui, r| {
                let r = r.inset(0.0, 5.0);
                match &st.wallpaper {
                    Some(b) => ui.p.image(b, r, r.h / 2.0, 1.0),
                    None => ui.p.fill(r, r.h / 2.0, c.track),
                }
            });
            f.gap(5.0);
            return;
        }
        _ => {}
    }
    f.gap(14.0);
}

/// Seconds since 1970 in UTC; the state keeps local time.
pub fn utc(_: &State) -> i64 {
    livepixel_platform::util::now()
}
pub fn level_color(c: &Palette, level: u8) -> Color {
    match level {
        0 => c.track,
        n => c.accent.alpha([0.35, 0.55, 0.78, 1.0][(n as usize - 1).min(3)]),
    }
}

fn apps(f: &mut Flow, st: &State, ctx: Ctx) {
    let c = f.c;
    let icon = st.cfg.bar.icon_size;
    f.gap(5.0);
    f.add(SLOT, |ui, r| {
        let a = r.center(36.0, 32.0);
        ui.out.sprites.push(Sprite { key: START.into(), r: a.center(icon, icon), draw: Drawn::Mark, magnify: true });
        let s = ui.spot(a, tr("Start"), 11.0, Act::Toggle(What::Start));
        s.alt = Act::Open(What::Menu(Menu::Power));
        s.pic = Some(START.into());
    });
    let tasks = st.tasks_on(ctx.monitor);
    let n = tasks.len().min(ctx.apps);
    for t in &tasks[..n] {
        f.add(SLOT, |ui, r| {
            let name = st.app_name(&t.id);
            let on = t.windows.contains(&st.active);
            let alert = st.alert(t);
            let open = if t.windows.is_empty() { String::new() } else { format!(", {}", plural(t.windows.len() as u64, "window", "windows")) };
            let s = ui.spot(r.center(38.0, 34.0), &format!("{name}{open}"), 11.0, Act::App(t.id.clone()));
            s.alt = Act::Open(What::Menu(Menu::App(t.id.clone())));
            s.tip = Some(name.clone());
            s.drag = Some(t.id.clone());
            s.pic = s.drag.clone();
            let icon = rect(r.cx() - icon / 2.0, r.cy() - icon / 2.0 - 1.0, icon, icon);
            let key = st.cfg.bar.icons.get(&t.id).unwrap_or(&t.id);
            let draw = match ui.st.icon(key) {
                Some(b) => Drawn::Icon(b, 1.0),
                None => Drawn::Letter(name),
            };
            ui.out.sprites.push(Sprite { key: t.id.clone(), r: icon, draw, magnify: true });
            if !t.windows.is_empty() {
                let w = if on {
                    16.0
                } else if t.windows.len() > 1 {
                    9.0
                } else {
                    4.0
                };
                let col = if alert {
                    c.warn
                } else if on {
                    c.accent
                } else {
                    c.faint
                };
                ui.out.sprites.push(Sprite { key: format!("dot:{}", t.id), r: rect(r.cx() - w / 2.0, r.bottom() - 6.0, w, 3.4), draw: Drawn::Dot(col), magnify: false });
            }
        });
    }
    if n < tasks.len() {
        f.add(SLOT, |ui, r| {
            let alert = tasks[n..].iter().any(|t| st.alert(t));
            ui.p.icon(g::MORE, r, 16.0, if alert { c.warn } else { c.dim });
            ui.spot(r.center(36.0, 32.0), tr("More apps"), 11.0, Act::Toggle(What::Widget(Element::Apps)));
        });
    }
    f.gap(5.0);
}

/// What an agent is up to.
pub fn doing(p: Phase) -> &'static str {
    match p {
        Phase::Question => tr("Waiting for your answer"),
        Phase::Approval => tr("Waiting for your permission"),
        Phase::Failed => tr("Stopped by an error"),
        Phase::Done => tr("Finished"),
        Phase::Working | Phase::Idle => tr("At work"),
    }
}
pub fn greeting(st: &State) -> String {
    let hello = match minutes(st.now) / 60 {
        5..=11 => tr("Good morning"),
        12..=17 => tr("Good afternoon"),
        18..=22 => tr("Good evening"),
        _ => tr("Good night"),
    };
    let name = if st.cfg.general.name.is_empty() { st.user.split(' ').next().unwrap_or("") } else { &st.cfg.general.name };
    if name.is_empty() {
        hello.into()
    } else {
        format!("{hello}, {name}")
    }
}
/// The colour of the album cover, if that is wanted and there is one.
pub fn music_color(st: &State) -> Color {
    st.cover.as_ref().and_then(|c| c.2).filter(|_| st.cfg.look.album_colour).unwrap_or(st.pal.accent)
}

/// Where the picture of a screenshot sits in the pill.
pub fn shot_place(st: &State) -> Option<Rect> {
    let p = st.stash.get(st.shot?.id)?.picture?;
    let w = (SHOT_H * p.w as f32 / p.h.max(1) as f32).clamp(SHOT_H, 64.0).round();
    Some(rect(SHOT_GAP, (PILL_H - SHOT_H) / 2.0, w, SHOT_H))
}

fn pill(f: &mut Flow, st: &State) {
    let c = f.c;
    match st.pill() {
        Pill::Idle => {
            f.gap(18.0);
            f.add(8.0, |ui, r| ui.p.circle(r.cx(), r.cy(), 3.5, c.accent));
            f.gap(9.0);
            f.text(&greeting(st), 13.5, 600, c.text);
            f.gap(20.0);
        }
        Pill::Agents => {
            let list = st.busy_agents();
            let Some(a) = list.first() else { return };
            let waits = a.phase.waits();
            f.gap(11.0);
            f.add(26.0, |ui, r| match st.t3() {
                Some(a) => ui.picture(&IconRef::App(a.id.clone()), r.center(26.0, 26.0)),
                None => ui.p.icon(g::CODE, r, 16.0, c.dim),
            });
            f.gap(10.0);
            let n = list.len() as u64;
            let title = match n {
                1 => a.title.clone(),
                _ if waits => plural(n, "agent waits for you", "agents wait for you"),
                _ => plural(n, "agent at work", "agents at work"),
            };
            let w = f.sh.measure(&title, 13.0, 600, None).0.ceil() + 2.0;
            f.add(w.clamp(60.0, 230.0), |ui, r| {
                if n > 1 {
                    return ui.text(&title, r, 13.0, 600, if waits { c.warn } else { c.text });
                }
                ui.text(&title, rect(r.x, 6.0, r.w, 18.0), 13.0, 600, c.text);
                ui.text(doing(a.phase), rect(r.x, 23.0, r.w, 16.0), 11.5, 400, if waits { c.warn } else { c.dim });
            });
            f.gap(18.0);
        }
        Pill::Media => {
            let Some(t) = &st.track else { return };
            f.gap(8.0);
            f.add(30.0, |ui, r| {
                let r = r.center(30.0, 30.0);
                match &st.cover {
                    Some(k) => ui.p.image(&k.1, r, 9.0, 1.0),
                    None => ui.picture(&IconRef::App(t.app.clone()), r),
                }
            });
            f.gap(10.0);
            // The title and measured waveform belong to the dynamic island.
            f.icon(if t.playing {g::PAUSE} else {g::PLAY},16.,c.text);
            f.gap(14.);
        }
        Pill::Timer => {
            let Some(t) = &st.timer else { return };
            let left = t.left().as_secs_f32();
            f.gap(10.0);
            f.add(28.0, |ui, r| {
                ui.p.ring(r.cx(), r.cy(), 12.0, 3.0, left / t.total.max(1) as f32, c.accent, c.track);
                ui.p.icon(if t.focus { g::FOCUS } else { g::TIMER }, r, 11.0, c.dim);
            });
            f.gap(10.0);
            f.sized(&countdown(left.ceil() as i64), &countdown(t.total), 15.0, 600, c.text);
            f.gap(8.0);
            f.text(
                if t.paused.is_some() {
                    tr("Paused")
                } else if t.focus {
                    tr("Focus")
                } else {
                    tr("Timer")
                },
                12.5,
                400,
                c.dim,
            );
            f.gap(10.0);
            f.add(30.0, |ui, r| {
                let r = r.center(30.0, 30.0);
                let (gl, l) = if t.paused.is_some() { (g::PLAY, tr("Resume")) } else { (g::PAUSE, tr("Pause")) };
                ui.icon_button(r, gl, l, Act::TimerPause);
            });
            f.gap(8.0);
        }
        Pill::Toast => {
            let Some(Toast { note: n, .. }) = &st.toast else { return };
            f.gap(16.0);
            f.add(32.0, |ui, r| match livepixel_core::color::Color::parse(&n.body) {
                _ if !n.aumid.is_empty() || n.face.is_some() => ui.sender(n, r.center(34.0, 34.0)),
                Some(picked) => ui.p.fill(r.center(30.0, 30.0), 9.0, picked),
                None if n.app == livepixel_core::APP => super::welcome::mark(ui, r.center(26.0, 26.0)),
                None => ui.p.icon(g::BELL, r, 20.0, c.dim),
            });
            f.gap(13.0);
            let body = n.body.replace('\n', " · ");
            let w = f.sh.measure(&n.title, 13.5, 600, None).0.max(f.sh.measure(&body, 12.5, 400, None).0).clamp(150.0, 330.0).ceil() + 2.0;
            f.add(w, |ui, r| {
                ui.text(if n.title.is_empty() { &n.app } else { &n.title }, rect(r.x, 11.0, r.w, 20.0), 13.5, 600, c.text);
                ui.text(if body.is_empty() { &n.app } else { &body }, rect(r.x, 31.0, r.w, 18.0), 12.5, 400, c.dim);
            });
            f.gap(8.0);
            f.add(30.0, |ui, r| {
                ui.icon_button(r.center(28.0, 28.0), g::CLOSE, tr("Dismiss"), Act::NoteDismiss(n.id));
            });
            f.gap(12.0);
        }
        Pill::Shot => {
            let Some((shot, item, place)) = st.shot.and_then(|s| Some((s, st.stash.get(s.id)?, shot_place(st)?))) else { return };
            f.gap(SHOT_GAP);
            f.add(place.w, |ui, r| {
                let r = r.center(place.w, place.h);
                match item.face().and_then(|p| st.icon(&format!("{}{p}", crate::icons::BIG))) {
                    Some(b) if !shot.away => {
                        ui.p.image(&b, r, SHOT_ROUND, 1.0);
                        ui.p.stroke(r, SHOT_ROUND, 1.0, c.line);
                    }
                    // Its place, until it is there.
                    _ => ui.p.fill(r, SHOT_ROUND, c.track),
                }
            });
            f.gap(11.0);
            let (title, sub) = (tr("Screenshot"), tr("Drag it anywhere"));
            let w = f.sh.measure(title, 13.0, 600, None).0.max(f.sh.measure(sub, 11.5, 400, None).0).ceil() + 2.0;
            f.add(w, |ui, r| {
                ui.text(title, rect(r.x, 6.0, r.w, 18.0), 13.0, 600, c.text);
                ui.text(sub, rect(r.x, 23.0, r.w, 16.0), 11.5, 400, c.dim);
            });
            f.gap(20.0);
        }
        Pill::Code => {
            let Some(k) = &st.code else { return };
            f.gap(18.0);
            f.icon(g::KEY, 14.0, c.dim);
            f.gap(9.0);
            f.text(&spaced(&k.digits), 16.0, 600, c.text);
            f.gap(10.0);
            f.icon(if k.copied { g::CHECK } else { g::COPY }, 14.0, if k.copied { c.good } else { c.dim });
            f.gap(18.0);
        }
        Pill::Volume => {
            let v = if st.sound.muted { 0.0 } else { st.sound.volume };
            f.gap(16.0);
            f.icon(volume_glyph(st), 16.0, c.text);
            f.gap(12.0);
            f.add(130.0, |ui, r| {
                let b = rect(r.x, r.cy() - 3.0, r.w, 6.0);
                ui.p.fill(b, 3.0, c.track);
                ui.p.fill(rect(b.x, b.y, (b.w * v).max(if v > 0.0 { 6.0 } else { 0.0 }), b.h), 3.0, c.accent);
            });
            f.gap(12.0);
            f.sized(&percent(v), "100%", 13.0, 600, c.text);
            f.gap(16.0);
        }
        Pill::Next(start, title) => {
            let min = (start - st.now + 59) / 60;
            f.gap(16.0);
            f.icon(g::CALENDAR, 15.0, c.accent);
            f.gap(10.0);
            let w = f.sh.measure(&title, 13.0, 600, None).0.min(210.0).ceil() + 1.0;
            f.add(w, |ui, r| ui.text(&title, r, 13.0, 600, c.text));
            f.gap(8.0);
            f.text(&if min > 0 { tr("in {}").replace("{}", &format!("{min} {}", tr("min"))) } else { capital(tr("now")) }, 12.5, 400, c.dim);
            f.gap(18.0);
        }
    }
}

/// `482913` → `482 913`.
pub fn spaced(d: &str) -> String {
    let n = d.chars().count();
    if n < 5 || d.contains(['-', ' ']) {
        return d.into();
    }
    d.chars().take(n / 2).chain([' ']).chain(d.chars().skip(n / 2)).collect()
}

/// A one-time code from a notification.
pub fn code(ui: &mut Ui) {
    let Some(k) = &ui.st.code else { return };
    let c = ui.c;
    let mut a = ui.p.area().inset(22.0, 20.0);
    let mut head = a.cut_top(22.0);
    ui.icon_button(head.cut_right(24.0), g::CLOSE, tr("Close"), Act::Close);
    ui.p.icon(g::KEY, head.cut_left(18.0), 14.0, c.dim);
    head.cut_left(8.0);
    ui.text(&tr("Code from {}").replace("{}", &k.from), head, 13.0, 400, c.dim);
    a.cut_top(16.0);
    let row = a.cut_top(60.0);
    let n = k.digits.chars().count();
    let half = if n >= 5 { n / 2 } else { n };
    let (w, gap, mid) = (((row.w - 16.0) / n as f32 - 6.0).min(48.0), 6.0, 14.0);
    let total = n as f32 * w + (n as f32 - 1.0) * gap + if half < n { mid - gap } else { 0.0 };
    let mut x = row.cx() - total / 2.0;
    for (i, ch) in k.digits.chars().enumerate() {
        let r = rect(x, row.y, w, row.h);
        ui.p.fill(r, 13.0, if k.copied { c.good.alpha(0.22) } else { c.card });
        ui.center(&ch.to_string(), r, 28.0, 600, if k.copied { c.good } else { c.text });
        x += w + if i + 1 == half { mid } else { gap };
    }
    let b = a.cut_bottom(38.0);
    let (gl, l) = if k.copied { (g::CHECK, tr("Copied")) } else { (g::COPY, tr("Copy")) };
    ui.button(b, Some(gl), l, if k.copied { Kind::Normal } else { Kind::Primary }, Act::CopyCode);
}

#[cfg(test)]
mod tests {
    #[test]
    fn show_desktop_is_a_button_without_a_panel() {
        use super::*;
        let look = livepixel_platform::util::SystemLook { dark: true, transparency: true, animations: true, h24: true, language: "en", accent: None };
        let st = State::new(Default::default(), look);
        assert!(matches!(whole(&st, Element::ShowDesktop), Some((_, Act::ShowDesktop))));
    }

    #[test]
    fn the_battery_is_green_while_plugged_in_and_red_when_low() {
        use super::*;
        let look = livepixel_platform::util::SystemLook { dark: true, transparency: true, animations: true, h24: true, language: "en", accent: None };
        let c = State::new(Default::default(), look).pal;
        let is = |percent, plugged| {
            let b = livepixel_platform::power::Battery { percent, charging: false, plugged, saver: false, minutes: None };
            (battery_color(&c, &b), battery_icon(&b))
        };
        // Full, or held at 80 %, it does not charge but is still plugged in.
        assert_eq!(is(100, true), (Some(c.good), "battery-charging"));
        assert_eq!(is(9, true).0, Some(c.good));
        assert_eq!(is(15, false).0, None);
        assert_eq!(is(14, false), (Some(c.bad), "battery-low"));
        assert_eq!(is(5, false), (Some(c.bad), "battery-empty"));
    }

    #[test]
    fn a_series_fits_its_pixels() {
        let short = super::series(std::iter::once(0.5), 4, 100.0, 1.0);
        assert_eq!(short, [0.0, 0.0, 0.0, 0.5]);
        let long = super::series((0..300).map(|_| 0.25), 300, 52.0, 1.25);
        assert!(long.len() <= 65 && long.iter().all(|v| (v - 0.25).abs() < 1e-5));
    }

    #[test]
    fn free_space_leads_with_the_word() {
        assert!(super::free_space(296 << 30).starts_with("Free "));
    }

    #[test]
    fn a_bow_ends_where_the_line_does() {
        for (a, b) in [((5.0, 2.0), (5.0, 15.0)), ((0.84, 10.84), (5.0, 15.0)), ((10.0, 10.0), (13.0, 14.0))] {
            let (x, y, radius, from, to) = super::bow(a, b);
            for (t, end) in [(from, a), (to, b)] {
                let (s, c) = (t * std::f32::consts::TAU).sin_cos();
                assert!((x + radius * s - end.0).abs() < 0.05 && (y - radius * c - end.1).abs() < 0.05);
            }
            assert!(to - from > 0.002);
        }
    }

    #[test]
    fn codes_are_split_in_half() {
        assert_eq!(super::spaced("482913"), "482 913");
        assert_eq!(super::spaced("1234"), "1234");
        assert_eq!(super::spaced("AB-12-CD"), "AB-12-CD");
    }
}
