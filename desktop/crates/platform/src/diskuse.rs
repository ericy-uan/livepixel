//! Which programs keep the drives at work. Windows gives the exact list to administrators only. Everybody can read how
//! much each program has asked for so far, but that includes what came out of memory and what went to other programs.
//! What the drives themselves have moved is exact. So their traffic is shared out among those who asked for it.
use std::collections::HashMap;
use std::ffi::c_void;
use std::time::Instant;
use windows::core::PWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::*;

#[link(name = "ntdll", kind = "raw-dylib")]
extern "system" {
    fn NtQuerySystemInformation(class: i32, out: *mut c_void, size: u32, got: *mut u32) -> i32;
}
struct Asked {
    pid: u32,
    created: u64,
    name: String,
    read: u64,
    write: u64,
}
fn number<const N: usize>(b: &[u8], at: usize) -> Option<[u8; N]> {
    b.get(at..at + N)?.try_into().ok()
}
/// One entry of the list of processes, and how far it is to the next one.
fn entry(b: &[u8], at: usize, start: u64) -> Option<(Asked, usize)> {
    let long = |o: usize| number(b, at + o).map(u64::from_le_bytes);
    let next = u32::from_le_bytes(number(b, at)?) as usize;
    let len = u16::from_le_bytes(number(b, at + 0x38)?) as usize;
    let from = long(0x40)?.checked_sub(start).map(|o| o as usize);
    let name = from.and_then(|o| b.get(o..o + len)).map(|n| String::from_utf16_lossy(&n.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect::<Vec<_>>()));
    Some((Asked { pid: long(0x50)? as u32, created: long(0x20)?, name: name.unwrap_or_default(), read: long(0xE8)?, write: long(0xF0)? }, next))
}
/// Every process there is, those of Windows too.
fn asked(buf: &mut Vec<u8>) -> Vec<Asked> {
    const PROCESSES: i32 = 5;
    const TOO_SMALL: i32 = 0xC0000004u32 as i32;
    let mut got = 0u32;
    for _ in 0..4 {
        let r = unsafe { NtQuerySystemInformation(PROCESSES, buf.as_mut_ptr().cast(), buf.len() as u32, &mut got) };
        if r == TOO_SMALL {
            buf.resize(got as usize + (256 << 10), 0);
            continue;
        }
        if r != 0 {
            return vec![];
        }
        let b = &buf[..(got as usize).min(buf.len())];
        let (mut at, mut out) = (0, vec![]);
        while let Some((e, next)) = entry(b, at, b.as_ptr() as u64) {
            out.push(e);
            if next == 0 {
                break;
            }
            at += next;
        }
        return out;
    }
    vec![]
}
fn path(pid: u32) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let done = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(p);
        done.ok()?;
    }
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

/// Give everyone what they ask for, but all together no more than there is. The small ones are served first.
fn share(there: f64, wants: &[f64]) -> Vec<f64> {
    let mut order: Vec<usize> = (0..wants.len()).collect();
    order.sort_by(|a, b| wants[*a].total_cmp(&wants[*b]));
    let mut out = vec![0.0; wants.len()];
    let mut left = there.max(0.0);
    for (n, i) in order.iter().enumerate() {
        out[*i] = wants[*i].min(left / (wants.len() - n) as f64);
        left -= out[*i];
    }
    out
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct App {
    /// What it reads and what the drives read, over the last few seconds.
    reads: f64,
    drives: f64,
    /// The part of its reading that can be from a drive.
    real: Option<f64>,
    /// Saved, but not on the drive yet as far as is known.
    waiting: f64,
    /// Bytes per second, calmed.
    read: f64,
    write: f64,
}
impl App {
    /// Take note of what it asked for. Returns what of it can have been read from a drive, and be written to one.
    fn asks(&mut self, read: f64, write: f64, drives: f64) -> (f64, f64) {
        self.reads = self.reads * 0.6 + read;
        self.drives = self.drives * 0.6 + drives;
        if self.reads > 0.0 {
            // Whoever reads more than the drives do reads from memory, and is not trusted again at once.
            let now = (self.drives / self.reads).min(1.0);
            let was = self.real.unwrap_or(now);
            self.real = Some(if now < was { now } else { was + (now - was) * 0.02 });
        }
        // Windows writes a moment later. What has not come by then went elsewhere.
        self.waiting = self.waiting * 0.85 + write;
        (read * self.real.unwrap_or(1.0), self.waiting)
    }
    fn gets(&mut self, read: f64, write: f64, seconds: f64) {
        self.waiting -= write;
        self.read = calm(self.read, read / seconds);
        self.write = calm(self.write, write / seconds);
    }
}
/// The list follows without jumping about. Next to nothing is nothing.
fn calm(was: f64, now: f64) -> f64 {
    let v = was * 0.6 + now * 0.4;
    if v < 1000.0 {
        0.0
    } else {
        v
    }
}

/// An app, the program it is known by, and the bytes per second it reads and writes.
#[derive(Clone, Debug, PartialEq)]
pub struct Use {
    pub exe: String,
    pub read: f64,
    pub write: f64,
}
/// One process as last seen: when it was made, what it had read and written, its app and its program.
type Seen = (u64, u64, u64, String, String);
#[derive(Default)]
pub struct Sampler {
    buf: Vec<u8>,
    seen: HashMap<u32, Seen>,
    /// The bytes all drives had read and written.
    drives: Option<(u64, u64, Instant)>,
    apps: HashMap<String, App>,
}
impl Sampler {
    /// `drives` are the bytes all drives have read and written so far.
    pub fn look(&mut self, drives: (u64, u64)) -> Vec<Use> {
        let now = Instant::now();
        let was = self.drives.replace((drives.0, drives.1, now));
        let mut seen = HashMap::with_capacity(self.seen.len());
        let mut wants: HashMap<String, (f64, f64)> = HashMap::new();
        let mut faces: HashMap<String, (u64, String)> = HashMap::new();
        // Windows itself has the first numbers.
        for p in asked(&mut self.buf).into_iter().filter(|p| p.pid > 4) {
            let old = self.seen.remove(&p.pid).filter(|s| s.0 == p.created);
            let (r, w) = old.as_ref().map_or((0, 0), |s| (p.read.saturating_sub(s.1), p.write.saturating_sub(s.2)));
            let (key, exe) = old.map(|s| (s.3, s.4)).unwrap_or_else(|| {
                let exe = path(p.pid).unwrap_or_else(|| {
                    // Windows' own keep their path to themselves.
                    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
                    format!(r"{root}\System32\{}", p.name)
                });
                (crate::traffic::key(&exe), exe)
            });
            let a = wants.entry(key.clone()).or_default();
            (a.0, a.1) = (a.0 + r as f64, a.1 + w as f64);
            let f = faces.entry(key.clone()).or_insert_with(|| (0, exe.clone()));
            if p.read + p.write > f.0 {
                *f = (p.read + p.write, exe.clone());
            }
            seen.insert(p.pid, (p.created, p.read, p.write, key, exe));
        }
        self.seen = seen;
        let Some((r0, w0, at)) = was else { return vec![] };
        let seconds = (now - at).as_secs_f64().max(0.001);
        let moved = (drives.0.saturating_sub(r0) as f64, drives.1.saturating_sub(w0) as f64);
        self.settle(&wants, moved, seconds);
        self.apps.retain(|k, _| faces.contains_key(k));
        self.apps.iter().filter(|a| a.1.read + a.1.write > 0.0).map(|(k, a)| Use { exe: faces[k].1.clone(), read: a.read, write: a.write }).collect()
    }
    fn settle(&mut self, wants: &HashMap<String, (f64, f64)>, moved: (f64, f64), seconds: f64) {
        for k in wants.keys() {
            self.apps.entry(k.clone()).or_default();
        }
        let (mut reads, mut writes) = (vec![], vec![]);
        let mut apps: Vec<_> = self.apps.iter_mut().collect();
        for (k, a) in &mut apps {
            let (r, w) = wants.get(*k).copied().unwrap_or_default();
            let (r, w) = a.asks(r, w, moved.0);
            reads.push(r);
            writes.push(w);
        }
        let got = share(moved.0, &reads).into_iter().zip(share(moved.1, &writes));
        for ((_, a), (r, w)) in apps.into_iter().zip(got) {
            a.gets(r, w, seconds);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const MB: f64 = 1e6;
    fn run(s: &mut Sampler, seconds: usize, wants: &[(&str, f64, f64)], moved: (f64, f64)) {
        let wants = wants.iter().map(|w| (w.0.to_string(), (w.1 * MB, w.2 * MB))).collect();
        for _ in 0..seconds {
            s.settle(&wants, (moved.0 * MB, moved.1 * MB), 1.0);
        }
    }
    fn speed(s: &Sampler, app: &str) -> (f64, f64) {
        let a = s.apps[app];
        ((a.read / MB * 10.0).round() / 10.0, (a.write / MB * 10.0).round() / 10.0)
    }
    #[test]
    fn nobody_gets_more_than_asked_or_there_is() {
        assert_eq!(share(10.0, &[2.0, 100.0, 3.0]), [2.0, 5.0, 3.0]);
        assert_eq!(share(3.0, &[5.0, 5.0, 5.0]), [1.0, 1.0, 1.0]);
        assert_eq!(share(100.0, &[1.0, 2.0]), [1.0, 2.0]);
        assert_eq!(share(5.0, &[]), [0.0; 0]);
    }
    #[test]
    fn reading_from_memory_is_not_disk_activity() {
        let mut s = Sampler::default();
        run(&mut s, 10, &[("sync", 285.0, 0.0), ("game", 0.0, 0.0)], (0.2, 0.0));
        assert!(speed(&s, "sync").0 <= 0.2);
        // Now another one really reads. The first does not get a share of that.
        run(&mut s, 10, &[("sync", 285.0, 0.0), ("game", 400.0, 0.0)], (400.0, 0.0));
        let (sync, game) = (speed(&s, "sync").0, speed(&s, "game").0);
        assert!(game > 330.0 && sync < 60.0, "{game} {sync}");
    }
    #[test]
    fn what_is_saved_counts_when_it_reaches_the_drive() {
        let mut s = Sampler::default();
        run(&mut s, 1, &[("editor", 0.0, 128.0)], (0.0, 0.0));
        assert_eq!(speed(&s, "editor").1, 0.0);
        run(&mut s, 2, &[("editor", 0.0, 0.0)], (0.0, 45.0));
        assert!(speed(&s, "editor").1 > 25.0);
        // What Windows writes for itself afterwards is not put down to it.
        run(&mut s, 40, &[("editor", 0.0, 0.0)], (0.0, 45.0));
        assert_eq!(speed(&s, "editor").1, 0.0);
    }
    #[test]
    #[ignore = "Works the drive for some seconds and prints the list"]
    fn live_disk_use() {
        use std::io::{Read, Write};
        use std::time::Duration;
        let file = std::env::temp_dir().join("livepixel-disk-test.bin");
        let mut s = Sampler::default();
        let me = || std::env::current_exe().unwrap().file_stem().unwrap().to_string_lossy().into_owned();
        let mut step = |name: &str, work: &mut dyn FnMut()| {
            let t = Instant::now();
            work();
            std::thread::sleep(Duration::from_millis(1000).saturating_sub(t.elapsed()));
            let before = s.drives;
            let mut list = s.look(crate::stats::moved());
            let d = s.drives.unwrap();
            let b = before.unwrap_or(d);
            list.sort_by(|a, b| (b.read + b.write).total_cmp(&(a.read + a.write)));
            let show = |u: &Use| format!("{} {:.1}/{:.1}", crate::util::file_stem(&u.exe), u.read / MB, u.write / MB);
            let mine = list.iter().find(|u| u.exe.contains(&me())).map(show);
            println!("{name}: drives {:.1}/{:.1} MB | me {mine:?} | {:?} | {:.1} ms", (d.0 - b.0) as f64 / MB, (d.1 - b.1) as f64 / MB, list.iter().take(5).map(show).collect::<Vec<_>>(), t.elapsed().as_secs_f64() * 1e3 - 1000.0);
        };
        let block = vec![7u8; 4 << 20];
        for _ in 0..3 {
            step("quiet", &mut || {});
        }
        for _ in 0..4 {
            step("saving 80 MB each second", &mut || {
                let mut f = std::fs::File::create(&file).unwrap();
                (0..20).for_each(|_| f.write_all(&block).unwrap());
                f.sync_all().unwrap();
            });
        }
        for _ in 0..4 {
            step("reading 800 MB from memory", &mut || {
                let mut b = block.clone();
                for _ in 0..10 {
                    let mut f = std::fs::File::open(&file).unwrap();
                    while f.read(&mut b).unwrap() > 0 {}
                }
            });
        }
        let _ = std::fs::remove_file(&file);
    }
}
