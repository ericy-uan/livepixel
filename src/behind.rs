//! How bright the screen is behind something that is about to be shown. A few averaged pixels, in memory only.
use std::sync::{mpsc::*, OnceLock};
use windows::Win32::{Foundation::*, Graphics::Gdi::*};

const N: i32 = 32;
/// Something a helper finds out meanwhile. Windows takes 5 to 10 ms to hand over what is on the screen, and nothing
/// that moves should stand still for that.
pub struct Later<T>(Receiver<Option<T>>);
impl<T: Send + 'static> Later<T> {
    pub fn ask(look: impl FnOnce() -> Option<T> + Send + 'static) -> Self {
        type Job = Box<dyn FnOnce() + Send>;
        static HELPER: OnceLock<Sender<Job>> = OnceLock::new();
        let helper = HELPER.get_or_init(|| {
            let (tx, jobs) = channel::<Job>();
            livepixel_platform::util::thread("behind", move || jobs.into_iter().for_each(|job| job()));
            tx
        });
        let (tx, rx) = channel();
        let _ = helper.send(Box::new(move || {
            let _ = tx.send(look());
        }));
        Self(rx)
    }
    /// `None` as long as there is no answer. That nothing could be seen is one.
    pub fn get(&self) -> Option<Option<T>> {
        match self.0.try_recv() {
            Err(TryRecvError::Empty) => None,
            answer => Some(answer.ok().flatten()),
        }
    }
}
pub struct Behind {
    area: RECT,
    light: Vec<f32>,
}
impl Behind {
    pub fn look(area: RECT) -> Option<Self> {
        unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: N,
                    biHeight: -N,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let mut light = vec![];
            if let Ok(dib) = CreateDIBSection(None, &bi, DIB_RGB_COLORS, &mut bits, None, 0) {
                let old = SelectObject(dc, dib.into());
                SetStretchBltMode(dc, HALFTONE);
                let (w, h) = (area.right - area.left, area.bottom - area.top);
                if StretchBlt(dc, 0, 0, N, N, Some(screen), area.left, area.top, w, h, SRCCOPY).as_bool() {
                    let _ = GdiFlush();
                    light = std::slice::from_raw_parts(bits.cast::<[u8; 4]>(), (N * N) as usize).iter().map(brightness).collect();
                }
                SelectObject(dc, old);
                let _ = DeleteObject(dib.into());
            }
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen);
            (!light.is_empty()).then_some(Self { area, light })
        }
    }
    /// 0-1, averaged around a point as the glass blurs it.
    pub fn at(&self, x: f32, y: f32, reach: f32) -> f32 {
        let (w, h) = ((self.area.right - self.area.left) as f32, (self.area.bottom - self.area.top) as f32);
        let (mut sum, mut n) = (0., 0.);
        for (i, v) in self.light.iter().enumerate() {
            let px = self.area.left as f32 + (i as i32 % N) as f32 * w / N as f32 + w / N as f32 / 2.;
            let py = self.area.top as f32 + (i as i32 / N) as f32 * h / N as f32 + h / N as f32 / 2.;
            if (px - x).hypot(py - y) <= reach {
                sum += v;
                n += 1.
            }
        }
        if n > 0. { sum / n } else { 0. }
    }
}
/// Behind the island before it opens, which would only see itself later: everything but the small one.
/// Behind the small one, what is right beside it.
pub fn around(small: RECT, whole: Option<RECT>) -> Option<f32> {
    let side = (small.bottom - small.top) * 3 / 4;
    let area = whole.unwrap_or(RECT { left: small.left - side, right: small.right + side, ..small });
    let b = Behind::look(area)?;
    let (w, h) = ((area.right - area.left) as f32, (area.bottom - area.top) as f32);
    let (mut sum, mut n) = (0., 0.);
    for (i, v) in b.light.iter().enumerate() {
        let x = area.left as f32 + ((i as i32 % N) as f32 + 0.5) * w / N as f32;
        let y = area.top as f32 + ((i as i32 / N) as f32 + 0.5) * h / N as f32;
        // With some room for its shadow and the averaging.
        let clear = 0.25 * side as f32;
        if x < small.left as f32 - clear || x > small.right as f32 + clear || y > small.bottom as f32 + clear {
            sum += v;
            n += 1.
        }
    }
    (n > 0.).then(|| sum / n)
}
fn brightness(p: &[u8; 4]) -> f32 {
    (p[2] as f32 * 0.299 + p[1] as f32 * 0.587 + p[0] as f32 * 0.114) / 255.
}
/// How much glow ink needs on that: none on most things, all of it on a white page.
pub fn need(light: f32, dark_glass: bool) -> f32 {
    let bad = if dark_glass { light } else { 1. - light };
    let t = ((bad - 0.42) / 0.30).clamp(0., 1.);
    0.78 * t * t * (3. - 2. * t)
}
/// Whether anybody would notice that a glow of `was` should be one of `now`.
pub fn differs(was: f32, now: f32) -> bool {
    (now - was).abs() > 0.08 || (now == 0.) != (was == 0.)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_look_on_the_side_is_answered_even_if_nothing_was_seen() {
        use std::time::{Duration, Instant};
        fn wait<T: Send + 'static>(l: &Later<T>) -> Option<T> {
            let until = Instant::now() + Duration::from_secs(5);
            loop {
                match l.get() {
                    Some(answer) => return answer,
                    None => assert!(Instant::now() < until, "no answer"),
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let (go, held) = channel::<()>();
        let slow = Later::ask(move || held.recv().ok().map(|_| 7));
        // Whoever is not interested any more does not stop the next one.
        drop(Later::ask(|| Some("nobody")));
        let next = Later::<u8>::ask(|| None);
        assert!(slow.get().is_none() && next.get().is_none(), "nothing yet");
        go.send(()).unwrap();
        assert_eq!((wait(&slow), wait(&next)), (Some(7), None));
    }
    #[test]
    fn only_a_visible_change_counts() {
        assert!(!differs(0.4, 0.45) && !differs(0., 0.) && !differs(0.78, 0.71));
        assert!(differs(0., 0.02) && differs(0.02, 0.) && differs(0.4, 0.5) && differs(0.5, 0.4));
    }
    #[test]
    fn only_when_necessary() {
        assert_eq!(need(0.1, true), 0.);
        assert_eq!(need(0.4, true), 0.);
        assert!(need(0.95, true) > 0.7);
        assert_eq!(need(0.95, false), 0.);
        assert!(need(0.05, false) > 0.7);
    }
    #[test]
    fn the_average_is_local() {
        let area = RECT { left: 100, top: 0, right: 420, bottom: 320 };
        let light = (0..N * N).map(|i| if i % N < N / 2 { 0. } else { 1. }).collect();
        let b = Behind { area, light };
        assert_eq!(b.at(150., 160., 40.), 0.);
        assert_eq!(b.at(370., 160., 40.), 1.);
        assert!((b.at(260., 160., 40.) - 0.5).abs() < 0.1);
    }
}
#[test]
#[ignore = "Times looking at the screen"]
fn cost_of_looking() {
    let area = RECT { left: 1000, top: 0, right: 1400, bottom: 60 };
    crate::cost::time("how light it is behind the small island", 40, || { around(area, None); });
    let (mut own, mut all, mut most) = (0, 0, 0.);
    for _ in 0..10 {
        std::thread::sleep(std::time::Duration::from_millis(300));
        let (before, start) = (crate::cost::cycles(), std::time::Instant::now());
        around(area, None);
        most = f64::max(most, start.elapsed().as_secs_f64() * 1e3);
        let after = crate::cost::cycles();
        own += after[0] - before[0];
        all += after[1] - before[1];
    }
    println!("after a pause: {:.3} M cycles, {:.3} in all, up to {most:.1} ms", own as f64 / 1e7, all as f64 / 1e7);
}
#[cfg(test)]
impl Behind {
    pub fn plain(area: RECT, light: f32) -> Self {
        Self { area, light: vec![light; (N * N) as usize] }
    }
}
/// A picture of a part of the screen, for looking at our own windows.
#[cfg(test)]
pub fn shoot(area: RECT, name: &str) {
    keep(area, picture(area, None), name)
}
/// Of one window alone, which also works while the computer is locked.
#[cfg(test)]
pub fn shoot_window(window: HWND, name: &str) {
    let (area, px) = window_picture(window);
    keep(area, px, name)
}
/// Where it is, and its pixels from the top.
#[cfg(test)]
pub fn window_picture(window: HWND) -> (RECT, Vec<[u8; 4]>) {
    let mut area = RECT::default();
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(window, &mut area).unwrap() };
    (area, picture(area, Some(window)))
}
#[cfg(test)]
pub fn keep(area: RECT, px: Vec<[u8; 4]>, name: &str) {
    let (w, h, n) = (area.right - area.left, area.bottom - area.top, 4 * px.len() as u32);
    let mut file = vec![b'B', b'M'];
    for v in [54 + n, 0, 54, 40, w as u32, (-h) as u32, 1 | (32 << 16), 0, n, 0, 0, 0, 0] {
        file.extend_from_slice(&v.to_le_bytes())
    }
    file.extend(px.into_iter().flatten());
    std::fs::write(name, file).unwrap()
}
#[cfg(test)]
#[link(name = "user32")]
extern "system" {
    fn PrintWindow(window: HWND, dc: HDC, flags: u32) -> i32;
}
#[cfg(test)]
fn picture(area: RECT, window: Option<HWND>) -> Vec<[u8; 4]> {
    unsafe {
        let (w, h) = (area.right - area.left, area.bottom - area.top);
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let dib = CreateDIBSection(None, &bi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
        let old = SelectObject(dc, dib.into());
        match window {
            // 2 asks for what the compositor shows in it.
            Some(window) => assert!(PrintWindow(window, dc, 2) != 0),
            None => BitBlt(dc, 0, 0, w, h, Some(screen), area.left, area.top, SRCCOPY).unwrap(),
        }
        let _ = GdiFlush();
        let px = std::slice::from_raw_parts(bits.cast::<[u8; 4]>(), (w * h) as usize).to_vec();
        SelectObject(dc, old);
        let _ = DeleteObject(dib.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        px
    }
}