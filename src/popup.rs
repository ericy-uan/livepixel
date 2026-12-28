//! Small modal menus use the same shaped glass as the island.
use crate::{draw::*, glass::Shape, shell};
use windows::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
};
const WIDTH: f32 = 279.;
const CLASS: windows::core::PCWSTR = w!("LivePixel.Silver.Menu");
type Entry<'a> = (usize, &'a str, bool);
fn row_height(item: &Entry<'_>) -> f32 {
    if item.1.is_empty() {
        9.
    } else {
        31.
    }
}
fn row_at(items: &[Entry<'_>], y: f32) -> Option<usize> {
    let mut top = 10.;
    for (i, item) in items.iter().enumerate() {
        top += row_height(item);
        if y < top {
            return (y >= 10. && !item.1.is_empty()).then_some(i);
        }
    }
    None
}
fn paint(c: &Canvas, items: &[Entry<'_>], selected: Option<usize>, height: f32) {
    c.pill(WIDTH, height);
    let mut top = 10.;
    for (i, item) in items.iter().enumerate() {
        let h = row_height(item);
        let cy = top + h / 2.;
        if item.1.is_empty() {
            c.line(18., cy, WIDTH - 18., cy, FAINT, 1.);
        } else {
            if selected == Some(i) {
                c.lens(9., top, WIDTH - 18., h, 15.);
            }
            if item.2 {
                c.icon("\u{e73e}", 26., cy, 14., ACCENT);
            }
            c.text(
                item.1,
                39.,
                cy,
                WIDTH - 52.,
                13.,
                if item.2 { BOLD } else { REG },
                INK,
                false,
            );
        }
        top += h;
    }
}
unsafe extern "system" fn window_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    DefWindowProcW(h, m, w, l)
}
pub unsafe fn show(items: &[Entry<'_>]) -> Option<i32> {
    let p = shell::cursor();
    let monitor = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as _,
        ..Default::default()
    };
    if !GetMonitorInfoW(monitor, &mut info).as_bool() {
        return None;
    }
    let r = info.rcWork;
    let (mut dx, mut dy) = (96, 96);
    let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
    let scale = dx as f32 / 96.;
    let height = 20. + items.iter().map(row_height).sum::<f32>();
    // Rounded as the surface is, which gives the window its size.
    let (w, h) = (
        (WIDTH * scale).round() as i32,
        (height * scale).round() as i32,
    );
    if w + 12 > r.right - r.left || h + 12 > r.bottom - r.top {
        return None;
    }
    let corner = POINT {
        x: (p.x - 8).clamp(r.left + 6, r.right - w - 6),
        y: (p.y - 5).clamp(r.top + 6, r.bottom - h - 6),
    };
    let instance = GetModuleHandleW(None).ok()?.into();
    RegisterClassW(&WNDCLASSW {
        lpszClassName: CLASS,
        hInstance: instance,
        lpfnWndProc: Some(window_proc),
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        ..Default::default()
    });
    let win = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        CLASS,
        w!("LivePixel options"),
        WS_POPUP,
        corner.x,
        corner.y,
        w,
        h,
        None,
        None,
        Some(instance),
        None,
    )
    .ok()?;
    let painter = Painter::new();
    let back = std::cell::RefCell::new(crate::backing::Backing::default());
    let draw = |selected| {
        let Some(c) = painter.surface(WIDTH, height, scale) else {
            return false;
        };
        paint(&c, items, selected, height);
        let shown = c.present(win, corner);
        if shown {
            back.borrow_mut().place(
                win,
                corner,
                (WIDTH, height),
                (height / 2.).min(crate::glass::RADIUS),
                scale,
            )
        }
        shown
    };
    if !draw(None) {
        let _ = DestroyWindow(win);
        return None;
    }
    Shape::default().sync(win, WIDTH, height, scale);
    let _ = ShowWindow(win, SW_SHOW);
    let _ = SetForegroundWindow(win);
    back.borrow().under(win);
    SetCapture(win);
    let mut msg = MSG::default();
    let mut hovered: Option<usize> = None;
    let mut result = 0;
    // A no-activate overlay can open this menu while another app owns the foreground.
    let initial = GetForegroundWindow();
    while GetCapture() == win {
        let active = GetForegroundWindow();
        if active != win && active != initial {
            break;
        }
        if active != win {
            let pos = shell::cursor();
            let outside = pos.x < corner.x
                || pos.y < corner.y
                || pos.x >= corner.x + w
                || pos.y >= corner.y + h;
            if GetAsyncKeyState(VK_ESCAPE.0 as i32) < 0
                || (outside
                    && [VK_LBUTTON, VK_RBUTTON]
                        .iter()
                        .any(|k| GetAsyncKeyState(k.0 as i32) < 0))
            {
                break;
            }
        }
        let status = GetMessageW(&mut msg, None, 0, 0).0;
        if status <= 0 {
            if status == 0 {
                PostQuitMessage(msg.wParam.0 as i32)
            }
            break;
        }
        if msg.message == WM_CLOSE {
            if msg.hwnd != win {
                let _ = PostMessageW(Some(msg.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            break;
        }
        if msg.hwnd != win {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
            continue;
        }
        let old = hovered;
        match msg.message {
            WM_KEYDOWN => match VIRTUAL_KEY(msg.wParam.0 as u16) {
                VK_ESCAPE => break,
                VK_RETURN | VK_SPACE => {
                    if let Some(i) = hovered {
                        result = items[i].0 as i32;
                        break;
                    }
                }
                VK_UP | VK_DOWN => {
                    let n = items.len();
                    let down = msg.wParam.0 == VK_DOWN.0 as usize;
                    let mut i = hovered.unwrap_or(if down { n - 1 } else { 0 });
                    for _ in 0..n {
                        i = (i + if down { 1 } else { n - 1 }) % n;
                        if !items[i].1.is_empty() {
                            hovered = Some(i);
                            break;
                        }
                    }
                }
                _ => {}
            },
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP => {
                let x = msg.lParam.0 as i16 as f32 / scale;
                let y = (msg.lParam.0 >> 16) as i16 as f32 / scale;
                let inside = (0.0..WIDTH).contains(&x) && (0.0..height).contains(&y);
                hovered = if inside { row_at(items, y) } else { None };
                if !inside && msg.message != WM_MOUSEMOVE {
                    break;
                }
                if matches!(msg.message, WM_LBUTTONUP | WM_RBUTTONUP) {
                    if let Some(i) = hovered {
                        result = items[i].0 as i32;
                        break;
                    }
                }
            }
            _ => {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if old != hovered {
            draw(hovered);
        }
    }
    if GetCapture() == win {
        let _ = ReleaseCapture();
    }

    drop(back);
    let _ = DestroyWindow(win);
    Some(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gaps() {
        let items = [(1, "A", true), (0, "", false), (2, "B", false)];
        assert_eq!(row_at(&items, 9.), None);
        assert_eq!(row_at(&items, 26.), Some(0));
        assert_eq!(row_at(&items, 45.), None);
        assert_eq!(row_at(&items, 52.), Some(2));
    }
}
