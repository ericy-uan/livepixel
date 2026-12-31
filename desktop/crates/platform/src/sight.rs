//! Whether anybody can see the desktop: not while it is locked, and not while the display is off.
//! Whatever only makes sense when somebody looks can rest meanwhile.
use std::cell::Cell;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Power::{RegisterPowerSettingNotification, POWERBROADCAST_SETTING};
use windows::Win32::System::RemoteDesktop::{WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION};
use windows::Win32::System::SystemServices::GUID_SESSION_DISPLAY_STATUS;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Default, PartialEq)]
struct Sight {
    locked: bool,
    dark: bool,
}
thread_local!(static NOW: Cell<Sight> = const { Cell::new(Sight { locked: false, dark: false }) });

/// From now on Windows tells this window, which passes its messages on to [`told`].
///
/// The display is the one of this session. Seen from elsewhere the computer's own may well be off.
pub fn tell(h: HWND) {
    unsafe {
        let _ = RegisterPowerSettingNotification(h.into(), &GUID_SESSION_DISPLAY_STATUS, DEVICE_NOTIFY_WINDOW_HANDLE);
        let _ = WTSRegisterSessionNotification(h, NOTIFY_FOR_THIS_SESSION);
    }
}

/// Whether the desktop can be seen, if this message changed that.
///
/// # Safety
/// The message must come straight from Windows: one of them carries a pointer.
pub unsafe fn told(m: u32, w: WPARAM, l: LPARAM) -> Option<bool> {
    let was = NOW.get();
    let mut now = was;
    match (m, w.0 as u32) {
        (WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK) => now.locked = true,
        // Whoever has just signed in sees something.
        (WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK) => now = Sight::default(),
        (WM_POWERBROADCAST, PBT_POWERSETTINGCHANGE) => {
            let s = &*(l.0 as *const POWERBROADCAST_SETTING);
            if s.PowerSetting == GUID_SESSION_DISPLAY_STATUS {
                // 1 is on, 2 is dimmed.
                now.dark = s.Data[0] == 0;
            }
        }
        _ => {}
    }
    NOW.set(now);
    let seen = |s: Sight| !s.locked && !s.dark;
    (seen(now) != seen(was)).then_some(seen(now))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn display(on: u8) -> Option<bool> {
        let s = POWERBROADCAST_SETTING { PowerSetting: GUID_SESSION_DISPLAY_STATUS, DataLength: 4, Data: [on] };
        unsafe { told(WM_POWERBROADCAST, WPARAM(PBT_POWERSETTINGCHANGE as usize), LPARAM(&raw const s as isize)) }
    }
    fn session(what: u32) -> Option<bool> {
        unsafe { told(WM_WTSSESSION_CHANGE, WPARAM(what as usize), LPARAM(0)) }
    }
    #[test]
    fn seen_when_unlocked_and_lit() {
        assert_eq!(display(1), None);
        assert_eq!(session(WTS_SESSION_LOCK), Some(false));
        // The display goes off a while later, and on again before anybody has signed in.
        assert_eq!((display(0), display(1)), (None, None));
        assert_eq!(session(WTS_SESSION_UNLOCK), Some(true));
        assert_eq!((display(2), display(0), display(1)), (None, Some(false), Some(true)));
        assert_eq!(unsafe { told(WM_POWERBROADCAST, WPARAM(PBT_APMRESUMEAUTOMATIC as usize), LPARAM(0)) }, None);
        // Signing in counts, whatever was said about the display.
        assert_eq!((session(WTS_SESSION_LOCK), display(0), session(WTS_SESSION_UNLOCK)), (Some(false), None, Some(true)));
    }
}