//! Graphs, drawn straight into memory. A graph moves on with every reading, so unlike everything beside it
//! nothing of it can be kept, and drawing code made for any shape takes many times as long for it.
use crate::color::Color;

/// The way through `points`, from left to right and level at every one of them, in steps too short to be seen.
pub fn smooth(points: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let mut way = Vec::with_capacity(points.len() * 3);
    way.extend(points.first());
    for p in points.windows(2) {
        let ((x, y), (dx, dy)) = (p[0], (p[1].0 - p[0].0, p[1].1 - p[0].1));
        // A straight line would be off by a seventh of the smaller side.
        let off = 0.144 * (dx * dy).abs() / dx.hypot(dy).max(1e-6);
        let steps = (off / 0.05).sqrt().ceil().clamp(1.0, 16.0);
        way.extend((1..=steps as usize).map(|i| {
            let t = i as f32 / steps;
            (x + dx * (1.5 * t * (1.0 - t) + t * t * t), y + dy * t * t * (3.0 - 2.0 * t))
        }));
    }
    way
}

/// Where `v` is among `stops`, which go from 0 to 1. Two at the same place change the colour at once.
pub fn blend(stops: &[(f32, Color)], v: f32) -> Color {
    let Some(i) = stops.iter().position(|s| s.0 > v) else { return stops.last().map_or(Color::BLACK.alpha(0.0), |s| s.1) };
    if i == 0 {
        return stops[0].1;
    }
    let (a, b) = (stops[i - 1], stops[i]);
    a.1.mix(b.1, (v - a.0) / (b.0 - a.0))
}

/// A small picture, in pixels.
pub struct Plot {
    pub w: usize,
    pub h: usize,
    /// Premultiplied BGRA, row by row from the top.
    pub px: Vec<u32>,
}

/// Multiplied by its strength, blue first, 0-255.
fn ready(c: Color) -> [f32; 4] {
    [c.b * c.a, c.g * c.a, c.r * c.a, c.a].map(|v| v.clamp(0.0, 1.0) * 255.0)
}

impl Plot {
    pub fn new(w: usize, h: usize) -> Plot {
        Plot { w, h, px: vec![0; w * h] }
    }
    pub fn bytes(&self) -> &[u8] {
        // Every pattern of bits is a valid byte, and there are four of them in each.
        unsafe { std::slice::from_raw_parts(self.px.as_ptr().cast(), self.px.len() * 4) }
    }
    /// Put a colour over a pixel, as much of it as is covered.
    fn put(&mut self, at: usize, col: &[f32; 4], cover: f32) {
        let old = self.px[at].to_le_bytes();
        let left = 1.0 - col[3] * cover / 255.0;
        let mut new = [0; 4];
        for i in 0..4 {
            new[i] = (col[i] * cover + old[i] as f32 * left + 0.5) as u8;
        }
        self.px[at] = u32::from_le_bytes(new);
    }
    /// A box with the corners `from` and `to`.
    pub fn fill(&mut self, from: (f32, f32), to: (f32, f32), col: Color) {
        let col = ready(col);
        let covers = |a: f32, b: f32, i: usize| (b.min(i as f32 + 1.0) - a.max(i as f32)).clamp(0.0, 1.0);
        for y in from.1.max(0.0) as usize..(to.1.ceil().max(0.0) as usize).min(self.h) {
            for x in from.0.max(0.0) as usize..(to.0.ceil().max(0.0) as usize).min(self.w) {
                let cover = covers(from.0, to.0, x) * covers(from.1, to.1, y);
                if cover > 0.0 {
                    self.put(y * self.w + x, &col, cover);
                }
            }
        }
    }
    /// Everything between the way and `floor`. The colour goes by the place, from left to right and from the top.
    pub fn under(&mut self, way: &[(f32, f32)], floor: f32, col: impl Fn(f32, f32) -> Color, by_height: bool) {
        /// Looks at the way in every column.
        const LOOKS: usize = 4;
        let [first, .., last] = way else { return };
        let floor = floor.min(self.h as f32);
        let rows: Vec<[f32; 4]> = if by_height { (0..self.h).map(|y| ready(col(0.0, y as f32 + 0.5))).collect() } else { vec![] };
        let mut i = 0;
        for x in first.0.max(0.0) as usize..(last.0.ceil().max(0.0) as usize).min(self.w) {
            let mut tops = [f32::MAX; LOOKS];
            for (n, top) in tops.iter_mut().enumerate() {
                let at = x as f32 + (n as f32 + 0.5) / LOOKS as f32;
                if at < first.0 || at > last.0 {
                    continue;
                }
                while i + 2 < way.len() && way[i + 1].0 < at {
                    i += 1;
                }
                let (a, b) = (way[i], way[i + 1]);
                *top = a.1 + (b.1 - a.1) * ((at - a.0) / (b.0 - a.0).max(1e-6)).clamp(0.0, 1.0);
            }
            let there = tops.iter().filter(|t| **t < f32::MAX).count() as f32 / LOOKS as f32;
            let (high, low) = tops.iter().filter(|t| **t < f32::MAX).fold((f32::MAX, 0f32), |(a, b), t| (a.min(*t), b.max(*t)));
            let column = if by_height { [0.0; 4] } else { ready(col(x as f32 + 0.5, 0.0)) };
            for y in high.max(0.0) as usize..(floor.ceil().max(0.0) as usize).min(self.h) {
                let row = y as f32;
                let mut cover = if row >= low { there } else { tops.iter().map(|t| (row + 1.0 - t).clamp(0.0, 1.0)).sum::<f32>() / LOOKS as f32 };
                cover *= (floor - row).min(1.0);
                self.put(y * self.w + x, if by_height { &rows[y] } else { &column }, cover);
            }
        }
    }
    /// A round pen along the way. The colour goes by the height.
    pub fn stroke(&mut self, way: &[(f32, f32)], width: f32, col: impl Fn(f32) -> Color) {
        let (inner, outer) = (width / 2.0 - 0.5, width / 2.0 + 0.5);
        let mut cover = vec![0f32; self.w * self.h];
        for p in way.windows(2) {
            let ((ax, ay), (bx, by)) = (p[0], p[1]);
            let (dx, dy) = (bx - ax, by - ay);
            let long = (dx * dx + dy * dy).max(1e-12);
            let range = |a: f32, b: f32, most: usize| ((a.min(b) - outer).floor().max(0.0) as usize)..((a.max(b) + outer).ceil().max(0.0) as usize).min(most);
            for y in range(ay, by, self.h) {
                let py = y as f32 + 0.5 - ay;
                for x in range(ax, bx, self.w) {
                    let px = x as f32 + 0.5 - ax;
                    let t = ((px * dx + py * dy) / long).clamp(0.0, 1.0);
                    let (ex, ey) = (px - t * dx, py - t * dy);
                    let far = ex * ex + ey * ey;
                    if far < outer * outer {
                        let here = &mut cover[y * self.w + x];
                        *here = here.max(if inner > 0.0 && far <= inner * inner { 1.0 } else { (outer - far.sqrt()).min(width.min(1.0)) });
                    }
                }
            }
        }
        for y in 0..self.h {
            let row = y * self.w..(y + 1) * self.w;
            if cover[row.clone()].iter().all(|c| *c == 0.0) {
                continue;
            }
            let col = ready(col(y as f32 + 0.5));
            for at in row {
                if cover[at] > 0.0 {
                    self.put(at, &col, cover[at]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn strength(p: &Plot, x: usize, y: usize) -> u8 {
        p.px[y * p.w + x].to_le_bytes()[3]
    }
    #[test]
    fn a_way_goes_through_every_point_and_never_back() {
        let points = [(0.0, 5.0), (1.3, 30.0), (2.6, 29.0), (9.0, 0.0), (30.0, 12.0)];
        let way = smooth(&points);
        assert!(points.iter().all(|p| way.iter().any(|w| (w.0 - p.0).hypot(w.1 - p.1) < 1e-3)));
        assert!(way.windows(2).all(|w| w[1].0 >= w[0].0));
        // Between two points it never leaves the room between them.
        assert!(way.iter().filter(|w| w.0 > 9.0).all(|w| (0.0..=12.0).contains(&w.1)));
        assert_eq!((smooth(&[]).len(), smooth(&[(1.0, 2.0)]).len()), (0, 1));
    }
    #[test]
    fn below_a_level_way_everything_is_covered_and_above_it_nothing() {
        let mut p = Plot::new(20, 20);
        p.under(&[(2.0, 7.5), (18.0, 7.5)], 20.0, |_, _| Color::WHITE, false);
        assert_eq!([strength(&p, 10, 6), strength(&p, 10, 7), strength(&p, 10, 8), strength(&p, 10, 19)], [0, 128, 255, 255]);
        assert_eq!([strength(&p, 1, 12), strength(&p, 2, 12), strength(&p, 17, 12), strength(&p, 18, 12)], [0, 255, 255, 0]);
    }
    #[test]
    fn a_line_is_as_wide_as_the_pen_and_has_round_ends() {
        let mut p = Plot::new(20, 20);
        p.stroke(&[(5.0, 10.0), (15.0, 10.0)], 4.0, |_| Color::WHITE);
        let column: Vec<_> = (6..14).map(|y| strength(&p, 10, y)).collect();
        assert_eq!(column, [0, 0, 255, 255, 255, 255, 0, 0]);
        // The end is a half circle: whole in the middle, nothing in the corner.
        assert!(strength(&p, 3, 9) > 180 && strength(&p, 3, 8) < 128 && strength(&p, 2, 9) == 0);
        // Crossing itself it does not get any stronger.
        let mut p = Plot::new(20, 20);
        p.stroke(&[(5.0, 10.0), (15.0, 10.0), (5.0, 10.0)], 2.0, |_| Color::WHITE.alpha(0.5));
        assert_eq!(strength(&p, 10, 10), 128);
    }
    #[test]
    fn colours_go_by_height_and_by_place() {
        let (red, blue) = (Color { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }, Color { r: 0.0, g: 0.0, b: 1.0, a: 1.0 });
        let stops = [(0.0, red), (0.5, red), (0.5, blue), (1.0, blue)];
        assert_eq!([0.0, 0.49, 0.5, 1.0].map(|v| blend(&stops, v) == red), [true, true, false, false]);
        assert_eq!(blend(&[(0.0, red), (1.0, blue)], 0.25), red.mix(blue, 0.25));
        let mut p = Plot::new(4, 10);
        p.stroke(&[(2.0, 0.0), (2.0, 10.0)], 6.0, |y| blend(&stops, y / 10.0));
        assert_eq!([p.px[1], p.px[9 * 4 + 1]], [0xffff0000, 0xff0000ff]);
        let mut p = Plot::new(10, 4);
        p.under(&[(0.0, 0.0), (10.0, 0.0)], 4.0, |x, _| if x < 5.0 { red } else { blue }, false);
        assert_eq!([p.px[4], p.px[5]], [0xffff0000, 0xff0000ff]);
    }
    #[test]
    fn a_box_may_end_within_a_pixel() {
        let mut p = Plot::new(6, 6);
        p.fill((1.5, 2.0), (4.0, 3.0), Color::WHITE);
        assert_eq!([0, 1, 2, 3, 4].map(|x| strength(&p, x, 2)), [0, 128, 255, 255, 0]);
        assert!((0..6).all(|x| strength(&p, x, 1) == 0 && strength(&p, x, 3) == 0));
    }
    #[test]
    fn nothing_is_drawn_outside() {
        let mut p = Plot::new(8, 8);
        let way = smooth(&[(-5.0, -9.0), (3.0, 40.0), (20.0, -3.0)]);
        p.under(&way, 30.0, |_, _| Color::WHITE, false);
        p.stroke(&way, 3.0, |_| Color::WHITE);
        p.fill((-4.0, -4.0), (50.0, 50.0), Color::WHITE);
        assert!(p.px.iter().all(|v| *v == u32::MAX));
        let mut none = Plot::new(0, 0);
        none.stroke(&way, 3.0, |_| Color::WHITE);
        none.under(&way, 30.0, |_, _| Color::WHITE, true);
    }
}