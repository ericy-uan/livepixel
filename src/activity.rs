//! Local, read-only telemetry of Codex and Claude Code. Only structured counters and lifecycle events enter the UI.
use crate::usage::{plan, Ledger, Limit, Notice, Parts, Sample, Sum};
use livepixel_platform::folders;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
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
/// The clock on the wall.
fn local(unix: u64) -> SYSTEMTIME {
    let mut s = SYSTEMTIME::default();
    unsafe {
        let n = (unix + 11644473600) * 10000000;
        let t = FILETIME {
            dwLowDateTime: n as u32,
            dwHighDateTime: (n >> 32) as u32,
        };
        let mut wall = FILETIME::default();
        if FileTimeToLocalFileTime(&t, &mut wall).is_ok() {
            let _ = FileTimeToSystemTime(&wall, &mut s);
        }
    }
    s
}
/// The start of the local day, `back` days ago.
fn midnight(unix: u64, back: u64) -> u64 {
    let s = local(unix);
    let today = unix - (s.wHour as u64 * 3600 + s.wMinute as u64 * 60 + s.wSecond as u64).min(unix);
    today.saturating_sub(back * 86400)
}
/// A time of today without its date.
pub fn clock(unix: u64) -> String {
    let (s, now) = (local(unix), local(epoch()));
    let time = format!("{:02}:{:02}", s.wHour, s.wMinute);
    if (s.wDay, s.wMonth, s.wYear) == (now.wDay, now.wMonth, now.wYear) {
        time
    } else {
        format!("{:02}/{:02} {time}", s.wDay, s.wMonth)
    }
}
impl Limit {
    fn parse(value: &Value, seen: u64) -> Option<Self> {
        Some(Self {
            used: Some(value["used_percent"].as_f64()?),
            minutes: value["window_minutes"].as_u64()?,
            reset: value["resets_at"].as_u64()?,
            seen,
            ..Self::default()
        })
    }
    pub fn name(&self) -> String {
        match self.minutes {
            300 => "5 h".into(),
            10080 => "Week".into(),
            v => format!("{v} m"),
        }
    }
    fn over(&self) -> bool {
        self.reset > 0 && self.reset <= epoch()
    }
    /// Percent that can still be used.
    pub fn left(&self) -> Option<f64> {
        if self.over() {
            return Some(100.);
        }
        self.used.map(|u| (100. - u).clamp(0., 100.))
    }
    pub fn share(&self) -> String {
        match self.left() {
            Some(v) => format!("{}{v:.0}% left", if self.guess && !self.over() { "~" } else { "" }),
            None => "Not known".into(),
        }
    }
    pub fn reset_time(&self) -> String {
        if self.reset == 0 || self.over() {
            return if self.left() == Some(100.) { "Starts when used" } else { "Reset not known" }.into();
        }
        let time = clock(self.reset);
        if !self.about {
            return format!("Resets {time}");
        }
        // A week that is only worked out is good for the day, not for the minute.
        let time = if self.minutes >= 1440 { time.split(' ').next().unwrap_or_default().to_string() } else { time };
        format!("Resets ~{time}")
    }
}
/// Everything of one AI, all its tasks together.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Feed {
    pub tasks: Vec<Task>,
    pub limits: [Option<Limit>; 2],
    pub today: Sum,
    /// The last thirty days.
    pub month: Sum,
}
impl Feed {
    pub fn running(&self) -> usize {
        self.tasks.iter().filter(|t| t.running()).count()
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Task {
    pub status: String,
    pub tokens: u64,
    pub turn_tokens: u64,
    pub updated: u64,
    pub limits: [Option<Limit>; 2],
    /// The last answer that was counted, and what it came to: its lines repeat the count.
    pub answer: (String, u64),
}
pub fn count(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1000..=999999 => format!("{:.1}k", n as f64 / 1e3),
        1000000..=999999999 => format!("{:.2}M", n as f64 / 1e6),
        _ => format!("{:.2}B", n as f64 / 1e9),
    }
}
impl Task {
    pub fn running(&self) -> bool {
        self.status == "Running" && epoch().saturating_sub(self.updated) < 300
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
                self.status = "Running".into()
            }
            "task_complete" => self.status = "Done".into(),
            "turn_aborted" => self.status = "Stopped".into(),
            "token_count" => {
                let info = &p["info"];
                if let Some(n) = info["total_token_usage"]["total_tokens"].as_u64() {
                    self.tokens = n
                }
                let limits = &p["rate_limits"];
                if limits["limit_id"].as_str().unwrap_or("codex") == "codex" {
                    for (i, kind) in ["primary", "secondary"].iter().enumerate() {
                        if let Some(l) = Limit::parse(&limits[*kind], self.updated) {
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
                self.status = "Stopped".into()
            } else if m["content"][0]["type"] == "tool_result" {
                self.status = "Running".into()
            } else if !(flag("isMeta") || flag("isCompactSummary") || said("<local-command") || said("<command-name")) {
                self.status = "Running".into();
                self.turn_tokens = 0
            }
            return;
        }
        let part = |k: &str| m["usage"][k].as_u64().unwrap_or(0);
        let total = part("input_tokens") + part("cache_creation_input_tokens") + part("cache_read_input_tokens") + part("output_tokens");
        let id = m["id"].as_str().unwrap_or_default();
        let before = if self.answer.0 == id { self.answer.1 } else { 0 };
        let more = total.saturating_sub(before);
        self.tokens += more;
        self.turn_tokens += more;
        self.answer = (id.into(), total.max(before));
        if matches!(m["stop_reason"].as_str(), Some("end_turn" | "stop_sequence")) {
            self.status = "Done".into()
        } else {
            self.status = "Running".into()
        }
    }
}
/// A log that is read as it grows.
#[derive(Default)]
struct Log {
    offset: u64,
    /// When something new was last found in it.
    grew: u64,
    task: Task,
    /// The model of the last line that named one.
    model: String,
}
/// How one AI keeps its logs.
struct Kind {
    /// It keeps them open while a session is, so Windows tells late that something was written.
    open: bool,
    /// Where they are, and how many folders further down at most.
    folders: Vec<(PathBuf, usize)>,
    wanted: fn(&str) -> bool,
    line: fn(&mut Log, &mut Ledger, &mut Vec<Notice>, &Value),
}
impl Log {
    fn lively(&self, now: u64) -> bool {
        self.grew + LIVELY > now || (self.task.status == "Running" && self.task.updated + LIVELY > now)
    }
}
/// What all the logs of one AI come to.
#[derive(Default)]
struct Books {
    /// All that were written to lately and when that was, the newest first.
    files: Vec<(u64, PathBuf)>,
    logs: HashMap<PathBuf, Log>,
    ledger: Ledger,
    notices: Vec<Notice>,
}
/// Longer than this is not counted.
const DAYS: u64 = 30;
/// A log that grew in the last half hour may grow again unnoticed.
const LIVELY: u64 = 1800;
/// So do the newest of the last day where they are kept open, however long they have been silent.
const NEWEST: usize = 5;
/// All logs written to lately, the newest first. `depth` folders below are looked into.
fn logs(root: &Path, depth: usize, since: u64, list: &mut Vec<(u64, PathBuf)>) {
    for e in fs::read_dir(root).into_iter().flatten().flatten() {
        let path = e.path();
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            if depth > 0 {
                logs(&path, depth - 1, since, list)
            }
        } else if path.extension().is_some_and(|x| x == "jsonl") {
            let time = modified(&e);
            if time >= since {
                list.push((time, path))
            }
        }
    }
}
impl Books {
    /// Read what is new in the files that were `written`, or in all there are. False if that is nothing.
    fn read(&mut self, kind: &Kind, written: Option<&[PathBuf]>) -> bool {
        let now = epoch();
        let mut news = false;
        if let Some(list) = written {
            for path in list.iter().filter(|p| p.extension().is_some_and(|x| x == "jsonl")) {
                if !path.exists() {
                    // Taken away or moved, which is told in the same way.
                    self.files.retain(|f| f.1 != *path);
                    news |= self.logs.remove(path).is_some();
                    continue;
                }
                match self.files.iter_mut().find(|f| f.1 == *path) {
                    Some(f) => f.0 = now,
                    None => self.files.push((now, path.clone())),
                }
            }
        } else {
            self.files.clear();
            for (folder, depth) in &kind.folders {
                logs(folder, *depth, now.saturating_sub((DAYS + 1) * 86400), &mut self.files)
            }
            let there: HashSet<&PathBuf> = self.files.iter().map(|f| &f.1).collect();
            self.logs.retain(|k, _| there.contains(k));
        }
        self.files.sort_by_key(|f| std::cmp::Reverse(f.0));
        for (i, (time, path)) in self.files.iter().enumerate() {
            let near = kind.open && i < NEWEST && time + 86400 > now;
            if written.is_some_and(|w| !near && !w.contains(path) && !self.logs.get(path).is_some_and(|l| l.lively(now))) {
                continue;
            }
            let log = self.logs.entry(path.clone()).or_default();
            let before = log.offset;
            follow(path, log, kind.wanted, |log, v| (kind.line)(log, &mut self.ledger, &mut self.notices, v));
            if log.offset != before {
                news = true;
                // What was there before the first look says nothing about now.
                if before > 0 || written.is_some() {
                    log.grew = now
                }
            }
        }
        news
    }
    /// Whether one of them may grow unnoticed.
    fn lively(&self, kind: &Kind) -> bool {
        let now = epoch();
        self.logs.values().any(|l| l.lively(now)) || (kind.open && self.files.first().is_some_and(|f| f.0 + 86400 > now))
    }
    /// The sums, if there is anything new in them.
    fn sums(&mut self, day: &mut u64, feed: &mut Feed) {
        let start = midnight(epoch(), 0);
        if std::mem::take(&mut self.ledger.changed) || *day != start {
            *day = start;
            let month = midnight(epoch(), DAYS - 1);
            self.ledger.forget(month.saturating_sub(86400));
            feed.today = self.ledger.since(start);
            feed.month = self.ledger.since(month)
        }
    }
    /// The newest tasks, the running ones first.
    fn tasks(&self, own: impl Fn(&Path) -> bool) -> Vec<Task> {
        let files = self.files.iter().filter(|(_, p)| own(p)).take(10);
        let mut list: Vec<Task> = files
            .filter_map(|(time, p)| {
                let mut task = self.logs.get(p)?.task.clone();
                // Opened and never used.
                if task.updated == 0 {
                    return None;
                }
                task.updated = task.updated.max(if task.status == "Running" { *time } else { 0 });
                Some(task)
            })
            .collect();
        list.sort_by_key(|t| std::cmp::Reverse((t.running(), t.updated)));
        list
    }
}
fn follow(path: &Path, log: &mut Log, wanted: fn(&str) -> bool, mut update: impl FnMut(&mut Log, &Value)) {
    let Ok(mut f) = File::open(path) else { return };
    let size = f.metadata().map(|m| m.len()).unwrap_or(0);
    if size == log.offset {
        return;
    }
    if size < log.offset {
        *log = Log::default()
    }
    if f.seek(SeekFrom::Start(log.offset)).is_err() {
        return;
    }
    let mut reader = BufReader::with_capacity(1 << 16, f);
    let mut line = String::new();
    loop {
        line.clear();
        let Ok(n) = reader.read_line(&mut line) else {
            break;
        };
        if n == 0 || !line.ends_with('\n') {
            break;
        }
        log.offset += n as u64;
        if !wanted(&line) {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(&line) {
            update(log, &v)
        }
    }
}
fn codex_line(line: &str) -> bool {
    line.contains("\"token_usage_record\"")
        || line.contains("\"type\":\"turn_context\"")
        || line.contains("\"event_msg\"") && ["\"token_count\"", "\"task_started\"", "\"task_complete\"", "\"turn_aborted\""].iter().any(|key| line.contains(key))
}
fn codex(log: &mut Log, ledger: &mut Ledger, _: &mut Vec<Notice>, v: &Value) {
    let p = &v["payload"];
    match v["type"].as_str().unwrap_or_default() {
        "turn_context" => {
            if let Some(model) = p["model"].as_str() {
                log.model = model.into()
            }
        }
        kind @ ("event_msg" | "token_usage_record") => {
            log.task.update(v);
            if kind == "token_usage_record" {
                let model = p["model"].as_str().unwrap_or(&log.model);
                let at = v["timestamp"].as_str().and_then(timestamp).unwrap_or(0);
                ledger.add(p["response_id"].as_str().unwrap_or_default(), at, model, Parts::codex(&p["usage"]))
            }
        }
        _ => {}
    }
}
/// Only the conversation's own lines are looked at. Those about requests and accounts are passed over unread.
fn claude_line(line: &str) -> bool {
    ["\"type\":\"assistant\"", "\"type\":\"user\""].iter().any(|k| line.contains(k))
        && !["\"type\":\"api-request", "\"type\":\"bridge-session\""].iter().any(|k| line.contains(k))
}
fn claude(log: &mut Log, ledger: &mut Ledger, notices: &mut Vec<Notice>, v: &Value) {
    log.task.claude(v);
    if v["type"] != "assistant" {
        return;
    }
    let m = &v["message"];
    let at = v["timestamp"].as_str().and_then(timestamp).unwrap_or(0);
    match m["model"].as_str() {
        // Words of the program itself, not of the conversation.
        Some("<synthetic>") => {
            let said = m["content"][0]["text"].as_str().and_then(|s| notice(s, at));
            notices.extend(said.filter(|n| !notices.contains(n)));
            return;
        }
        Some(model) => log.model = model.into(),
        None => {}
    }
    ledger.add(m["id"].as_str().unwrap_or_default(), at, &log.model, Parts::claude(&m["usage"]))
}
/// "You've hit your 5-hour limit · resets 2:10pm (Europe/London)", said at `at`. Others name a day as well: "resets Jan 4, 5pm".
fn notice(text: &str, at: u64) -> Option<Notice> {
    let text = text.to_lowercase();
    let (what, when) = text.split_once("resets ")?;
    if !what.contains("limit") || at == 0 {
        return None;
    }
    let minutes = if what.contains("5-hour") || what.contains("session") {
        300
    } else if what.contains("week") && !["opus", "sonnet", "fable"].iter().any(|m| what.contains(m)) {
        10080
    } else {
        return None;
    };
    let when = when.split('(').next()?.replace([',', '.'], " ");
    let words: Vec<_> = when.split_whitespace().filter(|w| *w != "at").collect();
    let time = words.last()?;
    let (digits, afternoon) = match (time.strip_suffix("pm"), time.strip_suffix("am")) {
        (Some(t), _) => (t, 12),
        (_, Some(t)) => (t, 0),
        _ => return None,
    };
    let (hour, minute) = digits.split_once(':').unwrap_or((digits, "0"));
    let (hour, minute) = (hour.parse::<u64>().ok()? % 12 + afternoon, minute.parse::<u64>().ok()?);
    let of_day = hour * 3600 + minute * 60;
    let today = midnight(at, 0);
    let day = match words[..] {
        [_] => (0..2).map(|d| today + d * 86400).find(|d| d + of_day >= at)?,
        [month, number, _] => {
            let months = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
            let month = months.iter().position(|m| month.starts_with(m))? as u16 + 1;
            let number = number.parse::<u16>().ok()?;
            // Noon, so that a change of the clocks does not lead to the day before.
            (0..9).map(|d| midnight(today + d * 86400 + 43200, 0)).find(|d| (local(*d).wMonth, local(*d).wDay) == (month, number))?
        }
        _ => return None,
    };
    Some(Notice { at, minutes, reset: day + of_day })
}
fn modified(e: &fs::DirEntry) -> u64 {
    let time = e.metadata().ok().and_then(|m| m.modified().ok());
    time.and_then(|v| v.duration_since(UNIX_EPOCH).ok()).unwrap_or_default().as_secs()
}
/// The readings of the plan the Claude app has written down.
fn claude_samples(json: &str) -> Vec<Sample> {
    let v: Value = serde_json::from_str(json).unwrap_or_default();
    let samples = v["samples"].as_array().into_iter().flatten();
    samples
        .filter_map(|s| Some((s["t"].as_f64()? as u64 / 1000, ["fh", "sd"].map(|k| s["u"][k].as_f64().map(|v| v.clamp(0., 100.))))))
        .collect()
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
fn home(variable: &str, folder: &str) -> PathBuf {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(folder))
}
/// The shortest time between two looks, and the longest until one goes through everything.
const STEP: Duration = Duration::from_secs(2);
const ROUND: Duration = Duration::from_secs(30);
/// Look when a log was written, and now and then at all of them. Tells only what is new.
fn feed(kind: Kind, mut sum: impl FnMut(&mut Books, &mut Feed, &mut u64) + Send + 'static) -> Receiver<Feed> {
    let (tx, rx) = mpsc::channel();
    let (tell, written) = mpsc::channel();
    for (folder, _) in &kind.folders {
        let tell = tell.clone();
        folders::watch(folder.clone(), move |files| tell.send(files).is_ok())
    }
    livepixel_platform::util::thread("AI logs", move || {
        let (mut books, mut now, mut day) = (Books::default(), Feed::default(), 0);
        let mut told = None;
        // The files written since the last look, or nothing for a look at all of them.
        let (mut files, mut round) = (None, Instant::now());
        loop {
            if files.is_none() {
                round = Instant::now()
            }
            if books.read(&kind, files.as_deref()) || files.is_none() {
                sum(&mut books, &mut now, &mut day);
                if told.as_ref() != Some(&now) {
                    told = Some(now.clone());
                    if tx.send(now.clone()).is_err() {
                        break;
                    }
                    crate::shell::news()
                }
            }
            thread::sleep(STEP);
            let rest = if books.lively(&kind) { Duration::ZERO } else { ROUND.saturating_sub(round.elapsed()) };
            let first = written.recv_timeout(rest).ok();
            // One `None` among them, and everything has to be looked at.
            let new: Option<Vec<_>> = first.into_iter().chain(written.try_iter()).collect();
            files = new.map(|l| l.concat()).filter(|_| round.elapsed() < ROUND)
        }
    });
    rx
}
/// The sessions of Claude Code on this computer, with the helpers they called in.
pub fn watch_claude() -> Receiver<Feed> {
    let root = home("CLAUDE_CONFIG_DIR", ".claude").join("projects");
    feed(Kind { open: false, folders: vec![(root.clone(), 5)], wanted: claude_line, line: claude }, move |books, now, day| {
        // The logs of helpers lie deeper than those of the sessions.
        now.tasks = books.tasks(|p| p.parent().and_then(Path::parent) == Some(&*root));
        books.sums(day, now);
        let samples = claude_history().and_then(|f| fs::read_to_string(f).ok()).map_or(vec![], |s| claude_samples(&s));
        now.limits = plan(&books.ledger.uses(), &books.notices, &samples, epoch());
        for l in now.limits.iter_mut().flatten().filter(|l| l.guess || l.used == Some(0.)) {
            // Worked out for this moment; that alone is no news.
            l.seen = 0;
            l.used = l.used.map(f64::round)
        }
    })
}
pub fn watch() -> Receiver<Feed> {
    let root = home("CODEX_HOME", ".codex");
    let folders = ["sessions", "archived_sessions"].map(|f| (root.join(f), 3)).into();
    feed(Kind { open: true, folders, wanted: codex_line, line: codex }, |books, now, day| {
        now.tasks = books.tasks(|_| true);
        books.sums(day, now);
        // Every task has seen its own reading; the last one counts.
        now.limits = [0, 1].map(|i| books.logs.values().filter_map(|l| l.task.limits[i].clone()).max_by_key(|l| l.seen));
        for t in &mut now.tasks {
            t.limits = [None, None]
        }
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn log_clock() {
        assert_eq!(timestamp("2026-12-28T10:05:28.122Z"), Some(1798452328));
        assert_eq!(timestamp("invalid"), None)
    }
    fn tell(name: &str, feed: Receiver<Feed>) -> Feed {
        let begun = std::time::Instant::now();
        let f = feed.recv_timeout(Duration::from_secs(40)).unwrap();
        println!("{name}: first after {:?}, {} tasks, {} running", begun.elapsed(), f.tasks.len(), f.running());
        println!("  today {} {} · {DAYS} days {} {}", count(f.today.tokens), f.today.money(), count(f.month.tokens), f.month.money());
        for l in f.limits.iter().flatten() {
            println!("  {} · {} · {} · read {}", l.name(), l.share(), l.reset_time(), if l.seen > 0 { clock(l.seen) } else { "now".into() })
        }
        f
    }
    /// What every part of a look costs: `cargo test --release -p livepixel cost_ -- --ignored --nocapture --test-threads 1`.
    #[test]
    #[ignore = "Times the logs of this computer"]
    fn cost_of_logs() {
        use crate::cost::time;
        for (name, kind) in [
            ("Claude", Kind { open: false, folders: vec![(home("CLAUDE_CONFIG_DIR", ".claude").join("projects"), 5)], wanted: claude_line, line: claude }),
            ("Codex", Kind { open: true, folders: vec![(home("CODEX_HOME", ".codex").join("sessions"), 3)], wanted: codex_line, line: codex }),
        ] {
            let mut books = Books::default();
            time(&format!("{name}: read all logs"), 1, || { books.read(&kind, None); });
            time(&format!("{name}: look at all of them again"), 20, || { books.read(&kind, None); });
            let one = [books.files[0].1.clone()];
            time(&format!("{name}: look at one that was written"), 30, || { books.read(&kind, Some(&one)); });
            time(&format!("{name}: uses"), 20, || drop(std::hint::black_box(books.ledger.uses())));
            time(&format!("{name}: sums"), 20, || {
                books.ledger.changed = true;
                books.sums(&mut 0, &mut Feed::default())
            });
            let read = || claude_history().and_then(|f| fs::read_to_string(f).ok()).map_or(vec![], |s| claude_samples(&s));
            let samples = read();
            time(&format!("{name}: readings of the app"), 20, || drop(read()));
            time(&format!("{name}: plan"), 20, || drop(plan(&books.ledger.uses(), &books.notices, &samples, epoch())));
            time(&format!("{name}: tasks"), 20, || drop(books.tasks(|_| true)));
        }
    }
    #[test]
    #[ignore = "Local Codex integration"]
    fn local_feed() {
        let f = tell("Codex", watch());
        assert!(f.month.tokens > 0 && f.month.cost > 0. && f.limits[0].is_some());
    }
    #[test]
    #[ignore = "Local Claude Code integration"]
    fn local_claude_feed() {
        let f = tell("Claude", watch_claude());
        assert!(f.month.tokens > 0 && f.month.cost > 0. && f.tasks.iter().any(|t| t.tokens > 0));
    }
    #[test]
    fn limit_notices() {
        // 11:18 of a day in winter, whatever the clock here says about it.
        let at = midnight(1798452328, 0) + 11 * 3600 + 18 * 60;
        let day = midnight(at, 0);
        let n = notice("You've hit your 5-hour limit · resets 2:10pm (Europe/London)", at).unwrap();
        assert_eq!((n.minutes, n.reset), (300, day + 14 * 3600 + 600));
        let n = notice("You've hit your 5-hour limit · resets 1am (Europe/London)", at).unwrap();
        assert_eq!(n.reset, day + 25 * 3600);
        let later = local(day + 4 * 86400 + 43200);
        let month = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][later.wMonth as usize - 1];
        let n = notice(&format!("You've hit your weekly limit · resets {month} {}, 12:30pm (Europe/London)", later.wDay), at).unwrap();
        assert_eq!((n.minutes, n.reset), (10080, day + 4 * 86400 + 12 * 3600 + 1800));
        assert_eq!(notice("You've hit your weekly limit for Opus · resets 1am", at), None);
        assert_eq!(notice("No response requested.", at), None);
    }
    #[test]
    fn logs_are_counted_once_and_followed() {
        let dir = std::env::temp_dir().join(format!("livepixel-books-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("project/session/subagents")).unwrap();
        let answer = |id: &str, model: &str| format!(r#"{{"type":"assistant","timestamp":"2026-12-28T10:05:05.0Z","message":{{"id":"{id}",{model}"stop_reason":"end_turn","usage":{{"input_tokens":1000000}}}}}}"#) + "\n";
        let opus = r#""model":"claude-opus-5-6","#;
        // A continued session repeats the first answer; one line names no model.
        fs::write(dir.join("project/one.jsonl"), answer("a", opus)).unwrap();
        fs::write(dir.join("project/two.jsonl"), answer("a", opus) + &answer("b", "")).unwrap();
        fs::write(dir.join("project/session/subagents/three.jsonl"), answer("c", opus) + "{unfinished").unwrap();
        let mut books = Books::default();
        let kind = Kind { open: false, folders: vec![(dir.clone(), 5)], wanted: claude_line, line: claude };
        let look = |books: &mut Books, written: Option<&[PathBuf]>, tasks| {
            let news = books.read(&kind, written);
            assert_eq!(books.tasks(|p| p.parent().and_then(Path::parent) == Some(&*dir)).len(), tasks);
            (news, books.ledger.since(0).tokens)
        };
        assert_eq!(look(&mut books, None, 2), (true, 3_000_000));
        let sum = books.ledger.since(0);
        assert_eq!((sum.cost, sum.more, books.lively(&kind)), (12., false, false));
        use std::io::Write;
        let two = dir.join("project/two.jsonl");
        let more = |id: &str| fs::OpenOptions::new().append(true).open(&two).unwrap().write_all(answer(id, opus).as_bytes()).unwrap();
        more("d");
        assert_eq!((look(&mut books, None, 2), look(&mut books, None, 2)), ((true, 4_000_000), (false, 4_000_000)));
        // It may grow again without a word, so it is looked at although another one was named. A folder is no log.
        assert!(books.lively(&kind));
        more("e");
        assert_eq!(look(&mut books, Some(&[dir.join("project")]), 2), (true, 5_000_000));
        // One that was not there before.
        let three = dir.join("project/three.jsonl");
        fs::write(&three, answer("f", opus)).unwrap();
        assert_eq!(look(&mut books, Some(&[three.clone(), three.clone()]), 3), (true, 6_000_000));
        // One that was taken away is gone at once. What it had cost stays.
        fs::remove_file(&three).unwrap();
        assert_eq!(look(&mut books, Some(&[three.clone()]), 2), (true, 6_000_000));
        assert_eq!(look(&mut books, Some(&[three]), 2), (false, 6_000_000));
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn a_log_that_is_kept_open_is_looked_at_without_a_word() {
        let dir = std::env::temp_dir().join(format!("livepixel-open-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let line = |s: &str| format!(r#"{{"type":"event_msg","timestamp":"2026-12-28T10:05:05.0Z","payload":{{"type":"{s}"}}}}"#) + "\n";
        for i in 0..NEWEST + 2 {
            fs::write(dir.join(format!("{i}.jsonl")), line("task_complete")).unwrap()
        }
        for (open, seen) in [(true, NEWEST), (false, 0)] {
            let kind = Kind { open, folders: vec![(dir.clone(), 3)], wanted: codex_line, line: codex };
            let mut books = Books::default();
            books.read(&kind, None);
            // Written before anybody looked, so none of them has grown since.
            assert_eq!((books.lively(&kind), books.read(&kind, Some(&[]))), (open, false));
            for (_, path) in books.files.clone() {
                use std::io::Write;
                fs::OpenOptions::new().append(true).open(path).unwrap().write_all(line("task_started").as_bytes()).unwrap()
            }
            assert_eq!(books.read(&kind, Some(&[])), open);
            assert_eq!(books.logs.values().filter(|l| l.grew > 0).count(), seen);
        }
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn claude_sessions() {
        let mut t = Task::default();
        let say = |t: &mut Task, s: &str| {
            assert!(claude_line(s), "{s}");
            t.claude(&serde_json::from_str(s).unwrap())
        };
        say(&mut t, r#"{"type":"user","timestamp":"2026-12-28T10:05:00.0Z","message":{"content":"hello"}}"#);
        assert_eq!((t.status.as_str(), t.updated), ("Running", 1798452300));
        // The same answer over two lines is counted once.
        for _ in 0..2 {
            say(&mut t, r#"{"type":"assistant","timestamp":"2026-12-28T10:05:05.0Z","message":{"id":"a","stop_reason":"tool_use","usage":{"input_tokens":10,"cache_creation_input_tokens":200,"cache_read_input_tokens":3000,"output_tokens":40}}}"#);
        }
        assert_eq!((t.tokens, t.turn_tokens), (3250, 3250));
        say(&mut t, r#"{"type":"user","timestamp":"2026-12-28T10:05:06.0Z","message":{"content":[{"type":"tool_result","content":"x"}]}}"#);
        assert_eq!((t.status.as_str(), t.turn_tokens), ("Running", 3250));
        say(&mut t, r#"{"type":"assistant","timestamp":"2026-12-28T10:05:28.0Z","message":{"id":"b","stop_reason":"end_turn","usage":{"input_tokens":5,"output_tokens":5}}}"#);
        assert_eq!((t.status.as_str(), t.updated, t.tokens), ("Done", 1798452328, 3260));
        // Its own commands start nothing.
        say(&mut t, r#"{"type":"user","timestamp":"2026-12-28T10:06:00.0Z","message":{"content":"<command-name>/compact</command-name>"}}"#);
        assert_eq!(t.status, "Done");
        say(&mut t, r#"{"type":"user","timestamp":"2026-12-28T10:07:00.0Z","message":{"content":"again"}}"#);
        assert_eq!((t.status.as_str(), t.turn_tokens), ("Running", 0));
        say(&mut t, r#"{"type":"user","timestamp":"2026-12-28T10:07:09.0Z","message":{"content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#);
        assert_eq!(t.status, "Stopped");
        assert!(!claude_line(r#"{"type":"api-request-route","of":{"type":"user"}}"#));
        assert!(!claude_line(r#"{"type":"bridge-session"}"#));
    }
    #[test]
    fn claude_plan() {
        let json = r#"{"samples":[{"t":2000000,"u":{"fh":80,"sd":140}},{"t":1000000,"u":{"sd":1}},{"u":{}}]}"#;
        assert_eq!(claude_samples(json), [(2000, [Some(80.), Some(100.)]), (1000, [None, Some(1.)])]);
        assert!(claude_samples("no").is_empty());
    }
    #[test]
    fn limits_say_what_is_left() {
        let l = |used, reset, about, minutes| Limit { used, reset, about, guess: about, minutes, seen: 1 };
        let soon = epoch() + 60;
        let one = l(Some(46.4), soon, true, 300);
        assert_eq!((one.name(), one.share(), one.reset_time()), ("5 h".into(), "~54% left".into(), format!("Resets ~{}", clock(soon))));
        let one = l(Some(86.), soon + 3 * 86400, false, 10080);
        assert_eq!((one.share(), one.reset_time()), ("14% left".into(), format!("Resets {}", clock(soon + 3 * 86400))));
        // Only the day of a week that was worked out.
        assert_eq!(l(Some(1.), soon + 3 * 86400, true, 10080).reset_time().len(), "Resets ~01/01".len());
        // Its time has passed.
        assert_eq!((l(Some(99.), 5, true, 300).share(), l(Some(99.), 5, true, 300).reset_time()), ("100% left".into(), "Starts when used".into()));
        assert_eq!((l(None, 0, false, 10080).share(), l(None, 0, false, 10080).reset_time()), ("Not known".into(), "Reset not known".into()));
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
        assert_eq!(task.limits[0].as_ref().unwrap().share(), "100% left");
        assert!(task.limits[1].is_none());
        task.update(&serde_json::from_str(r#"{"payload":{"type":"task_complete"}}"#).unwrap());
        assert!(!task.running())
    }
}
