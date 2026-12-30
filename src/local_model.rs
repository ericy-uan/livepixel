//! The Start window and each in-flight request hold a lease. Listing installed
//! models, opening Settings, or reading an old conversation never acquires one.
use super::{check_model, choose, connect, metadata, request, Cancel, Part, Role, Said, CONTEXT};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex, Weak, atomic::{AtomicBool, AtomicU8, Ordering::SeqCst}};
use std::time::Duration;
use windows::Win32::{
    Foundation::CloseHandle,
    System::{Diagnostics::ToolHelp::*, Threading::*},
};

// Also bounds retention if Windows kills the shell before it can release a lease.
pub(super) const KEEP_ALIVE: &str = "60s";
const CHECK: Duration = Duration::from_millis(65);
static POOL: Mutex<Vec<Weak<Load>>> = Mutex::new(Vec::new());
// Serialize load and release for the same Ollama server, never on a UI thread.
static TRANSITION: Mutex<()> = Mutex::new(());

#[derive(Default)]
struct Load {
    model: String,
    size: u64,
    percent: AtomicU8,
    owned: AtomicBool,
    ready: Mutex<Option<Said<()>>>,
}

pub struct Lease(Arc<Load>);

fn resident(model: &str) -> bool {
    metadata("/api/ps", None).ok().is_some_and(|v| {
        v["models"].as_array().is_some_and(|rows| rows.iter().any(|m| m["name"] == model))
    })
}

impl Lease {
    pub(super) fn acquire(model: &str, tags: &Value) -> Said<Self> {
        let size = tags["models"].as_array().and_then(|list| list.iter().find(|m| m["name"] == model))
            .and_then(|m| m["size"].as_u64()).unwrap_or(0);
        let entry = {
            let mut pool = POOL.lock().unwrap();
            pool.retain(|w| w.strong_count() > 0);
            let existing = pool.iter().filter_map(Weak::upgrade).find(|e| e.model == model);
            if let Some(e) = existing {
                drop(pool);
                // The server can evict a model while Start is idle. Recheck on send.
                if e.ready.lock().unwrap().is_none() || resident(model) {
                    return Ok(Self(e));
                }
                let mut status = e.ready.lock().unwrap();
                if status.take().is_none() {
                    drop(status);
                    return Ok(Self(e));
                }
                e.percent.store(0, SeqCst);
                drop(status);
                e
            } else {
                let mut load = Load::default();
                load.model = model.to_owned();
                load.size = size;
                let e = Arc::new(load);
                pool.push(Arc::downgrade(&e));
                e
            }
        };
        let worker = entry.clone();
        std::thread::Builder::new().name("LivePixel model".into()).spawn(move || {
            let result = worker.load();
            *worker.ready.lock().unwrap() = Some(result);
        }).map_err(|_| "Could not start the model loader.")?;
        Ok(Self(entry))
    }

    pub(super) fn wait(&self, cancel: &Cancel, mut emit: impl FnMut(Part)) -> Said<()> {
        let mut last = None;
        loop {
            if cancel.stopped() { return Ok(()) }
            let ready = self.0.ready.lock().unwrap().clone();
            if let Some(result) = ready {
                result?;
                if last.is_some() { emit(Part::Loading(100)); }
                return Ok(());
            }
            let percent = self.0.percent.load(SeqCst);
            if last != Some(percent) {
                last = Some(percent);
                emit(Part::Loading(percent));
            }
            std::thread::sleep(CHECK);
        }
    }
}

impl Load {
    fn load(self: &Arc<Self>) -> Said<()> {
        let _gate = TRANSITION.lock().unwrap();
        if Arc::strong_count(self) == 1 || resident(&self.model) { return Ok(()) }
        self.owned.store(true, SeqCst);
        let before = runners();
        let body = json!({"model":self.model,"messages":[],"stream":false,"keep_alive":KEEP_ALIVE,
                          "options":{"num_ctx":CONTEXT}});
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new().name("LivePixel preload".into()).spawn(move || {
            let _ = tx.send(metadata("/api/chat", Some(&body)));
        }).map_err(|_| "Could not contact the model loader.")?;
        loop {
            match rx.recv_timeout(CHECK) {
                Ok(result) => {
                    let reply = result?;
                    if reply["done"] != true || reply["done_reason"] == "unload" {
                        return Err("Ollama did not finish loading the model.".into());
                    }
                    return Ok(());
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    if let Some(bytes) = new_runner_bytes(&before) {
                        self.percent.fetch_max(estimate(bytes, self.size), SeqCst);
                    }
                }
                Err(_) => return Err("Ollama stopped while loading the model.".into()),
            }
        }
    }
}

impl Drop for Load {
    fn drop(&mut self) {
        if !self.owned.load(SeqCst) { return }
        let model = self.model.clone();
        let _ = std::thread::Builder::new().name("LivePixel unload".into()).spawn(move || {
            let _gate = TRANSITION.lock().unwrap();
            // A quick reopen can take ownership before the release reaches Ollama.
            let next = POOL.lock().unwrap().iter().filter_map(Weak::upgrade).find(|e| e.model == model);
            if let Some(e) = next {
                e.owned.store(true, SeqCst);
                return;
            }
            if let Ok(s) = connect() {
                let body = json!({"model":model,"messages":[],"stream":false,"keep_alive":0});
                let _ = request(s, "/api/chat", Some(&body));
            }
        });
    }
}

// Keep the opening work off the compositor. The weak pointer makes a quick
// dismissal harmless even when Ollama hasn't finished starting yet.
#[allow(dead_code)] // Only Start preloads. Conversations loads on explicit send.
pub struct StartSession {
    #[allow(dead_code)]
    pub role: Role,
    _lease: Arc<Mutex<Option<Lease>>>,
}
impl StartSession {
    #[allow(dead_code)]
    pub fn open(wanted: String, role: Role) -> Self {
        let lease = Arc::new(Mutex::new(None));
        let window = Arc::downgrade(&lease);
        let _ = std::thread::Builder::new().name("LivePixel Start model".into()).spawn(move || {
            let Ok(tags) = metadata("/api/tags", None) else { return };
            let Ok(model) = choose(&tags, &wanted, role) else { return };
            if check_model(&model).is_err() { return }
            if let Some(active) = window.upgrade() {
                *active.lock().unwrap() = Lease::acquire(&model, &tags).ok();
            }
        });
        Self { role, _lease: lease }
    }
}

// Ollama confirms readiness but doesn't publish intermediate fractions.
// Use bytes read by a new local loader, never a timer. Caches and additional
// runtime files make this an approximation. Reserve the last part for startup.
fn estimate(bytes: u64, size: u64) -> u8 {
    if size == 0 { return 0 }
    (bytes.saturating_mul(90) / size).min(96) as u8
}
fn runners() -> Vec<u32> {
    let mut ids = Vec::new();
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return ids };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut e).is_ok();
        while more {
            let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..n]);
            if name.eq_ignore_ascii_case("llama-server.exe") || name.eq_ignore_ascii_case("ollama_llama_server.exe") {
                ids.push(e.th32ProcessID);
            }
            more = Process32NextW(snapshot, &mut e).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    ids
}
fn new_runner_bytes(before: &[u32]) -> Option<u64> {
    let mut new = runners().into_iter().filter(|id| !before.contains(id)).filter(|id| {
        livepixel_platform::util::process_path(*id).is_some_and(|path| path.to_ascii_lowercase().contains(r"\ollama\"))
    });
    let pid = new.next()?;
    if new.next().is_some() { return None }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut io = IO_COUNTERS::default();
        let result = GetProcessIoCounters(handle, &mut io);
        let _ = CloseHandle(handle);
        result.ok().map(|_| io.ReadTransferCount)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_confirmed_readiness_can_report_100() {
        for (read, size, expected) in [(0, 0, 0), (50, 100, 45), (100, 100, 90), (150, 100, 96), (u64::MAX, 3, 96)] {
            assert_eq!(estimate(read, size), expected);
        }
        let lease = Lease(Arc::new(Load::default()));
        lease.0.percent.store(51, SeqCst);
        let mut seen = Vec::new();
        lease.wait(&Cancel::default(), |p| {
            if let Part::Loading(progress) = p {
                seen.push(progress);
                *lease.0.ready.lock().unwrap() = Some(Ok(()));
            }
        }).unwrap();
        assert_eq!(seen, [51, 100]);
    }
    #[test]
    fn cancellation_and_load_failure_never_look_ready() {
        let lease = Lease(Arc::new(Load::default()));
        let c = Cancel::default();
        c.stop();
        lease.wait(&c, |_| panic!()).unwrap();
        *lease.0.ready.lock().unwrap() = Some(Err("out of memory".into()));
        assert_eq!(lease.wait(&Cancel::default(), |_| panic!()).unwrap_err(), "out of memory");
    }
}
