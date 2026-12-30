#![windows_subsystem = "windows"]
//! Offline WebView2 front end in its own process. The overlay never hosts a browser.
mod answers;
mod conversations;
#[allow(dead_code)]
mod backing;
#[allow(dead_code)]
mod glass;
mod settings_glass;
mod control;
mod picker;
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    sync::mpsc,
};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::{
    core::{w, Interface, HSTRING, PCWSTR, PWSTR},
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{LibraryLoader::GetModuleHandleW, Ole::*},
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
};
const CLASS: PCWSTR = w!("LivePixel.Settings.Desktop");
const EVENT: u32 = WM_APP + 90;
fn page() -> String {
    include_str!("settings.html")
        .replace("@STYLE@", include_str!("settings.css"))
        .replace("@SCRIPT@", include_str!("settings.js"))
        .replace("@CHAT_CSS@", include_str!("conversations.css"))
        .replace("// @CHAT_JS@", include_str!("conversations.js"))
        .replace("@ICONS@", include_str!("coolicons.json"))
}
thread_local! {
    static HOST:RefCell<Option<ICoreWebView2Controller>>=const{RefCell::new(None)};
    static QUEUE:RefCell<Vec<Value>>=const{RefCell::new(Vec::new())};
    static DIRTY:Cell<bool>=const{Cell::new(false)};
}
unsafe fn resize(h: HWND) {
    settings_glass::resize(h, false);
    let mut r = RECT::default();
    if GetClientRect(h, &mut r).is_ok() {
        let ctrl = HOST.with(|v| v.borrow().clone());
        if let Some(view) = ctrl {
            let _ = view.SetBounds(r);
        }
    }
}
unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE => resize(h),
        WM_WINDOWPOSCHANGED => {
            let result = DefWindowProcW(h, msg, w, l);
            settings_glass::resize(h, false);
            return result;
        }
        WM_DPICHANGED => {
            let r = *(l.0 as *const RECT);
            let _ = SetWindowPos(
                h,
                None,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            resize(h)
        }
        // Coming back to the window: see whether its values are still the current ones.
        WM_ACTIVATE => {
            if w.0 as u16 as u32 != WA_INACTIVE {
                let _ = PostMessageW(Some(h), EVENT, WPARAM(1), LPARAM(0));
            }
            return DefWindowProcW(h, msg, w, l);
        }
        WM_GETMINMAXINFO => {
            let info = &mut *(l.0 as *mut MINMAXINFO);
            let s = (GetDpiForWindow(h).max(96) as f32) / 96.;
            info.ptMinTrackSize = POINT {
                x: (742. * s) as _,
                y: (520. * s) as _,
            };
        }
        WM_CLOSE => {
            if !DIRTY.get()
                || MessageBoxW(
                    Some(h),
                    w!("Discard your unsaved changes?"),
                    w!("LivePixel Settings"),
                    MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION,
                ) == IDYES
            {
                let _ = DestroyWindow(h);
            }
        }
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(h, msg, w, l),
    }
    LRESULT(0)
}
type AnyResult<T> = std::result::Result<T, Box<dyn std::error::Error>>;
unsafe fn browser(h: HWND) -> AnyResult<ICoreWebView2Controller> {
    let data = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default())
        .join("LivePixel")
        .join("SettingsWebView");
    let dir = HSTRING::from(data.as_os_str());
    let (tx, rx) = mpsc::channel();
    CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| {
            CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &dir, None, &handler)
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |status, env| {
            status?;
            let _ = tx.send(env);
            Ok(())
        }),
    )?;
    let env = rx
        .recv()?
        .ok_or("The WebView2 runtime could not be loaded.")?;
    let (tx, rx) = mpsc::channel();
    CreateCoreWebView2ControllerCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| {
            env.CreateCoreWebView2Controller(h, &handler)
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |status, c| {
            status?;
            let _ = tx.send(c);
            Ok(())
        }),
    )?;
    Ok(rx.recv()?.ok_or("Could not create the settings view.")?)
}
unsafe fn run() -> AnyResult<()> {
    let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    if let Ok(existing) = FindWindowW(CLASS, None) {
        if IsIconic(existing).as_bool() {
            let _ = ShowWindow(existing, SW_RESTORE);
        }
        let _ = SetForegroundWindow(existing);
        return Ok(());
    }
    let instance = GetModuleHandleW(None)?.into();
    RegisterClassW(&WNDCLASSW {
        hInstance: instance,
        lpszClassName: CLASS,
        lpfnWndProc: Some(proc),
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        hIcon: LoadIconW(Some(instance), windows::core::PCWSTR(1usize as *const u16))
            .unwrap_or_default(),
        hbrBackground: GetSysColorBrush(COLOR_WINDOW),
        ..Default::default()
    });
    let mut p = POINT::default();
    let _ = GetCursorPos(&mut p);
    let mon = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let _ = GetMonitorInfoW(mon, &mut mi);
    let r = mi.rcWork;
    let (mut dx, mut dy) = (96, 96);
    let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
    let width = (1080 * dx as i32 / 96).min(r.right - r.left - 32);
    let height = (770 * dy as i32 / 96).min(r.bottom - r.top - 36);
    let h = CreateWindowExW(
        WS_EX_APPWINDOW | WS_EX_NOREDIRECTIONBITMAP,
        CLASS,
        w!("LivePixel Settings"),
        WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        (r.left + r.right - width) / 2,
        (r.top + r.bottom - height) / 2,
        width,
        height,
        None,
        None,
        Some(instance),
        None,
    )?;
    let glass = settings_glass::start(h);
    let controller = browser(h)?;
    let transparent = glass && controller.cast::<ICoreWebView2Controller2>().is_ok_and(|ctrl|
        ctrl.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 0, R: 0, G: 0, B: 0 }).is_ok()
    );
    HOST.with(|v| *v.borrow_mut() = Some(controller.clone()));
    resize(h);
    controller.SetIsVisible(true)?;
    let view = controller.CoreWebView2()?;
    let settings = view.Settings()?;
    settings.SetAreDevToolsEnabled(false)?;
    settings.SetAreDefaultContextMenusEnabled(false)?;
    settings.SetIsStatusBarEnabled(false)?;
    settings.SetAreHostObjectsAllowed(false)?;
    let mut token = 0;
    let initial = Cell::new(true);
    view.add_NavigationStarting(
        &NavigationStartingEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let mut uri = PWSTR::null();
                args.Uri(&mut uri)?;
                let address = CoTaskMemPWSTR::from(uri).to_string();
                if !initial.replace(false) || !address.starts_with("data:text/html") {
                    args.SetCancel(true)?;
                }
            }
            Ok(())
        })),
        &mut token,
    )?;
    view.add_NewWindowRequested(
        &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
            if let Some(a) = args {
                a.SetHandled(true)?;
            }
            Ok(())
        })),
        &mut token,
    )?;
    view.add_WebMessageReceived(
        &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let mut src = PWSTR::null();
                args.Source(&mut src)?;
                if CoTaskMemPWSTR::from(src).to_string() != "about:blank" {
                    return Ok(());
                }
                let mut raw = PWSTR::null();
                args.WebMessageAsJson(&mut raw)?;
                let payload = CoTaskMemPWSTR::from(raw).to_string();
                if payload.len() <= 2_000_000 {
                    if let Ok(value) = serde_json::from_str::<Value>(&payload) {
                        if value["op"] == "dirty" {
                            DIRTY.set(value["value"].as_bool().unwrap_or(true));
                        } else {
                            QUEUE.with(|q| q.borrow_mut().push(value));
                            let _ = PostMessageW(Some(h), EVENT, WPARAM(0), LPARAM(0));
                        }
                    }
                }
            }
            Ok(())
        })),
        &mut token,
    )?;
    let html = page().replace("@BACKDROP@", if transparent { "live" } else { "solid" });
    view.NavigateToString(&HSTRING::from(html.trim_start_matches('\u{feff}')))?;
    let _ = ShowWindow(h, SW_SHOWNORMAL);
    settings_glass::resize(h, false);
    let _ = SetForegroundWindow(h);
    let mut msg = MSG::default();
    let mut session = control::Session::default();
    let mut chats = conversations::Bridge::default();
    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
        if msg.hwnd == h && msg.message == EVENT {
            if msg.wParam.0 == 2 {
                for event in chats.take() {
                    view.PostWebMessageAsJson(&HSTRING::from(event.to_string()))?;
                }
                continue;
            }
            if msg.wParam.0 == 1 {
                view.PostWebMessageAsJson(w!(r#"{"event":"activated"}"#))?;
            }
            if msg.wParam.0 == 1 && session.stale() {
                settings_glass::resize(h, true);
                view.PostWebMessageAsJson(w!(r#"{"event":"changed"}"#))?;
            }
            for request in QUEUE.with(|q| q.take()) {
                let id = request["id"].clone();
                let result = if request["op"] == "conversations" {
                    chats.handle(h, &request)
                } else {
                    session.handle(h, &request)
                };
                if request["op"] == "save" && result.is_ok() {
                    settings_glass::resize(h, true);
                }
                let response = match result {
                    Ok(data) => json!({"id":id,"value":data}),
                    Err(err) => json!({"id":id,"error":err}),
                };
                view.PostWebMessageAsJson(&HSTRING::from(response.to_string()))?;
            }
        } else {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    controller.Close()?;
    settings_glass::finish();
    HOST.with(|v| v.borrow_mut().take());
    Ok(())
}
fn main() {
    unsafe {
        if OleInitialize(None).is_err() {
            return;
        }
        if let Err(e) = run() {
            MessageBoxW(
                None,
                &HSTRING::from(format!("LivePixel Settings could not open.\n{e}")),
                w!("LivePixel Settings"),
                MB_OK | MB_ICONERROR,
            );
        }
        OleUninitialize();
    }
}
