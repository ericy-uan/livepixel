//! One composition: the letters, the words already picked for its beginning, and the choices for the rest.
//! It knows nothing of keys and windows, so all of it can be tested.
use crate::ime::{plain, spelled, Candidate, Dictionary, Mix, Reader, LETTERS};
use crate::{extras, memory::Memory};
#[derive(Default)]
pub struct Typing {
    /// Letters not turned into words yet, with ' between syllables where somebody typed one.
    pub letters: String,
    /// Words picked for the beginning, each with the letters it stands for.
    picked: Vec<(Candidate, String, bool)>,
    pub choices: Vec<Candidate>,
    /// The marked choice.
    pub at: usize,
    pub size: usize,
    /// Not letters in words, but words that may come next.
    pub ahead: bool,
    /// The letters written out, for double Pinyin.
    full: String,
}
/// The words of one choice, and whether it was not the first suggestion.
pub type Picked = (Vec<(String, Vec<u16>)>, bool);
/// Everything needed to find words.
pub struct Tools<'a> {
    pub dict: &'a Dictionary,
    pub memory: &'a Memory,
    pub mix: &'a Mix,
    pub preferred: &'a [(String, String)],
    pub ahead: bool,
    pub signs: bool,
    pub traditional: bool,
    /// The scheme of double Pinyin, or nothing.
    pub double: &'a str,
}
impl Tools<'_> {
    /// The letters written out, when two keys stand for a syllable.
    fn full(&self, keys: &str) -> String {
        extras::written(self.double, keys, |s| self.dict.id(s).is_some()).unwrap_or_else(|| keys.into())
    }
}
impl Typing {
    #[cfg(test)]
    pub fn sized(size: usize) -> Self {
        Self { size, ..Default::default() }
    }
    pub fn is_empty(&self) -> bool {
        self.letters.is_empty() && self.picked.is_empty() && !self.ahead
    }
    pub fn clear(&mut self) {
        let size = self.size;
        *self = Self { size, ..Default::default() }
    }
    fn size(&self) -> usize {
        self.size.clamp(3, 9)
    }
    pub fn page(&self) -> usize {
        self.at / self.size()
    }
    pub fn pages(&self) -> usize {
        self.choices.len().div_ceil(self.size()).max(1)
    }
    pub fn shown(&self) -> &[Candidate] {
        let from = self.page() * self.size();
        &self.choices[from.min(self.choices.len())..(from + self.size()).min(self.choices.len())]
    }
    /// The words so far.
    pub fn done(&self) -> String {
        self.picked.iter().map(|p| p.0.text.as_str()).collect()
    }
    /// The letters as they are shown, cut into syllables.
    pub fn spelling(&self) -> String {
        if self.numbers() {
            return self.letters.clone();
        }
        let (letters, marks) = plain(&self.full);
        let c = self.choices.get(self.at).or(self.choices.first());
        // The best reading of everything shows how the rest is cut.
        let whole = self.choices.iter().find(|c| c.used == letters.len()).map_or(0, |c| c.cuts);
        let mut out = spelled(&letters, marks | c.map_or(0, |c| c.cuts | whole >> c.used << c.used));
        if self.letters.ends_with('\'') {
            out.push('\'')
        }
        out
    }
    /// After v come numbers, sums and dates.
    pub fn numbers(&self) -> bool {
        self.letters.starts_with('v') && self.full == self.letters
    }
    /// With double Pinyin the key ; may stand for ing. It does when a syllable is half typed.
    pub fn half(&self, scheme: &str) -> bool {
        extras::semicolon(scheme) && !self.ahead && self.letters.chars().filter(|c| *c != '\'').count() % 2 == 1
    }
    /// The letters exactly as typed, after the words already picked.
    pub fn raw(&self) -> String {
        self.done() + &self.letters.replace('\'', "")
    }
    pub fn refresh(&mut self, t: &Tools) {
        self.at = 0;
        self.choices.clear();
        self.full = t.full(&self.letters);
        if self.numbers() {
            self.choices = extras::numbers(&self.letters[1..]).into_iter().map(|text| Candidate { text, used: self.letters.len(), ..Default::default() }).collect();
            return;
        }
        let (letters, _) = plain(&self.full);
        if letters.is_empty() {
            return;
        }
        // Words from the settings come first: written in full, then while they are being typed.
        if self.picked.is_empty() {
            for exact in [true, false] {
                for (input, word) in t.preferred {
                    let fits = if exact { *input == letters } else { t.ahead && input.starts_with(&letters) };
                    if fits && !self.choices.iter().any(|c| c.text == *word) {
                        self.choices.push(Candidate { text: word.clone(), used: letters.len(), ..Default::default() })
                    }
                }
            }
        }
        let before = self.picked.last().and_then(|p| p.0.words.last()).map(|w| w.0.as_str());
        let found = Reader { dict: t.dict, memory: t.memory, mix: t.mix }.read(&self.full, before.or(t.memory.last()));
        for c in found {
            if !self.choices.iter().any(|x| x.text == c.text) {
                self.choices.push(c)
            }
        }
        if self.picked.is_empty() {
            self.beside(&letters, t)
        }
        if t.traditional {
            for c in &mut self.choices {
                c.text = extras::traditional(&c.text)
            }
        }
    }
    /// What is no word: today's date, pictures, English.
    fn beside(&mut self, letters: &str, t: &Tools) {
        let extra = |text: &str| Candidate { text: text.into(), used: letters.len(), ..Default::default() };
        let mut at = self.choices.len().min(1);
        for text in extras::now(letters) {
            self.choices.insert(at, extra(&text));
            at += 1
        }
        if t.double.is_empty() {
            let short = Reader { dict: t.dict, memory: t.memory, mix: t.mix }.short(letters);
            for word in extras::english(letters) {
                // hello is no Pinyin, but women is.
                let first = word == letters && short > 1;
                if short > 0 || word == letters {
                    self.choices.insert(if first { 0 } else { self.choices.len().min(2) }, extra(word))
                }
            }
        }
        if t.signs {
            let found: Vec<String> = self.choices.iter().take(4).filter(|c| c.used == letters.len()).flat_map(|c| extras::signs(&c.text)).collect();
            let mut at = self.choices.len().min(if found.len() > 2 { 1 } else { 4 });
            for text in found.into_iter().take(5) {
                if !self.choices.iter().any(|c| c.text == text) {
                    self.choices.insert(at, extra(&text));
                    at += 1
                }
            }
        }
    }
    /// Words that may come next, before a letter is typed.
    pub fn offer(&mut self, words: Vec<String>) {
        self.clear();
        self.ahead = !words.is_empty();
        self.choices = words.into_iter().map(|text| Candidate { text, ..Default::default() }).collect()
    }
    pub fn letter(&mut self, c: char, t: &Tools) {
        if self.ahead {
            self.clear()
        }
        if self.letters.len() < LETTERS {
            self.letters.push(c);
            self.refresh(t)
        }
    }
    /// ' keeps syllables apart: xi'an is not xian.
    pub fn mark(&mut self, t: &Tools) {
        if !self.letters.is_empty() && !self.letters.ends_with('\'') {
            self.letters.push('\'');
            self.refresh(t)
        }
    }
    /// Takes back a letter. At the beginning of the letters, the last picked word becomes letters again.
    pub fn back(&mut self, t: &Tools) {
        if self.letters.pop().is_none() || self.letters.is_empty() {
            if let Some((_, letters, _)) = self.picked.pop() {
                self.letters = letters
            }
        }
        self.refresh(t)
    }
    /// The word at this place of the page. Nothing: there is no such place.
    pub fn place(&self, on_page: usize) -> Option<usize> {
        let i = self.page() * self.size() + on_page;
        (on_page < self.size() && i < self.choices.len()).then_some(i)
    }
    /// Take a word. When letters are left over they stay, and the choices are for them.
    /// Otherwise this is the finished text with the words in it.
    pub fn choose(&mut self, i: usize, t: &Tools) -> Option<(String, Vec<Picked>)> {
        let c = self.choices.get(i)?.clone();
        let unusual = i > 0 && self.choices[0].used == c.used;
        // Rather this short word than the long one that was suggested.
        let shorter = i > 0 && !unusual;
        // With double Pinyin every syllable is two keys, however long it is written.
        let used = if t.double.is_empty() || self.numbers() {
            c.used
        } else {
            let (full, marks) = plain(&self.full);
            if c.used >= full.len() { LETTERS } else { 2 * (1..=c.used).filter(|i| marks >> i & 1 == 1).count() }
        };
        let (mut seen, mut end) = (0, self.letters.len());
        for (i, l) in self.letters.char_indices() {
            if l != '\'' {
                if seen == used {
                    end = i;
                    break;
                }
                seen += 1
            }
        }
        let rest = self.letters.split_off(end);
        self.picked.push((c, std::mem::replace(&mut self.letters, rest), unusual || shorter));
        if !self.letters.is_empty() {
            self.refresh(t);
            return None;
        }
        let words = self.picked.iter().map(|p| {
            let words = if p.0.words.is_empty() { vec![(p.0.text.clone(), vec![])] } else { p.0.words.clone() };
            (words, p.2)
        });
        let out = (self.done(), words.collect());
        self.clear();
        Some(out)
    }
    /// The words picked and the marked one, for text that ends before all letters are words.
    pub fn marked(&self) -> Option<&Candidate> {
        self.choices.get(self.at)
    }
    pub fn turn(&mut self, forward: bool) {
        let page = if forward { (self.page() + 1).min(self.pages() - 1) } else { self.page().saturating_sub(1) };
        self.at = page * self.size()
    }
    pub fn step(&mut self, forward: bool) {
        self.at = if forward { (self.at + 1).min(self.choices.len().saturating_sub(1)) } else { self.at.saturating_sub(1) }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    pub fn with(f: impl FnOnce(&Tools)) {
        let (memory, mix) = (Memory::default(), Mix::default());
        f(&Tools { dict: crate::ime::tests::dict(), memory: &memory, mix: &mix, preferred: &[("yxq".into(), "优先区".into())], ahead: true, signs: true, traditional: false, double: "" })
    }
    fn write(t: &mut Typing, s: &str, tools: &Tools) {
        for c in s.chars() {
            if c == '\'' {
                t.mark(tools)
            } else {
                t.letter(c, tools)
            }
        }
    }
    #[test]
    fn words_one_after_the_other() {
        with(|tools| {
            let mut t = Typing { size: 9, ..Default::default() };
            write(&mut t, "nihaoshijie", tools);
            assert_eq!(t.spelling(), "ni'hao'shi'jie");
            let i = t.choices.iter().position(|c| c.text == "你").unwrap();
            assert_eq!(t.choose(i, tools), None);
            assert_eq!((t.done().as_str(), t.letters.as_str()), ("你", "haoshijie"));
            // Backspace takes back letters first, then the word.
            t.back(tools);
            assert_eq!(t.letters, "haoshiji");
            t.letters = "h".into();
            t.back(tools);
            assert_eq!((t.done().as_str(), t.letters.as_str()), ("", "ni"));
            let (text, words) = t.choose(0, tools).unwrap();
            assert_eq!((text.as_str(), words.len()), ("你", 1));
            assert!(t.is_empty());
        })
    }
    #[test]
    fn numbers_dates_pictures_and_english() {
        with(|tools| {
            let mut t = Typing { size: 9, ..Default::default() };
            let mut first = |s: &str, n: usize| {
                t.clear();
                write(&mut t, s, tools);
                t.choices.iter().take(n).map(|c| c.text.clone()).collect::<Vec<_>>()
            };
            assert_eq!(first("v12+3", 2), ["15", "12+3=15"]);
            assert!(first("v", 1).is_empty());
            assert!(first("rq", 4)[1].contains('年'));
            assert!(first("kaixin", 6).contains(&"😊".into()));
            assert!(first("jiantou", 6).contains(&"→".into()));
            assert_eq!(first("hello", 1), ["hello"]);
            assert_eq!(first("women", 1), ["我们"]);
            assert!(first("women", 9).iter().all(|c| c != "women"));
        })
    }
    #[test]
    fn double_pinyin_and_traditional() {
        with(|tools| {
            let tools = &Tools { double: "xiaohe", traditional: true, preferred: &[], ..*tools };
            let mut t = Typing { size: 9, ..Default::default() };
            write(&mut t, "xtxihjyu", tools);
            assert_eq!(t.spelling(), "xue'xi'han'yu");
            assert!(t.choices.iter().any(|c| c.text == "學習"), "{:?}", t.shown());
            let i = t.choices.iter().position(|c| c.text == "學習").unwrap();
            assert_eq!(t.choose(i, tools), None);
            assert_eq!((t.letters.as_str(), t.choices[0].text.as_str()), ("hjyu", "漢語"));
            let (text, words) = t.choose(0, tools).unwrap();
            assert_eq!((text.as_str(), words[1].0[0].0.as_str()), ("學習漢語", "汉语"));
            write(&mut t, "vs", tools);
            assert!(!t.numbers());
            assert_eq!(t.choices[0].text, "中");
        })
    }
    #[test]
    fn marks_pages_and_own_words() {
        with(|tools| {
            let mut t = Typing { size: 5, ..Default::default() };
            write(&mut t, "xi'an'", tools);
            assert_eq!(t.spelling(), "xi'an'");
            assert_eq!(t.raw(), "xian");
            t.clear();
            write(&mut t, "shi", tools);
            assert_eq!(t.shown().len(), 5);
            t.turn(true);
            assert_eq!((t.page(), t.place(1)), (1, Some(6)));
            assert_eq!(t.place(5), None);
            t.step(false);
            assert_eq!((t.at, t.page()), (4, 0));
            t.turn(false);
            assert_eq!(t.at, 0);
            t.clear();
            write(&mut t, "yx", tools);
            assert_eq!(t.choices[0].text, "优先区");
            t.clear();
            write(&mut t, "xi'anhuan", tools);
            let i = t.choices.iter().position(|c| c.text == "西安").unwrap();
            assert_eq!(t.choose(i, tools), None);
            assert_eq!(t.letters, "huan");
        })
    }
}
