//! How busy the graphics card is. Read only while something shows it.
use std::collections::HashMap;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::LUID;
use windows::Win32::System::Performance::*;

/// Readings a passing failure is covered for: two seconds at five a second.
const KEPT: u32 = 10;
/// How long missing counters are left alone, and how often the graphics cards are looked for: one may come or go, and
/// has another number when it comes back.
pub(crate) const RETRY: Duration = Duration::from_secs(30);
/// How often an engine at rest is asked whether it has woken up.
const TURN: Duration = Duration::from_secs(2);
/// How often a list that grew between two calls is asked for again.
const TRIES: u32 = 4;
/// `PDH_FMT_NOCAP100`, which the bindings leave out.
const NOCAP100: u32 = 0x8000;

pub(crate) struct Query {
    pub query: PDH_HQUERY,
    pub counter: PDH_HCOUNTER,
}

impl Drop for Query {
    fn drop(&mut self) {
        // Closes the counter with it.
        let _ = unsafe { PdhCloseQuery(self.query) };
    }
}

/// A new query, read once: a rate is the change since the reading before.
pub(crate) fn open(path: PCWSTR) -> Option<Query> {
    let mut query = PDH_HQUERY::default();
    if unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) } != 0 {
        return None;
    }
    // From here on dropping it closes it.
    let mut q = Query { query, counter: PDH_HCOUNTER::default() };
    if unsafe { PdhAddEnglishCounterW(q.query, path, 0, &mut q.counter) } != 0 {
        return None;
    }
    let _ = unsafe { PdhCollectQueryData(q.query) };
    Some(q)
}

/// `D3DKMT_QUERYSTATISTICS`: what Windows' graphics kernel counts, which Task Manager shows as well.
#[repr(C)]
struct Statistics {
    kind: i32,
    card: LUID,
    process: *mut std::ffi::c_void,
    result: [u64; 97],
    /// Which engine, for that kind.
    which: [u32; 2],
}
const _: () = assert!(size_of::<Statistics>() == 0x328);
const CARD: i32 = 0;
const ENGINE: i32 = 5;
#[link(name = "gdi32")]
extern "system" {
    fn D3DKMTQueryStatistics(p: *mut Statistics) -> i32;
}
fn ask(card: LUID, kind: i32, which: u32) -> Option<[u64; 97]> {
    let mut s = Statistics { kind, card, process: std::ptr::null_mut(), result: [0; 97], which: [which, 0] };
    (unsafe { D3DKMTQueryStatistics(&mut s) } == 0).then_some(s.result)
}

/// One engine of a graphics card: it draws, copies, plays films and so on.
struct Engine {
    card: LUID,
    index: u32,
    /// The one that draws, on the card that counts.
    first: bool,
    /// How long it has been at work in all, in tenths of a microsecond, and when it said so.
    ran: u64,
    at: Instant,
    load: f32,
}
impl Engine {
    fn new(card: LUID, index: u32, first: bool) -> Option<Self> {
        Some(Self { card, index, first, ran: ask(card, ENGINE, index)?[0], at: Instant::now(), load: 0.0 })
    }
    fn rests(&self) -> bool {
        !self.first && self.load <= 0.001
    }
    /// The share of the time since it was last asked that it was at work.
    fn look(&mut self) -> Option<()> {
        let (ran, now) = (ask(self.card, ENGINE, self.index)?[0], Instant::now());
        let passed = now.duration_since(self.at).as_secs_f64() * 1e7;
        self.load = (ran.saturating_sub(self.ran) as f64 / passed.max(1.0)).min(1.0) as f32;
        (self.ran, self.at) = (ran, now);
        Some(())
    }
}
/// The load straight from where Windows' own counters take it. They name every program on every engine each time.
#[derive(Default)]
struct Engines {
    all: Vec<Engine>,
    cards: Vec<LUID>,
    looked: Option<Instant>,
    asked: Option<Instant>,
}
impl Engines {
    /// 0-1, the busiest one. `None` at first, and without a card that tells.
    fn sample(&mut self) -> Option<f32> {
        let now = Instant::now();
        if self.looked.is_none_or(|at| now.duration_since(at) >= RETRY) {
            self.looked = Some(now);
            let cards = cards();
            let there: Vec<LUID> = cards.iter().map(|c| c.0).collect();
            if self.all.is_empty() || self.cards != there {
                let main = cards.iter().max_by_key(|c| c.1).map(|c| c.0);
                self.all.clear();
                let mut told = true;
                for card in &there {
                    // The second number is how many engines a card has.
                    let n = ask(*card, CARD, 0).map(|r| ((r[0] >> 32) as u32).min(200));
                    let found = (0..n.unwrap_or(0)).filter_map(|i| Engine::new(*card, i, i == 0 && Some(*card) == main));
                    let before = self.all.len();
                    self.all.extend(found);
                    told &= n.is_some_and(|n| self.all.len() - before == n as usize);
                }
                // What does not answer yet is asked again at the next look.
                self.cards = if told { there } else { vec![] };
                // Next time all of them are asked, for nobody knows yet which are at work.
                self.asked = None;
                return None;
            }
        }
        // The driver looks up more than is wanted here whenever it is asked. So only the first one and those at work
        // are asked every time, and the others in turn.
        let (mut rest, mut due): (Vec<_>, Vec<_>) = self.all.iter_mut().partition(|e| e.rests());
        let some = turns(rest.len(), self.asked.replace(now).map_or(TURN, |at| now.duration_since(at)));
        rest.sort_by_key(|e| e.at);
        due.extend(rest.into_iter().take(some));
        if due.into_iter().any(|e| e.look().is_none()) {
            // A card was taken away, or its driver started anew. The counters have to do until it may be back.
            (self.all, self.looked) = (vec![], Some(now));
            return None;
        }
        self.all.iter().map(|e| e.load).reduce(f32::max)
    }
}
/// How many of the engines at rest are asked this long after the last time, for each to have its turn.
fn turns(rest: usize, passed: Duration) -> usize {
    ((rest as f32 * passed.as_secs_f32() / TURN.as_secs_f32()).ceil() as usize).min(rest)
}
#[derive(Default)]
pub struct Sampler {
    engines: Engines,
    query: Option<Query>,
    /// When the counters were last found missing.
    failed: Option<Instant>,
    /// What Windows writes the items and their names into; `u64` to align them.
    buf: Vec<u64>,
    name: String,
    /// Percent per engine, all processes together.
    sums: HashMap<String, f64>,
    last: Option<f32>,
    misses: u32,
    /// Percent per process, added up over the readings since they were last taken, and how many those were.
    each: HashMap<u32, f64>,
    now: HashMap<u32, f64>,
    readings: u32,
}

impl Sampler {
    /// 0-1, the busiest engine as in Task Manager. `None` until there are two readings.
    /// With `programs`, what each of them takes is counted for `take_loads`, which costs far more.
    pub fn sample(&mut self, programs: bool) -> Option<f32> {
        let mut reading = self.engines.sample();
        let blind = self.engines.all.is_empty();
        if programs || blind {
            // Next to the list of programs it must not say less than that.
            let counted = self.count();
            reading = reading.into_iter().chain(counted).reduce(f32::max)
        } else if self.query.is_some() {
            self.query = None;
            self.each.clear();
            self.readings = 0;
        }
        self.settle(reading)
    }
    fn count(&mut self) -> Option<f32> {
        let Some((query, counter)) = self.query.as_ref().map(|q| (q.query, q.counter)) else {
            if self.failed.is_none_or(|at| at.elapsed() >= RETRY) {
                self.query = open(w!(r"\GPU Engine(*)\Utilization Percentage"));
                self.failed = self.query.is_none().then(Instant::now);
            }
            return None;
        };
        self.read(query, counter)
    }

    /// Whether there is anything to take: the first reading only starts to count.
    pub fn counted(&self) -> bool {
        self.readings > 0
    }

    /// 0-1 per process, on average since this was last asked.
    pub fn take_loads(&mut self) -> HashMap<u32, f32> {
        let n = std::mem::take(&mut self.readings).max(1) as f64;
        self.each.drain().map(|(pid, v)| (pid, (v / n / 100.0).clamp(0.0, 1.0) as f32)).collect()
    }

    /// The last known value stands in for a few failed readings.
    fn settle(&mut self, reading: Option<f32>) -> Option<f32> {
        if reading.is_some() {
            (self.last, self.misses) = (reading, 0);
        } else {
            self.misses = self.misses.saturating_add(1);
            if self.misses > KEPT {
                self.last = None;
            }
        }
        self.last
    }

    fn read(&mut self, query: PDH_HQUERY, counter: PDH_HCOUNTER) -> Option<f32> {
        self.sums.values_mut().for_each(|sum| *sum = 0.0);
        self.now.clear();
        let (sums, now) = (&mut self.sums, &mut self.now);
        let (valid, empty) = each(query, counter, PDH_FMT(PDH_FMT_DOUBLE.0 | NOCAP100), &mut self.buf, &mut self.name, |name, v| {
            let v = unsafe { v.Anonymous.doubleValue };
            add(sums, name, v);
            one(now, name, v);
        })?;
        for (pid, v) in &self.now {
            *self.each.entry(*pid).or_default() += v;
        }
        self.readings += 1;
        (valid > 0 || empty).then(|| busiest(&self.sums))
    }
}

/// Collects a counter and shows every valid item with its name. How many there were, and whether the list was empty.
pub(crate) fn each(query: PDH_HQUERY, counter: PDH_HCOUNTER, format: PDH_FMT, buf: &mut Vec<u64>, name: &mut String, mut f: impl FnMut(&str, &PDH_FMT_COUNTERVALUE)) -> Option<(usize, bool)> {
    if unsafe { PdhCollectQueryData(query) } != 0 {
        return None;
    }
    for _ in 0..TRIES {
        let mut bytes = size_of_val(buf.as_slice()) as u32;
        let mut count = 0u32;
        let items = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        // With a size of nothing there must be no buffer.
        let out = (bytes > 0).then_some(items);
        let status = unsafe { PdhGetFormattedCounterArrayW(counter, format, &mut bytes, &mut count, out) };
        if status == PDH_MORE_DATA {
            // Always grow: the size asked for is only sure when none was offered.
            let words = (bytes as usize).div_ceil(8).max(buf.len());
            buf.resize(words + words / 4 + 512, 0);
            continue;
        }
        if status != 0 || out.is_none() {
            return None;
        }
        let room = size_of_val(buf.as_slice()) / size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        // Windows filled this many, and their names point further into the same buffer.
        let items = unsafe { std::slice::from_raw_parts(items, (count as usize).min(room)) };
        let mut valid = 0;
        for item in items {
            let status = item.FmtValue.CStatus;
            if (status != PDH_CSTATUS_VALID_DATA && status != PDH_CSTATUS_NEW_DATA) || item.szName.is_null() {
                continue;
            }
            let wide = unsafe { item.szName.as_wide() };
            name.clear();
            name.extend(char::decode_utf16(wide.iter().copied()).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)));
            f(name, &item.FmtValue);
            valid += 1;
        }
        return Some((valid, items.is_empty()));
    }
    None
}

/// Memory of the graphics card with the most of its own.
#[derive(Default)]
pub struct Memory {
    /// Which one, and its size in bytes.
    card: Option<(LUID, u64)>,
    looked: Option<Instant>,
    /// What each program takes, opened when first asked for.
    each: Option<Query>,
    each_failed: Option<Instant>,
    buf: Vec<u64>,
    name: String,
}

impl Memory {
    /// Bytes on that card per process. Empty without counters.
    pub fn takers(&mut self) -> HashMap<u32, u64> {
        let mut all = HashMap::new();
        if self.each.is_none() && self.each_failed.is_none_or(|at| at.elapsed() >= RETRY) {
            self.each = open(w!(r"\GPU Process Memory(*)\Dedicated Usage"));
            self.each_failed = self.each.is_none().then(Instant::now);
        }
        if let (Some(q), Some((card, _))) = (&self.each, &self.card) {
            let card = format!("luid_0x{:08x}_0x{:08x}", card.HighPart, card.LowPart);
            each(q.query, q.counter, PDH_FMT_LARGE, &mut self.buf, &mut self.name, |name, v| {
                taker(&mut all, name, &card, unsafe { v.Anonymous.largeValue });
            });
        }
        all
    }
    /// Bytes in use by all programs, and in total. `None` without memory of its own.
    pub fn sample(&mut self) -> Option<(u64, u64)> {
        if self.looked.is_none_or(|at| at.elapsed() >= RETRY) {
            self.looked = Some(Instant::now());
            self.card = largest();
        }
        let (card, total) = self.card?;
        let used = taken(card);
        if used.is_none() {
            // It was taken away, or its driver started anew. Another one does not stand in for it at once.
            (self.card, self.looked) = (None, Some(Instant::now()));
        }
        Some((used?.min(total), total))
    }
}

/// Bytes nobody uses on the graphics card with the most memory of its own.
pub fn free() -> Option<u64> {
    let (card, size) = largest()?;
    Some(size.saturating_sub(taken(card)?))
}
/// Bytes taken of a card's own memory. The kernel says it at once, while the counters that show the same take a fifth
/// of a second to open and have to be waited for every time.
fn taken(card: LUID) -> Option<u64> {
    use windows::Wdk::Graphics::Direct3D::*;
    let ask = |kind, part| {
        let mut q = D3DKMT_QUERYSTATISTICS { Type: kind, AdapterLuid: card, ..Default::default() };
        q.Anonymous.QuerySegment.SegmentId = part;
        unsafe { D3DKMTQueryStatistics(&raw mut q) }.is_ok().then_some(q.QueryResult)
    };
    let parts = unsafe { ask(D3DKMT_QUERYSTATISTICS_ADAPTER, 0)?.AdapterInformation.NbSegments };
    let mut used = 0;
    for part in 0..parts {
        let s = unsafe { ask(D3DKMT_QUERYSTATISTICS_SEGMENT, part)?.SegmentInformation };
        // The others are windows onto the memory of the computer.
        if s.Aperture == 0 {
            used += s.BytesResident;
        }
    }
    Some(used)
}

pub(crate) fn main_card() -> Option<LUID> {
    largest().map(|c| c.0)
}
static MODEL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
/// What the main graphics card is called, once something has looked for it.
pub fn model() -> Option<&'static str> {
    MODEL.get().map(String::as_str).filter(|s| !s.is_empty())
}
/// Look for it now. Takes a moment.
pub fn find() {
    largest();
}
/// The one with the most memory of its own.
fn largest() -> Option<(LUID, u64)> {
    let mut best: Option<(LUID, u64, String)> = None;
    for (luid, size, name) in cards().into_iter().filter(|c| c.1 > 0) {
        if best.as_ref().is_none_or(|b| size > b.1) {
            best = Some((luid, size, name))
        }
    }
    let (luid, size, name) = best?;
    let _ = MODEL.set(crate::stats::plain_name(&name));
    Some((luid, size))
}
/// All graphics cards, their own memory in bytes and what they are called.
fn cards() -> Vec<(LUID, u64, String)> {
    use windows::Win32::Graphics::Dxgi::*;
    let mut out = vec![];
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return out };
        for i in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(i) else { break };
            let Ok(d) = adapter.GetDesc1() else { continue };
            if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0 {
                let len = d.Description.iter().position(|c| *c == 0).unwrap_or(d.Description.len());
                out.push((d.AdapterLuid, d.DedicatedVideoMemory as u64, String::from_utf16_lossy(&d.Description[..len])))
            }
        }
    }
    out
}
/// The adapter and engine of `pid_1_luid_0x0_0xC5F8_phys_0_eng_3_engtype_3D`, without the process.
fn engine(instance: &str) -> Option<&str> {
    let rest = &instance[instance.find("luid_")?..];
    Some(rest.find("_engtype_").map_or(rest, |end| &rest[..end]))
}

fn add(sums: &mut HashMap<String, f64>, instance: &str, value: f64) {
    if !value.is_finite() || value < 0.0 {
        return;
    }
    let Some(key) = engine(instance) else { return };
    match sums.get_mut(key) {
        Some(sum) => *sum += value,
        None => {
            sums.insert(key.to_owned(), value);
        }
    }
}

/// A process is as busy as its busiest engine, like in Task Manager.
fn one(all: &mut HashMap<u32, f64>, instance: &str, value: f64) {
    let pid = instance.strip_prefix("pid_").and_then(|s| s.split('_').next()?.parse().ok());
    if let (Some(pid), true) = (pid, value.is_finite() && value >= 0.0) {
        let v = all.entry(pid).or_default();
        *v = v.max(value);
    }
}

/// `pid_1234_luid_0x00000000_0x0000C5F8_phys_0`: what one process has on one card.
fn taker(all: &mut HashMap<u32, u64>, instance: &str, luid: &str, bytes: i64) {
    let Some((pid, card)) = instance.strip_prefix("pid_").and_then(|s| s.split_once('_')) else { return };
    if let (Ok(pid), true, true) = (pid.parse(), bytes > 0, card.to_ascii_lowercase().starts_with(luid)) {
        *all.entry(pid).or_default() += bytes as u64;
    }
}

/// 0-1, from percentages.
fn busiest(sums: &HashMap<String, f64>) -> f32 {
    (sums.values().copied().fold(0.0, f64::max) / 100.0).clamp(0.0, 1.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(items: &[(&str, f64)]) -> f32 {
        let mut sums = HashMap::new();
        for (name, value) in items {
            add(&mut sums, name, *value);
        }
        busiest(&sums)
    }

    /// The two ways to the same number, side by side.
    #[test]
    #[ignore = "Watches the graphics cards of this computer for ten seconds"]
    fn both_ways_agree() {
        let (mut kernel, mut counters) = (Engines::default(), Sampler::default());
        kernel.sample();
        counters.count();
        println!("\n{} engines", kernel.all.len());
        assert_eq!(kernel.cards.len(), cards().len(), "every card has told");
        let mut apart = 0f32;
        for turn in 0..12 {
            std::thread::sleep(Duration::from_millis(800));
            let rested: Vec<bool> = kernel.all.iter().map(Engine::rests).collect();
            let (a, b) = (kernel.sample(), counters.count());
            // Its first load is one of all the time since it had its turn.
            let woke = kernel.all.iter().zip(&rested).any(|(e, r)| *r && !e.rests());
            let asked = kernel.all.iter().filter(|e| e.at.elapsed().as_millis() < 100).count();
            assert!(kernel.all.iter().all(|e| e.at.elapsed().as_millis() < 3700), "each has its turn");
            assert!(turn > 0 || asked == kernel.all.len(), "all of them at first");
            println!("kernel {:>6.2} %, {asked:>2} asked   counters {:>6.2} %{}", a.unwrap_or(-0.01) * 100.0, b.unwrap_or(-0.01) * 100.0, if woke { "   one woke up" } else { "" });
            if let (Some(a), Some(b), false) = (a, b, woke) {
                apart = apart.max((a - b).abs());
            }
        }
        assert!(apart < 0.06, "{apart}");
    }

    #[test]
    fn every_engine_at_rest_has_its_turn() {
        // Five readings a second, or one.
        assert_eq!((turns(25, Duration::from_millis(200)), turns(25, Duration::from_secs(1))), (3, 13));
        assert_eq!((turns(25, Duration::from_secs(60)), turns(1, Duration::from_millis(200)), turns(0, TURN)), (25, 1, 0));
    }

    #[test]
    fn an_engine_is_named_without_process_and_type() {
        assert_eq!(engine("pid_1234_luid_0x00000000_0x0000C5F8_phys_0_eng_3_engtype_3D"), Some("luid_0x00000000_0x0000C5F8_phys_0_eng_3"));
        assert_eq!(engine("pid_4_luid_0x0_0x1_phys_0_eng_0"), Some("luid_0x0_0x1_phys_0_eng_0"));
        assert_eq!(engine("pid_4"), None);
        assert_eq!(engine(""), None);
    }

    #[test]
    fn processes_add_up_on_one_engine_only() {
        let a = "pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D";
        let b = "pid_2_luid_0x0_0x1_phys_0_eng_0_engtype_3D";
        assert_eq!(of(&[(a, 25.0), (b, 50.0)]), 0.75);
        // Another engine of the same adapter, then the same number on another adapter.
        assert_eq!(of(&[(a, 25.0), ("pid_1_luid_0x0_0x1_phys_0_eng_1_engtype_Copy", 50.0)]), 0.5);
        assert_eq!(of(&[(a, 25.0), ("pid_1_luid_0x0_0x2_phys_0_eng_0_engtype_3D", 50.0)]), 0.5);
        assert_eq!(of(&[(a, 80.0), (b, 80.0)]), 1.0);
        assert_eq!(of(&[(a, -5.0), (b, f64::NAN), (b, f64::INFINITY)]), 0.0);
        assert_eq!(of(&[]), 0.0);
    }

    #[test]
    fn a_process_is_as_busy_as_its_busiest_engine() {
        let mut all = HashMap::new();
        for (name, v) in [("pid_12_luid_0x0_0x1_phys_0_eng_0_engtype_3D", 20.0), ("pid_12_luid_0x0_0x1_phys_0_eng_1_engtype_Copy", 35.0), ("pid_7_luid_0x0_0x1_phys_0_eng_0_engtype_3D", f64::NAN), ("luid_0x0", 9.0)] {
            one(&mut all, name, v);
        }
        assert_eq!(all, HashMap::from([(12, 35.0)]));
        let mut s = Sampler { each: HashMap::from([(12, 70.0)]), readings: 2, ..Default::default() };
        assert_eq!(s.take_loads(), HashMap::from([(12, 0.35)]));
        assert!(s.take_loads().is_empty());
    }

    #[test]
    fn memory_counts_for_its_process_on_the_main_card_only() {
        let mut all = HashMap::new();
        let luid = "luid_0x00000000_0x0000c5f8";
        for (name, bytes) in [
            ("pid_12_luid_0x00000000_0x0000C5F8_phys_0", 500),
            ("pid_12_luid_0x00000000_0x0000C5F8_phys_1", 20),
            ("pid_12_luid_0x00000000_0x0000AAAA_phys_0", 900),
            ("pid_7_luid_0x00000000_0x0000C5F8_phys_0", 0),
            ("luid_0x00000000_0x0000C5F8_phys_0", 3),
        ] {
            taker(&mut all, name, luid, bytes);
        }
        assert_eq!(all, HashMap::from([(12, 520)]));
    }

    #[test]
    fn the_kernel_and_the_counters_agree_on_what_is_taken() {
        let mut m = Memory::default();
        let (Some((_, all)), Some(q)) = (m.sample(), open(w!(r"\GPU Adapter Memory(*)\Dedicated Usage"))) else { return };
        let card = m.card.unwrap().0;
        let card = format!("luid_0x{:08x}_0x{:08x}", card.HighPart, card.LowPart);
        let (mut buf, mut text) = Default::default();
        // Other programs take and give back memory in between, so it is asked again a few times.
        let near = (0..20).any(|_| {
            let mut counted = 0;
            each(q.query, q.counter, PDH_FMT_LARGE, &mut buf, &mut text, |name, v| {
                if name.to_ascii_lowercase().starts_with(&card) {
                    counted += unsafe { v.Anonymous.largeValue } as u64;
                }
            });
            let (used, _) = m.sample().unwrap();
            assert!(used <= all && free().unwrap() <= all);
            used.abs_diff(counted) < 16 << 20 || {
                std::thread::sleep(Duration::from_millis(100));
                false
            }
        });
        assert!(near);
    }

    #[test]
    fn a_passing_failure_keeps_the_last_value_for_a_while() {
        let mut s = Sampler::default();
        assert_eq!(s.settle(None), None);
        assert_eq!(s.settle(Some(0.5)), Some(0.5));
        for _ in 0..KEPT {
            assert_eq!(s.settle(None), Some(0.5));
        }
        assert_eq!(s.settle(None), None);
        assert_eq!(s.settle(Some(0.25)), Some(0.25));
    }
}
