use std::{
    cell::RefCell,
    mem::size_of,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicIsize, Ordering},
    thread,
    time::{Duration, Instant},
};
use windows::{
    core::{w, Interface, Result, BOOL, GUID, HSTRING, PCWSTR},
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{Com::*, LibraryLoader::GetModuleHandleW, Variant::VARIANT},
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
};

const CLASS: PCWSTR = w!("LivePixel.Overlay.1");
pub const TRAY: u32 = WM_APP + 7;
pub const RELOAD: u32 = livepixel::SETTINGS_CHANGED;
/// The taskbar changed the shared timer.
pub const TIMER: u32 = WM_APP + 9;
pub const REVEAL: u32 = WM_APP + 8;
/// Open the file shelf or the mixer where the pointer is. Its first value is the page.
pub const PAGE: u32 = WM_APP + 10;
/// The desktop can be seen, or cannot any more.
pub const SEEN: u32 = WM_APP + 14;
/// One of our threads has something new, see `news`.
pub const NEWS: u32 = WM_APP + 15;
/// The window the loop hears it at, and whether it has been told and did not look yet.
static LOOP: AtomicIsize = AtomicIsize::new(0);
static TOLD: AtomicBool = AtomicBool::new(false);
/// Any thread may say that there is something new for the island. The loop looks at once then, not at its next beat.
pub fn news() {
    let h = LOOP.load(Ordering::Acquire);
    if h != 0 && !TOLD.swap(true, Ordering::AcqRel) {
        let sent = unsafe { PostMessageW(Some(HWND(h as _)), NEWS, WPARAM(0), LPARAM(0)) };
        if sent.is_err() {
            TOLD.store(false, Ordering::Release)
        }
    }
}
/// Where the loop hears it.
pub fn hear(owner: HWND) {
    LOOP.store(owner.0 as isize, Ordering::Release)
}
thread_local! {static PENDING:RefCell<Vec<(HWND,u32,WPARAM,LPARAM)>>=const{RefCell::new(Vec::new())};}
pub fn pending() -> Vec<(HWND, u32, WPARAM, LPARAM)> {
    PENDING.with(|v| v.take())
}
unsafe extern "system" fn callback(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_DROPFILES | WM_CLOSE | WM_DISPLAYCHANGE | WM_DPICHANGED | WM_LBUTTONDOWN
        | WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_SETTINGCHANGE | TIMER | WM_MOUSEWHEEL | WM_CAPTURECHANGED | TRAY | REVEAL | PAGE
        | RELOAD | SEEN => {
            PENDING.with(|v| v.borrow_mut().push((hwnd, msg, wp, lp)));
            LRESULT(0)
        }
        WM_POWERBROADCAST | WM_WTSSESSION_CHANGE => {
            if let Some(seen) = livepixel_platform::sight::told(msg, wp, lp) {
                // Such a message may arrive without the loop waking up. This one wakes it.
                let _ = PostMessageW(Some(hwnd), SEEN, WPARAM(seen as usize), LPARAM(0));
            }
            LRESULT(1)
        }
        // Here and not in the loop, because a menu has a loop of its own. What comes from now on is told anew.
        NEWS => {
            TOLD.store(false, Ordering::Release);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
pub unsafe fn register() -> bool {
    let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    if std::env::var_os("LIVEPIXEL_TEST").is_none() {
        if let Ok(hwnd) = FindWindowW(CLASS, None) {
            let _ = PostMessageW(Some(hwnd), REVEAL, WPARAM(0), LPARAM(0));
            return false;
        }
    }
    let class = WNDCLASSW {
        hInstance: GetModuleHandleW(None).unwrap().into(),
        lpszClassName: CLASS,
        lpfnWndProc: Some(callback),
        hCursor: LoadCursorW(None, IDC_HAND).unwrap_or_default(),
        ..Default::default()
    };
    RegisterClassW(&class) != 0
}
pub unsafe fn window(x: i32, y: i32) -> Result<HWND> {
    CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
        CLASS,
        w!("LivePixel"),
        WS_POPUP,
        x,
        y,
        1,
        1,
        None,
        None,
        Some(GetModuleHandleW(None)?.into()),
        None,
    )
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub center: i32,
    pub top: i32,
    pub scale: f32,
}
pub fn screens() -> Vec<Screen> {
    unsafe extern "system" fn each(mon: HMONITOR, _: HDC, rect: *mut RECT, ctx: LPARAM) -> BOOL {
        let screens = &mut *(ctx.0 as *mut Vec<Screen>);
        let r = *rect;
        let (mut dx, mut dy) = (96, 96);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let scale = dx as f32 / 96.;
        screens.push(Screen {
            center: (r.left + r.right) / 2,
            top: r.top,
            scale,
        });
        BOOL(1)
    }
    let mut items: Vec<Screen> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(each),
            LPARAM(&mut items as *mut _ as isize),
        );
    }
    let prefs = livepixel::Prefs::load();
    for screen in &mut items {
        screen.top += (prefs.top as f32 * screen.scale).round() as i32;
        screen.scale *= prefs.scale as f32 / 100.;
    }
    items
}
pub fn top(hwnd: HWND) {
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}
pub fn cursor() -> POINT {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    p
}
pub fn open(path: &str) {
    let _ = try_open(path);
}
pub fn try_open(path: &str) -> bool {
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(path),
            None,
            None,
            SW_SHOWNORMAL,
        )
        .0 as usize
            > 32
    }
}
/// Open a folder with its newest files first. Explorer keeps that order for the folder.
pub fn open_newest(folder: &Path) {
    let folder = folder.to_path_buf();
    thread::spawn(move || unsafe {
        if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
            return open(&folder.to_string_lossy());
        }
        let before = newest_first(&folder).unwrap_or(0);
        open(&folder.to_string_lossy());
        let until = Instant::now() + Duration::from_secs(6);
        while Instant::now() < until && newest_first(&folder).unwrap_or(0) <= before {
            thread::sleep(Duration::from_millis(120));
        }
        CoUninitialize();
    });
}
/// Sort every open window of this folder by date, newest first. Says how many there are.
unsafe fn newest_first(folder: &Path) -> Result<usize> {
    const MODIFIED: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xb725f130_47ef_101a_a5f1_02608c9eebac), pid: 14 };
    let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
    let mut count = 0;
    for i in 0..windows.Count()? {
        let sorted = || -> Result<bool> {
            let browser: IShellBrowser = windows.Item(&VARIANT::from(i))?.cast::<IServiceProvider>()?.QueryService(&SID_STopLevelBrowser)?;
            let view: IFolderView2 = browser.QueryActiveShellView()?.cast()?;
            let place = view.GetFolder::<IPersistFolder2>()?.GetCurFolder()?;
            let mut name = [0u16; 1024];
            let known = SHGetPathFromIDListEx(place, &mut name, GPFIDL_DEFAULT).as_bool();
            CoTaskMemFree(Some(place as _));
            let len = name.iter().position(|c| *c == 0).unwrap_or(0);
            if !known || PathBuf::from(String::from_utf16_lossy(&name[..len])) != folder {
                return Ok(false);
            }
            view.SetSortColumns(&[SORTCOLUMN { propkey: MODIFIED, direction: SORT_DESCENDING }])?;
            Ok(true)
        };
        count += sorted().unwrap_or(false) as usize
    }
    Ok(count)
}
/// The screen a window is on.
pub fn screen_of(hwnd: HWND) -> HMONITOR {
    unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) }
}
pub fn screen_at(p: POINT) -> HMONITOR {
    unsafe { MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST) }
}
/// Let the mouse through to whatever is below, or not.
pub fn untouchable(hwnd: HWND, on: bool) {
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let bit = WS_EX_TRANSPARENT.0 as isize;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, if on { style | bit } else { style & !bit });
    }
}
/// Our own settings.
pub fn settings() -> bool {
    std::process::Command::new(livepixel::local("LivePixelSettings.exe"))
        .spawn()
        .is_ok()
}
pub fn notification_centre() {
    shortcut(VK_N)
}
pub fn shortcut(vk: VIRTUAL_KEY) {
    let input =
        [(VK_LWIN, false), (vk, false), (vk, true), (VK_LWIN, true)].map(|(key, up)| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: key,
                    dwFlags: if up {
                        KEYEVENTF_KEYUP
                    } else {
                        KEYBD_EVENT_FLAGS(0)
                    },
                    ..Default::default()
                },
            },
        });
    unsafe {
        SendInput(&input, size_of::<INPUT>() as i32);
    }
}
pub struct Tray(NOTIFYICONDATAW);
impl Tray {
    pub unsafe fn new(hwnd: HWND) -> Self {
        let mut pixels = [0u32; 32 * 32];
        for y in 0..32 {
            for x in 0..32 {
                let d = (x as f32 - 15.5)
                    .abs()
                    .mul_add(1., -7.)
                    .max(0.)
                    .hypot(y as f32 - 15.5);
                let inner = (x as f32 - 10.).hypot(y as f32 - 15.5);
                pixels[y * 32 + x] = if d > 8.5 {
                    0
                } else if d > 6.8 {
                    0xffeff6ff
                } else if inner < 3.4 {
                    0xffeffbff
                } else {
                    0xff536980
                };
            }
        }
        let icon = CreateIcon(
            None,
            32,
            32,
            1,
            32,
            [0u8; 128].as_ptr(),
            pixels.as_ptr().cast(),
        )
        .unwrap_or_default();
        let mut item = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as _,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: TRAY,
            hIcon: icon,
            ..Default::default()
        };
        for (a, b) in item
            .szTip
            .iter_mut()
            .zip("LivePixel  •  Right-click for options".encode_utf16())
        {
            *a = b
        }
        let tray = Self(item);
        tray.add();
        tray
    }
    pub fn add(&self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &self.0);
        }
    }
    pub fn menu(&self, items: &[(usize, &str, bool)]) -> i32 {
        unsafe {
            if let Some(result) = crate::popup::show(items) {
                return result;
            }
            let Ok(menu) = CreatePopupMenu() else {
                return 0;
            };
            for &(id, s, check) in items {
                let flags = if s.is_empty() {
                    MF_SEPARATOR
                } else if check {
                    MF_STRING | MF_CHECKED
                } else {
                    MF_STRING
                };
                let _ = AppendMenuW(menu, flags, id, &HSTRING::from(s));
            }
            let p = cursor();
            let hwnd = self.0.hWnd;
            let _ = SetForegroundWindow(hwnd);
            let result = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                p.x,
                p.y,
                None,
                hwnd,
                None,
            )
            .0;
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            result
        }
    }
}
impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.0);
            let _ = DestroyIcon(self.0.hIcon);
        }
    }
}

#[test]
#[ignore = "opens an Explorer window on the folder in LIVEPIXEL_FOLDER"]
fn opens_newest_first() {
    open_newest(Path::new(&std::env::var("LIVEPIXEL_FOLDER").unwrap()));
    thread::sleep(Duration::from_secs(5));
}
#[test]
fn news_is_told_once_until_it_is_heard() {
    unsafe {
        let h = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, WS_POPUP, 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None).unwrap();
        let heard = || {
            let (mut m, mut n) = (MSG::default(), 0);
            while PeekMessageW(&mut m, Some(h), NEWS, NEWS, PM_REMOVE).as_bool() {
                callback(m.hwnd, m.message, m.wParam, m.lParam);
                n += 1
            }
            n
        };
        hear(h);
        for _ in 0..3 {
            thread::spawn(news).join().unwrap()
        }
        assert_eq!(heard(), 1);
        assert_eq!(heard(), 0);
        news();
        assert_eq!(heard(), 1, "and then again");
        hear(HWND::default());
        news();
        assert_eq!(heard(), 0, "nobody listens");
        let _ = DestroyWindow(h);
    }
}
