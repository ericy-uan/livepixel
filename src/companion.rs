//! OpenCapture is a program of its own. Here it is found, asked whether it still answers, and started again when not.
use std::{
    path::Path,
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};
use windows::{
    core::{w, PWSTR},
    Win32::{
        Foundation::*,
        System::{Diagnostics::ToolHelp::*, Threading::*},
        UI::WindowsAndMessaging::*,
    },
};
const REQUEST: u32 = WM_APP + 76;
/// It finishes a recording first, then it closes.
const LEAVE: usize = 4;
/// Means nothing to it, but it answers.
const HELLO: usize = 99;

pub fn window() -> Option<HWND> {
    unsafe { FindWindowW(None, w!("OpenCapture.LivePixel.Settings.1")).ok() }
}
/// The screen is frozen to choose what to capture. The picture on it shows the island and the taskbar already.
pub fn frozen() -> bool {
    unsafe { FindWindowW(w!("OpenCapture.Window"), w!("OpenCapture frozen screen")).is_ok_and(|h| IsWindowVisible(h).as_bool()) }
}
/// `None` when nobody answers in time. A window alone says little: that of a stuck program is still there.
pub fn ask(command: usize, ms: u32) -> Option<usize> {
    let h = window()?;
    let mut result = 0;
    let done = unsafe {
        SendMessageTimeoutW(h, REQUEST, WPARAM(command), LPARAM(0), SMTO_ABORTIFHUNG | SMTO_BLOCK, ms, Some(&mut result))
    };
    (done.0 != 0).then_some(result)
}
fn answers() -> bool {
    // One slow moment is not enough to close it.
    let until = Instant::now() + Duration::from_secs(6);
    while window().is_some() {
        if ask(HELLO, 1500).is_some() {
            return true;
        }
        if Instant::now() > until {
            break;
        }
        thread::sleep(Duration::from_millis(250));
    }
    false
}

struct Process(HANDLE);
impl Drop for Process {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}
impl Process {
    /// Only if it is that very program.
    fn open(pid: u32, program: &Path) -> Option<Self> {
        unsafe {
            let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE;
            let p = Self(OpenProcess(access, false, pid).ok()?);
            let mut name = [0u16; 1024];
            let mut n = name.len() as u32;
            QueryFullProcessImageNameW(p.0, PROCESS_NAME_WIN32, PWSTR(name.as_mut_ptr()), &mut n).ok()?;
            let path = String::from_utf16_lossy(&name[..n as usize]);
            path.eq_ignore_ascii_case(&program.to_string_lossy()).then_some(p)
        }
    }
    fn gone(&self, ms: u32) -> bool {
        unsafe { WaitForSingleObject(self.0, ms) == WAIT_OBJECT_0 }
    }
    fn end(&self) -> bool {
        unsafe { TerminateProcess(self.0, 1).is_ok() && self.gone(5000) }
    }
}
fn running(program: &Path) -> Vec<Process> {
    let mut found = vec![];
    let Some(name) = program.file_name().map(|n| n.to_string_lossy().into_owned()) else { return found };
    unsafe {
        let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return found };
        let list = Process(list);
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(list.0, &mut e).is_ok();
        while more {
            let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            if String::from_utf16_lossy(&e.szExeFile[..n]).eq_ignore_ascii_case(&name) {
                found.extend(Process::open(e.th32ProcessID, program));
            }
            more = Process32NextW(list.0, &mut e).is_ok();
        }
    }
    found
}

static ONE: Mutex<()> = Mutex::new(());
/// Have it running and answering. With `again` it is closed first, even when it seems well. Takes seconds; not for a thread with windows.
pub fn ready(again: bool) -> Result<(), &'static str> {
    let _one = ONE.lock();
    if !again && answers() {
        return Ok(());
    }
    let program = crate::capture_home().join("OpenCapture.exe");
    let mut old = running(&program);
    if !old.is_empty() && window().is_none() {
        // It may only just be starting.
        for _ in 0..50 {
            if window().is_some() || old.iter().all(|p| p.gone(0)) {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        if !again && answers() {
            return Ok(());
        }
        old = running(&program);
    }
    if !old.is_empty() {
        match answers().then(|| ask(LEAVE, 3000)).flatten() {
            Some(1) => {
                if !old.iter().all(|p| p.gone(30_000)) {
                    return Err("OpenCapture is still finishing a recording. Try again in a moment.");
                }
            }
            // An older version knows no such request. Nothing is ended that is well.
            Some(_) => return Err("Close OpenCapture from the notification area, then start it again."),
            None => {
                if !old.iter().all(|p| p.gone(0) || p.end()) {
                    return Err("Windows could not close OpenCapture.");
                }
            }
        }
    }
    drop(old);
    std::process::Command::new(&program)
        .arg("--startup")
        .current_dir(crate::capture_home())
        .spawn()
        .map_err(|_| "Could not start OpenCapture.")?;
    for _ in 0..150 {
        thread::sleep(Duration::from_millis(100));
        if ask(HELLO, 1500).is_some() {
            return Ok(());
        }
    }
    Err("OpenCapture was started, but does not answer yet.")
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Restarts the installed OpenCapture twice"]
    fn live_restart() {
        let owner = || unsafe {
            let mut pid = 0;
            let thread = GetWindowThreadProcessId(window().unwrap(), Some(&mut pid));
            (pid, thread)
        };
        let first = owner().0;
        let timed = |again| {
            let t = Instant::now();
            ready(again).unwrap();
            println!("again {again}: {:.1} s", t.elapsed().as_secs_f32());
        };
        timed(false);
        assert_eq!(owner().0, first, "a healthy one is left alone");
        timed(true);
        let (second, thread) = owner();
        assert_ne!(second, first);
        // As if it hung: its window is still there, but nobody answers.
        unsafe {
            let h = OpenThread(THREAD_SUSPEND_RESUME, false, thread).unwrap();
            SuspendThread(h);
            let _ = CloseHandle(h);
        }
        timed(false);
        assert_ne!(owner().0, second);
        assert_eq!(ask(HELLO, 1500), Some(0));
    }
    #[test]
    fn only_that_very_program_is_found_and_ended() {
        let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\PING.EXE");
        let copy = std::env::temp_dir().join(format!("livepixel-companion-{}.exe", std::process::id()));
        std::fs::copy(system, &copy).unwrap();
        use std::os::windows::process::CommandExt;
        let mut child = std::process::Command::new(&copy).args(["-n", "30", "127.0.0.1"]).creation_flags(0x0800_0000).stdout(std::process::Stdio::null()).spawn().unwrap();
        assert!(Process::open(child.id(), Path::new(r"C:\elsewhere\PING.EXE")).is_none());
        let found = running(&copy);
        assert_eq!(found.len(), 1);
        assert!(!found[0].gone(0) && found[0].end() && found[0].gone(0));
        drop(found);
        let _ = child.wait();
        assert!(running(&copy).is_empty());
        let _ = std::fs::remove_file(copy);
    }
}
