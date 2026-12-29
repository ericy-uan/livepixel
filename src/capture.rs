//! Track accepted media only. OpenCapture owns its shortcut, review workflow and clipboard.
use std::{
    collections::HashSet,
    fs,
    path::PathBuf,
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, SystemTime},
};
use windows::{
    core::w,
    Win32::{Foundation::*, UI::WindowsAndMessaging::*},
};
/// Have OpenCapture choose an area, for a picture or for a recording. It is started when it is not running.
pub fn ask(record: bool) {
    let window = || unsafe { FindWindowW(None, w!("OpenCapture.LivePixel.Settings.1")).ok() };
    // It takes its picture at once, and the radial menu must be gone from it.
    thread::sleep(Duration::from_millis(260));
    let mut found = window();
    if found.is_none() {
        let home = livepixel::capture_home();
        let started = std::process::Command::new(home.join("OpenCapture.exe")).arg("--startup").current_dir(home).spawn();
        for _ in 0..if started.is_ok() { 40 } else { 0 } {
            thread::sleep(Duration::from_millis(150));
            found = window();
            if found.is_some() {
                break;
            }
        }
    }
    if let Some(h) = found {
        unsafe {
            let _ = PostMessageW(Some(h), WM_APP + 76, WPARAM(if record { 3 } else { 2 }), LPARAM(0));
        }
    }
}
pub fn folders() -> [PathBuf; 2] {
    let home = livepixel::capture_home();
    let base = [home.join("Captures"), home.join("Videos")];
    if std::env::var_os("OPENCAPTURE_HOME").is_some() {
        return base;
    }
    let Ok(data) = fs::read(livepixel::capture_data().join("state.json")) else {
        return base;
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&data) else {
        return base;
    };
    [("images", 0), ("videos", 1)].map(|(k, i)| {
        v[k].as_str()
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| base[i].clone())
    })
}
fn files(folder: &PathBuf) -> HashSet<PathBuf> {
    fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|d| d.path())
        .filter(|p| {
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            ["png", "jpg", "jpeg", "avi", "mp4", "webm", "mov"].contains(&ext.as_str())
        })
        .collect()
}
pub fn watch() -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut dirs = folders().map(|dir| {
            let time = dir.metadata().and_then(|m| m.modified()).ok();
            let old = files(&dir);
            (dir, old, time)
        });
        let mut waiting = vec![];
        let mut last_dirs = std::time::Instant::now();
        loop {
            if last_dirs.elapsed().as_secs() >= 2 {
                for ((dir, old, last), new) in dirs.iter_mut().zip(folders()) {
                    if *dir != new {
                        *dir = new;
                        *old = files(dir);
                        *last = fs::metadata(&*dir).and_then(|m| m.modified()).ok();
                    }
                }
                last_dirs = std::time::Instant::now();
            }
            for (dir, old, last) in &mut dirs {
                let changed = fs::metadata(&dir).and_then(|m| m.modified()).ok();
                if changed != *last {
                    let new = files(dir);
                    for path in new.difference(old) {
                        waiting.push((path.clone(), 0u64, SystemTime::now()))
                    }
                    *old = new;
                    *last = changed;
                }
            }
            waiting.retain_mut(|(path, size, since)| {
                if since.elapsed().unwrap_or_default().as_secs() > 120 {
                    return false;
                }
                if let Ok(meta) = path.metadata() {
                    if meta.len() > 0 && meta.len() == *size {
                        let ext = path
                            .extension()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_ascii_lowercase();
                        let prefs = livepixel::Prefs::load();
                        if if matches!(ext.as_str(), "png" | "jpg" | "jpeg") {
                            prefs.import_images
                        } else {
                            prefs.import_videos
                        } {
                            let _ = tx.send(path.to_string_lossy().into_owned());
                        }
                        return false;
                    }
                    *size = meta.len();
                }
                true
            });
            thread::sleep(Duration::from_millis(600));
        }
    });
    rx
}
