//! Native text entry keeps IMEs, selection, undo and keyboard editing available.
use crate::{draw::*, shell};
use std::cell::RefCell;
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{EM_LIMITTEXT, EM_SETSEL},
            HiDpi::*,
            Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    },
};

const CLASS: PCWSTR = w!("LivePixel.Fill.Editor");
const WIDTH: f32 = 440.;
const HEIGHT: f32 = 262.;
thread_local! { static HEADER:RefCell<(String,bool)>=const{RefCell::new((String::new(),false))}; }

pub fn monitor(p: POINT) -> (RECT, f32) {
    unsafe {
        let mon = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as _,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(mon, &mut info);
        let (mut x, mut y) = (96, 96);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut x, &mut y);
        (info.rcWork, (x as f32 / 96.).max(0.75))
    }
}

fn paint(c: &Canvas, slot: &str, initial: bool) {
    c.slab(WIDTH, HEIGHT);
    c.lens(20., 19., 41., 41., 20.5);
    c.icon("\u{e70f}", 40.5, 39., 19., ACCENT);
    c.text("Fill text field", 70., 29., 340., 19., BOLD, INK, false);
    c.text(slot, 71., 51., 335., 12., REG, DIM, false);
    c.lens(20., 73., 400., 97., 15.);
    c.rect(23., 76., 394., 91., 12., 0xfffcfdff);
    c.text(
        "Saved for this Windows account. Shift+Enter adds a line.",
        21.,
        187.,
        400.,
        12.,
        REG,
        DIM,
        false,
    );
    c.lens(175., 208., 93., 35., 17.5);
    c.text("Cancel", 175., 225., 93., 13., BOLD, INK, true);
    c.lens(278., 208., 142., 35., 17.5);
    c.rect(279., 209., 140., 33., 16.5, 0xec174f79);
    c.text(
        if initial {
            "Save and fill"
        } else {
            "Save changes"
        },
        278.,
        225.,
        142.,
        13.,
        BOLD,
        0xffffffff,
        true,
    );
    if !initial {
        c.text(
            "Clear saved text",
            18.,
            225.,
            132.,
            12.,
            BOLD,
            0xff8a263b,
            false,
        );
    }
}
unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_CLOSE => {
            let _ = PostMessageW(Some(h), WM_APP + 28, WPARAM(0), LPARAM(0));
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            let painter = Painter::new();
            let scale = GetDpiForWindow(h) as f32 / 96.;
            let mut bounds = RECT::default();
            let _ = GetClientRect(h, &mut bounds);
            FillRect(dc, &bounds, GetSysColorBrush(COLOR_WINDOW));
            if let Some(c) = painter.surface(WIDTH, HEIGHT, scale) {
                HEADER.with(|v| {
                    let data = v.borrow();
                    crate::glass::in_light(|| paint(&c, &data.0, data.1))
                });
                c.blit(dc);
            }
            let _ = EndPaint(h, &ps);
            LRESULT(0)
        }
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

pub enum Answer {
    Cancel,
    Clear,
    Save(String),
}
struct Form {
    win: HWND,
    font: HFONT,
}
impl Drop for Form {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.win);
            let _ = DeleteObject(self.font.into());
        }
    }
}
pub fn ask(slot: &str, old: &str, initial: bool) -> Answer {
    unsafe { open(slot, old, initial).unwrap_or(Answer::Cancel) }
}
unsafe fn open(slot: &str, old: &str, initial: bool) -> windows::core::Result<Answer> {
    HEADER.with(|v| *v.borrow_mut() = (slot.into(), initial));
    let (r, s) = monitor(shell::cursor());
    let px = |n: f32| (s * n).round() as i32;
    let inst = GetModuleHandleW(None)?.into();
    RegisterClassW(&WNDCLASSW {
        hInstance: inst,
        lpszClassName: CLASS,
        lpfnWndProc: Some(proc),
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        ..Default::default()
    });
    let h = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
        CLASS,
        w!("Fill text field"),
        WS_POPUP | WS_CLIPCHILDREN,
        (r.left + r.right - px(WIDTH)) / 2,
        (r.top + r.bottom - px(HEIGHT)) / 2,
        px(WIDTH),
        px(HEIGHT),
        None,
        None,
        Some(inst),
        None,
    )?;
    let font = CreateFontW(
        -px(16.),
        0,
        0,
        0,
        400,
        0,
        0,
        0,
        DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS,
        CLIP_DEFAULT_PRECIS,
        CLEARTYPE_QUALITY,
        0,
        w!("Segoe UI"),
    );
    let _guard = Form { win: h, font };
    let clip = CreateRoundRectRgn(0, 0, px(WIDTH) + 1, px(HEIGHT) + 1, px(64.), px(64.));
    if SetWindowRgn(h, Some(clip), true) == 0 {
        let _ = DeleteObject(clip.into());
    }
    let _ = SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE);
    SetLayeredWindowAttributes(h, COLORREF(0), 243, LWA_ALPHA)?;
    let edit = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("EDIT"),
        &HSTRING::from(old),
        WS_CHILD
            | WS_VISIBLE
            | WS_TABSTOP
            | WS_VSCROLL
            | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32),
        px(33.),
        px(85.),
        px(374.),
        px(72.),
        Some(h),
        None,
        Some(inst),
        None,
    )?;
    SendMessageW(
        edit,
        WM_SETFONT,
        Some(WPARAM(font.0 as usize)),
        Some(LPARAM(1)),
    );
    SendMessageW(edit, EM_LIMITTEXT, Some(WPARAM(8192)), None);
    SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
    let _ = ShowWindow(h, SW_SHOW);
    let _ = SetForegroundWindow(h);
    let _ = SetFocus(Some(edit));
    let mut msg = MSG::default();
    loop {
        let status = GetMessageW(&mut msg, None, 0, 0).0;
        if status <= 0 {
            if status == 0 {
                PostQuitMessage(msg.wParam.0 as i32)
            }
            break;
        }
        if msg.message == WM_CLOSE || (msg.hwnd == h && msg.message == WM_APP + 28) {
            if msg.hwnd != h && msg.hwnd != edit {
                let _ = PostMessageW(Some(msg.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            break;
        }
        let mut save = false;
        if msg.hwnd == h || msg.hwnd == edit {
            if msg.message == WM_KEYDOWN {
                if msg.wParam.0 == VK_ESCAPE.0 as usize {
                    break;
                }
                save = msg.wParam.0 == VK_RETURN.0 as usize
                    && GetAsyncKeyState(VK_SHIFT.0 as i32) >= 0;
            }
            if msg.hwnd == h && msg.message == WM_LBUTTONUP {
                let x = msg.lParam.0 as i16 as f32 / s;
                let y = (msg.lParam.0 >> 16) as i16 as f32 / s;
                if (206.0..246.).contains(&y) {
                    if !initial && (18.0..150.).contains(&x) {
                        return Ok(Answer::Clear);
                    }
                    if (175.0..268.).contains(&x) {
                        break;
                    }
                    save = (278.0..420.).contains(&x);
                }
            }
        }
        if save {
            let mut text = vec![0u16; GetWindowTextLengthW(edit) as usize + 1];
            let n = GetWindowTextW(edit, &mut text);
            if n > 0 {
                return Ok(Answer::Save(String::from_utf16_lossy(&text[..n as usize])));
            }
            let _ = SetFocus(Some(edit));
            continue;
        }
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    Ok(Answer::Cancel)
}
#[cfg(test)]
pub fn fixture(p: &Painter) {
    let c = p.surface(WIDTH, HEIGHT, 1.5).unwrap();
    paint(&c, "Radial menu  ·  Slot 3", true);
    c.save("editor.bmp")
}
