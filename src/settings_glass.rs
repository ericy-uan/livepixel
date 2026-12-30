//! Reuse the island's compositor pane. WebView2 owns the foreground window's
//! composition surface, so the desktop blur must live on the layer below it.
use crate::{backing::{self, Backing}, glass};
use std::cell::RefCell;
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::ClientToScreen,
    UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::{GetClientRect, IsIconic, IsWindowVisible}},
};
thread_local! {
    static BACKGROUND: RefCell<Option<Backing>> = const { RefCell::new(None) };
}
pub unsafe fn start(h: HWND) -> bool {
    glass::apply(&livepixel::Prefs::load());
    if !backing::start() { return false; }
    BACKGROUND.with_borrow_mut(|bg| *bg = Some(Backing::default()));
    resize(h, false);
    true
}

pub unsafe fn resize(h: HWND, refresh: bool) {
    BACKGROUND.with(|slot| {
        let Ok(mut state) = slot.try_borrow_mut() else { return };
        let Some(bg) = state.as_mut() else { return };
        let mut at = POINT::default();
        let mut bounds = RECT::default();
        if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() || GetClientRect(h, &mut bounds).is_err()
            || !ClientToScreen(h, &mut at).as_bool() || bounds.right == 0 || bounds.bottom == 0 {
            bg.hide();
            return;
        }
        if refresh { glass::apply(&livepixel::Prefs::load()); }
        let scale = GetDpiForWindow(h).max(96) as f32 / 96.;
        bg.place(h, at, (bounds.right as f32 / scale, bounds.bottom as f32 / scale), 8., scale);
        bg.under(h);
    });
}
pub fn finish() {
    BACKGROUND.with_borrow_mut(|bg| *bg = None);
    backing::finish();
}
