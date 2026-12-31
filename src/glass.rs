//! One material for every LivePixel window. The compositor blurs what is behind (see `backing`), and
//! this adds the lighting of a thick piece of glass: a lit bevel, a refracted edge, sheen and grain.
use std::cell::Cell;
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::HWND,
        Graphics::Gdi::*,
        System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD},
    },
};

thread_local! {
    /// Tint, edge light, dark, solid.
    static MATERIAL:Cell<(u32,u32,bool,bool)>=const{Cell::new((28,72,false,false))};
    static LIVE:Cell<bool>=const{Cell::new(false)};
    static REVISION:Cell<u64>=const{Cell::new(1)};
}
fn personal(name: PCWSTR) -> Option<u32> {
    let (mut value, mut size) = (0u32, 4u32);
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            name,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut _ as _),
            Some(&mut size),
        )
    }
    .is_ok()
    .then_some(value)
}
/// Follow the preferences and the Windows theme, as the taskbar does. True when something changed.
pub fn apply(p: &livepixel::Prefs) -> bool {
    let next = (
        p.opacity as u32,
        p.edge as u32,
        personal(w!("SystemUsesLightTheme")) != Some(1),
        personal(w!("EnableTransparency")) == Some(0),
    );
    let changed = MATERIAL.replace(next) != next;
    if changed {
        REVISION.set(REVISION.get() + 1)
    }
    changed
}
pub fn revision() -> u64 {
    REVISION.get()
}
pub fn live() -> bool {
    LIVE.get()
}
pub fn set_live(on: bool) {
    LIVE.set(on);
    REVISION.set(REVISION.get() + 1)
}
pub fn dark() -> bool {
    MATERIAL.get().2
}
/// What the backdrop needs: dark, tint strength, no transparency.
pub fn material() -> (bool, f32, bool) {
    let (tint, _, dark, solid) = MATERIAL.get();
    (dark, tint as f32 / 100., solid)
}
/// Paint something for a window that is always light, whatever the theme.
pub fn in_light<T>(paint: impl FnOnce() -> T) -> T {
    let kept = MATERIAL.get();
    MATERIAL.set((kept.0, kept.1, false, kept.3));
    let out = paint();
    MATERIAL.set(kept);
    out
}
#[cfg(test)]
pub fn preview(dark: bool, live: bool) {
    MATERIAL.set((28, 72, dark, false));
    set_live(live)
}
/// The opacity that marks a colour with a meaning.
pub const SIGNAL: u32 = 0xfe;
/// Grey with the same lightness. On dark glass the inks turn light and the highlights calm down.
pub fn neutral(color: u32) -> u32 {
    let l = (((color >> 16) & 255) * 77 + ((color >> 8) & 255) * 150 + (color & 255) * 29) >> 8;
    let a = color >> 24;
    if a == SIGNAL {
        // Amber and red mean something and keep their colour; on light glass they are darker.
        let part = |s: u32| ((color >> s) & 255) * if dark() { 100 } else { 62 } / 100;
        return 0xff000000 | (part(16) << 16) | (part(8) << 8) | part(0);
    }
    if !dark() {
        return (a << 24) | (l * 0x010101);
    }
    if l < 128 {
        (a << 24) | ((255 - l * 65 / 100) * 0x010101)
    } else if a == 255 {
        (a << 24) | (l * 0x010101)
    } else {
        ((a * 36 / 100) << 24) | (l * 0x010101)
    }
}
/// A curve that is looked up instead of worked out again for every pixel. Its steps are finer than a pixel can show.
struct Curve {
    from: f32,
    steps: f32,
    points: Vec<f32>,
}
impl Curve {
    const N: usize = 512;
    fn new(from: f32, to: f32, f: impl Fn(f32) -> f32) -> Self {
        let steps = Self::N as f32 / (to - from);
        Self { from, steps, points: (0..Self::N + 2).map(|i| f(from + i as f32 / steps)).collect() }
    }
    /// Beyond its ends it stays as it is there.
    fn at(&self, x: f32) -> f32 {
        let x = ((x - self.from) * self.steps).clamp(0., Self::N as f32);
        let i = x as usize;
        self.points[i] + (self.points[i + 1] - self.points[i]) * (x - i as f32)
    }
}
/// Premultiplied BGRA for a whole piece of glass. `opaque` paints a body for places without a backdrop.
pub fn sheet(w: usize, h: usize, scale: f32, radius: f32, opaque: bool) -> Vec<u32> {
    let (tint, edge, dark, _) = MATERIAL.get();
    let (fw, fh) = (w as f32 / scale, h as f32 / scale);
    let radius = radius.min(fw / 2.).min(fh / 2.);
    let bevel = (fh * 0.34).clamp(6., 15.);
    let edge = edge as f32 / 72.;
    // Light falls from the upper left.
    let (lx, ly) = (-0.53f32, -0.848f32);
    let calm = if dark { 0.55 } else { 1. };
    let (body, body_alpha) = if !opaque {
        // Almost nothing, but enough that Windows sends clicks here.
        (0.5, 1.2 / 255.)
    } else if dark {
        (0.085, 0.80 + tint as f32 * 0.0018)
    } else {
        (0.955, 0.74 + tint as f32 * 0.0024)
    };
    let mut out = vec![0u32; w * h];
    // Never so small a number that the processor needs a hundred times as long for it.
    let gauss = |x: f32, at: f32, width: f32| (-((x - at) / width).powi(2).min(80.)).exp();
    // By the distance from the edge. Further in than that nothing of them is left.
    let inside = bevel * 1.6;
    let rim = Curve::new(-1., 7., |d| edge * (0.82 * gauss(d, 0.7, 0.75) + 0.20 * gauss(d, 3.1, 0.9)));
    let line_below = Curve::new(-1., 7., |d| 0.035 * gauss(d, 1.9, 0.8));
    let band = Curve::new(-1., inside, |d| 0.17 * calm * gauss(d, bevel * 0.62, bevel * 0.24));
    // Both ends of the light's path through the glass shine; the sides stay quiet.
    let glint = Curve::new(0., 1., |facing| 0.30 + 0.70 * facing.powf(1.6));
    // A curved sky reflected in the upper half, and two faint streaks across.
    let sky = Curve::new(0., 1., |up| 0.13 * calm * up.powf(1.35));
    let streaks = Curve::new(0., 1., |x| calm * (0.055 * gauss(x, 0.24, 0.045) + 0.035 * gauss(x, 0.335, 0.018) + 0.03 * gauss(x, 0.80, 0.07)));
    for (j, line) in out.chunks_exact_mut(w).enumerate() {
        let y = (j as f32 + 0.5) / scale;
        let py = y - fh / 2.;
        for (i, px) in line.iter_mut().enumerate() {
            let x = (i as f32 + 0.5) / scale;
            let pxx = x - fw / 2.;
            let (qx, qy) = (pxx.abs() - fw / 2. + radius, py.abs() - fh / 2. + radius);
            let (ox, oy) = (qx.max(0.), qy.max(0.));
            let outside = (ox * ox + oy * oy).sqrt();
            let depth = radius - outside - qx.max(qy).min(0.);
            let cover = (depth * scale + 0.5).clamp(0., 1.);
            if cover <= 0. {
                continue;
            }
            let (mut white, mut black) = (0., 0.);
            if depth < inside {
                // Which way the surface faces near the edge.
                let (nx, ny) = if outside > 0. {
                    (ox / outside * pxx.signum(), oy / outside * py.signum())
                } else if qx > qy {
                    (pxx.signum(), 0.)
                } else {
                    (0., py.signum())
                };
                let facing = nx * lx + ny * ly;
                let t = (1. - depth / bevel).clamp(0., 1.);
                let (lit, shade) = (facing.max(0.), (-facing).max(0.));
                white += rim.at(depth) * glint.at(facing.abs());
                white += t * t * t * (0.07 + 0.26 * lit) * calm;
                white += band.at(depth) * shade;
                black += line_below.at(depth) * (0.4 + 0.6 * shade);
                black += t * t * shade * 0.025
            }
            let bend = pxx / fw * 2.;
            let horizon = fh * (0.46 - 0.10 * bend * bend);
            if y < horizon {
                white += sky.at((horizon - y) / horizon)
            }
            white += streaks.at((x + y * 0.62) / (fw + fh * 0.62));
            // Fine grain keeps wide gradients from showing bands.
            let mut n = (i as u32).wrapping_mul(0x9E37_79B1) ^ (j as u32).wrapping_mul(0x85EB_CA77);
            n = (n ^ (n >> 15)).wrapping_mul(0x2C1B_3C6D);
            let grain = ((n >> 24) as f32 / 255. - 0.5) * 0.022;
            white = (white + grain.max(0.)).clamp(0., 0.96);
            black = (black - grain.min(0.)).clamp(0., 0.5);
            // Body, then shade, then light; each over the one before, premultiplied.
            let (mut c, mut a) = (body * body_alpha, body_alpha);
            c *= 1. - black;
            a = black + a * (1. - black);
            c = white + c * (1. - white);
            a = white + a * (1. - white);
            let q = |v: f32| (v * cover * 255. + 0.5) as u32;
            let (c, a) = (q(c), q(a).max(1));
            let c = c.min(a);
            *px = (a << 24) | (c * 0x010101);
        }
    }
    out
}

#[derive(Default)]
pub struct Shape(Option<(i32, i32, i32)>);
impl Shape {
    pub fn sync(&mut self, hwnd: HWND, width: f32, height: f32, scale: f32) {
        let w = (width * scale).round() as i32;
        let h = (height * scale).round() as i32;
        let d = if w == h {
            w
        } else {
            (RADIUS * 2. * scale).round() as i32
        }
        .min(w)
        .min(h);
        if self.0 == Some((w, h, d)) {
            return;
        }
        unsafe {
            let region = if w == h {
                CreateEllipticRgn(-1, -1, w + 2, h + 2)
            } else {
                CreateRoundRectRgn(-1, -1, w + 2, h + 2, d, d)
            };
            if region.0.is_null() {
                return;
            }
            if SetWindowRgn(hwnd, Some(region), false) == 0 {
                let _ = DeleteObject(region.into());
                return;
            }
            self.0 = Some((w, h, d));
        }
    }
}
pub const RADIUS: f32 = 41.;

pub fn contains(x: f32, y: f32, w: f32, h: f32) -> bool {
    let r = RADIUS.min(w * 0.5).min(h * 0.5);
    let dx = (x - w * 0.5).abs() - (w * 0.5 - r);
    let dy = (y - h * 0.5).abs() - (h * 0.5 - r);
    dx.max(0.).hypot(dy.max(0.)) <= r
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn corners() {
        for (w, h) in [(225., 36.), (339., 36.), (684., 228.), (279., 278.)] {
            for (x, y) in [(1., 1.), (1., h - 1.), (w - 1., 1.), (w - 1., h - 1.)] {
                assert!(!contains(x, y, w, h))
            }
            assert!(contains(w / 2., 1., w, h));
            assert!(contains(w - 1., h / 2., w, h));
        }
    }
}
