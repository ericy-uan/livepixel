//! A one-shot, non-activating cursor accessory. Only inspect the focused control.
//! The worker never receives the snippet. Commit on the UI thread after rechecking focus.
use crate::{draw::*, editor, glass::Shape, shortcuts::event};
use livepixel::vault;
use std::{
    cell::Cell,
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};
use windows::{
    core::{w, HSTRING},
    Win32::{
        Foundation::*,
        System::{Com::*, LibraryLoader::GetModuleHandleW},
        UI::{
            Accessibility::*, Controls::EM_REPLACESEL, Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    },
};

unsafe extern "system" fn pill_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    DefWindowProcW(h, m, w, l)
}
const WIDTH: f32 = 220.;
const HEIGHT: f32 = 42.;
const CLASS: windows::core::PCWSTR = w!("LivePixel.Fill.Pill");
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
struct Target {
    window: isize,
    control: isize,
}
impl Target {
    unsafe fn focused() -> Option<Self> {
        let mut info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let window = GetForegroundWindow();
        GetGUIThreadInfo(0, &mut info).ok()?;
        let mut pid = 0;
        GetWindowThreadProcessId(info.hwndFocus, Some(&mut pid));
        if window.is_invalid()
            || info.hwndActive != window
            || info.hwndFocus.is_invalid()
            || pid == 0
            || pid == std::process::id()
            || !IsWindowEnabled(info.hwndFocus).as_bool()
        {
            return None;
        }
        Some(Self {
            window: window.0 as _,
            control: info.hwndFocus.0 as _,
        })
    }
    unsafe fn native(self, point: Option<POINT>) -> Option<bool> {
        let h = HWND(self.control as _);
        let mut name = [0; 96];
        let n = GetClassNameW(h, &mut name);
        let class = String::from_utf16_lossy(&name[..n as usize]).to_ascii_lowercase();
        if class != "edit"
            && !class.starts_with("richedit")
            && !class.starts_with("windowsforms10.edit.")
            && !class.starts_with("windowsforms10.richedit")
        {
            return None;
        }
        let style = GetWindowLongW(h, GWL_STYLE);
        let mut bounds = RECT::default();
        Some(
            style & (ES_READONLY | ES_PASSWORD) == 0
                && GetWindowRect(h, &mut bounds).is_ok()
                && within(bounds, point),
        )
    }
    unsafe fn editable(self, point: Option<POINT>) -> windows::core::Result<bool> {
        let api: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let field = api.GetFocusedElement()?;
        let role = field.CurrentControlType()?;
        if !(role == UIA_EditControlTypeId || role == UIA_DocumentControlTypeId)
            || !field.CurrentHasKeyboardFocus()?.as_bool()
            || !field.CurrentIsEnabled()?.as_bool()
            || field.CurrentIsPassword()?.as_bool()
            || !within(field.CurrentBoundingRectangle()?, point)
        {
            return Ok(false);
        }
        let writable = if let Ok(pattern) =
            field.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
        {
            !pattern.CurrentIsReadOnly()?.as_bool()
        } else if let Ok(pattern) =
            field.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
        {
            let value = pattern
                .DocumentRange()?
                .GetAttributeValue(UIA_IsReadOnlyAttributeId)?;
            bool::try_from(&value) == Ok(false)
        } else {
            false
        };
        Ok(writable
            && Self::focused() == Some(self)
            && api
                .CompareElements(&field, &api.GetFocusedElement()?)?
                .as_bool())
    }
    unsafe fn insert(self, text: &str, native: bool) -> bool {
        if Target::focused() != Some(self) {
            return false;
        }
        if native {
            if self.native(None) != Some(true) {
                return false;
            }
            let value = HSTRING::from(text.replace("\r\n", "\n").replace('\n', "\r\n"));
            return SendMessageTimeoutW(
                HWND(self.control as _),
                EM_REPLACESEL,
                WPARAM(1),
                LPARAM(value.as_ptr() as isize),
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                500,
                None,
            )
            .0 != 0;
        }
        let mut events = Vec::new();
        // Unicode packets preserve the caret and selection without modifying the clipboard.
        for ch in text
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .encode_utf16()
        {
            for flags in [KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP] {
                events.push(event(VIRTUAL_KEY(0), ch, flags))
            }
        }
        Target::focused() == Some(self)
            && SendInput(&events, std::mem::size_of::<INPUT>() as i32) as usize == events.len()
    }
}
fn within(r: RECT, p: Option<POINT>) -> bool {
    p.is_none_or(|p| p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom)
}
#[derive(Clone, Copy)]
enum Click {
    Down,
    Up(POINT),
    Cancel,
}
thread_local! {static CLICK:Cell<Option<Click>>=const{Cell::new(None)};}
unsafe extern "system" fn click(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        match w.0 as u32 {
            WM_RBUTTONDOWN => CLICK.set(Some(Click::Cancel)),
            WM_LBUTTONDOWN if !matches!(CLICK.get(), Some(Click::Cancel)) => {
                CLICK.set(Some(Click::Down))
            }
            WM_LBUTTONUP if !matches!(CLICK.get(), Some(Click::Cancel)) => {
                CLICK.set(Some(Click::Up((*(l.0 as *const MSLLHOOKSTRUCT)).pt)))
            }
            _ => {}
        }
    }
    CallNextHookEx(None, code, w, l)
}
fn short(text: &str) -> String {
    let n = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if n.chars().count() <= 18 {
        n
    } else {
        format!("{}…", n.chars().take(17).collect::<String>())
    }
}
fn paint(c: &Canvas, text: &str) {
    c.pill(WIDTH, HEIGHT);
    c.icon("\u{e70f}", 22., 21., 16., ACCENT);
    c.text(&short(text), 38., 20.5, 131., 13., BOLD, INK, false);
    c.lens(173., 10., 35., 22., 11.);
    c.text("Esc", 173., 20.5, 35., 11., BOLD, DIM, true)
}
#[derive(Default)]
pub struct Fill {
    hwnd: HWND,
    hook: Option<HHOOK>,
    text: String,
    shape: Shape,
    back: crate::backing::Backing,
    scale: f32,
    start: Option<Instant>,
    pending: Option<(Instant, Option<POINT>, Option<Target>)>,
    response: Option<(Instant, Target, Receiver<bool>)>,
    ready: Option<(Target, bool)>,
    left: bool,
}
impl Drop for Fill {
    fn drop(&mut self) {
        self.stop();
        unsafe {
            if !self.hwnd.is_invalid() {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}
impl Fill {
    pub fn active(&self) -> bool {
        self.start.is_some()
    }
    pub fn stop(&mut self) {
        unsafe {
            if let Some(h) = self.hook.take() {
                let _ = UnhookWindowsHookEx(h);
            }
            if !self.hwnd.is_invalid() {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
        self.back.hide();
        self.text.clear();
        self.start = None;
        self.pending = None;
        self.response = None;
        self.ready = None;
        self.scale = 0.;
        CLICK.set(None);
    }
    unsafe fn create(&mut self) -> windows::core::Result<()> {
        if self.hwnd.is_invalid() {
            let instance = GetModuleHandleW(None)?.into();
            RegisterClassW(&WNDCLASSW {
                lpszClassName: CLASS,
                hInstance: instance,
                lpfnWndProc: Some(pill_proc),
                ..Default::default()
            });
            self.hwnd = CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                CLASS,
                w!("Fill text field"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance),
                None,
            )?;
            let _ = SetWindowDisplayAffinity(self.hwnd, WDA_EXCLUDEFROMCAPTURE);
        }
        self.hook = SetWindowsHookExW(
            WH_MOUSE_LL,
            Some(click),
            GetModuleHandleW(None).ok().map(Into::into),
            0,
        )
        .ok();
        Ok(())
    }
    pub fn arm(&mut self, key: &str, label: &str) -> Result<(), &'static str> {
        self.stop();
        let initial = unsafe { Target::focused() };
        let mut text = vault::read(key).map_err(|_| "Could not unlock saved text")?;
        if text.is_empty() {
            if let editor::Answer::Save(value) = editor::ask(label, "", true) {
                vault::write(key, &value).map_err(|_| "Could not save text")?;
                text = value;
                if let Some(w) = initial {
                    unsafe {
                        let _ = SetForegroundWindow(HWND(w.window as _));
                    }
                }
            } else {
                return Ok(());
            }
        }
        unsafe {
            self.create().map_err(|_| "Could not create text preview")?;
            self.left = GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0;
        }
        self.text = text;
        self.start = Some(Instant::now());
        self.pending = initial.map(|f| (Instant::now() + Duration::from_millis(20), None, Some(f)));
        Ok(())
    }
    unsafe fn show(&mut self, p: POINT, brush: &Painter) {
        let (r, s) = editor::monitor(p);
        let px = |v: f32| (v * s).round() as i32;
        let place = |a: i32, lo: i32, hi: i32, size: i32, gap: i32| {
            if a + gap + size <= hi {
                a + gap
            } else {
                (a - gap - size).max(lo)
            }
        };
        let pos = POINT {
            x: place(p.x, r.left, r.right, px(WIDTH), px(17.)),
            y: place(p.y, r.top, r.bottom, px(HEIGHT), px(21.)),
        };
        if s != self.scale {
            if let Some(c) = brush.surface(WIDTH, HEIGHT, s) {
                paint(&c, &self.text);
                self.shape.sync(self.hwnd, WIDTH, HEIGHT, s);
                if c.present(self.hwnd, pos) {
                    self.scale = s;
                }
            }
        }
        let _ = SetWindowPos(
            self.hwnd,
            Some(HWND_TOPMOST),
            pos.x,
            pos.y,
            0,
            0,
            SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOSIZE,
        );
        self.back
            .place(self.hwnd, pos, (WIDTH, HEIGHT), HEIGHT / 2., s);
        self.back.under(self.hwnd);
    }
    pub unsafe fn tick(&mut self, p: POINT, brush: &Painter) -> Result<(), &'static str> {
        let Some(start) = self.start else {
            return Ok(());
        };
        let down = |v: VIRTUAL_KEY| GetAsyncKeyState(v.0 as i32) < 0;
        let mut tap = CLICK.take();
        if self.hook.is_none() {
            let left = down(VK_LBUTTON);
            if left != self.left {
                tap = Some(if left { Click::Down } else { Click::Up(p) });
                self.left = left;
            }
        }
        if down(VK_ESCAPE)
            || down(VK_RBUTTON)
            || matches!(tap, Some(Click::Cancel))
            || start.elapsed().as_secs() >= 90
        {
            self.stop();
            return Ok(());
        }
        if let Some(c) = tap {
            self.response = None;
            self.pending = None;
            self.ready = None;
            if let Click::Up(point) = c {
                self.pending = Some((
                    Instant::now() + Duration::from_millis(45),
                    Some(point),
                    None,
                ));
            }
        }
        if let Some((due, point, prior)) = self.pending {
            if Instant::now() >= due {
                self.pending = None;
                if let Some(target) =
                    Target::focused().filter(|t| prior.is_none_or(|old| *t == old))
                {
                    match target.native(point) {
                        Some(true) => self.ready = Some((target, true)),
                        Some(false) => {}
                        None => {
                            let (tx, rx) = mpsc::channel();
                            self.response = Some((Instant::now(), target, rx));
                            thread::spawn(move || {
                                if CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() {
                                    let result = target.editable(point).unwrap_or(false);
                                    CoUninitialize();
                                    let _ = tx.send(result);
                                }
                            });
                        }
                    }
                }
            }
        }
        if let Some((since, t, rx)) = &self.response {
            match rx.try_recv() {
                Ok(true) if since.elapsed().as_millis() < 850 => {
                    self.ready = Some((*t, false));
                    self.response = None
                }
                Err(mpsc::TryRecvError::Empty) if since.elapsed().as_millis() < 850 => {}
                _ => self.response = None,
            }
        }
        if let Some((target, native)) = self.ready {
            if Target::focused() != Some(target) {
                self.ready = None;
            } else if ![VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN, VK_LBUTTON]
                .into_iter()
                .any(down)
            {
                let ok = target.insert(&self.text, native);
                self.stop();
                if !ok {
                    return Err("Windows blocked text insertion");
                }
                return Ok(());
            }
        }
        self.show(p, brush);
        Ok(())
    }
}
#[cfg(test)]
pub fn fixture(p: &Painter) {
    let c = p.surface(WIDTH, HEIGHT, 2.).unwrap();
    paint(&c, "Thanks for your help!");
    c.save("fill.bmp")
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview() {
        assert_eq!(short("   Hi\r\nthere  "), "Hi there");
        assert_eq!(short("012345678901234567890"), "01234567890123456…");
        assert!(short(&"🌙".repeat(90)).chars().count() <= 18);
    }
    #[test]
    fn outside_click_rejected() {
        let r = RECT {
            left: -265,
            top: 90,
            right: -30,
            bottom: 250,
        };
        assert!(within(r, None));
        assert!(within(r, Some(POINT { x: -144, y: 102 })));
        assert!(!within(r, Some(POINT { x: -22, y: 102 })));
    }
}
