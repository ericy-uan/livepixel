//! What is on the island's live glass: a sheet of light that is stretched with it, and the page in ink.
//! Pages fade into one another while the compositor moves the glass, so nothing is painted for a frame.
use crate::backing::{gfx, picture, repaint, Backing};
use livepixel_compose::{
    glass::{fade, go},
    parts::Wave,
    Layer,
};
use livepixel_motion::Motion;
use livepixel_shapes::{color::rgb, rect};
use std::time::{Duration, Instant};
use windows::{
    core::{h, Error, Interface, Result},
    UI::Composition::*,
};

pub type Pixels = (u32, u32, Vec<u8>);
struct Page {
    ink: Layer,
    holder: ContainerVisual,
    gone: Option<Instant>,
    wave: Option<(Bars, Wave)>,
}
struct Light {
    layer: Layer,
    gone: Option<Instant>,
}
pub struct Stage {
    made: u64,
    lights: ContainerVisual,
    inks: ContainerVisual,
    pages: Vec<Page>,
    sheets: Vec<Light>,
    heard: Vec<f32>,
}
/// The bars of the music on a page, in its pixels.
#[derive(Clone, Copy, PartialEq)]
pub struct Bars {
    pub x: f32,
    pub middle: f32,
    pub tall: f32,
    pub step: f32,
    pub wide: f32,
    pub n: usize,
    pub color: u32,
}
/// How a new page comes in.
pub struct Entry {
    pub motion: Motion,
    pub after: Duration,
    /// From the side, in pixels.
    pub slide: f32,
}
impl Stage {
    pub fn new(back: &Backing) -> Option<Self> {
        let (gfx, glass) = (gfx()?, back.glass()?);
        (|| -> Result<Self> {
            let (lights, inks) = (gfx.compositor.CreateContainerVisual()?, gfx.compositor.CreateContainerVisual()?);
            let kids = glass.content.Children()?;
            kids.RemoveAll()?;
            kids.InsertAtTop(&lights)?;
            kids.InsertAtTop(&inks)?;
            Ok(Self { made: back.made(), lights, inks, pages: vec![], sheets: vec![], heard: vec![] })
        })()
        .ok()
    }
    /// The glass was made anew, and this one is on the old.
    pub fn stale(&self, back: &Backing) -> bool {
        self.made != back.made()
    }
    /// The next page, and the light for it if the glass changes its size.
    pub fn turn(&mut self, back: &Backing, ink: &Pixels, light: Option<&Pixels>, e: &Entry) -> Result<()> {
        let now = Instant::now();
        let gfx = gfx().ok_or_else(Error::empty)?;
        let glass = back.glass().ok_or_else(Error::empty)?;
        let first = self.pages.is_empty();
        let (enter, leave) = (e.motion.content_in(), e.motion.content_out());
        if let Some(px) = light {
            let layer = picture(&gfx, px)?;
            layer.stretch()?;
            glass.follow(&layer.visual.cast()?)?;
            self.lights.Children()?.InsertAtTop(&layer.visual)?;
            // Both stay until the new one is there in full, or the edge would flicker.
            for s in self.sheets.iter_mut().filter(|s| s.gone.is_none()) {
                fade(&s.layer.visual, None, 0., enter, Duration::ZERO)?;
                s.gone = Some(now + enter);
            }
            if !first {
                fade(&layer.visual, Some(0.), 1., enter, Duration::ZERO)?;
            }
            self.sheets.push(Light { layer, gone: None });
        }
        let page = picture(&gfx, ink)?;
        let holder = gfx.compositor.CreateContainerVisual()?;
        glass.pin(&holder, ink.0 as f32, ink.1 as f32)?;
        holder.Children()?.InsertAtTop(&page.visual)?;
        self.inks.Children()?.InsertAtTop(&holder)?;
        for p in self.pages.iter_mut().filter(|p| p.gone.is_none()) {
            fade(&p.holder, None, 0., leave, Duration::ZERO)?;
            p.gone = Some(now + leave);
        }
        if !first && !enter.is_zero() {
            fade(&holder, Some(0.), 1., enter, e.after)?;
            if e.slide != 0. {
                go(&page.visual, h!("Offset.X"), Some(e.slide), 0., e.motion.follow(), e.after)?;
            }
        }
        self.pages.push(Page { ink: page, holder, gone: None, wave: None });
        self.tidy(now);
        Ok(())
    }
    /// The same page with something else on it.
    pub fn paint(&self, ink: &Pixels) -> Result<()> {
        self.pages.last().map_or(Ok(()), |p| repaint(&p.ink, ink))
    }
    /// Put the bars of the music on the page, or take them off it.
    pub fn wave(&mut self, want: Option<Bars>) -> Result<()> {
        let Some(p) = self.pages.last_mut() else { return Ok(()) };
        if p.wave.as_ref().map(|w| w.0) == want {
            return Ok(());
        }
        // On the page itself, so that they slide and fade with it.
        let kids = p.ink.visual.Children()?;
        if let Some((_, old)) = p.wave.take() {
            kids.Remove(&old.visual)?;
        }
        if let (Some(b), Some(gfx)) = (want, gfx()) {
            let area = rect(b.x, b.middle - b.tall / 2., b.step * b.n as f32, b.tall);
            let wave = Wave::bars(&gfx, area, b.n, b.step, b.wide, rgb(crate::glass::neutral(b.color) & 0xffffff))?;
            kids.InsertAtTop(&wave.visual)?;
            p.wave = Some((b, wave));
            self.heard.clear();
        }
        Ok(())
    }
    /// Let the bars run on to these levels from wherever they are.
    pub fn levels(&mut self, levels: &[f32], time: Duration) {
        if let Some((_, w)) = self.pages.last().and_then(|p| p.wave.as_ref()) {
            if self.heard != levels && w.set(levels, time).is_ok() {
                self.heard = levels.to_vec()
            }
        }
    }
    /// Take away what has faded. True while something still has to.
    pub fn tidy(&mut self, now: Instant) -> bool {
        let over = |gone: &Option<Instant>| gone.is_some_and(|t| now > t + Duration::from_millis(20));
        if let Ok(kids) = self.inks.Children() {
            self.pages.retain(|p| !over(&p.gone) || kids.Remove(&p.holder).is_err());
        }
        if let Ok(kids) = self.lights.Children() {
            self.sheets.retain(|s| !over(&s.gone) || kids.Remove(&s.layer.visual).is_err());
        }
        self.pages.len() > 1 || self.sheets.len() > 1
    }
}