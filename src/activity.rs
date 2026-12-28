//! Local, read-only telemetry of Codex and Claude Code. Only structured counters and lifecycle events enter the UI.
use serde_json::Value;
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use windows::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    Storage::FileSystem::FileTimeToLocalFileTime,
    System::Time::{FileTimeToSystemTime, SystemTimeToFileTime},
};
pub fn epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
// Windows can keep the file modification time stale until the writer closes.
fn timestamp(s: &str) -> Option<u64> {
    if !s.ends_with('Z') {
        return None;
    }
    let mut parts = s
        .split(['-', 'T', ':', '.', 'Z'])
        .map(|s| s.parse::<u16>().ok());
    let t = SYSTEMTIME {
        wYear: parts.next()??,
        wMonth: parts.next()??,
        wDay: parts.next()??,
        wHour: parts.next()??,
        wMinute: parts.next()??,
        wSecond: parts.next()??,
        ..Default::default()
    };
    let mut ft = FILETIME::default();
    unsafe {
        SystemTimeToFileTime(&t, &mut ft).ok()?;
    }
    let ticks = (ft.dwHighDateTime as u64) << 32 | ft.dwLowDateTime as u64;
    (ticks / 10000000).checked_sub(11644473600)
}
fn date(unix: u64) -> String {
    unsafe {
        let n = (unix + 11644473600) * 10000000;
        let t = FILETIME {
            dwLowDateTime: n as u32,
            dwHighDateTime: (n >> 32) as u32,
        };
        let mut local = FILETIME::default();
        let mut s = SYSTEMTIME::default();
        if FileTimeToLocalFileTime(&t, &mut local).is_err()
            || FileTimeToSystemTime(&local, &mut s).is_err()
        {
            return "Unknown".into();
        }
        format!(
            "{:02}/{:02} {:02}:{:02}",
            s.wDay, s.wMonth, s.wHour, s.wMinute
        )
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Limit {
    pub used: f64,
    pub minutes: u64,
    pub reset: u64,
    /// When it was read, if that is all there is to say: Claude does not write down when a limit starts over.
    pub seen: u64,
}
impl Limit {
    fn parse(value: &Value) -> Option<Self> {
        Some(Self {
            used: value["used_percent"].as_f64()?,
            minutes: value["window_minutes"].as_u64()?,
            reset: value["resets_at"].as_u64()?,
            seen: 0,
        })
    }
    pub fn label(&self) -> String {
        let kind = match self.minutes {
            300 => "5h".to_string(),
            10080 => "Week".into(),
            v => format!("{v}m"),
        };
        if self.seen == 0 && self.reset <= epoch() {
            format!("{kind}  ·  Refresh due")
        } else {
            format!("{kind}  ·  {:.0}% left", 100. - self.used)
        }
    }
    pub fn reset_time(&self) -> String {
        if self.seen > 0 {
            format!("As of {}", date(self.seen))
        } else if self.reset <= epoch() {
            "Awaiting update".into()
        } else {
            format!("Resets {}", date(self.reset))
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Task {
    pub name: String,
    pub status: String,
    pub tokens: u64,
    pub turn_tokens: u64,
    pub started: u64,
    pub finished: u64,
    pub updated: u64,
    pub limits: [Option<Limit>; 2],
    pub context: u64,
    pub used: u64,
    /// The last answer that was counted, and what it came to: its lines repeat the count.
    pub answer: (String, u64),
}
pub fn count(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1000..=999999 => format!("{:.1}k", n as f64 / 1e3),
        _ => format!("{:.2}M", n as f64 / 1e6),
    }
}
impl Task {
    pub fn running(&self) -> bool {
        self.status == "Running" && epoch().saturating_sub(self.updated) < 300
    }
    pub fn state(&self) -> &str {
        if self.status == "Running" && !self.running() {
            "Idle"
        } else if self.status.is_empty() {
            "Recent"
        } else {
            &self.status
        }
    }
    fn codex(&mut self, v: &Value) {
        if v["type"] == "event_msg" || v["type"] == "token_usage_record" {
            self.update(v)
        }
    }
    fn update(&mut self, v: &Value) {
        if let Some(unix) = v["timestamp"].as_str().and_then(timestamp) {
            self.updated = self.updated.max(unix)
        }
        let p = &v["payload"];
        if v["type"] == "token_usage_record" {
            if let Some(n) = p["turn_token_usage"]["total_tokens"].as_u64() {
                self.turn_tokens = n
            }
            return;
        }
        match p["type"].as_str().unwrap_or_default() {
            "task_started" => {
                self.turn_tokens = 0;
                self.status = "Running".into();
                self.started = p["started_at"].as_u64().unwrap_or(0);
                self.finished = 0
            }
            "task_complete" => {
                self.status = "Done".into();
                self.finished = p["completed_at"].as_u64().unwrap_or(self.updated)
            }
            "turn_aborted" => {
                self.status = "Stopped".into();
                self.finished = self.updated
            }
            "token_count" => {
                let info = &p["info"];
                if let Some(n) = info["total_token_usage"]["total_tokens"].as_u64() {
                    self.tokens = n
                }
                if let Some(n) = info["model_context_window"].as_u64() {
                    self.context = n
                }
                if let Some(n) = info["last_token_usage"]["total_tokens"].as_u64() {
                    self.used = n
                }
                let limits = &p["rate_limits"];
                if limits["limit_id"].as_str().unwrap_or("codex") == "codex" {
                    for (i, kind) in ["primary", "secondary"].iter().enumerate() {
                        if let Some(l) = Limit::parse(&limits[*kind]) {
                            self.limits[i] = Some(l)
                        }
                    }
                }
            }
            _ => {}
        }
    }
}
impl Task {
    /// One line of a Claude Code session.
    fn claude(&mut self, v: &Value) {
        if v["type"] == "custom-title" {
            if let Some(s) = v["customTitle"].as_str() {
                self.name = s.into()
            }
            return;
        }
        let flag = |k: &str| v[k].as_bool().unwrap_or(false);
        if flag("isSidechain") {
            return;
        }
        let at = v["timestamp"].as_str().and_then(timestamp).unwrap_or(0);
        self.updated = self.updated.max(at);
        let m = &v["message"];
        if v["type"] == "user" {
            let said = |s: &str| m["content"].as_str().or_else(|| m["content"][0]["text"].as_str()).is_some_and(|t| t.starts_with(s));
            if said("[Request interrupted") {
                self.status = "Stopped".into();
                self.finished = at
            } else if m["content"][0]["type"] == "tool_result" {
                self.status = "Running".into()
            } else if !(flag("isMeta") || flag("isCompactSummary") || said("<local-command") || said("<command-name")) {
                self.status = "Running".into();
                self.turn_tokens = 0;
                self.started = at;
                self.finished = 0
            }
            return;
        }
        let part = |k: &str| m["usage"][k].as_u64().unwrap_or(0);
        let read = part("input_tokens") + part("cache_creation_input_tokens") + part("cache_read_input_tokens");
        let total = read + part("output_tokens");
        let id = m["id"].as_str().unwrap_or_default();
        let before = if self.answer.0 == id { self.answer.1 } else { 0 };
        let more = total.saturating_sub(before);
        self.tokens += more;
        self.turn_tokens += more;
        self.answer = (id.into(), total.max(before));
        if read > 0 {
            self.used = read
        }
        if matches!(m["stop_reason"].as_str(), Some("end_turn" | "stop_sequence")) {
            self.status = "Done".into();
            self.finished = at
        } else {
            self.status = "Running".into();
            self.finished = 0
        }
    }
}
fn directories(root: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<_> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|f| f.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort_unstable_by(|a, b| b.cmp(a));
    dirs
}
fn candidates(root: &Path) -> Vec<(u64, PathBuf)> {
    let mut paths = vec![];
    let mut days = 0;
    'years: for year in directories(root) {
        for month in directories(&year) {
            for d in directories(&month) {
                for entry in fs::read_dir(d).into_iter().flatten().flatten() {
                    let path = entry.path();
                    if path.extension().is_some_and(|x| x == "jsonl") {
                        paths.push((modified(&entry), path))
                    }
                }
                days += 1;
                if days >= 14 || (days >= 2 && paths.len() >= 16) {
                    break 'years;
                }
            }
        }
    }
    paths.sort_by_key(|a| std::cmp::Reverse(a.0));
    paths.truncate(10);
    paths
}
fn read_events(path: &Path, start: &mut u64, task: &mut Task, wanted: impl Fn(&str) -> bool, update: impl Fn(&mut Task, &Value)) {
    let Ok(mut f) = File::open(path) else { return };
    let size = f.metadata().map(|m| m.len()).unwrap_or(0);
    if size == *start {
        return;
    }
    if size < *start {
        *start = 0;
        *task = Task::default()
    }
    if f.seek(SeekFrom::Start(*start)).is_err() {
        return;
    }
    let mut reader = BufReader::new(f);
    let mut line = String::new();
    loop {
        line.clear();
        let Ok(n) = reader.read_line(&mut line) else {
            break;
        };
        if n == 0 || !line.ends_with('\n') {
            break;
        }
        *start += n as u64;
        if !wanted(&line) {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(&line) {
            update(task, &v)
        }
    }
}
fn codex_line(line: &str) -> bool {
    line.contains("\"token_usage_record\"")
        || line.contains("\"event_msg\"") && ["\"token_count\"", "\"task_started\"", "\"task_complete\"", "\"turn_aborted\""].iter().any(|key| line.contains(key))
}
/// Only the conversation's own lines are looked at. Those about requests and accounts are passed over unread.
fn claude_line(line: &str) -> bool {
    ["\"type\":\"assistant\"", "\"type\":\"user\"", "\"type\":\"custom-title\""].iter().any(|k| line.contains(k))
        && !["\"type\":\"api-request", "\"type\":\"bridge-session\""].iter().any(|k| line.contains(k))
}
fn modified(e: &fs::DirEntry) -> u64 {
    let time = e.metadata().ok().and_then(|m| m.modified().ok());
    time.and_then(|v| v.duration_since(UNIX_EPOCH).ok()).unwrap_or_default().as_secs()
}
/// The limits of the plan, as the Claude app last wrote them down.
fn claude_limits(json: &str) -> [Option<Limit>; 2] {
    let v: Value = serde_json::from_str(json).unwrap_or_default();
    let samples = v["samples"].as_array().into_iter().flatten();
    let Some((seen, last)) = samples.filter_map(|s| Some((s["t"].as_f64()? as u64 / 1000, &s["u"]))).max_by_key(|s| s.0) else {
        return [None, None];
    };
    [("fh", 300), ("sd", 10080)].map(|(k, minutes)| {
        let used = last[k].as_f64()?.clamp(0., 100.);
        // All of its time has gone by since then.
        let over = epoch().saturating_sub(seen) >= minutes * 60;
        Some(Limit { used: if over { 0. } else { used }, minutes, reset: 0, seen })
    })
}
fn claude_history() -> Option<PathBuf> {
    let dir = |v: &str| std::env::var_os(v).map(PathBuf::from);
    let editions = dir("LOCALAPPDATA").and_then(|d| fs::read_dir(d.join("Claude-Data")).ok());
    let editions = editions.into_iter().flatten().flatten().map(|e| e.path());
    editions
        .chain(dir("APPDATA").map(|d| d.join("Claude")))
        .map(|d| d.join("plan-usage-history.json"))
        .filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f)))
        .max_by_key(|f| f.0)
        .map(|f| f.1)
}
/// The sessions of Claude Code on this computer, newest first.
pub fn watch_claude() -> Receiver<Vec<Task>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let home = std::env::var_os("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(".claude"));
        let mut cache = HashMap::<PathBuf, (u64, Task)>::new();
        let mut prev = vec![];
        loop {
            let mut files: Vec<_> = directories(&home.join("projects"))
                .into_iter()
                .flat_map(|d| fs::read_dir(d).into_iter().flatten().flatten())
                .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
                .map(|e| (modified(&e), e.path()))
                .collect();
            files.sort_by_key(|f| std::cmp::Reverse(f.0));
            files.truncate(10);
            cache.retain(|k, _| files.iter().any(|(_, p)| p == k));
            let limits = claude_history().and_then(|f| fs::read_to_string(f).ok()).map_or([None, None], |s| claude_limits(&s));
            let mut list = vec![];
            for (time, path) in files {
                let (offset, task) = cache.entry(path.clone()).or_default();
                read_events(&path, offset, task, claude_line, Task::claude);
                // Opened and never used.
                if task.updated == 0 {
                    continue;
                }
                let mut task = task.clone();
                task.limits = limits.clone();
                if task.name.is_empty() {
                    task.name = format!("Claude  ·  {}", date(time))
                }
                list.push(task);
            }
            list.sort_by_key(|t| std::cmp::Reverse((t.running(), t.updated)));
            if list != prev {
                prev = list.clone();
                if tx.send(list).is_err() {
                    break;
                }
            }
            thread::sleep(Duration::from_secs(2));
        }
    });
    rx
}
pub fn watch() -> Receiver<Vec<Task>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let root = std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(".codex")
            });
        let mut cache = HashMap::<PathBuf, (u64, Task)>::new();
        let mut prev = vec![];
        let mut names = HashMap::new();
        let mut index_size = 0;
        loop {
            let index = root.join("session_index.jsonl");
            let size = index.metadata().map(|m| m.len()).unwrap_or_default();
            if size != index_size {
                if let Ok(file) = File::open(&index) {
                    for line in BufReader::new(file)
                        .lines()
                        .map_while(std::result::Result::ok)
                    {
                        if let Ok(v) = serde_json::from_str::<Value>(&line) {
                            if let (Some(id), Some(title)) =
                                (v["id"].as_str(), v["thread_name"].as_str())
                            {
                                names.insert(id.to_string(), title.to_string());
                            }
                        }
                    }
                    index_size = size;
                }
            }
            let mut list = vec![];
            let files = candidates(&root.join("sessions"));
            cache.retain(|k, _| files.iter().any(|(_, p)| p == k));
            for (time, path) in files {
                let (offset, task) = cache.entry(path.clone()).or_default();
                task.updated = task.updated.max(time);
                read_events(&path, offset, task, codex_line, Task::codex);
                let stem = path.file_stem().and_then(|n| n.to_str()).unwrap_or("");
                let id = stem.get(stem.len().saturating_sub(36)..).unwrap_or("");
                task.name = names
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| format!("Codex  ·  {}", date(time)));
                list.push(task.clone());
            }
            list.sort_by_key(|t| std::cmp::Reverse((t.running(), t.updated)));
            if list != prev {
                prev = list.clone();
                if tx.send(list).is_err() {
                    break;
                }
            }
            thread::sleep(Duration::from_secs(2));
        }
    });
    rx
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn log_clock() {
        assert_eq!(timestamp("2026-12-28T10:05:28.122Z"), Some(1798452328));
        assert_eq!(timestamp("invalid"), None)
    }
    #[test]
    #[ignore = "Local Codex integration"]
    fn local_feed() {
        let feed = watch();
        let tasks = feed.recv_timeout(Duration::from_secs(8)).unwrap();
        for t in &tasks {
            println!(
                "State {} · active {} · tokens present {} · turn usage {} · windows {}",
                t.state(),
                t.running(),
                t.tokens > 0,
                t.turn_tokens > 0,
                t.limits.iter().flatten().count()
            )
        }
        assert!(tasks.iter().any(|t| t.tokens > 0));
    }
    #[test]
    #[ignore = "Local Claude Code integration"]
    fn local_claude_feed() {
        let begun = std::time::Instant::now();
        let tasks = watch_claude().recv_timeout(Duration::from_secs(20)).unwrap();
        println!("first list after {:?}", begun.elapsed());
        for t in &tasks {
            println!(
                "{} · turn {} · session {} · context {} · {} s in this turn · {:?}",
                t.state(),
                count(t.turn_tokens),
                count(t.tokens),
                count(t.used),
                epoch().saturating_sub(t.started),
                t.limits.iter().flatten().map(|l| format!("{} {}", l.label(), l.reset_time())).collect::<Vec<_>>()
            )
        }
        assert!(tasks.iter().any(|t| t.tokens > 0 && t.used > 0));
    }
    #[test]
    fn claude_sessions() {
        let mut t = Task::default();
        let say = |t: &mut Task, s: &str| {
            assert!(claude_line(s), "{s}");
            t.claude(&serde_json::from_str(s).unwrap())
        };
        say(&mut t, r#"{"type":"custom-title","customTitle":"Tidy up"}"#);
        say(&mut t, r#"{"type":"user","timestamp":"2026-12-28T10:05:00.0Z","message":{"content":"hello"}}"#);
        assert_eq!((t.name.as_str(), t.status.as_str(), t.started), ("Tidy up", "Running", 1798452300));
        // The same answer over two lines is counted once.
        for _ in 0..2 {
            say(&mut t, r#"{"type":"assistant","timestamp":"2026-12-28T10:05:05.0Z","message":{"id":"a","stop_reason":"tool_use","usage":{"input_tokens":10,"cache_creation_input_tokens":200,"cache_read_input_tokens":3000,"output_tokens":40}}}"#);
        }
        assert_eq!((t.tokens, t.turn_tokens, t.used), (3250, 3250, 3210));
        say(&mut t, r#"{"type":"user","timestamp":"2026-12-28T10:05:06.0Z","message":{"content":[{"type":"tool_result","content":"x"}]}}"#);
        assert_eq!((t.status.as_str(), t.started, t.turn_tokens), ("Running", 1798452300, 3250));
        say(&mut t, r#"{"type":"assistant","timestamp":"2026-12-28T10:05:28.0Z","message":{"id":"b","stop_reason":"end_turn","usage":{"input_tokens":5,"output_tokens":5}}}"#);
        assert_eq!((t.status.as_str(), t.finished, t.tokens), ("Done", 1798452328, 3260));
        // Its own commands start nothing.
        say(&mut t, r#"{"type":"user","timestamp":"2026-12-28T10:06:00.0Z","message":{"content":"<command-name>/compact</command-name>"}}"#);
        assert_eq!(t.status, "Done");
        say(&mut t, r#"{"type":"user","timestamp":"2026-12-28T10:07:00.0Z","message":{"content":"again"}}"#);
        assert_eq!((t.status.as_str(), t.turn_tokens, t.finished), ("Running", 0, 0));
        say(&mut t, r#"{"type":"user","timestamp":"2026-12-28T10:07:09.0Z","message":{"content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#);
        assert_eq!(t.status, "Stopped");
        assert!(!claude_line(r#"{"type":"api-request-route","of":{"type":"user"}}"#));
        assert!(!claude_line(r#"{"type":"bridge-session"}"#));
    }
    #[test]
    fn claude_plan() {
        let at = epoch() - 6 * 3600;
        let json = format!(r#"{{"samples":[{{"t":{},"u":{{"fh":80,"sd":14}}}},{{"t":1000,"u":{{"fh":1,"sd":1}}}}]}}"#, at * 1000);
        let [short, week] = claude_limits(&json).map(Option::unwrap);
        // Its five hours are over, the week is not.
        assert_eq!((short.used, week.used, week.seen), (0., 14., at));
        assert!(week.label().ends_with("86% left") && week.reset_time().starts_with("As of"));
        assert_eq!(claude_limits("no"), [None, None]);
    }
    #[test]
    fn metrics() {
        let mut task = Task {
            updated: epoch(),
            ..Default::default()
        };
        for s in [
            r#"{"payload":{"type":"task_started","started_at":123}}"#,
            r#"{"payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":2400}},"rate_limits":{"primary":{"used_percent":20,"window_minutes":300,"resets_at":1}}}}"#,
        ] {
            task.update(&serde_json::from_str(s).unwrap())
        }
        assert!(task.running());
        assert_eq!(task.tokens, 2400);
        assert!(task.limits[0]
            .as_ref()
            .unwrap()
            .label()
            .contains("Refresh due"));
        assert!(task.limits[1].is_none());
        task.update(&serde_json::from_str(r#"{"payload":{"type":"task_complete"}}"#).unwrap());
        assert!(!task.running())
    }
}
