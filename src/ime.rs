//! Turns Pinyin letters into Chinese words and sentences. No window, no keyboard and no files here.
//!
//! Every word is a row of syllables, sorted, so all words that start with the same sounds are neighbours.
//! Letters are read as syllables in every sensible way: written out, only the first letter, still
//! unfinished at the end, or with a sound that somebody mixes up. The cheapest row of words wins.
use crate::memory::Memory;
use inputx_pinyin::{PinyinDict, VALID_SYLLABLES};
use std::collections::{HashMap, HashSet};
/// Longest composition, in letters.
pub const LETTERS: usize = 60;
/// What one more word costs. A sentence of few long words beats one of many short ones.
const WORD: i32 = 80_000;
const INITIAL: i32 = 9_000;
const UNFINISHED: i32 = 7_000;
const MIXED: i32 = 14_000;
const LETTER: i32 = 400_000;
/// Ways to a place in the sentence that are kept.
const WAYS: usize = 5;

/// Sounds that can be mixed up, as shown in the settings.
pub const MIXES: [(&str, &str); 9] = [
    ("z", "zh"),
    ("c", "ch"),
    ("s", "sh"),
    ("l", "n"),
    ("f", "h"),
    ("l", "r"),
    ("an", "ang"),
    ("en", "eng"),
    ("in", "ing"),
];
#[derive(Clone, Copy)]
struct Entry {
    start: u32,
    len: u8,
    weight: u16,
}
/// One reading of the letters at some place.
#[derive(Clone, Copy, Debug)]
struct Sound {
    /// Syllables from..to fit.
    from: u16,
    to: u16,
    letters: u8,
    cost: i32,
}
#[derive(Clone, Copy)]
enum Word {
    Listed(u32),
    Own(u32),
    Plain(u8),
}
#[derive(Clone, Copy)]
struct Edge {
    cost: i32,
    word: Word,
    /// Bit n: a syllable ends after letter n.
    cuts: u64,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Candidate {
    pub text: String,
    /// How many letters it stands for. The rest stays in the composition.
    pub used: usize,
    /// The words in it with their syllables, for the memory. Empty: nothing to remember.
    pub words: Vec<(String, Vec<u16>)>,
    pub cuts: u64,
    /// A word about where it comes from.
    pub note: String,
}
pub struct Dictionary {
    pub names: Vec<String>,
    entries: Vec<Entry>,
    syllables: Vec<u16>,
    text: Vec<u16>,
    source: PinyinDict,
}
fn vowel(s: &str) -> bool {
    s.contains(['a', 'e', 'i', 'o', 'u', 'v'])
}
/// Slips of the finger and other spellings of the same syllable.
fn repaired(s: &str) -> Option<String> {
    for (wrong, right) in [
        ("gn", "ng"),
        ("mg", "ng"),
        ("uei", "ui"),
        ("uen", "un"),
        ("iou", "iu"),
        ("lue", "lve"),
        ("nue", "nve"),
        ("jv", "ju"),
        ("qv", "qu"),
        ("xv", "xu"),
        ("yv", "yu"),
    ] {
        if s.contains(wrong) {
            return Some(s.replacen(wrong, right, 1));
        }
    }
    None
}
/// Everyday words that the dictionary lacks, with how common they are in thousands.
const EXTRA: &str = "zhong guo ren 中国人 40|qing bang 请帮 36|qing bang wo 请帮我 34|yi bu 一部 42|yi ben 一本 36|yi zhang 一张 38|yi tai 一台 34|yi jian 一件 38|yi tiao 一条 37|yi zhi 一只 36|yi bei 一杯 33|zai ma 在吗 36|zai na 在哪 38|zai na li 在哪里 38|zai nar 在哪儿 34|wei xin 微信 42|dou yin 抖音 38|zhi fu bao 支付宝 38|wai mai 外卖 38|kuai di 快递 38|er wei ma 二维码 36|ren gong zhi neng 人工智能 34|shou ji hao 手机号 34|hao ba 好吧 42|hao de ya 好的呀 28|mei guan xi 没关系 40|bu ke qi 不客气 38|xin ku le 辛苦了 36|chi fan le ma 吃饭了吗 32|dui bu qi 对不起 42|wan an 晚安 38|zao an 早安 36|zao shang hao 早上好 38|xia wu hao 下午好 34|wan shang hao 晚上好 36|hao jiu bu jian 好久不见 34|zai jian 再见 42|sheng ri kuai le 生日快乐 36|xin nian kuai le 新年快乐 36|gong xi fa cai 恭喜发财 32|jia you 加油 42|ha ha ha 哈哈哈 42|ha ha ha ha 哈哈哈哈 38|bu zhi dao 不知道 46|wo ye shi 我也是 38|mei wen ti 没问题 41|deng yi xia 等一下 40|zen me ban 怎么办 42|wei shen me 为什么 47|shen me shi hou 什么时候 42|duo shao qian 多少钱 40|ji dian le 几点了 34";
/// How common a word is. Some numbers in the dictionary were put in by hand and are far too high:
/// round thousands for words from offices and banks, and a few typing mistakes.
fn weight(word: &str, given: u64) -> u16 {
    if word.chars().nth(1).is_none() {
        return given.min(65_535) as u16;
    }
    match word {
        "中国" => 48_000,
        "继续" => 43_000,
        "不过" | "但是" | "非常" | "好的" | "谢谢" | "可是" | "所以" | "特别" | "没问题" | "支持" => 44_000,
        "马上" | "没事" | "明白" | "了解" | "收到" | "等一下" | "加油" | "理解" | "同意" | "感谢" => 41_000,
        "开发" | "加班" | "用户" | "网站" | "密码" | "登录" | "注册" | "数据库" | "代码" => 36_000,
        "背景" => 40_000,
        "指导" | "优势" => 38_000,
        "外卖" | "恶心" => 37_000,
        "及时" => 36_000,
        "视野" => 31_000,
        "缺失" => 28_000,
        "急需" => 26_000,
        "积蓄" => 22_000,
        "年化收益率" => 20_000,
        _ => match given {
            60_000.. => 32_000,
            55_000 => 30_000,
            50_000 => 27_000,
            45_000 => 24_000,
            40_000 => 22_000,
            w => w as u16,
        },
    }
}
impl Dictionary {
    pub fn new() -> Self {
        let source = PinyinDict::embedded();
        let mut names: Vec<String> = VALID_SYLLABLES.iter().map(|s| s.to_string()).collect();
        let mut readings: HashSet<(char, String)> = HashSet::new();
        source.prefix_for_each("", |code, word, _| {
            let mut c = word.chars();
            if let (Some(c), None) = (c.next(), c.next()) {
                if vowel(code) && code.len() <= 6 {
                    names.push(code.to_string());
                    readings.insert((c, code.to_string()));
                }
            }
        });
        names.sort();
        names.dedup();
        let ids: HashMap<&str, u16> = names.iter().enumerate().map(|(i, s)| (s.as_str(), i as u16)).collect();
        let mut rows: Vec<(Vec<u16>, Vec<u16>, u16)> = Vec::with_capacity(240_000);
        source.prefix_for_each("", |code, word, weight| {
            let chars: Vec<char> = word.chars().collect();
            if chars.iter().any(|c| *c as u32 > 0xffff) {
                return;
            }
            let mut best = (usize::MAX, vec![]);
            split(code, &chars, &ids, &readings, &mut vec![], 0, &mut best);
            if best.1.len() == chars.len() {
                rows.push((best.1, chars.iter().map(|c| *c as u16).collect(), self::weight(word, weight)));
            }
        });
        for line in EXTRA.split('|') {
            let parts: Vec<&str> = line.split(' ').collect();
            let (names, rest) = parts.split_at(parts.len() - 2);
            // 哪儿 is one syllable with an r.
            let mut row: Vec<u16> = vec![];
            for n in names {
                match ids.get(n) {
                    Some(id) => row.push(*id),
                    None => row.extend(n.strip_suffix('r').into_iter().flat_map(|n| [ids[n], ids["er"]])),
                }
            }
            let text: Vec<u16> = rest[0].encode_utf16().collect();
            let common = rest[1].parse::<u16>().unwrap_or(30) * 1000;
            match rows.iter_mut().find(|r| r.1 == text && r.0 == row) {
                Some(r) => r.2 = r.2.max(common),
                None => rows.push((row, text, common)),
            }
        }
        rows.sort_by(|a, b| a.0.cmp(&b.0).then(b.2.cmp(&a.2)));
        let (mut entries, mut syllables, mut text) = (Vec::with_capacity(rows.len()), vec![], vec![]);
        for (s, t, weight) in rows {
            entries.push(Entry { start: syllables.len() as u32, len: s.len() as u8, weight });
            syllables.extend(s);
            text.extend(t);
        }
        syllables.shrink_to_fit();
        text.shrink_to_fit();
        Self { names, entries, syllables, text, source }
    }
    fn key(&self, e: usize, depth: usize) -> u16 {
        let e = &self.entries[e];
        if (e.len as usize) > depth {
            self.syllables[e.start as usize + depth] + 1
        } else {
            0
        }
    }
    fn sounds(&self, e: u32) -> &[u16] {
        let e = &self.entries[e as usize];
        &self.syllables[e.start as usize..e.start as usize + e.len as usize]
    }
    fn units(&self, e: usize) -> &[u16] {
        let e = &self.entries[e];
        &self.text[e.start as usize..e.start as usize + e.len as usize]
    }
    fn word(&self, e: u32) -> String {
        String::from_utf16_lossy(self.units(e as usize))
    }
    /// First entry in from..to whose syllable at this depth is not below `key`.
    fn cut(&self, from: usize, to: usize, depth: usize, key: u16) -> usize {
        let (mut a, mut b) = (from, to);
        while a < b {
            let m = (a + b) / 2;
            if self.key(m, depth) < key {
                a = m + 1
            } else {
                b = m
            }
        }
        a
    }
    pub fn id(&self, name: &str) -> Option<u16> {
        self.names.binary_search_by(|n| n.as_str().cmp(name)).ok().map(|i| i as u16)
    }
    /// All syllables that begin with these letters.
    fn starting(&self, s: &str) -> (u16, u16) {
        let from = self.names.partition_point(|n| n.as_str() < s);
        let to = from + self.names[from..].partition_point(|n| n.starts_with(s));
        (from as u16, to as u16)
    }
    /// How common a word is with this reading.
    pub fn weight(&self, word: &str, sounds: &[u16]) -> Option<u16> {
        let (mut a, mut b) = (0, self.entries.len());
        for (d, s) in sounds.iter().enumerate() {
            a = self.cut(a, b, d, s + 1);
            b = self.cut(a, b, d, s + 2);
        }
        let units: Vec<u16> = word.encode_utf16().collect();
        (a..b).take_while(|e| self.entries[*e].len as usize == sounds.len()).find(|e| self.units(*e) == units).map(|e| self.entries[e].weight)
    }
    /// What often follows in words that begin with this one.
    pub fn endings(&self, word: &str, most: usize) -> Vec<String> {
        let units: Vec<u16> = word.encode_utf16().collect();
        if units.len() < 2 {
            return vec![];
        }
        let mut found: Vec<(u16, &[u16])> = (0..self.entries.len())
            .filter(|e| self.entries[*e].len as usize > units.len())
            .map(|e| (self.entries[e].weight, self.units(e)))
            .filter(|(_, u)| u.starts_with(&units))
            .collect();
        found.sort_by_key(|f| std::cmp::Reverse(f.0));
        let mut out: Vec<String> = vec![];
        for (_, u) in found {
            let rest = String::from_utf16_lossy(&u[units.len()..]);
            if !out.contains(&rest) {
                out.push(rest)
            }
            if out.len() == most {
                break;
            }
        }
        out
    }
}
/// Cut the spelling of a word into one syllable for each of its characters. Known readings win:
/// 方案 is fang an, not fan gan.
fn split(rest: &str, chars: &[char], ids: &HashMap<&str, u16>, known: &HashSet<(char, String)>, so_far: &mut Vec<u16>, strange: usize, best: &mut (usize, Vec<u16>)) {
    let at = so_far.len();
    if strange >= best.0 {
        return;
    }
    if at == chars.len() {
        if rest.is_empty() {
            *best = (strange, so_far.clone())
        }
        return;
    }
    for l in (1..=rest.len().min(6)).rev() {
        let Some(s) = rest.get(..l) else { continue };
        // 儿 at the end of a syllable is only an r.
        let name = if s == "r" && chars[at] == '儿' { "er" } else { s };
        if let Some(id) = ids.get(name) {
            so_far.push(*id);
            let odd = !known.contains(&(chars[at], name.to_string())) as usize;
            split(&rest[l..], chars, ids, known, so_far, strange + odd, best);
            so_far.pop();
        }
    }
}
/// Which sounds somebody does not tell apart.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Mix(Vec<(String, String)>);
impl Mix {
    pub fn new(pairs: &[String]) -> Self {
        Self(MIXES.iter().filter(|(a, b)| pairs.iter().any(|p| *p == format!("{a}-{b}"))).map(|(a, b)| (a.to_string(), b.to_string())).collect())
    }
    fn others(&self, s: &str) -> Vec<String> {
        let start = if s.len() > 2 && [b"zh", b"ch", b"sh"].iter().any(|i| s.as_bytes().starts_with(*i)) { 2 } else { 1 };
        let (head, tail) = s.split_at(start.min(s.len()));
        let swap = |part: &str, last: bool| -> Vec<String> {
            let mut out = vec![part.to_string()];
            for (a, b) in &self.0 {
                if vowel(a) != last {
                    continue;
                }
                for (from, to) in [(a, b), (b, a)] {
                    if last && part.ends_with(from.as_str()) && !(from.len() == 2 && part.ends_with(b.as_str())) {
                        out.push(format!("{}{to}", &part[..part.len() - from.len()]))
                    } else if !last && part == from {
                        out.push(to.clone())
                    }
                }
            }
            out
        };
        let mut out = vec![];
        for h in swap(head, false) {
            for t in swap(tail, true) {
                let joined = format!("{h}{t}");
                if joined != s {
                    out.push(joined)
                }
            }
        }
        // "an" and "en" have no consonant in front.
        if vowel(head) {
            out.extend(swap(s, true).into_iter().skip(1))
        }
        out
    }
}
/// The letters without the marks between syllables, and where such a mark stands.
pub fn plain(raw: &str) -> (String, u64) {
    let (mut letters, mut marks) = (String::new(), 0u64);
    for c in raw.chars() {
        if c == '\'' {
            marks |= 1 << letters.len().min(63)
        } else if letters.len() < LETTERS {
            letters.push(c)
        }
    }
    (letters, marks)
}
/// `zhongguo` with its cuts as `zhong'guo`.
pub fn spelled(letters: &str, cuts: u64) -> String {
    let mut out = String::new();
    for (i, c) in letters.chars().enumerate() {
        if i > 0 && cuts >> i & 1 == 1 {
            out.push('\'')
        }
        out.push(c)
    }
    out
}
pub struct Reader<'a> {
    pub dict: &'a Dictionary,
    pub memory: &'a Memory,
    pub mix: &'a Mix,
}
#[derive(Clone, Copy)]
struct Way {
    cost: i32,
    from: usize,
    way: usize,
    edge: Edge,
}
impl Reader<'_> {
    /// How many syllables would be first letters only. 0: it is written out.
    pub fn short(&self, letters: &str) -> usize {
        self.sounds(letters, 0).1
    }
    /// What can start at every letter, and how many syllables have to be cut short.
    fn sounds(&self, letters: &str, marks: u64) -> (Vec<Vec<Sound>>, usize) {
        let n = letters.len();
        let mut full: Vec<Vec<Sound>> = vec![vec![]; n];
        let mut short: Vec<Vec<Sound>> = vec![vec![]; n];
        let whole = |a: usize, b: usize| (a + 1..b).all(|i| marks >> i & 1 == 0);
        for p in 0..n {
            for l in 1..=6.min(n - p) {
                if !whole(p, p + l) {
                    break;
                }
                let s = &letters[p..p + l];
                let mut add = |name: &str, cost: i32| {
                    if let Some(id) = self.dict.id(name) {
                        if !full[p].iter().any(|x| x.from == id && x.letters == l as u8) {
                            full[p].push(Sound { from: id, to: id + 1, letters: l as u8, cost })
                        }
                    }
                };
                add(s, 0);
                if let Some(right) = repaired(s) {
                    add(&right, if s.ends_with("ue") || s.contains('v') { 0 } else { MIXED })
                }
                if !self.mix.0.is_empty() {
                    for other in self.mix.others(s) {
                        add(&other, MIXED)
                    }
                }
                let first = l == 1 && !matches!(s, "a" | "e" | "o") || matches!(s, "zh" | "ch" | "sh");
                if first {
                    let (from, to) = self.dict.starting(s);
                    if from < to {
                        short[p].push(Sound { from, to, letters: l as u8, cost: INITIAL });
                        if let Some(er) = self.dict.id("er").filter(|_| s == "r" && p > 0) {
                            short[p].push(Sound { from: er, to: er + 1, letters: 1, cost: INITIAL })
                        }
                    }
                }
            }
        }
        // First letters alone are only read as syllables where nothing better is possible.
        const FAR: usize = 1 << 20;
        let mut before = vec![FAR; n + 1];
        let mut after = vec![FAR; n + 1];
        before[0] = 0;
        after[n] = 0;
        for p in 0..n {
            for (list, more) in [(&full[p], 0), (&short[p], 1)] {
                for s in list {
                    let e = p + s.letters as usize;
                    before[e] = before[e].min(before[p] + more)
                }
            }
            before[p + 1] = before[p + 1].min(before[p] + 64);
        }
        for p in (0..n).rev() {
            for (list, more) in [(&full[p], 0), (&short[p], 1)] {
                for s in list {
                    after[p] = after[p].min(after[p + s.letters as usize] + more)
                }
            }
            after[p] = after[p].min(after[p + 1] + 64);
        }
        let least = after[0];
        for p in 0..n {
            for s in &short[p] {
                if before[p] + 1 + after[p + s.letters as usize] <= least {
                    full[p].push(*s)
                }
            }
            // The last syllable may not be finished: gu can become guo.
            let s = &letters[p..];
            if s.len() <= 5 && whole(p, n) && !matches!(s, "a" | "e" | "o") {
                let (from, to) = self.dict.starting(s);
                let written = self.dict.id(s).is_some();
                if from < to && !full[p].iter().any(|x| x.from == from && x.to == to) && (written || before[p] + 1 <= least.max(1)) {
                    full[p].push(Sound { from, to, letters: s.len() as u8, cost: UNFINISHED + if written { 6_000 } else { 0 } })
                }
            }
        }
        (full, least)
    }
    /// Every word that can start here. Longer words than the letters say go to `longer`.
    #[allow(clippy::too_many_arguments)]
    fn walk(&self, sounds: &[Vec<Sound>], at: usize, range: (usize, usize), depth: usize, cost: i32, cuts: u64, found: &mut dyn FnMut(usize, usize, i32, u64), longer: &mut dyn FnMut((usize, usize), i32, u64)) {
        for s in &sounds[at] {
            let end = at + s.letters as usize;
            let from = self.dict.cut(range.0, range.1, depth, s.from + 1);
            let to = self.dict.cut(from, range.1, depth, s.to + 1);
            let mut a = from;
            while a < to {
                let key = self.dict.key(a, depth);
                let b = self.dict.cut(a, to, depth, key + 1);
                let (cost, cuts) = (cost + s.cost, cuts | 1 << end);
                let mut e = a;
                while e < b && self.dict.entries[e].len as usize == depth + 1 {
                    found(end, e, cost, cuts);
                    e += 1
                }
                if e < b {
                    if end < sounds.len() {
                        self.walk(sounds, end, (e, b), depth + 1, cost, cuts, found, longer)
                    } else {
                        longer((e, b), cost, cuts)
                    }
                }
                a = b
            }
        }
    }
    /// The same for the words somebody taught it.
    fn own(&self, sounds: &[Vec<Sound>], at: usize, word: &[u16], cost: i32, cuts: u64, found: &mut dyn FnMut(usize, i32, u64)) {
        if word.is_empty() {
            return found(at, cost, cuts);
        }
        if at == sounds.len() {
            return;
        }
        for s in &sounds[at] {
            if (s.from..s.to).contains(&word[0]) {
                let end = at + s.letters as usize;
                self.own(sounds, end, &word[1..], cost + s.cost, cuts | 1 << end, found)
            }
        }
    }
    fn text(&self, w: Word, letters: &str, at: usize) -> String {
        match w {
            Word::Listed(e) => self.dict.word(e),
            Word::Own(i) => self.memory.words()[i as usize].text.clone(),
            Word::Plain(n) => letters[at..at + n as usize].to_string(),
        }
    }
    fn spelling(&self, w: Word) -> Vec<u16> {
        match w {
            Word::Listed(e) => self.dict.sounds(e).to_vec(),
            Word::Own(i) => self.memory.words()[i as usize].sounds.clone(),
            Word::Plain(_) => vec![],
        }
    }
    fn single(&self, e: &Edge, letters: &str, end: usize) -> Candidate {
        let text = self.text(e.word, letters, 0);
        Candidate { words: vec![(text.clone(), self.spelling(e.word))], text, used: end, cuts: e.cuts, note: String::new() }
    }
    /// The candidates for these letters, best first. `before` is the word in front of them.
    pub fn read(&self, raw: &str, before: Option<&str>) -> Vec<Candidate> {
        let (letters, marks) = plain(raw);
        let n = letters.len();
        if n == 0 {
            return vec![];
        }
        let (sounds, _) = self.sounds(&letters, marks);
        let all = (0, self.dict.entries.len());
        // Edges by start and end.
        let mut first: Vec<Vec<Edge>> = vec![vec![]; n + 1];
        let mut longer: Vec<(i32, u32, u64)> = vec![];
        let mut ways: Vec<Vec<Way>> = vec![vec![]; n + 1];
        for at in 0..n {
            if at > 0 && ways[at].is_empty() {
                continue;
            }
            let mut edges: Vec<Vec<Edge>> = vec![vec![]; n + 1];
            self.walk(
                &sounds,
                at,
                all,
                0,
                0,
                0,
                &mut |end, e, cost, cuts| {
                    if self.memory.hides() && self.memory.is_hidden(&String::from_utf16_lossy(self.dict.units(e))) {
                        return;
                    }
                    let cost = cost + WORD - self.dict.entries[e].weight as i32;
                    let list = &mut edges[end];
                    // For the middle of a sentence the best few are enough.
                    if at > 0 && list.len() >= 8 {
                        let worst = (0..list.len()).max_by_key(|i| list[*i].cost).unwrap_or(0);
                        if list[worst].cost <= cost {
                            return;
                        }
                        list.swap_remove(worst);
                    }
                    list.push(Edge { cost, word: Word::Listed(e as u32), cuts })
                },
                &mut |(a, b), cost, cuts| {
                    if at == 0 && cuts.count_ones() > 1 {
                        for e in a..b {
                            let x = &self.dict.entries[e];
                            let missing = x.len as i32 - cuts.count_ones() as i32;
                            longer.push((cost + WORD - x.weight as i32 + 8_000 * missing, e as u32, cuts))
                        }
                    }
                },
            );
            for (i, w) in self.memory.words().iter().enumerate() {
                self.own(&sounds, at, &w.sounds, 0, 0, &mut |end, cost, cuts| {
                    let cost = cost + WORD - w.weight(self.memory.today());
                    match edges[end].iter_mut().find(|e| matches!(e.word, Word::Listed(x) if self.dict.units(x as usize).iter().copied().eq(w.text.encode_utf16()))) {
                        Some(e) => e.cost = e.cost.min(cost),
                        None => edges[end].push(Edge { cost, word: Word::Own(i as u32), cuts }),
                    }
                })
            }
            // A letter that fits nothing stays a letter.
            edges[at + 1].push(Edge { cost: LETTER, word: Word::Plain(1), cuts: 1 << (at + 1) });
            for (end, list) in edges.iter_mut().enumerate() {
                list.sort_by_key(|e| e.cost);
                for e in list.iter().take(8) {
                    let mut options: Vec<Way> = vec![];
                    if at == 0 {
                        let extra = before.map_or(0, |b| self.follows(b, e, &letters, at));
                        options.push(Way { cost: e.cost - extra, from: 0, way: 0, edge: *e })
                    }
                    for (i, w) in ways[at].iter().enumerate() {
                        let extra = if self.memory.pairs() { self.follows(&self.text(w.edge.word, &letters, w.from), e, &letters, at) } else { 0 };
                        options.push(Way { cost: w.cost + e.cost - extra, from: at, way: i, edge: *e })
                    }
                    for o in options {
                        let place = ways[end].partition_point(|w| w.cost <= o.cost);
                        if place < WAYS {
                            ways[end].insert(place, o);
                            ways[end].truncate(WAYS)
                        }
                    }
                }
            }
            if at == 0 {
                first = edges
            }
        }
        let mut out: Vec<Candidate> = vec![];
        let mut seen = HashSet::new();
        // Whole sentences, joined from words.
        let sentences: Vec<(i32, Candidate)> = ways[n]
            .iter()
            .filter(|w| w.from > 0)
            .map(|w| {
                let (mut pieces, mut cuts, mut now, mut end) = (vec![], 0, *w, n);
                loop {
                    pieces.push((self.text(now.edge.word, &letters, now.from), self.spelling(now.edge.word)));
                    cuts |= now.edge.cuts;
                    if now.from == 0 {
                        break;
                    }
                    end = now.from;
                    now = ways[end][now.way]
                }
                let _ = end;
                pieces.reverse();
                (w.cost, Candidate { text: pieces.iter().map(|p| p.0.as_str()).collect(), used: n, words: pieces, cuts, note: String::new() })
            })
            .collect();
        let whole = &first[n];
        let best = whole.first().filter(|e| !matches!(e.word, Word::Plain(_))).map(|e| e.cost);
        let mut add = |c: Candidate| {
            if !self.memory.is_hidden(&c.text) && seen.insert(c.text.clone()) {
                out.push(c)
            }
        };
        let mut sentences = sentences.into_iter();
        let mut close = i32::MAX;
        if let Some((cost, s)) = sentences.next() {
            close = cost + 16_000;
            if best.is_none_or(|b| cost < b) {
                add(s)
            } else if let Some(e) = whole.first() {
                add(self.single(e, &letters, n));
                // The joined one is still offered, unless it is far fetched.
                if best.is_some_and(|b| cost < b + 20_000) {
                    add(s)
                }
            }
        }
        for e in whole.iter().filter(|e| !matches!(e.word, Word::Plain(_))) {
            add(self.single(e, &letters, n))
        }
        if best.is_none() {
            sentences.take_while(|s| s.0 < close).take(2).for_each(|(_, s)| add(s))
        }
        longer.sort_unstable_by_key(|l| l.0);
        for (_, e, cuts) in longer.into_iter().take(if best.is_some() { 3 } else { 5 }) {
            let text = self.dict.word(e);
            add(Candidate { words: vec![(text.clone(), self.dict.sounds(e).to_vec())], text, used: n, cuts, note: String::new() })
        }
        for end in (1..n).rev() {
            for e in first[end].iter().filter(|e| !matches!(e.word, Word::Plain(_))) {
                add(self.single(e, &letters, end))
            }
        }
        out.truncate(400);
        out
    }
    /// How much likelier a word is after this one.
    fn follows(&self, before: &str, e: &Edge, letters: &str, at: usize) -> i32 {
        if matches!(e.word, Word::Plain(_)) {
            return 0;
        }
        let word = self.text(e.word, letters, at);
        self.memory.follows(before, &word) + self.dict.source.bigram_boost(Some(before), &word) as i32
    }
}
#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::OnceLock;
    pub fn dict() -> &'static Dictionary {
        static D: OnceLock<Dictionary> = OnceLock::new();
        D.get_or_init(Dictionary::new)
    }
    fn read(s: &str) -> Vec<Candidate> {
        Reader { dict: dict(), memory: &Memory::default(), mix: &Mix::default() }.read(s, None)
    }
    fn top(s: &str) -> String {
        read(s)[0].text.clone()
    }
    fn place(s: &str, w: &str) -> usize {
        read(s).iter().position(|c| c.text == w).unwrap_or(999)
    }
    #[test]
    fn sentences() {
        for (letters, text) in [
            ("nihao", "你好"),
            ("zhongguo", "中国"),
            ("jintiantianqizhenhao", "今天天气真好"),
            ("woxiangquzhongguo", "我想去中国"),
            ("mingtianxiawusandiankaihui", "明天下午三点开会"),
            ("womenyiqiquchifanba", "我们一起去吃饭吧"),
            ("zhegewentihennanjiejue", "这个问题很难解决"),
            ("zhonghuarenmingongheguo", "中华人民共和国"),
        ] {
            assert_eq!(top(letters), text)
        }
    }
    #[test]
    fn first_letters_and_unfinished_syllables() {
        assert!(place("zg", "中国") < 9);
        assert!(place("nh", "你好") < 3);
        assert_eq!(top("zhonghrmghg"), "中华人民共和国");
        assert_eq!(top("zhongg"), "中国");
        assert!(place("shurf", "输入法") < 2);
        assert!(place("zhonghuarenm", "中华人民共和国") < 6);
        // Written out it never falls apart into first letters.
        assert!(read("xian").iter().all(|c| c.cuts.count_ones() < 3));
    }
    #[test]
    fn marks_and_repairs() {
        assert!(place("xi'an", "西安") < 2);
        assert!(read("xi'an").iter().all(|c| c.text != "先"));
        assert_eq!(top("fang'an"), "方案");
        assert_eq!(top("fan'gan"), "反感");
        assert_eq!(top("zhogn"), top("zhong"));
        assert!(place("lvxing", "旅行") < 1);
        assert!(place("lue", "略") < 3);
        assert!(place("wanr", "玩儿") < 9);
        let c = &read("zhongguo")[0];
        assert_eq!(spelled("zhongguo", c.cuts), "zhong'guo");
        assert_eq!(plain("xi'an"), ("xian".into(), 1 << 2));
    }
    #[test]
    fn part_of_the_letters() {
        let list = read("nihaoshijie");
        assert!(list[0].text.starts_with("你好"));
        let c = list.iter().find(|c| c.text == "你好").unwrap();
        assert_eq!(c.used, 5);
        assert!(list.iter().any(|c| c.text == "你" && c.used == 2));
        assert!(read("i").iter().all(|c| c.text == "i"));
        assert!(top("womenni").starts_with("我们"));
    }
    #[test]
    fn mixed_up_sounds() {
        let mix = Mix::new(&["z-zh".into(), "an-ang".into(), "in-ing".into(), "l-n".into()]);
        let r = Reader { dict: dict(), memory: &Memory::default(), mix: &mix };
        let has = |s: &str, w: &str| r.read(s, None).iter().take(5).any(|c| c.text == w);
        assert!(has("zongguo", "中国"));
        assert!(has("sanghai", "山海") || !has("sanghai", "上海"));
        assert!(has("lihao", "你好"));
        assert!(has("jingtian", "今天"));
        assert_eq!(r.read("zhongguo", None)[0].text, "中国");
        assert!(!read("zongguo").iter().any(|c| c.text == "中国"));
    }
    #[test]
    fn what_follows() {
        assert!(dict().endings("中国", 9).contains(&"共产党".to_string()));
    }
    #[test]
    #[ignore = "prints"]
    fn look() {
        let t = std::time::Instant::now();
        let d = Dictionary::new();
        println!("built in {:?}, {} words, {} syllables", t.elapsed(), d.entries.len(), d.names.len());
        for s in std::env::var("PINYIN").unwrap_or_else(|_| "zg nh xian shi women nihaoshijie zgrmjfj jintianwanshangwomenquchihuoguo wobuzhidaozenmeban qingwenxishoujianzainali haode zmy wmyqqcfb woaini gongs ta zhe hello wanr dianr xianzaijidianle tadeyisishibukeyi nizuijinguodezenmeyang woxihuanchipingguo zhegeshurufahenhaoyong z s w n womenyijingxuexilehenduozhongwen buhaoyisiwochidaole wozuotiankanleyibudianying qingbangwodakaichuanghu".into()).split(' ') {
            let t = std::time::Instant::now();
            let list = read(s);
            let took = t.elapsed();
            println!("{s} [{}] {took:?}: {}", spelled(s, list[0].cuts), list.iter().take(9).map(|c| c.text.as_str()).collect::<Vec<_>>().join(" "));
        }
    }
}
