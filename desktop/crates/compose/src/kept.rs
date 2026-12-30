//! Finished pictures of texts, signs and rings. Painting happens on the processor, where a line of text costs many
//! times what putting its picture somewhere does, and most of what a page shows was there a moment ago.
use crate::gfx::Gfx;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use windows::core::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows_numerics::Matrix3x2;

/// The size of a sheet of pictures in pixels: two megabytes. There are never more than two sheets.
const SHEET: (u32, u32) = (1024, 512);
/// Anything larger is drawn every time.
const LARGEST: (u32, u32) = (512, 160);
/// How many of the things that were seen once are remembered.
const MANY: usize = 5000;
/// How many pictures one page may have made for it. The next time there will be more.
const AT_ONCE: u32 = 12;

struct Sheet {
    bitmap: ID2D1Bitmap1,
    places: HashMap<u64, (u32, u32)>,
    next: (u32, u32),
    /// How high the row is that is being filled.
    row: u32,
}
/// Where on a sheet there is room, row by row.
fn room((x, y): (u32, u32), row: u32, (w, h): (u32, u32)) -> Option<(u32, u32)> {
    if x + w <= SHEET.0 && y + h <= SHEET.1 {
        Some((x, y))
    } else {
        Some((0, y + row)).filter(|at| at.1 + h <= SHEET.1)
    }
}
/// Where the next one goes after a picture at `at`, and how high that row is.
fn after(next: (u32, u32), row: u32, at: (u32, u32), (w, h): (u32, u32)) -> ((u32, u32), u32) {
    ((at.0 + w, at.1), if at.1 == next.1 { row.max(h) } else { h })
}

#[derive(Default)]
struct Inner {
    /// The device all of it belongs to.
    generation: u64,
    dc: Option<ID2D1DeviceContext>,
    now: Option<Sheet>,
    /// The one that was full before. It goes when the next one is full.
    before: Option<Sheet>,
    once: HashSet<u64>,
}
#[derive(Default)]
pub(crate) struct Kept {
    inner: RefCell<Inner>,
    left: Cell<u32>,
}

impl Kept {
    /// Another page is about to be painted.
    pub fn page(&self) {
        self.left.set(AT_ONCE);
    }
    fn fresh(&self, gfx: &Gfx) -> std::cell::RefMut<'_, Inner> {
        let mut k = self.inner.borrow_mut();
        if k.generation != gfx.generation() {
            *k = Inner { generation: gfx.generation(), ..Default::default() };
        }
        k
    }
    /// A context to paint with that has nothing to do.
    pub fn idle(&self, gfx: &Gfx) -> Result<ID2D1DeviceContext> {
        self.fresh(gfx).context(gfx)
    }
    /// The picture for `key`: the sheet and the place on it. `draw` makes it. What is asked for the first time gets
    /// none, as it may never come back.
    pub fn find(&self, gfx: &Gfx, key: u64, size: (u32, u32), draw: impl FnOnce(&ID2D1DeviceContext, (u32, u32))) -> Option<(ID2D1Bitmap1, (u32, u32))> {
        let mut k = self.fresh(gfx);
        for s in [&k.now, &k.before].into_iter().flatten() {
            if let Some(at) = s.places.get(&key) {
                return Some((s.bitmap.clone(), *at));
            }
        }
        if size.0 > LARGEST.0 || size.1 > LARGEST.1 {
            return None;
        }
        if k.once.len() >= MANY {
            k.once.clear();
        }
        if k.once.insert(key) || self.left.get() == 0 {
            return None;
        }
        self.left.set(self.left.get() - 1);
        let made = k.make(gfx, key, size, draw);
        if made.is_err() {
            // The device may be gone. Whoever paints finds out.
            (k.now, k.before, k.dc) = (None, None, None);
        }
        made.ok()
    }
    /// Give back what has not been needed for a while.
    pub fn trim(&self) {
        let mut k = self.inner.borrow_mut();
        k.before = None;
        k.once = HashSet::new();
    }
    #[cfg(test)]
    pub fn count(&self) -> usize {
        let k = self.inner.borrow();
        [&k.now, &k.before].into_iter().flatten().map(|s| s.places.len()).sum()
    }
}

impl Inner {
    fn context(&mut self, gfx: &Gfx) -> Result<ID2D1DeviceContext> {
        if self.dc.is_none() {
            self.dc = Some(gfx.context()?);
        }
        Ok(self.dc.clone().unwrap())
    }
    fn make(&mut self, gfx: &Gfx, key: u64, size: (u32, u32), draw: impl FnOnce(&ID2D1DeviceContext, (u32, u32))) -> Result<(ID2D1Bitmap1, (u32, u32))> {
        let dc = self.context(gfx)?;
        let mut at = self.now.as_ref().and_then(|s| room(s.next, s.row, size));
        let empty = at.is_none();
        if empty {
            let bitmap = crate::gfx::target(&dc, SHEET.0, SHEET.1)?;
            self.before = self.now.replace(Sheet { bitmap, places: HashMap::new(), next: (0, 0), row: 0 });
            at = Some((0, 0));
        }
        let (Some(s), Some(at)) = (&mut self.now, at) else { return Err(Error::empty()) };
        unsafe {
            dc.SetTarget(&s.bitmap);
            dc.BeginDraw();
            dc.SetTransform(&Matrix3x2::identity());
            if empty {
                dc.Clear(None);
            }
            let area = D2D_RECT_F { left: at.0 as f32, top: at.1 as f32, right: (at.0 + size.0) as f32, bottom: (at.1 + size.1) as f32 };
            dc.PushAxisAlignedClip(&area, D2D1_ANTIALIAS_MODE_ALIASED);
            draw(&dc, at);
            dc.PopAxisAlignedClip();
            let done = dc.EndDraw(None, None);
            dc.SetTarget(None);
            done?;
        }
        (s.next, s.row) = after(s.next, s.row, at, size);
        s.places.insert(key, at);
        Ok((s.bitmap.clone(), at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The place each of these gets, without a sheet to put it on.
    fn places(sizes: &[(u32, u32)]) -> Vec<Option<(u32, u32)>> {
        let (mut next, mut row) = ((0, 0), 0);
        sizes.iter().map(|&(w, h)| {
            let at = room(next, row, (w, h))?;
            (next, row) = after(next, row, at, (w, h));
            Some(at)
        }).collect()
    }
    #[test]
    fn pictures_lie_side_by_side_and_never_on_each_other() {
        let sizes: Vec<_> = (0..400u32).map(|i| (20 + i * 37 % 300, 10 + i * 13 % 60)).collect();
        let all: Vec<_> = places(&sizes).into_iter().zip(&sizes).map_while(|(p, s)| p.map(|p| (p, *s))).collect();
        assert!(all.len() > 30 && all.len() < sizes.len());
        for (i, a) in all.iter().enumerate() {
            assert!(a.0 .0 + a.1 .0 <= SHEET.0 && a.0 .1 + a.1 .1 <= SHEET.1, "{a:?}");
            for b in &all[..i] {
                let apart = |p: u32, n: u32, q: u32, m: u32| p + n <= q || q + m <= p;
                assert!(apart(a.0 .0, a.1 .0, b.0 .0, b.1 .0) || apart(a.0 .1, a.1 .1, b.0 .1, b.1 .1), "{a:?} {b:?}");
            }
        }
    }
}