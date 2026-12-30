//! What the Chinese input remembers: chosen words, words put together by hand, and which word followed which.
use std::collections::HashMap;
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
#[derive(Default)]
pub struct Memory {
    words: Vec<Own>,
    pairs: HashMap<(String, String), u32>,
    today: u32,
}
impl Memory {
    pub fn words(&self) -> &[Own] {
        &self.words
    }
    pub fn today(&self) -> u32 {
        self.today
    }
    /// The word sent just before.
    pub fn last(&self) -> Option<&str> {
        None
    }
    pub fn pairs(&self) -> bool {
        !self.pairs.is_empty()
    }
    pub fn follows(&self, before: &str, word: &str) -> i32 {
        if self.pairs.is_empty() {
            return 0;
        }
        self.pairs.get(&(before.to_string(), word.to_string())).map_or(0, |n| 9_000 * (*n).min(3) as i32)
    }
}
