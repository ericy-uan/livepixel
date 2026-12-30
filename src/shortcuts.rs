use crate::{capture, shell};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicIsize, AtomicU16, Ordering},
    thread,
    time::Duration,
};
use windows::Win32::{
    Foundation::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};
pub const DOWN: u32 = WM_APP + 11;
pub const UP: u32 = WM_APP + 12;
/// A left or right click beside the open radial menu.
pub const CANCEL: u32 = WM_APP + 13;
use livepixel::actions::{chord, key, parse, Entries, DEFAULT};
thread_local! {
    static FILTER:std::cell::RefCell<Entries>=const{std::cell::RefCell::new(vec![])};
    static LAST_APP:std::cell::RefCell<(isize,String)>=const{std::cell::RefCell::new((0,String::new()))};
    static CAUGHT:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
    /// The left and right button that went down beside the menu. Their release is ours too, or the app below would get half a click.
    static TAKEN:std::cell::Cell<[bool;2]>=const{std::cell::Cell::new([false;2])};
}
pub fn excluded(key: &str) -> bool {
    unsafe {
        let w = GetForegroundWindow();
        LAST_APP.with_borrow_mut(|cache| {
            if cache.0 != w.0 as isize {
                let mut pid = 0;
                GetWindowThreadProcessId(w, Some(&mut pid));
                *cache = (
                    w.0 as isize,
                    crate::mixer::process_name(pid).unwrap_or_default(),
                );
            }
            FILTER.with_borrow(|rules| livepixel::blocked(rules, key, &cache.1))
        })
    }
}
static BUTTON: AtomicU16 = AtomicU16::new(0);
static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// The radial menu while it is open, otherwise 0.
static WHEEL: AtomicIsize = AtomicIsize::new(0);
/// Whether a point is beside the round menu that fills this rectangle.
fn beside(r: RECT, p: POINT) -> bool {
    let radius = (r.right - r.left) as f32 / 2.;
    let (x, y) = ((r.left + r.right) as f32 / 2., (r.top + r.bottom) as f32 / 2.);
    (p.x as f32 - x).hypot(p.y as f32 - y) > radius
}
/// Which of the two buttons that close the menu this is, and whether it went down.
fn closing(message: u32) -> Option<(usize, bool)> {
    match message {
        WM_LBUTTONDOWN => Some((0, true)),
        WM_LBUTTONUP => Some((0, false)),
        WM_RBUTTONDOWN => Some((1, true)),
        WM_RBUTTONUP => Some((1, false)),
        _ => None,
    }
}
unsafe extern "system" fn mouse(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let button = closing(wp.0 as u32).filter(|_| code == HC_ACTION as i32);
    if let Some((i, down)) = button {
        let mut taken = TAKEN.get();
        let ours = std::mem::take(&mut taken[i]);
        TAKEN.set(taken);
        if !down {
            return if ours { LRESULT(1) } else { CallNextHookEx(None, code, wp, lp) };
        }
        let wheel = HWND(WHEEL.load(Ordering::Relaxed) as _);
        let mut r = RECT::default();
        if !wheel.is_invalid()
            && GetWindowRect(wheel, &mut r).is_ok()
            && beside(r, (*(lp.0 as *const MSLLHOOKSTRUCT)).pt)
        {
            taken[i] = true;
            TAKEN.set(taken);
            let owner = HWND(WINDOW.load(Ordering::Relaxed) as _);
            let _ = PostMessageW(Some(owner), CANCEL, WPARAM(0), LPARAM(0));
            return LRESULT(1);
        }
    }
    if code == HC_ACTION as i32 && matches!(wp.0 as u32, WM_XBUTTONDOWN | WM_XBUTTONUP) {
        let event = &*(lp.0 as *const MSLLHOOKSTRUCT);
        if (event.mouseData >> 16) as u16 == BUTTON.load(Ordering::Relaxed) {
            if wp.0 as u32 == WM_XBUTTONDOWN {
                if excluded("radial") {
                    return CallNextHookEx(None, code, wp, lp);
                }
                CAUGHT.set(true);
            } else if !CAUGHT.replace(false) {
                return CallNextHookEx(None, code, wp, lp);
            }
            let owner = HWND(WINDOW.load(Ordering::Relaxed) as _);
            let _ = PostMessageW(
                Some(owner),
                if wp.0 as u32 == WM_XBUTTONDOWN {
                    DOWN
                } else {
                    UP
                },
                WPARAM(0),
                LPARAM(0),
            );
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, code, wp, lp)
}
pub fn event(vk: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}
fn send(events: &[INPUT]) {
    unsafe {
        SendInput(events, std::mem::size_of::<INPUT>() as i32);
    }
}
fn perform(step: &str) {
    if let Some(path) = step.strip_prefix("open:") {
        shell::open(path.trim())
    } else if let Some(option) = livepixel::actions::OPTIONS.iter().find(|v| v.2 == step) {
        match option.2 {
            "notifications" => shell::notification_centre(),
            "settings" => {
                shell::settings();
            }
            "clipboard" => shell::shortcut(VK_V),
            "desktop" => shell::shortcut(VK_D),
            "quick" => shell::shortcut(VK_A),
            "mute" => perform("keys:VolumeMute"),
            "captures" => shell::open_newest(&capture::folders()[0]),
            "shelf" | "mixer" => {
                let page = if step == "mixer" { crate::ui::MIXER } else { crate::ui::SHELF };
                let owner = HWND(WINDOW.load(Ordering::Relaxed) as _);
                unsafe {
                    let _ = PostMessageW(Some(owner), shell::PAGE, WPARAM(page), LPARAM(0));
                }
            }
            "opencapture:capture" => capture::ask(false),
            "opencapture:record" => capture::ask(true),
            path => shell::open(path),
        }
    } else if let Some(combo) = step.strip_prefix("keys:") {
        if let Some(keys) = combo.split('+').map(key).collect::<Option<Vec<_>>>() {
            let mut events = vec![];
            for &k in &keys {
                events.push(event(k, 0, KEYBD_EVENT_FLAGS(0)))
            }
            for &k in keys.iter().rev() {
                events.push(event(k, 0, KEYEVENTF_KEYUP))
            }
            send(&events)
        }
    } else if let Some(text) = step.strip_prefix("text:") {
        for c in text.encode_utf16() {
            send(&[
                event(VIRTUAL_KEY(0), c, KEYEVENTF_UNICODE),
                event(VIRTUAL_KEY(0), c, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
            ])
        }
    } else if let Some(n) = step
        .strip_prefix("wait:")
        .and_then(|s| s.trim().parse::<u64>().ok())
    {
        thread::sleep(Duration::from_millis(n.min(60000)))
    } else if step == "videos" {
        shell::open_newest(&capture::folders()[1])
    }
}
pub fn execute(line: String) {
    thread::spawn(move || {
        for _ in 0..200 {
            if ![VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN]
                .iter()
                .any(|v| unsafe { GetAsyncKeyState(v.0 as i32) < 0 })
            {
                for step in line.split('|') {
                    perform(step.trim())
                }
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
    });
}
pub struct Bindings {
    pub wheel: Entries,
    pub actions: Entries,
    pub trigger: Option<VIRTUAL_KEY>,
    owner: HWND,
    ids: Vec<i32>,
    hook: Option<HHOOK>,
    /// The side button opens the menu, so the hook stays for good.
    side: bool,
    pub warning: bool,
    pub trigger_name: String,
    focus: isize,
}
#[cfg(test)]
impl Bindings {
    /// Actions only: no keys, no hook.
    pub fn sample(wheel: Entries) -> Self {
        Self { wheel, actions: vec![], trigger: None, owner: HWND::default(), ids: vec![], hook: None, side: false, warning: false, trigger_name: String::new(), focus: 0 }
    }
}
fn path() -> PathBuf {
    std::env::current_exe()
        .unwrap_or_default()
        .with_file_name("LivePixel.shortcuts.txt")
}
impl Bindings {
    pub fn allowed(&self, id: usize) -> bool {
        if id == 1 {
            return !excluded("radial");
        }
        self.actions
            .get(id.saturating_sub(2))
            .is_some_and(|o| !excluded(&format!("key:{}", o.0)))
    }
    unsafe fn listen(&mut self) {
        if self.hook.is_none() {
            self.hook = SetWindowsHookExW(
                WH_MOUSE_LL,
                Some(mouse),
                GetModuleHandleW(None).ok().map(Into::into),
                0,
            )
            .ok()
        }
    }
    /// Tell the mouse hook about the open menu. With a keyboard trigger there is a hook only as long as it is needed.
    pub fn watch(&mut self, wheel: Option<HWND>) {
        WHEEL.store(wheel.map_or(0, |h| h.0 as isize), Ordering::Relaxed);
        unsafe {
            if wheel.is_some() {
                self.listen()
            } else if !self.side && TAKEN.get() == [false; 2] {
                if let Some(h) = self.hook.take() {
                    let _ = UnhookWindowsHookEx(h);
                }
            }
        }
    }
    pub fn update(&mut self) {
        unsafe {
            let focus = GetForegroundWindow().0 as isize;
            if self.focus == focus {
                return;
            }
            self.focus = focus;
            for id in 1..=(self.actions.len() + 1) {
                let name = if id == 1 {
                    &self.trigger_name
                } else {
                    &self.actions[id - 2].0
                };
                if id == 1
                    && matches!(
                        name.to_ascii_lowercase().as_str(),
                        "xbutton1" | "xbutton2" | "off"
                    )
                {
                    continue;
                }
                let Some((mods, key)) = chord(name) else {
                    self.warning = true;
                    continue;
                };
                let registered = self.ids.contains(&(id as i32));
                let enabled = self.allowed(id);
                if enabled && !registered {
                    if RegisterHotKey(Some(self.owner), id as i32, mods, key.0 as u32).is_ok() {
                        self.ids.push(id as i32);
                    } else {
                        self.warning = true
                    }
                } else if registered && !enabled {
                    let _ = UnregisterHotKey(Some(self.owner), id as i32);
                    self.ids.retain(|k| *k != id as i32);
                }
            }
        }
    }
    pub fn load(owner: HWND) -> Self {
        FILTER.with(|v| v.replace(livepixel::Prefs::load().exclusions));
        unsafe {
            let data = fs::read_to_string(path()).unwrap_or_else(|_| DEFAULT.into());
            let config = parse(&data);
            let mut warning = config.is_none();
            let (trigger, wheel, actions) = config.unwrap_or_else(|| parse(DEFAULT).unwrap());
            let mut keys = Self {
                wheel,
                actions,
                trigger: None,
                trigger_name: trigger.clone(),
                focus: -1,
                owner,
                ids: vec![],
                hook: None,
                side: false,
                warning: false,
            };
            WINDOW.store(owner.0 as isize, Ordering::Relaxed);
            match trigger.to_ascii_lowercase().as_str() {
                "xbutton1" | "xbutton2" => {
                    BUTTON.store(
                        if trigger.ends_with('1') { 1 } else { 2 },
                        Ordering::Relaxed,
                    );
                    keys.side = true;
                    keys.listen();
                    warning |= keys.hook.is_none()
                }
                trigger => {
                    BUTTON.store(0, Ordering::Relaxed);
                    if trigger != "off" {
                        keys.trigger = chord(trigger).map(|k| k.1)
                    }
                }
            }
            keys.warning = warning;
            keys.update();
            keys
        }
    }
}
impl Drop for Bindings {
    fn drop(&mut self) {
        WHEEL.store(0, Ordering::Relaxed);
        unsafe {
            if let Some(h) = self.hook {
                let _ = UnhookWindowsHookEx(h);
            }
            for id in &self.ids {
                let _ = UnregisterHotKey(Some(self.owner), *id);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn config() {
        let (t, w, k) = parse(DEFAULT).unwrap();
        assert_eq!(t, "XButton2");
        assert_eq!(w.len(), 8);
        assert!(k.is_empty());
        assert!(parse("trigger=XButton1").is_none());
        for n in 1..=17 {
            let s = format!("[wheel]\n{}", "Action = keys:F3\n".repeat(n));
            assert_eq!(parse(&s).is_some(), n <= 16);
        }
    }
    #[test]
    fn beside_the_round_menu() {
        let r = RECT { left: -100, top: 50, right: 300, bottom: 450 };
        for (x, y, out) in [(100, 250, false), (299, 250, false), (301, 250, true), (-95, 55, true), (100, 49, true), (2500, 250, true)] {
            assert_eq!(beside(r, POINT { x, y }), out, "{x},{y}");
        }
    }
    #[test]
    fn combos() {
        assert_eq!(chord("Ctrl+Shift+F12").unwrap().1, VK_F12);
        assert!(chord("Alt+Typo").is_none());
        assert!(chord("Ctrl").is_none())
    }

    #[test]
    fn both_buttons_close_the_menu_and_no_half_click_gets_through() {
        unsafe {
            let wheel = CreateWindowExW(WINDOW_EX_STYLE(0), windows::core::w!("STATIC"), None, WS_POPUP, 100, 100, 200, 200, None, None, None, None).unwrap();
            let click = |message: u32, x: i32| {
                let at = MSLLHOOKSTRUCT { pt: POINT { x, y: 200 }, ..Default::default() };
                mouse(HC_ACTION as i32, WPARAM(message as usize), LPARAM(&at as *const _ as isize)).0 == 1
            };
            for (down, up) in [(WM_LBUTTONDOWN, WM_LBUTTONUP), (WM_RBUTTONDOWN, WM_RBUTTONUP)] {
                // Closed: every click belongs to the app below.
                WHEEL.store(0, Ordering::Relaxed);
                assert!(!click(down, 400) && !click(up, 400));
                WHEEL.store(wheel.0 as isize, Ordering::Relaxed);
                // On the menu itself nothing is taken away.
                assert!(!click(down, 200) && !click(up, 200));
                assert!(click(down, 400));
                // The menu is gone before the button comes up.
                WHEEL.store(0, Ordering::Relaxed);
                assert!(click(up, 400) && !click(up, 400));
            }
            // Pressed together, each button keeps its own release.
            WHEEL.store(wheel.0 as isize, Ordering::Relaxed);
            assert!(click(WM_LBUTTONDOWN, 400) && click(WM_RBUTTONDOWN, 400));
            WHEEL.store(0, Ordering::Relaxed);
            assert!(click(WM_LBUTTONUP, 400) && click(WM_RBUTTONUP, 400));
            DestroyWindow(wheel).unwrap();
        }
    }
}
