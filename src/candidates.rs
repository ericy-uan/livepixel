//! The box with the choices: where everything is, how it looks, and what the mouse is on.
use crate::{draw::*, typing::Typing};
const PAD: f32 = 12.;
const HEAD: f32 = 36.;
const CELL: f32 = 30.;
/// Longest row of choices.
const WIDEST: f32 = 1040.;
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Spot {
    Word(usize),
    Back,
    Next,
}
#[derive(Default, Clone)]
pub struct Plan {
    pub w: f32,
    pub h: f32,
    cells: Vec<[f32; 4]>,
    head: f32,
}
impl Plan {
    /// `list`: one choice below the other.
    pub fn new(t: &Typing, list: bool, measure: impl Fn(&str, f32, usize) -> f32) -> Self {
        // Words that may come next have no letters above them.
        let head = if t.ahead { 7. } else { HEAD };
        let words: Vec<f32> = t.shown().iter().map(|c| 24. + measure(&c.text, 16., BOLD).min(420.) + 10.).collect();
        let above = if t.ahead { 0. } else { 22. + measure(&(t.done() + &t.spelling()), 14., BOLD) + 86. };
        let (mut cells, mut y) = (vec![], head);
        let w;
        if list {
            w = words.iter().copied().fold(above.max(196.), |a, b| a.max(b + 2. * PAD)).min(WIDEST);
            for _ in &words {
                cells.push([PAD, y, w - 2. * PAD, CELL]);
                y += CELL
            }
            if words.is_empty() {
                y += CELL
            }
        } else {
            let all: f32 = words.iter().sum();
            w = (all + 2. * PAD).max(above).clamp(if t.ahead { 90. } else { 236. }, WIDEST);
            let fit = ((w - 2. * PAD) / all.max(1.)).min(1.);
            let mut x = PAD;
            for word in &words {
                cells.push([x, y, word * fit, CELL]);
                x += word * fit
            }
            y += CELL
        }
        Self { w: w.round(), h: y + 8., cells, head }
    }
    fn arrows(&self) -> [[f32; 4]; 2] {
        [[self.w - 84., 6., 24., 26.], [self.w - 34., 6., 24., 26.]]
    }
    pub fn hit(&self, x: f32, y: f32) -> Option<Spot> {
        let on = |r: &[f32; 4]| x >= r[0] && x < r[0] + r[2] && y >= r[1] && y < r[1] + r[3];
        let [back, next] = self.arrows();
        if self.head == HEAD && on(&back) {
            return Some(Spot::Back);
        }
        if self.head == HEAD && on(&next) {
            return Some(Spot::Next);
        }
        self.cells.iter().position(on).map(Spot::Word)
    }
    pub fn paint(&self, c: &Canvas, t: &Typing, over: Option<Spot>) {
        c.pill(self.w, self.h);
        // Everywhere is something for the mouse, also where the glass is clear.
        c.rect_raw(0., 0., self.w, self.h, (self.h / 2.).min(crate::glass::RADIUS), 0x01000000);
        if self.head == HEAD {
            let done = t.done();
            let mut x = 20.;
            if !done.is_empty() {
                let wide = c.measure(&done, 14., BOLD);
                c.text(&done, x, 20., wide + 12., 14., BOLD, INK, false);
                x += wide + 5.
            }
            c.text(&t.spelling(), x, 20., self.w - 92. - x, 14., BOLD, ACCENT, false);
            if t.pages() > 1 {
                let [back, next] = self.arrows();
                for (r, icon, spot, live) in [(back, "\u{e76b}", Spot::Back, t.page() > 0), (next, "\u{e76c}", Spot::Next, t.page() + 1 < t.pages())] {
                    if over == Some(spot) && live {
                        c.rect(r[0], r[1], r[2], r[3], 9., 0x1c1d324e)
                    }
                    c.icon(icon, r[0] + r[2] / 2., 20., 12., if live { INK } else { FAINT })
                }
                c.text(&(t.page() + 1).to_string(), self.w - 62., 20., 30., 11., REG, DIM, true)
            }
        }
        if self.cells.is_empty() {
            let hint = if t.numbers() { "A number, a sum or a date" } else { "Enter keeps the letters" };
            c.text(hint, 20., self.head + CELL / 2., self.w - 30., 13., REG, DIM, false)
        }
        for (i, (r, word)) in self.cells.iter().zip(t.shown()).enumerate() {
            let [x, y, w, h] = *r;
            let cy = y + h / 2.;
            if t.place(i) == Some(t.at) && !t.ahead {
                c.lens(x, y, w, h, 15.)
            } else if over == Some(Spot::Word(i)) {
                c.rect(x, y, w, h, 15., 0x1c1d324e)
            }
            // Behind v the digits write, so letters choose.
            let key = if t.numbers() { ((b'a' + i as u8) as char).to_string() } else { (i + 1).to_string() };
            c.text(&key, x + 4., cy, 16., 11., REG, DIM, true);
            c.text(&word.text, x + 19., cy, w - 21., 16., BOLD, INK, false);
        }
    }
}
/// Pictures of the box for the documentation and to look at.
#[cfg(test)]
pub fn fixture(paint: &Painter) {
    use crate::{ime::Mix, memory::Memory, typing::Tools};
    let (memory, mix) = (Memory::default(), Mix::default());
    let tools = Tools { dict: crate::ime::tests::dict(), memory: &memory, mix: &mix, preferred: &[], ahead: true, signs: true, traditional: false, double: "" };
    for dark in [false, true] {
        crate::glass::preview(dark, true);
        for (name, letters, size, list) in [("sentence", "jintianwanshangwomenquchihuoguo", 7, false), ("word", "kaixin", 9, false), ("list", "zhongguo", 7, true), ("numbers", "v1234.5", 5, false), ("picked", "nihaoshijie", 7, false), ("next", "", 9, false), ("empty", "v", 5, false)] {
            let mut t = Typing::sized(size);
            if letters.is_empty() {
                t.offer(["人民", "共产党", "政府"].map(String::from).into())
            }
            letters.chars().for_each(|c| t.letter(c, &tools));
            if name == "picked" {
                let i = t.choices.iter().position(|c| c.text == "你好").unwrap();
                t.choose(i, &tools);
            }
            let plan = Plan::new(&t, list, |s, px, f| paint.measure(s, px, f));
            let c = paint.surface(plan.w, plan.h, 1.5).unwrap();
            plan.paint(&c, &t, Some(Spot::Word(2)));
            c.save(&format!("pinyin-{name}-{}.bmp", if dark { "dark" } else { "light" }))
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::ime::Candidate;
    #[test]
    fn the_mouse_finds_what_it_sees() {
        let choices = (0..20).map(|i| Candidate { text: "字".repeat(1 + i % 3), used: 2, ..Default::default() }).collect();
        let mut t = Typing::sized(5);
        t.letters = "zi".into();
        t.choices = choices;
        let measure = |s: &str, px: f32, _| s.chars().count() as f32 * px;
        for list in [false, true] {
            let p = Plan::new(&t, list, measure);
            assert_eq!(p.cells.len(), 5);
            for (i, r) in p.cells.iter().enumerate() {
                assert!(r[0] >= PAD && r[0] + r[2] <= p.w - PAD + 0.6 && r[1] + r[3] <= p.h);
                assert_eq!(p.hit(r[0] + 2., r[1] + 9.), Some(Spot::Word(i)))
            }
            assert_eq!(p.hit(p.w - 20., 15.), Some(Spot::Next));
            assert_eq!(p.hit(p.w - 75., 15.), Some(Spot::Back));
            assert_eq!(p.hit(2., 2.), None);
        }
    }
}