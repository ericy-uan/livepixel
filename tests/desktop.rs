//! Optional desktop test. This moves the pointer and restores it on completion.
use std::{process::Command, thread::sleep, time::Duration};
use windows::{
    core::BOOL,
    Win32::{
        Foundation::*,
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
};
unsafe fn windows_of(pid: u32, class: &'static str) -> Vec<(HWND, RECT)> {
    struct Data {
        pid: u32,
        class: &'static str,
        out: Vec<(HWND, RECT)>,
    }
    unsafe extern "system" fn collect(h: HWND, p: LPARAM) -> BOOL {
        let data = &mut *(p.0 as *mut Data);
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let mut name = [0; 128];
        let n = GetClassNameW(h, &mut name);
        if data.pid == pid && String::from_utf16_lossy(&name[..n as usize]) == data.class {
            let mut r = RECT::default();
            if IsWindowVisible(h).as_bool() {
                GetWindowRect(h, &mut r).unwrap()
            }
            data.out.push((h, r));
        }
        BOOL(1)
    }
    let mut d = Data {
        pid,
        class,
        out: vec![],
    };
    EnumWindows(Some(collect), LPARAM(&mut d as *mut _ as isize)).unwrap();
    d.out
}
fn pause(ms: u64) {
    sleep(Duration::from_millis(ms))
}
#[test]
#[ignore = "interactive desktop"]
fn desktop() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let mut initial = POINT::default();
        GetCursorPos(&mut initial).unwrap();
        let base = std::env::temp_dir().join(format!("LivePixel-fixture-{}", std::process::id()));
        let captures = base.join("Captures");
        std::fs::create_dir_all(&captures).unwrap();
        let binary = base.join("LivePixel.exe");
        std::fs::copy(env!("CARGO_BIN_EXE_livepixel"), &binary).unwrap();
        let mut child = Command::new(&binary)
            .env("OPENCAPTURE_HOME", &base)
            .env("LIVEPIXEL_CAPTURE_DATA", &base)
            .env("LIVEPIXEL_TEST", "1")
            .spawn()
            .unwrap();
        let pid = child.id();
        let test = std::panic::catch_unwind(|| {
            pause(1650);
            let visible = || {
                windows_of(pid, "LivePixel.Overlay.1")
                    .into_iter()
                    .filter(|(_, r)| r.right > r.left)
                    .collect::<Vec<_>>()
            };
            let shape = |hwnd: HWND, r: RECT| {
                use windows::Win32::Graphics::Gdi::*;
                let mut affinity = 0;
                GetWindowDisplayAffinity(hwnd, &mut affinity).unwrap();
                assert_eq!(affinity, 0, "menu must be visible in screenshots");
                let region = CreateRectRgn(0, 0, 0, 0);
                assert!(
                    GetWindowRgn(hwnd, region).0 > 1,
                    "missing visible window region"
                );
                let (w, h) = (r.right - r.left, r.bottom - r.top);
                assert!(!PtInRegion(region, 0, 0).as_bool());
                assert!(!PtInRegion(region, w - 1, h - 1).as_bool());
                assert!(PtInRegion(region, w / 2, h / 2).as_bool());
                if w == h {
                    assert!(!PtInRegion(region, w / 8, h / 8).as_bool());
                    assert!(PtInRegion(region, w / 5, h / 5).as_bool());
                }
                let _ = DeleteObject(region.into());
            };
            let check_glass = || {
                assert!(windows_of(pid, "LivePixel.Silver.Acrylic").is_empty());
                for (h, r) in visible() {
                    shape(h, r);
                }
            };
            check_glass();
            let windows = visible();
            println!("Compact {windows:?}");
            assert!(!windows.is_empty());
            let (hwnd, r) = windows
                .iter()
                .find(|(_, r)| initial.x >= r.left && initial.x <= r.right)
                .copied()
                .unwrap_or(windows[0]);
            let mut affinity = 0;
            GetWindowDisplayAffinity(hwnd, &mut affinity).unwrap();
            assert_eq!(affinity, 0, "LivePixel must be visible in screenshots");
            let center = (r.left + r.right) / 2;
            SetCursorPos(center, r.top).unwrap();
            pause(720);
            check_glass();
            let expanded = visible();
            println!("Hover {expanded:?}");
            let (h, open) = expanded.into_iter().find(|(h, _)| *h == hwnd).unwrap();
            assert!(open.right - open.left >= 1130 && open.bottom - open.top >= 220);
            let scale = (open.right - open.left) as f32 / 1140.;
            for tab in [1, 2, 3, 4, 5, 6, 0] {
                let x = ((110 + 112 * tab) as f32 * scale) as isize;
                let y = (22. * scale) as isize;
                for message in [WM_LBUTTONDOWN, WM_LBUTTONUP] {
                    PostMessageW(Some(h), message, WPARAM(0), LPARAM((y << 16) + x)).unwrap();
                }
                pause(75);
            }
            let menu_xy = LPARAM((((100. * scale) as isize) << 16) + (200. * scale) as isize);
            for expected in ["percent", "gb"] {
                PostMessageW(Some(h), WM_RBUTTONUP, WPARAM(0), menu_xy).unwrap();
                pause(160);
                let menu = windows_of(pid, "LivePixel.Silver.Menu");
                println!("Checking {expected}, menu {menu:?}");
                assert_eq!(menu.len(), 1);
                let (hwnd, bounds) = menu[0];
                shape(hwnd, bounds);
                let y = (87.0 * scale) as isize;
                let x = (97.0 * scale) as isize;
                PostMessageW(Some(hwnd), WM_LBUTTONUP, WPARAM(0), LPARAM((y << 16) + x)).unwrap();
                pause(180);
                assert_eq!(
                    std::fs::read_to_string(base.join("LivePixel.ram.txt")).unwrap(),
                    expected
                );
            }
            println!("Glass menu and RAM switching verified");
            SetCursorPos(center, r.top + 400).unwrap();
            pause(850);
            assert!(visible().iter().all(|(_, r)| r.bottom - r.top < 120));
            let owner = windows_of(pid, "LivePixel.Overlay.1")
                .into_iter()
                .find(|(_, r)| r.right == r.left)
                .unwrap()
                .0;
            PostMessageW(Some(owner), WM_APP + 11, WPARAM(0), LPARAM(0)).unwrap();
            pause(220);
            check_glass();
            println!("Radial {:?}", visible());
            assert_eq!(visible().len(), windows.len() + 1);
            assert!(visible()
                .iter()
                .any(|(_, r)| r.right - r.left == r.bottom - r.top));
            PostMessageW(Some(owner), WM_APP + 12, WPARAM(0), LPARAM(0)).unwrap();
            pause(200);
            assert_eq!(visible().len(), windows.len());
            // Cancelled while the button is held: the release does nothing, the next press opens it again.
            PostMessageW(Some(owner), WM_APP + 11, WPARAM(0), LPARAM(0)).unwrap();
            pause(200);
            assert_eq!(visible().len(), windows.len() + 1);
            for message in [WM_APP + 13, WM_APP + 12] {
                PostMessageW(Some(owner), message, WPARAM(0), LPARAM(0)).unwrap();
                pause(150);
                assert_eq!(visible().len(), windows.len());
            }
            PostMessageW(Some(owner), WM_APP + 11, WPARAM(0), LPARAM(0)).unwrap();
            pause(200);
            assert_eq!(visible().len(), windows.len() + 1);
            PostMessageW(Some(owner), WM_APP + 13, WPARAM(0), LPARAM(0)).unwrap();
            pause(150);
            let sample = captures.join("sample.png");
            std::fs::write(&sample, b"fixture, only used as a directory event").unwrap();
            pause(1950);
            println!("Shelf event {:?}", visible());
            std::fs::remove_file(sample).unwrap();
            assert!(visible()
                .iter()
                .any(|(_, r)| r.right - r.left >= 300 && r.bottom - r.top >= 41));
        });
        let _ = SetCursorPos(initial.x, initial.y);
        for (h, _) in windows_of(pid, "LivePixel.Overlay.1") {
            let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        pause(400);
        let clean = child.try_wait().unwrap();
        if clean.is_none() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_file(binary);
        let _ = std::fs::remove_file(base.join("LivePixel.ram.txt"));
        let _ = std::fs::remove_dir(captures);
        let _ = std::fs::remove_dir(base);
        assert!(clean.is_some_and(|s| s.success()));
        test.unwrap();
    }
}
