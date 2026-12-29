//! What each program sends and receives. Windows gives the exact flow of every program to administrators only.
//! Two things it tells everybody: how many bytes a process has moved so far, both ways together, and how much each
//! app has downloaded and uploaded over some time, as in its own settings. That second list is some minutes behind.
use crate::util::{file_stem, local_now, now, thread};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Foundation::DateTime;
use windows::Networking::Connectivity::*;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::QueryDosDeviceW;

#[link(name = "ntdll", kind = "raw-dylib")]
extern "system" {
    fn NtQueryInformationProcess(process: HANDLE, class: i32, out: *mut c_void, size: u32, got: *mut u32) -> i32;
}
/// Bytes a process has sent and received since it started. Not documented; `None` where Windows does not know it.
pub fn moved(process: HANDLE) -> Option<u64> {
    const ENERGY: i32 = 76;
    let mut v = [0u64; 34];
    let done = unsafe { NtQueryInformationProcess(process, ENERGY, v.as_mut_ptr().cast(), size_of_val(&v) as u32, std::ptr::null_mut()) };
    (done == 0).then_some(v[11])
}

/// One name for all processes of an app: the package it is from, or the name of its file.
pub fn key(path: &str) -> String {
    let path = path.to_lowercase();
    let package = path.split_once(r"\windowsapps\").and_then(|p| p.1.split('\\').next());
    if let Some((name, publisher)) = package.and_then(|p| Some((p.split('_').next()?, p.rsplit('_').next()?))) {
        return format!("{name}_{publisher}");
    }
    if path.contains('\\') { file_stem(&path) } else { path }
}
/// `\device\harddiskvolume3\…` as `c:\…`.
fn with_letter(path: &str, drives: &[(char, String)]) -> Option<String> {
    drives.iter().find_map(|(letter, device)| Some(format!("{letter}:{}", path.strip_prefix(device.as_str()).filter(|r| r.starts_with('\\'))?)))
}
fn drives() -> Vec<(char, String)> {
    let device = |letter: char| {
        let mut b = [0u16; 260];
        let n = unsafe { QueryDosDeviceW(&HSTRING::from(format!("{letter}:")), Some(&mut b)) };
        (n > 0).then(|| (letter.to_ascii_lowercase(), crate::util::text(&b).to_lowercase()))
    };
    crate::stats::fixed().into_iter().filter_map(device).collect()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Amount {
    pub down: u64,
    pub up: u64,
    /// The program, if it is still there.
    pub exe: String,
}
fn since_midnight() -> Result<HashMap<String, Amount>> {
    let (utc, local) = (now(), local_now());
    let time = |unix: i64| DateTime { UniversalTime: (unix + 11_644_473_600) * 10_000_000 };
    let profile = NetworkInformation::GetInternetConnectionProfile()?;
    let any = NetworkUsageStates { Roaming: TriStates::DoNotCare, Shared: TriStates::DoNotCare };
    let list = profile.GetAttributedNetworkUsageAsync(time(utc - local.rem_euclid(86400)), time(utc), any)?.join()?;
    let drives = drives();
    let mut out: HashMap<String, Amount> = HashMap::new();
    let mut most: HashMap<String, u64> = HashMap::new();
    for u in list {
        let id = u.AttributionId()?.to_string().to_lowercase();
        if id.is_empty() {
            continue;
        }
        let path = with_letter(&id, &drives);
        let name = key(path.as_deref().unwrap_or(&id));
        let (down, up) = (u.BytesReceived()?, u.BytesSent()?);
        let a = out.entry(name.clone()).or_default();
        a.down += down;
        a.up += up;
        let top = most.entry(name).or_default();
        if let Some(p) = path.filter(|p| (a.exe.is_empty() || down + up > *top) && std::path::Path::new(p).is_file()) {
            a.exe = p;
            *top = down + up;
        }
    }
    Ok(out)
}

/// The amounts of today. Asking takes half a second, so it is done on the side, and once a minute.
#[derive(Default)]
pub struct Today {
    list: Arc<Mutex<HashMap<String, Amount>>>,
    asked: Option<Instant>,
    busy: Arc<AtomicBool>,
}
impl Today {
    pub fn look(&mut self) -> HashMap<String, Amount> {
        if self.asked.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) && !self.busy.swap(true, SeqCst) {
            self.asked = Some(Instant::now());
            let (list, busy) = (self.list.clone(), self.busy.clone());
            thread("traffic", move || {
                if let (Ok(new), Ok(mut list)) = (since_midnight(), list.lock()) {
                    *list = new;
                }
                busy.store(false, SeqCst);
            });
        }
        self.list.lock().map(|l| l.clone()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn processes_of_one_app_share_a_name() {
        assert_eq!(key(r"C:\Program Files\WindowsApps\OpenAI.Codex_26.1.0.0_x64__2p2nqsd0c76g0\app\Codex.exe"), "openai.codex_2p2nqsd0c76g0");
        assert_eq!(key("OpenAI.Codex_2p2nqsd0c76g0"), "openai.codex_2p2nqsd0c76g0");
        assert_eq!(key(r"C:\Apps\app-1.2\Claude.exe"), key(r"c:\apps\app-1.3\claude.exe"));
    }
    #[test]
    fn devices_get_their_letter() {
        let drives = [('d', r"\device\harddiskvolume3".to_string()), ('c', r"\device\harddiskvolume30".into())];
        assert_eq!(with_letter(r"\device\harddiskvolume30\a\b.exe", &drives).as_deref(), Some(r"c:\a\b.exe"));
        assert_eq!(with_letter("some.package", &drives), None);
    }
    #[test]
    #[ignore = "Reads this computer"]
    fn live() {
        let mut s = crate::stats::Sampler::default();
        for _ in 0..8 {
            let list = s.top_network(6);
            std::thread::sleep(Duration::from_millis(1000));
            println!("---");
            for p in list {
                println!("{:>9.0} B/s  down {:>11} up {:>11}  {}", p.net, p.today.0, p.today.1, file_stem(&p.exe));
            }
        }
        let list = s.top_network(6);
        assert!(!list.is_empty() && list.iter().any(|p| p.today.0 > 0));
    }
}
