//! Eyes and hands for the assistant in Start: it reads the controls of a window through UI
//! Automation and works them, opens things and presses keys.
//!
//! At the user's wish it also deletes, sends, buys, types passwords and runs commands, without asking.
//! What stays out is here and not in what the model is told, because a small model forgets: programs that
//! run as administrator, the tools that change Windows itself, games, and ending the session.
use crate::util::{file_stem, hwnd, id, process_path};
use crate::{apps, files, util, wins};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as Players;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Every action there is. A plan with another one is turned down.
pub const TOOLS: [&str; 23] = [
    "open_app", "focus_window", "close_window", "open_folder", "open_file", "open_settings", "open_url", "search_web",
    "type_text", "type_password", "press", "click", "scroll", "volume", "media", "minimize", "maximize", "restore", "snap_left",
    "snap_right", "show_desktop", "look", "wait",
];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    pub tool: String,
    pub value: String,
}

type Said<T> = std::result::Result<T, String>;

// What is allowed.

fn words(s: &str) -> Vec<String> {
    s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect()
}
/// Buttons that end everything that is open, or Windows as it is.
fn ends_session(label: &str) -> bool {
    let plain = label.to_lowercase();
    ["shut down", "restart now", "sign out", "log out", "reset this pc", "reset pc", "关机", "注销", "重置此电脑"].iter().any(|w| plain.contains(w))
}
/// These change Windows itself, and mostly run as administrator.
fn system_tool(exe: &str) -> bool {
    ["regedit", "mmc", "taskmgr", "consent", "credentialuibroker"].contains(&file_stem(exe).to_lowercase().as_str())
}
fn terminal(exe: &str) -> bool {
    const NAMES: [&str; 11] = ["windowsterminal", "openconsole", "conhost", "cmd", "powershell", "pwsh", "wsl", "bash", "mintty", "alacritty", "wezterm-gui"];
    NAMES.contains(&file_stem(exe).to_lowercase().as_str())
}
/// Enter sends a message there, so a new line within one needs Shift.
fn messenger(exe: &str, title: &str) -> bool {
    const EXES: [&str; 14] = [
        "whatsapp", "weixin", "wechat", "discord", "telegram", "slack", "teams", "ms-teams", "outlook", "olk", "messenger", "signal", "skype",
        "instagram",
    ];
    const PAGES: [&str; 11] =
        ["whatsapp", "gmail", "messenger", "discord", "outlook", "telegram", "instagram", "slack", "teams", "wechat", "direct messages"];
    let (exe, title) = (file_stem(exe).to_lowercase(), title.to_lowercase());
    EXES.iter().any(|e| exe == *e || exe.starts_with(&format!("{e}."))) || PAGES.iter().any(|p| title.contains(p))
}
fn runnable(path: &str) -> bool {
    const KINDS: [&str; 22] = [
        "exe", "com", "bat", "cmd", "ps1", "psm1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "msi", "msix", "scr", "reg", "hta", "jar", "lnk",
        "url", "cpl", "msc",
    ];
    std::path::Path::new(path).extension().is_none_or(|e| KINDS.contains(&e.to_string_lossy().to_lowercase().as_str()))
}
/// A plain web address, or nothing.
pub fn address(s: &str) -> Option<String> {
    let s = s.trim();
    let lower = s.to_ascii_lowercase();
    let rest = match lower.find("://") {
        Some(_) if lower.starts_with("https://") => &s[8..],
        Some(_) if lower.starts_with("http://") => &s[7..],
        Some(_) => return None,
        None => s,
    };
    let host = rest.split(['/', '?', '#']).next()?;
    let name = host.split(':').next()?;
    let port = host.split_once(':').is_none_or(|(_, p)| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    let fine = s.len() < 2048
        && port
        && (name.contains('.') || name == "localhost")
        && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-'))
        && !s.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '<' | '>' | '\\'));
    fine.then(|| if rest.len() == s.len() { format!("https://{s}") } else { s.to_string() })
}

// Which one is meant.

/// How well a name fits what was asked for; 0 is not at all.
fn fit(name: &str, wanted: &str) -> u32 {
    let (n, w) = (words(name), words(wanted));
    if n.is_empty() || w.is_empty() {
        return (name.trim() == wanted.trim() && !name.trim().is_empty()) as u32 * 100;
    }
    let (joined, asked) = (n.concat(), w.concat());
    if joined == asked {
        100
    } else if n.starts_with(&w) {
        85
    } else if w.starts_with(&n) && n.concat().len() > 2 {
        75
    } else if w.iter().all(|x| n.contains(x)) {
        65
    } else if asked.chars().count() > 2 && joined.starts_with(&asked) {
        60
    } else if !asked.is_ascii() && joined.contains(&asked) || asked.len() > 4 && joined.contains(&asked) {
        50
    } else {
        0
    }
}
fn best<T>(list: &[T], wanted: &str, name: impl Fn(&T) -> &str) -> Option<usize> {
    let score = |t: &T| (fit(name(t), wanted), std::cmp::Reverse(name(t).len()));
    (0..list.len()).filter(|i| fit(name(&list[*i]), wanted) > 0).max_by_key(|i| (score(&list[*i]), std::cmp::Reverse(*i)))
}
/// Other names for what every PC has.
fn alias(name: &str) -> &str {
    match name.trim().to_lowercase().as_str() {
        "记事本" => "Notepad",
        "计算器" => "Calculator",
        "画图" => "Paint",
        "设置" => "Settings",
        "文件资源管理器" | "资源管理器" | "explorer" | "file manager" | "files" => "File Explorer",
        "微信" => "WeChat",
        "chrome" => "Google Chrome",
        "edge" => "Microsoft Edge",
        "vs code" | "vscode" => "Visual Studio Code",
        _ => name,
    }
}
const FOLDERS: [(&str, &[&str]); 9] = [
    ("shell:Downloads", &["downloads", "download", "下载"]),
    ("shell:Personal", &["documents", "document", "my documents", "文档"]),
    ("shell:Desktop", &["desktop", "桌面"]),
    ("shell:My Pictures", &["pictures", "photos", "images", "图片"]),
    ("shell:My Music", &["music", "音乐"]),
    ("shell:My Video", &["videos", "video", "movies", "视频"]),
    ("shell:Profile", &["home", "user", "profile", "主文件夹"]),
    ("shell:MyComputerFolder", &["this pc", "computer", "my computer", "此电脑"]),
    ("shell:RecycleBinFolder", &["recycle bin", "trash", "回收站"]),
];
const SETTINGS: [(&str, &[&str]); 32] = [
    ("ms-settings:bluetooth", &["bluetooth", "devices", "蓝牙"]),
    ("ms-settings:network-wifi", &["wifi", "wi fi", "wireless", "无线"]),
    ("ms-settings:network-vpn", &["vpn"]),
    ("ms-settings:nightlight", &["night light", "夜间"]),
    ("ms-settings:display", &["display", "screen", "monitor", "resolution", "brightness", "显示", "屏幕"]),
    ("ms-settings:sound", &["sound", "audio", "speaker", "microphone", "声音"]),
    ("ms-settings:notifications", &["notification", "notifications", "通知"]),
    ("ms-settings:quiethours", &["focus", "do not disturb"]),
    ("ms-settings:personalization-background", &["wallpaper", "background", "壁纸", "背景"]),
    ("ms-settings:personalization-colors", &["colour", "colours", "color", "colors", "dark mode", "light mode", "accent", "颜色"]),
    ("ms-settings:lockscreen", &["lock screen", "锁屏"]),
    ("ms-settings:themes", &["theme", "themes", "主题"]),
    ("ms-settings:fonts", &["fonts", "font", "字体"]),
    ("ms-settings:taskbar", &["taskbar", "任务栏"]),
    ("ms-settings:personalization", &["personalisation", "personalization", "个性化"]),
    ("ms-settings:startupapps", &["startup", "启动"]),
    ("ms-settings:defaultapps", &["default apps", "defaults", "默认"]),
    ("ms-settings:appsfeatures", &["apps", "installed", "programs", "应用"]),
    ("ms-settings:windowsupdate", &["update", "updates", "windows update", "更新"]),
    ("ms-settings:batterysaver", &["battery", "电池"]),
    ("ms-settings:powersleep", &["power", "sleep", "电源"]),
    ("ms-settings:storagesense", &["storage", "disk", "存储"]),
    ("ms-settings:devices-touchpad", &["touchpad", "触摸板"]),
    ("ms-settings:mousetouchpad", &["mouse", "pointer", "鼠标"]),
    ("ms-settings:easeofaccess-keyboard", &["keyboard", "键盘"]),
    ("ms-settings:regionlanguage", &["language", "region", "语言"]),
    ("ms-settings:dateandtime", &["date", "time", "clock", "时间"]),
    ("ms-settings:printers", &["printer", "printers", "scanner", "打印机"]),
    ("ms-settings:yourinfo", &["account", "accounts", "账户"]),
    ("ms-settings:privacy", &["privacy", "security", "隐私"]),
    ("ms-settings:network", &["network", "internet", "ethernet", "网络"]),
    ("ms-settings:about", &["about", "system info", "specs", "关于"]),
];
fn place<'a>(list: &[(&'a str, &[&str])], wanted: &str) -> Option<&'a str> {
    let asked = words(wanted).join(" ");
    let asked = asked.trim_end_matches(" settings").trim_end_matches(" folder").trim_end_matches(" page");
    let exact = list.iter().find(|(_, names)| names.contains(&asked));
    let part = || {
        list.iter().find(|(_, names)| {
            names.iter().any(|n| if n.is_ascii() { format!(" {asked} ").contains(&format!(" {n} ")) } else { asked.contains(n) })
        })
    };
    exact.or_else(part).map(|x| x.0)
}

// Keys.

fn key(name: &str) -> Option<VIRTUAL_KEY> {
    let n = name.trim().to_lowercase();
    if let [c] = n.as_bytes() {
        if c.is_ascii_alphanumeric() {
            return Some(VIRTUAL_KEY(c.to_ascii_uppercase() as u16));
        }
    }
    if let Some(f) = n.strip_prefix('f').and_then(|f| f.parse::<u16>().ok()).filter(|f| (1..=24).contains(f)) {
        return Some(VIRTUAL_KEY(VK_F1.0 + f - 1));
    }
    Some(match n.as_str() {
        "enter" | "return" => VK_RETURN,
        "tab" => VK_TAB,
        "esc" | "escape" => VK_ESCAPE,
        "space" | "spacebar" => VK_SPACE,
        "backspace" => VK_BACK,
        "delete" | "del" => VK_DELETE,
        "insert" => VK_INSERT,
        "home" => VK_HOME,
        "end" => VK_END,
        "pageup" | "page up" | "pgup" => VK_PRIOR,
        "pagedown" | "page down" | "pgdn" => VK_NEXT,
        "up" | "arrow up" | "arrowup" | "up arrow" => VK_UP,
        "down" | "arrow down" | "arrowdown" | "down arrow" => VK_DOWN,
        "left" | "arrow left" | "arrowleft" | "left arrow" => VK_LEFT,
        "right" | "arrow right" | "arrowright" | "right arrow" => VK_RIGHT,
        "+" | "plus" => VK_OEM_PLUS,
        "-" | "minus" => VK_OEM_MINUS,
        "," | "comma" => VK_OEM_COMMA,
        "." | "period" => VK_OEM_PERIOD,
        _ => return None,
    })
}
/// The keys to hold and the one to press, if this may be pressed at all.
fn chord(s: &str) -> Said<(Vec<VIRTUAL_KEY>, VIRTUAL_KEY)> {
    let parts: Vec<&str> = s.split('+').map(str::trim).filter(|p| !p.is_empty()).collect();
    let Some((last, first)) = parts.split_last() else { return Err("No key was named.".into()) };
    let mut held = vec![];
    for m in first {
        held.push(match m.to_lowercase().as_str() {
            "ctrl" | "control" => VK_CONTROL,
            "shift" => VK_SHIFT,
            "alt" => VK_MENU,
            "win" | "windows" | "super" => return Err("Windows key combinations are not available. Use another action.".into()),
            _ => return Err(format!("There is no key {m}.")),
        });
    }
    let k = key(last).ok_or_else(|| format!("There is no key {last}."))?;
    if k == VK_F4 && held.contains(&VK_MENU) {
        return Err("Use close_window to close a window.".into());
    }
    Ok((held, k))
}
/// The shell's own keyboard hook lets these through, see `keys`.
const OURS: usize = 0x534d_4f4f;
fn stroke(k: VIRTUAL_KEY, up: bool) -> INPUT {
    let extended = matches!(k, VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT | VK_HOME | VK_END | VK_PRIOR | VK_NEXT | VK_INSERT | VK_DELETE);
    let mut flags = if up { KEYEVENTF_KEYUP } else { Default::default() };
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    let scan = unsafe { MapVirtualKeyW(k.0 as u32, MAPVK_VK_TO_VSC) } as u16;
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: k, wScan: scan, dwFlags: flags, dwExtraInfo: OURS, ..Default::default() } } }
}
fn letter(unit: u16, up: bool) -> INPUT {
    let flags = if up { KEYEVENTF_UNICODE | KEYEVENTF_KEYUP } else { KEYEVENTF_UNICODE };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wScan: unit, dwFlags: flags, dwExtraInfo: OURS, ..Default::default() } } }
}
fn send(all: &[INPUT]) -> Said<()> {
    let n = unsafe { SendInput(all, size_of::<INPUT>() as i32) } as usize;
    if n == all.len() { Ok(()) } else { Err("Windows did not take the keys.".into()) }
}

// The controls of a window.

struct Control {
    e: IUIAutomationElement,
    name: String,
    kind: &'static str,
    value: String,
    on: Option<bool>,
    enabled: bool,
}
fn kind(t: UIA_CONTROLTYPE_ID) -> Option<&'static str> {
    #[allow(non_upper_case_globals)]
    Some(match t {
        UIA_ButtonControlTypeId | UIA_SplitButtonControlTypeId => "button",
        UIA_CheckBoxControlTypeId => "checkbox",
        UIA_ComboBoxControlTypeId => "list box",
        UIA_EditControlTypeId => "text box",
        UIA_DocumentControlTypeId => "document",
        UIA_HyperlinkControlTypeId => "link",
        UIA_ListItemControlTypeId | UIA_DataItemControlTypeId => "item",
        UIA_MenuItemControlTypeId => "menu",
        UIA_RadioButtonControlTypeId => "option",
        UIA_TabItemControlTypeId => "tab",
        UIA_TreeItemControlTypeId => "tree item",
        UIA_TextControlTypeId => "text",
        _ => return None,
    })
}
fn short(s: &str, max: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > max { s.chars().take(max).collect::<String>() + "…" } else { s }
}

/// Which window came from what was just opened. A window of something else that happens to appear in the
/// meantime must not get what is typed next.
fn arrived(before: &[wins::Win], now: &[wins::Win], name: &str, owner: &str, front: isize, waited: u64) -> Option<isize> {
    let named = |w: &wins::Win| fit(&w.title, name) > 0 || fit(&file_stem(&w.exe), name) > 0 || w.title.to_lowercase().contains(&name.to_lowercase());
    let owned = |w: &wins::Win| !owner.is_empty() && (w.aumid.eq_ignore_ascii_case(owner) || file_stem(&w.exe).eq_ignore_ascii_case(owner));
    let fresh: Vec<_> = now.iter().filter(|w| !before.iter().any(|b| b.hwnd == w.hwnd)).collect();
    if let Some(w) = fresh.iter().find(|w| named(w)).or_else(|| fresh.iter().find(|w| owned(w))) {
        return Some(w.hwnd);
    }
    // Some programs have windows that are called something else altogether.
    if let [w] = fresh[..] {
        let started = !w.exe.is_empty() && !before.iter().any(|b| b.exe.eq_ignore_ascii_case(&w.exe));
        if waited > 2500 && w.hwnd == front && started {
            return Some(w.hwnd);
        }
    }
    // Programs that are open only once come forward instead.
    now.iter().find(|w| named(w)).filter(|w| waited > 900 && w.hwnd == front || waited > 4000).map(|w| w.hwnd)
}

/// The program web pages open in. Empty if Windows does not say.
fn browser() -> String {
    use windows::Win32::UI::Shell::{AssocQueryStringW, ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE};
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    let r = unsafe { AssocQueryStringW(ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE, w!("https"), w!("open"), Some(PWSTR(path.as_mut_ptr())), &mut len) };
    if r.is_ok() { file_stem(&String::from_utf16_lossy(&path[..(len as usize).saturating_sub(1)])) } else { String::new() }
}
/// If a web page has opened in the window in front. `was`: the one in front before. A browser that takes
/// long must not leave what is typed next to the document that is still in front, or again once Start closes.
fn browsed(before: &[wins::Win], now: &[wins::Win], browser: &str, was: isize, front: isize, waited: u64) -> bool {
    let Some(w) = now.iter().find(|w| w.hwnd == front) else { return false };
    if !browser.is_empty() && file_stem(&w.exe).eq_ignore_ascii_case(browser) {
        // One that was in front already only gets another tab.
        return front != was || waited > 1200;
    }
    // Some sites belong to an app.
    waited > 2500 && !before.iter().any(|b| b.hwnd == front)
}

pub struct Hands {
    apps: Vec<(String, String)>,
    /// The window that is being worked in.
    target: isize,
    stopped: Arc<dyn Fn() -> bool + Send + Sync>,
    search: Box<dyn Fn(&str) -> String + Send>,
    uia: IUIAutomation,
    lister: wins::Lister,
}

impl Hands {
    /// `apps`: id and name of everything in Start. `front`: the window that was in front before Start.
    /// Belongs on a worker thread with COM.
    pub fn new(apps: Vec<(String, String)>, front: isize, search: Box<dyn Fn(&str) -> String + Send>, stopped: Arc<dyn Fn() -> bool + Send + Sync>) -> Said<Self> {
        let uia: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) }.map_err(|_| "Windows did not let LivePixel see other windows.")?;
        if let Ok(u) = uia.cast::<IUIAutomation2>() {
            // A program that hangs must not take the assistant with it.
            unsafe {
                let _ = u.SetConnectionTimeout(2500);
                let _ = u.SetTransactionTimeout(6000);
            }
        }
        Ok(Self { apps, target: front, stopped, search, uia, lister: Default::default() })
    }
    fn rest(&self, ms: u64) -> Said<()> {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            if (self.stopped)() {
                return Err("Stopped.".into());
            }
            std::thread::sleep(Duration::from_millis(ms.min(40)));
        }
        Ok(())
    }
    fn others(&self) -> Vec<wins::Win> {
        let me = std::process::id();
        self.lister.list().into_iter().filter(|w| w.pid != me).collect()
    }
    /// What is open, front to back, for the model.
    pub fn windows(&self) -> Vec<String> {
        self.others().iter().take(14).map(|w| format!("{} ({})", short(&w.title, 60), file_stem(&w.exe))).collect()
    }
    fn exe(&self, h: isize) -> String {
        let pid = wins::pid(hwnd(h));
        self.lister.list().into_iter().find(|w| w.hwnd == h).map(|w| w.exe).or_else(|| process_path(pid)).unwrap_or_default()
    }
    fn called(&self) -> String {
        short(&wins::title(self.target), 60)
    }
    /// The window to work in has the keyboard, and may be worked in.
    fn grab(&self) -> Said<isize> {
        let h = self.target;
        if h == 0 || !wins::exists(h) {
            return Err("No window is chosen. Open or focus an app first.".into());
        }
        let (pid, exe) = (wins::pid(hwnd(h)), self.exe(h));
        if wins::elevated(pid) && !wins::elevated(std::process::id()) {
            return Err(format!("{} runs as administrator, which is left to you.", self.called()));
        }
        if wins::listed_game(&exe.to_lowercase()) {
            return Err("Games are left alone.".into());
        }
        for _ in 0..4 {
            let f = wins::foreground();
            if f == h || f != 0 && (wins::root_owner(f) == wins::root_owner(h) || wins::pid(hwnd(f)) == pid) {
                return Ok(f);
            }
            wins::activate(h);
            self.rest(180)?;
        }
        Err(format!("{} did not come to the front.", self.called()))
    }
    fn take(&mut self, h: isize) -> Said<String> {
        self.target = h;
        if wins::foreground() != h {
            wins::activate(h);
        }
        self.rest(450)?;
        Ok(format!("In front: {}", self.called()))
    }
    /// Wait for the window of something that was just opened. `owner`: the id of the app or the name of
    /// the program it belongs to, if that is known.
    fn arrive(&mut self, before: &[wins::Win], name: &str, owner: &str, patience: u64) -> Said<String> {
        let since = Instant::now();
        loop {
            self.rest(150)?;
            let waited = since.elapsed().as_millis() as u64;
            if let Some(h) = arrived(before, &self.others(), name, owner, wins::foreground(), waited) {
                return self.take(h);
            }
            if waited > patience {
                return Err(format!("{name} was started, but no window has appeared."));
            }
        }
    }
    fn show(&mut self, target: &str, name: &str, owner: &str) -> Said<String> {
        let before = self.others();
        if !util::open(target) {
            return Err(format!("{name} could not be opened."));
        }
        self.arrive(&before, name, owner, 9000)
    }
    fn browse(&mut self, url: &str) -> Said<String> {
        let (was, before, browser) = (wins::foreground(), self.others(), browser());
        if !util::open(url) {
            return Err("The browser could not be opened.".into());
        }
        let since = Instant::now();
        while since.elapsed() < Duration::from_secs(9) {
            self.rest(200)?;
            let front = wins::foreground();
            if browsed(&before, &self.others(), &browser, was, front, since.elapsed().as_millis() as u64) {
                self.take(front)?;
                self.rest(900)?;
                return Ok(format!("In front: {}", self.called()));
            }
        }
        self.target = 0;
        Ok("The page was handed to the browser, which is not in front.".into())
    }

    /// Carry out one step. What comes back is for the model and for the user.
    pub fn act(&mut self, s: &Step) -> Said<String> {
        if (self.stopped)() {
            return Err("Stopped.".into());
        }
        let v = s.value.trim();
        match s.tool.as_str() {
            "open_app" => self.open_app(v),
            "focus_window" => {
                let h = self.find_window(v)?;
                self.take(h)
            }
            "close_window" => {
                let h = if v.is_empty() { self.target } else { self.find_window(v)? };
                if h == 0 || !wins::exists(h) || wins::is_shell(wins::pid(hwnd(h))) && !self.others().iter().any(|w| w.hwnd == h) {
                    return Err("There is no such window.".into());
                }
                let name = short(&wins::title(h), 60);
                wins::close(h);
                self.rest(900)?;
                if wins::exists(h) && unsafe { IsWindowVisible(hwnd(h)).as_bool() } {
                    self.target = h;
                    return Ok(format!("{name} was asked to close. It is still there, perhaps with a question for you."));
                }
                self.target = self.others().iter().find(|w| !w.minimized).map_or(0, |w| w.hwnd);
                Ok(format!("Closed {name}"))
            }
            "open_folder" => match place(&FOLDERS, v) {
                Some(p) => self.show(p, v, "explorer"),
                None => {
                    let found = files::search(v, 12).unwrap_or_default().into_iter().filter(|f| f.folder).collect::<Vec<_>>();
                    let i = best(&found, v, |f| &f.name).ok_or_else(|| format!("No folder is called {v}."))?;
                    self.show(&found[i].path, &found[i].name, "explorer")
                }
            },
            "open_file" => {
                let found = files::search(v, 12).unwrap_or_default().into_iter().filter(|f| !f.folder && !runnable(&f.path)).collect::<Vec<_>>();
                let i = best(&found, v, |f| &f.name).ok_or_else(|| format!("No document is called {v}."))?;
                self.show(&found[i].path, &file_stem(&found[i].path), "")
            }
            "open_settings" => self.show(place(&SETTINGS, v).unwrap_or("ms-settings:"), "Settings", "SystemSettings"),
            "open_url" => {
                let url = address(v).ok_or_else(|| format!("{v} is not a web address."))?;
                self.browse(&url)
            }
            "search_web" => {
                if v.is_empty() {
                    return Err("There is nothing to search for.".into());
                }
                let url = (self.search)(v);
                self.browse(&url)
            }
            "type_text" => self.write(&s.value),
            "type_password" => self.password(v),
            "press" => self.press(v),
            "click" => self.click(v),
            "scroll" => self.scroll(!v.to_lowercase().contains("up")),
            "volume" => volume(v),
            "media" => media(v),
            "minimize" | "maximize" | "restore" | "snap_left" | "snap_right" => {
                if !v.is_empty() {
                    self.target = self.find_window(v)?;
                }
                self.arrange(&s.tool)
            }
            "show_desktop" => {
                if crate::taskbar::toggle_desktop() { Ok("The desktop is showing".into()) } else { Err("The desktop could not be shown.".into()) }
            }
            "look" => self.rest(400).map(|_| "Looked".into()),
            "wait" => {
                let secs = v.trim_end_matches(|c: char| !c.is_ascii_digit()).parse::<f32>().unwrap_or(1.0).clamp(0.2, 10.0);
                self.rest((secs * 1000.0) as u64).map(|_| format!("Waited {secs} s"))
            }
            t => Err(format!("There is no action {t}.")),
        }
    }
    fn open_app(&mut self, wanted: &str) -> Said<String> {
        let mut name = alias(wanted).to_string();
        if matches!(name.to_lowercase().as_str(), "browser" | "web browser" | "浏览器") {
            let usual = ["Google Chrome", "Microsoft Edge", "Firefox", "Brave", "Opera"];
            name = usual.into_iter().find(|b| self.apps.iter().any(|a| a.1 == *b)).unwrap_or("Microsoft Edge").into();
        }
        if fit("File Explorer", &name) == 100 {
            return self.show("shell:MyComputerFolder", "This PC", "explorer").or_else(|e| if e == "Stopped." { Err(e) } else { self.show("explorer.exe", "Home", "explorer") });
        }
        let Some(i) = best(&self.apps, &name, |a| &a.1) else {
            return Err(format!("No installed app is called {wanted}."));
        };
        let (app, name) = self.apps[i].clone();
        let before = self.others();
        if !apps::launch(&app, false) {
            return Err(format!("{name} could not be started."));
        }
        self.arrive(&before, &name, &app, 20_000)
    }
    fn find_window(&self, wanted: &str) -> Said<isize> {
        let all = self.others();
        let asked = alias(wanted);
        // By its title, by its program, or by the app it belongs to.
        let app = best(&self.apps, asked, |a| &a.1).map(|i| self.apps[i].clone());
        best(&all, asked, |w| &w.title)
            .or_else(|| all.iter().position(|w| fit(&file_stem(&w.exe), asked) > 0))
            .or_else(|| app.and_then(|(id, name)| all.iter().position(|w| w.aumid == id || fit(&w.title, &name) > 0)))
            .or_else(|| all.iter().position(|w| asked.chars().count() > 2 && w.title.to_lowercase().contains(&asked.to_lowercase())))
            .map(|i| all[i].hwnd)
            .ok_or_else(|| format!("No open window is called {wanted}."))
    }
    fn write(&self, text: &str) -> Said<String> {
        if text.is_empty() {
            return Err("There is nothing to type.".into());
        }
        if text.chars().count() > 4000 {
            return Err("That is too long to type.".into());
        }
        let f = self.grab()?;
        let exe = self.exe(self.target);
        if system_tool(&exe) {
            return Err("System tools are left to you.".into());
        }
        // One message stays one message.
        let chat = messenger(&exe, &wins::title(f));
        let text = if chat { text.trim_end() } else { text };
        for part in text.replace("\r\n", "\n").chars().collect::<Vec<_>>().chunks(12) {
            // Whoever switches to another window in the meantime does not get the rest typed there.
            if (self.stopped)() {
                return Err("Stopped.".into());
            }
            self.grab()?;
            let mut keys = vec![];
            for c in part {
                match c {
                    '\n' if chat => keys.extend([stroke(VK_SHIFT, false), stroke(VK_RETURN, false), stroke(VK_RETURN, true), stroke(VK_SHIFT, true)]),
                    '\n' => keys.extend([stroke(VK_RETURN, false), stroke(VK_RETURN, true)]),
                    '\t' => keys.extend([stroke(VK_TAB, false), stroke(VK_TAB, true)]),
                    c => keys.extend(c.encode_utf16(&mut [0; 2]).iter().flat_map(|u| [letter(*u, false), letter(*u, true)])),
                }
            }
            send(&keys)?;
            std::thread::sleep(Duration::from_millis(18));
        }
        self.rest(250)?;
        Ok(format!("Typed into {}", self.called()))
    }
    /// Only into a box that hides what is typed, wherever the cursor was.
    fn password(&self, text: &str) -> Said<String> {
        if text.is_empty() || text.chars().any(char::is_control) {
            return Err("There is no password to type.".into());
        }
        self.grab()?;
        if system_tool(&self.exe(self.target)) {
            return Err("System tools are left to you.".into());
        }
        let hidden = |e: &IUIAutomationElement| unsafe { e.CurrentIsPassword() }.is_ok_and(|p| p.as_bool());
        let all = self.controls();
        let Some(c) = all.iter().find(|c| c.enabled && hidden(&c.e)) else {
            return Err("There is no password box here.".into());
        };
        let _ = unsafe { c.e.SetFocus() };
        self.rest(200)?;
        if !unsafe { self.uia.GetFocusedElement() }.is_ok_and(|e| hidden(&e)) {
            return Err("The password box could not be reached.".into());
        }
        self.write(text)?;
        Ok("Typed the password into its box".into())
    }
    fn press(&self, v: &str) -> Said<String> {
        let (held, k) = chord(v)?;
        self.grab()?;
        if system_tool(&self.exe(self.target)) {
            return Err("System tools are left to you.".into());
        }
        // Enter and Space press whatever has the focus.
        if matches!(k, VK_RETURN | VK_SPACE) {
            if let Ok(e) = unsafe { self.uia.GetFocusedElement() } {
                let button = unsafe { e.CurrentControlType() }.is_ok_and(|t| t == UIA_ButtonControlTypeId || t == UIA_HyperlinkControlTypeId);
                if button && unsafe { e.CurrentName() }.is_ok_and(|n| ends_session(&n.to_string())) {
                    return Err("That button is left to you.".into());
                }
            }
        }
        let mut keys: Vec<INPUT> = held.iter().map(|m| stroke(*m, false)).collect();
        keys.extend([stroke(k, false), stroke(k, true)]);
        keys.extend(held.iter().rev().map(|m| stroke(*m, true)));
        send(&keys)?;
        self.rest(350)?;
        Ok(format!("Pressed {v} in {}", self.called()))
    }
    /// The window itself and the menus and dialogs that belong to it.
    fn roots(&self) -> Vec<isize> {
        unsafe extern "system" fn add(h: HWND, l: LPARAM) -> BOOL {
            unsafe {
                let (pid, own, out) = &mut *(l.0 as *mut (u32, isize, Vec<isize>));
                if IsWindowVisible(h).as_bool() && id(h) != *own && (wins::pid(h) == *pid || wins::root_owner(id(h)) == *own) {
                    let mut r = RECT::default();
                    if GetWindowRect(h, &mut r).is_ok() && r.right - r.left > 8 && r.bottom - r.top > 8 && GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid()) {
                        out.push(id(h));
                    }
                }
            }
            true.into()
        }
        let mut found = (wins::pid(hwnd(self.target)), self.target, vec![]);
        unsafe {
            let _ = EnumWindows(Some(add), LPARAM(&mut found as *mut _ as isize));
        }
        found.2.truncate(4);
        found.2.push(self.target);
        found.2
    }
    fn controls(&self) -> Vec<Control> {
        let mut out = vec![];
        for h in self.roots() {
            let _ = self.read(h, &mut out);
        }
        out
    }
    fn read(&self, h: isize, out: &mut Vec<Control>) -> Result<()> {
        unsafe {
            let cache = self.uia.CreateCacheRequest()?;
            for p in [
                UIA_NamePropertyId, UIA_ControlTypePropertyId, UIA_IsEnabledPropertyId, UIA_IsPasswordPropertyId, UIA_ValueValuePropertyId,
                UIA_ToggleToggleStatePropertyId, UIA_IsTogglePatternAvailablePropertyId, UIA_IsValuePatternAvailablePropertyId,
            ] {
                cache.AddProperty(p)?;
            }
            let seen = self.uia.CreatePropertyCondition(UIA_IsOffscreenPropertyId, &VARIANT::from(false))?;
            let view = self.uia.ControlViewCondition()?;
            let both = self.uia.CreateAndCondition(&seen, &view)?;
            let root = self.uia.ElementFromHandle(hwnd(h))?;
            let all = root.FindAllBuildCache(TreeScope_Descendants, &both, &cache)?;
            for i in 0..all.Length()?.min(2500) {
                let Ok(e) = all.GetElement(i) else { continue };
                let Some(kind) = e.CachedControlType().ok().and_then(kind) else { continue };
                let secret = e.CachedIsPassword().is_ok_and(|p| p.as_bool());
                let name = e.CachedName().map(|n| n.to_string()).unwrap_or_default();
                let flag = |p| e.GetCachedPropertyValue(p).ok().and_then(|v| bool::try_from(&v).ok()) == Some(true);
                let mut value = String::new();
                if !secret && matches!(kind, "text box" | "document" | "list box") {
                    if flag(UIA_IsValuePatternAvailablePropertyId) {
                        value = e.GetCachedPropertyValue(UIA_ValueValuePropertyId).map(|v| v.to_string()).unwrap_or_default();
                    }
                    if value.is_empty() && kind != "list box" {
                        let range = e.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId).and_then(|t| t.DocumentRange());
                        value = range.and_then(|r| r.GetText(700)).map(|t| t.to_string()).unwrap_or_default();
                    }
                }
                let on = flag(UIA_IsTogglePatternAvailablePropertyId)
                    .then(|| e.GetCachedPropertyValue(UIA_ToggleToggleStatePropertyId).ok().and_then(|v| i32::try_from(&v).ok()) == Some(1));
                if name.trim().is_empty() && value.trim().is_empty() && kind != "text box" {
                    continue;
                }
                out.push(Control { enabled: e.CachedIsEnabled().is_ok_and(|b| b.as_bool()), e, name, kind, value, on });
            }
            Ok(())
        }
    }
    /// What the window shows, as text for the model.
    pub fn look(&self) -> String {
        if self.target == 0 || !wins::exists(self.target) {
            return "No window is in front.".into();
        }
        let mut out = format!("Window: {} ({})\n", self.called(), file_stem(&self.exe(self.target)));
        let (mut lines, mut texts, mut seen) = (0, 0, HashSet::new());
        if terminal(&self.exe(self.target)) {
            // What a command has said is one long text, and the end of it matters.
            if let Some(t) = self.printed() {
                let t = t.lines().map(str::trim_end).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
                out += &format!("It says:\n{}\n", t.chars().skip(t.chars().count().saturating_sub(2400)).collect::<String>());
            }
        }
        for c in self.controls() {
            let text = c.kind == "text";
            // The buttons of the frame are known without being listed.
            if text && texts >= 40 || lines >= 95 || ["Minimize", "Maximize", "Restore", "Minimise", "Maximise", "Close", "System"].contains(&c.name.as_str()) {
                continue;
            }
            let mut line = format!("- {} \"{}\"", c.kind, short(&c.name, if text { 140 } else { 60 }));
            if !c.value.trim().is_empty() && c.value != c.name {
                line += &format!(" contains \"{}\"", short(&c.value, 400));
            }
            match c.on {
                Some(on) => line += if on { ", on" } else { ", off" },
                None if !c.enabled => line += ", disabled",
                None => {}
            }
            if seen.insert(line.clone()) {
                out += &line;
                out.push('\n');
                lines += 1;
                texts += text as usize;
            }
        }
        if lines == 0 {
            out += "It shows no readable controls.\n";
        }
        out
    }
    fn printed(&self) -> Option<String> {
        unsafe {
            let has = self.uia.CreatePropertyCondition(UIA_IsTextPatternAvailablePropertyId, &VARIANT::from(true)).ok()?;
            let e = self.uia.ElementFromHandle(hwnd(self.target)).ok()?.FindFirst(TreeScope_Subtree, &has).ok()?;
            let seen = e.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId).ok()?.GetVisibleRanges().ok()?;
            let part = |i| seen.GetElement(i).and_then(|r| r.GetText(8000)).map(|t| t.to_string()).ok();
            Some((0..seen.Length().ok()?).filter_map(part).collect::<Vec<_>>().join("\n"))
        }
    }
    fn click(&self, wanted: &str) -> Said<String> {
        // The model may repeat a whole line of the list.
        let label = wanted.split_once('"').and_then(|(_, r)| r.split_once('"')).map_or(wanted, |(l, _)| l).trim();
        if label.is_empty() {
            return Err("Nothing to click was named.".into());
        }
        self.grab()?;
        if system_tool(&self.exe(self.target)) {
            return Err("System tools are left to you.".into());
        }
        let mut all = self.controls();
        // Controls before plain text with the same words.
        all.sort_by_key(|c| (c.kind == "text", !c.enabled));
        let Some(i) = best(&all, label, |c| &c.name) else {
            let near: Vec<_> = all.iter().filter(|c| c.kind != "text" && !c.name.trim().is_empty()).take(25).map(|c| short(&c.name, 40)).collect();
            return Err(format!("There is no control called {label}. There are: {}.", near.join(", ")));
        };
        let c = &all[i];
        if ends_session(&c.name) {
            return Err(format!("{} is left to you.", short(&c.name, 60)));
        }
        if !c.enabled {
            return Err(format!("{} cannot be used right now.", short(&c.name, 60)));
        }
        unsafe {
            let done = match c.kind {
                "text box" | "document" => c.e.SetFocus().is_ok(),
                "text" => false,
                _ => {
                    c.e.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId).and_then(|p| p.Invoke()).is_ok()
                        || c.e.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId).and_then(|p| p.Toggle()).is_ok()
                        || c.e.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId).and_then(|p| p.Select()).is_ok()
                        || c.e.GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId).and_then(|p| p.Expand()).is_ok()
                }
            };
            if !done {
                let r = c.e.CurrentBoundingRectangle().map_err(|_| format!("{label} has gone."))?;
                let at = POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 };
                // Something else may lie on top of it, such as Start itself.
                let top = id(GetAncestor(WindowFromPoint(at), GA_ROOT));
                if r.right <= r.left || !(top == self.target || wins::root_owner(top) == wins::root_owner(self.target)) {
                    return Err(format!("{label} is covered by another window."));
                }
                let was = util::cursor();
                let _ = SetCursorPos(at.x, at.y);
                std::thread::sleep(Duration::from_millis(60));
                let r = send(&[mouse(MOUSEEVENTF_LEFTDOWN, 0), mouse(MOUSEEVENTF_LEFTUP, 0)]);
                std::thread::sleep(Duration::from_millis(60));
                let _ = SetCursorPos(was.0, was.1);
                r?;
            }
        }
        self.rest(450)?;
        Ok(format!("Clicked {}", short(&c.name, 60)))
    }
    fn scroll(&self, down: bool) -> Said<String> {
        self.grab()?;
        unsafe {
            let mut r = RECT::default();
            GetWindowRect(hwnd(self.target), &mut r).map_err(|_| "The window has gone.")?;
            let was = util::cursor();
            let _ = SetCursorPos((r.left + r.right) / 2, (r.top + r.bottom) / 2);
            for _ in 0..5 {
                send(&[mouse(MOUSEEVENTF_WHEEL, if down { -120 } else { 120 })])?;
                std::thread::sleep(Duration::from_millis(30));
            }
            let _ = SetCursorPos(was.0, was.1);
        }
        self.rest(250)?;
        Ok(format!("Scrolled {}", if down { "down" } else { "up" }))
    }
    fn arrange(&mut self, how: &str) -> Said<String> {
        let h = self.target;
        if h == 0 || !wins::exists(h) {
            return Err("No window is chosen. Open or focus an app first.".into());
        }
        let w = hwnd(h);
        let name = self.called();
        unsafe {
            match how {
                "minimize" => wins::minimize(h),
                "maximize" => _ = ShowWindowAsync(w, SW_MAXIMIZE),
                "restore" => _ = ShowWindowAsync(w, SW_RESTORE),
                _ => {
                    let _ = ShowWindow(w, SW_RESTORE);
                    self.rest(220)?;
                    let mut i = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                    let (mut outer, mut seen) = (RECT::default(), RECT::default());
                    if !GetMonitorInfoW(MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST), &mut i).as_bool() || GetWindowRect(w, &mut outer).is_err() {
                        return Err("The window could not be moved.".into());
                    }
                    if DwmGetWindowAttribute(w, DWMWA_EXTENDED_FRAME_BOUNDS, &mut seen as *mut _ as _, size_of::<RECT>() as u32).is_err() {
                        seen = outer;
                    }
                    // Windows have invisible edges, which go beyond the half of the screen.
                    let a = i.rcWork;
                    let middle = (a.left + a.right) / 2;
                    let (l, r) = if how == "snap_left" { (a.left, middle) } else { (middle, a.right) };
                    let (l, r) = (l - (seen.left - outer.left), r + (outer.right - seen.right));
                    let (t, b) = (a.top - (seen.top - outer.top), a.bottom + (outer.bottom - seen.bottom));
                    SetWindowPos(w, None, l, t, r - l, b - t, SWP_NOZORDER | SWP_NOACTIVATE).map_err(|_| "Windows did not allow the window to be moved.")?;
                }
            }
        }
        self.rest(300)?;
        let ok = unsafe {
            match how {
                "minimize" => IsIconic(w).as_bool(),
                "maximize" => IsZoomed(w).as_bool(),
                _ => !IsIconic(w).as_bool(),
            }
        };
        if !ok {
            return Err(format!("{name} did not follow."));
        }
        Ok(match how {
            "minimize" => format!("Minimised {name}"),
            "maximize" => format!("Maximised {name}"),
            "restore" => format!("Restored {name}"),
            "snap_left" => format!("{name} is on the left half"),
            _ => format!("{name} is on the right half"),
        })
    }
}
fn mouse(flags: MOUSE_EVENT_FLAGS, data: i32) -> INPUT {
    INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dwFlags: flags, mouseData: data as u32, dwExtraInfo: OURS, ..Default::default() } } }
}

/// Where the volume goes: a percentage, or a step from where it is.
fn level(v: &str, now: f32) -> Option<f32> {
    let v = v.trim().to_lowercase();
    let n = v.split(|c: char| !c.is_ascii_digit() && c != '.').find_map(|p| p.parse::<f32>().ok());
    let by = n.unwrap_or(10.0) / 100.0;
    let to = if v.starts_with('+') || v.contains("up") || v.contains("increase") || v.contains("louder") {
        now + by
    } else if v.starts_with('-') || v.contains("down") || v.contains("decrease") || v.contains("quieter") {
        now - by
    } else if v.contains("max") || v == "full" {
        1.0
    } else {
        n? / 100.0
    };
    Some(to.clamp(0.0, 1.0))
}
fn volume(v: &str) -> Said<String> {
    let no = |_: Error| "The volume could not be changed.".to_string();
    unsafe {
        let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(no)?;
        let d = e.GetDefaultAudioEndpoint(eRender, eMultimedia).map_err(no)?;
        let a: IAudioEndpointVolume = d.Activate(CLSCTX_ALL, None).map_err(no)?;
        let l = v.to_lowercase();
        if l.contains("mute") {
            let on = !l.contains("unmute");
            a.SetMute(on, std::ptr::null()).map_err(no)?;
            return Ok(if on { "Muted".into() } else { "Sound is on".into() });
        }
        let to = level(v, a.GetMasterVolumeLevelScalar().map_err(no)?).ok_or_else(|| format!("{v} is not a volume."))?;
        a.SetMasterVolumeLevelScalar(to, std::ptr::null()).map_err(no)?;
        a.SetMute(to <= 0.001, std::ptr::null()).map_err(no)?;
        Ok(format!("Volume {}%", (a.GetMasterVolumeLevelScalar().map_err(no)? * 100.0).round()))
    }
}
fn media(v: &str) -> Said<String> {
    let gone = |_: Error| "Nothing is playing that could be controlled.".to_string();
    let s = Players::RequestAsync().and_then(|a| a.join()).and_then(|m| m.GetCurrentSession()).map_err(gone)?;
    let v = v.to_lowercase();
    let (r, said) = if v.contains("next") || v.contains("skip") {
        (s.TrySkipNextAsync(), "Next track")
    } else if v.contains("prev") || v.contains("back") {
        (s.TrySkipPreviousAsync(), "Previous track")
    } else if v.contains("pause") || v.contains("stop") {
        (s.TryPauseAsync(), "Paused")
    } else {
        (s.TryPlayAsync(), "Playing")
    };
    if r.and_then(|a| a.join()).map_err(gone)? { Ok(said.into()) } else { Err("The player did not follow.".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_windows_itself_is_left_to_the_user() {
        for l in ["Shut down", "Restart now", "Sign out", "Reset this PC"] {
            assert!(ends_session(l), "{l}");
        }
        for l in ["Send", "Delete file", "Buy now", "Uninstall", "Yes", "Don’t save", "Reset", "Restart video", "Sign in"] {
            assert!(!ends_session(l), "{l}");
        }
        for k in ["Win+R", "Alt+F4", "Hyper+X", ""] {
            assert!(chord(k).is_err(), "{k}");
        }
        assert_eq!(chord("Delete").unwrap(), (vec![], VK_DELETE));
        assert_eq!(chord("Ctrl+Shift+s").unwrap(), (vec![VK_CONTROL, VK_SHIFT], VIRTUAL_KEY(b'S' as u16)));
        assert_eq!(chord("enter").unwrap(), (vec![], VK_RETURN));
        assert_eq!(chord("F5").unwrap().1, VK_F5);
    }
    #[test]
    fn terminals_tools_and_messengers_are_known() {
        assert!(terminal(r"C:\Windows\System32\cmd.exe") && terminal(r"C:\x\WindowsTerminal.exe") && !terminal("notepad.exe"));
        assert!(system_tool(r"C:\Windows\regedit.exe") && system_tool("Taskmgr.exe") && !system_tool("pwsh.exe"));
        assert!(messenger(r"C:\x\Discord.exe", "general") && messenger("chrome.exe", "Inbox (3) - Gmail - Google Chrome"));
        assert!(messenger("WhatsApp.Root.exe", "x"));
        assert!(!messenger("notepad.exe", "Untitled - Notepad"));
        assert!(runnable("C:\\a\\setup.EXE") && runnable("x.ps1") && runnable("noextension") && !runnable("cv.docx"));
    }
    #[test]
    fn only_plain_web_addresses_open() {
        assert_eq!(address("example.org/docs").as_deref(), Some("https://example.org/docs"));
        assert_eq!(address("https://example.org/docs").as_deref(), Some("https://example.org/docs"));
        assert_eq!(address("http://localhost:3000").as_deref(), Some("http://localhost:3000"));
        for bad in ["file:///C:/x", "javascript:alert(1)", "ms-settings:about", "https://a@evil.com", "C:\\x.exe", "calc.exe & x.com", "notes", ""] {
            assert_eq!(address(bad), None, "{bad}");
        }
    }
    #[test]
    fn the_obvious_name_wins() {
        let apps = ["Notepad++", "Notepad", "Google Chrome", "Google Drive", "Visual Studio Code", "Calculator", "Paint", "Blender 5.2"];
        let pick = |w: &str| best(&apps, w, |a| a).map(|i| apps[i]);
        assert_eq!(pick("notepad"), Some("Notepad"));
        assert_eq!(pick(alias("chrome")), Some("Google Chrome"));
        assert_eq!(pick(alias("计算器")), Some("Calculator"));
        assert_eq!(pick("blender"), Some("Blender 5.2"));
        assert_eq!(pick("the unknown thing"), None);
        assert_eq!(fit("Seven", "seven"), 100);
        assert_eq!(fit("Untitled - Notepad", "Calculator"), 0);
    }
    #[test]
    fn folders_and_settings_have_everyday_names() {
        assert_eq!(place(&FOLDERS, "Downloads folder"), Some("shell:Downloads"));
        assert_eq!(place(&FOLDERS, "文档"), Some("shell:Personal"));
        assert_eq!(place(&FOLDERS, "invoices"), None);
        assert_eq!(place(&SETTINGS, "Bluetooth"), Some("ms-settings:bluetooth"));
        assert_eq!(place(&SETTINGS, "the Bluetooth settings"), Some("ms-settings:bluetooth"));
        assert_eq!(place(&SETTINGS, "Wi-Fi"), Some("ms-settings:network-wifi"));
        assert_eq!(place(&SETTINGS, "night light"), Some("ms-settings:nightlight"));
        assert_eq!(place(&SETTINGS, "default apps"), Some("ms-settings:defaultapps"));
    }
    #[test]
    fn a_window_that_is_not_there_does_not_move_another() {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let mut h = Hands::new(vec![], 0, Box::new(|q| q.into()), Arc::new(|| false)).unwrap();
        for tool in ["minimize", "maximize", "restore", "snap_left", "snap_right"] {
            let e = h.act(&Step { tool: tool.into(), value: "zqx no such window 71".into() }).unwrap_err();
            assert!(e.starts_with("No open window is called"), "{e}");
        }
    }
    #[test]
    fn only_the_window_that_was_asked_for_is_taken() {
        let win = |hwnd, title: &str, exe: &str, aumid: &str| wins::Win { hwnd, title: title.into(), aumid: aumid.into(), exe: format!("C:\\x\\{exe}.exe"), pid: 1, minimized: false, monitor: 0 };
        let before = [win(1, "Inbox", "chrome", "Chrome"), win(2, "Home", "explorer", "")];
        let with = |more: &[wins::Win]| before.iter().cloned().chain(more.iter().cloned()).collect::<Vec<_>>();
        let find = |more: &[wins::Win], front, waited| arrived(&before, &with(more), "Paint", "ms.paint", front, waited);
        assert_eq!(find(&[win(3, "Untitled - Paint", "mspaint", "")], 1, 150), Some(3), "by its name");
        assert_eq!(find(&[win(3, "无标题", "x", "MS.Paint")], 1, 150), Some(3), "by its app");
        let popup = win(4, "Incoming call", "chrome", "Chrome");
        assert_eq!(find(std::slice::from_ref(&popup), 4, 8000), None, "another window of a program that was open");
        let other = win(5, "Welcome", "splash", "");
        assert_eq!(find(std::slice::from_ref(&other), 5, 2000), None, "not yet");
        assert_eq!(find(std::slice::from_ref(&other), 1, 8000), None, "not in front");
        assert_eq!(find(std::slice::from_ref(&other), 5, 2600), Some(5));
        assert_eq!(find(&[other, popup], 5, 8000), None, "which of the two?");
        assert_eq!(arrived(&before, &with(&[win(6, "下载", "explorer", "")]), "Downloads", "explorer", 1, 150), Some(6), "a folder with a translated name");
        assert_eq!(arrived(&before, &before, "Inbox", "", 1, 1000), Some(1), "it was open already");
        assert_eq!(arrived(&before, &before, "Inbox", "", 2, 1000), None);
    }
    #[test]
    fn a_page_is_never_looked_for_in_what_was_in_front() {
        let win = |hwnd, exe: &str| wins::Win { hwnd, title: String::new(), aumid: String::new(), exe: format!("C:\\x\\{exe}.exe"), pid: 1, minimized: false, monitor: 0 };
        let before = [win(1, "winword"), win(2, "Chrome")];
        let now = [win(1, "winword"), win(2, "Chrome"), win(3, "spotify")];
        let at = |was, front, waited| browsed(&before, &now, "chrome", was, front, waited);
        assert!(!at(1, 1, 8000), "the document that was in front");
        assert!(!at(7, 1, 8000), "the same behind Start, which has closed");
        assert!(at(1, 2, 200), "the browser came");
        assert!(!at(2, 2, 800) && at(2, 2, 1300), "another tab");
        assert!(!at(1, 3, 800) && at(1, 3, 2600), "an app for this site");
        assert!(!at(1, 9, 8000), "a window of Windows itself");
        assert!(!browsed(&before, &now, "", 1, 2, 8000) && browsed(&before, &now, "", 1, 3, 2600), "a browser nobody knows");
        assert!(!browser().contains(['\\', '.']));
    }
    #[test]
    fn volume_goes_where_it_was_asked_to() {
        let at = |v| level(v, 0.5).map(|x| (x * 100.0).round() as i32);
        assert_eq!((at("35"), at("35%"), at("up"), at("down 20"), at("+5"), at("max"), at("200"), at("loud")), (Some(35), Some(35), Some(60), Some(30), Some(55), Some(100), Some(100), None));
    }
}
