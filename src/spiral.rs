//! The radial menu on live glass: it bounces out of the pointer, its actions spiral outwards and settle in a ring.
//! Everything here is set off once and then moved by the compositor, at the rate of the screen.
use crate::{
    backing::{gfx, picture, repaint, Backing},
    behind::{need, Behind},
    draw::*,
    wheel::{SEAT, SIZE},
};
use livepixel::Prefs;
use livepixel_compose::{
    glass::{fade, go, scale as zoom, span},
    Layer,
};
use livepixel_motion::{Motion, Spring};
use std::{
    f32::consts::{FRAC_PI_2, PI, TAU},
    time::Duration,
};
use windows::{
    core::{h, Interface, Result},
    UI::Composition::*,
    Win32::Foundation::*,
};
use windows_numerics::Vector3;

/// The room of one action, in the menu's own units.
const BOX: (f32, f32) = (106., 80.);
const HUB: f32 = 118.;

/// How it opens, from the settings.
#[derive(Clone, Copy, Debug)]
pub struct Spin {
    /// How far round the actions come. Negative is against the clock.
    turn: f32,
    speed: f32,
    /// How much the bounce is held back: 1 is none.
    calm: f32,
    /// From the first action to the last, in seconds.
    gap: f32,
}
impl From<&Prefs> for Spin {
    fn from(p: &Prefs) -> Self {
        let turn = (p.wheel_turn as f32).to_radians();
        let b = p.wheel_bounce as f32 / 100.;
        Self {
            turn: if p.wheel_reverse { -turn } else { turn },
            speed: p.wheel_speed as f32 / 100.,
            calm: if b <= 0.5 { 1. - 0.8 * b } else { 0.7 - 0.2 * b },
            gap: p.wheel_gap as f32 / 1000. / (p.wheel_speed as f32 / 100.),
        }
    }
}
impl Spin {
    fn spring(&self, omega: f32, calm: f32) -> Spring {
        Spring::new(omega * self.speed, calm.clamp(0.45, 1.))
    }
    fn out(&self) -> Spring {
        self.spring(15.5, self.calm)
    }
    /// The glass under it all. It bounces a little less.
    pub fn glass(&self) -> Spring {
        self.spring(16.5, (self.calm + 0.06).max(0.62))
    }
    /// How long one action is on its way. A long turn needs longer to come to rest.
    fn time(&self) -> f32 {
        (0.78 + 0.08 * (self.turn.abs() / 3.6 - 1.).max(0.)) / self.speed
    }
    fn after(&self, ms: f32) -> Duration {
        Duration::from_secs_f32(ms / 1000. / self.speed)
    }
}
/// Where an action is `t` seconds after it set out from `start` (from the middle of the menu) for its place at `angle`.
fn path(spin: &Spin, start: (f32, f32), angle: f32, t: f32) -> (f32, f32) {
    let far = spin.out().sample(0., 0., 1., t).0;
    // The turn never swings back, only the distance does.
    let round = spin.spring(10.5, 1.).sample(0., 0., 1., t).0;
    let (s, c) = (angle - spin.turn * (1. - round)).sin_cos();
    let rest = 1. - round;
    (start.0 * rest + c * SEAT * far, start.1 * rest + s * SEAT * far)
}
pub struct Spiral {
    root: ContainerVisual,
    items: Vec<(Layer, f32)>,
    wedge: Layer,
    hub: Layer,
    _lines: Layer,
    _light: Layer,
    scale: f32,
    hub_glow: f32,
    turn: f32,
    motion: Motion,
}
fn seat(i: usize, n: usize) -> f32 {
    i as f32 * TAU / n as f32 - FRAC_PI_2
}
fn item(paint: &Painter, scale: f32, (name, action): &(String, String), n: usize, active: bool, glow_by: f32) -> Option<(u32, u32, Vec<u8>)> {
    let c = paint.surface(BOX.0, BOX.1, scale)?;
    let (x, y) = (BOX.0 / 2., BOX.1 / 2.);
    let color = INK;
    let glyph = livepixel::actions::glyph(action);
    if n > 8 {
        c.icon(glyph, x, y, 22., color)
    } else {
        c.icon(glyph, x, y - 9., 20., color);
        c.text(name, x - 45., y + 13., 90., 11., BOLD, color, true);
    }
    // The light under a chosen one takes away contrast.
    Some(c.lit(if active { (glow_by * 1.3).min(1.) } else { glow_by }))
}
fn hub(paint: &Painter, scale: f32, name: &str, by: f32) -> Option<(u32, u32, Vec<u8>)> {
    let words = paint.surface(HUB, HUB, scale)?;
    words.text(name, 8., 52., HUB - 16., 12., BOLD, INK, true);
    words.text("Release", 9., 70., HUB - 18., 11., REG, DIM, true);
    let mut top = words.lit(by);
    let c = paint.surface(HUB, HUB, scale)?;
    c.lens(2., 2., 114., 114., 57.);
    let below = c.pixels();
    // Words over the lens; both are premultiplied.
    for (t, b) in top.2.chunks_exact_mut(4).zip(below.2.chunks_exact(4)) {
        let rest = 255 - t[3] as u32;
        for k in 0..4 {
            t[k] = (t[k] as u32 + (b[k] as u32 * rest + 127) / 255).min(255) as u8
        }
    }
    Some(top)
}
impl Spiral {
    /// Set it off; without `spin` it is there at once.
    /// `at` is the menu's upper left corner and `from` the pointer, both on the desktop.
    #[allow(clippy::too_many_arguments)]
    pub fn start(back: &Backing, paint: &Painter, items: &[(String, String)], at: POINT, from: POINT, scale: f32, behind: Option<&Behind>, motion: Motion, spin: Option<Spin>) -> Option<Self> {
        let (gfx, glass) = (gfx()?, back.glass()?);
        let n = items.len();
        let middle = SIZE / 2. * scale;
        let desk = (at.x as f32 + middle, at.y as f32 + middle);
        let dark = crate::glass::dark();
        let wants = |x: f32, y: f32, reach: f32| behind.map_or(0., |b| need(b.at(desk.0 + x, desk.1 + y, reach * scale), dark));
        let light = {
            let c = paint.surface(SIZE, SIZE, scale)?;
            c.pill(SIZE, SIZE);
            c.pixels()
        };
        let lines = {
            let c = paint.surface(SIZE, SIZE, scale)?;
            for i in 0..if n > 1 { n } else { 0 } {
                let (s, a) = (seat(i, n) - PI / n as f32).sin_cos();
                c.line(160. + a * 75., 160. + s * 75., 160. + a * 136., 160. + s * 136., 0x40243546, 1.);
            }
            c.pixels()
        };
        let wedge = {
            let c = paint.surface(SIZE, SIZE, scale)?;
            c.wedge(0, n);
            c.pixels()
        };
        let hub_glow = wants(0., 0., 50.);
        let start = ((from.x as f32 - desk.0), (from.y as f32 - desk.1));
        let made = (|| -> Result<Self> {
            let root = gfx.compositor.CreateContainerVisual()?;
            let origin = back.origin();
            root.SetOffset(Vector3 { X: (at.x - origin.0) as f32, Y: (at.y - origin.1) as f32, Z: 0. })?;
            let whole = Vector3 { X: middle, Y: middle, Z: 0. };
            let kids = root.Children()?;
            let light = picture(&gfx, &light)?;
            light.stretch()?;
            glass.follow(&light.visual.cast()?)?;
            let lines = picture(&gfx, &lines)?;
            let wedge = picture(&gfx, &wedge)?;
            for l in [&lines, &wedge] {
                l.visual.SetCenterPoint(whole)?;
                l.visual.SetOpacity(0.)?;
                kids.InsertAtTop(&l.visual)?;
            }
            let hub = picture(&gfx, &hub(paint, scale, "Cancel", hub_glow).ok_or_else(windows::core::Error::empty)?)?;
            let mut seats = vec![];
            for (i, it) in items.iter().enumerate() {
                let angle = seat(i, n);
                let by = wants(angle.cos() * SEAT * scale, angle.sin() * SEAT * scale, 46.);
                let l = picture(&gfx, &item(paint, scale, it, n, false, by).ok_or_else(windows::core::Error::empty)?)?;
                kids.InsertAtTop(&l.visual)?;
                seats.push((l, by));
            }
            kids.InsertAtTop(&hub.visual)?;
            let all = glass.content.Children()?;
            all.RemoveAll()?;
            all.InsertAtTop(&light.visual)?;
            all.InsertAtTop(&root)?;
            let me = Self { root, items: seats, wedge, hub, _lines: lines, _light: light, scale, hub_glow, turn: 0., motion };
            me.go((start.0 / scale, start.1 / scale), spin)?;
            Ok(me)
        })();
        made.ok()
    }
    fn go(&self, start: (f32, f32), spin: Option<Spin>) -> Result<()> {
        let c = self.root.Compositor()?;
        let n = self.items.len();
        let straight = c.CreateLinearEasingFunction()?;
        let middle = SIZE / 2.;
        // The top left corner of a picture whose middle is at (x, y) from the middle of the menu, on whole pixels.
        let corner = |(x, y): (f32, f32), size: (f32, f32), end: bool| {
            let p = |v: f32, s: f32| {
                let v = (middle + v - s / 2.) * self.scale;
                if end { v.round() } else { v }
            };
            Vector3 { X: p(x, size.0), Y: p(y, size.1), Z: 0. }
        };
        let half = |size: (f32, f32)| Vector3 { X: size.0 * self.scale / 2., Y: size.1 * self.scale / 2., Z: 0. };
        self.hub.visual.SetCenterPoint(half((HUB, HUB)))?;
        for (l, _) in &self.items {
            l.visual.SetCenterPoint(half(BOX))?;
        }
        let ring = |i: usize| {
            let (s, c) = seat(i, n).sin_cos();
            (c * SEAT, s * SEAT)
        };
        let Some(spin) = spin else {
            self.hub.visual.SetOffset(corner((0., 0.), (HUB, HUB), true))?;
            self._lines.visual.SetOpacity(1.)?;
            for (i, (l, _)) in self.items.iter().enumerate() {
                l.visual.SetOffset(corner(ring(i), BOX, true))?;
            }
            return Ok(());
        };
        let quick = spin.after(110.);
        let time = spin.time();
        let steps = ((time * 92.) as usize).clamp(48, 180);
        for (i, (l, _)) in self.items.iter().enumerate() {
            let a = c.CreateVector3KeyFrameAnimation()?;
            for k in 0..=steps {
                let f = k as f32 / steps as f32;
                let last = k == steps;
                let at = if last { ring(i) } else { path(&spin, start, seat(i, n), f * time) };
                a.InsertKeyFrameWithEasingFunction(f, corner(at, BOX, last), &straight)?;
            }
            a.SetDuration(span(Duration::from_secs_f32(time)))?;
            // One after the other: that makes arms out of the ring.
            let wait = Duration::from_secs_f32(spin.gap * i as f32 / n.max(1) as f32);
            a.SetDelayTime(span(wait))?;
            a.SetDelayBehavior(AnimationDelayBehavior::SetInitialValueBeforeDelay)?;
            l.visual.StartAnimation(h!("Offset"), &a)?;
            zoom(&l.visual, Some(0.15), 1., Some(spin.out()), wait)?;
            fade(&l.visual, Some(0.), 1., quick, wait)?;
        }
        let from = corner(start, (HUB, HUB), false);
        let to = corner((0., 0.), (HUB, HUB), true);
        let glide = Some(spin.spring(17., spin.calm + 0.2));
        go(&self.hub.visual, h!("Offset.X"), Some(from.X), to.X, glide, Duration::ZERO)?;
        go(&self.hub.visual, h!("Offset.Y"), Some(from.Y), to.Y, glide, Duration::ZERO)?;
        zoom(&self.hub.visual, Some(0.25), 1., Some(spin.spring(18., 1. - 1.25 * (1. - spin.calm))), Duration::ZERO)?;
        fade(&self.hub.visual, Some(0.), 1., quick, Duration::ZERO)?;
        // The lines between them turn into place behind the actions.
        let late = spin.after(170.);
        let back = -(21. * spin.turn).clamp(-180., 180.);
        go(&self._lines.visual, h!("RotationAngleInDegrees"), Some(back), 0., Some(spin.spring(15., spin.calm + 0.18)), late)?;
        fade(&self._lines.visual, Some(0.), 1., spin.after(220.), late)
    }
    /// Another action is chosen, or none. The light glides there the short way round.
    pub fn choose(&mut self, paint: &Painter, items: &[(String, String)], was: Option<usize>, now: Option<usize>) {
        let n = items.len();
        let _ = (|| -> Result<()> {
            for (i, on) in [(was, false), (now, true)].into_iter().filter_map(|(i, on)| i.map(|i| (i, on))) {
                let Some((l, by)) = self.items.get(i) else { continue };
                if let Some(px) = item(paint, self.scale, &items[i], n, on, *by) {
                    repaint(l, &px)?;
                }
                zoom(&l.visual, None, if on { 1.1 } else { 1. }, self.motion.follow(), Duration::ZERO)?;
            }
            let name = now.map_or("Cancel", |i| items[i].0.as_str());
            if let Some(px) = hub(paint, self.scale, name, self.hub_glow) {
                repaint(&self.hub, &px)?;
            }
            let v = &self.wedge.visual;
            let Some(i) = now else {
                return fade(v, None, 0., self.motion.content_out(), Duration::ZERO);
            };
            let to = i as f32 * 360. / n as f32;
            self.turn += (to - self.turn + 180.).rem_euclid(360.) - 180.;
            go(v, h!("RotationAngleInDegrees"), None, self.turn, if was.is_some() { self.motion.follow() } else { None }, Duration::ZERO)?;
            fade(v, None, 1., self.motion.content_out(), Duration::ZERO)
        })();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn spin(turn: u16, reverse: bool, speed: u16, bounce: u8) -> Spin {
        Spin::from(&Prefs { wheel_turn: turn, wheel_reverse: reverse, wheel_speed: speed, wheel_bounce: bounce, ..Prefs::default() })
    }
    fn peak(s: &Spin) -> f32 {
        let far = |i: i32| {
            let p = path(s, (0., 0.), 0., i as f32 / 500.);
            p.0.hypot(p.1) / SEAT
        };
        (0..1000).map(far).fold(0., f32::max)
    }
    #[test]
    fn it_leaves_the_pointer_and_ends_in_the_ring() {
        for turn in [0, 205, 540] {
            for speed in [50, 100, 200] {
                for bounce in [0, 25, 50, 100] {
                    let s = spin(turn, bounce == 25, speed, bounce);
                    for (i, start) in [(0usize, (0f32, 0f32)), (3, (40., -90.)), (7, (-60., 10.))] {
                        let angle = seat(i, 8);
                        let p = path(&s, start, angle, 0.);
                        assert!((p.0 - start.0).hypot(p.1 - start.1) < 0.01, "from the pointer");
                        let p = path(&s, start, angle, s.time());
                        let end = (angle.cos() * SEAT, angle.sin() * SEAT);
                        assert!((p.0 - end.0).hypot(p.1 - end.1) < 1.5, "{s:?} {p:?} {end:?}");
                    }
                }
            }
        }
    }
    #[test]
    fn it_turns_outwards_and_bounces_once() {
        let s = Spin::from(&Prefs::default());
        let far = |t: f32| {
            let p = path(&s, (0., 0.), 0., t);
            p.0.hypot(p.1)
        };
        let most = peak(&s);
        assert!((1.04..1.14).contains(&most), "{most}");
        assert!(far(0.05) < far(0.1) && far(0.1) < far(0.15));
        // Names stay on the glass even then.
        assert!(most * SEAT + BOX.0 / 2. < SIZE / 2. * 1.08);
    }
    #[test]
    fn the_settings_change_it() {
        assert!(peak(&spin(205, false, 100, 0)) < 1.001, "no bounce");
        let most = peak(&spin(205, false, 100, 100));
        assert!((1.14..1.2).contains(&most), "{most}");
        // Straight out without a turn, and the two directions mirror each other.
        let at = |s: Spin| path(&s, (0., 0.), 0., 0.1);
        assert!(at(spin(0, false, 100, 50)).1.abs() < 0.01);
        let (a, b) = (at(spin(205, false, 100, 50)), at(spin(205, true, 100, 50)));
        assert!((a.0 - b.0).abs() < 0.01 && (a.1 + b.1).abs() < 0.01 && a.1.abs() > 1.);
        // Twice as fast is the same way in half the time.
        let (a, b) = (path(&spin(205, false, 100, 50), (0., 0.), 1., 0.2), path(&spin(205, false, 200, 50), (0., 0.), 1., 0.1));
        assert!((a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01);
    }
}
