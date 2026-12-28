//! Manage the companion as part of LivePixel's lifetime. The companion also watches this process.
use std::{
    process::{Child, Command},
    time::{Duration, Instant},
};
use windows::{
    core::w,
    Win32::{
        Foundation::{LPARAM, WPARAM},
        UI::WindowsAndMessaging::*,
    },
};

fn command() -> Command {
    Command::new(livepixel::local("LivePixelBar.exe"))
}

#[derive(Default)]
pub struct Desktop(Option<Child>);
impl Desktop {
    pub fn apply(&mut self, on: bool) -> bool {
        if std::env::var_os("LIVEPIXEL_TEST").is_some() {
            return true;
        }
        if self
            .0
            .as_mut()
            .is_some_and(|c| c.try_wait().ok().flatten().is_some())
        {
            self.0 = None
        }
        if !on {
            self.stop();
            return true;
        }
        if self.0.is_none() {
            self.0 = command()
                .env("LIVEPIXEL_OWNER", std::process::id().to_string())
                .spawn()
                .ok();
        } else {
            std::thread::spawn(|| {
                let _ = command().arg("--reload").status();
            });
        }
        self.0.is_some()
    }
    fn stop(&mut self) {
        let Some(mut child) = self.0.take() else {
            return;
        };
        if child.try_wait().ok().flatten().is_some() {
            return;
        }
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(6) {
            let _ = command().arg("--quit").status();
            if child.try_wait().ok().flatten().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        // Only our own unresponsive child. The separate guard restores Explorer as well.
        let _ = child.kill();
        let _ = child.wait();
        let _ = command().arg("--restore").status();
    }
}
impl Drop for Desktop {
    fn drop(&mut self) {
        self.stop()
    }
}

pub fn recover() -> bool {
    let path = livepixel::local(livepixel::APPEARANCE);
    // Preserve unknown preferences. If the file is unreadable, still restore the Windows bar.
    let file = match std::fs::read(&path) {
        Ok(b) => serde_json::from_slice::<serde_json::Value>(&b).ok(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(serde_json::json!({})),
        _ => None,
    };
    let changed = file.filter(|v| v.is_object()).is_some_and(|mut v| {
        v["taskbar"] = false.into();
        serde_json::to_vec_pretty(&v).is_ok_and(|b| livepixel::replace(&path, &b).is_ok())
    });
    unsafe {
        if changed {
            if let Ok(h) = FindWindowW(w!("LivePixel.Overlay.1"), None) {
                let _ = PostMessageW(Some(h), livepixel::SETTINGS_CHANGED, WPARAM(0), LPARAM(0));
            }
        }
    }
    let _ = command().arg("--quit").status();
    let ok = command()
        .arg("--restore")
        .status()
        .is_ok_and(|r| r.success());
    changed && ok
}
