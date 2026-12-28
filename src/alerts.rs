use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
        Arc,
    },
    thread,
    time::Duration,
};
use windows::{
    core::{Result, HSTRING},
    Win32::System::WinRT::*,
    UI::Notifications::{
        Management::{
            UserNotificationListener as Listener, UserNotificationListenerAccessStatus as Access,
        },
        NotificationKinds,
    },
};

pub struct Notification {
    pub sender: String,
    pub app: String,
    pub title: String,
    pub body: String,
}
pub struct ListenerTask {
    stop: Arc<AtomicBool>,
    pub rx: Receiver<Option<Notification>>,
}
impl Drop for ListenerTask {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed)
    }
}
fn watch(tx: &mpsc::Sender<Option<Notification>>, stop: &AtomicBool) -> Result<()> {
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
    }
    let listener = Listener::Current()?;
    let mut last = None;
    while !stop.load(Ordering::Relaxed) && listener.GetAccessStatus()? == Access::Allowed {
        let items = listener
            .GetNotificationsAsync(NotificationKinds::Toast)?
            .join()?;
        let mut newest = None;
        let mut stamp = last.unwrap_or(0);
        for item in &items {
            let time = item.CreationTime()?.UniversalTime;
            if time > stamp {
                stamp = time;
                newest = Some(item)
            }
        }
        // First read establishes a watermark. Never replay earlier messages.
        if last.is_some() {
            if let Some(item) = newest {
                let app = item
                    .AppInfo()
                    .and_then(|a| a.DisplayInfo())
                    .and_then(|a| a.DisplayName())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|_| "Notification".into());
                if let Ok(text) = item
                    .Notification()
                    .and_then(|n| n.Visual())
                    .and_then(|v| v.GetBinding(&HSTRING::from("ToastGeneric")))
                    .and_then(|b| b.GetTextElements())
                {
                    let line = |i| {
                        text.GetAt(i)
                            .and_then(|t| t.Text())
                            .map(|s| {
                                s.to_string()
                                    .split_whitespace()
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            })
                            .unwrap_or_default()
                    };
                    if tx
                        .send(Some(Notification {
                            sender: item
                                .AppInfo()
                                .and_then(|a| a.AppUserModelId())
                                .map(|s| s.to_string())
                                .unwrap_or_default(),
                            app,
                            title: line(0),
                            body: line(1),
                        }))
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }
        last = Some(stamp);
        thread::sleep(Duration::from_millis(1500));
    }
    Ok(())
}
pub fn start() -> Option<ListenerTask> {
    let listener = Listener::Current().ok()?;
    let permission = listener.GetAccessStatus().ok()?;
    if permission != Access::Allowed {
        // Start the permission request on the UI thread. Wait on the worker.
        let request = listener.RequestAccessAsync().ok()?;
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        thread::spawn(move || {
            unsafe {
                let _ = RoInitialize(RO_INIT_MULTITHREADED);
            }
            if request.join().ok() == Some(Access::Allowed) {
                let _ = watch(&tx, &flag);
            }
            let _ = tx.send(None);
        });
        return Some(ListenerTask { stop, rx });
    }
    let (tx, rx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    thread::spawn(move || {
        let _ = watch(&tx, &flag);
        let _ = tx.send(None);
    });
    Some(ListenerTask { stop, rx })
}

// Launch only the OS sender identity or an exact installed app match.
// A notification's untrusted title and body are never interpreted as a path.
fn sender_path(id: &str) -> Option<String> {
    let id = id.trim();
    if id.is_empty() || id.len() > 512 || id.contains(['\\', '/', ':', '\0', '"']) || id == ".." {
        return None;
    }
    Some(format!("shell:AppsFolder\\{id}"))
}
pub fn activate(note: &Notification) -> bool {
    if let Some(path) = sender_path(&note.sender) {
        if crate::shell::try_open(&path) {
            return true;
        }
    }
    let apps = livepixel::catalog::installed();
    let mut matches = apps
        .iter()
        .filter(|(label, _)| label.eq_ignore_ascii_case(&note.app));
    let first = matches.next();
    matches.next().is_none() && first.is_some_and(|(_, p)| crate::shell::try_open(p))
}
#[cfg(test)]
mod tests {
    #[test]
    fn notification_uses_os_sender() {
        assert_eq!(
            super::sender_path("Sample_abcd!App").unwrap(),
            "shell:AppsFolder\\Sample_abcd!App"
        );
        for bad in [
            "",
            "..",
            r"..\target",
            r"C:\app.exe",
            "https://example.org",
            "app\0bad",
        ] {
            assert!(super::sender_path(bad).is_none());
        }
    }
}
