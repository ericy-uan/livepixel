use crate::draw::Cover;
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::Instant,
};
use windows::{
    core::{Interface, Result, GUID, PCWSTR, PWSTR},
    Win32::{
        Foundation::{CloseHandle, S_OK},
        // Named one by one: GDI+ has an `Ok` of its own.
        Graphics::{
            Gdi::{
                CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP,
                BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP, HDC,
            },
            GdiPlus::{
                GdipCreateBitmapFromScan0, GdipDisposeImage, GdipSaveImageToStream, GpBitmap,
            },
        },
        Media::Audio::*,
        Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES,
        System::{Com::*, Threading::*},
        UI::{
            Shell::{
                SHCreateMemStream, SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON,
            },
            WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO},
        },
    },
};

pub struct Row {
    pub name: String,
    pub level: u8,
    pub muted: bool,
    /// The program's own picture, if it has one.
    pub icon: &'static Option<Cover>,
    sessions: Vec<ISimpleAudioVolume>,
}
/// What the page shows. Icons are cached, so the same program has the same one.
impl PartialEq for Row {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.level == other.level
            && self.muted == other.muted
            && std::ptr::eq(self.icon, other.icon)
    }
}
impl Row {
    #[cfg(test)]
    pub fn sample(name: &str, level: u8) -> Self {
        Self { name: name.into(), level, muted: false, icon: &None, sessions: vec![] }
    }
    pub fn set(&mut self, value: Option<u8>) {
        unsafe {
            if let Some(v) = value {
                self.level = v;
                self.muted = false
            } else {
                self.muted = !self.muted
            }
            for s in &self.sessions {
                if let Some(v) = value {
                    let _ = s.SetMasterVolume(v as f32 / 100., std::ptr::null());
                }
                let _ = s.SetMute(self.muted, std::ptr::null());
            }
        }
    }
}
pub unsafe fn process_name(pid: u32) -> Option<String> {
    if pid == 0 {
        return Some("System sounds".into());
    }
    program_name(&process_path(pid)?)
}
unsafe fn process_path(pid: u32) -> Option<String> {
    let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let mut buf = [0u16; 1024];
    let mut count = buf.len() as u32;
    let result =
        QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut count);
    let _ = CloseHandle(h);
    result.ok()?;
    Some(String::from_utf16_lossy(&buf[..count as usize]))
}
fn program_name(path: &str) -> Option<String> {
    let stem = std::path::Path::new(path).file_stem()?.to_str()?;
    let mut chars = stem.chars();
    Some(chars.next()?.to_uppercase().to_string() + chars.as_str())
}
thread_local! {static ICONS: RefCell<HashMap<String, &'static Option<Cover>>> = RefCell::default();}
/// The Claude app's own picture, as the taskbar shows it. Empty when it is not installed, which is looked up again
/// now and then.
pub fn claude() -> &'static Option<Cover> {
    thread_local!(static FOUND: Cell<Option<(Instant, &'static Option<Cover>)>> = const { Cell::new(None) });
    if let Some((_, found)) = FOUND.get().filter(|f| f.0.elapsed().as_secs() < 60) {
        return found;
    }
    let app = std::env::var("LOCALAPPDATA").map(|d| d + r"\AnthropicClaude\claude.exe").unwrap_or_default();
    let found = icon(Some(&app).filter(|a| std::path::Path::new(a).is_file()).map(|a| a.as_str()));
    FOUND.set(Some((Instant::now(), found)));
    found
}
/// The mark of Codex. It comes with LivePixel.
pub fn codex() -> &'static Option<Cover> {
    keep("codex", || Some(include_bytes!("codex.png").to_vec()))
}
/// No path shares the empty one.
fn icon(path: Option<&str>) -> &'static Option<Cover> {
    keep(path.unwrap_or_default(), || path.and_then(|p| unsafe { icon_png(p) }))
}
/// Loaded once for each key, failures too.
fn keep(key: &str, load: impl FnOnce() -> Option<Vec<u8>>) -> &'static Option<Cover> {
    if let Some(found) = ICONS.with(|icons| icons.borrow().get(key).copied()) {
        return found;
    }
    // Not borrowed while loading: the shell may pump messages, which can lead back here.
    let mut cover = None;
    if let Some(png) = load() {
        Cover::update(&mut cover, &Some(Arc::new(png)));
    }
    // Leaked on purpose, one per program: thread-local destructors would drop a Cover after
    // GdiplusShutdown.
    let cover: &'static Option<Cover> = Box::leak(Box::new(cover));
    ICONS.with(|icons| *icons.borrow_mut().entry(key.to_string()).or_insert(cover))
}
/// The program's icon as a PNG: GDI+ loses the transparency of an icon or a bitmap taken directly.
unsafe fn icon_png(path: &str) -> Option<Vec<u8>> {
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let mut info = SHFILEINFOW::default();
    let found = SHGetFileInfoW(
        PCWSTR(wide.as_ptr()),
        FILE_FLAGS_AND_ATTRIBUTES(0),
        Some(&mut info),
        std::mem::size_of::<SHFILEINFOW>() as u32,
        SHGFI_ICON | SHGFI_LARGEICON,
    );
    if found == 0 || info.hIcon.is_invalid() {
        return None;
    }
    let pixels = icon_pixels(info.hIcon);
    let _ = DestroyIcon(info.hIcon);
    let (width, height, bgra) = pixels?;
    encode_png(width, height, &bgra)
}
/// Width, height and straight-alpha BGRA rows, the top one first.
unsafe fn icon_pixels(icon: HICON) -> Option<(i32, i32, Vec<u8>)> {
    let mut i = ICONINFO::default();
    GetIconInfo(icon, &mut i).ok()?;
    let dc = CreateCompatibleDC(None);
    let pixels = bitmap_pixels(dc, i.hbmColor).and_then(|(w, h, mut bgra)| {
        if bgra.chunks_exact(4).all(|q| q[3] == 0) {
            // An old icon without alpha: the mask says what is transparent.
            let (mw, mh, mask) = bitmap_pixels(dc, i.hbmMask)?;
            if (mw, mh) != (w, h) {
                return None;
            }
            for (q, m) in bgra.chunks_exact_mut(4).zip(mask.chunks_exact(4)) {
                q[3] = if m[0] == 0 { 255 } else { 0 };
            }
        }
        Some((w, h, bgra))
    });
    let _ = DeleteDC(dc);
    let _ = DeleteObject(i.hbmColor.into());
    let _ = DeleteObject(i.hbmMask.into());
    pixels
}
unsafe fn bitmap_pixels(dc: HDC, bitmap: HBITMAP) -> Option<(i32, i32, Vec<u8>)> {
    let mut m = BITMAP::default();
    let size = std::mem::size_of::<BITMAP>() as i32;
    if GetObjectW(bitmap.into(), size, Some(&mut m as *mut _ as *mut _)) == 0 {
        return None;
    }
    let (w, h) = (m.bmWidth, m.bmHeight.abs());
    if !(1..=512).contains(&w) || !(1..=512).contains(&h) {
        return None;
    }
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bgra = vec![0u8; w as usize * h as usize * 4];
    let lines = GetDIBits(
        dc,
        bitmap,
        0,
        h as u32,
        Some(bgra.as_mut_ptr().cast()),
        &mut info,
        DIB_RGB_COLORS,
    );
    (lines == h).then_some((w, h, bgra))
}
unsafe fn encode_png(width: i32, height: i32, bgra: &[u8]) -> Option<Vec<u8>> {
    const PNG: GUID = GUID::from_u128(0x557cf406_1a04_11d3_9a73_0000f81ef32e);
    const ARGB_32: i32 = 0x26200a; // PixelFormat32bppARGB
    let stream = SHCreateMemStream(None)?;
    // The bitmap reads `bgra` in place, which outlives it.
    let mut bitmap: *mut GpBitmap = std::ptr::null_mut();
    let made = GdipCreateBitmapFromScan0(
        width,
        height,
        width * 4,
        ARGB_32,
        Some(bgra.as_ptr()),
        &mut bitmap,
    );
    if bitmap.is_null() {
        return None;
    }
    let saved = GdipSaveImageToStream(bitmap.cast(), &stream, &PNG, std::ptr::null());
    GdipDisposeImage(bitmap.cast());
    if made.0 != 0 || saved.0 != 0 {
        return None;
    }
    let mut length = 0u64;
    stream.Seek(0, STREAM_SEEK_END, Some(&mut length)).ok()?;
    stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
    let mut png = vec![0u8; length as usize];
    let mut read = 0u32;
    stream
        .Read(png.as_mut_ptr().cast(), length as u32, Some(&mut read))
        .ok()
        .ok()?;
    (read as u64 == length).then_some(png)
}
/// Spotify first, then whatever is playing, then the rest; the sounds of Windows last.
fn rank(name: &str, active: bool) -> u8 {
    match name {
        "Spotify" => 0,
        "System sounds" => 3,
        _ if active => 1,
        _ => 2,
    }
}
/// Every program with sound, on every output and not only the default one.
pub fn rows() -> Result<Vec<Row>> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let outputs = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let mut map: BTreeMap<String, (bool, Row)> = BTreeMap::new();
        for n in 0..outputs.GetCount()? {
            // One output that fails must not hide the others.
            let _ = outputs.Item(n).and_then(|d| collect(&d, &mut map));
        }
        let mut rows: Vec<_> = map.into_values().collect();
        rows.sort_by_key(|(active, r)| rank(&r.name, *active));
        Ok(rows.into_iter().map(|r| r.1).collect())
    }
}
unsafe fn collect(device: &IMMDevice, map: &mut BTreeMap<String, (bool, Row)>) -> Result<()> {
    let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
    let list = manager.GetSessionEnumerator()?;
    for i in 0..list.GetCount()? {
        let Ok(session) = list.GetSession(i) else {
            continue;
        };
        let state = session.GetState().unwrap_or(AudioSessionStateInactive);
        if state == AudioSessionStateExpired {
            continue;
        }
        let Ok(control) = session.cast::<IAudioSessionControl2>() else {
            continue;
        };
        let Ok(vol) = session.cast::<ISimpleAudioVolume>() else {
            continue;
        };
        // Shared by several processes: Windows reports an error, but still names the first one.
        let pid = control.GetProcessId().unwrap_or(u32::MAX);
        let system = control.IsSystemSoundsSession() == S_OK || pid == 0;
        let path = if system { None } else { process_path(pid) };
        let name = if system {
            "System sounds".into()
        } else if let Some(name) = path.as_deref().and_then(program_name) {
            name
        } else {
            // Its owner is gone or protected. A title of its own is better than a number.
            let title = control
                .GetDisplayName()
                .ok()
                .map(|p| {
                    let s = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as _));
                    s
                })
                .filter(|s| !s.is_empty() && !s.starts_with('@'));
            match title {
                Some(t) => t,
                None if pid == u32::MAX => continue,
                None => format!("App {pid}"),
            }
        };
        let active = state == AudioSessionStateActive;
        let level = (vol.GetMasterVolume().unwrap_or_default() * 100.).round() as u8;
        let muted = vol.GetMute().unwrap_or_default().as_bool();
        let picture = icon(path.as_deref());
        let entry = map.entry(name.clone()).or_insert_with(|| {
            (
                false,
                Row {
                    name,
                    level,
                    muted,
                    icon: picture,
                    sessions: vec![],
                },
            )
        });
        if entry.1.icon.is_none() && picture.is_some() {
            entry.1.icon = picture;
        }
        if active && !entry.0 {
            // Show the volume of the one that is heard.
            entry.0 = true;
            (entry.1.level, entry.1.muted) = (level, muted);
        }
        entry.1.sessions.push(vol);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spotify_stays_on_top() {
        let mut v = [("System sounds", true), ("Discord", false), ("Chrome", true), ("Spotify", false)];
        v.sort_by_key(|(n, a)| rank(n, *a));
        assert_eq!(v.map(|x| x.0), ["Spotify", "Chrome", "Discord", "System sounds"]);
    }
}
