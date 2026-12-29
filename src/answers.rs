//! Answers in Start from a model that runs on this computer, through Ollama. Only the loopback
//! address is ever used, and models that Ollama would hand on to a server are refused.
#[path = "conversation_store.rs"]
pub mod history;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::os::windows::process::CommandExt;
use std::sync::{atomic::{AtomicBool, AtomicU64, Ordering::SeqCst}, mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

const PORT: u16 = 11434;
const RECOMMENDED: &str = "qwen3.5:4b";
const ROLE: &str = "You answer inside a small Start menu on Windows. If the text is a word or term, define it. If it is a question, answer it. \
Begin with the answer itself. Use plain text without Markdown and at most 120 words unless asked for more. Answer in the language of the question. \
You have no internet access. Say so when something recent matters, and say when you are not sure. \
For arithmetic, use the previous numeric result for follow-up calculations. Double-check basic sums.";
/// How much of the conversation the model gets to see again.
const REMEMBERED: usize = 8;

/// First displayed token includes model load, prompt evaluation and transport.
/// Generation speed is calculated from the runner's token count and nanoseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Timing {
    pub first_ms: Option<u64>,
    pub tokens_per_second: Option<f64>,
}
impl Timing {
    fn finish(&mut self, v: &Value) {
        if let (Some(count), Some(duration)) = (v["eval_count"].as_u64(), v["eval_duration"].as_u64()) {
            if count > 0 && duration > 0 {
                self.tokens_per_second = Some(count as f64 * 1e9 / duration as f64);
            }
        }
    }
    pub fn label(self, waiting: bool) -> String {
        let speed = match self.tokens_per_second {
            Some(tps) => format!("{tps:.1} tokens/s"),
            None if waiting => "Generating…".into(),
            None => "— tokens/s".into(),
        };
        let first = match self.first_ms {
            Some(ms) if ms >= 1000 => format!("{:.2} s", ms as f64 / 1000.0),
            Some(ms) => format!("{ms} ms"),
            None => "—".into(),
        };
        format!("{speed}   ·   First token {first}")
    }
}

/// One question and what came of it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Exchange {
    pub question: String,
    pub answer: String,
    pub failed: Option<String>,
    pub timing: Timing,
    pub model: String,
}
#[derive(Clone, Debug, Default)]
pub struct Chat {
    pub id: String,
    pub cancel: Cancel,
    save: Option<mpsc::Sender<()>>,
    /// The conversation is what Start shows.
    pub open: bool,
    pub exchanges: Vec<Exchange>,
    /// The last question is still being typed: it was asked because the typing paused.
    pub provisional: bool,
    /// The number of the answer that is on its way.
    pub waiting: Option<u64>,
}
pub enum Part {
    Text(String),
    Measured(Timing),
    Done,
    Failed(String),
}
/// Only the newest question may answer in the active view.
static NEXT: AtomicU64 = AtomicU64::new(0);

impl Chat {
    /// A hidden Start window retains no message text. Explicitly submitted
    /// answers continue in the worker and can be opened from LivePixel.
    pub fn leave(&mut self) {
        self.accept();
        *self = Self::default();
    }
    pub fn accept(&mut self) -> bool {
        if let Some(tx) = self.save.take() {
            let _ = tx.send(());
        }
        std::mem::take(&mut self.provisional)
    }
    pub fn generation(&mut self, model: String, messages: Vec<Value>) -> Generation {
        if self.id.is_empty() {
            self.id = history::new_id();
        }
        let provisional = self.provisional.then(|| {
            let (tx, rx) = mpsc::channel();
            self.save = Some(tx);
            rx
        });
        let first = self.exchanges.len() == 1 || !self.exchanges.iter().rev().skip(1).any(|e| e.failed.is_none() && e.timing.tokens_per_second.is_some());
        Generation {
            id: self.id.clone(),
            first,
            model,
            messages,
            provisional,
            cancel: self.cancel.clone(),
            since: Instant::now(),
        }
    }
    /// Ask, and return the number the answer will have with what the model should see.
    pub fn ask(&mut self, question: &str, provisional: bool) -> (u64, Vec<Value>) {
        self.exchanges.push(Exchange { question: question.into(), ..Default::default() });
        if self.exchanges.len() > 40 {
            self.exchanges.remove(0);
        }
        self.cancel = Cancel::default();
        let n = NEXT.fetch_add(1, SeqCst) + 1;
        (self.open, self.provisional, self.waiting) = (true, provisional, Some(n));
        let mut seen = vec![json!({"role": "system", "content": ROLE})];
        let from = self.exchanges.len().saturating_sub(REMEMBERED);
        for e in &self.exchanges[from..] {
            // A question without an answer would confuse the model, except for the last.
            let last = std::ptr::eq(e, self.exchanges.last().unwrap());
            if last || !e.answer.is_empty() {
                seen.push(json!({"role": "user", "content": e.question}));
            }
            if !e.answer.is_empty() {
                seen.push(json!({"role": "assistant", "content": e.answer}));
            }
        }
        (n, seen)
    }
    /// The text goes on, so what was asked too early never happened.
    pub fn retract(&mut self) {
        if std::mem::take(&mut self.provisional) {
            self.save.take();
            self.exchanges.pop();
            self.open = false;
            self.stop();
        }
    }
    pub fn stop(&mut self) {
        if self.waiting.take().is_some() {
            self.cancel.stop();
        }
    }
    /// True if it changed anything.
    pub fn hear(&mut self, n: u64, part: Part) -> bool {
        if self.waiting != Some(n) {
            return false;
        }
        let Some(e) = self.exchanges.last_mut() else { return false };
        match part {
            Part::Text(t) => e.answer.push_str(&t),
            Part::Measured(m) => e.timing = m,
            Part::Done => {
                self.waiting = None;
                if shown(&e.answer).is_empty() {
                    e.failed = Some("The model returned no answer.".into());
                }
            }
            Part::Failed(why) => {
                self.waiting = None;
                e.failed = Some(why);
            }
        }
        true
    }
}
/// The answer without what a model thinks aloud and without Markdown signs.
pub fn shown(s: &str) -> String {
    let s = match (s.find("<think>"), s.find("</think>")) {
        (_, Some(end)) => &s[end + 8..],
        (Some(_), None) => "",
        _ => s,
    };
    let mut out = String::new();
    for l in s.trim().lines() {
        let l = l.trim_end();
        let l = l.strip_prefix("```").map_or(l, |_| "");
        let l = if l.starts_with('#') { l.trim_start_matches('#').trim_start() } else { l };
        out.push_str(&match l.trim_start().strip_prefix("* ") {
            Some(item) => format!("• {item}"),
            None => l.to_string(),
        });
        out.push('\n');
    }
    out.replace("**", "").replace('`', "").trim().to_string()
}

/// One request can be cancelled without invalidating an accepted answer that
/// is still being saved after Start closed.
#[derive(Clone, Default, Debug)]
pub struct Cancel {
    stopped: Arc<AtomicBool>,
    socket: Arc<Mutex<Option<TcpStream>>>,
}
impl Cancel {
    pub fn stop(&self) {
        self.stopped.store(true, SeqCst);
        if let Some(s) = self.socket.lock().unwrap().take() {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    }
    fn stopped(&self) -> bool {
        self.stopped.load(SeqCst)
    }
}

/// The UI may disappear before the final token. The worker owns the pending
/// answer and records it independently once the search text has been accepted.
pub struct Generation {
    id: String,
    first: bool,
    model: String,
    messages: Vec<Value>,
    cancel: Cancel,
    provisional: Option<mpsc::Receiver<()>>,
    since: Instant,
}
impl Generation {
    pub fn run(self, mut emit: impl FnMut(Part)) {
        let mut turn = Exchange {
            question: self.messages.last().and_then(|v| v["content"].as_str()).unwrap_or_default().into(),
            model: self.model.clone(),
            ..Default::default()
        };
        let reply = answer(&self.cancel, &self.model, self.messages, self.since, |part| {
            match &part {
                Part::Text(t) => turn.answer.push_str(t),
                Part::Measured(t) => turn.timing = *t,
                _ => {}
            }
            emit(part);
        });
        if self.cancel.stopped() {
            return;
        }
        if let Err(e) = reply {
            emit(Part::Failed(e));
            return;
        }
        if shown(&turn.answer).is_empty() {
            emit(Part::Failed("The model returned no answer.".into()));
            return;
        }
        // A paused search may be the first letters of an app. Don't save it
        // when typing continues. Enter or leaving the answered view accepts it.
        if let Some(rx) = &self.provisional {
            emit(Part::Done);
            if rx.recv().is_err() || self.cancel.stopped() {
                return;
            }
        }
        let saved = history::Store::local().and_then(|store| store.append(&self.id, &turn, self.first));
        if saved.is_err() {
            emit(Part::Failed("Answer received, but LivePixel could not save the conversation.".into()));
        } else if self.provisional.is_none() {
            emit(Part::Done);
        }
    }
}
type Said<T> = Result<T, String>;
const GONE: &str = "Ollama stopped before the answer was complete.";

fn connect() -> std::io::Result<TcpStream> {
    TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, PORT)), Duration::from_millis(600))
}
/// Ollama may be installed without running.
fn wake() -> Said<TcpStream> {
    if let Ok(s) = connect() {
        return Ok(s);
    }
    const NO_WINDOW: u32 = 0x0800_0000;
    // Only where its installer puts it, or a file of that name in the search path would do.
    let local = std::env::var_os("LOCALAPPDATA").map(|d| std::path::PathBuf::from(d).join(r"Programs\Ollama\ollama.exe"));
    let Some(exe) = local.filter(|p| p.exists()) else {
        return Err(format!("Install Ollama from ollama.com, then run: ollama pull {RECOMMENDED}"));
    };
    std::process::Command::new(exe)
        .arg("serve")
        .env("OLLAMA_HOST", format!("127.0.0.1:{PORT}"))
        .env("OLLAMA_NO_CLOUD", "1")
        .env("OLLAMA_NUM_PARALLEL", "1")
        .env("OLLAMA_CONTEXT_LENGTH", "4096")
        .creation_flags(NO_WINDOW)
        .spawn()
        .map_err(|_| "Ollama could not be started.")?;
    let since = Instant::now();
    while since.elapsed() < Duration::from_secs(12) {
        std::thread::sleep(Duration::from_millis(250));
        if let Ok(s) = connect() {
            return Ok(s);
        }
    }
    Err("Ollama did not start in time. Try again in a moment.".into())
}
/// HTTP/1.0, so the answer comes as it is and ends with the connection.
fn request(mut s: TcpStream, path: &str, body: Option<&Value>) -> Said<BufReader<TcpStream>> {
    let gone = |_| GONE.to_string();
    // Loading a big model takes a while before the first word.
    s.set_read_timeout(Some(Duration::from_secs(180))).map_err(gone)?;
    let body = body.map(Value::to_string);
    let head = match &body {
        Some(b) => format!("POST {path} HTTP/1.0\r\nHost: 127.0.0.1:{PORT}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", b.len()),
        None => format!("GET {path} HTTP/1.0\r\nHost: 127.0.0.1:{PORT}\r\n\r\n"),
    };
    s.write_all(head.as_bytes()).and_then(|_| s.write_all(body.unwrap_or_default().as_bytes())).map_err(gone)?;
    let mut r = BufReader::new(s);
    let mut line = String::new();
    r.read_line(&mut line).map_err(gone)?;
    let ok = line.split_whitespace().nth(1) == Some("200");
    loop {
        line.clear();
        if r.read_line(&mut line).map_err(gone)? == 0 || line.trim().is_empty() {
            break;
        }
    }
    if ok {
        return Ok(r);
    }
    let mut why = String::new();
    let _ = r.take(4096).read_to_string(&mut why);
    let why = serde_json::from_str::<Value>(&why).ok().and_then(|v| v["error"].as_str().map(str::to_string));
    Err(why.unwrap_or("Ollama refused the question.".into()))
}
fn runs_here(model: &Value) -> bool {
    ["remote_host", "remote_model"].iter().all(|&k| model[k].is_null() || model[k] == "")
}
/// The model to use out of what is installed. Never one that runs somewhere else.
fn choose(list: &Value, wanted: &str) -> Said<String> {
    let wanted = wanted.trim();
    let name = |m: &Value| m["name"].as_str().unwrap_or_default().to_string();
    let here = |m: &&Value| {
        let n = name(m);
        !n.is_empty() && !n.to_ascii_lowercase().ends_with("cloud") && runs_here(m)
    };
    let all = list["models"].as_array().cloned().unwrap_or_default();
    if !wanted.is_empty() {
        let Some(m) = all.iter().find(|m| name(m) == wanted || name(m).strip_suffix(":latest") == Some(wanted)) else {
            return Err(format!("{wanted} is not installed. Run: ollama pull {wanted}"));
        };
        return if here(&m) { Ok(name(m)) } else { Err(format!("{wanted} does not run on this computer. Choose a local model in LivePixel Settings.")) };
    }
    all.iter()
        .filter(here)
        .map(name)
        .find(|n| !["embed", "bge-", "minilm", "rerank"].iter().any(|w| n.contains(w)))
        .ok_or_else(|| format!("No local model is installed. Run: ollama pull {RECOMMENDED}"))
}
fn chat_request(model: &str, messages: Vec<Value>) -> Value {
    let mut ask = json!({"model": model, "messages": messages, "stream": true, "keep_alive": "5m", "options": {"num_predict": 900}});
    if model.starts_with("qwen3.5:") {
        // Start needs the first visible word quickly. Bound the cache on laptop GPUs.
        ask["think"] = json!(false);
        ask["options"] = json!({"num_ctx": 4096, "num_predict": 640, "temperature": 0.0, "presence_penalty": 0.0});
    }
    ask
}
fn metadata(path: &str, body: Option<&Value>) -> Said<Value> {
    let r = request(wake()?, path, body)?;
    serde_json::from_reader(r.take(4 << 20)).map_err(|_| "Could not read the local model details from Ollama.".into())
}
fn answer(cancel: &Cancel, wanted: &str, messages: Vec<Value>, since: Instant, mut emit: impl FnMut(Part)) -> Said<()> {
    let model = choose(&metadata("/api/tags", None)?, wanted)?;
    // Check the resolved model too. A local-looking alias can refer to a cloud model.
    let info = metadata("/api/show", Some(&json!({"model": model})))?;
    if !info.is_object() || !runs_here(&info) {
        return Err(format!("Choose a local model in LivePixel Settings. {model} cannot run locally."));
    }
    if info["capabilities"].as_array().is_some_and(|caps| !caps.iter().any(|s| s == "completion")) {
        return Err(format!("{model} cannot answer questions. Choose a chat model in LivePixel Settings."));
    }
    if cancel.stopped() {
        return Ok(());
    }
    let ask = chat_request(&model, messages);
    let mut timing = Timing::default();
    let stream = wake()?;
    *cancel.socket.lock().unwrap() = Some(stream.try_clone().map_err(|_| GONE)?);
    struct Reset<'a>(&'a Cancel);
    impl Drop for Reset<'_> {
        fn drop(&mut self) {
            self.0.socket.lock().unwrap().take();
        }
    }
    let _reset = Reset(cancel);
    if cancel.stopped() {
        return Ok(());
    }
    let mut r = request(stream, "/api/chat", Some(&ask))?;
    let mut line = String::new();
    loop {
        // Closing the connection is how Ollama learns that nobody listens any more.
        if cancel.stopped() {
            return Ok(());
        }
        line.clear();
        if r.read_line(&mut line).map_err(|_| GONE)? == 0 {
            return Err(GONE.into());
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        if let Some(e) = v["error"].as_str() {
            return Err(e.into());
        }
        if let Some(t) = v["message"]["content"].as_str().filter(|t| !t.is_empty()) {
            if timing.first_ms.is_none() && !t.trim().is_empty() {
                timing.first_ms = Some(since.elapsed().as_millis() as u64);
                emit(Part::Measured(timing));
            }
            emit(Part::Text(t.into()));
        }
        if v["done"] == true {
            timing.finish(&v);
            emit(Part::Measured(timing));
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn follow_ups_carry_the_conversation() {
        let mut c = Chat::default();
        let (n, seen) = c.ask("entropy", false);
        assert_eq!(seen.len(), 2);
        assert!(c.hear(n, Part::Text("Disorder".into())) && c.hear(n, Part::Done));
        let (m, seen) = c.ask("in information theory?", false);
        let said: Vec<_> = seen.iter().map(|v| v["content"].as_str().unwrap()).collect();
        assert_eq!(said[1..], ["entropy", "Disorder", "in information theory?"]);
        assert!(!c.hear(n, Part::Text("late".into())), "an old answer is not mixed in");
        assert!(c.hear(m, Part::Failed("no".into())) && c.waiting.is_none());
        assert_eq!(c.exchanges.len(), 2);
    }
    #[test]
    fn typing_on_takes_an_early_question_back() {
        let mut c = Chat::default();
        c.ask("mito", true);
        c.retract();
        assert!(c.exchanges.is_empty() && !c.open && c.waiting.is_none());
        c.ask("mitochondria", false);
        c.retract();
        assert_eq!(c.exchanges.len(), 1);
    }
    #[test]
    fn a_new_start_is_empty_and_never_inherits_a_closed_conversation() {
        let mut c = Chat::default();
        let (n, messages) = c.ask("Tell me something", true);
        let first = c.generation(RECOMMENDED.into(), messages);
        let id = c.id.clone();
        c.leave();
        assert!(first.provisional.unwrap().recv().is_ok());
        assert!(!c.hear(n, Part::Text("after close".into())));
        assert!(!c.open && c.exchanges.is_empty() && c.waiting.is_none() && c.id.is_empty());
        let (_, messages) = c.ask("Next question", false);
        assert_eq!(messages.len(), 2);
        let second = c.generation(RECOMMENDED.into(), messages);
        assert_ne!(id, second.id);
        assert!(second.first);
    }
    #[test]
    fn a_retracted_search_is_never_archived() {
        let mut c = Chat::default();
        let (_, messages) = c.ask("note", true);
        let job = c.generation(RECOMMENDED.into(), messages);
        c.retract();
        assert!(job.provisional.unwrap().recv().is_err());
        assert!(job.cancel.stopped());
    }
    #[test]
    fn nothing_leaves_the_computer() {
        let list = json!({"models": [{"name": "gpt-oss:120b-cloud"}, {"name": "big:latest", "remote_host": "https://ollama.com"}, {"name": "nomic-embed-text:latest"}, {"name": "llama3.2:latest"}]});
        assert_eq!(choose(&list, "").unwrap(), "llama3.2:latest");
        assert_eq!(choose(&list, "llama3.2").unwrap(), "llama3.2:latest");
        for bad in ["big", "gpt-oss:120b-cloud", "missing"] {
            assert!(choose(&list, bad).is_err());
        }
        assert!(choose(&json!({"models": []}), "").is_err());
    }
    #[test]
    fn start_gives_qwen_a_small_context_and_skips_thinking() {
        let ask = chat_request(RECOMMENDED, vec![json!({"role":"user","content":"你好"})]);
        assert_eq!(ask["think"], false);
        assert_eq!(ask["stream"], true);
        assert_eq!(ask["options"]["num_ctx"], 4096);
        assert_eq!(ask["messages"][0]["content"], "你好");
        assert!(chat_request("llama3.2:latest", vec![]).get("think").is_none());
        assert!(!runs_here(&json!({"remote_model":"some-remote-model"})));
        assert!(choose(&json!({"models":[{"name":"test:CLOUD"}]}), "").is_err());
    }
    #[test]
    #[ignore = "needs the installed Ollama and qwen3.5:4b on this PC"]
    fn installed_model_answers_in_start() {
        let mut chat = Chat::default();
        for (question, expected) in [("What is 17 times 13? Give only the number.", "221"), ("Now add 9. Give only the number.", "230"), ("法国的首都是哪里？只写城市名。", "巴黎")] {
            let (n, messages) = chat.ask(question, false);
            let since = Instant::now();
            let mut first = None;
            answer(&chat.cancel.clone(), RECOMMENDED, messages, since, |part| {
                if matches!(part, Part::Text(_)) {
                    first.get_or_insert_with(|| since.elapsed());
                }
                assert!(chat.hear(n, part));
            }).unwrap();
            assert!(chat.hear(n, Part::Done));
            let turn = chat.exchanges.last().unwrap();
            let got = shown(&turn.answer);
            assert!(turn.timing.first_ms.is_some() && turn.timing.tokens_per_second.is_some());
            eprintln!("{}", turn.timing.label(false));
            eprintln!("First text {first:?}, total {:?}, answer {got}", since.elapsed());
            assert!(got.contains(expected), "expected {expected}, got {got}");
        }
    }
    #[test]
    fn timing_uses_the_runner_counts_and_marks_missing_values() {
        let mut timing = Timing { first_ms: Some(82), ..Default::default() };
        timing.finish(&json!({"eval_count":10,"eval_duration":0}));
        assert_eq!(timing.tokens_per_second, None);
        timing.finish(&json!({"eval_count":51,"eval_duration":2_000_000_000u64}));
        assert_eq!(timing.label(false), "25.5 tokens/s   ·   First token 82 ms");
        timing.first_ms = Some(2012);
        assert!(timing.label(false).ends_with("2.01 s"));
    }
    #[test]
    fn plain_text() {
        assert_eq!(shown("<think>hm</think>\n## Entropy\n**A** `measure`\n* one"), "Entropy\nA measure\n• one");
        assert_eq!(shown("<think>still"), "");
    }
    #[test]
    fn talks_to_a_server() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap();
        let t = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut b = [0; 2048];
            let n = s.read(&mut b).unwrap();
            s.write_all(b"HTTP/1.0 200 OK\r\nContent-Type: x\r\n\r\n{\"done\":true}\n").unwrap();
            String::from_utf8_lossy(&b[..n]).into_owned()
        });
        let mut out = String::new();
        request(TcpStream::connect(at).unwrap(), "/api/tags", None).unwrap().read_to_string(&mut out).unwrap();
        assert_eq!(out, "{\"done\":true}\n");
        assert!(t.join().unwrap().starts_with("GET /api/tags HTTP/1.0\r\n"));
    }
}
