//! Startup error reporting for the managed companion.
use windows::core::{w,Error,HSTRING};
use windows::Win32::UI::WindowsAndMessaging::*;
pub fn failed(e: &Error) {
    if std::env::var_os("LIVEPIXEL_BAR_TEST").is_some() {
        return eprintln!("{e}");
    }
    unsafe {
        MessageBoxW(None, &HSTRING::from(e.message()), w!("LivePixel"), MB_OK | MB_ICONERROR);
    }
}

