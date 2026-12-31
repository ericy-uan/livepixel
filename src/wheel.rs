use crate::{
    draw::*,
    shell,
    shortcuts::{execute, Bindings},
    backing::Way,
    behind::{Behind, Later},
    spiral::{Spin, Spiral},
};
use livepixel::Prefs;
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
    /// Its pictures and what moves them, kept from one time to the next.
    spiral: Option<Spiral>,
    /// The glass and the pictures for the scales of other screens. The pointer goes there and back all the time.
    others: Vec<(f32, crate::backing::Backing, Option<Spiral>)>,
    /// What is behind it, as long as that is not known.
    looking: Option<Later<Behind>>,
    /// Closed, but still fading away.
    fading: bool,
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
            others: vec![],
            looking: None,
            fading: false,
        }
    }

    /// Where it goes around this point, how large and how it moves.
    fn aim_at(&mut self, p: POINT, prefs: &Prefs) -> bool {
        unsafe {
            let monitor = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as _,
                ..Default::default()
            };
            if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return false;
            }
            let (mut dx, mut dy) = (96, 96);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let r = info.rcMonitor;
            self.moves = prefs.motion;
            self.spin = (prefs.motion && prefs.wheel_motion).then(|| Spin::from(prefs));
            let most = ((r.right - r.left).min(r.bottom - r.top) - 4) as f32 / SIZE;
            self.turn_to((dx as f32 / 96. * prefs.wheel_scale as f32 / 100.).min(most));
            let half = (SIZE / 2. * self.scale).ceil() as i32;
            self.center = POINT {
                x: p.x.clamp(r.left + half, r.right - half),
                y: p.y.clamp(r.top + half, r.bottom - half),
            };
            self.origin = p;
        }
        true
    }
    /// Take the glass and the pictures that were made for this scale, if there are any, and keep the others.
    fn turn_to(&mut self, scale: f32) {
        if self.scale == scale {
            return;
        }
        if std::mem::take(&mut self.fading) {
            self.back.hide()
        }
        let (_, back, spiral) = self.others.iter().position(|o| o.0 == scale).map(|i| self.others.swap_remove(i)).unwrap_or_default();
        self.others.push((self.scale, std::mem::replace(&mut self.back, back), std::mem::replace(&mut self.spiral, spiral)));
        self.scale = scale
    }
    /// The screens or the settings are others now. What was made for the ones before may never be needed again.
    pub fn forget(&mut self) {
        self.others.clear()
    }
    /// Its upper left corner on the desktop.
    fn corner(&self) -> POINT {
        let radius = (SIZE / 2. * self.scale).round() as i32;
        POINT { x: self.center.x - radius, y: self.center.y - radius }
    }
    /// Make and paint it for the screen `p` is on before anybody asks for it: that takes longest, and somebody would
    /// have to wait. Not a thing happens when all of it is there already.
    pub fn ready(&mut self, p: POINT, prefs: &Prefs, paint: &Painter, b: &Bindings) {
        if self.active || self.fading || !self.aim_at(p, prefs) {
            return;
        }
        if self.back.ready(self.hwnd, self.corner(), (SIZE, SIZE), SIZE / 2., self.scale) && !self.spiral.as_ref().is_some_and(|s| s.fits(&self.back, &b.wheel, self.scale)) {
            self.spiral = Spiral::new(&self.back, paint, &b.wheel, self.scale)
        }
    }
    pub fn start(&mut self, p: POINT, prefs: &Prefs, paint: &Painter, b: &Bindings) {
        if self.active || !self.aim_at(p, prefs) {
            return;
        }
        unsafe {
            self.count = b.wheel.len();
            self.active = true;
            self.fading = false;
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
        let kept = self.spiral.take();
        self.looking = None;
        if !crate::glass::live() {
            return false;
        }
        let motion = self.motion();
        let at = self.corner();
        // Before anything of the menu is there to be seen. On its way out of the pointer it is so small at first that
        // the answer may come a moment later; without that it is there at once, and in its final colours.
        let area = RECT { left: at.x, top: at.y, right: 2 * self.center.x - at.x, bottom: 2 * self.center.y - at.y };
        let mut behind = None;
        if self.spin.is_some() {
            self.looking = Some(Later::ask(move || Behind::look(area)))
        } else {
            behind = Behind::look(area)
        }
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
        // If what was kept does not do its work any more, all of it is made again.
        for kept in [kept, None] {
            let Some(mut s) = kept.filter(|s| s.fits(&self.back, &b.wheel, self.scale)).or_else(|| Spiral::new(&self.back, paint, &b.wheel, self.scale)) else { return false };
            let set_off = s.start(&self.back, paint, at, self.origin, motion, self.spin).and_then(|_| behind.as_ref().map_or(Ok(()), |b| s.shine(paint, b, None)));
            if set_off.is_ok() {
                self.spiral = Some(s);
                return true;
            }
        }
        false
    }
    /// Still fading away. Call it until it says no.
    pub fn leaving(&mut self, paint: &Painter) -> bool {
        if !self.fading {
            return false;
        }
        self.fading = self.back.glass().is_some_and(|g| matches!(g.tick(std::time::Instant::now()), Ok(Some(_))));
        if !self.fading {
            self.back.hide();
            if let Some(s) = &mut self.spiral {
                let _ = s.rest(paint);
            }
        }
        self.fading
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
        if let Some(answer) = self.looking.as_ref().and_then(Later::get) {
            self.looking = None;
            if let (Some(s), Some(behind)) = (&mut self.spiral, answer) {
                let _ = s.shine(paint, &behind, self.choice);
            }
        }
        let pick = self.aim(p);
        if pick != self.choice {
            let was = std::mem::replace(&mut self.choice, pick);
            match &mut self.spiral {
                Some(s) => s.choose(paint, was, pick),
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
        self.looking = None;
        self.fading = self.spiral.is_some() && self.back.glass().is_some_and(|g| g.pop_out(self.motion().popover()).is_ok());
        if !self.fading {
            self.back.hide()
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
        self.shape.sync(self.hwnd, SIZE, SIZE, self.scale);
        let at = self.corner();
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
/// The actions it comes with.
#[cfg(test)]
pub fn sample() -> Vec<(String, String)> {
    let lines = include_str!("../LivePixel.shortcuts.txt").lines().filter(|v| v.contains(" = ") && !v.starts_with('#'));
    lines.skip(1).take(8).filter_map(|line| line.split_once(" = ").map(|(a, b)| (a.into(), b.into()))).collect()
}
#[cfg(test)]
pub fn fixture(c: &Canvas) {
    paint_wheel(c, &sample(), Some(1))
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
    /// The pointer goes from screen to screen, and what was made for one of them is there when it comes back.
    #[test]
    #[ignore = "Makes a few windows that are not shown"]
    fn it_is_made_once_for_every_screen() {
        crate::ui::outside(|paint, _, _| {
            let b = Bindings::sample(sample());
            let mut w = Wheel::new(unsafe { shell::window(0, 0) }.unwrap());
            let round = |w: &mut Wheel| {
                [100, 80, 120, 80].map(|wheel_scale| {
                    w.ready(POINT { x: 700, y: 700 }, &Prefs { wheel_scale, ..Prefs::default() }, paint, &b);
                    assert!(w.spiral.is_some());
                    w.back.window().unwrap().0
                })
            };
            let first = round(&mut w);
            assert_eq!(first[1], first[3]);
            assert!(first[0] != first[1] && first[1] != first[2] && first[2] != first[0]);
            assert_eq!(round(&mut w), first);
            // Other screens: only the one the pointer is on is still made.
            w.forget();
            let again = round(&mut w);
            assert!(again[1] == first[1] && again[0] != first[0] && again[2] != first[2]);
            unsafe {
                let _ = DestroyWindow(w.hwnd);
            }
        })
    }
    /// Its pictures are kept, and nothing of the last time may be seen on them.
    #[test]
    #[ignore = "Opens the radial menu some 20 times, half a minute"]
    fn it_looks_the_same_every_time() {
        crate::ui::outside(|paint, _, _| {
            let b = Bindings::sample(sample());
            let screen = shell::screens()[0];
            let (near, far) = (POINT { x: screen.center - 300, y: screen.top + 500 }, POINT { x: screen.center + 340, y: screen.top + 640 });
            // Open it, choose something and take a picture when all has come to rest.
            let look = |w: &mut Wheel, p: POINT, prefs: &Prefs, light: f32, picks: &[usize]| {
                w.start(p, prefs, paint, &b);
                let (at, wide) = (w.corner(), (SIZE * w.scale) as i32);
                let area = RECT { left: at.x, top: at.y, right: at.x + wide, bottom: at.y + wide };
                w.looking = Some(Later::ask(move || Some(Behind::plain(area, light))));
                crate::ui::pump(if w.spin.is_some() { 1300 } else { 100 }, &mut || w.update(p, paint, &b));
                for i in picks {
                    let (s, c) = (*i as f32 * TAU / 8. - FRAC_PI_2).sin_cos();
                    let to = POINT { x: w.center.x + (c * SEAT * w.scale) as i32, y: w.center.y + (s * SEAT * w.scale) as i32 };
                    crate::ui::pump(420, &mut || w.update(to, paint, &b));
                }
                let painted = w.spiral.as_ref().expect("on live glass").painted();
                let (area, px) = crate::behind::window_picture(w.back.window().unwrap());
                let mut out = vec![];
                for y in at.y - area.top - 30..at.y - area.top + wide + 30 {
                    let row = (y * (area.right - area.left) + at.x - area.left) as usize;
                    out.extend_from_slice(&px[row - 30..row + wide as usize + 30])
                }
                w.close(&b, false);
                crate::ui::pump(400, &mut || { w.leaving(paint); });
                (wide + 60, out, painted)
            };
            let calm = Prefs { motion: false, ..Prefs::default() };
            let plain = Prefs { wheel_motion: false, ..Prefs::default() };
            let spins = Prefs::default();
            let small = Prefs { wheel_scale: 80, ..Prefs::default() };
            let new = || Wheel::new(unsafe { shell::window(0, 0) }.unwrap());
            let mut kept = new();
            kept.ready(near, &spins, paint, &b);
            look(&mut kept, near, &spins, 1., &[3]);
            for (i, (p, prefs, light, picks)) in [
                (far, &spins, 1., &[][..]),
                (far, &spins, 0., &[2]),
                (near, &small, 1., &[4]),
                (near, &spins, 1., &[1, 7]),
                (far, &small, 0., &[]),
                (near, &calm, 0., &[]),
                (far, &plain, 1., &[5]),
                (near, &spins, 0., &[]),
            ]
            .into_iter()
            .enumerate()
            {
                let (wide, again, first) = look(&mut kept, p, prefs, light, picks);
                let mut other = new();
                let (_, fresh, second) = look(&mut other, p, prefs, light, picks);
                assert_eq!(first, second, "with the same glow");
                assert_eq!(first.1 .1 > 0.5, (light > 0.5) == crate::glass::dark(), "and only where it is needed");
                let worst = again.iter().zip(&fresh).map(|(a, b)| (0..4).map(|k| a[k].abs_diff(b[k])).max().unwrap()).max().unwrap();
                let off = again.iter().zip(&fresh).filter(|(a, b)| a != b).count();
                let full = again.iter().filter(|p| p[3] > 0).count();
                println!("{i}: at most {worst} apart, in {off} of {full} pixels");
                if let Some(to) = std::env::var_os("PICTURES") {
                    let area = RECT { left: 0, top: 0, right: wide, bottom: wide };
                    for (name, px) in [("again", again), ("fresh", fresh)] {
                        crate::behind::keep(area, px, &format!("{}\\menu-{i}-{name}.bmp", to.to_string_lossy()))
                    }
                }
                assert!(full > 100_000 && worst < 6, "something is left of the last time");
                unsafe {
                    let _ = DestroyWindow(other.hwnd);
                }
            }
            unsafe {
                let _ = DestroyWindow(kept.hwnd);
            }
        })
    }
}
