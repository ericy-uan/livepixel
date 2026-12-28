//! One timer for the island and the taskbar. Each writes the file and tells the other to read it.
use crate::clock::Kept;
use std::time::{Duration, Instant, SystemTime};
use windows::{
    core::w,
    Win32::{
        Foundation::{LPARAM, WPARAM},
        UI::WindowsAndMessaging::*,
    },
};
const FILE: &str = "LivePixel.timer.json";
#[derive(Default)]
pub struct Shared {
    seen: Option<SystemTime>,
    looked: Option<Instant>,
}
fn stamp() -> Option<SystemTime> {
    std::fs::metadata(livepixel::local(FILE)).ok()?.modified().ok()
}
impl Shared {
    pub fn look_now(&mut self) {
        self.looked = None
    }
    /// What the other side wrote since the last look. The inner `None` means that there is no timer.
    pub fn changed(&mut self) -> Option<Option<Kept>> {
        // The message is the fast way. This catches one that got lost.
        if self.looked.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return None;
        }
        self.looked = Some(Instant::now());
        let now = stamp();
        if now == self.seen {
            return None;
        }
        let bytes = now.map(|_| std::fs::read(livepixel::local(FILE)));
        self.seen = now;
        Some(
            bytes
                .and_then(Result::ok)
                .and_then(|b| serde_json::from_slice::<Option<Kept>>(&b).ok())
                .flatten()
                .filter(|k| k.paused.is_some() || k.ends > crate::clock::unix()),
        )
    }
    pub fn publish(&mut self, timer: Option<Kept>) {
        if std::env::var_os("LIVEPIXEL_TEST").is_some() {
            return;
        }
        let Ok(bytes) = serde_json::to_vec(&timer) else {
            return;
        };
        if livepixel::replace(&livepixel::local(FILE), &bytes).is_ok() {
            self.seen = stamp();
            unsafe {
                let message = RegisterWindowMessageW(w!("LivePixelBarShellCall"));
                if let Ok(bar) = FindWindowW(w!("LivePixelBarShellHost"), None) {
                    let _ = PostMessageW(Some(bar), message, WPARAM(4), LPARAM(0));
                }
            }
        }
    }
}
