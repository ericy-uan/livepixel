use std::{cell::RefCell, mem::size_of};
use windows::{
    core::{w, Result, BOOL, HSTRING, PCWSTR},
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
};

const CLASS: PCWSTR = w!("LivePixel.Overlay.1");
pub const TRAY: u32 = WM_APP + 7;
pub const RELOAD: u32 = livepixel::SETTINGS_CHANGED;
/// The taskbar changed the shared timer.
pub const TIMER: u32 = WM_APP + 9;
pub const REVEAL: u32 = WM_APP + 8;
thread_local! {static PENDING:RefCell<Vec<(HWND,u32,WPARAM,LPARAM)>>=const{RefCell::new(Vec::new())};}
pub fn pending() -> Vec<(HWND, u32, WPARAM, LPARAM)> {
    PENDING.with(|v| v.take())
}
unsafe extern "system" fn callback(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_DROPFILES | WM_CLOSE | WM_DISPLAYCHANGE | WM_DPICHANGED | WM_LBUTTONDOWN
        | WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_SETTINGCHANGE | TIMER | WM_MOUSEWHEEL | WM_CAPTURECHANGED | TRAY | REVEAL
        | RELOAD => {
            PENDING.with(|v| v.borrow_mut().push((hwnd, msg, wp, lp)));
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
