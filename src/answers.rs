//! Inference runs through Ollama, or the runner that comes with it, on loopback. Cloud-backed models are refused.
//! Optional information lookups use fixed public providers in a separate module.
#[path = "local_model.rs"]
pub mod local_model;
#[path = "answer_context.rs"]
pub mod context;
#[path = "conversation_store.rs"]
pub mod history;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::os::windows::process::CommandExt;
use std::sync::{atomic::{AtomicBool, AtomicU64, Ordering::SeqCst}, Arc, Mutex};
use std::time::{Duration, Instant};
use local_model::{text_runner::{self, Runner}, Lease};

const PORT: u16 = 11434;
const RECOMMENDED: &str = "gemma4:e4b";
const ROLE: &str = "You answer inside a small Start menu on Windows. If the text is a word or term, define it. If it is a question, answer it. \
For a simple fact, give ONLY the requested fact in one short sentence. No tangents or unsolicited details. Use plain text without Markdown. For news, give at most three short dated headlines. Answer in the language of the question. \
Use the supplied clock and evidence. If you are not sure of a fact, say so instead of guessing. Limit answers to 100 words unless asked for more. \
For arithmetic, use the previous numeric result for follow-up calculations. Double-check basic sums.";
/// Best first, as measured with `agent::tests`. The first two get as much right, but the first is three
/// times as fast. One model does everything, so that none has to be loaded in between.
const BEST: [&str; 6] = [RECOMMENDED, "qwen3.5:9b", "gpt-oss:20b", "gemma4:e2b", "qwen3.5:4b", "gemma3:4b"];
/// The same everywhere, or Ollama would load a model again for another size.
const CONTEXT: u32 = 8192;
/// How much of the conversation the model gets to see again.
const REMEMBERED: usize = 8;

/// Time to first visible text includes lookup and model loading. New replies
/// also record output tokens. Existing encrypted replies can lack that field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Timing {
    pub first_ms: Option<u64>,
    pub tokens: Option<u64>,
    pub tokens_per_second: Option<f64>,
}
impl Timing {
    fn finish(&mut self, v: &Value) {
        if let Some(count) = v["eval_count"].as_u64() {
            // The runner knows the exact final count, including any end token
            // for which there was no visible text.
            self.tokens = Some(count);
            if let Some(ns) = v["eval_duration"].as_u64().filter(|&n| n > 0) {
                self.tokens_per_second = Some(count as f64 * 1e9 / ns as f64);
            }
        }
    }
    /// A task asks the model several times. Its first word is that of the first reply, the tokens add up.
    #[allow(dead_code)] // For work on the computer, which only Start does.
    pub fn after(self, earlier: Self) -> Self {
        let all = [earlier, self];
        let seconds: f64 = all.iter().filter_map(|t| Some(t.tokens? as f64 / t.tokens_per_second.filter(|r| *r > 0.0)?)).sum();
        let counted: u64 = all.iter().filter(|t| t.tokens_per_second.is_some_and(|r| r > 0.0)).filter_map(|t| t.tokens).sum();
        Self {
            first_ms: earlier.first_ms.or(self.first_ms),
            tokens: all.iter().filter_map(|t| t.tokens).reduce(|a, b| a + b),
            tokens_per_second: if seconds > 0.0 { Some(counted as f64 / seconds) } else { self.tokens_per_second.or(earlier.tokens_per_second) },
        }
    }
    pub fn label(self, waiting: bool) -> String {
        let mut fields = Vec::new();
        let loading = waiting && self.first_ms.is_none();
        match self.tokens {
            Some(1) => fields.push("1 token".to_owned()),
            Some(n) => fields.push(format!("{n} tokens")),
            None if loading => fields.push("0 tokens".to_owned()),
            None if waiting => fields.push("— tokens".to_owned()),
            _ => {}
        }
        fields.push(match self.tokens_per_second {
            Some(tps) => format!("{tps:.1} tokens/s"),
            None if loading || waiting && self.tokens.is_some() => "0.0 tokens/s".into(),
            None => "— tokens/s".into(),
        });
        if let Some(ms) = self.first_ms {
            let t = if ms >= 1000 { format!("{:.2} s", ms as f64 / 1000.0) } else { format!("{ms} ms") };
            fields.push(format!("First token {t}"));
        } else if !waiting {
            fields.push("First token —".into());
        }
        fields.join("   ·   ")
    }
}

/// Ollama can combine several tokens into one text packet, particularly for
/// multilingual replies. Only count token records. Never estimate from words,
/// characters, network packets or elapsed time before the first token.
#[derive(Default)]
struct Meter {
    timing: Timing,
    first: Option<(Duration, u64)>,
    next: Duration,
}
impl Meter {
    fn sample(&mut self, v: &Value, elapsed: Duration) -> Option<Timing> {
        let delta = v["logprobs"].as_array().map_or(0, |tokens| tokens.len() as u64);
        let visible = v["message"]["content"].as_str().is_some_and(|s| !s.trim().is_empty());
        let first_text = visible && self.timing.first_ms.is_none();
        if first_text {
            self.timing.first_ms = Some(elapsed.as_millis() as u64);
        }
        if delta > 0 {
            let total = self.timing.tokens.unwrap_or(0) + delta;
            self.timing.tokens = Some(total);
            let (at, initial) = *self.first.get_or_insert((elapsed, total));
            let seconds = elapsed.saturating_sub(at).as_secs_f64();
            if seconds > 0.0 {
                self.timing.tokens_per_second = Some((total - initial) as f64 / seconds);
            }
        }
        if v["done"] == true {
            self.timing.finish(v);
            return Some(self.timing);
        }
        // Keep the first token visible immediately and avoid repainting the
        // WebView for every token on a fast GPU.
        if first_text || delta > 0 && elapsed >= self.next {
            self.next = elapsed + Duration::from_millis(65);
            return Some(self.timing);
        }
        None
    }
}

/// What the assistant is going to do on the computer, and how far it is.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    Next,
    Now,
    Done,
    Failed,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub say: String,
    pub steps: Vec<(String, Mark)>,
    /// It is being carried out.
    pub running: bool,
}
impl Plan {
    /// As it is shown and kept: only what has really happened gets a tick.
    pub fn text(&self) -> String {
        let mut out = self.say.trim().to_string();
        for (i, (step, mark)) in self.steps.iter().enumerate() {
            out.push_str(if i == 0 && !out.is_empty() { "\n\n" } else if i > 0 { "\n" } else { "" });
            out.push_str(&match mark {
                _ if !self.running => format!("{}.  {step}", i + 1),
                Mark::Next => format!("○  {step}"),
                Mark::Now => format!("●  {step}"),
                Mark::Done => format!("✓  {step}"),
                Mark::Failed => format!("✕  {step}"),
            });
        }
        out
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
    pub references: context::References,
    #[serde(skip)]
    pub plan: Option<Plan>,
}
#[derive(Clone, Debug, Default)]
pub struct Chat {
    pub id: String,
    pub cancel: Cancel,
    /// The conversation is what Start shows.
    pub open: bool,
    pub exchanges: Vec<Exchange>,
    /// The number of the answer that is on its way.
    pub waiting: Option<u64>,
    pub loading: Option<u8>,
    /// The answer on its way may turn into work on the computer.
    pub task: Option<Consent>,
}
/// Start is ready for a plan to begin.
#[derive(Clone, Default, Debug)]
pub struct Consent(Arc<AtomicBool>);
#[allow(dead_code)]
impl Consent {
    pub fn give(&self) {
        self.0.store(true, SeqCst);
    }
    pub fn given(&self) -> bool {
        self.0.load(SeqCst)
    }
}
pub enum Part {
    #[allow(dead_code)]
    Plan(Plan),
    Loading(u8),
    Model(String),
    References(context::References),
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
        // Nothing works on the computer without the panel that shows it and can stop it.
        if self.task.is_some() && self.waiting.is_some() {
            self.cancel.stop();
        }
        *self = Self::default();
    }
    pub fn generation(&mut self, model: String, messages: Vec<Value>, online: bool) -> Generation {
        if self.id.is_empty() {
            self.id = history::new_id();
        }
        let first = self.exchanges.len() == 1 || !self.exchanges.iter().rev().skip(1).any(|e| e.failed.is_none() && e.timing.tokens_per_second.is_some());
        Generation {
            id: self.id.clone(),
            first,
            online,
            model,
            messages,
            cancel: self.cancel.clone(),
            since: Instant::now(),
        }
    }
    /// Ask, and return the number the answer will have with what the model should see.
    pub fn ask(&mut self, question: &str) -> (u64, Vec<Value>) {
        self.exchanges.push(Exchange { question: question.into(), ..Default::default() });
        if self.exchanges.len() > 40 {
            self.exchanges.remove(0);
        }
        self.loading = None;
        self.task = None;
        self.cancel = Cancel::default();
        let n = NEXT.fetch_add(1, SeqCst) + 1;
        (self.open, self.waiting) = (true, Some(n));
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
    pub fn stop(&mut self) {
        self.loading = None;
        if self.waiting.take().is_some() {
            self.cancel.stop();
            // Say what has been done until then.
            if let Some(e) = self.exchanges.last_mut() {
                if let Some(mut p) = e.plan.take().filter(|p| p.running) {
                    p.steps.retain(|s| matches!(s.1, Mark::Done | Mark::Failed));
                    p.say = "Stopped.".into();
                    e.answer = p.text();
                }
            }
        }
    }
    /// A plan that has not begun.
    #[allow(dead_code)]
    pub fn asks(&self) -> bool {
        self.waiting.is_some() && self.plan().is_some_and(|p| !p.running)
    }
    #[allow(dead_code)]
    pub fn works(&self) -> bool {
        self.waiting.is_some() && self.plan().is_some_and(|p| p.running)
    }
    #[allow(dead_code)]
    pub fn plan(&self) -> Option<&Plan> {
        self.exchanges.last()?.plan.as_ref()
    }
    /// True if it changed anything.
    pub fn hear(&mut self, n: u64, part: Part) -> bool {
        if self.waiting != Some(n) {
            return false;
        }
        let Some(e) = self.exchanges.last_mut() else { return false };
        match part {
            Part::Loading(p) => self.loading = (p < 100).then_some(p),
            Part::Plan(p) => e.plan = Some(p),
            Part::Model(name) => e.model = name,
            Part::References(r) => e.references = r,
            Part::Text(t) => {
                if e.plan.is_none() {
                    // It turned out to be a question. Its answer may finish without the panel.
                    self.task = None;
                }
                e.answer.push_str(&t);
            }
            Part::Measured(m) => e.timing = m,
            Part::Done => {
                self.waiting = None;
                self.loading = None;
                e.plan = None;
                if shown(&e.answer).is_empty() {
                    e.failed = Some("The model returned no answer.".into());
                }
            }
            Part::Failed(why) => {
                self.waiting = None;
                self.loading = None;
                e.plan = None;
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
    pub fn stopped(&self) -> bool {
        self.stopped.load(SeqCst)
    }
}

/// The UI may disappear before the final token. The worker owns the pending
/// answer and records it independently once the search text has been accepted.
pub struct Generation {
    id: String,
    first: bool,
    online: bool,
    model: String,
    messages: Vec<Value>,
    cancel: Cancel,
    since: Instant,
}
#[allow(dead_code)] // For work on the computer, which only Start does.
impl Generation {
    pub fn cancel(&self) -> &Cancel {
        &self.cancel
    }
    pub fn question(&self) -> &str {
        self.messages.last().and_then(|v| v["content"].as_str()).unwrap_or_default()
    }
    /// What was said before the question.
    pub fn earlier(&self) -> &[Value] {
        &self.messages[1.min(self.messages.len())..self.messages.len().saturating_sub(1).max(1.min(self.messages.len()))]
    }
    /// Save something other than an answer of the model, such as what was done.
    pub fn keep(&self, turn: &Exchange) -> bool {
        history::Store::local().and_then(|store| store.append(&self.id, turn, self.first)).is_ok()
    }
    /// Ask the model for tasks for an object of this form. `None` if it was stopped.
    pub fn form(&self, lease: &mut Option<local_model::Lease>, messages: &[Value], form: &Value, mut emit: impl FnMut(Part)) -> Said<Option<(Value, String)>> {
        let tags = metadata("/api/tags", None)?;
        let model = choose(&tags, &self.model)?;
        if lease.is_none() {
            let info = check_model(&model)?;
            emit(Part::Model(model.clone()));
            *lease = Some(local_model::Lease::acquire(&model, &tags, info)?);
        }
        let ready = lease.as_ref().unwrap();
        ready.wait(&self.cancel, &mut emit)?;
        if self.cancel.stopped() {
            return Ok(None);
        }
        let (mut text, mut timing) = (String::new(), Timing::default());
        converse(&self.cancel, ready, task_request(&model, messages, form), self.since, |part| match part {
            Part::Text(t) => text.push_str(&t),
            Part::Measured(m) => {
                timing = m;
                emit(Part::Measured(m));
            }
            Part::Loading(_) => emit(part),
            _ => {}
        })?;
        if self.cancel.stopped() {
            return Ok(None);
        }
        let text = text.rsplit("</think>").next().unwrap_or_default();
        let from = text.find('{').unwrap_or(0);
        let to = text.rfind('}').map_or(text.len(), |i| i + 1).max(from);
        let v = serde_json::from_str(&text[from..to]).map_err(|_| "The model gave no usable plan. Try other words.".to_string())?;
        Ok(Some((v, model)))
    }
}
impl Generation {
    pub fn run(self, mut emit: impl FnMut(Part)) {
        let mut turn = Exchange {
            question: self.messages.last().and_then(|v| v["content"].as_str()).unwrap_or_default().into(),
            model: self.model.clone(),
            ..Default::default()
        };
        let reply = answer(&self.cancel, &self.model, self.messages, self.online, self.since, |part| {
            match &part {
                Part::Model(name) => turn.model = name.clone(),
                Part::References(r) => turn.references = r.clone(),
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
        let saved = history::Store::local().and_then(|store| store.append(&self.id, &turn, self.first));
        if saved.is_err() {
            emit(Part::Failed("Answer received, but LivePixel could not save the conversation.".into()));
        } else {
            emit(Part::Done);
        }
    }
}
type Said<T> = Result<T, String>;
const GONE: &str = "Ollama stopped before the answer was complete.";
const TOO_LONG: &str = "This is more text than the model can read at once. Shorten it and ask again.";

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
fn request(s: TcpStream, path: &str, body: Option<&Value>) -> Said<BufReader<TcpStream>> {
    request_with(s, path, body, "")
}
fn request_with(mut s: TcpStream, path: &str, body: Option<&Value>, key: &str) -> Said<BufReader<TcpStream>> {
    let gone = |_| GONE.to_string();
    // Loading a big model takes a while before the first word.
    s.set_read_timeout(Some(Duration::from_secs(180))).map_err(gone)?;
    let body = body.map(Value::to_string);
    let key = if key.is_empty() { String::new() } else { format!("Authorization: Bearer {key}\r\n") };
    let head = match &body {
        Some(b) => format!("POST {path} HTTP/1.0\r\nHost: 127.0.0.1:{PORT}\r\nContent-Type: application/json\r\n{key}Content-Length: {}\r\n\r\n", b.len()),
        None => format!("GET {path} HTTP/1.0\r\nHost: 127.0.0.1:{PORT}\r\n{key}\r\n"),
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
    let why = serde_json::from_str::<Value>(&why).ok().and_then(|v| v["error"].as_str().or(v["error"]["message"].as_str()).map(str::to_string));
    Err(why.unwrap_or("Ollama refused the question.".into()))
}
fn runs_here(model: &Value) -> bool {
    ["remote_host", "remote_model"].iter().all(|&k| model[k].is_null() || model[k] == "")
}
/// Tags can include embedding weights or remote shortcuts. The picker and
/// automatic routing share this filter. Recheck the resolved model on every call.
fn model_names(list: &Value) -> Vec<String> {
    let mut names = Vec::new();
    for m in list["models"].as_array().into_iter().flatten() {
        let Some(name) = m["name"].as_str() else { continue };
        let lower = name.to_ascii_lowercase();
        if !name.is_empty() && runs_here(m) && !lower.ends_with("cloud")
            && !["embed", "bge-", "minilm", "rerank"].iter().any(|w| lower.contains(w))
        {
            names.push(name.to_owned());
        }
    }
    names.sort_by_key(|n| (BEST.iter().position(|b| b == n).unwrap_or(BEST.len()), n.to_lowercase()));
    names.dedup();
    names
}

/// What Ollama knows about it, if it may be used.
fn check_model(model: &str) -> Said<Value> {
    let info = metadata("/api/show", Some(&json!({"model": model})))?;
    if !info.is_object() || !runs_here(&info) {
        return Err(format!("Choose a local model in LivePixel Settings. {model} cannot run locally."));
    }
    if info["capabilities"].as_array().is_some_and(|caps| !caps.iter().any(|s| s == "completion")) {
        return Err(format!("{model} cannot answer questions. Choose a chat model in LivePixel Settings."));
    }
    Ok(info)
}

#[allow(dead_code)] // Only Settings enumerates the picker.
pub fn installed_models() -> Said<Vec<String>> {
    let mut models = model_names(&metadata("/api/tags", None)?);
    models.retain(|m| check_model(m).is_ok());
    Ok(models)
}

fn choose(list: &Value, wanted: &str) -> Said<String> {
    let wanted = wanted.trim();
    let models = model_names(list);
    if wanted.is_empty() {
        return models.into_iter().next().ok_or_else(|| format!("No local model is installed. Run: ollama pull {RECOMMENDED}"));
    }
    models.into_iter().find(|n| n == wanted || n.strip_suffix(":latest") == Some(wanted))
        .ok_or_else(|| format!("{wanted} is unavailable. Choose an installed local chat model in LivePixel Settings."))
}
fn chat_request(model: &str, messages: Vec<Value>) -> Value {
    let mut ask = json!({"model": model, "messages": messages, "stream": true, "logprobs": true, "keep_alive": local_model::KEEP_ALIVE, "options": {"num_ctx": CONTEXT, "num_predict": 900}});
    if ["gemma4:", "qwen3.5:", "lfm3:"].iter().any(|m| model.starts_with(m)) {
        // Start needs the first visible word quickly. Bound the cache on laptop GPUs.
        ask["think"] = json!(false);
        ask["options"] = json!({"num_ctx": CONTEXT, "num_predict": 640, "temperature": 0.0, "presence_penalty": 0.0});
    }
    ask
}
#[allow(dead_code)]
fn task_request(model: &str, messages: &[Value], form: &Value) -> Value {
    let mut ask = json!({"model": model, "messages": messages, "stream": true, "logprobs": true, "format": form, "keep_alive": local_model::KEEP_ALIVE,
        "options": {"num_ctx": CONTEXT, "num_predict": 900, "temperature": 0.0, "presence_penalty": 0.0}});
    if model.starts_with("gpt-oss") {
        ask["think"] = json!("low");
    } else if !model.starts_with("gemma3") {
        ask["think"] = json!(false);
    }
    ask
}
fn metadata(path: &str, body: Option<&Value>) -> Said<Value> {
    let r = request(wake()?, path, body)?;
    serde_json::from_reader(r.take(4 << 20)).map_err(|_| "Could not read the local model details from Ollama.".into())
}
fn answer(cancel: &Cancel, wanted: &str, mut messages: Vec<Value>, online: bool, since: Instant, mut emit: impl FnMut(Part)) -> Said<()> {
    let tags = metadata("/api/tags", None)?;
    let model = choose(&tags, wanted)?;
    // Check the resolved model too. A local-looking alias can refer to a cloud model.
    let info = check_model(&model)?;
    emit(Part::Model(model.clone()));
    if cancel.stopped() {
        return Ok(());
    }
    let lease = local_model::Lease::acquire(&model, &tags, info)?;
    // Loading is already running. Start network I/O immediately if a public
    // lookup is needed, while keeping all UI callbacks on this worker.
    let earlier = messages.iter().rev().skip(1).find(|m| m["role"] == "user")
        .and_then(|m| m["content"].as_str());
    let question = messages.last().and_then(|m| m["content"].as_str()).unwrap_or_default();
    if online && context::needs_web(question, earlier) {
        prepare_while_loading(
            |tx| context::prepare(&mut messages, true, cancel, |refs| { let _ = tx.send(Part::References(refs)); }),
            |progress| lease.wait(cancel, progress),
            &mut emit,
        )?;
    } else {
        lease.wait(cancel, &mut emit)?;
        if cancel.stopped() { return Ok(()); }
        context::prepare(&mut messages, online, cancel, |refs| emit(Part::References(refs)));
    }
    if cancel.stopped() { return Ok(()); }
    converse(cancel, &lease, chat_request(&model, messages), since, emit)
}
fn prepare_while_loading(
    prepare: impl FnOnce(std::sync::mpsc::Sender<Part>) + Send,
    wait: impl FnOnce(&mut dyn FnMut(Part)) -> Said<()>,
    emit: &mut impl FnMut(Part),
) -> Said<()> {
    std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::channel();
        scope.spawn(move || prepare(tx));
        wait(&mut |part| {
            rx.try_iter().for_each(&mut *emit);
            emit(part);
        })?;
        rx.into_iter().for_each(emit);
        Ok(())
    })
}
/// The reason a question was turned down. If it was too long, in plain words.
fn plain(why: String) -> String {
    let long = ["context size", "context length"].iter().any(|s| why.contains(s));
    if long { TOO_LONG.into() } else { why }
}
/// One request to a model that is ready, up to its last word. If the runner fails, Ollama takes over.
fn converse(cancel: &Cancel, lease: &Lease, ask: Value, since: Instant, mut emit: impl FnMut(Part)) -> Said<()> {
    let Some(runner) = lease.runner() else { return hear(cancel, None, ask, since, emit) };
    let mut silent = true;
    let r = hear(cancel, Some(&runner), ask.clone(), since, |p| {
        silent &= !matches!(p, Part::Text(_));
        emit(p);
    });
    if cancel.stopped() {
        return r;
    }
    let lost = r.as_ref().is_err_and(|why| why != TOO_LONG);
    runner.failed(lost);
    if !lost {
        return r;
    }
    lease.without(&runner)?;
    if !silent {
        return r;
    }
    // Nobody has seen anything of it yet.
    lease.wait(cancel, &mut emit)?;
    hear(cancel, None, ask, since, emit)
}
fn hear(cancel: &Cancel, runner: Option<&Runner>, mut ask: Value, since: Instant, mut emit: impl FnMut(Part)) -> Said<()> {
    let mut meter = Meter::default();
    let open = |body: &Value| {
        let stream = match runner {
            Some(r) => r.connect().map_err(|_| GONE)?,
            None => wake()?,
        };
        *cancel.socket.lock().unwrap() = Some(stream.try_clone().map_err(|_| GONE)?);
        if cancel.stopped() { return Err(GONE.to_owned()) }
        match runner {
            Some(r) => r.ask(stream, body),
            None => request(stream, "/api/chat", Some(body)),
        }
    };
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
    if let Some(r) = runner.filter(|_| text_runner::long(&ask)) {
        r.shorten(&mut ask);
    }
    let mut r = match open(&ask) {
        // Some model backends explicitly refuse log probabilities. Retry
        // before any output, and use the runner's final statistics there.
        Err(reason) if reason.to_lowercase().contains("logprob") && !cancel.stopped() => {
            ask.as_object_mut().unwrap().remove("logprobs");
            open(&ask)
        }
        Err(reason) if plain(reason.clone()) == TOO_LONG && runner.is_some_and(|r| r.shorten(&mut ask)) => open(&ask),
        result => result,
    }
    .map_err(plain)?;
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
        let v = if runner.is_some() { text_runner::reply(&line) } else { serde_json::from_str(&line).ok() };
        let Some(v) = v else { continue };
        if let Some(e) = v["error"].as_str() {
            return Err(e.into());
        }
        if let Some(snapshot) = meter.sample(&v, since.elapsed()) {
            emit(Part::Measured(snapshot));
        }
        if let Some(t) = v["message"]["content"].as_str().filter(|t| !t.is_empty()) {
            emit(Part::Text(t.into()));
        }
        if v["done"] == true {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retrieval_starts_before_loading_finishes_and_delivers_both_results() {
        let (started, signal) = std::sync::mpsc::channel();
        let (release, proceed) = std::sync::mpsc::channel();
        let mut updates = Vec::new();
        prepare_while_loading(move |tx| {
            tx.send(Part::Text("lookup".into())).unwrap();
            started.send(()).unwrap();
            proceed.recv_timeout(Duration::from_secs(3)).unwrap();
            tx.send(Part::Text("ready".into())).unwrap();
        }, |notify| {
            signal.recv_timeout(Duration::from_secs(3)).unwrap();
            notify(Part::Loading(45));
            release.send(()).unwrap();
            Ok(())
        }, &mut |event| match event {
            Part::Text(s) => updates.push(s),
            Part::Loading(p) => updates.push(p.to_string()),
            _ => unreachable!(),
        }).unwrap();
        assert_eq!(updates, ["lookup", "45", "ready"]);
    }
    #[test]
    fn a_question_that_is_too_long_is_explained() {
        for why in ["request (10435 tokens) exceeds the available context size (8192 tokens), try increasing it", "the prompt is longer than the context length currently available to the model; shorten the prompt"] {
            assert_eq!(plain(why.into()), TOO_LONG);
        }
        assert_eq!(plain(GONE.into()), GONE);
    }
    #[test]
    fn follow_ups_carry_the_conversation() {
        let mut c = Chat::default();
        let (n, seen) = c.ask("entropy");
        assert_eq!(seen.len(), 2);
        assert!(c.hear(n, Part::Text("Disorder".into())) && c.hear(n, Part::Done));
        let (m, seen) = c.ask("in information theory?");
        let said: Vec<_> = seen.iter().map(|v| v["content"].as_str().unwrap()).collect();
        assert_eq!(said[1..], ["entropy", "Disorder", "in information theory?"]);
        assert!(!c.hear(n, Part::Text("late".into())), "an old answer is not mixed in");
        assert!(c.hear(m, Part::Failed("no".into())) && c.waiting.is_none());
        assert_eq!(c.exchanges.len(), 2);
    }
    #[test]
    fn a_new_start_is_empty_and_never_inherits_a_closed_conversation() {
        let mut c = Chat::default();
        let (n, messages) = c.ask("Tell me something");
        let first = c.generation(RECOMMENDED.into(), messages, false);
        let id = c.id.clone();
        c.leave();
        assert!(!first.cancel.stopped(), "submitted questions still finish after close");
        assert!(!c.hear(n, Part::Text("after close".into())));
        assert!(!c.open && c.exchanges.is_empty() && c.waiting.is_none() && c.id.is_empty());
        let (_, messages) = c.ask("Next question");
        assert_eq!(messages.len(), 2);
        let second = c.generation(RECOMMENDED.into(), messages, false);
        assert_ne!(id, second.id);
        assert!(second.first);
    }
    #[test]
    fn stopping_a_generation_cancels_its_worker() {
        let mut c = Chat::default();
        let (_, messages) = c.ask("note");
        let job = c.generation(RECOMMENDED.into(), messages, false);
        c.stop();
        assert!(job.cancel.stopped());
    }
    #[test]
    fn inference_is_local_only() {
        let list = json!({"models": [{"name": "gpt-oss:120b-cloud"}, {"name": "big:latest", "remote_host": "https://ollama.com"}, {"name": "nomic-embed-text:latest"}, {"name": "llama3.2:latest"}]});
        assert_eq!(choose(&list, "").unwrap(), "llama3.2:latest");
        assert_eq!(choose(&list, "llama3.2").unwrap(), "llama3.2:latest");
        for bad in ["big", "gpt-oss:120b-cloud", "missing"] {
            assert!(choose(&list, bad).is_err());
        }
        assert!(choose(&json!({"models": []}), "").is_err());
    }
    #[test]
    fn the_picker_excludes_non_chat_and_remote_models_and_keeps_automatic_stable() {
        let list = json!({"models":[{"name":"gemma3:4b"},{"name":"remote","remote_model":"provider"},
            {"name":"Embed:latest"},{"name":"other:cloud"},{"name":RECOMMENDED},{"name":"gemma3:4b"}]});
        assert_eq!(model_names(&list), [RECOMMENDED, "gemma3:4b"]);
        assert_eq!(choose(&list, "").unwrap(), RECOMMENDED);
        assert_eq!(choose(&list, "gemma3:4b").unwrap(), "gemma3:4b");
        assert!(choose(&list, "Embed:latest").is_err());
    }
    #[test]
    fn automatic_takes_the_best_installed_model_and_preserves_manual_choices() {
        let list = |names: &[&str]| json!({"models": names.iter().map(|name| json!({"name":name})).collect::<Vec<_>>()});
        let names = ["another:7b", "qwen3.5:4b", "qwen3.5:2b", RECOMMENDED, "gemma3:4b"];
        assert_eq!(choose(&list(&names), "").unwrap(), RECOMMENDED);
        assert_eq!(choose(&list(&names[..3]), "").unwrap(), "qwen3.5:4b");
        assert_eq!(choose(&list(&["qwen3.5:2b"]), "").unwrap(), "qwen3.5:2b");
        for model in names {
            assert_eq!(choose(&list(&names), model).unwrap(), model);
        }
    }
    #[test]
    fn a_plan_begins_with_the_panel_and_stops_with_it() {
        let mut c = Chat::default();
        let (n, _) = c.ask("Open Notepad");
        let consent = Consent::default();
        c.task = Some(consent.clone());
        let plan = |running, mark| Plan { say: "I will open Notepad.".into(), steps: vec![("Open Notepad".into(), mark), ("Type “hi”".into(), Mark::Next)], running };
        assert!(c.hear(n, Part::Plan(plan(false, Mark::Next))));
        assert!(c.asks() && !c.works() && !consent.given());
        assert_eq!(c.plan().unwrap().text(), "I will open Notepad.\n\n1.  Open Notepad\n2.  Type “hi”");
        assert!(c.hear(n, Part::Plan(plan(true, Mark::Done))));
        assert!(c.works());
        let cancel = c.cancel.clone();
        c.stop();
        assert!(cancel.stopped());
        assert_eq!(c.exchanges[0].answer, "Stopped.\n\n✓  Open Notepad", "what was not done is not claimed");
        let (_, _) = c.ask("Open Paint");
        c.task = Some(Consent::default());
        let cancel = c.cancel.clone();
        c.leave();
        assert!(cancel.stopped(), "nothing goes on behind a closed panel");
    }
    #[test]
    fn start_uses_a_small_context_and_skips_thinking() {
        let ask = chat_request(RECOMMENDED, vec![json!({"role":"user","content":"你好"})]);
        assert_eq!(ask["think"], false);
        assert_eq!(ask["stream"], true);
        assert_eq!(ask["logprobs"], true);
        assert_eq!(ask["options"]["num_ctx"], CONTEXT);
        assert_eq!(ask["messages"][0]["content"], "你好");
        assert_eq!(chat_request("lfm3:1.7b", vec![])["think"], false);
        assert!(chat_request("gemma3:270m", vec![]).get("think").is_none());
        assert!(chat_request("llama3.2:latest", vec![]).get("think").is_none());
        assert!(!runs_here(&json!({"remote_model":"some-remote-model"})));
        assert!(choose(&json!({"models":[{"name":"test:CLOUD"}]}), "").is_err());
    }
    #[test]
    #[ignore = "needs the installed Ollama and gemma4:e4b on this PC"]
    fn installed_model_answers_in_start() {
        let mut chat = Chat::default();
        for (question, expected) in [("What is 17 times 13? Give only the number.", "221"), ("Now add 9. Give only the number.", "230"), ("法国的首都是哪里？只写城市名。", "巴黎")] {
            let (n, messages) = chat.ask(question);
            let since = Instant::now();
            let mut first = None;
            answer(&chat.cancel.clone(), RECOMMENDED, messages, false, since, |part| {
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
    #[ignore = "needs local models and public information providers"]
    fn real_clock_and_live_grounding() {
        let now = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let weekday = ["sunday","monday","tuesday","wednesday","thursday","friday","saturday"][now.wDayOfWeek as usize];
        for (q, expected, web) in [
            ("What day of the week is it today? Give the weekday.", weekday, false),
            ("Who hosted the 2024 Summer Olympics?", "paris", true),
            ("Who won Euro 2024?", "spain", true),
            ("Which moon of Saturn has lakes?", "titan", true),
            ("What is the weather in London now?", "london", true),
            ("Give me today's world headlines.", "", true),
        ] {
            let mut chat = Chat::default();
            let (n, messages) = chat.ask(q);
            answer(&chat.cancel.clone(), RECOMMENDED, messages, true, Instant::now(), |part| {
                assert!(chat.hear(n, part));
            }).unwrap();
            let result = &chat.exchanges[0];
            eprintln!("{q} | {} | {} links | {}", result.timing.label(false), result.references.sources.len(), result.answer.chars().take(160).collect::<String>());
            assert_eq!(!result.references.sources.is_empty(), web);
            assert!(result.timing.first_ms.is_some() && result.timing.tokens_per_second.is_some());
            if q.contains("weather") {
                // A concise forecast may omit the city the user just typed.
                // Check the geocoded source and a temperature in the reply.
                assert!(result.references.sources.iter().any(|s| s.title.to_lowercase().contains(expected)));
                let weather = result.answer.to_lowercase();
                assert!(weather.contains('°') || weather.contains("degrees"));
                assert!(weather.chars().any(|c| c.is_ascii_digit()));
            } else {
                assert!(result.answer.to_lowercase().contains(expected));
            }
        }
    }
    #[test]
    #[ignore = "needs local models, sends made-up questions to public information providers"]
    fn compare_answers() {
        let models = std::env::var("LIVEPIXEL_MODELS").unwrap_or(RECOMMENDED.into());
        for model in models.split(',') {
            let mut chat = Chat::default();
            for q in ["does the wheeltec c58a contain an onboard imu", "show me the web source for this", "How much video memory does the RTX 5070 laptop have?",
                "Who won Euro 2024?", "What is entropy?", "A bat and a ball cost 1.10 together. The bat costs 1 more than the ball. What does the ball cost?",
                "Is 3.11 bigger than 3.9 as a number?", "轮趣科技C58A有陀螺仪吗？", "Who is the mayor of Blarnwick-on-Sea?"] {
                let (n, messages) = chat.ask(q);
                let since = Instant::now();
                if let Err(e) = answer(&chat.cancel.clone(), model, messages, true, since, |part| { chat.hear(n, part); }) { eprintln!("{e}"); }
                chat.hear(n, Part::Done);
                // Nobody types faster than this.
                std::thread::sleep(Duration::from_secs(12));
                let e = chat.exchanges.last().unwrap();
                eprintln!("[{model}] {q}\n    {}\n    {:.1} s | {} | {} {:?}", shown(&e.answer).replace('\n', " / "), since.elapsed().as_secs_f32() - 12.0, e.timing.label(false), e.references.note, e.references.sources.iter().map(|s| &s.url).collect::<Vec<_>>());
            }
        }
    }
    #[test]
    fn streamed_token_records_handle_hidden_thinking_batches_and_the_final_stop() {
        let mut m = Meter::default();
        let t = Duration::from_millis;
        assert_eq!(m.timing.label(true), "0 tokens   ·   0.0 tokens/s");
        let hidden = json!({"message":{"thinking":"internal"},"logprobs":[{},{}]});
        let first = m.sample(&hidden, t(3600)).unwrap();
        assert_eq!(first.tokens, Some(2));
        assert_eq!(first.first_ms, None);
        let text = json!({"message":{"content":"月球"},"logprobs":[{},{},{}]});
        let visible = m.sample(&text, t(3630)).unwrap();
        assert_eq!(visible.tokens, Some(5));
        assert_eq!(visible.first_ms, Some(3630));
        assert_eq!(visible.tokens_per_second, Some(100.0));
        assert!(m.sample(&text, t(3650)).is_none());
        let live = m.sample(&text, t(3700)).unwrap();
        assert_eq!(live.tokens, Some(11));
        assert_eq!(live.tokens_per_second, Some(90.0));
        let done = m.sample(&json!({"done":true, "eval_count":12, "eval_duration":150000000}), t(3740)).unwrap();
        assert_eq!(done.label(false), "12 tokens   ·   80.0 tokens/s   ·   First token 3.63 s");
    }
    #[test]
    fn old_chats_and_backends_without_logprobs_do_not_invent_live_counts() {
        let old: Timing = serde_json::from_value(json!({"firstMs":300,"tokensPerSecond":2.5})).unwrap();
        assert_eq!(old.label(false), "2.5 tokens/s   ·   First token 300 ms");
        let mut m = Meter::default();
        let t = m.sample(&json!({"message":{"content":"not one token"}}), Duration::from_millis(123)).unwrap();
        assert_eq!(t.tokens, None);
        assert_eq!(t.tokens_per_second, None);
        assert_eq!(t.first_ms, Some(123));
    }
    #[test]
    #[ignore = "requires the installed local models"]
    fn real_stream_counters_advance_before_the_final_measurement() {
        for model in [RECOMMENDED, "gemma3:4b"] {
            let mut chat = Chat::default();
            let (_, messages) = chat.ask("List the integers from 1 to 60 separated by commas.");
            let mut readings = Vec::new();
            answer(&chat.cancel, model, messages, false, Instant::now(), |part| {
                if let Part::Measured(m) = part { readings.push(m); }
            }).unwrap();
            let total = readings.pop().unwrap();
            eprintln!("{model}: {} updates, final {}", readings.len(), total.label(false));
            assert!(readings.len() > 2);
            assert!(readings.windows(2).all(|t| t[0].tokens < t[1].tokens));
            assert!(readings.iter().any(|v| v.tokens_per_second.is_some_and(|n| n > 0.0)));
            assert!(total.tokens >= readings.last().unwrap().tokens);
            assert_eq!(total.first_ms, readings.last().unwrap().first_ms);
        }
    }
    #[test]
    fn timing_uses_the_runner_counts_and_marks_missing_values() {
        let mut timing = Timing { first_ms: Some(82), ..Default::default() };
        timing.finish(&json!({"eval_count":10,"eval_duration":0}));
        assert_eq!(timing.tokens_per_second, None);
        timing.finish(&json!({"eval_count":51,"eval_duration":2_000_000_000u64}));
        assert_eq!(timing.label(false), "51 tokens   ·   25.5 tokens/s   ·   First token 82 ms");
        timing.first_ms = Some(2012);
        assert!(timing.label(false).ends_with("2.01 s"));
    }
    #[test]
    fn the_replies_of_one_task_are_counted_together() {
        let t = |first, tokens, rate| Timing { first_ms: Some(first), tokens: Some(tokens), tokens_per_second: Some(rate) };
        let all = t(9000, 100, 100.0).after(t(4000, 100, 50.0).after(Timing::default()));
        assert_eq!((all.first_ms, all.tokens), (Some(4000), Some(200)));
        assert!((all.tokens_per_second.unwrap() - 200.0 / 3.0).abs() < 1e-6, "{all:?}");
        // The second reply has only begun.
        let begun = Timing::default().after(t(4000, 100, 50.0));
        assert_eq!((begun.first_ms, begun.tokens, begun.tokens_per_second), (Some(4000), Some(100), Some(50.0)));
        assert_eq!(Timing::default().after(Timing::default()), Timing::default());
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
