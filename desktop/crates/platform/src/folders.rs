//! Tells what is written in a folder, so that nobody has to look through it again and again.
use crate::util::thread;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::core::HSTRING;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Storage::FileSystem::*;

/// Room for some hundred names, in units of four bytes.
const ROOM: usize = 8 << 10;
/// Between two tries when the folder is not there.
const AGAIN: Duration = Duration::from_secs(30);

/// Calls `tell` with the files written, made or taken away in this folder and further down, until that returns false.
/// `None` stands for more than could be kept: look at everything.
/// A file that a program keeps open is told late, for Windows notes its size in the folder when it is closed.
pub fn watch(folder: PathBuf, tell: impl Fn(Option<Vec<PathBuf>>) -> bool + Send + 'static) {
    thread("folder", move || loop {
        let what = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_LAST_WRITE;
        let all = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
        let name = HSTRING::from(folder.as_os_str());
        if let Ok(h) = unsafe { CreateFileW(&name, FILE_LIST_DIRECTORY.0, all, None, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, None) } {
            let (mut list, mut size) = (vec![0u32; ROOM], 0);
            let mut wanted = true;
            while wanted && unsafe { ReadDirectoryChangesW(h, list.as_mut_ptr().cast(), (ROOM * 4) as u32, true, what, Some(&mut size), None, None) }.is_ok() {
                wanted = tell((size > 0).then(|| names(&folder, &list)));
            }
            let _ = unsafe { CloseHandle(h) };
            if !wanted {
                return;
            }
        }
        std::thread::sleep(AGAIN)
    })
}
/// The files in a list of `FILE_NOTIFY_INFORMATION`: how far to the next, what happened, the length of the name in
/// bytes, and the name.
fn names(folder: &Path, list: &[u32]) -> Vec<PathBuf> {
    let (mut out, mut at) = (vec![], 0);
    while let Some([next, _, bytes, name @ ..]) = list.get(at..) {
        let units = name.iter().flat_map(|v| [*v as u16, (*v >> 16) as u16]);
        let name: Vec<u16> = units.take(*bytes as usize / 2).collect();
        out.push(folder.join(OsString::from_wide(&name)));
        if *next == 0 {
            break;
        }
        at += *next as usize / 4;
    }
    // One write is told as several changes.
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::mpsc::channel;
    #[test]
    fn says_which_file_was_written() {
        let dir = std::env::temp_dir().join(format!("livepixel-folder-{}", std::process::id()));
        let deep = dir.join("one").join("two");
        std::fs::create_dir_all(&deep).unwrap();
        let log = deep.join("log.jsonl");
        std::fs::write(&log, "first\n").unwrap();
        let (tx, rx) = channel();
        watch(dir.clone(), move |files| tx.send(files.unwrap()).is_ok());
        // Until it listens.
        std::thread::sleep(Duration::from_millis(150));
        assert!(rx.try_recv().is_err(), "nothing happened yet");
        let all = |ms| {
            let mut v: Vec<PathBuf> = vec![];
            while let Ok(files) = rx.recv_timeout(Duration::from_millis(ms)) {
                v.extend(files);
            }
            v
        };
        writeln!(std::fs::OpenOptions::new().append(true).open(&log).unwrap(), "second").unwrap();
        assert!(all(200).contains(&log));
        let other = dir.join("a new one.jsonl");
        std::fs::write(&other, "x").unwrap();
        let told = all(200);
        assert!(told.contains(&other) && !told.contains(&log), "{told:?}");
        assert!(all(50).is_empty());
        drop(rx);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn a_list_of_changes_is_taken_apart() {
        let two = |a: u8, b: u8| a as u32 | (b as u32) << 16;
        let list = [20, 1, 6, two(b'a', b'b'), two(b'c', 0), 0, 3, 2, two(b'z', 0), 77];
        assert_eq!(names(Path::new("C:\\x"), &list), [PathBuf::from("C:\\x\\abc"), PathBuf::from("C:\\x\\z")]);
        assert_eq!(names(Path::new("C:\\x"), &[]), Vec::<PathBuf>::new());
    }
}
