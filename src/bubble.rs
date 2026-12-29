//! The bubble under the chosen quick action. It runs along the band to the next one, as the light of the radial
//! menu does along its ring, and bends round the corners on the way. The compositor does the moving.
use crate::{
    backing::gfx,
    draw::outline,
    glass::neutral,
    ui::{span, stretch, TOTAL},
};
use livepixel_compose::{
    glass::fade,
    parts::{Blob, Outline},
};
use livepixel_motion::{Animated, Motion};
use livepixel_shapes::color::Color;
use std::time::{Duration, Instant};
use windows::core::{Error, Result};

/// How round its corners are. The painted one on glass without a compositor uses this too.
pub fn corner(n: usize) -> f32 {
    if n > 14 {
        6.
    } else {
        9.
    }
}
/// The same number of steps wherever it is, or it could not change from one shape into the other.
fn shape(from: f32, to: f32, n: usize, scale: f32) -> Outline {
    let points = (TOTAL / n as f32 / 2.5).clamp(40., 320.) as usize;
    let (first, last) = (span(0, n).0, span(n - 1, n).1);
    let (from, to) = (from.max(first), to.min(last));
    let (one, other) = stretch(from, to, points);
    outline(&one, &other, corner(n), Some(points)).scaled(scale)
}
/// The shapes on the way, evenly spaced in time, and how long it takes.
fn way(ends: &[Animated; 2], now: Instant, n: usize, scale: f32, time: f32) -> Vec<Outline> {
    let frames = (time * 75.).ceil().max(2.) as usize;
    (0..=frames)
        .map(|k| {
            let at = now + Duration::from_secs_f32(time * k as f32 / frames as f32);
            let [from, to] = if k == frames { ends.map(|e| e.target()) } else { ends.map(|e| e.value(at)) };
            shape(from, to, n, scale)
        })
        .collect()
}
fn color(argb: u32) -> Color {
    let part = |s: u32| (argb >> s & 255) as f32 / 255.;
    Color { r: part(16), g: part(8), b: part(0), a: part(24) }
}
pub struct Bubble {
    pub blob: Blob,
    /// The action it is on, and of how many.
    at: Option<(usize, usize)>,
    ends: [Animated; 2],
}
impl Bubble {
    /// `area` is that of the whole island, in pixels.
    pub fn new(area: (f32, f32)) -> Result<Self> {
        let gfx = gfx().ok_or_else(Error::empty)?;
        // The look of `Canvas::segment`.
        let face = [(0., 0xe0ffffff), (0.55, 0x92ffffff), (1., 0xacffffff)].map(|(at, c)| (at, color(neutral(c))));
        let rim = [(color(0x06000000), 1.2), (color(neutral(0xe6ffffff)), 0.9)];
        Ok(Self { blob: Blob::new(&gfx, area, &face, &rim)?, at: None, ends: [Animated::new(0.); 2] })
    }
    /// Go to action `i` of `n`, or away. From nowhere it appears in place.
    pub fn choose(&mut self, want: Option<(usize, usize)>, scale: f32, motion: Motion, now: Instant) -> Result<()> {
        if want == self.at {
            return Ok(());
        }
        let was = std::mem::replace(&mut self.at, want);
        let Some((i, n)) = want else {
            return fade(&self.blob.visual, None, 0., motion.content_out(), Duration::ZERO);
        };
        let gfx = gfx().ok_or_else(Error::empty)?;
        let (from, to) = span(i, n);
        match motion.follow().filter(|_| was.is_some_and(|w| w.1 == n)) {
            Some(spring) => {
                self.ends[0].go(now, from, Some(spring));
                self.ends[1].go(now, to, Some(spring));
                let time = spring.settle(0.002);
                self.blob.run(&gfx, &way(&self.ends, now, n, scale, time), Duration::from_secs_f32(time))?;
            }
            None => {
                self.ends[0].set(from);
                self.ends[1].set(to);
                self.blob.put(&gfx, &shape(from, to, n, scale))?;
            }
        }
        fade(&self.blob.visual, None, 1., motion.content_out(), Duration::ZERO)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use livepixel_compose::parts::Step;
    fn middle(o: &Outline) -> (f32, f32) {
        let points: Vec<_> = o.steps.iter().filter_map(|s| if let Step::Line(p) = s { Some(*p) } else { None }).collect();
        let k = points.len() as f32;
        (points.iter().map(|p| p.0).sum::<f32>() / k, points.iter().map(|p| p.1).sum::<f32>() / k)
    }
    #[test]
    fn it_keeps_its_build_and_runs_along_the_band() {
        let spring = Motion::default().follow().unwrap();
        let time = spring.settle(0.002);
        for n in 1..=20 {
            let kind = |o: &Outline| o.steps.iter().map(|s| matches!(s, Step::Line(_))).collect::<Vec<_>>();
            let one = kind(&shape(span(0, n).0, span(0, n).1, n, 1.5));
            for (a, b) in [(0, n - 1), (n - 1, 0), (n / 2, (n / 2 + 1).min(n - 1))] {
                let now = Instant::now();
                let mut ends = [Animated::new(span(a, n).0), Animated::new(span(a, n).1)];
                ends[0].go(now, span(b, n).0, Some(spring));
                ends[1].go(now, span(b, n).1, Some(spring));
                let way = way(&ends, now, n, 1.5, time);
                assert!(way.iter().all(|o| kind(o) == one), "{n}");
                assert!(way.iter().flat_map(|o| &o.steps).all(|s| {
                    let p = match s {
                        Step::Line(p) => *p,
                        Step::Turn(t) => t[2],
                    };
                    p.0.is_finite() && p.1.is_finite() && crate::glass::contains(p.0 / 1.5, p.1 / 1.5, crate::ui::WIDTH, crate::ui::HEIGHT)
                }));
                let (first, last) = (middle(&way[0]), middle(&way[way.len() - 1]));
                let (from, to) = (middle(&shape(span(a, n).0, span(a, n).1, n, 1.5)), middle(&shape(span(b, n).0, span(b, n).1, n, 1.5)));
                assert!((first.0 - from.0).hypot(first.1 - from.1) < 0.5 && (last.0 - to.0).hypot(last.1 - to.1) < 0.01);
            }
        }
    }
    #[test]
    fn a_new_choice_on_the_way_does_not_make_it_jump() {
        let spring = Motion::default().follow().unwrap();
        let now = Instant::now();
        let mut end = Animated::new(span(1, 8).0);
        end.go(now, span(6, 8).0, Some(spring));
        let later = now + Duration::from_millis(70);
        let there = end.value(later);
        assert!(there > span(2, 8).0 && there < span(6, 8).0);
        end.go(later, span(0, 8).0, Some(spring));
        assert!((end.value(later) - there).abs() < 1e-5);
    }
}
