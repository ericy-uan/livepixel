//! Track accepted media only. OpenCapture owns its shortcut, review workflow and clipboard.
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant, SystemTime},
};
use windows::{
    core::HSTRING,
    Win32::{Foundation::*, Storage::FileSystem::*, System::Threading::WaitForMultipleObjects, UI::WindowsAndMessaging::*},
};
/// Between two looks at a file that may still be written.
const GROWING: Duration = Duration::from_millis(600);
/// Looked at that often even if Windows says nothing, in case it cannot tell of some folder.
const ANYWAY: Duration = Duration::from_secs(30);
/// The same while one of the folders is not there.
const MISSING: Duration = Duration::from_secs(2);
/// Have OpenCapture choose an area, for a picture or for a recording. It is started when it is not running, and started
/// again when it does not answer.
pub fn ask(record: bool) {
    // It takes its picture at once, and the radial menu must be gone from it.
    thread::sleep(Duration::from_millis(260));
    if livepixel::companion::ready(false).is_err() {
        return;
    }
    if let Some(h) = livepixel::companion::window() {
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
/// The pictures and videos in it, if it can be read.
fn files(folder: &PathBuf) -> Option<HashSet<PathBuf>> {
    let all = fs::read_dir(folder)
        .ok()?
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
        .collect();
    Some(all)
}
/// Rings when a file in a folder is made, renamed or written.
struct Bell(HANDLE);
impl Bell {
    fn new(folder: &Path) -> Option<Self> {
        let what = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE;
        let h = unsafe { FindFirstChangeNotificationW(&HSTRING::from(folder.as_os_str()), false, what) };
        h.ok().map(Self)
    }
    /// Until one of them rings, but not for longer than this. If one did, whether they all can ring again.
    fn wait<'a>(bells: impl IntoIterator<Item = &'a Self>, most: Duration) -> Option<bool> {
        let all: Vec<HANDLE> = bells.into_iter().map(|b| b.0).collect();
        if all.is_empty() {
            thread::sleep(most);
            return None;
        }
        match unsafe { WaitForMultipleObjects(&all, false, most.as_millis() as u32) } {
            WAIT_TIMEOUT => None,
            first => {
                // Set again before anybody looks, so that nothing is missed. A folder that was deleted does not ring.
                let bell = all.get(first.0.wrapping_sub(WAIT_OBJECT_0.0) as usize);
                Some(bell.is_some_and(|b| unsafe { FindNextChangeNotification(*b) }.is_ok()))
            }
        }
    }
}
impl Drop for Bell {
    fn drop(&mut self) {
        let _ = unsafe { FindCloseChangeNotification(self.0) };
    }
}
pub fn watch() -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    livepixel_platform::util::thread("captures", move || {
        let notes = livepixel::capture_data();
        let (mut said, mut bells) = (Bell::new(&notes), folders().map(|dir| Bell::new(&dir)));
        let mut dirs = folders().map(|dir| {
            let time = dir.metadata().and_then(|m| m.modified()).ok();
            let old = files(&dir).unwrap_or_default();
            (dir, old, time)
        });
        let mut waiting: Vec<(PathBuf, u64, SystemTime)> = vec![];
        let mut last_look = Instant::now();
        loop {
            let most = if !waiting.is_empty() {
                GROWING.saturating_sub(last_look.elapsed())
            } else if bells.iter().all(Option::is_some) {
                ANYWAY
            } else {
                MISSING
            };
            let rung = Bell::wait(bells.iter().chain([&said]).flatten(), most);
            // They belong to the folders and not to their names, and go with one that is moved away without a sound.
            if rung == Some(false) || (rung.is_none() && waiting.is_empty()) {
                (said, bells) = (None, [None, None])
            }
            // A file that is written makes itself heard with every piece, and a thousand of them may come or go at once.
            // Two looks lie further apart than that, which also gives a file the time to grow.
            if rung.is_some() {
                thread::sleep(GROWING.saturating_sub(last_look.elapsed()))
            }
            last_look = Instant::now();
            for (((dir, old, last), bell), new) in dirs.iter_mut().zip(&mut bells).zip(folders()) {
                if *dir != new {
                    *dir = new;
                    *old = files(dir).unwrap_or_default();
                    *last = fs::metadata(&*dir).and_then(|m| m.modified()).ok();
                    *bell = None
                }
                if bell.is_none() {
                    *bell = Bell::new(dir)
                }
            }
            if said.is_none() {
                said = Bell::new(&notes)
            }
            for (dir, old, last) in &mut dirs {
                let changed = fs::metadata(&dir).and_then(|m| m.modified()).ok();
                if changed != *last {
                    // While it cannot be read its files stay known: they are not new when it is back.
                    let Some(new) = files(dir) else {
                        *last = None;
                        continue;
                    };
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
                            crate::shell::news()
                        }
                        return false;
                    }
                    *size = meta.len();
                }
                true
            });
        }
    });
    rx
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Waits for the look that comes anyway, half a minute"]
    fn a_folder_that_was_moved_away_and_made_anew_is_followed() {
        let home = std::env::temp_dir().join(format!("livepixel-moved-{}", std::process::id()));
        let there = home.join("Captures");
        fs::create_dir_all(&there).unwrap();
        fs::create_dir_all(home.join("Videos")).unwrap();
        std::env::set_var("OPENCAPTURE_HOME", &home);
        let new = watch();
        let shot = |name: &str| {
            fs::write(there.join(name), "picture").unwrap();
            let begun = Instant::now();
            let told = new.recv_timeout(ANYWAY + Duration::from_secs(5)).unwrap();
            assert!(told.ends_with(name), "{told}");
            println!("{name} after {:?}", begun.elapsed());
            begun.elapsed()
        };
        thread::sleep(Duration::from_millis(300));
        assert!(shot("one.png") < Duration::from_secs(3));
        fs::rename(&there, home.join("Away")).unwrap();
        fs::create_dir_all(&there).unwrap();
        shot("two.png");
        assert!(shot("three.png") < Duration::from_secs(3));
        // Seen to be gone, because something happens in the other one. Back again, only what is new in it counts.
        fs::rename(&there, home.join("Later")).unwrap();
        fs::write(home.join("Videos").join("note.txt"), "rings").unwrap();
        thread::sleep(GROWING * 3);
        fs::rename(home.join("Later"), &there).unwrap();
        assert!(shot("four.png") < Duration::from_secs(3));
        assert!(new.recv_timeout(GROWING * 3).is_err(), "the others are known");
        let _ = fs::remove_dir_all(&home);
    }
    #[test]
    fn rings_for_a_new_file_and_only_then() {
        let dirs = ["one", "two"].map(|n| std::env::temp_dir().join(format!("livepixel-bell-{n}-{}", std::process::id())));
        for d in &dirs {
            fs::create_dir_all(d).unwrap()
        }
        let bells = dirs.each_ref().map(|d| Bell::new(d).unwrap());
        let (soon, now) = (Duration::from_millis(500), Duration::from_millis(60));
        assert_eq!(Bell::wait(&bells, now), None);
        for d in &dirs {
            fs::write(d.join("a.png"), "picture").unwrap();
            assert_eq!(Bell::wait(&bells, soon), Some(true));
            // Made and written are two things, told one after the other.
            while Bell::wait(&bells, now).is_some() {}
        }
        assert!(Bell::new(&dirs[0].join("nothing")).is_none());
        drop(bells);
        for d in &dirs {
            let _ = fs::remove_dir_all(d);
        }
    }
}
