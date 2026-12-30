//! Local composition. English typing goes straight to Windows. Nothing typed is logged or sent anywhere.
//! Chosen Chinese words are remembered on this computer, unless the setting is off or it is a password.
use crate::{draw::*, editor, glass::Shape, ime::{Dictionary, Mix}, memory::{self, Memory}, shell, shortcuts, typing::{Tools, Typing}};
use livepixel::Prefs;
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    thread::JoinHandle,
    time::{Duration, Instant},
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
    /// Words that may come next are on the screen. Only the digits and Esc belong to them.
    static AHEAD:Cell<bool>=const{Cell::new(false)};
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
    /// To the next choice or the one before.
    Step(bool),
    /// Between syllables.
    Mark,
    /// The first or the last character of the marked word only.
    Edge(bool),
    /// Never suggest this one again. None: the marked one.
    Forget(Option<usize>),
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
    let digit = (VK_1.0..=VK_9.0).contains(&k.0).then(|| (k.0 - VK_1.0) as usize);
    if COMPOSING.get() && digit.is_some() && down(VK_CONTROL) && down(VK_SHIFT) && !down(VK_MENU) {
        let Some(g) = context() else { return false };
        PENDING.with_borrow_mut(|q| q.push_back((g.hwndActive, g.hwndFocus, Key::Forget(digit))));
        return true;
    }
    if AHEAD.get() && ZH.get() && digit.is_none() && k != VK_ESCAPE && !(VK_A.0..=VK_Z.0).contains(&k.0) {
        AHEAD.set(false);
        PENDING.with_borrow_mut(|q| q.push_back((HWND::default(), HWND::default(), Key::Cancel)))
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
    } else if let Some(i) = digit.filter(|_| COMPOSING.get() || AHEAD.get()) {
        Key::Select(i)
    } else if AHEAD.get() && k == VK_ESCAPE {
        Key::Cancel
    } else if COMPOSING.get() && k == VK_OEM_7 {
        Key::Mark
    } else if COMPOSING.get() && (k == VK_OEM_4 || k == VK_OEM_6) {
        Key::Edge(k == VK_OEM_4)
    } else if let Some(c) = punctuation(k).filter(|_| PUNCT.get()) {
        Key::Punctuation(c)
    } else if COMPOSING.get() {
        match k {
            VK_SPACE => Key::Select(usize::MAX),
            VK_ESCAPE => Key::Cancel,
            VK_RETURN => Key::Raw,
            VK_BACK => Key::Back,
            VK_NEXT | VK_OEM_PLUS | VK_DOWN => Key::Page(true),
            VK_PRIOR | VK_OEM_MINUS | VK_UP => Key::Page(false),
            VK_RIGHT | VK_TAB => Key::Step(true),
            VK_LEFT => Key::Step(false),
            VK_DELETE => Key::Forget(None),
            VK_HOME | VK_END => {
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
        // A selection may leave letters over. `tick` says when the composition is finished.
        Key::Raw | Key::Cancel | Key::Punctuation(_) => COMPOSING.set(false),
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
/// The key behind a Chinese punctuation mark.
fn typed(c: char) -> Option<char> {
    "，。；、【】’".chars().zip(",.;/[]'".chars()).find(|p| p.0 == c).map(|p| p.1)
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
    dict: Option<Dictionary>,
    /// The dictionary is put in order while the first letters are still on their way.
    coming: Option<JoinHandle<Dictionary>>,
    memory: Memory,
    mix: Mix,
    typing: Typing,
    /// Letters of a password are passed on as they are.
    secret: bool,
    /// When the words that may come next go away.
    until: Option<Instant>,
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
        self.typing.size = 9;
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
    /// The dictionary, at the latest now.
    fn load(&mut self) {
        if self.dict.is_none() {
            let ready = self.coming.take().and_then(|t| t.join().ok());
            let dict = ready.unwrap_or_else(Dictionary::new);
            self.memory = Memory::load(&livepixel::local(memory::FILE), &dict);
            self.dict = Some(dict)
        }
    }
    /// Words that may come after the one just sent.
    fn ahead(&self) -> Vec<String> {
        let (Some(dict), Some(word)) = (&self.dict, self.memory.last()) else { return vec![] };
        let mut out = self.memory.next(word);
        for w in dict.endings(word, 9) {
            if !out.contains(&w) {
                out.push(w)
            }
        }
        out.truncate(9);
        out
    }
    pub fn cancel(&mut self) {
        COMPOSING.set(false);
        AHEAD.set(false);
        self.typing.clear();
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
            .typing
            .shown()
            .iter()
            .map(|c| c.text.clone())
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
        c.text(&(self.typing.done() + &self.typing.spelling()), 22., 20., width - 104., 14., BOLD, INK, false);
        c.text(
            &format!(
                "{}/{}",
                self.typing.page() + 1,
                self.typing.pages()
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
            if i + self.typing.page() * 9 == self.typing.at {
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
                if on && self.dict.is_none() && self.coming.is_none() {
                    self.coming = Some(std::thread::spawn(Dictionary::new))
                }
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
            if self.focus != Some((window, focus)) {
                self.memory.stop()
            }
            self.focus = Some((window, focus));
            if self.anchor.is_none() {
                (self.anchor, self.secret) = self.caret.find(&g)
            }
            if self.secret {
                let plain = match key {
                    Key::Letter(c) | Key::Literal(c) => Some(c),
                    Key::Punctuation(c) => typed(c),
                    _ => None,
                };
                self.cancel();
                if let Some(c) = plain {
                    send(&c.to_string());
                }
                continue;
            }
            self.load();
            let dict = self.dict.as_ref().unwrap();
            let tools = Tools { dict, memory: &self.memory, mix: &self.mix, preferred: &prefs.preferred, ahead: prefs.match_prefix };
            let typing = &mut self.typing;
            let mut output = None;
            // What to remember of it.
            let mut learn = vec![];
            match key {
                Key::Letter(ch) => typing.letter(ch, &tools),
                Key::Mark => typing.mark(&tools),
                Key::Back => typing.back(&tools),
                Key::Page(forward) => typing.turn(forward),
                Key::Step(forward) => typing.step(forward),
                Key::Select(i) => {
                    let i = if i == usize::MAX { Some(typing.at) } else { typing.place(i) };
                    let first = typing.choices.first().map(|c| c.text.clone());
                    if typing.choices.is_empty() {
                        output = Some(typing.raw())
                    } else if let Some((text, words)) = i.and_then(|i| typing.choose(i, &tools)) {
                        if words.len() == 1 && words[0].1 {
                            self.memory.passed_over(&first.unwrap_or_default())
                        }
                        learn = words;
                        output = Some(text)
                    }
                }
                Key::Edge(first) => {
                    let word = typing.choices.get(typing.at).map(|c| c.text.clone()).unwrap_or_default();
                    let c = if first { word.chars().next() } else { word.chars().last() };
                    output = c.map(|c| format!("{}{c}", typing.done()))
                }
                Key::Raw => output = Some(typing.raw()),
                Key::Literal(ch) => output = Some(format!("{}{ch}", typing.raw())),
                Key::Punctuation(ch) => {
                    // The marked word, with what is left of the letters, and the mark behind it.
                    let mut text = typing.raw();
                    while typing.marked().is_some() {
                        if let Some((all, words)) = typing.choose(typing.at, &tools) {
                            text = all;
                            learn = words;
                            break;
                        }
                    }
                    self.typing.clear();
                    text.push(ch);
                    output = Some(text)
                }
                Key::Forget(i) => {
                    let i = i.map_or(Some(typing.at), |i| typing.place(i));
                    if let Some(word) = i.and_then(|i| typing.choices.get(i)).map(|c| c.text.clone()) {
                        self.memory.forget(&word);
                        let tools = Tools { dict, memory: &self.memory, mix: &self.mix, preferred: &prefs.preferred, ahead: prefs.match_prefix };
                        typing.refresh(&tools)
                    }
                }
                _ => {}
            }
            if let Some(output) = output.filter(|o| !o.is_empty()) {
                let anchor = self.anchor;
                self.cancel();
                if GetForegroundWindow() == window && !send(&output) {
                    result = Some("Windows blocked input")
                }
                let ends = output.chars().last().is_some_and(|c| !c.is_alphanumeric());
                if prefs.learn_words && !learn.is_empty() {
                    self.memory.learn(&learn, self.dict.as_ref().unwrap())
                } else if let Some((word, _)) = learn.last().and_then(|l| l.0.last()) {
                    self.memory.sent(word)
                }
                if ends || learn.is_empty() {
                    self.memory.stop()
                } else if prefs.next_words {
                    self.typing.offer(self.ahead());
                    if !self.typing.is_empty() {
                        AHEAD.set(true);
                        self.focus = Some((window, focus));
                        // The caret has moved on by the text just sent.
                        self.anchor = anchor;
                        self.until = Some(Instant::now() + Duration::from_secs(6));
                        self.show(&g, brush)
                    }
                }
                continue;
            }
            if self.typing.is_empty() {
                self.cancel();
                continue;
            }
            COMPOSING.set(!self.typing.ahead);
            self.show(&g, brush)
        }
        if self.typing.ahead && self.until.is_some_and(|u| Instant::now() > u) {
            self.cancel()
        }
        if let Some(dict) = &self.dict {
            self.memory.save(dict, false)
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
            if let Some(dict) = &self.dict {
                self.memory.save(dict, true)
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
        for (a, b, c) in [(true, false, 'a'), (false, true, 'a'), (true, true, 'A')] {
            assert_eq!(letter(65, a, b), Key::Literal(c))
        }
        assert_eq!(punctuation(VK_OEM_COMMA), Some('，'));
    }
}
