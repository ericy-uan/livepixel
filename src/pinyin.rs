//! Local composition. English typing goes straight to Windows. Nothing typed is logged or learned.
use crate::{draw::*, editor, glass::Shape, shell, shortcuts};
use inputx_pinyin::{PinyinEngine, Session};
use livepixel::Prefs;
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
};
use windows::{
    core::w,
    Win32::{
        Foundation::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
};
const WAKE: u32 = WM_APP + 31;
const CLASS: windows::core::PCWSTR = w!("LivePixel.Pinyin.Candidates");
thread_local! {
    static OWNER:Cell<HWND>=const{Cell::new(HWND(std::ptr::null_mut()))};
    static ZH:Cell<bool>=const{Cell::new(false)};
    static PUNCT:Cell<bool>=const{Cell::new(true)};
    static COMPOSING:Cell<bool>=const{Cell::new(false)};
    static CAPS_DOWN:Cell<bool>=const{Cell::new(false)};
    static PENDING:RefCell<VecDeque<(HWND,HWND,Key)>>=const{RefCell::new(VecDeque::new())};
}
#[derive(Debug, PartialEq, Eq)]
enum Key {
    Toggle(bool),
    Letter(char),
    Literal(char),
    Select(usize),
    Punctuation(char),
    Back,
    Raw,
    Cancel,
    Page(bool),
}
fn letter(v: u16, left: bool, right: bool) -> Key {
    let ch = v as u8 as char;
    if left && right {
        Key::Literal(ch)
    } else if left || right {
        Key::Literal(ch.to_ascii_lowercase())
    } else {
        Key::Letter(ch.to_ascii_lowercase())
    }
}
fn punctuation(k: VIRTUAL_KEY) -> Option<char> {
    Some(match k {
        VK_OEM_COMMA => '，',
        VK_OEM_PERIOD => '。',
        VK_OEM_1 => '；',
        VK_OEM_2 => '、',
        VK_OEM_4 => '【',
        VK_OEM_6 => '】',
        VK_OEM_5 => '、',
        VK_OEM_7 => '’',
        _ => return None,
    })
}
unsafe fn context() -> Option<GUITHREADINFO> {
    let mut g = GUITHREADINFO {
        cbSize: std::mem::size_of::<GUITHREADINFO>() as _,
        ..Default::default()
    };
    GetGUIThreadInfo(0, &mut g).ok()?;
    if g.hwndFocus.is_invalid() || g.hwndActive != GetForegroundWindow() {
        return None;
    }
    let mut name = [0; 96];
    let len = GetClassNameW(g.hwndFocus, &mut name);
    let name = String::from_utf16_lossy(&name[..len as usize]).to_lowercase();
    if (name == "edit" || name.starts_with("richedit") || name.contains(".edit."))
        && GetWindowLongW(g.hwndFocus, GWL_STYLE) & (ES_READONLY | ES_PASSWORD) != 0
    {
        return None;
    }
    Some(g)
}
unsafe fn route(k: VIRTUAL_KEY) -> bool {
    let down = |v: VIRTUAL_KEY| GetAsyncKeyState(v.0 as i32) < 0;
    if k == VK_CAPITAL {
        if shortcuts::excluded("pinyin") {
            return false;
        }
        if !CAPS_DOWN.replace(true) {
            ZH.set(!ZH.get());
            COMPOSING.set(false);
            PENDING.with_borrow_mut(|q| {
                q.push_back((HWND::default(), HWND::default(), Key::Toggle(ZH.get())))
            });
        }
        return true;
    }
    if !ZH.get()
        || [VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
            .into_iter()
            .any(down)
        || shortcuts::excluded("pinyin")
    {
        return false;
    }
    let (l, r) = (down(VK_LSHIFT), down(VK_RSHIFT));
    let key = if (VK_A.0..=VK_Z.0).contains(&k.0) {
        letter(k.0, l, r)
    } else if l || r {
        return false;
    } else if COMPOSING.get() && (VK_1.0..=VK_9.0).contains(&k.0) {
        Key::Select((k.0 - VK_1.0) as usize)
    } else if let Some(c) = punctuation(k).filter(|_| PUNCT.get()) {
        Key::Punctuation(c)
    } else if COMPOSING.get() {
        match k {
            VK_SPACE => Key::Select(0),
            VK_ESCAPE => Key::Cancel,
            VK_RETURN => Key::Raw,
            VK_BACK => Key::Back,
            VK_NEXT | VK_OEM_PLUS => Key::Page(true),
            VK_PRIOR | VK_OEM_MINUS => Key::Page(false),
            VK_TAB | VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT => {
                COMPOSING.set(false);
                PENDING.with_borrow_mut(|q| {
                    q.push_back((HWND::default(), HWND::default(), Key::Cancel))
                });
                return false;
            }
            _ => return false,
        }
    } else {
        return false;
    };
    let Some(g) = context() else { return false };
    match key {
        Key::Letter(_) => COMPOSING.set(true),
        Key::Raw | Key::Cancel | Key::Select(_) | Key::Punctuation(_) => COMPOSING.set(false),
        _ => {}
    }
    PENDING.with_borrow_mut(|q| q.push_back((g.hwndActive, g.hwndFocus, key)));
    true
}
unsafe extern "system" fn keys(n: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if n == HC_ACTION as i32 {
        let k = VIRTUAL_KEY((*(lp.0 as *const KBDLLHOOKSTRUCT)).vkCode as u16);
        if matches!(wp.0 as u32, WM_KEYUP | WM_SYSKEYUP) {
            if k == VK_CAPITAL && CAPS_DOWN.replace(false) {
                return LRESULT(1);
            }
        } else if wp.0 as u32 == WM_KEYDOWN && k != VK_PACKET && route(k) {
            let _ = PostMessageW(Some(OWNER.get()), WAKE, WPARAM(0), LPARAM(0));
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, n, wp, lp)
}
fn lookup(engine: &PinyinEngine, letters: &str) -> Vec<String> {
    let mut s = Session::new(engine);
    for c in letters.chars() {
        s.input_char(c)
    }
    s.candidates().iter().take(81).cloned().collect()
}
fn suggestions(engine: &PinyinEngine, p: &Prefs, letters: &str) -> Vec<String> {
    if letters.is_empty() {
        return vec![];
    }
    let mut out = vec![];
    for exact in [true, false] {
        for (input, word) in &p.preferred {
            if (if exact {
                input == letters
            } else {
                p.match_prefix && input.starts_with(letters)
            }) && !out.contains(word)
            {
                out.push(word.clone())
            }
        }
    }
    let mut words = lookup(engine, letters);
    // Join dictionary words when a whole sentence has no direct entry.
    if words.is_empty() && letters.len() > 1 && letters.len() <= 48 {
        let mut best = vec![None; letters.len() + 1];
        best[0] = Some((0usize, String::new()));
        for end in 1..=letters.len() {
            for start in (end.saturating_sub(18))..end {
                let Some((cost, prefix)) = best[start].clone() else {
                    continue;
                };
                if best[end].as_ref().is_some_and(|(c, _)| *c <= cost + 1) {
                    continue;
                }
                let mut options = vec![];
                engine
                    .dict()
                    .lookup_into(&letters[start..end], &mut options);
                if let Some(first) = options.first() {
                    best[end] = Some((cost + 1, prefix + first))
                }
            }
        }
        if let Some((_, text)) = best.pop().flatten() {
            words.push(text)
        }
    }
    for item in words {
        if !out.contains(&item) {
            out.push(item)
        }
    }
    out
}
fn send(text: &str) -> bool {
    let inputs: Vec<_> = text
        .encode_utf16()
        .flat_map(|c| {
            [KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP]
                .map(|f| shortcuts::event(VIRTUAL_KEY(0), c, f))
        })
        .collect();
    unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) as usize == inputs.len() }
}
unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    DefWindowProcW(h, m, w, l)
}
#[derive(Default)]
pub struct Chinese {
    hook: Option<HHOOK>,
    hwnd: HWND,
    engine: Option<PinyinEngine>,
    text: String,
    choices: Vec<String>,
    page: usize,
    focus: Option<(HWND, HWND)>,
    shape: Shape,
    back: crate::backing::Backing,
    /// Where the composition began. It stays there, so the box does not wander while typing.
    anchor: Option<RECT>,
    caret: crate::caret::Finder,
}
impl Chinese {
    pub unsafe fn configure(&mut self, owner: HWND, prefs: &Prefs) -> bool {
        self.cancel();
        PUNCT.set(prefs.chinese_punctuation);
        OWNER.set(owner);
        if !prefs.pinyin {
            if let Some(h) = self.hook.take() {
                let _ = UnhookWindowsHookEx(h);
            }
            ZH.set(false);
            CAPS_DOWN.set(false);
            return true;
        }
        if self.hook.is_none() {
            self.hook = SetWindowsHookExW(
                WH_KEYBOARD_LL,
                Some(keys),
                GetModuleHandleW(None).ok().map(Into::into),
                0,
            )
            .ok();
        }
        self.hook.is_some()
    }
    pub fn cancel(&mut self) {
        COMPOSING.set(false);
        self.text.clear();
        self.choices.clear();
        self.page = 0;
        self.focus = None;
        self.anchor = None;
        self.back.hide();
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }
    unsafe fn show(&mut self, g: &GUITHREADINFO, brush: &Painter) {
        if self.hwnd.is_invalid() {
            let Ok(m) = GetModuleHandleW(None) else {
                return;
            };
            RegisterClassW(&WNDCLASSW {
                hInstance: m.into(),
                lpfnWndProc: Some(proc),
                lpszClassName: CLASS,
                ..Default::default()
            });
            let Ok(h) = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TRANSPARENT,
                CLASS,
                w!("Pinyin"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(m.into()),
                None,
            ) else {
                return;
            };
            self.hwnd = h;
            let _ = SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE);
        }
        if self.anchor.is_none() {
            self.anchor = self.caret.find(g);
        }
        // No caret anywhere: the foot of the field with the focus is still nearer than the mouse.
        let place = self.anchor.unwrap_or_else(|| {
            let mut r = RECT::default();
            let _ = GetWindowRect(g.hwndFocus, &mut r);
            RECT {
                left: r.left + 12,
                top: r.bottom - 120,
                right: r.left + 13,
                bottom: r.bottom - 100,
            }
        });
        let anchor = POINT {
            x: place.left,
            y: place.bottom,
        };
        let (r, scale) = editor::monitor(anchor);
        let batch = self
            .choices
            .iter()
            .skip(self.page * 9)
            .take(9)
            .collect::<Vec<_>>();
        let widths = batch
            .iter()
            .map(|s| 28. + 16. * s.chars().count().min(8) as f32)
            .collect::<Vec<_>>();
        let width = (widths.iter().sum::<f32>() + 24.).clamp(236., 908.);
        let scale = scale.min((r.right - r.left - 8) as f32 / width);
        let (w, h) = ((width * scale).round() as i32, (74. * scale).round() as i32);
        let Some(c) = brush.surface(width, 74., scale) else {
            return;
        };
        c.pill(width, 74.);
        c.text(&self.text, 22., 20., width - 104., 14., BOLD, INK, false);
        c.text(
            &format!(
                "{}/{}",
                self.page + 1,
                self.choices.len().div_ceil(9).max(1)
            ),
            width - 78.,
            20.,
            54.,
            11.,
            REG,
            DIM,
            true,
        );
        let mut x = 12.;
        let step = (width - 24.) / widths.iter().sum::<f32>().max(1.);
        if batch.is_empty() {
            c.text(
                "Enter keeps the letters",
                22.,
                50.,
                205.,
                13.,
                REG,
                DIM,
                false,
            );
        }
        for (i, word) in batch.iter().enumerate() {
            let len = widths[i] * step.clamp(0.45, 1.35);
            if i == 0 {
                c.lens(x, 34., len, 30., 15.)
            }
            c.text(&(i + 1).to_string(), x + 3., 48., 15., 11., REG, DIM, true);
            c.text(word, x + 18., 48., len - 19., 15., BOLD, INK, false);
            x += len;
        }
        self.shape.sync(self.hwnd, width, 74., scale);
        let pos = POINT {
            x: (anchor.x - 10).clamp(r.left, (r.right - w).max(r.left)),
            y: if anchor.y + 6 + h <= r.bottom {
                anchor.y + 6
            } else {
                (place.top - h - 8).max(r.top)
            },
        };
        if c.present(self.hwnd, pos) {
            shell::top(self.hwnd);
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            self.back.place(self.hwnd, pos, (width, 74.), 37., scale);
            self.back.under(self.hwnd);
        }
    }
    pub unsafe fn tick(&mut self, prefs: &Prefs, brush: &Painter) -> Option<&'static str> {
        if self.focus.is_some_and(|(h, f)| {
            GetForegroundWindow() != h
                || context().is_none_or(|g| g.hwndFocus != f)
                || GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0
        }) {
            self.cancel()
        }
        let mut result = None;
        while let Some((window, focus, key)) = PENDING.with_borrow_mut(|q| q.pop_front()) {
            if let Key::Toggle(on) = key {
                self.cancel();
                result = Some(if on {
                    "简体中文   ·   Pinyin"
                } else {
                    "English"
                });
                continue;
            }
            if key == Key::Cancel {
                self.cancel();
                continue;
            }
            let Some(g) = context().filter(|g| g.hwndFocus == focus && g.hwndActive == window)
            else {
                self.cancel();
                continue;
            };
            self.focus = Some((window, focus));
            let mut output = String::new();
            let mut refresh = false;
            match key {
                Key::Letter(ch) => {
                    if self.text.len() < 48 {
                        self.text.push(ch);
                        refresh = true
                    }
                }
                Key::Back => {
                    self.text.pop();
                    refresh = true
                }
                Key::Select(i) => {
                    if let Some(item) = self.choices.get(self.page * 9 + i) {
                        output.clone_from(item)
                    } else if self.choices.is_empty() && i == 0 {
                        output.clone_from(&self.text)
                    }
                }
                Key::Raw => output.clone_from(&self.text),
                Key::Literal(ch) => {
                    if !self.text.is_empty() {
                        output.clone_from(&self.text)
                    }
                    output.push(ch)
                }
                Key::Punctuation(ch) => {
                    output.clone_from(self.choices.get(self.page * 9).unwrap_or(&self.text));
                    output.push(ch)
                }
                Key::Page(fwd) => {
                    if fwd {
                        self.page = (self.page + 1).min(self.choices.len().saturating_sub(1) / 9)
                    } else {
                        self.page = self.page.saturating_sub(1)
                    }
                }
                _ => {}
            }
            if !output.is_empty() {
                self.cancel();
                if GetForegroundWindow() == window && !send(&output) {
                    result = Some("Windows blocked input")
                }
                continue;
            }
            if self.text.is_empty() {
                self.cancel();
                continue;
            }
            if refresh {
                let engine = self.engine.get_or_insert_with(PinyinEngine::new);
                self.choices = suggestions(engine, prefs, &self.text);
                self.page = 0;
            }
            COMPOSING.set(true);
            self.show(&g, brush)
        }
        result
    }
}
impl Drop for Chinese {
    fn drop(&mut self) {
        unsafe {
            if let Some(h) = self.hook.take() {
                let _ = UnhookWindowsHookEx(h);
            }
            if !self.hwnd.is_invalid() {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chinese_and_shifts() {
        let engine = PinyinEngine::new();
        let mut p = Prefs::default();
        p.preferred.push(("yxq".into(), "优先区".into()));
        for seq in ["y", "yx", "yxq"] {
            assert_eq!(suggestions(&engine, &p, seq)[0], "优先区")
        }
        p.preferred.push(("yx".into(), "优先".into()));
        assert_eq!(suggestions(&engine, &p, "yx")[0], "优先");
        assert_eq!(suggestions(&engine, &p, "zhongguo")[0], "中国");
        assert!(suggestions(&engine, &p, "nihao")
            .iter()
            .any(|s| s == "你好"));
        for (a, b, c) in [(true, false, 'a'), (false, true, 'a'), (true, true, 'A')] {
            assert_eq!(letter(65, a, b), Key::Literal(c))
        }
        assert_eq!(punctuation(VK_OEM_COMMA), Some('，'));
    }
}
