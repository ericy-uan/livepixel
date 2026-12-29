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
    /// Where the bars are, and where they were last drawn.
    heard: Vec<f32>,
    drawn: Vec<f32>,
}
/// One step of the bars towards the music. True while they are still on their way.
fn run(bars: &mut [f32], to: &[f32], dt: f32) -> bool {
    let share = 1. - (-dt / 0.04).exp();
    let mut moving = false;
    for (v, to) in bars.iter_mut().zip(to) {
        *v += (to - *v) * share;
        if (to - *v).abs() < 0.004 {
            *v = *to
        }
        moving |= *v != *to
    }
    moving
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
            Ok(Self { made: back.made(), lights, inks, pages: vec![], sheets: vec![], heard: vec![], drawn: vec![] })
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
            self.drawn.clear();
        }
        Ok(())
    }
    /// Let the bars run towards these levels. True while they are on their way.
    ///
    /// The steps are made here, some 60 a second. Left to the compositor it would never come to rest while
    /// music plays, and draw every screen with the blur under the glass at its full rate, up to 240 times a second.
    pub fn levels(&mut self, levels: &[f32], dt: f32) -> bool {
        let Some((b, w)) = self.pages.last().and_then(|p| p.wave.as_ref()) else { return false };
        if self.heard.len() != levels.len() {
            self.heard = vec![0.; levels.len()]
        }
        let moving = run(&mut self.heard, levels, dt);
        // Less than a third of a pixel is not worth a frame, except to come to rest.
        let near = if moving { 0.33 / b.tall } else { 0. };
        let same = self.drawn.len() == self.heard.len() && self.drawn.iter().zip(&self.heard).all(|(a, b)| (a - b).abs() <= near);
        if !same && w.put(&self.heard).is_ok() {
            self.drawn.clone_from(&self.heard)
        }
        moving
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_bars_glide_and_come_to_rest() {
        let (mut bars, to) = ([0f32, 1.], [1f32, 0.]);
        let (mut last, mut steps) = (bars[0], 0);
        while run(&mut bars, &to, 0.016) {
            assert!(bars[0] > last && bars[0] - last < 0.4, "no jump");
            last = bars[0];
            steps += 1;
        }
        assert_eq!(bars, to);
        assert!((8..25).contains(&steps), "{steps}");
        assert!(!run(&mut bars, &to, 0.016));
    }
}
