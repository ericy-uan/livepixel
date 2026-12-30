//! How warm the processor and the graphics card are. No driver and no administrator rights are needed.
use crate::gpu::{each, main_card, open, Query, RETRY};
use std::ffi::c_void;
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::LUID;
use windows::Win32::System::Performance::PDH_FMT_DOUBLE;

/// Degrees Celsius, or nothing for a sensor that is missing or makes no sense.
fn sane(v: f64) -> Option<f32> {
    (v > 1.0 && v < 125.0).then_some(v as f32)
}

/// How long one zone speaks for all of them.
const CHOICE: Duration = Duration::from_secs(5);

/// The warmest thermal zone Windows knows, which on a computer with one is the processor's.
///
/// For each zone Windows goes and asks the firmware, which costs the computer far more than this thread sees, and often
/// several of them share one sensor. So most of the time only the zone that counts is asked.
#[derive(Default)]
pub struct Cpu {
    all: Option<Query>,
    failed: Option<Instant>,
    one: Option<(String, Query)>,
    chosen: Option<Instant>,
    buf: Vec<u64>,
    name: String,
}
impl Cpu {
    pub fn sample(&mut self) -> Option<f32> {
        if self.all.is_none() {
            if self.failed.is_some_and(|at| at.elapsed() < RETRY) {
                return None;
            }
            self.all = open(w!(r"\Thermal Zone Information(*)\High Precision Temperature"));
            self.failed = self.all.is_none().then(Instant::now);
        }
        if self.chosen.is_some_and(|at| at.elapsed() < CHOICE) {
            if let Some((_, q)) = &self.one {
                // Without an answer it has gone, and all of them are asked.
                if let Some(z) = zones(q, &mut self.buf, &mut self.name).first() {
                    return Some(z.1);
                }
            }
        }
        self.choose()
    }
    /// Look at all of them for the one to ask from now on.
    fn choose(&mut self) -> Option<f32> {
        let all = zones(self.all.as_ref()?, &mut self.buf, &mut self.name);
        let warmest = all.iter().map(|z| z.1).reduce(f32::max)?;
        self.chosen = Some(Instant::now());
        let first = |name: &str| all.iter().find(|z| z.0 == name && z.1 > warmest - 0.5).map(|z| z.1);
        if let Some(t) = self.one.as_ref().and_then(|o| first(&o.0)) {
            return Some(t);
        }
        // Of those that say the same, the one that says it fastest.
        let timed = all.iter().filter(|z| first(&z.0).is_some()).filter_map(|z| {
            let q = open(PCWSTR(HSTRING::from(format!(r"\Thermal Zone Information({})\High Precision Temperature", z.0)).as_ptr()))?;
            let asked = Instant::now();
            let there = !zones(&q, &mut self.buf, &mut self.name).is_empty();
            there.then(|| (asked.elapsed(), (z.0.clone(), q)))
        });
        self.one = timed.min_by_key(|t| t.0).map(|t| t.1);
        Some(warmest)
    }
}
/// The zones a query asks for, with their temperatures.
fn zones(q: &Query, buf: &mut Vec<u64>, name: &mut String) -> Vec<(String, f32)> {
    let mut all = vec![];
    each(q.query, q.counter, PDH_FMT_DOUBLE, buf, name, |name, v| {
        // Tenths of a Kelvin.
        if let Some(t) = sane(unsafe { v.Anonymous.doubleValue } / 10.0 - 273.15) {
            all.push((name.to_string(), t));
        }
    });
    all
}

#[repr(C)]
struct OpenAdapter {
    luid: LUID,
    adapter: u32,
}
#[repr(C)]
struct CloseAdapter {
    adapter: u32,
}
#[repr(C)]
struct Query2 {
    adapter: u32,
    kind: i32,
    data: *mut c_void,
    size: u32,
}
/// `D3DKMT_ADAPTER_PERFDATA`, which Task Manager reads as well.
#[repr(C)]
#[derive(Default)]
struct PerfData {
    index: u32,
    memory_frequency: u64,
    max_memory_frequency: u64,
    max_memory_frequency_oc: u64,
    memory_bandwidth: u64,
    pcie_bandwidth: u64,
    fan: u32,
    power: u32,
    /// Tenths of a degree Celsius.
    temperature: u32,
    power_state: u8,
}
const ADAPTER_PERFDATA: i32 = 62;
#[link(name = "gdi32")]
extern "system" {
    fn D3DKMTOpenAdapterFromLuid(p: *mut OpenAdapter) -> i32;
    fn D3DKMTQueryAdapterInfo(p: *mut Query2) -> i32;
    fn D3DKMTCloseAdapter(p: *const CloseAdapter) -> i32;
}

/// The graphics card with the most memory of its own.
#[derive(Default)]
pub struct Gpu {
    adapter: Option<u32>,
    failed: Option<Instant>,
}
impl Gpu {
    pub fn sample(&mut self) -> Option<f32> {
        if self.adapter.is_none() {
            if self.failed.is_some_and(|at| at.elapsed() < RETRY) {
                return None;
            }
            self.adapter = main_card().and_then(|luid| {
                let mut o = OpenAdapter { luid, adapter: 0 };
                (unsafe { D3DKMTOpenAdapterFromLuid(&mut o) } >= 0).then_some(o.adapter)
            });
            self.failed = self.adapter.is_none().then(Instant::now);
        }
        let mut data = PerfData::default();
        let mut q = Query2 { adapter: self.adapter?, kind: ADAPTER_PERFDATA, data: (&mut data as *mut PerfData).cast(), size: size_of::<PerfData>() as u32 };
        let ok = unsafe { D3DKMTQueryAdapterInfo(&mut q) } >= 0;
        if !ok {
            // The card was reset or taken out: look for it again later.
            self.close();
            self.failed = Some(Instant::now());
        }
        if ok { sane(data.temperature as f64 / 10.0) } else { None }
    }
    fn close(&mut self) {
        if let Some(adapter) = self.adapter.take() {
            unsafe { D3DKMTCloseAdapter(&CloseAdapter { adapter }) };
        }
    }
}
impl Drop for Gpu {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nonsense_is_not_a_temperature() {
        assert_eq!(sane(0.0), None);
        assert_eq!(sane(-273.15), None);
        assert_eq!(sane(6000.0), None);
        assert_eq!(sane(71.0), Some(71.0));
    }

    /// Prints what this computer says: `cargo test -p livepixel-platform heat -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live() {
        let (mut cpu, mut gpu) = (Cpu::default(), Gpu::default());
        let start = Instant::now();
        for _ in 0..25 {
            let t = Instant::now();
            let c = cpu.sample();
            let took = t.elapsed();
            let g = gpu.sample();
            println!("{:>5} ms: processor {c:?} ({took:?}), graphics card {g:?} ({:?})", start.elapsed().as_millis(), t.elapsed() - took);
            std::thread::sleep(Duration::from_millis(200));
        }
        let (mut buf, mut name) = Default::default();
        println!("asked {:?} out of {:?}", cpu.one.as_ref().map(|o| &o.0), cpu.all.as_ref().map(|q| zones(q, &mut buf, &mut name)));
    }
}