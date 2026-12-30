//! The runner that comes with Ollama, started for text alone.
//!
//! Ollama also loads and warms up the parts of a model that see and hear, which Start never uses, and
//! reads the weights with one thread. With the same weights and the same answers this needs half the time
//! from memory and less than half from the disk. Whatever is missing or goes wrong here, `None` leaves
//! the work to Ollama.
use super::super::{chat_request, request_with, Said, CONTEXT, GONE, RECOMMENDED, ROLE};
use serde_json::{json, Value};
use std::fs::File;
use std::io::{BufReader, Read};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::os::windows::{fs::FileExt, io::{AsRawHandle, FromRawHandle, OwnedHandle}, process::CommandExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering::SeqCst}, Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::{Foundation::HANDLE, System::{JobObjects::*, Threading::{GetProcessIoCounters, WaitForSingleObject, IO_COUNTERS}}};

/// What the model takes on the graphics card, with some room. With less free the runner has to fit it in.
const ROOM: u64 = 4_600 << 20;
const PATIENCE: Duration = Duration::from_secs(90);
/// The one before may still be giving back its memory.
static LAST: Mutex<Option<Child>> = Mutex::new(None);
/// Failures in a row. An update of Ollama can bring a runner that wants to be started or asked in another
/// way. After two everything is left to Ollama, until LivePixel starts again.
static FAILURES: AtomicU8 = AtomicU8::new(0);

pub struct Runner {
    child: Mutex<Option<Child>>,
    port: u16,
    key: String,
    /// Ends the runner if LivePixel is ended.
    _job: OwnedHandle,
}

/// A file in Ollama's store, named after its content.
fn blob(p: &Path) -> bool {
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let sum = name.strip_prefix("sha256-").unwrap_or_default();
    p.is_absolute() && sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit())
}
/// The weights, and the small model that drafts for them. The part for pictures and sound is another FROM.
fn files(info: &Value) -> Option<(PathBuf, Option<PathBuf>)> {
    let text = info["modelfile"].as_str()?;
    let find = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)).map(|p| PathBuf::from(p.trim().trim_matches('"'))).filter(|p| blob(p));
    Some((find("FROM ")?, find("DRAFT ")))
}

fn job(child: &Child) -> Option<OwnedHandle> {
    unsafe {
        let job = OwnedHandle::from_raw_handle(CreateJobObjectW(None, None).ok()?.0);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let h = HANDLE(job.as_raw_handle());
        SetInformationJobObject(h, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size_of_val(&limits) as u32).ok()?;
        AssignProcessToJobObject(h, HANDLE(child.as_raw_handle())).ok()?;
        Some(job)
    }
}

/// Ends when it is dropped.
struct Ahead(Arc<AtomicBool>);
impl Drop for Ahead {
    fn drop(&mut self) {
        self.0.store(true, SeqCst);
    }
}
/// Have Windows fetch the file with several threads, ahead of the one thread of the runner.
fn read_ahead(path: PathBuf) -> Ahead {
    const PART: u64 = 8 << 20;
    let ahead = Ahead(Default::default());
    let over = ahead.0.clone();
    let _ = std::thread::Builder::new().name("LivePixel read ahead".into()).spawn(move || {
        let Ok(file) = File::open(&path) else { return };
        let len = file.metadata().map_or(0, |m| m.len());
        let mut some = vec![0; PART as usize];
        // Faster than most disks: it is in memory already.
        let quick = |at: &u64| {
            let t = Instant::now();
            file.seek_read(&mut some, len / 4 * at).is_ok() && t.elapsed() < Duration::from_millis(3)
        };
        if [1, 2, 3].iter().all(quick) {
            return;
        }
        let next = AtomicU64::new(0);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    // Windows lets one read at a time through an open file, so everyone opens it.
                    let Ok(file) = File::open(&path) else { return };
                    let mut part = vec![0; PART as usize];
                    while !over.load(SeqCst) {
                        let at = next.fetch_add(PART, SeqCst);
                        if at >= len || file.seek_read(&mut part, at).is_err() {
                            break;
                        }
                    }
                });
            }
        });
    });
    ahead
}

/// Wait until the one before has given back its memory.
pub fn settle() {
    // Whoever closes Start must not wait for this, so nothing is locked meanwhile.
    let old = LAST.lock().unwrap().take();
    if let Some(old) = old {
        unsafe { WaitForSingleObject(HANDLE(old.as_raw_handle()), 5000) };
    }
}

impl Runner {
    /// Ready to answer, or `None`. `wanted` is asked all the time, `read` hears how many bytes were read, of how many.
    pub fn start(model: &str, info: &Value, wanted: impl Fn() -> bool, read: impl FnMut(u64, u64)) -> Option<Self> {
        // Its answers and plans were compared with those through Ollama. Other models were not.
        if model != RECOMMENDED {
            return None;
        }
        // To compare the two.
        #[cfg(test)]
        if std::env::var_os("LIVEPIXEL_OLLAMA_ONLY").is_some() {
            return None;
        }
        let base = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"Programs\Ollama\lib\ollama");
        Self::start_from(&base, files(info)?, wanted, read)
    }
    fn start_from(base: &Path, (weights, draft): (PathBuf, Option<PathBuf>), wanted: impl Fn() -> bool, mut read: impl FnMut(u64, u64)) -> Option<Self> {
        if FAILURES.load(SeqCst) > 1 {
            return None;
        }
        let (exe, cuda) = (base.join("llama-server.exe"), base.join("cuda_v13"));
        let driver = PathBuf::from(std::env::var_os("SystemRoot")?).join(r"System32\nvcuda.dll");
        if ![&exe, &cuda.join("ggml-cuda.dll"), &driver, &weights].iter().all(|p| p.is_file()) {
            return None;
        }
        let size = weights.metadata().map_or(0, |m| m.len());
        let _ahead = read_ahead(weights.clone());
        settle();
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).ok()?.local_addr().ok()?.port();
        let key = format!("{:032x}", windows::core::GUID::new().ok()?.to_u128());
        let mut path = std::ffi::OsString::from(format!("{};{};", cuda.display(), base.display()));
        path.push(std::env::var_os("PATH").unwrap_or_default());
        let mut run = Command::new(&exe);
        run.arg("--model").arg(&weights)
            .args(["--host", "127.0.0.1", "--port", &port.to_string(), "--offline", "--no-webui", "--no-mmproj", "--no-warmup", "--no-slots"])
            .args(["--parallel", "1", "--ctx-size", &CONTEXT.to_string(), "--load-mode", "none", "--flash-attn", "on", "--cache-ram", "0"]);
        if let Some(draft) = draft.filter(|d| d.is_file()) {
            run.args(["--spec-type", "draft-mtp", "--spec-draft-n-max", "3", "--spec-draft-model"]).arg(draft);
        }
        // To measure what fits takes the runner another half a second.
        run.args(if livepixel_platform::gpu::free().is_some_and(|b| b > ROOM) { ["--fit", "off", "--gpu-layers", "all"].as_slice() } else { &["--fit", "on"] });
        const NO_WINDOW: u32 = 0x0800_0000;
        let child = run.env("PATH", path).env("GGML_BACKEND_PATH", cuda.join("ggml-cuda.dll")).env("LLAMA_API_KEY", &key)
            .current_dir(base).creation_flags(NO_WINDOW)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()?;
        let Some(job) = job(&child) else {
            let mut child = child;
            let _ = child.kill();
            return None;
        };
        let runner = Self { child: Mutex::new(Some(child)), port, key, _job: job };
        let since = Instant::now();
        let ready = loop {
            if !wanted() || !runner.alive() || since.elapsed() > PATIENCE {
                break false;
            }
            read(runner.bytes(), size);
            // Until everything is loaded it answers with an error.
            if runner.connect().is_ok_and(|s| request_with(s, "/health", None, &runner.key).is_ok()) {
                break true;
            }
            std::thread::sleep(Duration::from_millis(30));
        };
        if !ready && wanted() {
            runner.failed(true);
        }
        ready.then_some(runner)
    }
    /// If it could not do its work this time.
    pub fn failed(&self, yes: bool) {
        if yes { FAILURES.fetch_add(1, SeqCst); } else { FAILURES.store(0, SeqCst); }
    }
    pub fn stop(&self) {
        if let Some(mut c) = self.child.lock().unwrap().take() {
            let _ = c.kill();
            *LAST.lock().unwrap() = Some(c);
        }
    }
    pub fn alive(&self) -> bool {
        self.child.lock().unwrap().as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }
    fn bytes(&self) -> u64 {
        let mut io = IO_COUNTERS::default();
        let child = self.child.lock().unwrap();
        let ok = child.as_ref().is_some_and(|c| unsafe { GetProcessIoCounters(HANDLE(c.as_raw_handle()), &mut io) }.is_ok());
        if ok { io.ReadTransferCount } else { 0 }
    }
    pub fn connect(&self) -> std::io::Result<TcpStream> {
        TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)), Duration::from_millis(600))
    }
    /// Ask over a connection to it. Every line that comes back is for `reply`.
    pub fn ask(&self, s: TcpStream, ask: &Value) -> Said<BufReader<TcpStream>> {
        let chat = question(ask);
        if !ask["format"].is_object() {
            return request_with(s, "/v1/chat/completions", Some(&chat), &self.key);
        }
        // Asked for JSON as a chat, it lets the model spread it over many lines. That takes twice the
        // tokens and makes worse plans. So it only writes out the chat, and the form is asked for plainly.
        request_with(s, "/completion", Some(&form(&self.written(&chat)?, ask)), &self.key)
    }
    /// Something it knows without the model.
    fn look_up(&self, path: &str, body: &Value) -> Said<Value> {
        let r = request_with(self.connect().map_err(|_| GONE)?, path, Some(body), &self.key)?;
        serde_json::from_reader(r.take(4 << 20)).map_err(|_| GONE.into())
    }
    /// The chat as the model reads it.
    fn written(&self, chat: &Value) -> Said<String> {
        Ok(self.look_up("/apply-template", chat)?["prompt"].as_str().ok_or(GONE)?.into())
    }
    fn count(&self, ask: &Value) -> Said<usize> {
        let text = self.written(&question(ask))?;
        let v = self.look_up("/tokenize", &json!({"content": text, "add_special": true, "parse_special": true}))?;
        Ok(v["tokens"].as_array().ok_or(GONE)?.len())
    }
    /// Leave out the oldest part of what the model cannot hold together with its answer. Ollama does the same,
    /// and the runner by itself would answer nothing. `false` if nothing was left out.
    pub fn shorten(&self, ask: &mut Value) -> bool {
        let mut shorter = false;
        while self.count(ask).is_ok_and(|n| n > room(ask)) && forget(ask) {
            shorter = true;
        }
        shorter
    }
    /// Go through the instructions that every question begins with, so that the first one need not wait for it.
    pub fn prime(&self) {
        let mut ask = chat_request(RECOMMENDED, vec![json!({"role": "system", "content": ROLE}), json!({"role": "user", "content": "."})]);
        ask["options"]["num_predict"] = json!(1);
        if let Ok(s) = self.connect() {
            if let Ok(mut r) = self.ask(s, &ask) {
                let _ = std::io::copy(&mut r, &mut std::io::sink());
            }
        }
    }
}
impl Drop for Runner {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Tokens the model has for the conversation, besides its answer.
fn room(ask: &Value) -> usize {
    (CONTEXT as usize).saturating_sub(ask["options"]["num_predict"].as_u64().unwrap_or(0) as usize)
}
/// If it may be too much for the model. To count takes a moment, and a token has at least two bytes in
/// nearly every text. Long numbers have more tokens, and the runner turns them down if they are too many.
pub fn long(ask: &Value) -> bool {
    ask["messages"].as_array().is_some_and(|all| all.iter().map(|m| m["content"].as_str().map_or(0, str::len)).sum::<usize>() > 2 * room(ask))
}
/// Leave out the oldest question with its answer, but neither the instructions nor what is asked now.
fn forget(ask: &mut Value) -> bool {
    let Some(all) = ask["messages"].as_array_mut() else { return false };
    let from = all.iter().take_while(|m| m["role"] == "system").count();
    let last = all.len().saturating_sub(1);
    if from >= last {
        return false;
    }
    let to = (from + 1..last).find(|&i| all[i]["role"] == "user").unwrap_or(last);
    all.drain(from..to);
    true
}
/// What is asked of Ollama, as the runner itself wants to hear it.
fn question(ask: &Value) -> Value {
    let o = &ask["options"];
    let mut q = json!({
        "messages": ask["messages"], "stream": true, "stream_options": {"include_usage": true}, "max_tokens": o["num_predict"],
        "temperature": o["temperature"], "presence_penalty": o["presence_penalty"], "chat_template_kwargs": {"enable_thinking": false},
    });
    if ask["logprobs"] == true {
        q["logprobs"] = json!(true);
        q["top_logprobs"] = json!(1);
    }
    q
}
/// The same for a reply of a given form.
fn form(prompt: &str, ask: &Value) -> Value {
    let o = &ask["options"];
    json!({"prompt": prompt, "json_schema": ask["format"], "stream": true, "return_tokens": true,
        "n_predict": o["num_predict"], "temperature": o["temperature"], "presence_penalty": o["presence_penalty"]})
}
/// One line of its answer, as Ollama would have said it.
pub fn reply(line: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(line.trim().strip_prefix("data:")?.trim_start()).ok()?;
    if !v["error"].is_null() {
        return Some(json!({"error": v["error"]["message"].as_str().unwrap_or("The model stopped.")}));
    }
    let ns = json!((v["timings"]["predicted_ms"].as_f64().unwrap_or(0.0) * 1e6) as u64);
    if v["content"].is_string() {
        return Some(json!({"message": {"content": v["content"]}, "logprobs": v["tokens"], "done": v["stop"] == true, "eval_count": v["tokens_predicted"], "eval_duration": ns}));
    }
    let c = &v["choices"][0];
    let mut out = json!({"message": {"content": c["delta"]["content"].as_str().unwrap_or_default()}, "logprobs": c["logprobs"]["content"], "done": false});
    if v["usage"].is_object() {
        out["done"] = json!(true);
        out["eval_count"] = v["usage"]["completion_tokens"].clone();
        out["eval_duration"] = ns;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_files_from_the_store_are_loaded() {
        let (a, b, c) = ("a".repeat(64), "b".repeat(64), "c".repeat(64));
        let info = json!({"modelfile": format!("# made by ollama\nFROM C:\\m\\blobs\\sha256-{a}\r\nDRAFT C:\\m\\blobs\\sha256-{b}\nFROM C:\\m\\blobs\\sha256-{c}\nTEMPLATE x")});
        let (weights, draft) = files(&info).unwrap();
        assert!(weights.ends_with(format!("sha256-{a}")) && draft.unwrap().ends_with(format!("sha256-{b}")));
        for bad in ["FROM gemma4:e4b", "FROM C:\\x\\model.gguf", "FROM sha256-aa", "TEMPLATE x", ""] {
            assert!(files(&json!({"modelfile": bad})).is_none(), "{bad}");
        }
        assert!(Runner::start("another:7b", &info, || true, |_, _| {}).is_none());
        assert!(Runner::start(RECOMMENDED, &info, || true, |_, _| {}).is_none(), "missing files are left to Ollama");
    }
    #[test]
    fn a_runner_that_does_not_start_is_tried_twice() {
        // Any program that ends at once, as the runner does if it does not know an argument.
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let base = std::env::temp_dir().join(format!("livepixel-runner-{}", std::process::id()));
        std::fs::create_dir_all(base.join("cuda_v13")).unwrap();
        std::fs::copy(system.join("where.exe"), base.join("llama-server.exe")).unwrap();
        std::fs::write(base.join(r"cuda_v13\ggml-cuda.dll"), "").unwrap();
        std::fs::write(base.join("weights"), "x").unwrap();
        let start = |wanted: bool| {
            assert!(Runner::start_from(&base, (base.join("weights"), None), || wanted, |_, _| {}).is_none());
            settle();
            FAILURES.load(SeqCst)
        };
        let seen = [start(false), start(true), start(true), start(true)];
        FAILURES.store(0, SeqCst);
        std::fs::remove_dir_all(&base).unwrap();
        // Without a graphics card for it nothing is started at all.
        let card = system.join("nvcuda.dll").is_file();
        assert_eq!(seen, if card { [0, 1, 2, 2] } else { [0; 4] });
    }
    #[test]
    fn the_oldest_part_of_a_long_conversation_goes_first() {
        let say = |role: &str, text: &str| json!({"role": role, "content": text});
        let left = |ask: &Value| ask["messages"].as_array().unwrap().iter().map(|m| m["content"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        let mut ask = json!({"messages": [say("system", "s"), say("user", "1"), say("assistant", "one"), say("user", "2"), say("user", "3"), say("assistant", "three"), say("user", "now")]});
        for wanted in [["s", "2", "3", "three", "now"].as_slice(), &["s", "3", "three", "now"], &["s", "now"]] {
            assert!(forget(&mut ask));
            assert_eq!(left(&ask), wanted);
        }
        assert!(!forget(&mut ask) && left(&ask) == ["s", "now"]);
        assert!(!forget(&mut json!({"messages": []})) && !forget(&mut json!({})));
        let of = |n: usize| json!({"messages": [say("system", "s"), say("user", &"x".repeat(n))], "options": {"num_predict": 192}});
        assert!(!long(&of(15_999)) && long(&of(16_000)));
    }
    #[test]
    fn the_same_question_and_answer_as_with_ollama() {
        let mut ask = chat_request(RECOMMENDED, vec![json!({"role": "user", "content": "hi"})]);
        ask["format"] = json!({"type": "object"});
        let q = question(&ask);
        assert_eq!((&q["max_tokens"], &q["temperature"]), (&ask["options"]["num_predict"], &ask["options"]["temperature"]));
        assert_eq!(q["chat_template_kwargs"]["enable_thinking"], false);
        let f = form("<|turn>user\nhi", &ask);
        assert_eq!((&f["json_schema"], &f["n_predict"], &f["prompt"]), (&ask["format"], &ask["options"]["num_predict"], &json!("<|turn>user\nhi")));
        let v = reply("data: {\"choices\":[{\"delta\":{\"content\":\"Par\"},\"logprobs\":{\"content\":[{},{}]}}]}\r\n").unwrap();
        assert_eq!((v["message"]["content"].as_str(), v["logprobs"].as_array().unwrap().len(), &v["done"]), (Some("Par"), 2, &json!(false)));
        let v = reply("data: {\"choices\":[],\"usage\":{\"completion_tokens\":7},\"timings\":{\"predicted_ms\":50.5}}").unwrap();
        assert_eq!((&v["done"], &v["eval_count"], &v["eval_duration"]), (&json!(true), &json!(7), &json!(50_500_000)));
        let v = reply("data: {\"content\":\"{\",\"tokens\":[5],\"stop\":false}").unwrap();
        assert_eq!((v["message"]["content"].as_str(), v["logprobs"].as_array().unwrap().len(), &v["done"]), (Some("{"), 1, &json!(false)));
        let v = reply("data: {\"content\":\"\",\"tokens\":[],\"stop\":true,\"tokens_predicted\":61,\"timings\":{\"predicted_ms\":2}}").unwrap();
        assert_eq!((&v["done"], &v["eval_count"], &v["eval_duration"]), (&json!(true), &json!(61), &json!(2_000_000)));
        assert_eq!(reply("data: {\"error\":{\"message\":\"too long\"}}").unwrap()["error"], "too long");
        assert!(reply("data: [DONE]").is_none() && reply("").is_none() && reply(": ping").is_none());
    }
}
