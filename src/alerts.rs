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
        NotificationKinds, UserNotification,
    },
};

const PAUSE: Duration = Duration::from_millis(1500);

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
/// The time of the newest notification, and that one if it came after `last`.
///
/// Windows unpacks its whole list for whoever asks for it, 50 ms of work with 70 notifications in it. So its file
/// says which one is new, and only that one is asked for.
fn newest(listener: &Listener, last: Option<i64>) -> Result<(i64, Option<UserNotification>)> {
    let was = last.unwrap_or(0);
    match livepixel_platform::notify::newest() {
        // What was there at the first look is no news.
        Some(Some((_, time))) if last.is_none() => Ok((time, None)),
        // Written down, but not known to the listener yet: there will be another look.
        Some(Some((id, time))) if time > was => Ok(listener.GetNotification(id).map_or((was, None), |n| (time, Some(n)))),
        Some(_) => Ok((was, None)),
        None => {
            let (mut stamp, mut newest) = (was, None);
            for item in &listener.GetNotificationsAsync(NotificationKinds::Toast)?.join()? {
                let time = item.CreationTime()?.UniversalTime;
                if time > stamp {
                    stamp = time;
                    newest = Some(item)
                }
            }
            Ok((stamp, newest))
        }
    }
}
fn watch(tx: &mpsc::Sender<Option<Notification>>, stop: &AtomicBool) -> Result<()> {
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
    }
    let listener = Listener::Current()?;
    let mut last = None;
    // Look only when something was written.
    let mut watch = livepixel_platform::notify::Watch::default();
    while !stop.load(Ordering::Relaxed) {
        if !watch.due() {
            thread::sleep(PAUSE);
            continue;
        }
        if listener.GetAccessStatus()? != Access::Allowed {
            break;
        }
        let (stamp, item) = newest(&listener, last)?;
        // First read establishes a watermark. Never replay earlier messages.
        if last.is_some() {
            if let Some(item) = item {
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
                    crate::shell::news()
                }
            }
        }
        last = Some(stamp);
        thread::sleep(PAUSE);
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
        livepixel_platform::util::thread("notifications", move || {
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
    livepixel_platform::util::thread("notifications", move || {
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
    use super::*;
    /// See `cost_of_logs`.
    #[test]
    #[ignore = "Times the notifications of this computer"]
    fn cost_of_notifications() {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED).unwrap() };
        let listener = Listener::Current().unwrap();
        let all = || listener.GetNotificationsAsync(NotificationKinds::Toast).unwrap().join().unwrap();
        println!("{} notifications", all().Size().unwrap());
        crate::cost::time("notifications: the list", 5, || drop(all()));
        let mut watch = livepixel_platform::notify::Watch::default();
        crate::cost::time("notifications: is there anything new", 30, || { watch.due(); });
        crate::cost::time("notifications: and the time of each", 5, || {
            (&all()).into_iter().for_each(|n| drop(n.CreationTime()));
        });
        crate::cost::time("notifications: which one is the newest", 30, || { livepixel_platform::notify::newest(); });
        crate::cost::time("notifications: nothing newer", 30, || { newest(&listener, Some(i64::MAX)).unwrap(); });
        crate::cost::time("notifications: a new one", 30, || { newest(&listener, Some(1)).unwrap(); });
        // Both ways must agree on which one that is.
        let of = |n: UserNotification| (n.Id().unwrap(), n.CreationTime().unwrap().UniversalTime);
        let listed = (&all()).into_iter().map(of).max_by_key(|n| n.1);
        println!("the newest: listed {listed:?}, written {:?}, asked for {:?}", livepixel_platform::notify::newest(), newest(&listener, Some(1)).unwrap().1.map(of));
    }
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
