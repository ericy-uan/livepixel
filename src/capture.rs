//! Track accepted media only. OpenCapture owns its shortcut, review workflow and clipboard.
use std::{
    collections::HashMap,
    fs,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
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
/// Nobody goes on with a file that has not grown for so long.
const GIVEN_UP: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 120 });
/// Looked at that often even if Windows says nothing, in case it cannot tell of some folder.
const ANYWAY: Duration = Duration::from_secs(30);
/// The same for a folder that is not there or not to be read, or of which Windows never tells.
const MISSING: Duration = Duration::from_secs(2);
/// The time on a file lags behind the clock, by up to 16 ms.
const TICK: Duration = Duration::from_millis(20);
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
/// The pictures and videos in a folder, and when each was made.
type Files = HashMap<PathBuf, Option<SystemTime>>;
/// Nothing if it cannot be read to the end: with half of it, the other half would be new the next time.
fn files(folder: &Path) -> Option<Files> {
    let mut all = Files::new();
    for file in fs::read_dir(folder).ok()? {
        let file = file.ok()?;
        let path = file.path();
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if ["png", "jpg", "jpeg", "avi", "mp4", "webm", "mov"].contains(&ext.as_str()) {
            // Windows tells this along with the name, and no file has to be opened for it.
            all.insert(path, file.metadata().and_then(|m| m.created()).ok());
        }
    }
    Some(all)
}
/// Which folder it is, whatever its name: its number, and that of its drive. When it was made does not tell that. Two of
/// them can be made at the same moment, and on some network drives the time changes with every new file.
fn which(folder: &Path) -> Option<[u32; 3]> {
    let folder = fs::OpenOptions::new().access_mode(0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(folder).ok()?;
    let mut all = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(folder.as_raw_handle()), &mut all) }.ok()?;
    Some([all.dwVolumeSerialNumber, all.nFileIndexHigh, all.nFileIndexLow])
}
/// A folder with captures, and what is known of it.
struct Watched {
    path: PathBuf,
    bell: Option<Bell>,
    known: Files,
    /// There may be another one under its name, such as on the next stick.
    which: Option<[u32; 3]>,
    /// When it was read, or since when it was not to be read.
    seen: SystemTime,
}
impl Watched {
    /// What is in it now is not new.
    fn new(path: PathBuf) -> Self {
        let mut all = Self { path, bell: None, known: Files::new(), which: None, seen: SystemTime::now() };
        all.look(true);
        all
    }
    /// The pictures and videos that came into it since the last look. With a new bell if there is none, or `anew`: it
    /// belongs to the folder and not to its name, and goes along with one that is moved away without a sound.
    fn look(&mut self, anew: bool) -> Vec<PathBuf> {
        // Before the look, so that nothing is missed.
        if anew || self.bell.is_none() {
            self.bell = Bell::new(&self.path)
        }
        let now = SystemTime::now() - TICK;
        let which = which(&self.path);
        let Some(all) = files(&self.path) else {
            // Try again soon. Its files stay known, so that they are not new when it is back.
            self.bell = None;
            return vec![];
        };
        // Another one brings its files along. Of those, only what was made in the meantime is new.
        let other = which.is_none() || which != self.which;
        let new = |(path, made): &(&PathBuf, &Option<SystemTime>)| !self.known.contains_key(*path) && (!other || **made >= Some(self.seen));
        let new = all.iter().filter(new).map(|(path, _)| path.clone()).collect();
        (self.known, self.which, self.seen) = (all, which, now);
        new
    }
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
        match unsafe { WaitForMultipleObjects(&all, false, most.as_millis() as u32 + 1) } {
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
        let mut said = Bell::new(&notes);
        let mut dirs = folders().map(Watched::new);
        let mut waiting: Vec<(PathBuf, u64, Instant)> = vec![];
        let (mut last_look, mut last_round) = (Instant::now(), Instant::now());
        loop {
            let most = if !waiting.is_empty() {
                GROWING.saturating_sub(last_look.elapsed())
            } else if dirs.iter().all(|d| d.bell.is_some()) {
                ANYWAY.saturating_sub(last_round.elapsed())
            } else {
                MISSING
            };
            let rung = Bell::wait(dirs.iter().filter_map(|d| d.bell.as_ref()).chain(&said), most);
            // A file that is written makes itself heard with every piece, and a thousand of them may come or go at once.
            // Two looks lie further apart than that, which also gives a file the time to grow.
            if rung.is_some() {
                thread::sleep(GROWING.saturating_sub(last_look.elapsed()))
            }
            last_look = Instant::now();
            let anew = rung == Some(false) || last_round.elapsed() >= ANYWAY;
            if anew {
                last_round = last_look
            }
            if anew || said.is_none() {
                said = Bell::new(&notes)
            }
            for (dir, path) in dirs.iter_mut().zip(folders()) {
                if dir.path != path {
                    *dir = Watched::new(path)
                } else if anew || rung.is_some() || dir.bell.is_none() {
                    waiting.extend(dir.look(anew).into_iter().map(|path| (path, 0, last_look)))
                }
            }
            waiting.retain_mut(|(path, size, since)| {
                let now = path.metadata().map_or(0, |m| m.len());
                if now > 0 && now == *size {
                    let ext = path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
                    let prefs = livepixel::Prefs::load();
                    if if matches!(ext.as_str(), "png" | "jpg" | "jpeg") { prefs.import_images } else { prefs.import_videos } {
                        let _ = tx.send(path.to_string_lossy().into_owned());
                        crate::shell::news()
                    }
                    return false;
                }
                // Gone along with its folder. When that is back, it is new once more.
                if let Some(dir) = dirs.iter_mut().find(|d| now == 0 && path.parent() == Some(&d.path) && !d.path.exists()) {
                    dir.known.remove(path);
                    return false;
                }
                if now != *size {
                    (*size, *since) = (now, last_look)
                }
                since.elapsed() < GIVEN_UP
            });
        }
    });
    rx
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::FileTimesExt;
    #[test]
    #[ignore = "Waits for the look that comes anyway, a minute"]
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
        // Written under another name, which is changed at any moment before or after a look.
        for i in 0..8 {
            let whole = there.join(format!("named {i}.png"));
            fs::write(there.join("part"), "picture").unwrap();
            thread::sleep(GROWING / 2 + GROWING * i / 8);
            fs::rename(there.join("part"), &whole).unwrap();
            assert_eq!(new.recv_timeout(Duration::from_secs(3)).map(PathBuf::from).as_ref(), Ok(&whole));
        }
        // Its drive is pulled out right after it was written, and stays away for longer than anybody waits for a file.
        for soon in [0, 200, 900] {
            fs::write(there.join(format!("last {soon}.png")), "picture").unwrap();
            thread::sleep(Duration::from_millis(soon));
            fs::rename(&there, home.join("Later")).unwrap();
            thread::sleep(GIVEN_UP + GROWING * 3);
            fs::rename(home.join("Later"), &there).unwrap();
            let told = new.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(told.ends_with(&format!("last {soon}.png")), "{told}");
            assert!(new.recv_timeout(GROWING * 3).is_err(), "and only once");
        }
        let _ = fs::remove_dir_all(&home);
    }
    /// A folder of its own for a test, gone with it.
    struct Place(PathBuf);
    impl Place {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("livepixel-{name}-{}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for Place {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn a_folder_that_comes_back_brings_nothing_new_along() {
        let home = Place::new("back");
        let (there, away) = (home.0.join("Captures"), home.0.join("Away"));
        let put = |dir: &Path, name: &str| fs::write(dir.join(name), "picture").unwrap();
        // Two things made right after each other can have the same time.
        let moment = || thread::sleep(TICK * 2);
        let dated = |dir: &Path, made: SystemTime| {
            let dir = fs::OpenOptions::new().access_mode(FILE_WRITE_ATTRIBUTES.0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(dir).unwrap();
            dir.set_times(fs::FileTimes::new().set_created(made)).unwrap()
        };
        fs::create_dir(&away).unwrap();
        put(&away, "old.png");
        moment();
        // Not there at the start, like one on a drive that is plugged in later.
        let mut w = Watched::new(there.clone());
        let mut look = || {
            let mut new: Vec<_> = w.look(false).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
            new.sort();
            // It rings only where it is, and a folder with a bell in it can still be moved.
            assert_eq!(w.bell.is_some(), there.exists());
            w.bell = None;
            new
        };
        assert!(look().is_empty());
        fs::rename(&away, &there).unwrap();
        assert!(look().is_empty(), "it was made before");
        put(&there, "new.png");
        put(&there, "words.txt");
        assert_eq!(look(), ["new.png"]);
        // Away for a while. What came right before that, or was made long ago, is new all the same.
        put(&home.0, "recorded.mp4");
        moment();
        put(&there, "late.png");
        fs::rename(home.0.join("recorded.mp4"), there.join("recorded.mp4")).unwrap();
        fs::rename(&there, &away).unwrap();
        assert!(look().is_empty());
        put(&away, "meanwhile.png");
        fs::rename(&away, &there).unwrap();
        assert_eq!(look(), ["late.png", "meanwhile.png", "recorded.mp4"]);
        // The first capture may be what makes the folder.
        fs::remove_dir_all(&there).unwrap();
        assert!(look().is_empty());
        moment();
        fs::create_dir(&there).unwrap();
        put(&there, "first.png");
        assert_eq!(look(), ["first.png"]);
        assert!(look().is_empty());
        // On some network drives the folder looks as if it was made anew with every file.
        for name in ["short.mp4", "long.mp4"] {
            put(&home.0, name);
            moment();
            assert!(look().is_empty());
            moment();
            fs::rename(home.0.join(name), there.join(name)).unwrap();
            dated(&there, SystemTime::now());
            assert_eq!(look(), [name]);
        }
        // Another folder in its place, with files of its own. It was made at the same time.
        moment();
        fs::create_dir(&away).unwrap();
        put(&away, "another.png");
        let made = fs::metadata(&there).unwrap().created().unwrap();
        dated(&away, made);
        moment();
        assert!(look().is_empty());
        fs::rename(&there, home.0.join("Before")).unwrap();
        fs::rename(&away, &there).unwrap();
        put(&there, "its first.png");
        assert_eq!(look(), ["its first.png"]);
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
