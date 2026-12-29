use crate::{
    draw::*,
    shell,
    shortcuts::{execute, Bindings},
    backing::Way,
    behind::Behind,
    spiral::{Spin, Spiral},
};
use livepixel_motion::Motion;
use std::f32::consts::{FRAC_PI_2, TAU};
use windows::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    UI::{HiDpi::*, WindowsAndMessaging::*},
};
pub const SIZE: f32 = 320.;
/// How far the actions are from the middle.
pub const SEAT: f32 = 106.;
pub struct Wheel {
    pub hwnd: HWND,
    pub active: bool,
    moves: bool,
    spin: Option<Spin>,
    shape: crate::glass::Shape,
    back: crate::backing::Backing,
    count: usize,
    center: POINT,
    origin: POINT,
    scale: f32,
    pub request: Option<(String, String)>,
    choice: Option<usize>,
    spiral: Option<crate::spiral::Spiral>,
}
fn sector(dx: f32, dy: f32, count: usize) -> Option<usize> {
    if dx.hypot(dy) < 57. {
        return None;
    }
    let step = TAU / count as f32;
    Some((((dy.atan2(dx) + FRAC_PI_2 + step / 2.).rem_euclid(TAU) / step) as usize) % count)
}
impl Wheel {
    pub fn new(hwnd: HWND) -> Self {
        Self {
            hwnd,
            active: false,
            moves: true,
            spin: None,
            request: None,
            shape: crate::glass::Shape::default(),
            back: Default::default(),
            count: 8,
            center: POINT::default(),
            origin: POINT::default(),
            scale: 1.,
            choice: None,
            spiral: None,
        }
    }
    pub fn start(&mut self, paint: &Painter, b: &Bindings) {
        self.start_at(shell::cursor(), paint, b)
    }
    pub fn start_at(&mut self, p: POINT, paint: &Painter, b: &Bindings) {
        unsafe {
            if self.active {
                return;
            }
            let monitor = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as _,
                ..Default::default()
            };
            if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return;
            }
            let (mut dx, mut dy) = (96, 96);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let r = info.rcMonitor;
            let prefs = livepixel::Prefs::load();
            self.moves = prefs.motion;
            self.spin = (prefs.motion && prefs.wheel_motion).then(|| Spin::from(&prefs));
            self.scale = (dx as f32 / 96. * prefs.wheel_scale as f32 / 100.)
                .min(((r.right - r.left).min(r.bottom - r.top) - 4) as f32 / SIZE);
            let half = (SIZE / 2. * self.scale).ceil() as i32;
            self.center = POINT {
                x: p.x.clamp(r.left + half, r.right - half),
                y: p.y.clamp(r.top + half, r.bottom - half),
            };
            self.origin = p;
            self.count = b.wheel.len();
            self.active = true;
            self.choice = None;
            if !self.open(paint, b) {
                self.draw(paint, b);
            }
            shell::top(self.hwnd);
            self.back.under(self.hwnd);
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
    }
    fn motion(&self) -> Motion {
        Motion { reduced: !self.moves, ..Default::default() }
    }
    /// Out of the pointer, on live glass. False where only painted glass is to be had.
    fn open(&mut self, paint: &Painter, b: &Bindings) -> bool {
        self.spiral = None;
        if !crate::glass::live() {
            return false;
        }
        let motion = self.motion();
        let radius = (SIZE / 2. * self.scale).round() as i32;
        let at = POINT { x: self.center.x - radius, y: self.center.y - radius };
        // Before anything of the menu is there to be seen.
        let behind = Behind::look(RECT { left: at.x, top: at.y, right: at.x + 2 * radius, bottom: at.y + 2 * radius });
        let Some(c) = paint.surface(SIZE, SIZE, self.scale) else { return false };
        c.touch();
        self.shape.sync(self.hwnd, SIZE, SIZE, self.scale);
        if !c.present(self.hwnd, at) {
            return false;
        }
        let way = Way {
            anchor: (0.5, 0.5),
            from: self.spin.map(|_| (self.origin, 34. * self.scale)),
            spring: self.spin.map(|s| s.glass()),
        };
        if !self.back.glide(self.hwnd, at, (SIZE, SIZE), SIZE / 2., self.scale, way) {
            return false;
        }
        if let (Some(g), false) = (self.back.glass(), self.spin.is_none()) {
            let _ = g.shadow_in(motion.content_in(), motion.content_in());
        }
        self.spiral = Spiral::start(&self.back, paint, &b.wheel, at, self.origin, self.scale, behind.as_ref(), motion, self.spin);
        self.spiral.is_some()
    }
    /// Still fading away. Call it until it says no.
    pub fn leaving(&mut self) -> bool {
        if self.active || self.spiral.is_none() {
            return false;
        }
        let more = self.back.glass().is_some_and(|g| matches!(g.tick(std::time::Instant::now()), Ok(Some(_))));
        if !more {
            self.back.hide();
            self.spiral = None;
        }
        more
    }
    fn aim(&self, p: POINT) -> Option<usize> {
        if (p.x - self.origin.x).abs() + (p.y - self.origin.y).abs() < 6 {
            return None;
        }
        sector(
            (p.x - self.center.x) as f32 / self.scale,
            (p.y - self.center.y) as f32 / self.scale,
            self.count,
        )
    }
    pub fn update(&mut self, p: POINT, paint: &Painter, b: &Bindings) {
        let pick = self.aim(p);
        if pick != self.choice {
            let was = std::mem::replace(&mut self.choice, pick);
            match &mut self.spiral {
                Some(s) => s.choose(paint, &b.wheel, was, pick),
                None => self.draw(paint, b),
            }
        }
    }
    pub fn close(&mut self, b: &Bindings, activate: bool) {
        if !self.active {
            return;
        }
        let choice = self.aim(shell::cursor());
        self.active = false;
        if self.spiral.is_none() || self.back.glass().is_none_or(|g| g.pop_out(self.motion().popover()).is_err()) {
            self.back.hide();
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        if activate {
            if let Some(i) = choice {
                let (label, key) = &b.wheel[i];
                if livepixel::vault::key(key).is_some() {
                    self.request = Some((
                        key.clone(),
                        format!("Radial menu  ·  {}  ·  {}", i + 1, label),
                    ))
                } else {
                    execute(key.clone())
                }
            }
        }
    }
    fn draw(&mut self, paint: &Painter, b: &Bindings) {
        let Some(c) = paint.surface(SIZE, SIZE, self.scale) else {
            return;
        };
        paint_wheel(&c, &b.wheel, self.choice);
        let radius = (SIZE / 2. * self.scale).round() as i32;
        self.shape.sync(self.hwnd, SIZE, SIZE, self.scale);
        let at = POINT {
            x: self.center.x - radius,
            y: self.center.y - radius,
        };
        if c.present(self.hwnd, at) {
            self.back
                .place(self.hwnd, at, (SIZE, SIZE), SIZE / 2., self.scale)
        }
    }
}
fn paint_wheel(c: &Canvas, items: &[(String, String)], pick: Option<usize>) {
    let n = items.len();
    let step = TAU / n as f32;
    c.pill(SIZE, SIZE);
    for (i, (name, action)) in items.iter().enumerate() {
        let theta = i as f32 * step - FRAC_PI_2;
        let x = 160. + theta.cos() * SEAT;
        let y = 160. + theta.sin() * SEAT;
        let active = pick == Some(i);
        if active {
            c.wedge(i, n);
        }
        if n > 1 {
            let (s, a) = (theta - step / 2.).sin_cos();
            c.line(
                160. + a * 75.,
                160. + s * 75.,
                160. + a * 136.,
                160. + s * 136.,
                0x40243546,
                1.,
            );
        }
        let color = if active { ACCENT } else { INK };
        let glyph = livepixel::actions::glyph(action);
        if n > 8 {
            c.icon(glyph, x, y, 22., color)
        } else {
            c.icon(glyph, x, y - 9., 20., color);
            c.text(name, x - 45., y + 13., 90., 11., BOLD, color, true);
        }
    }
    c.lens(103., 103., 114., 114., 57.);
    c.text(
        pick.map(|i| items[i].0.as_str()).unwrap_or("Cancel"),
        109.,
        153.,
        102.,
        12.,
        BOLD,
        INK,
        true,
    );
    c.text("Release", 110., 171., 100., 11., REG, DIM, true);
}
#[cfg(test)]
pub fn fixture(c: &Canvas) {
    let items = include_str!("../LivePixel.shortcuts.txt")
        .lines()
        .filter(|v| v.contains(" = ") && !v.starts_with('#'))
        .skip(1)
        .take(8)
        .filter_map(|line| line.split_once(" = ").map(|(a, b)| (a.into(), b.into())))
        .collect::<Vec<_>>();
    paint_wheel(c, &items, Some(1))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directions() {
        assert_eq!(sector(0., 0., 8), None);
        for n in 1..=16 {
            for i in 0..n {
                let a = i as f32 * TAU / n as f32;
                for radius in [58., 125., 5000.] {
                    assert_eq!(sector(radius * a.sin(), -radius * a.cos(), n), Some(i));
                }
            }
        }
    }
}
