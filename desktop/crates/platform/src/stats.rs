//! Processor, memory, disks, network traffic. Read only while something shows them.
use std::collections::HashMap;
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Ioctl::*;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::SystemInformation::*;
use windows::Win32::System::Threading::*;
use windows::Win32::System::IO::DeviceIoControl;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Disk {
    pub letter: char,
    pub label: String,
    pub free: u64,
    pub total: u64,
    /// How much of the time the drive it is on was at work, 0–1.
    pub busy: f32,
}
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Stats {
    /// 0–1.
    pub cpu: f32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub disks: Vec<Disk>,
    /// Bytes per second.
    pub down: f64,
    pub up: f64,
    /// 0–1. `None` when nobody asked or Windows does not say.
    pub gpu: Option<f32>,
    /// Degrees Celsius. `None` when nobody asked or there is no sensor.
    pub cpu_heat: Option<f32>,
    pub gpu_heat: Option<f32>,
    /// Bytes in use on the graphics card and its size. `None` when nobody asked or it has none of its own.
    pub vram: Option<(u64, u64)>,
}
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Process {
    pub exe: String,
    pub cpu: f32,
    pub memory: u64,
    pub gpu: f32,
    pub vram: u64,
    /// Bytes per second, both ways together.
    pub net: f64,
    /// Bytes downloaded and uploaded today.
    pub today: (u64, u64),
    /// Bytes per second read from and written to the drives.
    pub disk: (f64, f64),
}
/// What the list of programs goes by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Memory,
    Cpu,
    Gpu,
    Vram,
    Network,
    Disk,
}

/// How long disks and the list of programs stay as they are while the rest is read more often.
pub const SLOW: Duration = Duration::from_millis(980);
/// How long the way to the internet is taken for the same.
const WAY: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct Sampler {
    cpu: (u64, u64),
    /// The interface that leads to the internet, and when Windows said so.
    way: Option<(u32, Instant)>,
    /// The interface, what came in and went out through it so far, and when that was.
    net: Option<(u32, (u64, u64), Instant)>,
    /// Idle time and clock of each drive, by its number.
    drives: HashMap<u32, (i64, i64)>,
    /// The disks as last looked at, and whether that included their activity.
    disks: Option<(Instant, bool, Vec<Disk>)>,
    /// `(creation_time, kernel + user)` per PID for `top()`.
    per_process: HashMap<u32, (u64, u64)>,
    process_total: u64,
    top_at: Option<Instant>,
    /// `(creation_time, bytes moved)` per PID, and the calmed flow of each app.
    per_flow: HashMap<u32, (u64, u64)>,
    flows: HashMap<String, f64>,
    today: crate::traffic::Today,
    disk_use: crate::diskuse::Sampler,
}

fn ft(t: FILETIME) -> u64 {
    (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64
}
fn cpu_times() -> (u64, u64) {
    let (mut i, mut k, mut u) = Default::default();
    unsafe {
        let _ = GetSystemTimes(Some(&mut i), Some(&mut k), Some(&mut u));
    }
    // Kernel time includes idle time.
    (ft(i), ft(k) + ft(u))
}

impl Sampler {
    pub fn sample(&mut self, disks: bool, disk_activity: bool) -> Stats {
        let (idle, total) = cpu_times();
        let (di, dt) = (idle.saturating_sub(self.cpu.0), total.saturating_sub(self.cpu.1));
        let first = self.cpu.1 == 0;
        self.cpu = (idle, total);
        let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        unsafe {
            let _ = GlobalMemoryStatusEx(&mut m);
        }
        let moved = self.traffic();
        let now = Instant::now();
        let (mut down, mut up) = (0.0, 0.0);
        if let (Some((way, (rx, tx))), Some((was, (r0, t0), at))) = (moved, self.net) {
            // Each interface has a count of its own.
            if way == was {
                let s = (now - at).as_secs_f64().max(0.001);
                (down, up) = (rx.saturating_sub(r0) as f64 / s, tx.saturating_sub(t0) as f64 / s);
            }
        }
        self.net = moved.map(|(way, sum)| (way, sum, now));
        let kept = self.disks.take().filter(|k| disks && k.1 == disk_activity && now.saturating_duration_since(k.0) < SLOW);
        let list = if let Some(k) = kept {
            let list = k.2.clone();
            self.disks = Some(k);
            list
        } else {
            let mut list = if disks { self::disks() } else { vec![] };
            if disk_activity && !list.is_empty() {
                self.activity(&mut list);
            } else {
                self.drives.clear();
            }
            self.disks = disks.then(|| (now, disk_activity, list.clone()));
            list
        };
        Stats { cpu: if first || dt == 0 { 0.0 } else { 1.0 - di as f32 / dt as f32 }, mem_used: m.ullTotalPhys - m.ullAvailPhys, mem_total: m.ullTotalPhys, disks: list, down, up, gpu: None, cpu_heat: None, gpu_heat: None, vram: None }
    }

    /// Bytes in and out so far, and through which interface. Only the one that leads to the internet: virtual ones
    /// would count twice.
    fn traffic(&mut self) -> Option<(u32, (u64, u64))> {
        if self.way.is_none_or(|w| w.1.elapsed() >= WAY) {
            let mut i = 0;
            let found = unsafe { GetBestInterface(u32::from_le_bytes([1, 1, 1, 1]), &mut i) } == 0;
            self.way = found.then(|| (i, Instant::now()));
        }
        let (way, _) = self.way?;
        let mut row = MIB_IF_ROW2 { InterfaceIndex: way, ..Default::default() };
        if unsafe { GetIfEntry2(&mut row) }.is_err() {
            // It was taken away.
            self.way = None;
            return None;
        }
        Some((way, (row.InOctets, row.OutOctets)))
    }
    /// Partitions of one drive share its activity, as in Task Manager.
    fn activity(&mut self, disks: &mut [Disk]) {
        let mut seen = std::collections::HashMap::new();
        for d in disks {
            let Some(n) = drive(d.letter) else { continue };
            let Some(now) = seen.get(&n).copied().or_else(|| drive_times(n)) else { continue };
            seen.insert(n, now);
            d.busy = self.drives.get(&n).map_or(0.0, |was| busy(*was, now));
        }
        self.drives = seen;
    }

    /// Drop cached per-process timings so reopening the widget starts fresh.
    pub fn clear_top(&mut self) {
        self.per_process.clear();
        self.per_flow.clear();
        self.flows.clear();
        self.process_total = 0;
        self.top_at = None;
        self.disk_use = Default::default();
    }
    /// The apps that keep the drives at work.
    pub fn top_disk(&mut self, n: usize) -> Vec<Process> {
        let all: Vec<_> = self.disk_use.look(moved()).into_iter().map(|u| Process { exe: u.exe, disk: (u.read, u.write), ..Default::default() }).collect();
        hungriest(&all, n, By::Disk)
    }

    /// The hungriest programs, processes of one program added together. By the graphics card only those that use it.
    pub fn top(&mut self, n: usize, by: By, gpu: &HashMap<u32, f32>) -> Vec<Process> {
        hungriest(&self.programs(by, gpu, &HashMap::new()), n, by)
    }
    /// The programs with the most memory, and those with the most on the graphics card, from one look at them.
    pub fn top_memory(&mut self, n: usize, vram: &HashMap<u32, u64>) -> (Vec<Process>, Vec<Process>) {
        let all = self.programs(By::Memory, &HashMap::new(), vram);
        (hungriest(&all, n, By::Memory), hungriest(&all, n, By::Vram))
    }

    /// The apps with the most traffic now, then those with the most today.
    pub fn top_network(&mut self, n: usize) -> Vec<Process> {
        let today = self.today.look();
        let all = self.programs(By::Network, &HashMap::new(), &HashMap::new());
        let mut apps: HashMap<String, Process> = HashMap::new();
        for p in all {
            let a = apps.entry(crate::traffic::key(&p.exe)).or_default();
            // The largest process has the app's own picture.
            if p.memory >= a.memory {
                (a.exe, a.memory) = (p.exe, p.memory);
            }
            a.net += p.net;
        }
        for (key, t) in today {
            if t.exe.is_empty() && !apps.contains_key(&key) {
                continue;
            }
            let a = apps.entry(key).or_insert_with(|| Process { exe: t.exe, ..Default::default() });
            a.today = (t.down, t.up);
        }
        for (key, a) in &mut apps {
            a.net = steady(self.flows.get(key).copied().unwrap_or(a.net), a.net);
        }
        self.flows = apps.iter().filter(|a| a.1.net > 0.0).map(|(k, a)| (k.clone(), a.net)).collect();
        hungriest(&apps.into_values().collect::<Vec<_>>(), n, By::Network)
    }

    fn programs(&mut self, by: By, gpu: &HashMap<u32, f32>, vram: &HashMap<u32, u64>) -> Vec<Process> {
        let now = Instant::now();
        // When the widget was closed (e.g. with no stats element on the bar), old deltas are stale.
        if self.top_at.is_some_and(|t| now.saturating_duration_since(t) > Duration::from_secs(5)) {
            self.clear_top();
        }
        let mut by_exe: HashMap<String, Process> = HashMap::new();
        let mut seen = HashMap::with_capacity(self.per_process.len());
        let mut flows = HashMap::new();
        let passed = self.top_at.map_or(0.0, |t| now.saturating_duration_since(t).as_secs_f64());
        let (_, total) = cpu_times();
        let dt = total.saturating_sub(self.process_total).max(1);
        let mut buf = [0u16; 1024];
        unsafe {
            let Ok(s) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return vec![] };
            let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut more = Process32FirstW(s, &mut e).is_ok();
            while more {
                let pid = e.th32ProcessID;
                let drawn = gpu.get(&pid).copied();
                let held = vram.get(&pid).copied();
                if by == By::Gpu && drawn.is_none() {
                    more = Process32NextW(s, &mut e).is_ok();
                    continue;
                }
                if let Some(p) = (pid > 4).then(|| OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()).flatten() {
                    let mut c = PROCESS_MEMORY_COUNTERS_EX::default();
                    let _ = GetProcessMemoryInfo(p, &mut c as *mut _ as _, size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32);
                    let (mut a, mut b, mut k, mut u) = Default::default();
                    let _ = GetProcessTimes(p, &mut a, &mut b, &mut k, &mut u);
                    let mut len = buf.len() as u32;
                    let exe = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).map(|_| String::from_utf16_lossy(&buf[..len as usize])).unwrap_or_default();
                    let moved = (by == By::Network).then(|| crate::traffic::moved(p)).flatten();
                    let _ = CloseHandle(p);
                    let (created, used) = (ft(a), ft(k) + ft(u));
                    let cpu = process_cpu(self.per_process.get(&pid).copied(), created, used, dt);
                    seen.insert(pid, (created, used));
                    if !exe.is_empty() {
                        let entry = by_exe.entry(exe).or_default();
                        entry.cpu += cpu;
                        entry.memory += c.PrivateUsage as u64;
                        entry.gpu += drawn.unwrap_or(0.0);
                        entry.vram += held.unwrap_or(0);
                        if let Some(bytes) = moved {
                            // As above: a number given again to a new process starts anew.
                            if let Some((_, was)) = self.per_flow.get(&pid).filter(|f| f.0 == created && passed > 0.0) {
                                entry.net += bytes.saturating_sub(*was) as f64 / passed;
                            }
                            flows.insert(pid, (created, bytes));
                        }
                    }
                } else if pid > 4 && (drawn.is_some() || held.is_some()) {
                    // Windows' own, such as the one that puts the desktop together, keep their path to themselves.
                    let len = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
                    let name = String::from_utf16_lossy(&e.szExeFile[..len]);
                    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
                    let entry = by_exe.entry(format!(r"{root}\System32\{name}")).or_default();
                    entry.gpu += drawn.unwrap_or(0.0);
                    entry.vram += held.unwrap_or(0);
                }
                more = Process32NextW(s, &mut e).is_ok();
            }
            let _ = CloseHandle(s);
        }
        self.per_process = seen;
        self.per_flow = flows;
        self.process_total = total;
        self.top_at = Some(now);
        by_exe.into_iter().map(|(exe, p)| Process { exe, gpu: p.gpu.min(1.0), ..p }).collect()
    }
}

fn hungriest(all: &[Process], n: usize, by: By) -> Vec<Process> {
    let mut out: Vec<&Process> = all.iter().filter(|p| (by != By::Vram || p.vram > 0) && (by != By::Network || p.net > 0.0 || p.today != (0, 0))).collect();
    match by {
        By::Memory => out.sort_by_key(|p| std::cmp::Reverse(p.memory)),
        By::Cpu => out.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then(b.memory.cmp(&a.memory))),
        By::Gpu => out.sort_by(|a, b| b.gpu.total_cmp(&a.gpu).then(b.memory.cmp(&a.memory))),
        By::Vram => out.sort_by_key(|p| std::cmp::Reverse(p.vram)),
        By::Disk => out.sort_by(|a, b| (b.disk.0 + b.disk.1).total_cmp(&(a.disk.0 + a.disk.1))),
        By::Network => {
            let today = |p: &Process| p.today.0 + p.today.1;
            out.sort_by(|a, b| b.net.total_cmp(&a.net).then(today(b).cmp(&today(a))));
        }
    }
    out.into_iter().take(n).cloned().collect()
}

/// Traffic comes in bursts; the list follows without jumping about. Next to nothing is nothing.
fn steady(was: f64, now: f64) -> f64 {
    let v = was * 0.6 + now * 0.4;
    if v < 60.0 {
        0.0
    } else {
        v
    }
}

/// `Intel(R) Core(TM) i7-14650HX` and `NVIDIA GeForce RTX 5070 Laptop GPU` as people write them.
pub(crate) fn plain_name(raw: &str) -> String {
    let raw = raw.replace("(R)", " ").replace("(TM)", " ").replace("(tm)", " ").replace("NVIDIA", "Nvidia");
    // The clock and the number of cores say nothing about which one it is.
    let raw = raw.split(" @ ").next().unwrap_or_default().replace('-', " ");
    let words: Vec<_> = raw.split_whitespace().collect();
    // `13th Gen Intel Core …`
    let from = if words.get(1) == Some(&"Gen") { 2 } else { 0 };
    let core = |w: &str| w.eq_ignore_ascii_case("processor") || w.eq_ignore_ascii_case("cpu") || w.ends_with("Core") && w.len() > 4;
    let mut out: Vec<_> = words[from.min(words.len())..].iter().copied().filter(|w| !core(w)).collect();
    if out.ends_with(&["Laptop", "GPU"]) {
        out.truncate(out.len() - 2);
    }
    out.join(" ")
}
/// What the processor is called, without the marks.
pub fn processor() -> Option<&'static str> {
    use windows::Win32::System::Registry::*;
    static NAME: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        let mut buf = [0u16; 256];
        let mut len = size_of_val(&buf) as u32;
        let key = w!(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0");
        let ok = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key, w!("ProcessorNameString"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut len)) };
        let text = String::from_utf16_lossy(&buf[..(len as usize / 2).min(buf.len())]);
        let name = plain_name(text.trim_end_matches('\0'));
        (ok.is_ok() && !name.is_empty()).then_some(name)
    })
    .as_deref()
}

fn process_cpu(old: Option<(u64, u64)>, created: u64, used: u64, dt: u64) -> f32 {
    match old {
        // Ignore a reused PID so a new process does not inherit an old one's CPU delta.
        Some((old_created, old_used)) if old_created == created && dt > 0 => used.saturating_sub(old_used) as f32 / dt as f32,
        _ => 0.0,
    }
}

/// The part of the time between two readings of (idle time, clock) that was not idle.
fn busy(was: (i64, i64), now: (i64, i64)) -> f32 {
    let (idle, time) = (now.0 - was.0, now.1 - was.1);
    if time <= 0 {
        return 0.0;
    }
    (1.0 - idle as f64 / time as f64).clamp(0.0, 1.0) as f32
}
/// Ask a drive something that needs no rights and does not wake it up.
fn ask<T: Default>(path: &str, code: u32) -> Option<T> {
    unsafe {
        let h = CreateFileW(&HSTRING::from(path), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, Default::default(), None).ok()?;
        let (mut out, mut n) = (T::default(), 0u32);
        let done = DeviceIoControl(h, code, None, 0, Some(&mut out as *mut T as _), size_of::<T>() as u32, Some(&mut n), None);
        let _ = CloseHandle(h);
        done.ok().map(|_| out)
    }
}
/// The number of the drive a letter is on. A volume over several drives has none.
fn drive(letter: char) -> Option<u32> {
    ask::<STORAGE_DEVICE_NUMBER>(&format!(r"\\.\{letter}:"), IOCTL_STORAGE_GET_DEVICE_NUMBER).map(|d| d.DeviceNumber)
}
fn drive_times(n: u32) -> Option<(i64, i64)> {
    ask::<DISK_PERFORMANCE>(&format!(r"\\.\PhysicalDrive{n}"), IOCTL_DISK_PERFORMANCE).map(|p| (p.IdleTime, p.QueryTime))
}

/// The bytes the built-in drives have read and written since the computer started.
pub fn moved() -> (u64, u64) {
    let numbers: std::collections::BTreeSet<u32> = fixed().into_iter().filter_map(drive).collect();
    let each = numbers.into_iter().filter_map(|n| ask::<DISK_PERFORMANCE>(&format!(r"\\.\PhysicalDrive{n}"), IOCTL_DISK_PERFORMANCE));
    each.fold((0, 0), |s, p| (s.0 + p.BytesRead as u64, s.1 + p.BytesWritten as u64))
}

/// The letters of the disks that are built in, or behave like it.
pub(crate) fn fixed() -> Vec<char> {
    const FIXED: u32 = 3;
    let mask = unsafe { GetLogicalDrives() };
    let letters = (0..26u32).filter(|i| mask & (1 << i) != 0).map(|i| (b'A' + i as u8) as char);
    letters.filter(|l| unsafe { GetDriveTypeW(&HSTRING::from(format!("{l}:\\"))) == FIXED }).collect()
}
pub fn disks() -> Vec<Disk> {
    fixed()
        .into_iter()
        .filter_map(|letter| unsafe {
            let root = HSTRING::from(format!("{letter}:\\"));
            let (mut free, mut total) = (0u64, 0u64);
            GetDiskFreeSpaceExW(&root, Some(&mut free), Some(&mut total), None).ok()?;
            let mut b = [0u16; 64];
            let _ = GetVolumeInformationW(&root, Some(&mut b), None, None, None, None);
            (total > 0).then(|| Disk { letter, label: crate::util::text(&b), free, total, busy: 0.0 })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn activity_is_the_time_not_idle() {
        assert_eq!(busy((0, 0), (75, 100)), 0.25);
        assert_eq!(busy((50, 100), (50, 200)), 1.0);
        // The two clocks are not read at the very same moment.
        assert_eq!(busy((0, 0), (101, 100)), 0.0);
        assert_eq!(busy((10, 100), (10, 100)), 0.0);
        // After a drive was taken out and another has its number.
        assert_eq!(busy((500, 900), (1, 2)), 0.0);
    }
    #[test]
    fn process_cpu_ignores_reused_pids_and_clears_state() {
        assert_eq!(process_cpu(None, 10, 50, 100), 0.0);
        assert_eq!(process_cpu(Some((10, 20)), 10, 45, 100), 0.25);
        assert_eq!(process_cpu(Some((10, 20)), 99, 45, 100), 0.0);
        let mut s = Sampler { process_total: 123, top_at: Some(Instant::now()), ..Default::default() };
        s.per_process.insert(42, (10, 20));
        s.clear_top();
        assert!(s.per_process.is_empty());
        assert_eq!(s.process_total, 0);
        assert!(s.top_at.is_none());
    }
    #[test]
    fn lists_go_by_what_they_are_about() {
        let one = |exe: &str, memory, vram| Process { exe: exe.into(), memory, vram, ..Default::default() };
        let all = [one("a", 5, 0), one("b", 3, 9), one("c", 4, 10)];
        let names = |by| hungriest(&all, 2, by).into_iter().map(|p| p.exe).collect::<String>();
        assert_eq!((names(By::Memory), names(By::Vram)), ("ac".into(), "cb".into()));
        // Only programs that have something on the card.
        assert_eq!(hungriest(&all, 9, By::Vram).len(), 2);
        // Traffic now comes before traffic earlier today, and nothing at all is left out.
        let one = |exe: &str, net, down| Process { exe: exe.into(), net, today: (down, 1), ..Default::default() };
        let all = [one("early", 0.0, 900), one("busy", 5000.0, 0), one("late", 0.0, 2000), Process { exe: "idle".into(), ..Default::default() }];
        let list: Vec<_> = hungriest(&all, 9, By::Network).into_iter().map(|p| p.exe).collect();
        assert_eq!(list, ["busy", "late", "early"]);
        assert_eq!((steady(0.0, 100.0), steady(1000.0, 1000.0)), (0.0, 1000.0));
    }
    #[test]
    fn sample_skips_disks_and_clears_drive_history_when_unused() {
        let mut s = Sampler::default();
        s.drives.insert(0, (10, 20));
        let out = s.sample(false, false);
        assert!(out.disks.is_empty());
        assert!(s.drives.is_empty());
    }
}
#[cfg(test)]
mod name_tests {
    #[test]
    fn hardware_is_called_what_people_call_it() {
        for (raw, name) in [
            ("Intel(R) Core(TM) i7-14650HX", "Intel Core i7 14650HX"),
            ("13th Gen Intel(R) Core(TM) i5-13600K @ 3.50GHz", "Intel Core i5 13600K"),
            ("AMD Ryzen 7 5800X 8-Core Processor", "AMD Ryzen 7 5800X 8 Core"),
            ("NVIDIA GeForce RTX 5070 Laptop GPU", "Nvidia GeForce RTX 5070"),
            ("Intel(R) UHD Graphics", "Intel UHD Graphics"),
            ("", ""),
        ] {
            assert_eq!(super::plain_name(raw), name);
        }
    }
}
