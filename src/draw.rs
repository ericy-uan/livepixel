//! A premultiplied BGRA surface shared by GDI+ and a layered window.
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ptr::null_mut,
    // GDI+ has an `Ok` of its own.
    result::Result::Ok,
    sync::Arc,
};
use windows::{
    core::{w, BOOL, PCWSTR},
    Win32::{
        Foundation::*,
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::*,
            GdiPlus::*,
        },
        System::Com::IStream,
        UI::{Shell::SHCreateMemStream, WindowsAndMessaging::*},
    },
};

use livepixel_compose::parts::{Outline, Step};

pub const INK: u32 = 0xff111c2b;
pub const DIM: u32 = 0xff3a485a;
pub const FAINT: u32 = 0x331d324e;
pub const ACCENT: u32 = 0xff204f77;
pub const MINT: u32 = 0xff12605d;
/// Amber from `amber` on, running into red at `red`; otherwise as it is.
pub fn signal(v: f32, amber: f32, red: f32, calm: u32) -> u32 {
    if v.round() < amber {
        return calm;
    }
    let t = ((v - amber) / (red - amber)).clamp(0., 1.);
    let part = |from: f32, to: f32| (from + (to - from) * t) as u32;
    (crate::glass::SIGNAL << 24) | (part(255., 255.) << 16) | (part(189., 92.) << 8) | part(46., 88.)
}
// Keep one copy of the title. Pause at both ends of a long name.
pub fn title_offset(full: f32, available: f32, t: f32) -> f32 {
    let range = (full - available).max(0.);
    let leg = range + 32.;
    let p = (t * 27.).rem_euclid(2. * leg);
    (p.min(2. * leg - p) - 32.).clamp(0., range)
}
pub const REG: usize = 0;
pub const BOLD: usize = 1;
pub const ICON: usize = 2;
const HAN: usize = 3;
/// So many texts are kept at most, a few KB each.
const KEPT: usize = 300;
type Sheet = ((i32, i32, u32, u32, bool, bool, u64), std::rc::Rc<Vec<u32>>);
// Lighting is worked out once for each size. Only an animation needs new ones.
thread_local! {static SHEETS:std::cell::RefCell<Vec<Sheet>>=const{std::cell::RefCell::new(vec![])};}
/// Latin faces have no Chinese, Japanese or Korean signs, and the stand-in GDI+ picks is a poor one.
fn han(text: &[u16]) -> bool {
    text.iter().any(|c| matches!(c, 0x2e80..=0x9fff | 0xac00..=0xd7af | 0xf900..=0xfaff | 0xff00..=0xffef))
}
/// A soft glow around everything in a picture: dark behind light ink, light behind dark ink.
fn glow((w, h, px): &mut (u32, u32, Vec<u8>), beds: &[([f32; 4], f32)], reach: f32, strength: f32, light: bool) {
    let (w, h) = (*w as usize, *h as usize);
    if strength <= 0.01 || w == 0 || h == 0 {
        return;
    }
    // It is soft, so half the size will do for the blur: a quarter of the work.
    let r = ((reach / 2.).round() as usize).max(1);
    let (sw, sh) = (w.div_ceil(2), h.div_ceil(2));
    let mut a = vec![0f32; sw * sh];
    for (y, row) in px.chunks_exact(w * 4).enumerate() {
        let to = &mut a[y / 2 * sw..][..sw];
        for (x, p) in row.chunks_exact(4).enumerate() {
            // Only ink glows, not the thin glass that lies under it.
            if p[3] > 127 {
                to[x / 2] += (p[3] as f32 / 255. - 0.5) * 0.5
            }
        }
    }
    for ([x, y, bw, bh], v) in beds {
        let near = |v: f32, most: usize| ((v / 2.).round().max(0.) as usize).min(most);
        let (left, right) = (near(*x, sw), near(x + bw, sw));
        for row in near(*y, sh)..near(y + bh, sh) {
            a[row * sw + left..row * sw + right.max(left)].fill(*v)
        }
    }
    // Three runs of a box each way come close enough to a round blur.
    let mut b = vec![0f32; a.len()];
    let mut sums = vec![0f32; sw];
    let share = 1. / (2 * r + 1) as f32;
    for _ in 0..3 {
        for (from, to) in a.chunks_exact(sw).zip(b.chunks_exact_mut(sw)) {
            let mut sum: f32 = from[..r.min(sw)].iter().sum();
            for i in 0..sw {
                if i + r < sw {
                    sum += from[i + r]
                }
                if i > r {
                    sum -= from[i - r - 1]
                }
                to[i] = sum.max(0.) * share
            }
        }
        // All columns at once, row by row, as they lie in memory.
        sums.fill(0.);
        for row in b.chunks_exact(sw).take(r) {
            sums.iter_mut().zip(row).for_each(|(s, v)| *s += v)
        }
        for i in 0..sh {
            if i + r < sh {
                sums.iter_mut().zip(&b[(i + r) * sw..]).for_each(|(s, v)| *s += v)
            }
            if i > r {
                sums.iter_mut().zip(&b[(i - r - 1) * sw..]).for_each(|(s, v)| *s -= v)
            }
            a[i * sw..][..sw].iter_mut().zip(&sums).for_each(|(to, s)| *to = s.max(0.) * share)
        }
    }
    for v in &mut a {
        *v = if *v < 1e-4 { 0. } else { (1. - (-*v * 4.2).exp()) * strength }
    }
    // Back to full size: three quarters of the nearest one, a quarter of the next.
    let next = |i: usize, most: usize| if i % 2 == 0 { (i / 2).saturating_sub(1) } else { (i / 2 + 1).min(most - 1) };
    for (y, row) in px.chunks_exact_mut(w * 4).enumerate() {
        let (one, other) = (&a[y / 2 * sw..][..sw], &a[next(y, sh) * sw..][..sw]);
        sums.iter_mut().zip(one.iter().zip(other)).for_each(|(s, (p, q))| *s = p * 0.75 + q * 0.25);
        for (x, p) in row.chunks_exact_mut(4).enumerate() {
            let spread = sums[x / 2] * 0.75 + sums[next(x, sw)] * 0.25;
            if spread < 0.002 || p[3] == 255 {
                continue;
            }
            let add = (spread * (255 - p[3]) as f32 + 0.5) as u8;
            p[3] = p[3].saturating_add(add);
            if light {
                for c in &mut p[..3] {
                    *c = c.saturating_add(add)
                }
            }
        }
    }
}
#[test]
fn the_glow_is_round_and_leaves_ink_alone() {
    let (w, h) = (81usize, 61usize);
    let mut p = (w as u32, h as u32, vec![0u8; w * h * 4]);
    for y in 28..32 {
        for x in 38..42 {
            p.2[(y * w + x) * 4 + 3] = 255
        }
    }
    let ink = p.clone();
    glow(&mut p, &[], 6., 0., true);
    assert!(p == ink);
    glow(&mut p, &[], 6., 0.78, true);
    let at = |x: usize, y: usize| p.2[(y * w + x) * 4 + 3];
    assert_eq!((at(39, 29), p.2[(29 * w + 39) * 4]), (255, 0));
    assert!(at(36, 29) > 30 && at(36, 29) > at(32, 29) && at(32, 29) > 0);
    for d in 1..12 {
        assert!(at(38 - d, 29).abs_diff(at(41 + d, 29)) <= 1 && at(39, 28 - d).abs_diff(at(39, 31 + d)) <= 1);
    }
    assert_eq!((at(2, 29), at(78, 29), at(39, 2)), (0, 0, 0));
}
pub struct Cover {
    image: *mut GpImage,
    _stream: IStream,
    data: Arc<Vec<u8>>,
    src: (i32, i32, i32),
    /// As it was drawn before: size, scale and where in a pixel.
    prints: RefCell<Vec<((u32, u32, u8, u8), Print)>>,
    /// The colours it is known by. None for a grey one.
    pub tones: Option<[livepixel_shapes::color::Color; 2]>,
}
impl Drop for Cover {
    fn drop(&mut self) {
        unsafe {
            GdipDisposeImage(self.image);
        }
    }
}
impl Cover {
    pub fn update(current: &mut Option<Self>, data: &Option<Arc<Vec<u8>>>) {
        if current.as_ref().map(|c| &c.data) == data.as_ref() {
            return;
        }
        *current = data.as_ref().and_then(|bytes| unsafe {
            let stream = SHCreateMemStream(Some(bytes))?;
            let mut image = null_mut();
            GdipCreateBitmapFromStream(&stream, &mut image);
            if image.is_null() {
                return None;
            }
            let (mut w, mut h) = (0, 0);
            GdipGetImageWidth(image.cast(), &mut w);
            GdipGetImageHeight(image.cast(), &mut h);
            let size = w.min(h);
            if size == 0 || u64::from(w) * u64::from(h) > 24_000_000 {
                GdipDisposeImage(image.cast());
                return None;
            }
            let src = (((w - size) / 2) as i32, ((h - size) / 2) as i32, size as i32);
            Some(Self { image: image.cast(), _stream: stream, data: bytes.clone(), src, prints: Default::default(), tones: tones(image.cast(), src) })
        });
    }
}
/// The part that is shown, looked at small: single pixels do not matter.
unsafe fn tones(image: *mut GpImage, (x, y, size): (i32, i32, i32)) -> Option<[livepixel_shapes::color::Color; 2]> {
    const N: i32 = 48;
    const ARGB_32: i32 = 0x26200a; // PixelFormat32bppARGB
    let mut px = vec![0u8; (N * N * 4) as usize];
    let (mut small, mut g) = (null_mut(), null_mut());
    GdipCreateBitmapFromScan0(N, N, N * 4, ARGB_32, Some(px.as_mut_ptr()), &mut small);
    if small.is_null() {
        return None;
    }
    GdipGetImageGraphicsContext(small.cast(), &mut g);
    if !g.is_null() {
        GdipDrawImageRectRectI(g, image, 0, 0, N, N, x, y, size, size, UnitPixel, null_mut(), 0, null_mut());
        GdipFlush(g, FlushIntentionSync);
        GdipDeleteGraphics(g);
    }
    GdipDisposeImage(small.cast());
    for p in px.chunks_exact_mut(4) {
        p.swap(0, 2)
    }
    livepixel_shapes::color::pair(&px)
}
/// Something drawn once and kept, cut to where there is ink. Premultiplied BGRA.
struct Print {
    /// From the whole pixel its place begins in.
    at: (i32, i32),
    wide: usize,
    px: Vec<[u8; 4]>,
}
impl Print {
    fn cut(px: &[[u8; 4]], wide: usize, (x, y): (i32, i32)) -> Self {
        let inked = |p: &[u8; 4]| p[3] != 0;
        let rows: Vec<_> = px.chunks_exact(wide.max(1)).collect();
        let top = rows.iter().position(|r| r.iter().any(inked)).unwrap_or(rows.len());
        let bottom = rows.iter().rposition(|r| r.iter().any(inked)).map_or(top, |i| i + 1);
        let rows = &rows[top..bottom];
        let left = rows.iter().filter_map(|r| r.iter().position(inked)).min().unwrap_or(0);
        let right = rows.iter().filter_map(|r| r.iter().rposition(inked)).max().map_or(left, |i| i + 1);
        Self {
            at: (x + left as i32, y + top as i32),
            wide: right - left,
            px: rows.iter().flat_map(|r| &r[left..right]).copied().collect(),
        }
    }
}
/// The whole pixel before `v`, and how far on from there it is, in steps too small to see.
fn whole(v: f32) -> (i32, u8) {
    let steps = (v * 64.).round() as i32;
    (steps.div_euclid(64), steps.rem_euclid(64) as u8)
}
/// Keeps what is asked for again and again. Numbers that come and go would pile up, so once the first half is
/// full, whatever nobody has asked for since it was last full goes.
struct Kept<K, V>([HashMap<K, V>; 2]);
impl<K, V> Default for Kept<K, V> {
    fn default() -> Self {
        Self([HashMap::new(), HashMap::new()])
    }
}
impl<K: Eq + std::hash::Hash, V: Clone> Kept<K, V> {
    fn get(&mut self, key: &K) -> Option<V> {
        if let Some(v) = self.0[0].get(key) {
            return Some(v.clone());
        }
        let (key, v) = self.0[1].remove_entry(key)?;
        self.put(key, v.clone());
        Some(v)
    }
    fn put(&mut self, key: K, v: V) {
        if self.0[0].len() >= KEPT / 2 {
            self.0.swap(0, 1);
            self.0[0].clear()
        }
        self.0[0].insert(key, v);
    }
}
/// Text, its size, font, colour, whether it is centred, its width, the scale, and where in a pixel it starts.
type Words = (Vec<u16>, u32, usize, u32, bool, u32, u32, u8, u8);
/// Where and how one layout goes into a memory DC.
struct Spot {
    dc: HDC,
    /// The pixels that may change. Only these are copied to Direct2D and back.
    area: RECT,
    scale: f32,
    /// In pixels, after the scale.
    moved: (f32, f32),
    origin: (f32, f32),
    clip: Option<D2D_RECT_F>,
    color: D2D1_COLOR_F,
}
/// Text the way the taskbar draws it: DirectWrite layouts, drawn by Direct2D.
struct Glyphs {
    factory: ID2D1Factory,
    target: RefCell<Option<ID2D1DCRenderTarget>>,
    write: IDWriteFactory,
    /// Figures of equal width, so clocks do not wobble.
    tabular: IDWriteTypography,
    /// Small text, large text, icons, Chinese.
    faces: [PCWSTR; 4],
    formats: RefCell<HashMap<(u32, usize, bool, bool), IDWriteTextFormat>>,
    /// Drawing a word takes a hundred times as long as putting it there again, and most of them stay.
    prints: RefCell<Kept<Words, std::rc::Rc<Print>>>,
    widths: RefCell<Kept<(Vec<u16>, u32, usize), f32>>,
    #[cfg(test)]
    drawn: Cell<usize>,
}
impl Glyphs {
    fn new() -> windows::core::Result<Self> {
        unsafe {
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let tabular = write.CreateTypography()?;
            tabular.AddFontFeature(DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                parameter: 1,
            })?;
            let mut fonts: Option<IDWriteFontCollection> = None;
            write.GetSystemFontCollection(&mut fonts, false)?;
            let known = |name: PCWSTR| {
                let (mut i, mut found) = (0, BOOL(0));
                fonts
                    .as_ref()
                    .is_some_and(|f| f.FindFamilyName(name, &mut i, &mut found).is_ok())
                    && found.as_bool()
            };
            let faces = [
                (w!("Segoe UI Variable Text"), w!("Segoe UI")),
                (w!("Segoe UI Variable Display"), w!("Segoe UI")),
                (w!("Segoe Fluent Icons"), w!("Segoe MDL2 Assets")),
                (w!("Microsoft YaHei UI"), w!("Segoe UI")),
            ]
            .map(|(face, other)| if known(face) { face } else { other });
            Ok(Self {
                factory: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
                target: Default::default(),
                write,
                tabular,
                faces,
                formats: Default::default(),
                prints: Default::default(),
                widths: Default::default(),
                #[cfg(test)]
                drawn: Default::default(),
            })
        }
    }
    fn format(
        &self,
        px: f32,
        font: usize,
        chinese: bool,
        center: bool,
    ) -> windows::core::Result<IDWriteTextFormat> {
        let key = (px.to_bits(), font, chinese, center);
        if let Some(f) = self.formats.borrow().get(&key) {
            return Ok(f.clone());
        }
        let face = match font {
            ICON => 2,
            _ if chinese => 3,
            _ if px >= 18. => 1,
            _ => 0,
        };
        unsafe {
            let f = self.write.CreateTextFormat(
                self.faces[face],
                None,
                DWRITE_FONT_WEIGHT(if font == BOLD { 600 } else { 400 }),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                px,
                if chinese { w!("zh-CN") } else { w!("") },
            )?;
            f.SetTextAlignment(if center {
                DWRITE_TEXT_ALIGNMENT_CENTER
            } else {
                DWRITE_TEXT_ALIGNMENT_LEADING
            })?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            if font != ICON {
                let dots = self.write.CreateEllipsisTrimmingSign(&f)?;
                let trimming = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    ..Default::default()
                };
                f.SetTrimming(&trimming, &dots)?;
            }
            let mut kept = self.formats.borrow_mut();
            // Sizes that follow an animation would pile up.
            if kept.len() >= 64 {
                kept.clear();
            }
            kept.insert(key, f.clone());
            Ok(f)
        }
    }
    /// One line, centred in a height of four times its size so that no script is cut.
    fn layout(
        &self,
        text: &[u16],
        px: f32,
        font: usize,
        center: bool,
        w: f32,
    ) -> windows::core::Result<IDWriteTextLayout> {
        let format = self.format(px, font, font != ICON && han(text), center)?;
        unsafe {
            let l = self.write.CreateTextLayout(text, &format, w, 4. * px)?;
            let all = DWRITE_TEXT_RANGE {
                startPosition: 0,
                length: text.len() as u32,
            };
            l.SetTypography(&self.tabular, all)?;
            Ok(l)
        }
    }
    fn measure(&self, text: &[u16], px: f32, font: usize) -> Option<f32> {
        let key = (text.to_vec(), px.to_bits(), font);
        if let Some(w) = self.widths.borrow_mut().get(&key) {
            return Some(w);
        }
        let layout = self.layout(text, px, font, false, 1e5).ok()?;
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut m).ok()? };
        self.widths.borrow_mut().put(key, m.widthIncludingTrailingWhitespace);
        Some(m.widthIncludingTrailingWhitespace)
    }
    /// A line of text whose layout starts at this place in pixels, and the whole pixel it is to be put at.
    #[allow(clippy::too_many_arguments)]
    fn print(&self, text: &[u16], px: f32, font: usize, color: u32, center: bool, w: f32, scale: f32, (x, y): (f32, f32)) -> Option<((i32, i32), std::rc::Rc<Print>)> {
        let ((x, fx), (y, fy)) = (whole(x), whole(y));
        let key = (text.to_vec(), px.to_bits(), font, color, center, w.to_bits(), scale.to_bits(), fx, fy);
        if let Some(p) = self.prints.borrow_mut().get(&key) {
            return Some(((x, y), p));
        }
        let layout = self.layout(text, px, font, center, w).ok()?;
        // Letters may lean out of their box a little.
        let lean = (px * 0.75 * scale).ceil() as i32 + 1;
        let (wide, tall) = ((w * scale).ceil() as i32 + 2 * lean, (4. * px * scale).ceil() as i32 + 1);
        let part = |shift: u32| ((color >> shift) & 255) as f32 / 255.;
        let px = unsafe {
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: wide,
                    biHeight: -tall,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = null_mut();
            let dib = CreateDIBSection(None, &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let dc = CreateCompatibleDC(None);
            let old = SelectObject(dc, dib.into());
            let done = self.draw(&layout, &Spot {
                dc,
                area: RECT { left: 0, top: 0, right: wide, bottom: tall },
                scale,
                moved: (lean as f32 + fx as f32 / 64., fy as f32 / 64.),
                origin: (0., 0.),
                clip: None,
                color: D2D1_COLOR_F { r: part(16), g: part(8), b: part(0), a: part(24) },
            });
            let _ = GdiFlush();
            let px = done.then(|| std::slice::from_raw_parts(bits.cast::<[u8; 4]>(), (wide * tall) as usize).to_vec());
            SelectObject(dc, old);
            let _ = DeleteDC(dc);
            let _ = DeleteObject(dib.into());
            px?
        };
        let made = std::rc::Rc::new(Print::cut(&px, wide as usize, (-lean, 0)));
        self.prints.borrow_mut().put(key, made.clone());
        Some(((x, y), made))
    }
    fn target(&self) -> windows::core::Result<ID2D1DCRenderTarget> {
        if let Some(t) = self.target.borrow().as_ref() {
            return Ok(t.clone());
        }
        let wanted = D2D1_RENDER_TARGET_PROPERTIES {
            // The pixels are in main memory; the graphics card would only add two copies.
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.,
            dpiY: 96.,
            ..Default::default()
        };
        unsafe {
            let t = self.factory.CreateDCRenderTarget(&wanted)?;
            // ClearType needs an opaque ground.
            t.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            *self.target.borrow_mut() = Some(t.clone());
            Ok(t)
        }
    }
    fn attempt(&self, layout: &IDWriteTextLayout, spot: &Spot) -> windows::core::Result<()> {
        unsafe {
            let t = self.target()?;
            t.BindDC(spot.dc, &spot.area)?;
            let brush = t.CreateSolidColorBrush(&spot.color, None)?;
            // The crate of these two types is not a dependency, so they cannot be named.
            let mut place = D2D1_BRUSH_PROPERTIES::default().transform;
            (place.M11, place.M22) = (spot.scale, spot.scale);
            place.M31 = spot.moved.0 - spot.area.left as f32;
            place.M32 = spot.moved.1 - spot.area.top as f32;
            let mut origin = D2D1_ELLIPSE::default().point;
            (origin.X, origin.Y) = spot.origin;
            t.BeginDraw();
            t.SetTransform(&place);
            if let Some(clip) = &spot.clip {
                t.PushAxisAlignedClip(clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            }
            t.DrawTextLayout(origin, layout, &brush, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
            if spot.clip.is_some() {
                t.PopAxisAlignedClip();
            }
            t.EndDraw(None, None)
        }
    }
    fn draw(&self, layout: &IDWriteTextLayout, spot: &Spot) -> bool {
        for _ in 0..2 {
            let Err(e) = self.attempt(layout, spot) else {
                #[cfg(test)]
                self.drawn.set(self.drawn.get() + 1);
                return true;
            };
            self.target.take();
            if e.code() != D2DERR_RECREATE_TARGET {
                break;
            }
        }
        false
    }
}
pub struct Painter {
    families: [*mut GpFontFamily; 4],
    formats: [*mut GpStringFormat; 2],
    /// Without it text is drawn by GDI+.
    glyphs: Option<Glyphs>,
}
impl Painter {
    pub fn new() -> Self {
        unsafe {
            let families = [
                w!("Segoe UI"),
                w!("Segoe UI Semibold"),
                w!("Segoe Fluent Icons"),
                w!("Microsoft YaHei UI"),
            ]
            .map(|name| {
                let mut f = null_mut();
                GdipCreateFontFamilyFromName(name, null_mut(), &mut f);
                f
            });
            let formats = [StringAlignmentNear, StringAlignmentCenter].map(|align| {
                let mut f = null_mut();
                GdipCreateStringFormat(StringFormatFlagsNoWrap.0, 0, &mut f);
                GdipSetStringFormatAlign(f, align);
                GdipSetStringFormatLineAlign(f, StringAlignmentCenter);
                GdipSetStringFormatTrimming(f, StringTrimmingEllipsisCharacter);
                f
            });
            Self {
                families,
                formats,
                glyphs: Glyphs::new().ok(),
            }
        }
    }
    /// How wide a line of text is.
    pub fn measure(&self, s: &str, px: f32, font: usize) -> f32 {
        let data: Vec<u16> = s.encode_utf16().collect();
        let about = || s.chars().map(|c| if c as u32 > 0x2e80 { px } else { px * 0.56 }).sum();
        self.glyphs.as_ref().and_then(|g| g.measure(&data, px, font)).unwrap_or_else(about)
    }
    pub fn surface(&self, w: f32, h: f32, scale: f32) -> Option<Canvas<'_>> {
        unsafe {
            let size = SIZE {
                cx: (w * scale).round() as i32,
                cy: (h * scale).round() as i32,
            };
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: size.cx,
                    biHeight: -size.cy,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = null_mut();
            let dib = CreateDIBSection(None, &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let dc = CreateCompatibleDC(None);
            let old = SelectObject(dc, dib.into());
            let mut bmp = null_mut();
            // PixelFormat32bppPARGB, as required by AC_SRC_ALPHA.
            GdipCreateBitmapFromScan0(
                size.cx,
                size.cy,
                size.cx * 4,
                0xE200B,
                Some(bits.cast()),
                &mut bmp,
            );
            let mut g = null_mut();
            GdipGetImageGraphicsContext(bmp.cast(), &mut g);
            let canvas = Canvas {
                bits: bits.cast(),
                scale,
                moved: Cell::new((0., 0.)),
                rolls: Cell::new(None),
                apart: Cell::new(false),
                roll: Default::default(),
                beds: Default::default(),
                size,
                dib,
                dc,
                old,
                bmp,
                g,
                painter: self,
            };
            if g.is_null() {
                return None;
            }
            GdipGraphicsClear(g, 0);
            GdipScaleWorldTransform(g, scale, scale, MatrixOrderPrepend);
            GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
            GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
            GdipSetTextRenderingHint(g, TextRenderingHintAntiAlias);
            Some(canvas)
        }
    }
}
impl Drop for Painter {
    fn drop(&mut self) {
        unsafe {
            for f in self.families {
                GdipDeleteFontFamily(f);
            }
            for f in self.formats {
                GdipDeleteStringFormat(f);
            }
        }
    }
}
/// A title too long for its place, which was left off the page.
#[derive(Clone, Debug, PartialEq)]
pub struct Roll {
    text: Vec<u16>,
    /// Where it begins, and its middle, in pixels of the page.
    at: (f32, f32),
    px: f32,
    /// How wide it is, and how much of that is seen.
    full: f32,
    width: f32,
}
/// All of such a title, and the place on the page it is seen through.
pub struct Strip {
    pub ink: (u32, u32, Vec<u8>),
    /// Left, top, width and height in whole pixels.
    pub place: [f32; 4],
    /// So much of the picture lies left of the place before the title has moved.
    pub lead: f32,
    /// Towards both ends of the place it fades over so many pixels. Without a glow it just ends there.
    pub soft: f32,
}
/// Wider pictures than this are not made.
const WIDEST: f32 = 8000.;
impl Painter {
    pub fn strip(&self, r: &Roll, scale: f32, glow: f32) -> Option<Strip> {
        // Letters lean out a little, and the glow reaches further than they do.
        let (lean, reach) = ((r.px * 0.75 * scale).ceil() + 1., if glow > 0. { (12. * scale).ceil() } else { 0. });
        // The glow does not stop short at the ends. There is as much room left beside a title.
        let soft = if glow > 0. { (5. * scale).round() } else { 0. };
        let (left, right) = (r.at.0.floor(), (r.at.0 + r.width * scale).ceil());
        let (top, bottom) = ((r.at.1 - r.px * scale).floor() - reach, (r.at.1 + r.px * scale).ceil() + reach);
        let from = left - lean - reach;
        let (w, h) = ((r.full * scale).ceil() + 2. * (lean + reach), bottom - top);
        let c = self.surface(w / scale, h / scale, scale)?;
        // It is painted once, so there is no use in keeping its letters as well.
        let all = Some([0., 0., w / scale, h / scale]);
        if !c.direct(&r.text, (r.at.0 - from) / scale, (r.at.1 - top) / scale, r.full, r.px, BOLD, INK, false, all) {
            return None;
        }
        Some(Strip { ink: c.lit(glow), place: [left - soft, top, right - left + 2. * soft, h], lead: left - soft - from, soft })
    }
}
pub struct Canvas<'a> {
    bits: *mut u8,
    scale: f32,
    /// The sum of all `shift` calls, in pixels.
    moved: Cell<(f32, f32)>,
    /// The width of a title that is too long for its place, and that of the place.
    pub rolls: Cell<Option<(f32, f32)>>,
    /// Leave such a title off the page: whoever paints it puts it on a layer of its own.
    pub apart: Cell<bool>,
    pub roll: std::cell::RefCell<Option<Roll>>,
    /// Places that glow in their own way: x, y, width, height in pixels, and how much ink counts there.
    beds: std::cell::RefCell<Vec<([f32; 4], f32)>>,
    size: SIZE,
    dib: HBITMAP,
    dc: HDC,
    old: HGDIOBJ,
    bmp: *mut GpBitmap,
    g: *mut GpGraphics,
    painter: &'a Painter,
}
impl Drop for Canvas<'_> {
    fn drop(&mut self) {
        unsafe {
            if !self.g.is_null() {
                GdipDeleteGraphics(self.g);
            }
            if !self.bmp.is_null() {
                GdipDisposeImage(self.bmp.cast());
            }
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.dib.into());
            let _ = DeleteDC(self.dc);
        }
    }
}
unsafe fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> *mut GpPath {
    let mut p = null_mut();
    GdipCreatePath(FillModeWinding, &mut p);
    let d = (r * 2.).min(w).min(h);
    for (a, b, start) in [
        (x, y, 180.),
        (x + w - d, y, 270.),
        (x + w - d, y + h - d, 0.),
        (x, y + h - d, 90.),
    ] {
        GdipAddPathArc(p, a, b, d, d, start, 90.);
    }
    GdipClosePathFigure(p);
    p
}
/// A line without its first and last `r`.
fn trim(line: &[(f32, f32)], r: f32) -> Vec<(f32, f32)> {
    let cut = |points: &mut Vec<(f32, f32)>| {
        let mut left = r;
        while points.len() > 1 {
            let (p, q) = (points[points.len() - 1], points[points.len() - 2]);
            let d = (p.0 - q.0).hypot(p.1 - q.1);
            if d > left {
                let k = left / d;
                let last = points.len() - 1;
                points[last] = (p.0 + (q.0 - p.0) * k, p.1 + (q.1 - p.1) * k);
                return;
            }
            left -= d;
            points.pop();
        }
    };
    let mut points = line.to_vec();
    cut(&mut points);
    points.reverse();
    cut(&mut points);
    points.reverse();
    points
}
/// The same line with `n` points, evenly spaced.
fn even(line: &[(f32, f32)], n: usize) -> Vec<(f32, f32)> {
    let far = |p: &[(f32, f32)]| (p[1].0 - p[0].0).hypot(p[1].1 - p[0].1);
    let whole: f32 = line.windows(2).map(far).sum();
    let (mut i, mut before) = (0, 0.);
    (0..n)
        .map(|k| {
            let want = whole * k as f32 / (n - 1) as f32;
            while i + 2 < line.len() && before + far(&line[i..i + 2]) < want {
                before += far(&line[i..i + 2]);
                i += 1
            }
            let Some(&[p, q]) = line.get(i..i + 2).and_then(|v| v.first_chunk()) else { return line[0] };
            let t = ((want - before) / far(&[p, q]).max(0.0001)).clamp(0., 1.);
            (p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t)
        })
        .collect()
}
/// A band given by its two long sides, with rounded corners. With `points` each side gets that many.
pub fn outline(one: &[(f32, f32)], other: &[(f32, f32)], r: f32, points: Option<usize>) -> Outline {
    let side = |line| {
        let line = trim(line, r);
        points.map_or(line.clone(), |n| even(&line, n))
    };
    let (a, b) = (side(one), side(other));
    let toward = |from: (f32, f32), to: (f32, f32)| {
        let d = (to.0 - from.0).hypot(to.1 - from.1).max(0.01);
        let k = (r / d).min(0.5);
        (from.0 + (to.0 - from.0) * k, from.1 + (to.1 - from.1) * k)
    };
    let turn = |p: (f32, f32), c: (f32, f32), q: (f32, f32)| {
        let near = |e: (f32, f32)| (e.0 + (c.0 - e.0) * 0.56, e.1 + (c.1 - e.1) * 0.56);
        Step::Turn([near(p), near(q), q])
    };
    let (a0, a1) = (one[0], one[one.len() - 1]);
    let (b0, b1) = (other[0], other[other.len() - 1]);
    let mut steps: Vec<_> = a[1..].iter().map(|p| Step::Line(*p)).collect();
    steps.push(turn(a[a.len() - 1], a1, toward(a1, b1)));
    steps.push(Step::Line(toward(b1, a1)));
    steps.push(turn(toward(b1, a1), b1, b[b.len() - 1]));
    steps.extend(b[..b.len() - 1].iter().rev().map(|p| Step::Line(*p)));
    steps.push(turn(b[0], b0, toward(b0, a0)));
    steps.push(Step::Line(toward(a0, b0)));
    steps.push(turn(toward(a0, b0), a0, a[0]));
    Outline { start: a[0], steps }
}
impl Canvas<'_> {
    pub fn blit(mut self, dc: HDC) {
        unsafe {
            GdipDeleteGraphics(self.g);
            self.g = null_mut();
            GdipDisposeImage(self.bmp.cast());
            self.bmp = null_mut();
            let _ = AlphaBlend(
                dc,
                0,
                0,
                self.size.cx,
                self.size.cy,
                self.dc,
                0,
                0,
                self.size.cx,
                self.size.cy,
                BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                },
            );
        }
    }
    /// The finished picture, premultiplied BGRA.
    /// What is drawn, with a glow around it as strong as `by`.
    pub fn lit(&self, by: f32) -> (u32, u32, Vec<u8>) {
        let mut px = self.pixels();
        glow(&mut px, &self.beds.borrow(), 4. * self.scale, by, !crate::glass::dark());
        px
    }
    /// Here ink counts as `v` for the glow, whatever is drawn.
    pub fn bed(&self, x: f32, y: f32, w: f32, h: f32, v: f32) {
        let (s, (dx, dy)) = (self.scale, self.moved.get());
        self.beds.borrow_mut().push(([x * s + dx, y * s + dy, w * s, h * s], v))
    }
    pub fn pixels(&self) -> (u32, u32, Vec<u8>) {
        unsafe {
            GdipFlush(self.g, FlushIntentionSync);
            let _ = GdiFlush();
            let n = (self.size.cx * self.size.cy * 4) as usize;
            (self.size.cx as u32, self.size.cy as u32, std::slice::from_raw_parts(self.bits, n).to_vec())
        }
    }
    /// Invisible, but there for the mouse.
    pub fn touch(&self) {
        self.wash(0x01000000)
    }
    pub fn wash(&self, color: u32) {
        unsafe {
            GdipGraphicsClear(self.g, color);
        }
    }
    pub fn present(mut self, hwnd: HWND, point: POINT) -> bool {
        unsafe {
            GdipDeleteGraphics(self.g);
            self.g = null_mut();
            GdipDisposeImage(self.bmp.cast());
            self.bmp = null_mut();
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
                BlendFlags: 0,
            };
            UpdateLayeredWindow(
                hwnd,
                None,
                Some(&point),
                Some(&self.size),
                Some(self.dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .is_ok()
        }
    }
    pub fn rect(&self, x: f32, y: f32, w: f32, h: f32, r: f32, color: u32) {
        if w >= 0.2 && h >= 0.2 {
            self.rect_raw(x, y, w, h, r, crate::glass::neutral(color))
        }
    }
    fn gradient(&self, bounds: [f32; 4], radius: f32, stops: &[u32], mode: LinearGradientMode) {
        unsafe {
            let [x, y, w, h] = bounds;
            let rect = RectF {
                X: x,
                Y: y,
                Width: w,
                Height: h,
            };
            let mut brush = null_mut();
            GdipCreateLineBrushFromRect(
                &rect,
                stops[0],
                stops[stops.len() - 1],
                mode,
                WrapModeTileFlipXY,
                &mut brush,
            );
            if brush.is_null() {
                return;
            }
            let pos: Vec<f32> = (0..stops.len())
                .map(|i| i as f32 / (stops.len() - 1) as f32)
                .collect();
            let stops: Vec<_> = stops.iter().copied().map(crate::glass::neutral).collect();
            GdipSetLinePresetBlend(brush, stops.as_ptr(), pos.as_ptr(), pos.len() as i32);
            let path = rounded(x, y, w, h, radius);
            GdipFillPath(self.g, brush.cast(), path);
            GdipDeletePath(path);
            GdipDeleteBrush(brush.cast());
        }
    }
    /// The last minute of a load as a line, over a temperature as an area, as on the taskbar: `heights` 0-1 from
    /// left to right, each at its own place. Above a mark the line has the colour of that mark.
    pub fn graph(&self, [x, y, w, h]: [f32; 4], load: &[(f32, f32)], heat: &[(f32, f32, u32)], [amber, red]: [f32; 2]) {
        use crate::glass::neutral;
        let at = |(t, v): (f32, f32)| (x + t * w, y + h - v.clamp(0., 1.) * h);
        let [low, high] = [signal(75., 75., 90., INK), signal(90., 75., 90., INK)].map(neutral);
        unsafe {
            let point = |x: f32, y: f32| PointF { X: x, Y: y };
            let curve = |points: &[(f32, f32)]| {
                let mut path = null_mut();
                GdipCreatePath(FillModeAlternate, &mut path);
                for p in points.windows(2) {
                    let (a, b) = (at(p[0]), at(p[1]));
                    let middle = (a.0 + b.0) / 2.;
                    GdipAddPathBezier(path, a.0, a.1, middle, a.1, middle, b.1, b.0, b.1);
                }
                path
            };
            let brush = |from: PointF, to: PointF, stops: &[(f32, u32)]| {
                let mut brush = null_mut();
                GdipCreateLineBrush(&from, &to, stops[0].1, stops[stops.len() - 1].1, WrapModeTileFlipXY, &mut brush);
                if !brush.is_null() {
                    let (pos, colors): (Vec<f32>, Vec<u32>) = stops.iter().copied().unzip();
                    GdipSetLinePresetBlend(brush, colors.as_ptr(), pos.as_ptr(), pos.len() as i32);
                }
                brush
            };
            let edge = rounded(x, y, w, h, 9.);
            GdipSetClipPath(self.g, edge, CombineModeReplace);
            GdipDeletePath(edge);
            if let [first, .., last] = heat {
                let points: Vec<_> = heat.iter().map(|p| (p.0, p.1)).collect();
                let path = curve(&points);
                let (left, right) = (at(points[0]).0, at(points[points.len() - 1]).0);
                GdipAddPathLine(path, right, y + h, left, y + h);
                GdipClosePathFigure(path);
                // A stop is only needed where the colour changes.
                let wide = (last.0 - first.0).max(1e-3);
                let mut stops: Vec<(f32, u32)> = vec![(0., first.2)];
                for i in 1..heat.len() - 1 {
                    let t = (heat[i].0 - first.0) / wide;
                    if (heat[i].2 != heat[i - 1].2 || heat[i].2 != heat[i + 1].2) && t > stops[stops.len() - 1].0 && t < 1. {
                        stops.push((t, heat[i].2))
                    }
                }
                stops.push((1., last.2));
                let b = brush(point(left, y), point(right.max(left + 0.1), y), &stops);
                GdipFillPath(self.g, b.cast(), path);
                GdipDeleteBrush(b.cast());
                GdipDeletePath(path);
            }
            for (mark, color) in [(amber, low), (red, high)] {
                let line = y + h - mark * h;
                let mut pen = null_mut();
                GdipCreatePen1(color, 1. / self.scale, UnitWorld, &mut pen);
                // Crisp: one pixel, not a blur of two.
                GdipSetSmoothingMode(self.g, SmoothingModeNone);
                GdipDrawLine(self.g, pen, x, line, x + w, line);
                GdipSetSmoothingMode(self.g, SmoothingModeAntiAlias);
                GdipDeletePen(pen);
            }
            if load.len() > 1 {
                let path = curve(load);
                let calm = neutral(ACCENT);
                let b = brush(point(x, y - 1.), point(x, y + h + 1.), &[(0., high), (1. - red, high), (1. - amber, low), (1. - amber + 0.004, calm), (1., calm)]);
                let mut pen = null_mut();
                GdipCreatePen2(b.cast(), 1.8, UnitWorld, &mut pen);
                GdipSetPenLineJoin(pen, LineJoinRound);
                GdipDrawPath(self.g, pen, path);
                GdipDeletePen(pen);
                GdipDeleteBrush(b.cast());
                GdipDeletePath(path);
            }
            GdipResetClip(self.g);
        }
    }
    /// The whole surface becomes one piece of glass. Call it before anything else is drawn.
    pub fn pill(&self, w: f32, h: f32) {
        self.sheet(w, h, !crate::glass::live())
    }
    /// Glass for an ordinary window, where nothing is blurred behind it.
    pub fn slab(&self, w: f32, h: f32) {
        self.sheet(w, h, true)
    }
    fn sheet(&self, w: f32, h: f32, opaque: bool) {
        let radius = if w == h {
            w / 2.
        } else {
            (h * 0.5).min(crate::glass::RADIUS)
        };
        let (cx, cy) = (self.size.cx, self.size.cy);
        let key = (
            cx,
            cy,
            self.scale.to_bits(),
            radius.to_bits(),
            opaque,
            crate::glass::dark(),
            crate::glass::revision(),
        );
        let pixels = SHEETS.with_borrow_mut(|kept| {
            if let Some(found) = kept.iter().find(|s| s.0 == key) {
                return found.1.clone();
            }
            let made = std::rc::Rc::new(crate::glass::sheet(
                cx as usize,
                cy as usize,
                self.scale,
                radius,
                opaque,
            ));
            if kept.len() >= 12 {
                // Old looks first, then the smallest: the small island changes its width all the time, and the
                // open one takes long enough to make for the eye to notice.
                let least = (0..kept.len()).min_by_key(|&i| {
                    let k = &kept[i].0;
                    ((k.5, k.6) == (key.5, key.6), i64::from(k.0) * i64::from(k.1))
                });
                kept.remove(least.unwrap_or(0));
            }
            kept.push((key, made.clone()));
            made
        });
        unsafe {
            GdipFlush(self.g, FlushIntentionSync);
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), self.bits.cast(), pixels.len());
        }
    }
    /// A raised piece of glass: what is chosen or under the pointer.
    pub fn lens(&self, x: f32, y: f32, w: f32, h: f32, r: f32) {
        self.rect_raw(x, y + 0.7, w, h, r, 0x05000000);
        self.gradient(
            [x, y, w, h],
            r,
            &[0xf4ffffff, 0x8cffffff, 0xb4ffffff],
            LinearGradientModeForwardDiagonal,
        );
        self.gradient(
            [x + 1., y + 1., w - 2., h - 2.],
            r - 1.,
            &[0x8cffffff, 0x52ffffff, 0x38ffffff, 0x66ffffff],
            LinearGradientModeVertical,
        );
    }
    /// One whole step of a band, given by its two long sides, with rounded corners.
    pub fn segment(&self, one: &[(f32, f32)], other: &[(f32, f32)], r: f32) {
        unsafe {
            let mut path = null_mut();
            GdipCreatePath(FillModeWinding, &mut path);
            let o = outline(one, other, r, None);
            let mut at = o.start;
            for s in &o.steps {
                at = match *s {
                    Step::Line(p) => {
                        GdipAddPathLine(path, at.0, at.1, p.0, p.1);
                        p
                    }
                    Step::Turn([m, n, q]) => {
                        GdipAddPathBezier(path, at.0, at.1, m.0, m.1, n.0, n.1, q.0, q.1);
                        q
                    }
                }
            }
            GdipClosePathFigure(path);
            self.raise(path);
            GdipDeletePath(path);
        }
    }
    // The look of `lens` for any outline.
    unsafe fn raise(&self, path: *mut GpPath) {
        let mut bounds = RectF::default();
        GdipGetPathWorldBounds(path, &mut bounds, null_mut(), null_mut());
        let mut brush = null_mut();
        let ends = [0xe0ffffffu32, 0x92ffffff, 0xacffffff].map(crate::glass::neutral);
        GdipCreateLineBrushFromRect(
            &bounds,
            ends[0],
            ends[2],
            LinearGradientModeForwardDiagonal,
            WrapModeTileFlipXY,
            &mut brush,
        );
        if !brush.is_null() {
            GdipSetLinePresetBlend(brush, ends.as_ptr(), [0f32, 0.55, 1.].as_ptr(), 3);
            GdipFillPath(self.g, brush.cast(), path);
            GdipDeleteBrush(brush.cast());
        }
        for (color, width) in [(0x06000000u32, 1.2), (0xe6ffffff, 0.9)] {
            let mut pen = null_mut();
            let color = if color & 0xffffff == 0 { color } else { crate::glass::neutral(color) };
            GdipCreatePen1(color, width, UnitPixel, &mut pen);
            GdipDrawPath(self.g, pen, path);
            GdipDeletePen(pen);
        }
    }
    pub fn rect_raw(&self, x: f32, y: f32, w: f32, h: f32, r: f32, color: u32) {
        unsafe {
            let p = rounded(x, y, w, h, r);
            let mut brush = null_mut();
            GdipCreateSolidFill(color, &mut brush);
            GdipFillPath(self.g, brush.cast(), p);
            GdipDeleteBrush(brush.cast());
            GdipDeletePath(p);
        }
    }
    pub fn line(&self, x: f32, y: f32, x2: f32, y2: f32, col: u32, width: f32) {
        unsafe {
            let mut pen = null_mut();
            GdipCreatePen1(crate::glass::neutral(col), width, UnitPixel, &mut pen);
            GdipDrawLine(self.g, pen, x, y, x2, y2);
            GdipDeletePen(pen);
        }
    }
    /// The mark of Claude: rays around a point.
    pub fn spark(&self, cx: f32, cy: f32, px: f32, col: u32) {
        for i in 0..11 {
            let (s, c) = (std::f32::consts::TAU * i as f32 / 11.).sin_cos();
            let far = px * if i % 2 == 0 { 0.5 } else { 0.43 };
            self.line(cx + s * px * 0.1, cy - c * px * 0.1, cx + s * far, cy - c * far, col, px * 0.095);
        }
    }
    /// The sunken middle of the expanded island, open at the top.
    pub fn inset(&self) {
        unsafe {
            let outline = |grow: f32| {
                let mut p = null_mut();
                GdipCreatePath(FillModeWinding, &mut p);
                let (l, r, b, d) = (48. - grow, crate::ui::WIDTH - 48. + grow, 180. + grow, 48. + 2. * grow);
                GdipAddPathLine(p, l, 1.2, l, b - d / 2.);
                GdipAddPathArc(p, l, b - d, d, d, 180., -90.);
                GdipAddPathArc(p, r - d, b - d, d, d, 90., -90.);
                GdipAddPathLine(p, r, b - d / 2., r, 1.2);
                p
            };
            let face = outline(0.);
            let mut fill = null_mut();
            GdipCreateSolidFill(if crate::glass::dark() { 0x0a000000 } else { 0x30ffffff }, &mut fill);
            GdipFillPath(self.g, fill.cast(), face);
            GdipDeleteBrush(fill.cast());
            GdipDeletePath(face);
            // Shade falls inward from the lip, whose far side catches the light.
            for (grow, color, width) in [
                (-3.6, 0x01000000, 3.),
                (-2.2, 0x02000000, 2.4),
                (-0.9, 0x04000000, 1.6),
                (0., 0x0d000000, 1.),
                (1., if crate::glass::dark() { 0x34ffffff } else { 0xd8ffffff }, 1.),
                (2.1, if crate::glass::dark() { 0x0fffffff } else { 0x3cffffff }, 1.4),
            ] {
                let p = outline(grow);
                let mut pen = null_mut();
                GdipCreatePen1(color, width, UnitPixel, &mut pen);
                GdipDrawPath(self.g, pen, p);
                GdipDeletePen(pen);
                GdipDeletePath(p);
            }
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub fn text(
        &self,
        s: &str,
        x: f32,
        cy: f32,
        w: f32,
        px: f32,
        font: usize,
        color: u32,
        center: bool,
    ) {
        if s.is_empty() || w < 2. {
            return;
        }
        let data: Vec<u16> = s.encode_utf16().collect();
        if !self.direct(&data, x, cy, w, px, font, color, center, None) {
            self.plain(&data, x, cy, w, px, font, color, center)
        }
    }
    pub fn measure(&self, s: &str, px: f32, font: usize) -> f32 {
        self.painter.measure(s, px, font)
    }
    /// Text that ends at `right`.
    #[allow(clippy::too_many_arguments)]
    pub fn right(&self, s: &str, right: f32, cy: f32, w: f32, px: f32, font: usize, color: u32) {
        let data: Vec<u16> = s.encode_utf16().collect();
        let wide = self.painter.glyphs.as_ref().and_then(|g| g.measure(&data, px, font));
        let wide = wide.unwrap_or(px * 0.56 * data.len() as f32).min(w);
        self.text(s, right - wide - px / 6., cy, wide + px / 3. + 1., px, font, color, false)
    }
    /// Put something drawn before on top of what is there.
    fn lay(&self, p: &Print, (x, y): (i32, i32)) {
        if p.wide == 0 {
            return;
        }
        let (x, y) = (x + p.at.0, y + p.at.1);
        let (from, to) = ((-x).clamp(0, p.wide as i32) as usize, (self.size.cx - x).clamp(0, p.wide as i32) as usize);
        if from >= to {
            return;
        }
        let all = unsafe {
            // GDI+ may still be at work on the same pixels.
            GdipFlush(self.g, FlushIntentionSync);
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits.cast::<[u8; 4]>(), (self.size.cx * self.size.cy) as usize)
        };
        for (row, line) in p.px.chunks_exact(p.wide).enumerate() {
            let y = y + row as i32;
            if !(0..self.size.cy).contains(&y) {
                continue;
            }
            let start = (y * self.size.cx + x + from as i32) as usize;
            for (below, over) in all[start..][..to - from].iter_mut().zip(&line[from..to]) {
                match over[3] {
                    0 => {}
                    255 => *below = *over,
                    a => {
                        let rest = 255 - a as u32;
                        for (b, o) in below.iter_mut().zip(over) {
                            *b = o.saturating_add(((*b as u32 * rest + 127) / 255) as u8)
                        }
                    }
                }
            }
        }
    }
    /// Text by Direct2D, inside `clip` (x, y, width, height). False when it cannot be done.
    #[allow(clippy::too_many_arguments)]
    fn direct(
        &self,
        data: &[u16],
        x: f32,
        cy: f32,
        w: f32,
        px: f32,
        font: usize,
        color: u32,
        center: bool,
        clip: Option<[f32; 4]>,
    ) -> bool {
        let Some(glyphs) = &self.painter.glyphs else {
            return false;
        };
        // GDI+ starts a sixth of the size further in, and everything is laid out for that.
        let inset = if center { 0. } else { px / 6. };
        let moved = self.moved.get();
        if clip.is_none() {
            let at = ((x + inset) * self.scale + moved.0, (cy - 2. * px) * self.scale + moved.1);
            let color = crate::glass::neutral(color);
            let Some((at, print)) = glyphs.print(data, px, font, color, center, (w - inset).max(0.), self.scale, at) else {
                return false;
            };
            self.lay(&print, at);
            return true;
        }
        let Ok(layout) = glyphs.layout(data, px, font, center, (w - inset).max(0.)) else {
            return false;
        };
        let clip = clip.map(|[x, y, w, h]| D2D_RECT_F {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        });
        // Letters may lean out of their box a little.
        let mut seen = D2D_RECT_F {
            left: x - px / 2.,
            top: cy - 2. * px,
            right: x + w + px / 2.,
            bottom: cy + 2. * px,
        };
        if let Some(c) = &clip {
            seen = D2D_RECT_F {
                left: seen.left.max(c.left),
                top: seen.top.max(c.top),
                right: seen.right.min(c.right),
                bottom: seen.bottom.min(c.bottom),
            };
        }
        let area = RECT {
            left: ((seen.left * self.scale + moved.0).floor() as i32).max(0),
            top: ((seen.top * self.scale + moved.1).floor() as i32).max(0),
            right: ((seen.right * self.scale + moved.0).ceil() as i32).min(self.size.cx),
            bottom: ((seen.bottom * self.scale + moved.1).ceil() as i32).min(self.size.cy),
        };
        if area.left >= area.right || area.top >= area.bottom {
            return true;
        }
        let color = crate::glass::neutral(color);
        let part = |shift: u32| ((color >> shift) & 255) as f32 / 255.;
        let spot = Spot {
            dc: self.dc,
            area,
            scale: self.scale,
            moved,
            origin: (x + inset, cy - 2. * px),
            clip,
            color: D2D1_COLOR_F {
                r: part(16),
                g: part(8),
                b: part(0),
                a: part(24),
            },
        };
        unsafe {
            // Both write the same pixels, so each has to finish before the other starts.
            GdipFlush(self.g, FlushIntentionSync);
            let done = glyphs.draw(&layout, &spot);
            let _ = GdiFlush();
            done
        }
    }
    /// Text by GDI+.
    #[allow(clippy::too_many_arguments)]
    fn plain(
        &self,
        data: &[u16],
        x: f32,
        cy: f32,
        w: f32,
        px: f32,
        font: usize,
        color: u32,
        center: bool,
    ) {
        unsafe {
            let f = self.font(data, px, font);
            let mut b = null_mut();
            GdipCreateSolidFill(crate::glass::neutral(color), &mut b);
            let bounds = RectF {
                X: x,
                Y: cy - px,
                Width: w,
                Height: 2. * px,
            };
            GdipDrawString(
                self.g,
                PCWSTR(data.as_ptr()),
                data.len() as i32,
                f,
                &bounds,
                self.painter.formats[center as usize],
                b.cast(),
            );
            GdipDeleteBrush(b.cast());
            GdipDeleteFont(f);
        }
    }
    unsafe fn font(&self, text: &[u16], px: f32, font: usize) -> *mut GpFont {
        let mut f = null_mut();
        if font != ICON && han(text) && !self.painter.families[HAN].is_null() {
            let style = if font == BOLD { FontStyleBold.0 } else { 0 };
            GdipCreateFont(self.painter.families[HAN], px, style, UnitPixel, &mut f);
        }
        if f.is_null() {
            GdipCreateFont(self.painter.families[font], px, 0, UnitPixel, &mut f);
        }
        f
    }
    pub fn icon(&self, s: &str, cx: f32, cy: f32, px: f32, color: u32) {
        let Some(ops) = crate::coolicons::get(s) else {
            self.text(s, cx - px, cy, px * 2., px, ICON, color, true);
            return;
        };
        unsafe {
            let mut path = null_mut();
            GdipCreatePath(FillModeWinding, &mut path);
            let factor = px * 1.10 / 2400.;
            let x = |v: i16| cx + (v as f32 - 1200.) * factor;
            let y = |v: i16| cy + (v as f32 - 1200.) * factor;
            let mut i = 0;
            let (mut a, mut b) = (0., 0.);
            while i < ops.len() {
                let k = ops[i];
                i += 1;
                match k {
                    0 => {
                        GdipStartPathFigure(path);
                        a = x(ops[i]);
                        b = y(ops[i + 1]);
                        i += 2;
                    }
                    1 => {
                        let (xx, yy) = (x(ops[i]), y(ops[i + 1]));
                        GdipAddPathLine(path, a, b, xx, yy);
                        (a, b) = (xx, yy);
                        i += 2;
                    }
                    2 => {
                        let (xx, yy) = (x(ops[i + 4]), y(ops[i + 5]));
                        GdipAddPathBezier(
                            path,
                            a,
                            b,
                            x(ops[i]),
                            y(ops[i + 1]),
                            x(ops[i + 2]),
                            y(ops[i + 3]),
                            xx,
                            yy,
                        );
                        (a, b) = (xx, yy);
                        i += 6;
                    }
                    _ => {
                        GdipClosePathFigure(path);
                    }
                }
            }
            let mut pen = null_mut();
            GdipCreatePen1(crate::glass::neutral(color), px * 0.088, UnitPixel, &mut pen);
            GdipSetPenLineJoin(pen, LineJoinRound);
            GdipSetPenStartCap(pen, LineCapRound);
            GdipSetPenEndCap(pen, LineCapRound);
            GdipDrawPath(self.g, pen, path);
            GdipDeletePen(pen);
            GdipDeletePath(path);
        }
    }
    pub fn art(&self, cover: &Option<Cover>, x: f32, y: f32, size: f32) {
        // A picture is seen on anything.
        self.bed(x - 1., y - 1., size + 2., size + 2., 0.);
        let Some(c) = cover else {
            self.rect_raw(x, y, size, size, size * 0.25, 0xff55585c);
            return self.icon("\u{e90b}", x + size / 2., y + size / 2., size * 0.54, 0xffeff9ff);
        };
        // Making a picture small takes long, and it is the same one every time.
        let moved = self.moved.get();
        let ((left, fx), (top, fy)) = (whole(x * self.scale + moved.0), whole(y * self.scale + moved.1));
        let key = (size.to_bits(), self.scale.to_bits(), fx, fy);
        if !c.prints.borrow().iter().any(|p| p.0 == key) {
            let Some(own) = self.painter.surface(size + 2., size + 2., self.scale) else { return };
            own.shift(fx as f32 / 64. / self.scale - x, fy as f32 / 64. / self.scale - y);
            own.shrink(c, x, y, size);
            let (w, _, px) = own.pixels();
            let mut kept = c.prints.borrow_mut();
            if kept.len() >= 6 {
                kept.remove(0);
            }
            kept.push((key, Print::cut(px.as_chunks().0, w as usize, (0, 0))))
        }
        if let Some(p) = c.prints.borrow().iter().find(|p| p.0 == key) {
            self.lay(&p.1, (left, top))
        }
    }
    fn shrink(&self, c: &Cover, x: f32, y: f32, size: f32) {
        let r = size * 0.25;
        unsafe {
            let p = rounded(x, y, size, size, r);
            GdipSetClipPath(self.g, p, CombineModeReplace);
            let (a, b, s) = c.src;
            GdipDrawImageRectRectI(
                self.g,
                c.image,
                x as _,
                y as _,
                size as _,
                size as _,
                a,
                b,
                s,
                s,
                UnitPixel,
                null_mut(),
                0,
                null_mut(),
            );
            GdipResetClip(self.g);
            GdipDeletePath(p);
        }
    }
    pub fn shift(&self, x: f32, y: f32) {
        unsafe {
            GdipTranslateWorldTransform(self.g, x, y, MatrixOrderPrepend);
        }
        let (a, b) = self.moved.get();
        self.moved.set((a + x * self.scale, b + y * self.scale));
    }
    pub fn marquee(&self, s: &str, x: f32, cy: f32, width: f32, elapsed: f32, px: f32) {
        if s.is_empty() {
            return;
        }
        let data: Vec<u16> = s.encode_utf16().collect();
        let glyphs = self.painter.glyphs.as_ref();
        if let Some(wide) = glyphs.and_then(|g| g.measure(&data, px, BOLD)) {
            // The same margin on both sides.
            let full = (wide + px / 3.).ceil();
            self.rolls.set((full > width).then_some((full, width)));
            if full > width && self.apart.get() && full * self.scale < WIDEST {
                let (dx, dy) = self.moved.get();
                *self.roll.borrow_mut() = Some(Roll { text: data, at: (x * self.scale + dx, cy * self.scale + dy), px, full, width });
                return;
            }
            let left = x - title_offset(full, width, elapsed);
            let clip = Some([x, cy - px, width, px * 2.]);
            if self.direct(&data, left, cy, full, px, BOLD, INK, false, clip) {
                return;
            }
        }
        unsafe {
            let f = self.font(&data, px, BOLD);
            let mut bounds = RectF::default();
            GdipMeasureString(
                self.g,
                PCWSTR(data.as_ptr()),
                data.len() as i32,
                f,
                &RectF {
                    X: 0.,
                    Y: 0.,
                    Width: 10000.,
                    Height: 26.,
                },
                self.painter.formats[0],
                &mut bounds,
                null_mut(),
                null_mut(),
            );
            GdipDeleteFont(f);
            let full = bounds.Width.ceil() + 3.;
            self.rolls.set((full > width).then_some((full, width)));
            GdipSetClipRect(self.g, x, cy - px, width, px * 2., CombineModeReplace);
            let shift = title_offset(full, width, elapsed);
            self.plain(&data, x - shift, cy, full, px, BOLD, INK, false);
            GdipResetClip(self.g);
        }
    }
    pub fn bar(&self, x: f32, cy: f32, w: f32, p: f32, col: u32, knob: bool) {
        self.rect(x - 0.5, cy - 2., w + 1., 5., 2.5, 0xacffffff);
        self.gradient(
            [x, cy - 2.5, w, 4.5],
            2.2,
            &[0x8b596c80, 0x4f6a7f9a],
            LinearGradientModeVertical,
        );
        let fill = w * p.clamp(0., 1.);
        self.rect(x, cy - 2., fill, 4., 2., col);
        if knob {
            self.rect(x + fill - 5.5, cy - 4.5, 11., 11., 5.5, 0x550d1e35);
            self.lens(x + fill - 5., cy - 5., 10., 10., 5.)
        }
    }
}

#[cfg(test)]
impl Canvas<'_> {
    pub fn save(mut self, name: &str) {
        unsafe {
            GdipDeleteGraphics(self.g);
            self.g = null_mut();
            GdipDisposeImage(self.bmp.cast());
            self.bmp = null_mut();
            let n = (self.size.cx * self.size.cy * 4) as usize;
            let data = std::slice::from_raw_parts(self.bits, n);
            assert_eq!(data[3], 0);
            assert!(data.as_chunks::<4>().0.iter().filter(|p| p[3] != 0).count() > n / 8);
            let mut file = vec![0; 54];
            file[..2].copy_from_slice(b"BM");
            for (offset, value) in [
                (2, n as i32 + 54),
                (10, 54),
                (14, 40),
                (18, self.size.cx),
                (22, -self.size.cy),
                (26, 0x200001),
            ] {
                file[offset..offset + 4].copy_from_slice(&value.to_le_bytes())
            }
            let width = self.size.cx as usize;
            let height = self.size.cy as usize;
            for corner in [0, width - 1, width * (height - 1), width * height - 1] {
                assert_eq!(data[4 * corner + 3], 0, "opaque corner in {name}");
            }
            for (i, px) in data.chunks_exact(4).enumerate() {
                let x = (i % width) as f32 / width as f32;
                let y = (i / width) as f32 / height as f32;
                let t = (x * 3.2 + y * 1.5).sin() * 0.5 + 0.5;
                let bg = [
                    213. + 27. * t,
                    141. + 56. * t + 18. * y,
                    135. + 74. * y + 22. * x,
                ];
                // What the backdrop does: blur is not visible here, the tint is.
                let bg = if crate::glass::live() {
                    let (dark, tint, _) = crate::glass::material();
                    bg.map(|v| v * 0.55 * (1. - tint) + if dark { 18. } else { 250. } * tint)
                } else {
                    bg
                };
                for k in 0..3 {
                    file.push((px[k] as f32 + bg[k] * (1. - px[3] as f32 / 255.)).round() as u8);
                }
                file.push(255);
            }
            std::fs::write(name, file).unwrap()
        }
    }
}
impl Canvas<'_> {
    /// The whole slice of the radial menu, from the hub to the rim.
    pub fn wedge(&self, i: usize, count: usize) {
        let step = std::f32::consts::TAU / count as f32;
        let middle = i as f32 * step - std::f32::consts::FRAC_PI_2;
        let side = |radius: f32| -> Vec<_> {
            // The same gap to the neighbours all along the slice.
            let half = step / 2. - (4. / radius).asin();
            (0..=24)
                .map(|k| {
                    let (s, c) = (middle - half + 2. * half * k as f32 / 24.).sin_cos();
                    (160. + c * radius, 160. + s * radius)
                })
                .collect()
        };
        self.segment(&side(152.), &side(64.), if count > 10 { 7. } else { 13. });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn what_is_used_stays_and_the_rest_goes() {
        let mut kept = Kept::default();
        kept.put(usize::MAX, "title");
        for i in 0..5 * KEPT {
            assert_eq!(kept.get(&usize::MAX), Some("title"), "after {i}");
            kept.put(i, "number");
        }
        assert!(kept.0.iter().map(HashMap::len).sum::<usize>() <= KEPT + 1);
        assert_eq!((kept.get(&(5 * KEPT - 1)), kept.get(&0)), (Some("number"), None));
    }
    #[test]
    fn short_title_is_stationary() {
        for t in 0..100 {
            assert_eq!(title_offset(48., 79., t as f32), 0.);
            assert!((0.0..=35.).contains(&title_offset(114., 79., t as f32)));
        }
    }
    #[test]
    fn corners_are_cut_by_length() {
        let line: Vec<_> = (0..=10).map(|x| (x as f32, 0.)).collect();
        let cut = trim(&line, 2.5);
        assert_eq!((cut[0], cut[cut.len() - 1]), ((2.5, 0.), (7.5, 0.)));
    }
    #[test]
    fn chinese_uses_its_own_face() {
        assert!(han(&"我的天空".encode_utf16().collect::<Vec<_>>()));
        assert!(!han(&"Blue hour – 04:12".encode_utf16().collect::<Vec<_>>()));
    }
    #[test]
    fn text_joins_the_pixels_below() {
        unsafe {
            let mut token = 0;
            let input = GdiplusStartupInput {
                GdiplusVersion: 1,
                ..Default::default()
            };
            assert_eq!(GdiplusStartup(&mut token, &input, null_mut()).0, 0);
            {
                let painter = Painter::new();
                let pixels = |c: &Canvas| {
                    GdipFlush(c.g, FlushIntentionSync);
                    let n = (c.size.cx * c.size.cy) as usize;
                    std::slice::from_raw_parts(c.bits.cast::<[u8; 4]>(), n).to_vec()
                };
                let sound = |p: &[u8; 4]| p[..3].iter().all(|v| *v <= p[3]);

                let c = painter.surface(120., 40., 2.).unwrap();
                c.rect(0., 0., 120., 40., 4., 0x80ffffff);
                let before = pixels(&c);
                assert!(before.iter().all(|p| p[3] <= 0x81));
                c.text("Blue hour", 10., 20., 100., 14., BOLD, INK, false);
                let after = pixels(&c);
                assert!(after.iter().all(sound));
                assert!(after.iter().any(|p| p[3] > 200));
                // Text only adds to what was there, and leaves the rest alone.
                assert!(before.iter().zip(&after).all(|(a, b)| b[3] >= a[3].saturating_sub(1)));
                assert_eq!(before[..240], after[..240]);

                let c = painter.surface(120., 40., 2.).unwrap();
                c.marquee("A long title that cannot fit in here", 40., 20., 40., 3., 14.);
                let line = pixels(&c);
                assert!(line.iter().all(sound));
                assert!(line.iter().any(|p| p[3] > 200));
                let outside = |i: usize| !(79..161).contains(&(i % 240));
                assert!(line.iter().enumerate().all(|(i, p)| p[3] == 0 || !outside(i)));

                // Neither of them came from the GDI+ fallback.
                let drawn = || painter.glyphs.as_ref().unwrap().drawn.get();
                assert_eq!(drawn(), 2);

                // On a layer of its own it looks the same wherever it has moved to, by whole pixels.
                for scale in [1., 1.25, 1.5, 1.75, 2.] {
                    let page = |apart| {
                        let c = painter.surface(140., 40., scale).unwrap();
                        c.shift(3.3, 1.);
                        c.apart.set(apart);
                        c
                    };
                    let title = "A long title that cannot fit in here";
                    let c = page(true);
                    c.marquee(title, 40., 20., 60., 0., 14.);
                    assert!(pixels(&c).iter().all(|p| p[3] == 0), "nothing of it is on the page");
                    let roll = c.roll.take().unwrap();
                    let (full, wide) = c.rolls.get().unwrap();
                    let strip = painter.strip(&roll, scale, 0.).unwrap();
                    let (w, h, ink) = (strip.ink.0 as i32, strip.ink.1 as i32, &strip.ink.2);
                    let [left, top, width, height] = strip.place.map(|v| v as i32);
                    assert_eq!(h, height);
                    for by in [0, 1, 7, 40] {
                        // It stands still for a while and then goes 27 a second.
                        let elapsed = (32. + by as f32 / scale) / 27.;
                        assert!((title_offset(full, wide, elapsed) * scale - by as f32).abs() < 0.01);
                        let c = page(false);
                        c.marquee(title, 40., 20., 60., elapsed, 14.);
                        for (i, p) in pixels(&c).iter().enumerate() {
                            let (x, y) = (i as i32 % c.size.cx, i as i32 / c.size.cx);
                            let (sx, sy) = (x - left + strip.lead as i32 + by, y - top);
                            let inside = (left..left + width).contains(&x) && (0..h).contains(&sy) && (0..w).contains(&sx);
                            let q = if inside { &ink[((sy * w + sx) * 4) as usize..][..4] } else { &[0; 4] };
                            // The very edge of the place may lie within a pixel.
                            if x > left && x < left + width - 1 || !inside {
                                assert!((0..4).all(|k| p[k].abs_diff(q[k]) <= 2), "{scale} {by}: {x} {y} {p:?} {q:?}")
                            }
                        }
                    }
                    // With a glow there is more to see on all sides, and the letters stay where they are.
                    let lit = painter.strip(&roll, scale, 0.8).unwrap();
                    assert!(lit.place[0] < strip.place[0] && lit.place[1] < strip.place[1] && lit.place[2] > strip.place[2]);
                    assert!(lit.soft > 0. && strip.soft == 0. && lit.lead >= 0.);
                    let first = |s: &Strip| {
                        let w = s.ink.0 as usize;
                        let ink: Vec<_> = s.ink.2.chunks_exact(4).enumerate().filter(|(_, p)| p[3] > 250).map(|(i, _)| i % w).collect();
                        *ink.iter().min().unwrap() as f32 - s.lead + s.place[0]
                    };
                    assert_eq!(first(&lit), first(&strip));
                }

                // A kept word is put where and how it would be drawn, also over the edge of the surface.
                for (x, cy, center) in [(10., 20., false), (10.25, 19.5, true), (-22., 20., false), (88., 3., false), (30., 41., true), (300., 20., false)] {
                    let page = || {
                        let c = painter.surface(120., 40., 1.5).unwrap();
                        c.rect(0., 0., 120., 40., 4., 0x80ffffff);
                        c.shift(2., 1.);
                        c
                    };
                    let data: Vec<u16> = "Blue 37%".encode_utf16().collect();
                    let c = page();
                    assert!(c.direct(&data, x, cy, 60., 13., BOLD, INK, center, Some([-500., -500., 1500., 1500.])));
                    let fresh = pixels(&c);
                    let before = drawn();
                    let kept: Vec<_> = (0..2)
                        .map(|_| {
                            let c = page();
                            c.text("Blue 37%", x, cy, 60., 13., BOLD, INK, center);
                            pixels(&c)
                        })
                        .collect();
                    // Not even once where the same place in a pixel was there already.
                    assert!(drawn() - before <= 1, "drawn once, then kept");
                    assert!(kept[0] == kept[1]);
                    let far = fresh.iter().zip(&kept[0]).flat_map(|(a, b)| (0..4).map(|k| a[k].abs_diff(b[k]))).max().unwrap();
                    assert!(far <= 2, "{x} {cy}: {far}");
                }
            }
            GdiplusShutdown(token);
        }
    }
}
