//! What the tokens of Codex and Claude Code would cost at API prices, and how much is left of a plan.
use serde_json::Value;
use std::collections::HashMap;

/// Tokens and dollars of some time.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sum {
    pub tokens: u64,
    pub cost: f64,
    /// A model without a known price took part, so it was more than this.
    pub more: bool,
}
impl Sum {
    pub fn money(&self) -> String {
        let more = if self.more { "+" } else { "" };
        if self.cost < 1000. {
            return format!("${:.2}{more}", self.cost);
        }
        let n = self.cost.round() as u64;
        if n < 1_000_000 {
            format!("${},{:03}{more}", n / 1000, n % 1000)
        } else {
            format!("${:.2}M{more}", n as f64 / 1e6)
        }
    }
}

/// Tokens of one answer, by what they are charged for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Parts {
    pub fresh: u64,
    pub cached: u64,
    /// Kept for later use, for a short and for a long time.
    pub kept: [u64; 2],
    pub output: u64,
    pub searches: u64,
    /// Answered sooner, for twice the price.
    pub fast: bool,
}
impl Parts {
    pub fn claude(usage: &Value) -> Self {
        let part = |k: &str| usage[k].as_u64().unwrap_or(0);
        let kept = part("cache_creation_input_tokens");
        let long = usage["cache_creation"]["ephemeral_1h_input_tokens"].as_u64().unwrap_or(0).min(kept);
        Self {
            fresh: part("input_tokens"),
            cached: part("cache_read_input_tokens"),
            kept: [kept - long, long],
            output: part("output_tokens"),
            searches: usage["server_tool_use"]["web_search_requests"].as_u64().unwrap_or(0),
            fast: usage["speed"] == "fast",
        }
    }
    /// Here the input contains what was cached.
    pub fn codex(usage: &Value) -> Self {
        let part = |k: &str| usage[k].as_u64().unwrap_or(0);
        let (cached, kept) = (part("cached_input_tokens"), part("cache_write_input_tokens"));
        Self {
            fresh: part("input_tokens").saturating_sub(cached + kept),
            cached,
            kept: [kept, 0],
            output: part("output_tokens"),
            ..Self::default()
        }
    }
    pub fn read(&self) -> u64 {
        self.fresh + self.cached + self.kept[0] + self.kept[1]
    }
    pub fn tokens(&self) -> u64 {
        self.read() + self.output
    }
    /// In dollars, or `None` for a model that is not in the list.
    pub fn cost(&self, model: &str) -> Option<f64> {
        let model = model.split('[').next().unwrap_or_default();
        // A date may follow the name. Other endings are other models.
        let is = |name: &str| model.strip_prefix(name).is_some_and(|rest| rest.is_empty() || rest.starts_with("-20"));
        let (input, cached, kept, output, web);
        if let Some(name) = model.strip_prefix("claude-") {
            let is = |n: &str| name.strip_prefix(n).is_some_and(|rest| rest.is_empty() || rest.starts_with("-20"));
            let p = CLAUDE.iter().find(|p| p.0.iter().any(|n| is(n)))?;
            let mut times = if self.fast { 2. } else { 1. };
            if is("haiku-5-5") && self.read() > 100_000 {
                times *= 5.;
            }
            let base = p.1 * times;
            (input, cached, kept, output, web) = (base, base * p.2, [base * 1.25, base * 2.], p.3 * times, 0.01);
        } else {
            let p = OPENAI.iter().find(|p| p.0.iter().any(|n| is(n)))?;
            let long = p.4 && self.read() > 272_000;
            let (i, o) = if long { (2., 1.5) } else { (1., 1.) };
            (input, cached, kept, output, web) = (p.1 * i, p.2 * i, [p.1 * i * 1.25, p.1 * i * 2.5], p.3 * o, 0.);
        }
        let sum = self.fresh as f64 * input
            + self.cached as f64 * cached
            + self.kept[0] as f64 * kept[0]
            + self.kept[1] as f64 * kept[1]
            + self.output as f64 * output;
        Some(sum / 1e6 + self.searches as f64 * web)
    }
}
/// Dollars for a million tokens: input, the share of it for cached input, output.
/// From platform.claude.com/docs/en/about-claude/pricing on 29 December 2026.
type Claude = (&'static [&'static str], f64, f64, f64);
const CLAUDE: &[Claude] = &[
    (&["opus-5-6", "opus-5-5"], 4., 0.05, 20.),
    (&["sonnet-5-6", "sonnet-5-5"], 2., 0.05, 10.),
    (&["haiku-5-5"], 0.1, 0.1, 0.5),
    (&["fable-5-2", "mythos-5-2"], 8., 0.025, 40.),
    (&["fable-5-1", "mythos-5-1"], 10., 0.025, 50.),
    (&["fable-5", "mythos-5"], 10., 0.1, 50.),
    (&["opus-5", "opus-4-8", "opus-4-7", "opus-4-6", "opus-4-5"], 5., 0.1, 25.),
    (&["opus-4-1", "opus-4"], 15., 0.1, 75.),
    (&["sonnet-5"], 2., 0.1, 10.),
    (&["sonnet-4-6", "sonnet-4-5", "sonnet-4"], 3., 0.1, 15.),
    (&["haiku-4-5"], 1., 0.1, 5.),
];
/// Dollars for a million tokens: input, cached input, output, and whether more than 272,000 of input cost extra.
/// From developers.openai.com/api/docs/pricing on 29 December 2026.
type OpenAi = (&'static [&'static str], f64, f64, f64, bool);
const OPENAI: &[OpenAi] = &[
    (&["gpt-6.3-astra", "gpt-6.2-astra"], 8., 0.4, 40., true),
    (&["gpt-6.2-sol", "gpt-6.1-sol"], 2., 0.1, 10., true),
    (&["gpt-6.1-terra"], 1., 0.05, 5., true),
    (&["gpt-6-astra"], 10., 1., 50., true),
    (&["gpt-6-sol"], 2., 0.2, 10., true),
    (&["gpt-6-luna"], 0.1, 0.01, 0.5, true),
    (&["gpt-5.6-sol", "gpt-5.5"], 5., 0.5, 30., true),
    (&["gpt-5.6-terra"], 2., 0.2, 12., true),
    (&["gpt-5.6-luna"], 0.2, 0.02, 1.2, true),
    (&["gpt-5.4"], 2.5, 0.25, 15., true),
    (&["gpt-5.4-mini"], 0.75, 0.075, 4.5, false),
    (&["gpt-5.4-nano"], 0.2, 0.02, 1.25, false),
    (&["gpt-5.3-codex", "gpt-5.2"], 1.75, 0.175, 14., false),
    (&["gpt-5.1"], 1.25, 0.125, 10., false),
];

#[derive(Clone, Copy)]
struct Answer {
    at: u64,
    tokens: u64,
    cost: Option<f64>,
}
/// Every answer once, whichever log it stands in: a continued task repeats what came before.
#[derive(Default)]
pub struct Ledger {
    answers: HashMap<u64, Answer>,
    pub changed: bool,
}
impl Ledger {
    pub fn add(&mut self, id: &str, at: u64, model: &str, parts: Parts) {
        use std::hash::{DefaultHasher, Hash, Hasher};
        if id.is_empty() || at == 0 || parts.tokens() == 0 {
            return;
        }
        let mut key = DefaultHasher::new();
        id.hash(&mut key);
        let one = Answer { at, tokens: parts.tokens(), cost: parts.cost(model) };
        // Its later lines can hold more than the first.
        let old = self.answers.entry(key.finish()).or_insert(Answer { at, tokens: 0, cost: None });
        if one.tokens > old.tokens {
            *old = Answer { at: old.at.min(at), ..one };
            self.changed = true
        }
    }
    pub fn since(&self, start: u64) -> Sum {
        let mut sum = Sum::default();
        for a in self.answers.values().filter(|a| a.at >= start) {
            sum.tokens += a.tokens;
            sum.cost += a.cost.unwrap_or(0.);
            sum.more |= a.cost.is_none()
        }
        sum
    }
    pub fn forget(&mut self, before: u64) {
        self.answers.retain(|_, a| a.at >= before)
    }
    /// When something was used, and for how much, in order.
    pub fn uses(&self) -> Vec<(u64, f64)> {
        let mut list: Vec<_> = self.answers.values().map(|a| (a.at, a.cost.unwrap_or(0.))).collect();
        list.sort_by_key(|a| a.0);
        list
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Limit {
    /// Percent. `None`: nobody has said, and there is nothing to work it out from.
    pub used: Option<f64>,
    pub minutes: u64,
    /// When it starts over; 0 when that is not known, or when it has not begun.
    pub reset: u64,
    /// The time is worked out, not read.
    pub about: bool,
    /// So is the share.
    pub guess: bool,
    /// When it was read.
    pub seen: u64,
}
/// Claude said that a limit was reached: when, how long it is, and when it starts over.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Notice {
    pub at: u64,
    pub minutes: u64,
    pub reset: u64,
}
/// A reading of the Claude app: when, and the percentages of five hours and of the week.
pub type Sample = (u64, [Option<f64>; 2]);
const HOURS: u64 = 5 * 3600;
const WEEK: u64 = 7 * 86400;

/// The five hours that `now` is in, if they have begun: start, end, and whether the end is only worked out.
/// They begin with the first use after the ones before, at a full ten minutes.
fn window(uses: &[(u64, f64)], notices: &[Notice], now: u64) -> Option<(u64, u64, bool)> {
    let known = notices.iter().filter(|n| n.minutes == 300).max_by_key(|n| n.at);
    let mut from = 0;
    if let Some(n) = known {
        if n.reset > now {
            return Some((n.reset - HOURS, n.reset, false));
        }
        from = n.reset
    }
    loop {
        let first = uses[uses.partition_point(|u| u.0 < from)..].first()?.0;
        let start = (first - first % 600).max(from);
        if start + HOURS > now {
            return Some((start, start + HOURS, true));
        }
        from = start + HOURS
    }
}
fn spent(uses: &[(u64, f64)], from: u64, to: u64) -> f64 {
    uses.iter().filter(|u| u.0 >= from && u.0 <= to).map(|u| u.1).sum()
}
/// Both limits of a Claude plan. The app writes readings down only now and then. In between they are worked out from
/// what has been used since, measured by what the same share came to before.
pub fn plan(uses: &[(u64, f64)], notices: &[Notice], samples: &[Sample], now: u64) -> [Option<Limit>; 2] {
    if uses.is_empty() && samples.is_empty() {
        return [None, None];
    }
    [Some(short(uses, notices, samples, now)), Some(week(uses, notices, samples, now))]
}
fn short(uses: &[(u64, f64)], notices: &[Notice], samples: &[Sample], now: u64) -> Limit {
    let last = samples.iter().filter_map(|s| Some((s.0, s.1[0]?))).max_by_key(|s| s.0);
    let limit = Limit { minutes: 300, ..Limit::default() };
    let Some((start, end, about)) = window(uses, notices, now) else {
        // Used elsewhere, and still running?
        if let Some((seen, used)) = last.filter(|s| s.1 > 0. && now < s.0 + HOURS) {
            return Limit { used: Some(used), seen, ..limit };
        }
        return Limit { used: Some(0.), seen: now, ..limit };
    };
    let limit = Limit { reset: end, about, ..limit };
    if let Some(n) = notices.iter().find(|n| n.minutes == 300 && n.reset == end) {
        return Limit { used: Some(100.), seen: n.at, ..limit };
    }
    let last = last.filter(|s| s.0 >= start);
    let (seen, base) = last.unwrap_or((start, 0.));
    let more = spent(uses, seen + 1, now);
    if let (Some((seen, used)), true) = (last, more == 0.) {
        return Limit { used: Some(used), seen, ..limit };
    }
    // What one percent came to in the last few of these five hours that ran out.
    let mut full: Vec<(u64, f64)> = vec![];
    for n in notices.iter().filter(|n| n.minutes == 300) {
        let from = n.reset.saturating_sub(HOURS);
        if !full.iter().any(|f| f.0 == from) {
            let first = notices.iter().filter(|o| o.reset == n.reset && o.minutes == 300).map(|o| o.at).min().unwrap_or(n.at);
            full.push((from, spent(uses, from, first) / 100.))
        }
    }
    full.retain(|f| f.1 > 0.);
    full.sort_by_key(|f| std::cmp::Reverse(f.0));
    full.truncate(4);
    if full.is_empty() {
        return Limit { used: last.map(|s| s.1), seen, ..limit };
    }
    let one = full.iter().map(|f| f.1).sum::<f64>() / full.len() as f64;
    Limit { used: Some((base + more / one).min(99.)), guess: true, seen: now, ..limit }
}
fn week(uses: &[(u64, f64)], notices: &[Notice], samples: &[Sample], now: u64) -> Limit {
    let limit = Limit { minutes: 10080, ..Limit::default() };
    if let Some(n) = notices.iter().filter(|n| n.minutes == 10080 && n.reset > now).max_by_key(|n| n.at) {
        return Limit { used: Some(100.), reset: n.reset, seen: n.at, ..limit };
    }
    let mut list: Vec<_> = samples.iter().filter_map(|s| Some((s.0, s.1[1]?))).collect();
    list.sort_by_key(|s| s.0);
    let Some(&(seen, used)) = list.last() else { return limit };
    // It began between the last reading without use and the first with some, or where the share fell.
    let fresh = (0..list.len()).rev().find(|&i| list[i].1 == 0. || i > 0 && list[i].1 < list[i - 1].1);
    let start = fresh.map(|i| {
        let earlier = if list[i].1 == 0. { list[i].0 } else { list[i - 1].0 };
        let first = uses[uses.partition_point(|u| u.0 < earlier)..].first().map_or(list[i].0, |u| u.0);
        // Use elsewhere shows in the readings only.
        list.get(i + 1).map_or(first, |next| first.min(next.0))
    });
    let limit = match start {
        Some(s) if s + WEEK > now => Limit { reset: s + WEEK, about: true, ..limit },
        // Over. When the next one began is known only from use here.
        Some(s) => {
            let from = s + WEEK;
            let next = uses[uses.partition_point(|u| u.0 < from)..].first();
            return match next {
                None => Limit { used: Some(0.), seen: now, ..limit },
                Some(u) => Limit { reset: u.0 + WEEK, about: true, seen, ..limit },
            };
        }
        None => limit,
    };
    let more = spent(uses, seen + 1, now);
    if more == 0. {
        return Limit { used: Some(used), seen, ..limit };
    }
    let before = start.map_or(0., |s| spent(uses, s, seen));
    // One or two percent say little about what a percent is worth.
    if used < 3. || before <= 0. {
        return Limit { used: Some(used), seen, ..limit };
    }
    Limit { used: Some((used + more * used / before).min(99.)), guess: true, seen: now, ..limit }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn near(a: Option<f64>, b: f64) {
        assert!(a.is_some_and(|a| (a - b).abs() < 1e-6), "{a:?} is not {b}")
    }
    #[test]
    fn prices() {
        // Claude Code itself came to this for the same numbers.
        let v = serde_json::json!({"input_tokens":3570,"output_tokens":33129,"cache_read_input_tokens":3206424,"cache_creation_input_tokens":239205,"cache_creation":{"ephemeral_1h_input_tokens":239205}});
        near(Parts::claude(&v).cost("claude-opus-5-6"), 3.2317848);
        near(Parts::claude(&v).cost("claude-opus-5-6[1m]"), 3.2317848);
        let one = Parts { fresh: 1_000_000, ..Parts::default() };
        near(one.cost("claude-opus-4-20250514"), 15.);
        near(one.cost("claude-opus-4-8"), 5.);
        near(one.cost("claude-haiku-5-5"), 0.5);
        near(Parts { fresh: 100_000, ..one }.cost("claude-haiku-5-5"), 0.01);
        near(Parts { fast: true, searches: 3, ..one }.cost("claude-opus-5-6"), 8.03);
        let v = serde_json::json!({"input_tokens":200_000,"cached_input_tokens":150_000,"cache_write_input_tokens":10_000,"output_tokens":1000,"total_tokens":201_000});
        let p = Parts::codex(&v);
        assert_eq!((p.fresh, p.tokens()), (40_000, 201_000));
        near(p.cost("gpt-6.3-astra"), 0.32 + 0.06 + 0.1 + 0.04);
        // Above 272,000 all of it costs more.
        near(Parts { cached: 300_000, output: 1000, ..Parts::default() }.cost("gpt-6.3-astra"), 0.24 + 0.06);
        assert_eq!(p.cost("gpt-6.3-astra-unheard-of"), None);
        assert_eq!(p.cost(""), None);
    }
    #[test]
    fn money() {
        let sum = |cost, more| Sum { tokens: 1, cost, more }.money();
        assert_eq!((sum(0.5, false), sum(999.994, false), sum(1234.6, true)), ("$0.50".into(), "$999.99".into(), "$1,235+".into()));
    }
    #[test]
    fn an_answer_counts_once() {
        let mut l = Ledger::default();
        let p = |output| Parts { fresh: 100, output, ..Parts::default() };
        l.add("a", 1000, "claude-opus-5-6", p(1));
        l.add("a", 1005, "claude-opus-5-6", p(50));
        l.add("a", 9000, "claude-opus-5-6", p(50));
        l.add("b", 2000, "new-model", p(10));
        l.add("", 2000, "claude-opus-5-6", p(10));
        let all = l.since(0);
        assert_eq!((all.tokens, all.more), (260, true));
        assert_eq!(l.since(1500).tokens, 110);
        assert_eq!(l.uses().iter().map(|u| u.0).collect::<Vec<_>>(), [1000, 2000]);
        l.forget(1500);
        assert_eq!(l.since(0).tokens, 110);
    }
    /// An afternoon at 14:00, in hours.
    const T: u64 = 1_800_000_000 - 1_800_000_000 % 86400;
    fn h(hours: f64) -> u64 {
        T + (hours * 3600.) as u64
    }
    #[test]
    fn five_hours_begin_with_use() {
        // Ran out at 11:18 and starts over at 14:10; used again from 14:11.
        let uses = [(h(9.33), 10.), (h(11.), 50.), (h(14.2), 15.)];
        let notice = Notice { at: h(11.3), minutes: 300, reset: h(14.) + 600 };
        let until = plan(&uses[..2], &[notice], &[], h(12.))[0].clone().unwrap();
        assert_eq!((until.used, until.reset, until.about, until.guess), (Some(100.), h(14.) + 600, false, false));
        let after = plan(&uses, &[notice], &[], h(15.))[0].clone().unwrap();
        assert_eq!((after.used, after.reset, after.about, after.guess), (Some(25.), h(19.) + 600, true, true));
        // Not used again yet: all of it is there.
        let idle = plan(&uses[..2], &[notice], &[], h(15.))[0].clone().unwrap();
        assert_eq!((idle.used, idle.reset, idle.guess), (Some(0.), 0, false));
        // Without anything to measure by, nothing is claimed.
        let first = plan(&uses[2..], &[], &[], h(15.))[0].clone().unwrap();
        assert_eq!((first.used, first.reset), (None, h(19.) + 600));
        // A reading of the app counts, together with what came later.
        let read = |now| plan(&uses, &[notice], &[(h(14.5), [Some(30.), None])], now)[0].clone().unwrap();
        assert_eq!((read(h(15.)).used, read(h(15.)).guess, read(h(15.)).seen), (Some(30.), false, h(14.5)));
    }
    #[test]
    fn weeks() {
        let uses = [(h(1.), 10.), (h(3.), 10.), (h(30.), 20.)];
        let samples = [(h(0.), [None, Some(0.)]), (h(4.), [None, Some(10.)])];
        let one = |n: usize, now| plan(&uses[..n], &[], &samples, now)[1].clone().unwrap();
        let read = one(2, h(5.));
        assert_eq!((read.used, read.seen, read.reset, read.about, read.guess), (Some(10.), h(4.), h(1.) + WEEK, true, false));
        // As much again was used since.
        let later = one(3, h(31.));
        assert_eq!((later.used, later.guess, later.reset), (Some(20.), true, h(1.) + WEEK));
        let over = one(3, h(1.) + WEEK + 60);
        assert_eq!((over.used, over.reset), (Some(0.), 0));
        let notice = Notice { at: h(30.), minutes: 10080, reset: h(100.) };
        let full = plan(&uses, &[notice], &samples, h(31.))[1].clone().unwrap();
        assert_eq!((full.used, full.reset, full.about), (Some(100.), h(100.), false));
        assert_eq!(plan(&[], &[], &[], h(1.)), [None, None]);
    }
}
