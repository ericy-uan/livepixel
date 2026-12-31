//! What is on the island's live glass: a sheet of light that is stretched with it, and the page in ink.
//! Open and closed fade into one another while the compositor moves the glass, so nothing is painted for a frame.
//! From page to page only the middle moves: the old one leaves to one side and the new one follows from the other.
use crate::{
    backing::{gfx, picture, repaint, Backing},
    bubble::Bubble,
    draw::{Roll, Strip},
};
use livepixel_compose::{
    glass::{fade, go, scale},
    parts::Wave,
    Layer,
};
use livepixel_motion::{Motion, Spring};
use livepixel_shapes::{color::rgb, rect};
use std::time::{Duration, Instant};
use windows::{
    core::{h, Error, Interface, Result},
    UI::Composition::*,
};
use windows_numerics::{Vector2, Vector3};

pub type Pixels = (u32, u32, Vec<u8>);
/// What there is to see.
pub struct Paper {
    /// What stays from page to page. `None` when it has not changed, or there is none.
    pub frame: Option<Pixels>,
    pub body: Pixels,
    /// Where the body goes, in pixels.
    pub at: (f32, f32),
}
struct Body {
    ink: Layer,
    gone: Option<Instant>,
    wave: Option<(Bars, Wave)>,
    title: Option<Title>,
}
/// A long title that is moved along behind its place on the page.
struct Title {
    roll: Roll,
    look: (u32, u64),
    place: SpriteVisual,
    ink: Layer,
    /// How the place ends, if not all at once.
    _ends: Option<Layer>,
    lead: f32,
}
impl Title {
    /// So many whole pixels to the left of where it began.
    fn at(&self, by: f32) -> Result<()> {
        self.ink.brush().SetOffset(Vector2 { X: -self.lead - by, Y: 0. })
    }
}
/// White that fades towards the left and the right end.
fn fading(w: u32, h: u32, soft: f32) -> Pixels {
    let row: Vec<u8> = (0..w)
        .flat_map(|x| {
            let t = ((x.min(w - 1 - x) as f32 + 0.5) / soft).min(1.);
            [(255. * t * t * (3. - 2. * t)).round() as u8; 4]
        })
        .collect();
    (w, h, row.repeat(h as usize))
}
struct Page {
    frame: Option<Layer>,
    /// Under the chosen quick action, and under all ink.
    bubble: Option<Bubble>,
    size: (f32, f32),
    holder: ContainerVisual,
    /// The bodies are seen only inside this.
    port: ContainerVisual,
    at: (f32, f32),
    bodies: Vec<Body>,
    gone: Option<Instant>,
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
    /// The first and the last bar; those between change from one to the other.
    pub tones: [u32; 2],
}
/// How the open island takes the place of the small one, or the other way round.
pub struct Entry {
    pub enter: Duration,
    pub leave: Duration,
    pub after: Duration,
    /// Grow from this share of its size.
    pub from: f32,
    pub spring: Option<Spring>,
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
    /// Open or closed, and the light for it if the glass changes its size.
    pub fn turn(&mut self, back: &Backing, paper: &Paper, light: Option<&Pixels>, e: &Entry) -> Result<()> {
        let now = Instant::now();
        let gfx = gfx().ok_or_else(Error::empty)?;
        let glass = back.glass().ok_or_else(Error::empty)?;
        let first = self.pages.is_empty();
        if let Some(px) = light {
            let layer = picture(&gfx, px)?;
            layer.stretch()?;
            glass.follow(&layer.visual.cast()?)?;
            self.lights.Children()?.InsertAtTop(&layer.visual)?;
            // Both stay until the new one is there in full, or the edge would flicker.
            for s in self.sheets.iter_mut().filter(|s| s.gone.is_none()) {
                fade(&s.layer.visual, None, 0., e.enter, Duration::ZERO)?;
                s.gone = Some(now + e.enter);
            }
            if !first {
                fade(&layer.visual, Some(0.), 1., e.enter, Duration::ZERO)?;
            }
            self.sheets.push(Light { layer, gone: None });
        }
        let (w, h) = paper.frame.as_ref().map_or((paper.body.0, paper.body.1), |f| (f.0, f.1));
        let holder = gfx.compositor.CreateContainerVisual()?;
        glass.pin(&holder, w as f32, h as f32)?;
        let frame = paper.frame.as_ref().map(|f| picture(&gfx, f)).transpose()?;
        if let Some(f) = &frame {
            holder.Children()?.InsertAtTop(&f.visual)?;
        }
        let port = gfx.compositor.CreateContainerVisual()?;
        port.SetSize(Vector2 { X: paper.body.0 as f32, Y: paper.body.1 as f32 })?;
        port.SetOffset(Vector3 { X: paper.at.0, Y: paper.at.1, Z: 0. })?;
        port.SetClip(&gfx.compositor.CreateInsetClip()?)?;
        holder.Children()?.InsertAtTop(&port)?;
        let ink = picture(&gfx, &paper.body)?;
        port.Children()?.InsertAtTop(&ink.visual)?;
        self.inks.Children()?.InsertAtTop(&holder)?;
        for p in self.pages.iter_mut().filter(|p| p.gone.is_none()) {
            fade(&p.holder, None, 0., e.leave, Duration::ZERO)?;
            p.gone = Some(now + e.leave);
        }
        if !first && !e.enter.is_zero() {
            fade(&holder, Some(0.), 1., e.enter, e.after)?;
            if e.from != 1. {
                holder.SetCenterPoint(Vector3 { X: w as f32 / 2., Y: 0., Z: 0. })?;
                scale(&holder, Some(e.from), 1., e.spring, Duration::ZERO)?;
            }
        }
        let body = Body { ink, gone: None, wave: None, title: None };
        self.pages.push(Page { frame, bubble: None, size: (w as f32, h as f32), holder, port, at: paper.at, bodies: vec![body], gone: None });
        self.tidy(now);
        Ok(())
    }
    /// The next page comes in from the right (`way` 1) or from the left (-1), and the one before makes room.
    pub fn slide(&mut self, paper: &Paper, way: f32, spring: Option<Spring>) -> Result<()> {
        let gfx = gfx().ok_or_else(Error::empty)?;
        let Some(p) = self.pages.last_mut() else { return Err(Error::empty()) };
        if let (Some(layer), Some(px)) = (&p.frame, &paper.frame) {
            repaint(layer, px)?
        }
        let far = paper.body.0 as f32 * way;
        let gone = Instant::now() + spring.map_or(Duration::ZERO, |s| Duration::from_secs_f32(s.settle(0.002)));
        for b in p.bodies.iter_mut().filter(|b| b.gone.is_none()) {
            go(&b.ink.visual, h!("Offset.X"), None, -far, spring, Duration::ZERO)?;
            b.gone = Some(gone);
        }
        let ink = picture(&gfx, &paper.body)?;
        p.port.Children()?.InsertAtTop(&ink.visual)?;
        go(&ink.visual, h!("Offset.X"), Some(far), 0., spring, Duration::ZERO)?;
        p.bodies.push(Body { ink, gone: None, wave: None, title: None });
        Ok(())
    }
    /// The same page with something else on it.
    pub fn paint(&self, paper: &Paper) -> Result<()> {
        let Some(p) = self.pages.last() else { return Ok(()) };
        if let (Some(layer), Some(px)) = (&p.frame, &paper.frame) {
            repaint(layer, px)?
        }
        p.bodies.last().map_or(Ok(()), |b| repaint(&b.ink, &paper.body))
    }
    /// Only what stays from page to page.
    pub fn frame(&self, px: &Pixels) -> Result<()> {
        self.pages.last().and_then(|p| p.frame.as_ref()).map_or(Ok(()), |f| repaint(f, px))
    }
    /// Send the bubble to quick action `i` of `n`, or away.
    pub fn choose(&mut self, want: Option<(usize, usize)>, scale: f32, motion: Motion) -> Result<()> {
        let Some(p) = self.pages.last_mut().filter(|p| p.frame.is_some()) else { return Ok(()) };
        if p.bubble.is_none() {
            if want.is_none() {
                return Ok(());
            }
            let b = Bubble::new(p.size)?;
            p.holder.Children()?.InsertAtBottom(&b.blob.visual)?;
            p.bubble = Some(b)
        }
        p.bubble.as_mut().map_or(Ok(()), |b| b.choose(want, scale, motion, Instant::now()))
    }
    /// Put a long title on the page, or take it off. It is painted once for each `look`, by `make`, and then only
    /// moved: `by` whole pixels.
    pub fn title(&mut self, want: Option<Roll>, look: (u32, u64), by: f32, make: impl FnOnce(&Roll) -> Option<Strip>) -> Result<()> {
        let Some(p) = self.pages.last_mut() else { return Ok(()) };
        let at = p.at;
        let Some(p) = p.bodies.last_mut() else { return Ok(()) };
        if let (Some(t), Some(roll)) = (&p.title, &want) {
            if t.roll == *roll && t.look == look {
                return t.at(by);
            }
        }
        if p.title.is_none() && want.is_none() {
            return Ok(());
        }
        // On the page itself, so that it slides and fades with it.
        let kids = p.ink.visual.Children()?;
        if let Some(old) = p.title.take() {
            kids.Remove(&old.place)?;
        }
        let Some(roll) = want else { return Ok(()) };
        let gfx = gfx().ok_or_else(Error::empty)?;
        let strip = make(&roll).ok_or_else(Error::empty)?;
        let [x, y, w, h] = strip.place;
        let place = gfx.compositor.CreateSpriteVisual()?;
        place.SetSize(Vector2 { X: w, Y: h })?;
        place.SetOffset(Vector3 { X: x - at.0, Y: y - at.1, Z: 0. })?;
        let ink = picture(&gfx, &strip.ink)?;
        let ends = (strip.soft > 0.).then(|| picture(&gfx, &fading(w as u32, h as u32, strip.soft))).transpose()?;
        if let Some(e) = &ends {
            let both = gfx.compositor.CreateMaskBrush()?;
            both.SetSource(ink.brush())?;
            both.SetMask(e.brush())?;
            place.SetBrush(&both)?
        } else {
            place.SetBrush(ink.brush())?
        }
        let title = Title { roll, look, place, ink, _ends: ends, lead: strip.lead };
        title.at(by)?;
        kids.InsertAtTop(&title.place)?;
        p.title = Some(title);
        Ok(())
    }
    /// Is there a long title, on a layer of its own?
    pub fn has_title(&self) -> bool {
        self.pages.last().and_then(|p| p.bodies.last()).is_some_and(|b| b.title.is_some())
    }
    /// Move the title along. False when there is none on the page.
    pub fn roll(&self, by: f32) -> bool {
        self.pages.last().and_then(|p| p.bodies.last()?.title.as_ref()).is_some_and(|t| t.at(by).is_ok())
    }
    /// Put the bars of the music on the page, or take them off it.
    pub fn wave(&mut self, want: Option<Bars>) -> Result<()> {
        let Some(p) = self.pages.last_mut() else { return Ok(()) };
        let at = p.at;
        let Some(p) = p.bodies.last_mut() else { return Ok(()) };
        if p.wave.as_ref().map(|w| w.0) == want {
            return Ok(());
        }
        let Some(gfx) = gfx() else { return Ok(()) };
        // Another song: the same bars in other colours.
        if let (Some((old, wave)), Some(b)) = (&mut p.wave, want) {
            if (Bars { tones: b.tones, ..*old }) == b {
                old.tones = b.tones;
                return wave.blend(&gfx, b.tones.map(rgb));
            }
        }
        // On the page itself, so that they slide and fade with it.
        let kids = p.ink.visual.Children()?;
        if let Some((_, old)) = p.wave.take() {
            kids.Remove(&old.visual)?;
        }
        if let Some(b) = want {
            let area = rect(b.x - at.0, b.middle - at.1 - b.tall / 2., b.step * b.n as f32, b.tall);
            let wave = Wave::bars(&gfx, area, b.n, b.step, b.wide, rgb(b.tones[0]))?;
            wave.blend(&gfx, b.tones.map(rgb))?;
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
        let Some((b, w)) = self.pages.last().and_then(|p| p.bodies.last()?.wave.as_ref()) else { return false };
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
    ///
    /// Even to ask what is on something sends the compositor a change, so it is asked only if there is something to take away.
    pub fn tidy(&mut self, now: Instant) -> bool {
        let over = |gone: &Option<Instant>| gone.is_some_and(|t| now > t + Duration::from_millis(20));
        if self.pages.iter().any(|p| over(&p.gone)) {
            if let Ok(kids) = self.inks.Children() {
                self.pages.retain(|p| !over(&p.gone) || kids.Remove(&p.holder).is_err());
            }
        }
        if self.sheets.iter().any(|s| over(&s.gone)) {
            if let Ok(kids) = self.lights.Children() {
                self.sheets.retain(|s| !over(&s.gone) || kids.Remove(&s.layer.visual).is_err());
            }
        }
        for p in self.pages.iter_mut().filter(|p| p.bodies.iter().any(|b| over(&b.gone))) {
            if let Ok(kids) = p.port.Children() {
                p.bodies.retain(|b| !over(&b.gone) || kids.Remove(&b.ink.visual).is_err());
            }
        }
        self.pages.len() > 1 || self.sheets.len() > 1 || self.pages.iter().any(|p| p.bodies.len() > 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_ends_of_a_title_fade_and_the_rest_is_whole() {
        let (w, h, px) = fading(40, 3, 8.);
        assert_eq!((w, h, px.len()), (40, 3, 40 * 3 * 4));
        let row: Vec<u8> = px.chunks_exact(4).take(40).map(|p| p[3]).collect();
        assert!(row[..8].windows(2).all(|p| p[0] < p[1]) && row[0] < 5);
        assert!(row[8..32].iter().all(|v| *v == 255));
        assert!(row.iter().eq(row.iter().rev()) && px[..160] == px[320..]);
    }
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
