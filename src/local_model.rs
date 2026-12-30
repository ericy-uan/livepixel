//! The Start window and each in-flight request hold a lease. Listing installed
//! models, opening Settings, or reading an old conversation never acquires one.
#[path = "text_runner.rs"]
pub(super) mod text_runner;
use super::{check_model, choose, connect, metadata, request, Cancel, Part, Said, CONTEXT};
use serde_json::{json, Value};
use std::sync::{Arc, Condvar, Mutex, Weak, atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering::SeqCst}};
use std::time::Duration;
use text_runner::Runner;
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
    /// Told as soon as it is.
    done: Condvar,
    /// How many questions wait for it.
    waiting: AtomicUsize,
    /// Loaded without Ollama.
    runner: Mutex<Option<Arc<Runner>>>,
}

pub struct Lease(Arc<Load>);

fn resident(model: &str) -> bool {
    metadata("/api/ps", None).ok().is_some_and(|v| {
        v["models"].as_array().is_some_and(|rows| rows.iter().any(|m| m["name"] == model))
    })
}

impl Lease {
    pub(super) fn runner(&self) -> Option<Arc<Runner>> {
        self.0.runner.lock().unwrap().clone()
    }
    /// `info`: what Ollama says about the model.
    pub(super) fn acquire(model: &str, tags: &Value, info: Value) -> Said<Self> {
        let size = tags["models"].as_array().and_then(|list| list.iter().find(|m| m["name"] == model))
            .and_then(|m| m["size"].as_u64()).unwrap_or(0);
        let entry = {
            let mut pool = POOL.lock().unwrap();
            pool.retain(|w| w.strong_count() > 0);
            let existing = pool.iter().filter_map(Weak::upgrade).find(|e| e.model == model);
            if let Some(e) = existing {
                drop(pool);
                // The server can evict a model while Start is idle. Recheck on send.
                if e.ready.lock().unwrap().is_none() || e.there() {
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
        entry.clone().begin(info)?;
        Ok(Self(entry))
    }
    /// This runner cannot answer, so have Ollama load the model.
    pub(super) fn without(&self, runner: &Arc<Runner>) -> Said<()> {
        // Another question may have noticed it first.
        if !self.runner().is_some_and(|r| Arc::ptr_eq(&r, runner)) {
            return Ok(());
        }
        // One lock at a time: `acquire` looks at both.
        *self.0.ready.lock().unwrap() = None;
        *self.0.runner.lock().unwrap() = None;
        self.0.percent.store(0, SeqCst);
        runner.stop();
        // With nothing known about the files, no other runner is started.
        self.0.clone().begin(Value::Null)
    }

    pub(super) fn wait(&self, cancel: &Cancel, mut emit: impl FnMut(Part)) -> Said<()> {
        struct Waiting<'a>(&'a AtomicUsize);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, SeqCst);
            }
        }
        self.0.waiting.fetch_add(1, SeqCst);
        let _waiting = Waiting(&self.0.waiting);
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
            let _ = self.0.done.wait_timeout_while(self.0.ready.lock().unwrap(), CHECK, |r| r.is_none());
        }
    }
}

impl Load {
    fn begin(self: Arc<Self>, info: Value) -> Said<()> {
        std::thread::Builder::new().name("LivePixel model".into()).spawn(move || {
            let result = self.load(&info);
            *self.ready.lock().unwrap() = Some(result);
            self.done.notify_all();
            // A question that waits already goes through the instructions itself.
            let runner = self.runner.lock().unwrap().clone();
            if let Some(r) = runner.filter(|_| self.waiting.load(SeqCst) == 0 && Arc::strong_count(&self) > 1) {
                r.prime();
            }
        }).map(|_| ()).map_err(|_| "Could not start the model loader.".into())
    }
    /// Still in memory. A runner can end and Ollama can let go of a model while Start is idle.
    fn there(&self) -> bool {
        match &*self.runner.lock().unwrap() {
            Some(r) => r.alive(),
            None => resident(&self.model),
        }
    }
    fn load(self: &Arc<Self>, info: &Value) -> Said<()> {
        let _gate = TRANSITION.lock().unwrap();
        if Arc::strong_count(self) == 1 || resident(&self.model) { return Ok(()) }
        // An old one that ended by itself is gone by now.
        *self.runner.lock().unwrap() = None;
        let wanted = || Arc::strong_count(self) > 1;
        if let Some(r) = Runner::start(&self.model, info, wanted, |bytes, size| { self.percent.fetch_max(estimate(bytes, size), SeqCst); }) {
            *self.runner.lock().unwrap() = Some(Arc::new(r));
            return Ok(());
        }
        if !wanted() { return Ok(()) }
        // Ollama looks how much graphics memory is free. A runner that has just ended may still have some.
        text_runner::settle();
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
    _lease: Arc<Mutex<Option<Lease>>>,
}
impl StartSession {
    #[allow(dead_code)]
    pub fn open(wanted: String) -> Self {
        let lease = Arc::new(Mutex::new(None));
        let window = Arc::downgrade(&lease);
        let _ = std::thread::Builder::new().name("LivePixel Start model".into()).spawn(move || {
            let Ok(tags) = metadata("/api/tags", None) else { return };
            let Ok(model) = choose(&tags, &wanted) else { return };
            let Ok(info) = check_model(&model) else { return };
            if let Some(active) = window.upgrade() {
                *active.lock().unwrap() = Lease::acquire(&model, &tags, info).ok();
            }
        });
        Self { _lease: lease }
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
    /// Run alone with --ignored --nocapture on an idle machine. Start and send
    /// almost together to expose the cold path, then send with the same lease.
    /// Never save a conversation or use the desktop agent.
    #[test]
    #[ignore = "starts the installed Gemma model and measures two local answers"]
    fn profile_start_to_first_word() {
        use super::super::{answer, Chat, Timing, RECOMMENDED};
        use std::time::Instant;
        let before = runners();
        assert!(!resident(RECOMMENDED) && before.is_empty(), "close other model sessions first");
        let start = Instant::now();
        let window = StartSession::open(String::new());
        let probe = std::thread::spawn(move || {
            while start.elapsed() < Duration::from_secs(60) {
                if new_runner_bytes(&before).is_some_and(|n| n > 0) {
                    return Some(start.elapsed().as_millis());
                }
                std::thread::sleep(Duration::from_millis(12));
            }
            None
        });
        for phase in ["cold", "warm"] {
            let since = if phase == "cold" { start } else { Instant::now() };
            let (_, messages) = Chat::default().ask("What is the capital of France? Give just its name.");
            let mut ready = None;
            let mut text = String::new();
            let mut stats = Timing::default();
            let mut updates = Vec::new();
            answer(&Cancel::default(), "", messages, false, since, |p| match p {
                Part::Model(m) => assert_eq!(m, RECOMMENDED),
                Part::Text(t) => text.push_str(&t),
                Part::Measured(t) => stats = t,
                Part::Loading(100) => ready = Some(since.elapsed().as_millis()),
                Part::Loading(n) => updates.push(n),
                _ => {}
            }).unwrap();
            println!("{phase} ready_ms={ready:?} first_ms={:?} complete_ms={} progress={updates:?} tokens={:?}",
                     stats.first_ms, since.elapsed().as_millis(), stats.tokens);
            assert!(text.contains("Paris") && stats.first_ms.is_some() && stats.tokens.is_some());
            assert!(updates.windows(2).all(|p| p[0] <= p[1]));
            if phase == "warm" { assert!(updates.is_empty()); }
        }
        println!("first observed model process I/O at {:?} ms", probe.join().unwrap());
        drop(window);
        let closed = Instant::now();
        while !runners().is_empty() || resident(RECOMMENDED) {
            assert!(closed.elapsed() < Duration::from_secs(15), "model remained after close");
            std::thread::sleep(CHECK);
        }
        println!("released in {} ms", closed.elapsed().as_millis());
    }
    /// Run alone with --ignored --nocapture on an idle machine, as the one above.
    #[test]
    #[ignore = "starts the installed Gemma model twice, with the runner and then with Ollama"]
    fn long_conversations_and_a_lost_runner_still_get_an_answer() {
        use super::super::{answer, Chat, Exchange, RECOMMENDED, TOO_LONG};
        use std::time::Instant;
        assert!(!resident(RECOMMENDED) && runners().is_empty(), "close other model sessions first");
        let window = StartSession::open(String::new());
        let hear = |chat: &mut Chat, question: &str| {
            let (mut text, mut loading) = (String::new(), 0);
            let since = Instant::now();
            let (_, messages) = chat.ask(question);
            let r = answer(&Cancel::default(), "", messages, false, since, |p| match p {
                Part::Text(t) => text.push_str(&t),
                Part::Loading(_) => loading += 1,
                _ => {}
            });
            println!("{:5} ms, {loading} times loading, {r:?}: {}", since.elapsed().as_millis(), text.chars().take(120).collect::<String>());
            r.map(|_| (text, loading > 0))
        };
        // Nobody can hold all of this.
        let mut talk = Chat::default();
        for word in ["apple", "bridge", "candle", "dragon", "engine", "forest", "guitar"] {
            let answer = format!("Noted: {word}. {}", "The river runs from the hills past the old mill to the harbour. ".repeat(110));
            talk.exchanges.push(Exchange { question: format!("My code word is {word}."), answer, ..Default::default() });
        }
        let (text, _) = hear(&mut talk, "Which code words did I tell you? List them, nothing else.").unwrap();
        assert!(!text.contains("apple") && text.contains("engine") && text.contains("guitar"));
        // More tokens than their length lets expect.
        let mut talk = Chat::default();
        for word in ["apple", "bridge", "candle", "dragon", "engine", "forest", "guitar"] {
            talk.exchanges.push(Exchange { question: format!("My code word is {word}."), answer: format!("Noted: {word}. {}", "4817209365".repeat(180)), ..Default::default() });
        }
        let (text, _) = hear(&mut talk, "Which code words did I tell you? List them, nothing else.").unwrap();
        assert!(!text.contains("apple") && text.contains("guitar"));
        assert_eq!(hear(&mut Chat::default(), &"The river runs to the harbour. ".repeat(1500)).unwrap_err(), TOO_LONG);
        let lease = POOL.lock().unwrap().iter().find_map(Weak::upgrade).map(Lease).unwrap();
        let runner = lease.runner().expect("the runner was not used");
        assert!(runner.alive());
        // It ends while a question is on its way.
        runner.stop();
        lease.0.runner.lock().unwrap().replace(runner);
        let asked = super::super::converse(&Cancel::default(), &lease, super::super::chat_request(RECOMMENDED, Chat::default().ask("What is the capital of France?").1), Instant::now(), |_| {});
        assert!(asked.is_ok() && lease.runner().is_none() && resident(RECOMMENDED));
        let (text, loading) = hear(&mut Chat::default(), "What is the capital of France? Give just its name.").unwrap();
        assert!(text.contains("Paris") && !loading);
        drop((window, lease));
        let closed = Instant::now();
        while resident(RECOMMENDED) {
            assert!(closed.elapsed() < Duration::from_secs(15), "model remained after close");
            std::thread::sleep(CHECK);
        }
    }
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
