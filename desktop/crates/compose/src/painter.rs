//! A small vocabulary for drawing interface: rounded boxes, text, icons, rings, charts.
//! All coordinates are device-independent pixels.
use crate::gfx::Gfx;
use livepixel_shapes::color::Color;
use livepixel_shapes::curve::{blend, smooth, Plot};
use livepixel_shapes::{rect, Rect};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use windows::core::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows_numerics::{Matrix3x2, Vector2};

const ICONS: &str = "Segoe Fluent Icons";
const ICONS_FALLBACK: &str = "Segoe MDL2 Assets";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub size: f32,
    pub weight: u16,
    pub align: Align,
    pub color: Color,
    /// Break into lines instead of ending with an ellipsis.
    pub wrap: bool,
}

type Key = (u32, u16, Align, bool, bool);

/// Fonts; the same for every device.
pub struct Shared {
    dwrite: IDWriteFactory,
    formats: RefCell<HashMap<Key, IDWriteTextFormat>>,
    family: RefCell<(HSTRING, HSTRING)>,
    /// The language of the texts. It decides which typeface stands in for signs that the chosen one does not have.
    locale: RefCell<HSTRING>,
    round: ID2D1StrokeStyle,
    /// Figures of equal width, so clocks and percentages do not wobble.
    tabular: IDWriteTypography,
    widths: RefCell<Widths>,
    /// Counts up when the same text looks different from now on.
    turn: Cell<u32>,
    /// Texts that did not fit where they were drawn, once somebody asked for them.
    cut: RefCell<Option<std::collections::BTreeSet<String>>>,
}

/// The size of a line of text, by its text, size and weight.
type Widths = HashMap<(String, u32, u16), (f32, f32)>;

impl Shared {
    pub(crate) fn new(factory: &ID2D1Factory1) -> Result<Self> {
        unsafe {
            let cap = D2D1_STROKE_STYLE_PROPERTIES { startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, lineJoin: D2D1_LINE_JOIN_ROUND, miterLimit: 1.0, ..Default::default() };
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let tabular = dwrite.CreateTypography()?;
            tabular.AddFontFeature(DWRITE_FONT_FEATURE { nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, parameter: 1 })?;
            Ok(Self {
                dwrite,
                tabular,
                widths: Default::default(),
                turn: Default::default(),
                cut: Default::default(),
                formats: Default::default(),
                family: RefCell::new(("Segoe UI Variable Text".into(), "Segoe UI Variable Display".into())),
                locale: Default::default(),
                round: factory.cast::<ID2D1Factory>()?.CreateStrokeStyle(&cap, None)?,
            })
        }
    }
    /// Empty name: the system's own typeface.
    pub fn set_family(&self, name: &str) {
        let sys = name.is_empty() || !self.has_family(name);
        *self.family.borrow_mut() = if sys { ("Segoe UI Variable Text".into(), "Segoe UI Variable Display".into()) } else { (name.into(), name.into()) };
        self.forget();
    }
    fn forget(&self) {
        self.formats.borrow_mut().clear();
        self.widths.borrow_mut().clear();
        self.turn.set(self.turn.get() + 1);
    }
    /// Texts that were drawn since the last call and had to be cut. Nothing is collected before the first one.
    pub fn cut(&self) -> Vec<String> {
        self.cut.replace(Some(Default::default())).into_iter().flatten().collect()
    }
    /// A tag such as `ja-JP`.
    pub fn set_locale(&self, tag: &str) {
        if *self.locale.borrow() != tag {
            *self.locale.borrow_mut() = tag.into();
            self.forget();
        }
    }
    pub fn has_family(&self, name: &str) -> bool {
        unsafe {
            let mut c = None;
            let (mut i, mut ok) = (0, BOOL(0));
            self.dwrite.GetSystemFontCollection(&mut c, false).is_ok() && c.is_some_and(|c: IDWriteFontCollection| c.FindFamilyName(&HSTRING::from(name), &mut i, &mut ok).is_ok()) && ok.as_bool()
        }
    }
    fn format(&self, size: f32, weight: u16, align: Align, wrap: bool, icon: bool) -> Result<IDWriteTextFormat> {
        let key = ((size * 100.0) as u32, weight, align, wrap, icon);
        if let Some(f) = self.formats.borrow().get(&key) {
            return Ok(f.clone());
        }
        unsafe {
            let fam = self.family.borrow();
            let name = if icon {
                HSTRING::from(if self.has_family(ICONS) { ICONS } else { ICONS_FALLBACK })
            } else if size >= 18.0 {
                fam.1.clone()
            } else {
                fam.0.clone()
            };
            let f = self.dwrite.CreateTextFormat(&name, None, DWRITE_FONT_WEIGHT(weight as i32), DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, &*self.locale.borrow())?;
            f.SetTextAlignment(match align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            f.SetParagraphAlignment(if wrap { DWRITE_PARAGRAPH_ALIGNMENT_NEAR } else { DWRITE_PARAGRAPH_ALIGNMENT_CENTER })?;
            f.SetWordWrapping(if wrap { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP })?;
            if !icon {
                let dots = self.dwrite.CreateEllipsisTrimmingSign(&f)?;
                f.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() }, &dots)?;
            }
            self.formats.borrow_mut().insert(key, f.clone());
            Ok(f)
        }
    }
    fn layout(&self, text: &str, size: f32, weight: u16, wrap: Option<f32>) -> Result<IDWriteTextLayout> {
        unsafe {
            let f = self.format(size, weight, Align::Left, wrap.is_some(), false)?;
            let l = self.dwrite.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(), &f, wrap.unwrap_or(1e5), 1e5)?;
            l.SetTypography(&self.tabular, DWRITE_TEXT_RANGE { startPosition: 0, length: u32::MAX })?;
            Ok(l)
        }
    }
    /// Width and height of one line, or of a wrapped paragraph.
    pub fn measure(&self, text: &str, size: f32, weight: u16, wrap: Option<f32>) -> (f32, f32) {
        let key = (text.to_string(), (size * 100.0) as u32, weight);
        if let Some(m) = self.widths.borrow().get(&key).filter(|_| wrap.is_none()) {
            return *m;
        }
        let mut m = DWRITE_TEXT_METRICS::default();
        let Ok(()) = self.layout(text, size, weight, wrap).and_then(|l| unsafe { l.GetMetrics(&mut m) }) else { return (0.0, 0.0) };
        let out = (m.widthIncludingTrailingWhitespace, m.height);
        if wrap.is_none() {
            let mut w = self.widths.borrow_mut();
            if w.len() > 2000 {
                w.clear();
            }
            w.insert(key, out);
        }
        out
    }
    /// Which character is at `x`.
    pub fn char_at(&self, text: &str, size: f32, weight: u16, x: f32) -> usize {
        unsafe {
            let (mut trail, mut inside, mut m) = (BOOL(0), BOOL(0), DWRITE_HIT_TEST_METRICS::default());
            let Ok(l) = self.layout(text, size, weight, None) else { return 0 };
            if l.HitTestPoint(x, 1.0, &mut trail, &mut inside, &mut m).is_err() {
                return 0;
            }
            let u16s = m.textPosition as usize + if trail.as_bool() { m.length as usize } else { 0 };
            let mut n = 0;
            text.chars()
                .take_while(|c| {
                    n += c.len_utf16();
                    n <= u16s
                })
                .count()
        }
    }
}

/// An image in main memory; uploaded once per device.
pub struct Bitmap {
    pub w: u32,
    pub h: u32,
    /// Premultiplied BGRA.
    pub bgra: Vec<u8>,
    gpu: RefCell<Option<(u64, ID2D1Bitmap1)>>,
    /// No other one has this number.
    id: u64,
}

impl Bitmap {
    pub fn new(w: u32, h: u32, bgra: Vec<u8>) -> Rc<Bitmap> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        assert_eq!(bgra.len(), (w * h * 4) as usize);
        Rc::new(Bitmap { w, h, bgra, gpu: RefCell::new(None), id: NEXT.fetch_add(1, Ordering::Relaxed) })
    }
}

pub struct Painter<'a> {
    dc: &'a ID2D1DeviceContext,
    gfx: &'a Gfx,
    base: Matrix3x2,
    pub scale: f32,
    pub size: (f32, f32),
    /// What can be seen of the area; anything outside is not worth drawing.
    seen: Rect,
    clips: Vec<Rect>,
    /// Makes one of the pictures that are kept.
    making: bool,
    /// Nothing is painted, only noted down.
    notes: Option<&'a RefCell<DefaultHasher>>,
}

/// To tell whether two are the same.
fn bits(a: Rect) -> [u32; 4] {
    [a.x, a.y, a.w, a.h].map(f32::to_bits)
}
/// The same for colours.
pub fn shade(c: Color) -> [u32; 4] {
    [c.r, c.g, c.b, c.a].map(f32::to_bits)
}
/// A place in whole pixels, and in this many parts of one what is left over. Letters stand on quarters of a pixel, so
/// if it were much less exact than that, now and then one would end up on another.
const PARTS: i32 = 1024;
fn split(v: f32) -> (i32, i32) {
    let n = (v * PARTS as f32).round() as i32;
    (n.div_euclid(PARTS), n.rem_euclid(PARTS))
}
const STILL: Matrix3x2 = Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: 0.0, M32: 0.0 };

fn c(v: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: v.r, g: v.g, b: v.b, a: v.a }
}
fn r(v: Rect) -> D2D_RECT_F {
    D2D_RECT_F { left: v.x, top: v.y, right: v.right(), bottom: v.bottom() }
}
fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

impl<'a> Painter<'a> {
    pub(crate) fn new(dc: &'a ID2D1DeviceContext, gfx: &'a Gfx, base: Matrix3x2, scale: f32, size: (f32, f32)) -> Self {
        unsafe {
            dc.SetTransform(&base);
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        }
        Self { dc, gfx, base, scale, size, seen: rect(0.0, 0.0, size.0, size.1), clips: vec![], making: false, notes: None }
    }
    /// What `draw` would paint, as a number. `dc` is not used.
    pub(crate) fn looks(dc: &ID2D1DeviceContext, gfx: &Gfx, scale: f32, size: (f32, f32), draw: impl FnOnce(&mut Painter)) -> u64 {
        let notes = RefCell::new(DefaultHasher::new());
        (gfx.shared.turn.get(), [scale, size.0, size.1].map(f32::to_bits)).hash(&mut *notes.borrow_mut());
        let base = Matrix3x2 { M11: scale, M22: scale, ..STILL };
        draw(&mut Painter { dc, gfx, base, scale, size, seen: rect(0.0, 0.0, size.0, size.1), clips: vec![], making: false, notes: Some(&notes) });
        let n = notes.borrow().finish();
        n
    }
    /// Whether this only had to be noted down.
    fn noted<T: Hash>(&self, what: impl FnOnce() -> T) -> bool {
        let Some(n) = self.notes else { return false };
        ([self.base.M31, self.base.M32].map(f32::to_bits), what()).hash(&mut *n.borrow_mut());
        true
    }
    /// Draw something whose looks depend on `what` alone, or put its picture there when it was drawn before. `a` is
    /// all the room it takes.
    pub fn keep(&self, what: impl Hash, a: Rect, draw: impl Fn(&Painter)) {
        if !self.sees(a) || self.noted(|| (&what, bits(a))) {
            return;
        }
        if self.making {
            return draw(self);
        }
        let k = self.scale;
        // Where the same is left over of a pixel it looks the same.
        let ((x, dx), (y, dy)) = (split(self.base.M31 + a.x * k), split(self.base.M32 + a.y * k));
        let (rx, ry) = (dx as f32 / PARTS as f32, dy as f32 / PARTS as f32);
        let size = ((rx + a.w * k).ceil().max(1.0) as u32, (ry + a.h * k).ceil().max(1.0) as u32);
        let mut key = DefaultHasher::new();
        (&what, dx, dy, size, k.to_bits(), self.gfx.shared.turn.get()).hash(&mut key);
        let found = self.gfx.kept.find(self.gfx, key.finish(), size, |dc, at| {
            let base = Matrix3x2 { M11: k, M22: k, M31: at.0 as f32 + rx - a.x * k, M32: at.1 as f32 + ry - a.y * k, ..STILL };
            let mut p = Painter::new(dc, self.gfx, base, k, self.size);
            (p.making, p.seen) = (true, a);
            draw(&p)
        });
        let Some((sheet, at)) = found else { return draw(self) };
        self.show(&sheet, (x as f32, y as f32), (size.0 as f32, size.1 as f32), (at.0 as f32, at.1 as f32));
    }
    /// Put part of a picture somewhere, pixel by pixel.
    fn show(&self, img: &ID2D1Bitmap1, to: (f32, f32), size: (f32, f32), from: (f32, f32)) {
        let area = |at: (f32, f32)| D2D_RECT_F { left: at.0, top: at.1, right: at.0 + size.0, bottom: at.1 + size.1 };
        unsafe {
            self.dc.SetTransform(&STILL);
            self.dc.DrawBitmap(img, Some(&area(to)), 1.0, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, Some(&area(from)), None);
            self.dc.SetTransform(&self.base);
        }
    }
    pub fn shared(&self) -> &'a Shared {
        &self.gfx.shared
    }
    pub fn area(&self) -> Rect {
        rect(0.0, 0.0, self.size.0, self.size.1)
    }
    /// Whether any of `a` shows.
    pub fn sees(&self, a: Rect) -> bool {
        a.x < self.seen.right() && a.right() > self.seen.x && a.y < self.seen.bottom() && a.bottom() > self.seen.y
    }
    fn brush(&self, col: Color) -> Option<ID2D1SolidColorBrush> {
        unsafe { self.dc.CreateSolidColorBrush(&c(col), None).ok() }
    }
    fn gradient(&self, stops: &[(f32, Color)], a: (f32, f32), b: (f32, f32)) -> Option<ID2D1LinearGradientBrush> {
        unsafe {
            let s: Vec<_> = stops.iter().map(|s| D2D1_GRADIENT_STOP { position: s.0, color: c(s.1) }).collect();
            let col = self.dc.cast::<ID2D1RenderTarget>().ok()?.CreateGradientStopCollection(&s, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP).ok()?;
            self.dc.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: v2(a.0, a.1), endPoint: v2(b.0, b.1) }, None, &col).ok()
        }
    }
    pub fn fill(&self, a: Rect, radius: f32, col: Color) {
        if col.a <= 0.0 || a.w <= 0.0 || a.h <= 0.0 || !self.sees(a) || self.noted(|| ("fill", bits(a), radius.to_bits(), shade(col))) {
            return;
        }
        let q = radius.min(a.w / 2.0).min(a.h / 2.0);
        if let Some(b) = self.brush(col) {
            unsafe { self.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r(a), radiusX: q, radiusY: q }, &b) }
        }
    }
    pub fn fill_gradient(&self, a: Rect, radius: f32, stops: &[(f32, Color)], horizontal: bool) {
        if self.noted(|| ("gradient", bits(a), radius.to_bits(), stops.iter().map(|s| (s.0.to_bits(), shade(s.1))).collect::<Vec<_>>(), horizontal)) {
            return;
        }
        let q = radius.min(a.w / 2.0).min(a.h / 2.0);
        let end = if horizontal { (a.right(), a.y) } else { (a.x, a.bottom()) };
        if let Some(b) = self.gradient(stops, (a.x, a.y), end) {
            unsafe { self.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r(a), radiusX: q, radiusY: q }, &b) }
        }
    }
    pub fn stroke(&self, a: Rect, radius: f32, width: f32, col: Color) {
        if self.noted(|| ("stroke", bits(a), [radius, width].map(f32::to_bits), shade(col))) {
            return;
        }
        let a = a.inset(width / 2.0, width / 2.0);
        let q = (radius - width / 2.0).max(0.0).min(a.w / 2.0).min(a.h / 2.0);
        if let Some(b) = self.brush(col) {
            unsafe { self.dc.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r(a), radiusX: q, radiusY: q }, &b, width, None) }
        }
    }
    pub fn circle(&self, x: f32, y: f32, radius: f32, col: Color) {
        if self.noted(|| ("circle", [x, y, radius].map(f32::to_bits), shade(col))) {
            return;
        }
        if let Some(b) = self.brush(col) {
            unsafe { self.dc.FillEllipse(&D2D1_ELLIPSE { point: v2(x, y), radiusX: radius, radiusY: radius }, &b) }
        }
    }
    fn path(&self, build: impl FnOnce(&ID2D1GeometrySink)) -> Option<ID2D1PathGeometry1> {
        unsafe {
            let g = self.gfx.factory.CreatePathGeometry().ok()?;
            let s = g.Open().ok()?;
            build(&s);
            s.Close().ok()?;
            Some(g)
        }
    }
    /// An arc from twelve o'clock, clockwise; `from` and `to` in 0..=1.
    #[allow(clippy::too_many_arguments)]
    pub fn arc(&self, x: f32, y: f32, radius: f32, width: f32, from: f32, to: f32, col: Color) {
        let len = (to - from).clamp(0.0, 1.0);
        if len <= 0.002 || self.noted(|| ("arc", [x, y, radius, width, from, to].map(f32::to_bits), shade(col))) {
            return;
        }
        if len >= 0.999 {
            if let Some(b) = self.brush(col) {
                unsafe { self.dc.DrawEllipse(&D2D1_ELLIPSE { point: v2(x, y), radiusX: radius, radiusY: radius }, &b, width, None) }
            }
            return;
        }
        let at = |t: f32| {
            let (s, c) = (t * std::f32::consts::TAU).sin_cos();
            v2(x + radius * s, y - radius * c)
        };
        let g = self.path(|s| unsafe {
            s.BeginFigure(at(from), D2D1_FIGURE_BEGIN_HOLLOW);
            s.AddArc(&D2D1_ARC_SEGMENT {
                point: at(from + len),
                size: D2D_SIZE_F { width: radius, height: radius },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: if len > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
            });
            s.EndFigure(D2D1_FIGURE_END_OPEN);
        });
        if let (Some(g), Some(b)) = (g, self.brush(col)) {
            unsafe { self.dc.DrawGeometry(&g, &b, width, &self.gfx.shared.round) }
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub fn ring(&self, x: f32, y: f32, radius: f32, width: f32, value: f32, col: Color, track: Color) {
        // Nobody sees an eighth of a pixel.
        let steps = (radius * self.scale * std::f32::consts::TAU * 8.0).ceil().max(1.0);
        let value = (value.clamp(0.0, 1.0) * steps).round() / steps;
        let r = radius + width / 2.0 + 1.0;
        self.keep(("ring", [radius, width, value].map(f32::to_bits), shade(col), shade(track)), rect(x - r, y - r, 2.0 * r, 2.0 * r), |p| {
            p.arc(x, y, radius, width, 0.0, 1.0, track);
            p.arc(x, y, radius, width, 0.0, value, col);
        });
    }
    /// A smooth line through `values` (0..=1, left to right), optionally with a soft fill below.
    pub fn chart(&self, a: Rect, values: &[f32], width: f32, col: Color, fill: bool) {
        self.graph(a, width, |g| g.chart(a, values, width, col, fill))
    }
    /// Draw a graph that fills `a` and reaches at most `over` beyond it.
    pub fn graph(&self, a: Rect, over: f32, draw: impl FnOnce(&mut Graph)) {
        let (room, k) = (a.inset(-over, -over), self.scale);
        if !self.sees(room) {
            return;
        }
        let (x, y) = ((self.base.M31 + room.x * k).floor(), (self.base.M32 + room.y * k).floor());
        let size = ((self.base.M31 + room.right() * k).ceil() - x, (self.base.M32 + room.bottom() * k).ceil() - y);
        let dry = self.noted(|| ("graph", bits(room)));
        let plot = if dry { Plot::new(0, 0) } else { Plot::new(size.0.max(0.0) as usize, size.1.max(0.0) as usize) };
        let mut g = Graph { plot, k, at: (self.base.M31 - x, self.base.M32 - y), notes: self.notes };
        draw(&mut g);
        if dry || g.plot.px.is_empty() {
            return;
        }
        if let Some(img) = self.bitmap(g.plot.w as u32, g.plot.h as u32, g.plot.bytes()) {
            self.show(&img, (x, y), size, (0.0, 0.0));
        }
    }
    /// One line, vertically centred in `a`, ending with an ellipsis when it does not fit.
    pub fn text(&self, s: &str, a: Rect, t: TextStyle) {
        if let Some(cut) = self.gfx.shared.cut.borrow_mut().as_mut() {
            let (w, h) = self.gfx.shared.measure(s, t.size, t.weight, t.wrap.then_some(a.w));
            if a.w > 0.0 && if t.wrap { h > a.h + 0.5 } else { w > a.w + 0.5 } {
                cut.insert(s.to_string());
            }
        }
        if s.is_empty() || a.w <= 0.0 || !self.sees(a) {
            return;
        }
        // Only the room the letters take: then it does not matter how much more there is. `a` cuts what is too large,
        // so where that happens it does matter.
        let (w, h) = self.gfx.shared.measure(s, t.size, t.weight, t.wrap.then_some(a.w));
        let (cut_w, cut_h) = (t.wrap || w > a.w, h > a.h);
        let (w, h) = (if cut_w { a.w } else { w }, if t.wrap { a.h } else { h.min(a.h) });
        let x = match t.align {
            Align::Left => a.x,
            Align::Center => a.cx() - w / 2.0,
            Align::Right => a.right() - w,
        };
        let room = rect(x, a.cy() - h / 2.0, w, h).inset(-2.0, -1.0);
        let limits = (cut_w.then_some(a.w.to_bits()), (cut_h || t.wrap).then_some(a.h.to_bits()));
        self.keep(("text", s, t.size.to_bits(), t.weight, t.align, t.wrap, shade(t.color), limits), room, |p| p.letters(s, a, t));
    }
    fn letters(&self, s: &str, a: Rect, t: TextStyle) {
        let Some(b) = self.brush(t.color) else { return };
        unsafe {
            let sh = &self.gfx.shared;
            let Ok(f) = sh.format(t.size, t.weight, t.align, t.wrap, false) else { return };
            let utf: Vec<u16> = s.encode_utf16().collect();
            let Ok(l) = sh.dwrite.CreateTextLayout(&utf, &f, a.w, a.h) else { return };
            let _ = l.SetTypography(&sh.tabular, DWRITE_TEXT_RANGE { startPosition: 0, length: utf.len() as u32 });
            self.dc.DrawTextLayout(v2(a.x, a.y), &l, &b, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP);
        }
    }
    pub fn measure(&self, s: &str, size: f32, weight: u16) -> f32 {
        self.gfx.shared.measure(s, size, weight, None).0
    }
    /// How high the text gets when it is broken into lines of this width.
    pub fn height(&self, s: &str, size: f32, weight: u16, w: f32) -> f32 {
        self.gfx.shared.measure(s, size, weight, Some(w)).1
    }
    /// Stroked SVG paths from Coolicons. The icon pack uses a 24-unit viewport.
    pub fn cool(&self, name:&str, a:Rect, size:f32, col:Color)->bool {
        #[path="../../../../src/coolicons.rs"]
        mod coolicons;
        let Some(path)=coolicons::get(name) else{return false};
        self.keep(("sign",name,size.to_bits(),shade(col)),a.center(size+4.,size+4.),|p|p.sign(path,a,size,col));
        true
    }
    fn sign(&self, path:&[i16], a:Rect, size:f32, col:Color) {
        let k=size/2400.;
        let point=|i:usize|v2(a.cx()+(path[i] as f32-1200.)*k,a.cy()+(path[i+1] as f32-1200.)*k);
        let g=self.path(|s| unsafe {
            let mut opened=false;
            let mut i=0;
            while i<path.len(){
                let command=path[i]; i+=1;
                match command {
                    0=>{
                        if opened{s.EndFigure(D2D1_FIGURE_END_OPEN);}
                        s.BeginFigure(point(i),D2D1_FIGURE_BEGIN_HOLLOW); opened=true;i+=2;
                    }
                    1=>{s.AddLine(point(i));i+=2;}
                    2=>{s.AddBezier(&D2D1_BEZIER_SEGMENT{point1:point(i),point2:point(i+2),point3:point(i+4)});i+=6;}
                    _=>{s.EndFigure(D2D1_FIGURE_END_CLOSED);opened=false;}
                }
            }
            if opened{s.EndFigure(D2D1_FIGURE_END_OPEN);}
        });
        if let (Some(g),Some(b))=(g,self.brush(col)) {
            unsafe{self.dc.DrawGeometry(&g,&b,(size/13.).max(1.05),&self.gfx.shared.round)}
        }
    }
    /// A glyph from the system icon font, centred in `a`.
    pub fn icon(&self, glyph: char, a: Rect, size: f32, col: Color) {
        let mut buf=[0u8;4];
        let name=match glyph as u32 {
            0xE721=>"search",0xE7E8=>"power",0xE72E=>"lock",0xE777=>"restart",0xF3B1=>"logout",0xE708=>"moon",
            0xE992|0xE993=>"quiet",0xE994|0xE995=>"sound",0xE7F5=>"speaker",0xE74F=>"silent",0xEA8F=>"notification",0xE7ED=>"notification-off",
            0xEB5E|0xE872|0xE873|0xE874|0xE701=>"wifi",0xF384=>"wifi-off",0xE787=>"calendar",
            0xE718=>"pin",0xE77A=>"unpin",0xE711=>"close",0xE76B|0xE72B=>"left",0xE76C=>"right",
            0xF5B0=>"\u{e768}",0xF8AE=>"\u{e769}",0xF8AD=>"\u{e893}",0xF8AC=>"\u{e892}",
            // The same character stands for something else on the dynamic island: Codex, sliders, sparkles, a panel.
            0xE950=>"cpu",0xE71D=>"app",0xE945=>"zap",0xE7F4=>"monitor",
            0xEEA0=>"server",0xEDA2=>"hard-drive",0xE968=>"network",0xE839=>"ethernet",0xE896=>"download",0xE8C8=>"copy",
            0xE720=>"microphone",0xF08C=>"moon",0xE823=>"clock",0xE77B=>"user",0xE771=>"brush",0xE946=>"info",0xE71B=>"link",
            0xEA18=>"shield",0xE8B9=>"image",0xE8D2=>"text",0xE712=>"more",0xEC0A=>"leaf",0xEC4A=>"gauge",0xE943=>"code",
            0xE80F=>"house",0xED1A=>"eye-off",0xE8A7=>"window",0xF272=>"target",0xE9D5=>"checklist",0xF0E3=>"inbox",
            0xE707=>"map-pin",0xEC15=>"cast",0xEF3C=>"eyedropper",0xE70F=>"pencil",0xE8D7=>"key",0xE71A=>"stop",
            0xE850=>"battery-empty",0xE851..=0xE853=>"battery-low",0xE854..=0xE857=>"battery-medium",0xE858|0xE859|0xE83F=>"battery-full",
            0xE85A..=0xE862|0xE83E|0xEA93=>"battery-charging",
            _=>glyph.encode_utf8(&mut buf)
        };
        if self.cool(name,a,size*1.16,col){return}
        self.keep(("glyph", glyph, size.to_bits(), shade(col)), a.center(size * 1.6, size * 1.6), |p| p.glyph(glyph, a, size, col));
    }
    fn glyph(&self, glyph: char, a: Rect, size: f32, col: Color) {
        let Some(b) = self.brush(col) else { return };
        unsafe {
            let Ok(f) = self.gfx.shared.format(size, 400, Align::Center, false, true) else { return };
            let mut buf = [0u16; 2];
            let grow = a.inset(-size, -size);
            self.dc.DrawText(glyph.encode_utf16(&mut buf), &f, &r(grow), &b, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
        }
    }
    fn upload(&self, b: &Bitmap) -> Option<ID2D1Bitmap1> {
        let gen = self.gfx.generation();
        if let Some((g, x)) = b.gpu.borrow().as_ref() {
            if *g == gen {
                return Some(x.clone());
            }
        }
        let made = self.bitmap(b.w, b.h, &b.bgra)?;
        *b.gpu.borrow_mut() = Some((gen, made.clone()));
        Some(made)
    }
    fn bitmap(&self, w: u32, h: u32, bgra: &[u8]) -> Option<ID2D1Bitmap1> {
        assert!(bgra.len() >= (w * h * 4) as usize);
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        unsafe { self.dc.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(bgra.as_ptr() as _), w * 4, &props).ok() }
    }
    /// The image covering `a` (cropped, never stretched), with rounded corners.
    pub fn image(&self, b: &Bitmap, a: Rect, radius: f32, opacity: f32) {
        self.keep(("image", b.id, [a.w, a.h, radius, opacity].map(f32::to_bits)), a, |p| p.cover(b, a, radius, opacity));
    }
    fn cover(&self, b: &Bitmap, a: Rect, radius: f32, opacity: f32) {
        let Some(img) = self.upload(b) else { return };
        let k = (a.w / b.w as f32).max(a.h / b.h as f32);
        let (w, h) = (b.w as f32 * k, b.h as f32 * k);
        let m = Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: a.cx() - w / 2.0, M32: a.cy() - h / 2.0 };
        unsafe {
            let props = D2D1_BITMAP_BRUSH_PROPERTIES1 { extendModeX: D2D1_EXTEND_MODE_CLAMP, extendModeY: D2D1_EXTEND_MODE_CLAMP, interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC };
            let bp = D2D1_BRUSH_PROPERTIES { opacity, transform: m };
            if let Ok(br) = self.dc.CreateBitmapBrush(&img, Some(&props), Some(&bp)) {
                self.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r(a), radiusX: radius, radiusY: radius }, &br);
            }
        }
    }
    /// The whole image inside `a`, keeping its shape.
    pub fn image_fit(&self, b: &Bitmap, a: Rect, opacity: f32) {
        self.keep(("whole image", b.id, [a.w, a.h, opacity].map(f32::to_bits)), a, |p| p.whole(b, a, opacity));
    }
    fn whole(&self, b: &Bitmap, a: Rect, opacity: f32) {
        let Some(img) = self.upload(b) else { return };
        let k = (a.w / b.w as f32).min(a.h / b.h as f32);
        let to = r(a.center(b.w as f32 * k, b.h as f32 * k));
        unsafe { self.dc.DrawBitmap(&img, Some(&to), opacity, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None) }
    }
    /// Draw inside `r` as if it were a painter of its own.
    pub fn inner(&mut self, r: Rect, draw: impl FnOnce(&mut Painter)) {
        let base = Matrix3x2 { M31: self.base.M31 + r.x * self.scale, M32: self.base.M32 + r.y * self.scale, ..self.base };
        // Things may stick out of `r`, so only the outer limits count.
        let seen = self.seen.offset(-r.x, -r.y);
        if self.notes.is_none() {
            unsafe { self.dc.SetTransform(&base) }
        }
        draw(&mut Painter { base, size: (r.w, r.h), seen, clips: vec![], ..*self });
        if self.notes.is_none() {
            unsafe { self.dc.SetTransform(&self.base) }
        }
    }
    pub fn clip(&mut self, a: Rect) {
        if !self.noted(|| ("clip", bits(a))) {
            unsafe { self.dc.PushAxisAlignedClip(&r(a), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) }
        }
        self.clips.push(self.seen);
        let s = self.seen;
        let (x, y) = (s.x.max(a.x), s.y.max(a.y));
        self.seen = rect(x, y, (s.right().min(a.right()) - x).max(0.0), (s.bottom().min(a.bottom()) - y).max(0.0));
    }
    pub fn unclip(&mut self) {
        if let Some(s) = self.clips.pop() {
            self.seen = s;
            if !self.noted(|| "unclip") {
                unsafe { self.dc.PopAxisAlignedClip() }
            }
        }
    }
    /// Black pixels of a rounded, blurred box: the shadow texture.
    pub fn raw(&self, w: u32, h: u32, bgra: &[u8]) {
        if self.noted(|| ("raw", w, h, bgra)) {
            return;
        }
        if let Some(img) = self.bitmap(w, h, bgra) {
            unsafe { self.dc.DrawBitmap(&img, Some(&r(rect(0.0, 0.0, w as f32 / self.scale, h as f32 / self.scale))), 1.0, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None, None) }
        }
    }
}

/// A graph, drawn straight into memory: it changes with every reading, so nothing of it can be kept.
pub struct Graph<'n> {
    plot: Plot,
    k: f32,
    /// Where the page begins, seen from the corner of the graph, in pixels.
    at: (f32, f32),
    notes: Option<&'n RefCell<DefaultHasher>>,
}
impl Graph<'_> {
    fn px(&self, x: f32, y: f32) -> (f32, f32) {
        (x * self.k + self.at.0, y * self.k + self.at.1)
    }
    fn noted<T: Hash>(&self, what: impl FnOnce() -> T) -> bool {
        let Some(n) = self.notes else { return false };
        what().hash(&mut *n.borrow_mut());
        true
    }
    fn way(&self, a: Rect, values: &[f32]) -> Vec<(f32, f32)> {
        let step = a.w / (values.len() - 1) as f32;
        smooth(&values.iter().enumerate().map(|(i, v)| self.px(a.x + i as f32 * step, a.bottom() - v.clamp(0.0, 1.0) * a.h)).collect::<Vec<_>>())
    }
    pub fn fill(&mut self, a: Rect, col: Color) {
        if !self.noted(|| ("fill", bits(a), shade(col))) {
            self.plot.fill(self.px(a.x, a.y), self.px(a.right(), a.bottom()), col);
        }
    }
    /// A smooth line through `values` (0..=1, left to right), optionally with a soft fill below.
    pub fn chart(&mut self, a: Rect, values: &[f32], width: f32, col: Color, fill: bool) {
        let under = [(0.0, col.alpha(col.a * 0.35)), (1.0, col.alpha(0.0))];
        self.trace(a, values, width, &[(0.0, col), (1.0, col)], fill.then_some(&under))
    }
    /// The same, but whatever is above a mark has its colour: `low` at the first height, running into `high` at the second.
    #[allow(clippy::too_many_arguments)]
    pub fn chart_marked(&mut self, a: Rect, values: &[f32], width: f32, col: Color, low: (f32, Color), high: (f32, Color), fill: bool) {
        let (l, h) = (1.0 - low.0, 1.0 - high.0);
        let line = [(0.0, high.1), (h, high.1), (l, low.1), (l, col), (1.0, col)];
        let under = [(0.0, high.1.alpha(0.42)), (h, high.1.alpha(0.36)), (l, low.1.alpha(0.28)), (l, col.alpha(0.24)), (1.0, col.alpha(0.0))];
        self.trace(a, values, width, &line, fill.then_some(&under))
    }
    /// Only what is under the curve, every moment in one colour of its own from top to bottom: no line on top.
    pub fn area_timed(&mut self, a: Rect, values: &[f32], cols: &[Color]) {
        let list = |v: &[f32]| v.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        if values.len() < 2 || values.len() != cols.len() || self.noted(|| ("area", bits(a), list(values), cols.iter().map(|c| shade(*c)).collect::<Vec<_>>())) {
            return;
        }
        let (way, last) = (self.way(a, values), cols.len() - 1);
        let (left, step) = (self.px(a.x, 0.0).0, a.w * self.k / last as f32);
        let col = |x: f32, _| {
            let at = ((x - left) / step).clamp(0.0, last as f32);
            let i = (at as usize).min(last - 1);
            if cols[i] == cols[i + 1] { cols[i] } else { cols[i].mix(cols[i + 1], at - i as f32) }
        };
        self.plot.under(&way, self.px(0.0, a.bottom()).1, col, false)
    }
    fn trace(&mut self, a: Rect, values: &[f32], width: f32, line: &[(f32, Color)], fill: Option<&[(f32, Color)]>) {
        let list = |v: &[(f32, Color)]| v.iter().map(|s| (s.0.to_bits(), shade(s.1))).collect::<Vec<_>>();
        if values.len() < 2 || self.noted(|| ("line", bits(a), values.iter().map(|v| v.to_bits()).collect::<Vec<_>>(), width.to_bits(), list(line), fill.map(list))) {
            return;
        }
        let (way, top, high) = (self.way(a, values), self.px(0.0, a.y).1, a.h * self.k);
        if let Some(under) = fill {
            self.plot.under(&way, top + high, |_, y| blend(under, (y - top) / high), true)
        }
        self.plot.stroke(&way, width * self.k, |y| blend(line, (y - top) / high))
    }
}

impl Drop for Painter<'_> {
    fn drop(&mut self) {
        while !self.clips.is_empty() {
            self.unclip();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cost::time;
    use windows::Win32::System::WinRT::*;

    fn gfx() -> (Rc<Gfx>, windows::System::DispatcherQueueController) {
        let options = DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_STA };
        let queue = unsafe { RoInitialize(RO_INIT_SINGLETHREADED).and_then(|_| CreateDispatcherQueueController(options)) }.unwrap();
        (Gfx::new().unwrap(), queue)
    }
    /// One of everything that is kept, at places that are no whole pixels.
    fn sample(p: &Painter, b: &Bitmap) {
        let col = Color { r: 0.9, g: 0.3, b: 0.2, a: 0.8 };
        let style = |align, wrap| TextStyle { size: 13.0, weight: 600, align, color: col, wrap };
        for (i, align) in [Align::Left, Align::Center, Align::Right].into_iter().enumerate() {
            p.text("fog 42 % j", rect(5.3, 4.7 + 21.3 * i as f32, 150.0, 20.0), style(align, false));
            // Too wide, too high, and in lines.
            p.text("much too long for its place", rect(5.3, 70.7 + 21.3 * i as f32, 70.1, 20.0), style(align, false));
            p.text("ÄÅjgy", rect(90.6, 70.7 + 21.3 * i as f32, 70.1, 10.0), style(align, false));
            p.text("in as many lines as it takes", rect(170.4, 4.7 + 52.3 * i as f32, 70.1, 50.0), style(align, true));
        }
        p.cool("cpu", rect(5.0, 140.2, 30.0, 30.0), 24.0, col);
        p.icon('\u{e700}', rect(40.0, 140.2, 30.0, 30.0), 24.0, col);
        p.ring(90.3, 155.5, 12.0, 2.4, 0.613, col, col.alpha(0.2));
        p.image(b, rect(110.2, 140.2, 31.0, 24.0), 5.0, 0.7);
        p.image_fit(b, rect(145.2, 140.2, 31.0, 24.0), 1.0);
    }
    #[test]
    fn a_kept_picture_looks_like_what_it_was_made_from() {
        let (gfx, _queue) = gfx();
        let b = Bitmap::new(16, 16, (0..16 * 16u32).flat_map(|i| [(i * 7) as u8, (i * 3) as u8, i as u8, 255]).collect());
        let draw = || gfx.offscreen(375, 285, 1.5, |p| sample(p, &b)).unwrap();
        let first = draw();
        assert_eq!(gfx.kept.count(), 0, "what is seen once may never come back");
        let most = |other: Vec<u8>| first.iter().zip(&other).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        // A few new ones a page, so it takes some. The edge of a ring is a hair different everywhere, letters are not.
        for turn in 0..4 {
            assert!(most(draw()) <= 8, "turn {turn}");
        }
        assert_eq!(gfx.kept.count(), 17);
        assert!(first.iter().any(|v| *v > 200));
        // Somewhere else, but as far from the next pixel: the same pictures.
        gfx.offscreen(500, 400, 1.5, |p| p.inner(rect(40.0, 20.0, 250.0, 190.0), |p| sample(p, &b))).unwrap();
        assert_eq!(gfx.kept.count(), 17);
        // Another typeface: the pictures of before are not used any more.
        gfx.shared.set_family("Consolas");
        assert!(most(draw()) > 60);
    }
    #[test]
    fn the_same_page_has_the_same_number() {
        let (gfx, _queue) = gfx();
        let b = [0, 1].map(|_| Bitmap::new(1, 1, vec![9, 9, 9, 255]));
        let page = |p: &mut Painter, text: &str, value: f32, image: usize| {
            p.fill(rect(1.0, 1.0, 9.0, 9.0), 2.0, Color::WHITE);
            p.inner(rect(3.0, 3.0, 90.0, 40.0), |p| {
                p.clip(rect(0.0, 0.0, 80.0, 30.0));
                p.text(text, p.area(), TextStyle { size: 13.0, weight: 400, align: Align::Left, color: Color::WHITE, wrap: false });
                p.graph(p.area(), 1.0, |g| g.chart(rect(0.0, 0.0, 50.0, 20.0), &[0.1, value, 0.3], 1.0, Color::WHITE, true));
                p.unclip();
            });
            p.image(&b[image], rect(50.0, 5.0, 9.0, 9.0), 0.0, 1.0);
        };
        let looks = |text: &str, value, image| gfx.looks(100.0, 50.0, 1.5, |p| page(p, text, value, image)).unwrap();
        let first = looks("one", 0.5, 0);
        assert_eq!(looks("one", 0.5, 0), first);
        assert!([looks("two", 0.5, 0), looks("one", 0.51, 0), looks("one", 0.5, 1)].iter().all(|n| *n != first));
        assert_ne!(gfx.looks(100.0, 50.0, 1.25, |p| page(p, "one", 0.5, 0)), Some(first));
        // It says the same whether or not there are pictures of it by now.
        for _ in 0..3 {
            gfx.offscreen(150, 75, 1.5, |p| page(p, "one", 0.5, 0)).unwrap();
        }
        assert_eq!(looks("one", 0.5, 0), first);
        gfx.shared.set_family("Consolas");
        assert_ne!(looks("one", 0.5, 0), first);
    }

    /// For reading, not for passing: what Windows takes for bringing surfaces to the screen, by their number and size.
    /// In a window far off the screen. It takes a quarter of a minute.
    #[test]
    #[ignore = "measures, for someone to read"]
    fn cost_of_handing_over() {
        use crate::cost::{cycles, own};
        use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
        use windows::Win32::UI::WindowsAndMessaging::*;
        println!();
        let (gfx, _queue) = gfx();
        let window = unsafe { CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, windows::core::w!("Static"), None, WS_POPUP, -20000, -20000, 1000, 400, None, None, None, None) }.unwrap();
        let target = unsafe { gfx.compositor.cast::<ICompositorDesktopInterop>().and_then(|c| c.CreateDesktopWindowTarget(window, false)) }.unwrap();
        let root = gfx.compositor.CreateContainerVisual().unwrap();
        target.SetRoot(&root).unwrap();
        let _ = unsafe { ShowWindow(window, SW_SHOWNOACTIVATE) };
        let wait = |ms: u32| unsafe {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(ms as u64);
            let timer = SetTimer(None, 0, ms, None);
            let mut m = MSG::default();
            while std::time::Instant::now() < until && GetMessageW(&mut m, None, 0, 0).as_bool() {
                DispatchMessageW(&m);
            }
            let _ = KillTimer(None, timer);
        };
        for (many, w, h, how) in [(0, 0.0, 0.0, 0), (1, 142.0, 40.0, 1), (1, 142.0, 40.0, 2), (1, 142.0, 40.0, 3), (1, 142.0, 40.0, 0), (4, 142.0, 40.0, 0), (1, 568.0, 160.0, 0), (1, 560.0, 700.0, 0), (1, 1600.0, 900.0, 0)] {
            let layers: Vec<_> = (0..many).map(|_| gfx.layer().unwrap()).collect();
            for (i, l) in layers.iter().enumerate() {
                root.Children().unwrap().InsertAtTop(&l.visual).unwrap();
                l.visual.SetOffset(windows_numerics::Vector3 { X: 0.0, Y: i as f32 * 60.0, Z: 0.0 }).unwrap();
            }
            let (mut paint, mut before, mut time) = (0, cycles(), std::time::Duration::ZERO);
            for n in 0..14 {
                if n == 4 {
                    (paint, before) = (0, cycles());
                }
                let was = own();
                let start = std::time::Instant::now();
                for l in &layers {
                    if how == 0 || n == 0 {
                        l.paint(w, h, 1.5, |p| p.fill(rect(0.0, 0.0, w, h), 0.0, Color { r: 0.5, g: 0.2, b: 0.1, a: 0.5 + 0.01 * n as f32 })).unwrap();
                    } else if how == 1 {
                        l.visual.SetOpacity(0.5 + 0.01 * n as f32).unwrap();
                    } else if how == 2 {
                        l.paint(w, h, 1.5, |_| {}).unwrap();
                    }
                }
                time = time.max(start.elapsed());
                paint += own() - was;
                wait(200);
            }
            let after = cycles();
            let mega = |v: u64| v as f64 / 1e6 / 10.0;
            println!("{many} of {w:>3} x {h:>3}, {}: painting {:.3}, on this thread {:.3}, in all {:.3}, at most {:.1} ms", ["painted", "only the opacity", "cleared", "left alone"][how], mega(paint), mega(after[0] - before[0]), mega(after[1] - before[1]), time.as_secs_f64() * 1000.0);
            root.Children().unwrap().RemoveAll().unwrap();
        }
        let _ = unsafe { DestroyWindow(window) };
    }

    /// For reading, not for passing: what one of each thing costs to draw on a page of the bar's size.
    #[test]
    #[ignore = "measures, for someone to read"]
    fn cost_of_drawing() {
        println!();
        let (gfx, _queue) = gfx();
        let l = gfx.layer().unwrap();
        let each = |name: &str, draw: &dyn Fn(&mut Painter, usize)| {
            let mut n = 0;
            time(name, 150, || {
                n += 1;
                l.paint(200.0, 40.0, 1.5, |p| draw(p, n)).unwrap()
            });
        };
        let white = Color::WHITE;
        let style = TextStyle { size: 13.0, weight: 600, align: Align::Left, color: white, wrap: false };
        let a = rect(8.0, 4.0, 60.0, 17.0);
        for _ in 0..2 {
            each("nothing", &|_, _| {});
            each("a brush", &|p, _| drop(p.brush(white)));
            each("a box", &|p, _| p.fill(a, 4.0, white));
            each("a text, the same", &|p, _| p.text("42 %", a, style));
            each("a text, another each time", &|p, n| p.text(&format!("{} %", n % 100), a, style));
            each("an icon", &|p, _| assert!(p.cool("cpu", a, 15.0, white)));
            each("a ring", &|p, _| p.ring(30.0, 20.0, 11.0, 2.4, 0.6, white, white.alpha(0.3)));
            let v: Vec<f32> = (0..60).map(|i| 0.3 + 0.2 * (i as f32 * 0.4).sin()).collect();
            let c = [white; 60];
            each("a line of 60", &|p, _| p.graph(rect(80.0, 7.0, 52.0, 26.0), 1.6, |g| g.chart_marked(rect(80.0, 7.0, 52.0, 26.0), &v, 1.6, white, (0.58, white), (0.84, white), false)));
            each("an area of 60", &|p, _| p.graph(rect(80.0, 7.0, 52.0, 26.0), 1.6, |g| g.area_timed(rect(80.0, 7.0, 52.0, 26.0), &v, &c)));
            each("both", &|p, _| p.graph(rect(80.0, 7.0, 52.0, 26.0), 1.6, |g| {
                g.area_timed(rect(80.0, 7.0, 52.0, 26.0), &v, &c);
                g.chart_marked(rect(80.0, 7.0, 52.0, 26.0), &v, 1.6, white, (0.58, white), (0.84, white), false)
            }));
            let mut n = 0u64;
            time("only noting down a text and both", 150, || n ^= gfx.looks(200.0, 40.0, 1.5, |p| {
                p.text("42 %", a, style);
                p.graph(rect(80.0, 7.0, 52.0, 26.0), 1.6, |g| {
                    g.area_timed(rect(80.0, 7.0, 52.0, 26.0), &v, &c);
                    g.chart_marked(rect(80.0, 7.0, 52.0, 26.0), &v, 1.6, white, (0.58, white), (0.84, white), false)
                })
            }).unwrap());
        }
        // What could be kept.
        let sh = &gfx.shared;
        let f = sh.format(13.0, 600, Align::Left, false, false).unwrap();
        let utf: Vec<u16> = "42 %".encode_utf16().collect();
        let layout = unsafe {
            let l = sh.dwrite.CreateTextLayout(&utf, &f, a.w, a.h).unwrap();
            l.SetTypography(&sh.tabular, DWRITE_TEXT_RANGE { startPosition: 0, length: 4 }).unwrap();
            l
        };
        each("a kept text", &|p, _| unsafe {
            let b = p.brush(white).unwrap();
            p.dc.DrawTextLayout(v2(a.x, a.y), &layout, &b, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP)
        });
        each("a kept text, without colour letters", &|p, _| unsafe {
            let b = p.brush(white).unwrap();
            p.dc.DrawTextLayout(v2(a.x, a.y), &layout, &b, D2D1_DRAW_TEXT_OPTIONS_CLIP)
        });
        each("a kept text, neither", &|p, _| unsafe {
            let b = p.brush(white).unwrap();
            p.dc.DrawTextLayout(v2(a.x, a.y), &layout, &b, D2D1_DRAW_TEXT_OPTIONS_NONE)
        });
        let small = gfx.offscreen(64, 32, 1.5, |p| p.text("42 %", rect(0.0, 0.0, 42.0, 21.0), style)).unwrap();
        let b = Bitmap::new(64, 32, small);
        each("a picture of it", &|p, _| {
            let img = p.upload(&b).unwrap();
            let to = D2D_RECT_F { left: 12.0 / 1.5, top: 6.0 / 1.5, right: 76.0 / 1.5, bottom: 38.0 / 1.5 };
            unsafe { p.dc.DrawBitmap(&img, Some(&to), 1.0, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None, None) }
        });
    }
}
