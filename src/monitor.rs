//! Readings for the system tab that take a while: graphics, network and disks. A thread of its own
//! takes them while the tab is open. In between it only keeps the graphs going, once a second.
use crate::system::Usage;
use livepixel_platform::{gpu, heat, stats};
use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};
const STEP: Duration = Duration::from_millis(200);
/// The same for the graphs while nobody looks.
const SLOW: Duration = Duration::from_secs(1);
/// How far back they go.
pub const SPAN: Duration = Duration::from_secs(60);
/// Without anybody looking for this long, it rests.
const REST: Duration = Duration::from_millis(900);

#[derive(Clone, Default, PartialEq)]
pub struct Reading {
    /// Counts up, so that a graph moves on when nothing else has changed.
    pub turn: u64,
    /// 0-1.
    pub cpu: Option<f32>,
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
/// What a graph shows of one moment: load and degrees, of the processor and of the graphics card.
#[derive(Clone, Copy)]
pub struct Moment {
    pub at: Instant,
    pub load: [Option<f32>; 2],
    pub heat: [Option<f32>; 2],
}
#[derive(Default)]
struct Inner {
    trail: VecDeque<Moment>,
    wanted: Option<Instant>,
    stats: Vec<String>,
    now: Reading,
}
pub struct Monitor(Arc<(Mutex<Inner>, Condvar)>);
impl Monitor {
    pub fn new() -> Self {
        let shared = Arc::new((Mutex::new(Inner::default()), Condvar::new()));
        let mine = shared.clone();
        livepixel_platform::util::thread("readings", move || {
            gpu::find();
            let mut cards = gpu::Sampler::default();
            let mut memory = gpu::Memory::default();
            let (mut cpu_heat, mut gpu_heat) = (heat::Cpu::default(), heat::Gpu::default());
            let mut rest = stats::Sampler::default();
            let mut asleep = true;
            let mut processor = Usage::default();
            let mut read = Instant::now();
            loop {
                let (list, open) = {
                    let watched = |s: &Inner| s.wanted.is_some_and(|at| at.elapsed() < REST);
                    let mut s = mine.0.lock().unwrap();
                    if !watched(&s) {
                        asleep = true;
                        // Without a graph there is nothing to do until somebody looks.
                        let idle = !s.stats.iter().any(|s| s == "cpu" || s == "gpu");
                        s = if idle { mine.1.wait(s).unwrap() } else { mine.1.wait_timeout(s, SLOW).unwrap().0 }
                    }
                    (s.stats.clone(), watched(&s))
                };
                let has = |name: &str| list.iter().any(|s| s == name);
                // A rate is the change since the last reading, and that may just have been one of those for the graphs.
                thread::sleep((STEP / 2).saturating_sub(read.elapsed()));
                let start = Instant::now();
                let last = mine.0.lock().unwrap().now.clone();
                let mut r = Reading {
                    turn: last.turn + 1,
                    cpu: has("cpu").then(|| {
                        processor.sample();
                        // The first one covers the whole time since Windows started.
                        (last.turn > 0).then_some(processor.cpu as f32 / 100.)
                    }).flatten(),
                    gpu: steady(last.gpu, has("gpu").then(|| cards.sample(false)).flatten()),
                    cpu_heat: steady(last.cpu_heat, has("cpu").then(|| cpu_heat.sample()).flatten()),
                    gpu_heat: steady(last.gpu_heat, has("gpu").then(|| gpu_heat.sample()).flatten()),
                    vram: (open && has("vram")).then(|| memory.sample()).flatten(),
                    ..Default::default()
                };
                if !open {
                    // The rest stays as it was last seen, until the tab opens.
                    r = Reading { cpu: r.cpu, gpu: r.gpu, cpu_heat: r.cpu_heat, gpu_heat: r.gpu_heat, turn: r.turn, ..last }
                } else if has("network") || has("disk") || has("activity") {
                    let s = rest.sample(has("disk") || has("activity"), has("activity"));
                    // The first one after a rest covers all that time.
                    if !asleep {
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
                {
                    let mut s = mine.0.lock().unwrap();
                    s.trail.push_back(Moment { at: start, load: [r.cpu, r.gpu], heat: [r.cpu_heat, r.gpu_heat] });
                    // One more than fits, for the line that leaves at the left.
                    while s.trail.get(1).is_some_and(|m| start.duration_since(m.at) > SPAN) {
                        s.trail.pop_front();
                    }
                    s.now = r
                }
                read = Instant::now();
                if !open {
                    continue;
                }
                asleep = false;
                thread::sleep(STEP.saturating_sub(start.elapsed()).max(Duration::from_millis(20)));
            }
        });
        Self(shared)
    }
    /// What the graphs are kept for.
    pub fn list(&self, stats: &[String]) {
        let mut s = self.0 .0.lock().unwrap();
        if s.stats != stats {
            s.stats = stats.to_vec();
            drop(s);
            self.0 .1.notify_one()
        }
    }
    /// The last minute, oldest first.
    pub fn trail(&self) -> Vec<Moment> {
        self.0 .0.lock().unwrap().trail.iter().copied().collect()
    }
    #[cfg(test)]
    pub fn pretend(&self, trail: Vec<Moment>) {
        self.0 .0.lock().unwrap().trail = trail.into()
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
/// Halfway from the last reading, as on the taskbar.
fn steady(last: Option<f32>, new: Option<f32>) -> Option<f32> {
    new.map(|v| (v + last.unwrap_or(v)) / 2.)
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
    fn the_graphs_go_on_unseen() {
        let m = Monitor::new();
        m.list(&["cpu", "gpu"].map(Into::into));
        thread::sleep(Duration::from_millis(3600));
        let unseen = m.trail();
        println!("{} in 3.6 s", unseen.len());
        assert!((3..=5).contains(&unseen.len()) && unseen.last().unwrap().load.iter().all(Option::is_some));
        for _ in 0..10 {
            m.look(&["cpu", "gpu"].map(Into::into));
            thread::sleep(Duration::from_millis(150))
        }
        println!("{} after 1.5 s of looking", m.trail().len());
        assert!(m.trail().len() >= unseen.len() + 5);
    }
    #[test]
    #[ignore = "Times the readings of this computer"]
    fn cost_of_readings() {
        use crate::cost::time;
        time("name of the graphics card", 3, gpu::find);
        let mut cards = gpu::Sampler::default();
        cards.sample(false);
        time("graphics load", 20, || { cards.sample(false); });
        cards.sample(true);
        time("graphics load of each program", 20, || { cards.sample(true); });
        let mut memory = gpu::Memory::default();
        memory.sample();
        time("graphics memory", 20, || { memory.sample(); });
        let (mut cpu, mut card) = (heat::Cpu::default(), heat::Gpu::default());
        cpu.sample();
        time("processor temperature", 20, || { cpu.sample(); });
        card.sample();
        time("graphics temperature", 20, || { card.sample(); });
        let mut rest = stats::Sampler::default();
        time("network", 20, || drop(rest.sample(false, false)));
        time("network and disks", 5, || {
            rest = stats::Sampler::default();
            rest.sample(true, true);
        });
        let mut u = Usage::default();
        time("processor and memory", 20, || { u.sample(); });
        for by in [stats::By::Cpu, stats::By::Memory, stats::By::Network] {
            time(&format!("programs by {by:?}"), 5, || drop(match by {
                stats::By::Network => rest.top_network(6),
                stats::By::Memory => rest.top_memory(6, &Default::default()).0,
                _ => rest.top(6, by, &Default::default()),
            }));
        }
        // The way they are taken, five times a second, a pause makes each of them cost far more.
        let mut all: Vec<(&str, Box<dyn FnMut()>)> = vec![
            ("graphics load", Box::new(|| { cards.sample(false); })),
            ("graphics memory", Box::new(|| { memory.sample(); })),
            ("processor temperature", Box::new(|| { cpu.sample(); })),
            ("graphics temperature", Box::new(|| { card.sample(); })),
            ("network, processor and disks", Box::new(|| drop(rest.sample(true, true)))),
        ];
        let mut costs = vec![0; all.len()];
        for _ in 0..25 {
            thread::sleep(Duration::from_millis(200));
            for ((_, f), cost) in all.iter_mut().zip(&mut costs) {
                let before = crate::cost::own();
                f();
                *cost += crate::cost::own() - before;
            }
        }
        for ((name, _), cost) in all.iter().zip(&costs) {
            println!("{name:<42}{:>10.3} M cycles, five times a second {:.2} M cycles a second", *cost as f64 / 25e6, *cost as f64 / 5e6);
        }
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