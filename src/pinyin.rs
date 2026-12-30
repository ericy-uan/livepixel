//! Local composition. English typing goes straight to Windows. Nothing typed is logged or sent anywhere.
//! Chosen Chinese words are remembered on this computer, unless the setting is off or it is a password.
use crate::{draw::*, editor, glass::Shape, candidates::{Plan, Spot}, extras, ime::{Dictionary, Mix}, memory::Memory, shell, shortcuts, typing::{Tools, Typing}};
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
    /// Letters after v are numbers. The digits write, and letters choose.
    static NUMBERS:Cell<bool>=const{Cell::new(false)};
    /// The key ; finishes a syllable of double Pinyin.
    static HALF:Cell<bool>=const{Cell::new(false)};
    /// The last key was a digit: 3.14 and 9:30 keep their marks.
    static DIGIT:Cell<bool>=const{Cell::new(false)};
    /// English for a moment, after Shift alone.
    static PAUSED:Cell<bool>=const{Cell::new(false)};
    /// Syllables are written out, not two keys each.
    static WRITTEN:Cell<bool>=const{Cell::new(true)};
    static SHIFT:Cell<bool>=const{Cell::new(true)};
    static ALONE:Cell<Option<Instant>>=const{Cell::new(None)};
    static CAPS_DOWN:Cell<bool>=const{Cell::new(false)};
    /// Mouse messages of the box, in its own pixels.
    static MOUSE:RefCell<Vec<(u32,i32,i32)>>=const{RefCell::new(Vec::new())};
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
    /// The composition is given up, and the program gets the key.
    Leave,
}
/// What the keys mean depends on this.
#[derive(Clone, Copy, Default)]
struct State {
    composing: bool,
    ahead: bool,
    punctuation: bool,
    numbers: bool,
    half: bool,
    after_digit: bool,
}
/// What a key does. `ch`: the character it writes. None: it is not for the Chinese input.
fn decide(k: VIRTUAL_KEY, ch: Option<char>, left: bool, right: bool, s: State) -> Option<Key> {
    let shift = left || right;
    if (VK_A.0..=VK_Z.0).contains(&k.0) {
        let c = (k.0 as u8).to_ascii_lowercase();
        return Some(if s.numbers && !shift { Key::Select((c - b'a') as usize) } else { letter(k.0, left, right) });
    }
    if s.composing && s.numbers {
        if let Some(c) = ch.filter(|c| c.is_ascii_digit() || "+-*/().^%=".contains(*c)) {
            return Some(Key::Letter(c));
        }
    }
    if s.half && ch == Some(';') {
        return Some(Key::Letter(';'));
    }
    let digit = ch.filter(|_| !shift).and_then(|c| c.to_digit(10));
    if let Some(d) = digit {
        return match d {
            0 => s.composing.then_some(Key::Select(9)),
            d => (s.composing || s.ahead).then_some(Key::Select(d as usize - 1)),
        };
    }
    if s.ahead && k == VK_ESCAPE {
        return Some(Key::Cancel);
    }
    if s.composing {
        match k {
            VK_SPACE => return Some(Key::Select(usize::MAX)),
            VK_ESCAPE => return Some(Key::Cancel),
            VK_RETURN => return Some(Key::Raw),
            VK_BACK => return Some(Key::Back),
            VK_NEXT | VK_DOWN => return Some(Key::Page(true)),
            VK_PRIOR | VK_UP => return Some(Key::Page(false)),
            VK_TAB => return Some(Key::Step(!shift)),
            VK_RIGHT => return Some(Key::Step(true)),
            VK_LEFT => return Some(Key::Step(false)),
            VK_DELETE => return Some(Key::Forget(None)),
            VK_HOME | VK_END => return Some(Key::Leave),
            _ => {}
        }
        match ch {
            Some('=') => return Some(Key::Page(true)),
            Some('-') => return Some(Key::Page(false)),
            Some('\'') => return Some(Key::Mark),
            Some('[') => return Some(Key::Edge(true)),
            Some(']') => return Some(Key::Edge(false)),
            _ => {}
        }
    }
    let c = ch.filter(|c| c.is_ascii_punctuation() || matches!(c, '£' | '¥'))?;
    let chinese = s.punctuation && extras::mark(c).is_some() && !(s.after_digit && matches!(c, '.' | ',' | ':'));
    // Any other mark finishes the word first and then stands behind it.
    (chinese || s.composing).then_some(Key::Punctuation(c))
}
/// The character this key writes on the keyboard of the program in front.
unsafe fn character(k: VIRTUAL_KEY, scan: u32, shift: bool) -> Option<char> {
    let layout = GetKeyboardLayout(GetWindowThreadProcessId(GetForegroundWindow(), None));
    let mut state = [0u8; 256];
    if shift {
        state[VK_SHIFT.0 as usize] = 0x80
    }
    let mut out = [0u16; 4];
    // 4: leave accents that wait for a letter alone.
    let n = ToUnicodeEx(k.0 as u32, scan, &state, &mut out, 4, Some(layout));
    (n == 1).then(|| char::from_u32(out[0] as u32)).flatten().filter(|c| !c.is_control())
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
unsafe fn route(k: VIRTUAL_KEY, scan: u32) -> bool {
    let down = |v: VIRTUAL_KEY| GetAsyncKeyState(v.0 as i32) < 0;
    if k == VK_CAPITAL {
        if shortcuts::excluded("pinyin") {
            return false;
        }
        if !CAPS_DOWN.replace(true) {
            ZH.set(!ZH.get());
            PAUSED.set(false);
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
    let after_digit = DIGIT.replace(false);
    if !ZH.get()
        || PAUSED.get()
        || [VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
            .into_iter()
            .any(down)
        || shortcuts::excluded("pinyin")
    {
        return false;
    }
    let (l, r) = (down(VK_LSHIFT), down(VK_RSHIFT));
    let ch = character(k, scan, l || r);
    let state = State {
        composing: COMPOSING.get(),
        ahead: AHEAD.get(),
        punctuation: PUNCT.get(),
        numbers: NUMBERS.get(),
        half: HALF.get(),
        after_digit,
    };
    let Some(key) = decide(k, ch, l, r, state) else {
        DIGIT.set(ch.is_some_and(|c| c.is_ascii_digit()));
        return false;
    };
    if key == Key::Leave {
        COMPOSING.set(false);
        PENDING.with_borrow_mut(|q| q.push_back((HWND::default(), HWND::default(), Key::Cancel)));
        return false;
    }
    let Some(g) = context() else { return false };
    match key {
        Key::Letter(c) => {
            if !COMPOSING.replace(true) {
                NUMBERS.set(c == 'v' && WRITTEN.get())
            }
        }
        // A selection may leave letters over. `tick` says when the composition is finished.
        Key::Raw | Key::Cancel | Key::Punctuation(_) => COMPOSING.set(false),
        _ => {}
    }
    PENDING.with_borrow_mut(|q| q.push_back((g.hwndActive, g.hwndFocus, key)));
    true
}
/// Shift was pressed and let go, and nothing else: English until it happens again.
unsafe fn shift_alone(k: VIRTUAL_KEY, up: bool) {
    let shift = matches!(k, VK_LSHIFT | VK_RSHIFT | VK_SHIFT);
    if !up {
        // A held key repeats. Only the first press starts the clock.
        if !shift {
            ALONE.set(None)
        } else if GetAsyncKeyState(VK_SHIFT.0 as i32) >= 0 {
            GetAsyncKeyState(VK_LBUTTON.0 as i32);
            ALONE.set(Some(Instant::now()))
        }
        return;
    }
    if !shift || !ZH.get() || !SHIFT.get() {
        return;
    }
    let short = ALONE.take().is_some_and(|t| t.elapsed() < Duration::from_millis(350));
    // Shift with a click marks text.
    let other = [VK_LBUTTON, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN].iter().any(|v| GetAsyncKeyState(v.0 as i32) != 0 && (*v == VK_LBUTTON || GetAsyncKeyState(v.0 as i32) < 0));
    if short && !other && !shortcuts::excluded("pinyin") {
        if COMPOSING.replace(false) {
            if let Some(g) = context() {
                PENDING.with_borrow_mut(|q| q.push_back((g.hwndActive, g.hwndFocus, Key::Raw)))
            }
        }
        PAUSED.set(!PAUSED.get());
        PENDING.with_borrow_mut(|q| q.push_back((HWND::default(), HWND::default(), Key::Toggle(!PAUSED.get()))));
        let _ = PostMessageW(Some(OWNER.get()), WAKE, WPARAM(0), LPARAM(0));
    }
}
unsafe extern "system" fn keys(n: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if n == HC_ACTION as i32 {
        let event = &*(lp.0 as *const KBDLLHOOKSTRUCT);
        let k = VIRTUAL_KEY(event.vkCode as u16);
        if k != VK_PACKET {
            shift_alone(k, matches!(wp.0 as u32, WM_KEYUP | WM_SYSKEYUP))
        }
        if matches!(wp.0 as u32, WM_KEYUP | WM_SYSKEYUP) {
            if k == VK_CAPITAL && CAPS_DOWN.replace(false) {
                return LRESULT(1);
            }
        } else if wp.0 as u32 == WM_KEYDOWN && k != VK_PACKET && route(k, event.scanCode) {
            let _ = PostMessageW(Some(OWNER.get()), WAKE, WPARAM(0), LPARAM(0));
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, n, wp, lp)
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
fn tools<'a>(dict: &'a Dictionary, memory: &'a Memory, mix: &'a Mix, p: &'a Prefs) -> Tools<'a> {
    Tools { dict, memory, mix, preferred: &p.preferred, ahead: p.match_prefix, signs: p.symbols, traditional: p.traditional, double: &p.double_pinyin }
}
unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let at = |l: LPARAM| ((l.0 & 0xffff) as i16 as i32, (l.0 >> 16 & 0xffff) as i16 as i32);
    match m {
        // The program that is written in keeps the keyboard.
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE | WM_LBUTTONUP => {
            let (x, y) = at(l);
            MOUSE.with_borrow_mut(|q| q.push((m, x, y)));
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            MOUSE.with_borrow_mut(|q| q.push((m, (w.0 >> 16) as i16 as i32, 0)));
            return LRESULT(0);
        }
        _ => {}
    }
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
    quotes: extras::Quotes,
    /// Letters of a password are passed on as they are.
    secret: bool,
    /// When the words that may come next go away.
    until: Option<Instant>,
    focus: Option<(HWND, HWND)>,
    plan: Plan,
    scale: f32,
    over: Option<Spot>,
    list: bool,
    zoom: f32,
    shape: Shape,
    back: crate::backing::Backing,
    /// Where the composition began. It stays there, so the box does not wander while typing.
    anchor: Option<RECT>,
    caret: crate::caret::Finder,
}
impl Chinese {
    pub unsafe fn configure(&mut self, owner: HWND, prefs: &Prefs) -> bool {
        self.cancel();
        if self.memory.deleted() {
            self.memory = Memory::load(&livepixel::local(livepixel::WORDS), self.dict.as_ref().unwrap())
        }
        self.typing.size = prefs.choices as usize;
        self.list = prefs.choices_list;
        self.zoom = prefs.choices_scale as f32 / 100.;
        PUNCT.set(prefs.chinese_punctuation);
        SHIFT.set(prefs.shift_switch);
        WRITTEN.set(prefs.double_pinyin.is_empty());
        self.mix = Mix::new(&prefs.mixed_sounds);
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
            self.memory = Memory::load(&livepixel::local(livepixel::WORDS), &dict);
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
    /// The box is open. A click elsewhere closes it, which only the beat can see.
    pub fn writing(&self) -> bool {
        self.focus.is_some()
    }
    pub fn cancel(&mut self) {
        COMPOSING.set(false);
        AHEAD.set(false);
        NUMBERS.set(false);
        HALF.set(false);
        self.typing.clear();
        self.focus = None;
        self.over = None;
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
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                ..Default::default()
            });
            let Ok(h) = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW,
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
        self.plan = Plan::new(&self.typing, self.list, |s, px, f| brush.measure(s, px, f));
        let (width, height) = (self.plan.w, self.plan.h);
        let scale = (scale * self.zoom).min((r.right - r.left - 8) as f32 / width);
        self.scale = scale;
        let (w, h) = ((width * scale).round() as i32, (height * scale).round() as i32);
        let Some(c) = brush.surface(width, height, scale) else {
            return;
        };
        self.plan.paint(&c, &self.typing, self.over);
        self.shape.sync(self.hwnd, width, height, scale);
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
            self.back.place(self.hwnd, pos, (width, height), (height / 2.).min(crate::glass::RADIUS), scale);
            self.back.under(self.hwnd);
        }
    }
    unsafe fn under_mouse(&self) -> bool {
        !self.hwnd.is_invalid() && WindowFromPoint(shell::cursor()) == self.hwnd
    }
    /// A click takes a word, the wheel turns the page.
    unsafe fn mouse(&mut self, brush: &Painter) {
        let events = MOUSE.take();
        let Some((window, focus)) = self.focus.filter(|_| !self.typing.is_empty()) else { return };
        let mut over = self.over.filter(|_| self.under_mouse());
        for (m, x, y) in events {
            let key = if m == WM_MOUSEWHEEL {
                Some(Key::Page(x < 0))
            } else {
                over = self.plan.hit(x as f32 / self.scale, y as f32 / self.scale);
                match over.filter(|_| m == WM_LBUTTONUP) {
                    Some(Spot::Word(i)) => Some(Key::Select(i)),
                    Some(Spot::Back) => Some(Key::Page(false)),
                    Some(Spot::Next) => Some(Key::Page(true)),
                    None => None,
                }
            };
            if let Some(key) = key {
                PENDING.with_borrow_mut(|q| q.push_back((window, focus, key)))
            }
        }
        if over != self.over {
            self.over = over;
            if let Some(g) = context() {
                self.show(&g, brush)
            }
        }
    }
    pub unsafe fn tick(&mut self, prefs: &Prefs, brush: &Painter) -> Option<&'static str> {
        self.mouse(brush);
        if self.focus.is_some_and(|(h, f)| {
            GetForegroundWindow() != h
                || context().is_none_or(|g| g.hwndFocus != f)
                || GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 && !self.under_mouse()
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
                self.memory.stop();
                self.quotes = Default::default()
            }
            self.focus = Some((window, focus));
            if self.anchor.is_none() {
                (self.anchor, self.secret) = self.caret.find(&g)
            }
            if self.secret {
                let plain = match key {
                    Key::Letter(c) | Key::Literal(c) => Some(c),
                    Key::Punctuation(c) => Some(c),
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
            let kit = tools(dict, &self.memory, &self.mix, prefs);
            let typing = &mut self.typing;
            let mut output = None;
            // What to remember of it.
            let mut learn = vec![];
            match key {
                Key::Letter(ch) => typing.letter(ch, &kit),
                Key::Mark => typing.mark(&kit),
                Key::Back => typing.back(&kit),
                Key::Page(forward) => typing.turn(forward),
                Key::Step(forward) => typing.step(forward),
                Key::Select(i) => {
                    let i = if i == usize::MAX { Some(typing.at) } else { typing.place(i) };
                    let first = typing.choices.first().map(|c| c.text.clone());
                    if typing.choices.is_empty() {
                        output = Some(typing.raw())
                    } else if let Some((text, words)) = i.and_then(|i| typing.choose(i, &kit)) {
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
                        if let Some((all, words)) = typing.choose(typing.at, &kit) {
                            text = all;
                            learn = words;
                            break;
                        }
                    }
                    self.typing.clear();
                    match extras::mark(ch).filter(|_| prefs.chinese_punctuation) {
                        Some(m) => text += self.quotes.turn(m),
                        None => text.push(ch),
                    }
                    output = Some(text)
                }
                Key::Forget(i) => {
                    let i = i.map_or(Some(typing.at), |i| typing.place(i));
                    if let Some(word) = i.and_then(|i| typing.choices.get(i)).map(|c| if c.words.is_empty() { c.text.clone() } else { c.words.iter().map(|w| w.0.as_str()).collect() }) {
                        self.memory.forget(&word);
                        let kit = tools(dict, &self.memory, &self.mix, prefs);
                        typing.refresh(&kit)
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
            NUMBERS.set(self.typing.numbers());
            HALF.set(self.typing.half(&prefs.double_pinyin));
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
        let state = State { punctuation: true, ..Default::default() };
        let key = |k, c, s| decide(k, Some(c), false, false, s);
        assert_eq!(key(VK_OEM_COMMA, ',', state), Some(Key::Punctuation(',')));
        assert_eq!(key(VK_1, '1', state), None);
        assert_eq!(decide(VK_2, Some('@'), true, false, state), None);
        assert_eq!(decide(VK_SPACE, Some(' '), false, false, state), None);
        // 3.14
        assert_eq!(key(VK_OEM_PERIOD, '.', State { after_digit: true, ..state }), None);
        let on = State { composing: true, ..state };
        assert_eq!(key(VK_1, '1', on), Some(Key::Select(0)));
        assert_eq!(key(VK_NUMPAD3, '3', on), Some(Key::Select(2)));
        assert_eq!(key(VK_OEM_7, '\'', on), Some(Key::Mark));
        assert_eq!(key(VK_OEM_PLUS, '=', on), Some(Key::Page(true)));
        assert_eq!(decide(VK_2, Some('@'), true, false, on), Some(Key::Punctuation('@')));
        assert_eq!(decide(VK_TAB, None, true, false, on), Some(Key::Step(false)));
        assert_eq!(key(VK_1, '1', State { numbers: true, ..on }), Some(Key::Letter('1')));
        assert_eq!(key(VK_B, 'b', State { numbers: true, ..on }), Some(Key::Select(1)));
        assert_eq!(key(VK_OEM_1, ';', State { half: true, ..on }), Some(Key::Letter(';')));
        assert_eq!(key(VK_OEM_1, ';', on), Some(Key::Punctuation(';')));
    }
}
