//! What the Chinese input remembers: chosen words, words put together by hand, and which word followed which.
//! It stays on this computer, in one file that only this Windows account can read.
use crate::ime::Dictionary;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
#[path = "user_data.rs"]
mod user_data;
const WORDS: usize = 4000;
const PAIRS: usize = 8000;
/// Two words sent further apart than this have nothing to do with each other.
const TOGETHER: Duration = Duration::from_secs(12);
#[derive(Clone, Debug, PartialEq)]
pub struct Own {
    pub text: String,
    /// Syllables, as numbers of the dictionary.
    pub sounds: Vec<u16>,
    pub count: u32,
    /// Day of the last use.
    pub day: u32,
    /// How common the dictionary says it is. 0: it does not know it.
    pub listed: u16,
}
impl Own {
    pub fn weight(&self, today: u32) -> i32 {
        // Half forgotten after two months.
        let fresh = 0.5f32.powf(today.saturating_sub(self.day) as f32 / 60.);
        let known = if self.listed > 0 { self.listed as i32 } else { 34_000 };
        known + (7_000. * (self.count.min(5) as f32) * fresh) as i32
    }
}
/// The file. Syllables are written out, so another dictionary can read it.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    words: Vec<(String, String, u32, u32)>,
    pairs: Vec<(String, String, u32)>,
    hidden: Vec<String>,
}
#[derive(Default)]
pub struct Memory {
    words: Vec<Own>,
    pairs: HashMap<String, HashMap<String, u32>>,
    hidden: HashSet<String>,
    today: u32,
    last: Option<(String, Instant)>,
    /// Since when something is not in the file yet.
    changed: Option<Instant>,
    file: Option<PathBuf>,
    /// There has been a file.
    written: bool,
}
fn day() -> u32 {
    (SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() / 86_400) as u32
}
fn chinese(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| matches!(c as u32, 0x3400..=0x9fff | 0x3007))
}
impl Memory {
    pub fn load(path: &Path, dict: &Dictionary) -> Self {
        let mut m = Self { today: day(), file: Some(path.to_path_buf()), ..Default::default() };
        m.written = path.exists();
        let saved: Saved = fs::read(path)
            .ok()
            .and_then(|b| user_data::crypt(&b, false).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        for (text, sounds, count, day) in saved.words {
            let sounds: Option<Vec<u16>> = sounds.split(' ').map(|s| dict.id(s)).collect();
            if let Some(sounds) = sounds.filter(|s| s.len() == text.chars().count()) {
                let listed = dict.weight(&text, &sounds).unwrap_or(0);
                m.words.push(Own { text, sounds, count, day, listed })
            }
        }
        for (a, b, n) in saved.pairs {
            m.pairs.entry(a).or_default().insert(b, n);
        }
        m.hidden = saved.hidden.into_iter().collect();
        m
    }
    /// The settings have deleted the file: what was learned is gone here too.
    pub fn deleted(&self) -> bool {
        self.written && self.file.as_ref().is_some_and(|f| !f.exists())
    }
    pub fn words(&self) -> &[Own] {
        &self.words
    }
    pub fn today(&self) -> u32 {
        self.today
    }
    /// The word sent just before.
    pub fn last(&self) -> Option<&str> {
        self.last.as_ref().filter(|l| l.1.elapsed() < TOGETHER).map(|l| l.0.as_str())
    }
    /// A new sentence, another place, another program.
    pub fn stop(&mut self) {
        self.last = None
    }
    pub fn sent(&mut self, word: &str) {
        self.last = Some((word.to_string(), Instant::now()))
    }
    pub fn pairs(&self) -> bool {
        !self.pairs.is_empty()
    }
    pub fn follows(&self, before: &str, word: &str) -> i32 {
        self.pairs.get(before).and_then(|p| p.get(word)).map_or(0, |n| 9_000 * (*n).min(3) as i32)
    }
    /// What came after this word before, most often first.
    pub fn next(&self, before: &str) -> Vec<String> {
        let mut found: Vec<_> = self.pairs.get(before).into_iter().flatten().collect();
        found.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        found.into_iter().map(|f| f.0.clone()).filter(|w| !self.is_hidden(w)).collect()
    }
    pub fn is_hidden(&self, word: &str) -> bool {
        self.hidden.contains(word)
    }
    pub fn hides(&self) -> bool {
        !self.hidden.is_empty()
    }
    fn count(&mut self, text: &str, sounds: &[u16], dict: &Dictionary, new: bool) {
        if sounds.is_empty() || !chinese(text) || sounds.len() != text.chars().count() {
            return;
        }
        let today = self.today;
        if let Some(w) = self.words.iter_mut().find(|w| w.text == text && w.sounds == sounds) {
            w.count += 1;
            w.day = today
        } else if new {
            let listed = dict.weight(text, sounds).unwrap_or(0);
            self.words.push(Own { text: text.into(), sounds: sounds.to_vec(), count: 1, day: today, listed })
        }
        self.hidden.remove(text);
    }
    /// A composition is finished. `picked`: the words of every choice made by hand, and whether each was not
    /// the first suggestion. What came first anyway needs no learning.
    pub fn learn(&mut self, picked: &[(Vec<(String, Vec<u16>)>, bool)], dict: &Dictionary) {
        self.today = day();
        let mut before = self.last().map(str::to_string);
        for (words, unusual) in picked {
            for (text, sounds) in words {
                self.count(text, sounds, dict, *unusual);
                if chinese(text) {
                    if let Some(b) = before.take() {
                        *self.pairs.entry(b).or_default().entry(text.clone()).or_default() += 1
                    }
                    before = Some(text.clone())
                } else {
                    before = None
                }
            }
        }
        // Put together by hand: from now on it is one word.
        if picked.len() > 1 {
            let all = || picked.iter().flat_map(|p| &p.0);
            let text: String = all().map(|w| w.0.as_str()).collect();
            let sounds: Vec<u16> = all().flat_map(|w| w.1.iter().copied()).collect();
            if (2..=8).contains(&text.chars().count()) && all().all(|w| !w.1.is_empty()) {
                self.count(&text, &sounds, dict, true)
            }
        }
        self.last = before.map(|b| (b, Instant::now()));
        self.changed.get_or_insert_with(Instant::now);
        self.trim()
    }
    /// Another word was chosen although this one stood first.
    pub fn passed_over(&mut self, text: &str) {
        if let Some(w) = self.words.iter_mut().find(|w| w.text == text) {
            w.count /= 2
        }
    }
    /// Never suggest this word again. Choosing it, character by character, brings it back.
    pub fn forget(&mut self, text: &str) {
        self.words.retain(|w| w.text != text);
        for p in self.pairs.values_mut() {
            p.remove(text);
        }
        if text.chars().count() > 1 {
            self.hidden.insert(text.into());
        }
        self.changed.get_or_insert_with(Instant::now);
    }
    fn trim(&mut self) {
        if self.words.len() > WORDS {
            let today = self.today;
            self.words.sort_by_key(|w| std::cmp::Reverse(w.count.min(9) * 20 + 400u32.saturating_sub(today.saturating_sub(w.day))));
            self.words.truncate(WORDS * 9 / 10)
        }
        if self.pairs.values().map(HashMap::len).sum::<usize>() > PAIRS {
            for p in self.pairs.values_mut() {
                p.retain(|_, n| {
                    *n /= 2;
                    *n > 0
                })
            }
            self.pairs.retain(|_, p| !p.is_empty())
        }
    }
    fn bytes(&self, dict: &Dictionary) -> Option<Vec<u8>> {
        let spell = |s: &[u16]| s.iter().map(|i| dict.names[*i as usize].as_str()).collect::<Vec<_>>().join(" ");
        let saved = Saved {
            words: self.words.iter().map(|w| (w.text.clone(), spell(&w.sounds), w.count, w.day)).collect(),
            pairs: self.pairs.iter().flat_map(|(a, p)| p.iter().map(|(b, n)| (a.clone(), b.clone(), *n))).collect(),
            hidden: self.hidden.iter().cloned().collect(),
        };
        serde_json::to_vec(&saved).ok()
    }
    /// Write it down when nothing has changed for a moment, or `now`.
    pub fn save(&mut self, dict: &Dictionary, now: bool) {
        if !self.changed.is_some_and(|c| now || c.elapsed() > Duration::from_secs(4)) {
            return;
        }
        self.changed = None;
        let (Some(path), Some(bytes)) = (self.file.clone(), self.bytes(dict)) else { return };
        let write = move || {
            if let Ok(b) = user_data::crypt(&bytes, true) {
                let _ = user_data::replace(&path, &b);
            }
        };
        self.written = true;
        if now {
            write()
        } else {
            std::thread::spawn(write);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::ime::{tests::dict, Mix, Reader};
    fn read(m: &Memory, s: &str) -> Vec<String> {
        Reader { dict: dict(), memory: m, mix: &Mix::default() }.read(s, m.last()).into_iter().map(|c| c.text).collect()
    }
    fn word(text: &str, sounds: &str) -> Vec<(String, Vec<u16>)> {
        vec![(text.into(), sounds.split(' ').map(|s| dict().id(s).unwrap()).collect())]
    }
    #[test]
    fn choices_move_up() {
        let mut m = Memory::default();
        assert_eq!(read(&m, "shi")[0], "是");
        for _ in 0..2 {
            m.learn(&[(word("时", "shi"), true)], dict());
            m.stop()
        }
        assert_eq!(read(&m, "shi")[0], "时");
        // What was first already leaves no trace.
        m.learn(&[(word("你好", "ni hao"), false)], dict());
        assert_eq!(m.words().len(), 1);
    }
    #[test]
    fn new_words_and_pairs() {
        let mut m = Memory::default();
        assert!(!read(&m, "liangpixiao").contains(&"亮皮小".to_string()));
        m.learn(&[(word("亮", "liang"), true), (word("皮", "pi"), true), (word("小", "xiao"), true)], dict());
        assert_eq!(read(&m, "liangpixiao")[0], "亮皮小");
        assert!(read(&m, "lpx").iter().take(3).any(|w| w == "亮皮小"));
        assert_eq!(m.last(), Some("小"));
        m.stop();
        m.learn(&[(vec![word("我", "wo").remove(0), word("想", "xiang").remove(0)], false)], dict());
        assert_eq!(m.next("我"), ["想"]);
        m.forget("亮皮小");
        assert!(!read(&m, "liangpixiao").contains(&"亮皮小".to_string()));
        m.forget("你好");
        assert!(!read(&m, "nihao").contains(&"你好".to_string()));
    }
    #[test]
    fn the_file_keeps_it_and_nobody_can_read_it() {
        let path = std::env::temp_dir().join(format!("livepixel-words-{}.bin", std::process::id()));
        let mut m = Memory::load(&path, dict());
        m.learn(&[(word("亮", "liang"), true), (word("皮", "pi"), true)], dict());
        m.forget("您好");
        m.save(dict(), true);
        let bytes = fs::read(&path).unwrap();
        assert!(!bytes.windows(6).any(|w| w == "亮皮".as_bytes()));
        assert!(!m.deleted());
        let again = Memory::load(&path, dict());
        assert_eq!(again.words().len(), 3);
        assert!(again.is_hidden("您好"));
        assert_eq!(again.next("亮"), ["皮"]);
        let _ = fs::remove_file(path);
        assert!(m.deleted() && again.deleted());
    }
}
