//! How busy the graphics card is. Read only while something shows it.
use std::collections::HashMap;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::System::Performance::*;

/// Readings a passing failure is covered for: two seconds at five a second.
const KEPT: u32 = 10;
/// How long missing counters are left alone.
pub(crate) const RETRY: Duration = Duration::from_secs(30);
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

#[derive(Default)]
pub struct Sampler {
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
    /// 0-1, the busiest engine as in Task Manager. `None` until there are two readings, or without counters.
    pub fn sample(&mut self) -> Option<f32> {
        let Some((query, counter)) = self.query.as_ref().map(|q| (q.query, q.counter)) else {
            if self.failed.is_none_or(|at| at.elapsed() >= RETRY) {
                self.query = open(w!(r"\GPU Engine(*)\Utilization Percentage"));
                self.failed = self.query.is_none().then(Instant::now);
            }
            return None;
        };
        let reading = self.read(query, counter);
        self.settle(reading)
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
    query: Option<Query>,
    failed: Option<Instant>,
    /// Its name in the counters, and its size in bytes.
    card: Option<(String, u64)>,
    buf: Vec<u64>,
    name: String,
    /// The same for each program, opened when first asked for.
    each: Option<Query>,
    each_failed: Option<Instant>,
}

impl Memory {
    /// Bytes on that card per process. Empty without counters.
    pub fn takers(&mut self) -> HashMap<u32, u64> {
        let mut all = HashMap::new();
        if self.each.is_none() && self.each_failed.is_none_or(|at| at.elapsed() >= RETRY) {
            self.each = open(w!(r"\GPU Process Memory(*)\Dedicated Usage"));
            self.each_failed = self.each.is_none().then(Instant::now);
        }
        if let (Some(q), Some((luid, _))) = (&self.each, &self.card) {
            each(q.query, q.counter, PDH_FMT_LARGE, &mut self.buf, &mut self.name, |name, v| {
                taker(&mut all, name, luid, unsafe { v.Anonymous.largeValue });
            });
        }
        all
    }
    /// Bytes in use by all programs, and in total. `None` without counters or memory of its own.
    pub fn sample(&mut self) -> Option<(u64, u64)> {
        if self.query.is_none() || self.card.is_none() {
            if self.failed.is_some_and(|at| at.elapsed() < RETRY) {
                return None;
            }
            self.card = card();
            self.query = self.card.as_ref().and_then(|_| open(w!(r"\GPU Adapter Memory(*)\Dedicated Usage")));
            self.failed = self.query.is_none().then(Instant::now);
        }
        let (q, (luid, total)) = (self.query.as_ref()?, self.card.as_ref()?);
        let mut used = 0u64;
        each(q.query, q.counter, PDH_FMT_LARGE, &mut self.buf, &mut self.name, |name, v| {
            if name.to_ascii_lowercase().starts_with(luid.as_str()) {
                used += unsafe { v.Anonymous.largeValue }.max(0) as u64;
            }
        })?;
        Some((used.min(*total), *total))
    }
}

/// Bytes nobody uses on the graphics card with the most memory of its own. The kernel says it at once,
/// while the counters behind [`Memory`] take a fifth of a second to open.
pub fn free() -> Option<u64> {
    use windows::Wdk::Graphics::Direct3D::*;
    let (luid, size) = largest()?;
    let ask = |kind, part| {
        let mut q = D3DKMT_QUERYSTATISTICS { Type: kind, AdapterLuid: luid, ..Default::default() };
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
    Some(size.saturating_sub(used))
}

fn card() -> Option<(String, u64)> {
    largest().map(|(l, size)| (format!("luid_0x{:08x}_0x{:08x}", l.HighPart, l.LowPart), size))
}
pub(crate) fn main_card() -> Option<windows::Win32::Foundation::LUID> {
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
fn largest() -> Option<(windows::Win32::Foundation::LUID, u64)> {
    use windows::Win32::Graphics::Dxgi::*;
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut best: Option<(windows::Win32::Foundation::LUID, u64)> = None;
        let mut name = String::new();
        for i in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(i) else { break };
            let Ok(d) = adapter.GetDesc1() else { continue };
            let size = d.DedicatedVideoMemory as u64;
            if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || size == 0 {
                continue;
            }
            if best.as_ref().is_none_or(|b| size > b.1) {
                best = Some((d.AdapterLuid, size));
                let len = d.Description.iter().position(|c| *c == 0).unwrap_or(d.Description.len());
                name = crate::stats::plain_name(&String::from_utf16_lossy(&d.Description[..len]));
            }
        }
        if best.is_some() {
            let _ = MODEL.set(name);
        }
        best
    }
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
    fn the_kernel_and_the_counters_agree_on_what_is_free() {
        // Other programs take and give back memory in between, so it is asked again a few times.
        let mut m = Memory::default();
        let Some((_, all)) = m.sample().filter(|_| m.sample().is_some_and(|(used, _)| used > 0)) else { return };
        let near = (0..20).any(|_| {
            let (used, _) = m.sample().unwrap();
            let free = free().unwrap();
            assert!(free <= all);
            (all - used).abs_diff(free) < 64 << 20 || {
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
