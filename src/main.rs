#![windows_subsystem = "windows"]
mod activity;
mod alerts;
mod backing;
mod behind;
mod bubble;
mod capture;
mod candidates;
mod caret;
mod clock;
mod coolicons;
#[cfg(test)]
mod cost;
mod desktop;
mod draw;
mod editor;
mod fill;
mod glass;
mod mixer;
mod extras;
mod ime;
mod memory;
mod pinyin;
mod typing;
mod popup;
mod ring;
mod shared;
mod shelf;
mod spiral;
mod stage;
mod shell;
mod shortcuts;
mod monitor;
mod system;
mod ui;
mod usage;
mod wave;
mod wheel;
use std::time::{Duration, Instant};
use system::Command;
use ui::*;
use windows::{
    core::{w, Result},
    Win32::{
        Foundation::*,
        Graphics::GdiPlus::{GdiplusShutdown, GdiplusStartup, GdiplusStartupInput},
        System::Ole::*,
        UI::{Input::KeyboardAndMouse::*, Shell::DragAcceptFiles, WindowsAndMessaging::*},
    },
};

fn slide(v: &View, m: &mut Model, k: Hit, p: POINT) {
    let part = along(k, v.page, v.local(p).0);
    match k {
        Hit::Volume => m.sys.send(Command::Volume((100. * part).round() as u8)),
        Hit::Row(i) => {
            if let Some(row) = m.rows.get_mut(i) {
                row.set(Some((100. * part).round() as u8))
            }
        }
        Hit::Seek => m.sys.send(Command::Seek(m.track.start + (m.track.duration * 1e7 * part as f64) as i64)),
        _ => {}
    }
    m.revision += 1
}
fn act(v: &mut View, m: &mut Model, k: Hit) {
    let now = Instant::now();
    match k {
        Hit::Tab(i) => {
            v.page = i;
            v.offset = 0;
            if i == MIXER {
                m.rows = mixer::rows().unwrap_or_default()
            }
        }
        Hit::Slot(i) => {
            let target = m.ring.target(i);
            if target == "shelf" {
                v.page = SHELF;
                v.offset = 0;
            } else if target == "mixer" {
                v.page = MIXER;
                v.offset = 0;
                m.rows = mixer::rows().unwrap_or_default()
            } else if livepixel::vault::key(target).is_some() {
                m.request = Some((
                    target.to_owned(),
                    format!("Quick actions  ·  {}  ·  {}", i + 1, m.ring.info(i).0),
                ));
            } else if m.ring.run(i) {
                m.sys.send(Command::Mute)
            }
        }
        Hit::Notice => {
            if let Some((Alert::Note(n), _)) = m.event.take() {
                if !alerts::activate(&n) {
                    m.message("Could not open the sending app");
                }
            }
        }
        Hit::Toggle => m.sys.send(Command::Play),
        Hit::Forward => m.sys.send(Command::Next),
        Hit::Back => m.sys.send(Command::Previous),
        Hit::Mute => m.sys.send(Command::Mute),
        Hit::Silence(i) => {
            if let Some(row) = m.rows.get_mut(i) {
                row.set(None)
            }
        }
        Hit::Output => shell::open("ms-settings:sound"),
        Hit::Start => {
            m.timer.toggle(now);
            m.share_timer(now)
        }
        Hit::Reset => {
            m.timer.reset();
            m.share_timer(now)
        }
        Hit::Set(n) => m.timer.preset(n),
        Hit::More => m.wind(1, now),
        Hit::Less => m.wind(-1, now),
        Hit::Up => v.offset = v.offset.saturating_sub(COLUMNS),
        Hit::Down => v.offset += COLUMNS,
        Hit::File(i) => {
            if let Some(file) = m.files.get(i) {
                shell::open(file)
            }
        }
        _ => {}
    }
    m.revision += 1;
}
fn menu(tray: &shell::Tray, m: &mut Model, from_tray: bool) -> bool {
    let mut items = vec![
        (
            1,
            if m.hidden {
                "Show dynamic island"
            } else {
                "Hide dynamic island"
            },
            false,
        ),
        (2, "Notification previews", m.listen.is_some()),
        (7, "Show RAM as percentage", m.percent),
        (4, "LivePixel Settings…", false),
        (6, "OpenCapture folder", false),
        (0, "", false),
        (9, "Quit LivePixel", false),
    ];
    if !from_tray {
        items.retain(|v| v.0 != 4);
    }
    let id = tray.menu(&items);
    match id {
        1 => m.hidden = !m.hidden,
        2 => {
            m.prefs.previews = m.listen.is_none();
            m.notices();
            if !livepixel::store("previews", m.prefs.previews.into()) {
                m.message("Changed for this session only")
            }
        }
        4 => {
            if !shell::settings() {
                m.message("LivePixelSettings.exe is missing")
            }
        }
        6 => shell::open(&livepixel::capture_home().to_string_lossy()),
        7 => m.toggle_ram(),
        9 => return true,
        _ => {}
    }
    m.revision += 1;
    false
}
unsafe fn refresh(views: &mut Vec<View>) -> Result<()> {
    let screens = shell::screens();
    if screens.is_empty() || views.iter().map(|v| v.screen).eq(screens.iter().copied()) {
        return Ok(());
    }
    for v in views.drain(..) {
        let _ = DestroyWindow(v.hwnd);
    }
    for s in screens {
        let hwnd = shell::window(s.center, s.top)?;
        DragAcceptFiles(hwnd, true);
        views.push(View::new(hwnd, s));
    }
    Ok(())
}
/// Milliseconds between two looks around while nobody can see the screen.
const AWAY: u32 = 1000;
/// The same while nothing moves, counts down or waits for the mouse. The small form shows new readings five times
/// a second, so it must not be more than 200. What the threads have to say, and the pointer on the island, do not wait for it.
const CALM: u32 = 160;
/// Whether the screen is frozen to choose what to capture.
///
/// To go through all windows for that one took longer than the rest of a quiet beat. It comes to the front when it
/// opens. So look when another window did, before one of ours does, and now and then.
#[derive(Default)]
struct Frozen {
    on: bool,
    front: isize,
    looked: Option<Instant>,
}
impl Frozen {
    fn look(&mut self, front: HWND, sure: bool, look: impl FnOnce() -> bool) -> bool {
        let front = front.0 as isize;
        if self.on || sure || front != self.front || self.looked.is_none_or(|t| t.elapsed() > Duration::from_millis(500)) {
            self.on = look();
            self.front = front;
            self.looked = Some(Instant::now())
        }
        self.on
    }
}
unsafe fn run() -> Result<()> {
    if !shell::register() {
        return Ok(());
    }
    let owner = shell::window(0, 0)?;
    let taskbar = RegisterWindowMessageW(w!("TaskbarCreated"));
    // Without a compositor the glass is painted, so this may fail.
    backing::start();
    let tray = shell::Tray::new(owner);
    livepixel_platform::sight::tell(owner);
    shell::hear(owner);
    let paint = draw::Painter::new();
    let mut views = vec![];
    refresh(&mut views)?;
    let mut m = Model::new();
    m.notices();
    let mut desktop = desktop::Desktop::default();
    if !desktop.apply(m.prefs.taskbar) {
        m.message("LivePixelBar.exe is unavailable");
    }
    glass::apply(&m.prefs);
    let mut fill = fill::Fill::default();
    let mut chinese = pinyin::Chinese::default();
    if !chinese.configure(owner, &m.prefs) {
        m.message("Pinyin toggle unavailable")
    }
    let mut wheel = wheel::Wheel::new(shell::window(0, 0)?);
    let mut bindings = shortcuts::Bindings::load(owner);
    if bindings.warning {
        m.message("Check shortcut config or conflicts")
    }
    let mut msg = MSG::default();
    let mut next = 0;
    let mut last_top = Instant::now();
    let mut prev = POINT::default();
    let mut fg = GetForegroundWindow();
    let mut frozen = Frozen::default();
    let mut layout = false;
    SetTimer(Some(owner), 1, 16, None);
    'pump: while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
        bindings.update();
        if let Some(status) = chinese.tick(&m.prefs, &paint) {
            m.alert(Alert::Message(status.into()), 1050)
        }
        if wheel.active && !bindings.allowed(1) {
            wheel.close(&bindings, false)
        }
        if (msg.message == shortcuts::DOWN || (msg.message == WM_HOTKEY && msg.wParam.0 == 1))
            && bindings.allowed(1)
            && !livepixel::companion::frozen()
        {
            fill.stop();
            wheel.start(shell::cursor(), &m.prefs, &paint, &bindings);
            SetTimer(Some(owner), 1, 15, None);
            next = 15;
        }
        if msg.message == shortcuts::UP {
            wheel.close(&bindings, true)
        }
        // The trigger is still held. Its release finds the menu closed and does nothing.
        if msg.message == shortcuts::CANCEL {
            wheel.close(&bindings, false)
        }
        if msg.message == WM_HOTKEY && msg.wParam.0 >= 2 && bindings.allowed(msg.wParam.0) {
            if let Some(item) = bindings.actions.get(msg.wParam.0 - 2) {
                if livepixel::vault::key(&item.1).is_some() {
                    m.request = Some((item.1.clone(), format!("Shortcut  ·  {}", item.0)))
                } else {
                    shortcuts::execute(item.1.clone())
                }
            }
        }
        if msg.message == taskbar && msg.hwnd == owner {
            tray.add()
        }
        let cursor = shell::cursor();
        // In a game that wants the mouse for itself, the island on its screen does not notice the pointer.
        let game = shortcuts::excluded("pointer").then(|| shell::screen_of(GetForegroundWindow()));
        for v in &mut views {
            v.ignore(game.is_some_and(|g| g == v.monitor()));
        }
        let pending = shell::pending();
        let called = !pending.is_empty();
        for (hwnd, id, wp, lp) in pending {
            match id {
                WM_CLOSE => break 'pump,
                WM_DISPLAYCHANGE | WM_DPICHANGED => {
                    layout = true;
                    continue;
                }
                shell::RELOAD => {
                    m.prefs = livepixel::Prefs::load();
                    m.notices();
                    if !desktop.apply(m.prefs.taskbar) {
                        m.message("LivePixelBar.exe is unavailable");
                    }
                    glass::apply(&m.prefs);
                    chinese.configure(owner, &m.prefs);
                    if !m.prefs.codex {
                        m.feeds = Default::default()
                    }
                    m.percent = std::fs::read_to_string(livepixel::local(livepixel::UNITS))
                        .is_ok_and(|s| s.trim() == "percent");
                    m.ring = ring::Ring::new();
                    m.reload = true;
                    layout = true;
                    m.revision += 1;
                    fill.stop();
                    continue;
                }
                shell::TIMER => {
                    m.timer_changed();
                    continue;
                }
                WM_SETTINGCHANGE => {
                    // Windows changed between light and dark, or its transparency.
                    if hwnd == owner && glass::apply(&m.prefs) {
                        m.revision += 1
                    }
                    continue;
                }
                shell::PAGE => {
                    let page = if wp.0 == MIXER { MIXER } else { SHELF };
                    if page == MIXER {
                        m.rows = mixer::rows().unwrap_or_default()
                    }
                    let here = shell::screen_at(cursor);
                    if let Some(v) = views.iter_mut().find(|v| v.monitor() == here) {
                        m.hidden = false;
                        v.show(page);
                    }
                    continue;
                }
                shell::REVEAL => {
                    m.hidden = false;
                    continue;
                }
                shell::SEEN => {
                    m.away = wp.0 == 0;
                    SetTimer(Some(owner), 1, 15, None);
                    next = 15;
                    continue;
                }
                shell::TRAY => {
                    if (lp.0 as u32 == WM_RBUTTONUP || lp.0 as u32 == WM_LBUTTONUP)
                        && hwnd == owner
                        && menu(&tray, &mut m, true)
                    {
                        break 'pump;
                    }
                    continue;
                }
                _ => {}
            }
            let Some(v) = views.iter_mut().find(|v| v.hwnd == hwnd) else {
                continue;
            };
            let p = if matches!(id, WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP) {
                let origin = v.pos();
                POINT {
                    x: origin.x + lp.0 as i16 as i32,
                    y: origin.y + (lp.0 >> 16) as i16 as i32,
                }
            } else {
                cursor
            };
            if v.ignores && matches!(id, WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_MOUSEWHEEL) {
                continue;
            }
            let hit = v.hit(p, &m);
            match id {
                WM_DROPFILES => {
                    shelf::receive(wp, &mut m.files);
                    v.page = SHELF;
                    v.offset = 0;
                    v.opened = true;
                    m.revision += 1;
                }
                WM_LBUTTONDOWN => {
                    v.press = Some((hit, p));
                    SetCapture(hwnd);
                    if hit.slider() && hit != Hit::Seek {
                        slide(v, &mut m, hit, p)
                    }
                }
                WM_LBUTTONUP => {
                    let press = v.press.take();
                    let _ = ReleaseCapture();
                    if let Some((k, _)) = press {
                        if k.slider() {
                            slide(v, &mut m, k, p)
                        } else if k == hit {
                            act(v, &mut m, k)
                        }
                    }
                }
                WM_CAPTURECHANGED => v.press = None,
                WM_MOUSEWHEEL => {
                    let delta = (wp.0 >> 16) as i16 as i32;
                    if v.opened && v.page == TIMER {
                        m.wind(
                            (delta.signum() * (delta.abs() / 120).max(1)) as i64,
                            Instant::now(),
                        );
                        continue;
                    }
                    if v.opened && v.page == MIXER && m.rows.len() > SHOWN && !matches!(hit, Hit::Volume | Hit::Mute) {
                        // The list is longer than the page.
                        v.offset = if delta > 0 {
                            v.offset.saturating_sub(COLUMNS)
                        } else {
                            (v.offset + COLUMNS).min(last(m.rows.len()))
                        };
                        m.revision += 1;
                        continue;
                    }
                    if let Some(a) = m.audio {
                        let n = (a.volume as i32 + delta.signum() * 2 * (delta.abs() / 120).max(1))
                            .clamp(0, 100) as u8;
                        m.sys.send(Command::Volume(n));
                        m.audio = Some(system::Audio {
                            volume: n,
                            muted: false,
                        });
                        m.alert(Alert::Meter("\u{e767}", format!("{n}%"), n), 1300);
                    }
                }
                WM_MBUTTONUP => {
                    v.pinned = !v.pinned;
                    if v.pinned {
                        v.opened = true
                    }
                    m.revision += 1
                }
                WM_RBUTTONUP => match hit {
                    Hit::Slot(_) => {}
                    Hit::File(i) => {
                        if i < m.files.len() {
                            m.files.remove(i);
                            v.offset = v.offset.min(last(m.files.len()));
                            m.revision += 1
                        }
                    }
                    _ => {
                        if menu(&tray, &mut m, false) {
                            break 'pump;
                        }
                    }
                },
                _ => {}
            }
        }
        if m.reload {
            wheel.close(&bindings, false);
            drop(bindings);
            bindings = shortcuts::Bindings::load(owner);
            m.message(if bindings.warning {
                "Check config or shortcut conflicts"
            } else {
                "Settings updated"
            });
            m.reload = false;
        }
        if wheel.active {
            if GetAsyncKeyState(VK_ESCAPE.0 as i32) < 0 {
                wheel.close(&bindings, false)
            } else if bindings
                .trigger
                .is_some_and(|k| GetAsyncKeyState(k.0 as i32) >= 0)
            {
                wheel.close(&bindings, true)
            } else {
                wheel.update(cursor, &paint, &bindings)
            }
        }
        bindings.watch(wheel.active.then_some(wheel.hwnd));
        if let Some((key, label)) = wheel.request.take().or_else(|| m.request.take()) {
            if let Err(e) = fill.arm(&key, &label) {
                m.message(e)
            }
            SetTimer(Some(owner), 1, 15, None);
            next = 15;
        }
        if fill.active() {
            if let Err(e) = fill.tick(shell::cursor(), &paint) {
                m.message(e)
            }
        }
        if layout {
            refresh(&mut views)?;
            wheel.forget();
            layout = false;
        }
        // What concerns none of ours can wait for the next beat.
        if !called && !matches!(msg.message, WM_TIMER | WM_MOUSEMOVE | shell::NEWS) {
            continue;
        }
        let now = Instant::now();
        m.poll(
            now,
            views.iter().any(|v| v.opened && v.page == MIXER)
                && views.iter().all(|v| v.press.is_none()),
        );
        // Behind the frozen screen everything stays as it is, neither moving nor coming to the front.
        let foreground = GetForegroundWindow();
        let overdue = last_top.elapsed().as_secs() > 3;
        if frozen.look(foreground, overdue || (!m.hidden && views.iter().any(|v| !v.shown)), livepixel::companion::frozen) {
            prev = cursor;
            continue;
        }
        // Faded away or not, its glass goes, also when nobody sees it.
        let leaving = wheel.leaving(&paint);
        // Nothing is shown to nobody. What is due meanwhile, such as the end of the timer, still happens.
        if m.away {
            prev = cursor;
            if next != AWAY {
                SetTimer(Some(owner), 1, AWAY, None);
                next = AWAY
            }
            continue;
        }
        let retop = foreground != fg || overdue;
        if retop {
            last_top = now;
            fg = foreground
        }
        let mut fast = wheel.active || leaving;
        for v in &mut views {
            if m.hidden {
                if v.shown {
                    let _ = ShowWindow(v.hwnd, SW_HIDE);
                    v.hide();
                    v.shown = false;
                }
                continue;
            }
            if let Some((k, start)) = v.press {
                if let Hit::File(i) = k {
                    if (cursor.x - start.x).abs() + (cursor.y - start.y).abs() > 6 {
                        v.press = None;
                        let _ = ReleaseCapture();
                        if let Some(path) = m.files.get(i) {
                            if !shelf::drag(path) {
                                m.message("File unavailable")
                            }
                        }
                    }
                } else if k.slider() && k != Hit::Seek && cursor.x != prev.x {
                    slide(v, &mut m, k, cursor)
                }
            }
            let far = POINT { x: -1_000_000, y: -1_000_000 };
            fast |= v.update(now, if v.ignores { far } else { cursor }, &m, &paint);
            if retop || !v.shown {
                v.raise();
            }
            if !v.shown {
                let _ = ShowWindow(v.hwnd, SW_SHOWNOACTIVATE);
                v.raise();
                v.shown = true;
            }
        }
        prev = cursor;
        // Every few seconds, and when another window comes to the front. It takes a moment only if something is new:
        // after the start, with other settings, on a screen with another scale.
        if retop && bindings.opens() && (m.hidden || views.iter().all(|v| !v.opened)) {
            wheel.ready(cursor, &m.prefs, &paint, &bindings)
        }
        let ms = if fill.active() || wheel.active {
            15
        } else if m.hidden {
            250
        } else if fast {
            15
        } else if views.iter().any(|v| v.opened) {
            20
        } else if m.track.playing && m.prefs.bars {
            30
        } else if !m.track.title.is_empty() && views.iter().any(View::rolls) {
            50
        } else if !m.calm() || chinese.writing() {
            80
        } else {
            CALM
        };
        if next != ms {
            SetTimer(Some(owner), 1, ms, None);
            next = ms
        }
    }
    drop(bindings);
    drop(desktop);
    let _ = DestroyWindow(wheel.hwnd);
    drop(wheel);
    drop(chinese);
    drop(fill);
    drop(tray);
    for v in views {
        let _ = DestroyWindow(v.hwnd);
    }
    backing::finish();
    let _ = DestroyWindow(owner);
    Ok(())
}
fn main() {
    if std::env::args().nth(1).as_deref() == Some("--restore-taskbar") {
        std::process::exit(if desktop::recover() { 0 } else { 1 });
    }
    unsafe {
        if OleInitialize(None).is_err() {
            return;
        }
        let mut token = 0;
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        if GdiplusStartup(&mut token, &input, std::ptr::null_mut()).0 == 0 {
            let _ = run();
            GdiplusShutdown(token);
        }
        OleUninitialize();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_frozen_screen_is_looked_for_when_it_may_have_come() {
        let (one, other) = (HWND(1 as _), HWND(2 as _));
        let looks = std::cell::Cell::new(0);
        let there = |on: bool| {
            looks.set(looks.get() + 1);
            on
        };
        let mut f = Frozen::default();
        assert!(!f.look(one, false, || there(false)) && looks.get() == 1, "at first");
        assert!(!f.look(one, false, || there(true)) && looks.get() == 1, "nothing has happened since");
        assert!(f.look(other, false, || there(true)) && looks.get() == 2, "another window came to the front");
        assert!(f.look(other, false, || there(true)) && looks.get() == 3, "until it is over");
        assert!(!f.look(other, false, || there(false)) && looks.get() == 4);
        assert!(f.look(other, true, || there(true)) && looks.get() == 5, "before one of ours comes to the front");
        f = Frozen { on: false, looked: Instant::now().checked_sub(Duration::from_secs(1)), ..f };
        assert!(f.look(other, false, || there(true)) && looks.get() == 6, "now and then");
    }
}
