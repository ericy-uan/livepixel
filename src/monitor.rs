//! Readings for the system tab that take a while: graphics, network and disks. A thread of its own
//! takes them, and only while the tab is open.
use livepixel_platform::{gpu, heat, stats};
use std::{
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};
const STEP: Duration = Duration::from_millis(200);
/// Without anybody looking for this long, it rests.
const REST: Duration = Duration::from_millis(900);

#[derive(Clone, Default, PartialEq)]
pub struct Reading {
    /// 0-1.
    pub gpu: Option<f32>,
    /// Degrees Celsius.
    pub cpu_heat: Option<f32>,
    pub gpu_heat: Option<f32>,
    /// Bytes in use and in total.
    pub vram: Option<(u64, u64)>,
    /// Bytes per second.
    pub down: f64,
    pub up: f64,
    /// The disk Windows is on: bytes in use and in total.
    pub disk: Option<(u64, u64)>,
    /// 0-1, the busiest disk.
    pub busy: Option<f32>,
}
#[derive(Default)]
struct Inner {
    wanted: Option<Instant>,
    stats: Vec<String>,
    now: Reading,
}
pub struct Monitor(Arc<(Mutex<Inner>, Condvar)>);
impl Monitor {
    pub fn new() -> Self {
        let shared = Arc::new((Mutex::new(Inner::default()), Condvar::new()));
        let mine = shared.clone();
        thread::spawn(move || {
            let mut cards = gpu::Sampler::default();
            let mut memory = gpu::Memory::default();
            let (mut cpu_heat, mut gpu_heat) = (heat::Cpu::default(), heat::Gpu::default());
            let mut rest = stats::Sampler::default();
            let mut asleep = true;
            loop {
                let list = {
                    let mut s = mine.0.lock().unwrap();
                    while !s.wanted.is_some_and(|at| at.elapsed() < REST) {
                        asleep = true;
                        s = mine.1.wait(s).unwrap()
                    }
                    s.stats.clone()
                };
                let has = |name: &str| list.iter().any(|s| s == name);
                let start = Instant::now();
                let mut r = Reading {
                    gpu: has("gpu").then(|| cards.sample()).flatten(),
                    cpu_heat: has("cpu").then(|| cpu_heat.sample()).flatten(),
                    gpu_heat: has("gpu").then(|| gpu_heat.sample()).flatten(),
                    vram: has("vram").then(|| memory.sample()).flatten(),
                    ..Default::default()
                };
                if has("network") || has("disk") || has("activity") {
                    let s = rest.sample(has("disk") || has("activity"), has("activity"));
                    // The first one after a rest covers all that time.
                    if !asleep {
                        let last = mine.0.lock().unwrap().now.clone();
                        r.down = calm(last.down, s.down);
                        r.up = calm(last.up, s.up);
                    }
                    let home = std::env::var("SystemDrive").unwrap_or_default();
                    r.disk = s
                        .disks
                        .iter()
                        .find(|d| home.starts_with(d.letter))
                        .or(s.disks.first())
                        .map(|d| (d.total.saturating_sub(d.free), d.total));
                    r.busy = (has("activity") && !s.disks.is_empty())
                        .then(|| s.disks.iter().map(|d| d.busy).fold(0., f32::max));
                }
                asleep = false;
                mine.0.lock().unwrap().now = r;
                thread::sleep(STEP.saturating_sub(start.elapsed()).max(Duration::from_millis(20)));
            }
        });
        Self(shared)
    }
    /// Keeps the readings coming and returns the latest.
    pub fn look(&self, stats: &[String]) -> Reading {
        let mut s = self.0 .0.lock().unwrap();
        s.wanted = Some(Instant::now());
        if s.stats != stats {
            s.stats = stats.to_vec()
        }
        let now = s.now.clone();
        drop(s);
        self.0 .1.notify_one();
        now
    }
}
/// Traffic comes in bursts; this follows them without flickering.
fn calm(last: f64, new: f64) -> f64 {
    let v = last * 0.55 + new * 0.45;
    if v < 20. {
        0.
    } else {
        v
    }
}
pub fn speed(bytes: f64) -> String {
    let bits = bytes * 8.;
    if bits < 999_500. {
        format!("{:.0} Kb/s", bits / 1000.)
    } else if bits < 99_950_000. {
        format!("{:.1} Mb/s", bits / 1_000_000.)
    } else {
        format!("{:.0} Mb/s", bits / 1_000_000.)
    }
}
/// How long the computer has been on.
pub fn uptime(ms: u64) -> String {
    let m = ms / 60_000;
    match (m / 1440, m / 60 % 24, m % 60) {
        (0, 0, m) => format!("{m} min"),
        (0, h, m) => format!("{h} h {m} min"),
        (d, h, _) => format!("{d} d {h} h"),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numbers_read_well() {
        assert_eq!(speed(0.), "0 Kb/s");
        assert_eq!(speed(43_200.), "346 Kb/s");
        assert_eq!(speed(1_542_500.), "12.3 Mb/s");
        assert_eq!(speed(15_425_000.), "123 Mb/s");
        assert_eq!(uptime(5 * 60_000), "5 min");
        assert_eq!(uptime(125 * 60_000), "2 h 5 min");
        assert_eq!(uptime(50 * 3_600_000), "2 d 2 h");
        assert_eq!(calm(0., 10.), 0.);
    }
    #[test]
    #[ignore = "Reads this computer"]
    fn live() {
        let m = Monitor::new();
        let all: Vec<String> = ["gpu", "vram", "network", "disk", "activity"].map(Into::into).into();
        for _ in 0..12 {
            m.look(&all);
            thread::sleep(Duration::from_millis(150))
        }
        let r = m.look(&all);
        println!("gpu {:?} vram {:?} down {} up {} disk {:?} busy {:?}", r.gpu, r.vram, speed(r.down), speed(r.up), r.disk, r.busy);
        assert!(r.gpu.is_some() && r.disk.is_some());
        assert!(r.vram.is_none_or(|(used, total)| used <= total));
    }
}