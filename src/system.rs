use std::{
    collections::HashMap,
    sync::{
        mpsc::{channel, Receiver, Sender},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use windows::{
    core::Result,
    Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session,
        GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionMediaProperties as Properties,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    },
    Storage::Streams::DataReader,
    Win32::{
        Foundation::FILETIME,
        Media::Audio::{Endpoints::IAudioEndpointVolume, *},
        System::{Com::*, Power::*, SystemInformation::*, Threading::GetSystemTimes, WinRT::*},
    },
};
use wmi::{Variant, WMIConnection};

#[derive(Clone, Default, PartialEq)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub source: String,
    pub playing: bool,
    pub position: f64,
    pub duration: f64,
    pub start: i64,
    pub seek: bool,
    pub art: Option<Arc<Vec<u8>>>,
}
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Audio {
    pub volume: u8,
    pub muted: bool,
}
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Power {
    pub battery: Option<u8>,
    pub plugged: bool,
    pub charging: bool,
}
#[derive(Clone, Copy)]
pub enum Command {
    Volume(u8),
    Mute,
    Next,
    Previous,
    Play,
    Seek(i64),
}
pub enum Update {
    Media(Track),
    Audio(Audio),
    Bright(u8),
}
pub fn power() -> Power {
    unsafe {
        let mut s = SYSTEM_POWER_STATUS::default();
        if GetSystemPowerStatus(&mut s).is_err() {
            return Power::default();
        }
        Power {
            battery: (s.BatteryLifePercent <= 100 && s.BatteryFlag & 128 == 0)
                .then_some(s.BatteryLifePercent),
            plugged: s.ACLineStatus == 1,
            charging: s.BatteryFlag != 255 && s.BatteryFlag & 8 != 0,
        }
    }
}
/// Such as Wed 30 Dec.
pub fn day() -> String {
    let t = unsafe { GetLocalTime() };
    let week = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][t.wDayOfWeek as usize % 7];
    let month = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][(t.wMonth as usize + 11) % 12];
    format!("{week} {} {month}", t.wDay)
}
pub fn time() -> String {
    let t = unsafe { GetLocalTime() };
    format!("{:02}:{:02}", t.wHour, t.wMinute)
}
fn ticks(t: FILETIME) -> u64 {
    (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64
}
#[derive(Default)]
pub struct Usage {
    prev: (u64, u64),
    raw: u32,
    /// When `raw` was read, if it may be averaged with the next reading.
    at: Option<Instant>,
    pub cpu: u32,
    pub ram: u32,
    pub used_bytes: u64,
}
impl Usage {
    pub fn memory(&self, percent: bool) -> String {
        if percent {
            format!("{}%", self.ram)
        } else {
            format!("{:.1} GB", self.used_bytes as f64 / 1_073_741_824.)
        }
    }

    /// True if anything shown has changed.
    pub fn sample(&mut self) -> bool {
        let before = (self.cpu, self.ram, self.memory(false));
        unsafe {
            let (mut idle, mut kernel, mut user) = Default::default();
            if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
                let now = (ticks(idle), ticks(kernel) + ticks(user));
                let total = now.1.saturating_sub(self.prev.1);
                let busy = total.saturating_sub(now.0.saturating_sub(self.prev.0));
                // No time has passed: keep the value, and measure from the same point next time.
                if let Some(cpu) = (100 * busy).checked_div(total) {
                    // The first reading covers the whole time since start-up.
                    let first = self.prev == (0, 0);
                    let recent = self
                        .at
                        .is_some_and(|at| at.elapsed() < Duration::from_millis(1100));
                    self.cpu = smooth(recent.then_some(self.raw), cpu as u32);
                    self.raw = cpu as u32;
                    self.at = (!first).then(Instant::now);
                    self.prev = now;
                }
            }
            let mut mem = MEMORYSTATUSEX {
                dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as _,
                ..Default::default()
            };
            if GlobalMemoryStatusEx(&mut mem).is_ok() {
                self.ram = mem.dwMemoryLoad;
                self.used_bytes = mem.ullTotalPhys.saturating_sub(mem.ullAvailPhys);
            }
        }
        before != (self.cpu, self.ram, self.memory(false))
    }
}
/// Halfway between the last two readings, which calms the jumps of short intervals.
fn smooth(last: Option<u32>, new: u32) -> u32 {
    last.map_or(new, |last| (last + new + 1) / 2)
}
fn thumbnail(p: &Properties) -> Result<Option<Arc<Vec<u8>>>> {
    let stream = p.Thumbnail()?.OpenReadAsync()?.join()?;
    let size = stream.Size()?;
    if size == 0 || size > 5_000_000 {
        return Ok(None);
    }
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    let count = reader.LoadAsync(size as u32)?.join()?;
    let mut bytes = vec![0; count as usize];
    reader.ReadBytes(&mut bytes)?;
    Ok(Some(Arc::new(bytes)))
}
// Prefer a playing Spotify session, then active playback, then paused Spotify.
fn preferred(manager: &Manager) -> Result<Session> {
    let current = manager.GetCurrentSession().ok();
    let mut best = None;
    let mut high = 0;
    for s in manager.GetSessions()? {
        let spotify = s
            .SourceAppUserModelId()
            .unwrap_or_default()
            .to_string()
            .to_lowercase()
            .contains("spotify");
        let playing =
            s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).ok() == Some(Status::Playing);
        let rank =
            1 + (playing as i32) * 4 + (spotify as i32) * 2 + (Some(&s) == current.as_ref()) as i32;
        if rank > high {
            high = rank;
            best = Some(s)
        }
    }
    best.or(current)
        .map(Ok)
        .unwrap_or_else(|| manager.GetCurrentSession())
}
fn read_track(session: &Session, old: &Track) -> Result<Track> {
    let p = session.TryGetMediaPropertiesAsync()?.join()?;
    let info = session.GetPlaybackInfo()?;
    let mut t = Track {
        title: p.Title()?.to_string(),
        source: session
            .SourceAppUserModelId()
            .unwrap_or_default()
            .to_string(),
        artist: p.Artist()?.to_string(),
        playing: info.PlaybackStatus()? == Status::Playing,
        ..Default::default()
    };
    if t.title.is_empty() {
        t.title = "Media session".into()
    }
    t.art = if t.title == old.title && t.artist == old.artist && old.art.is_some() {
        old.art.clone()
    } else {
        thumbnail(&p).ok().flatten()
    };
    if let Ok(timeline) = session.GetTimelineProperties() {
        t.start = timeline.StartTime()?.Duration;
        t.duration = ((timeline.EndTime()?.Duration - t.start) as f64 / 1e7).max(0.);
        t.position = (timeline.Position()?.Duration - t.start) as f64 / 1e7;
        if t.playing {
            let elapsed = (ticks(unsafe { GetSystemTimeAsFileTime() }) as i64
                - timeline.LastUpdatedTime()?.UniversalTime) as f64
                / 1e7;
            if (0.0..86400.).contains(&elapsed) {
                t.position += elapsed * info.PlaybackRate().and_then(|v| v.Value()).unwrap_or(1.)
            }
        }
        t.position = t.position.clamp(0., t.duration);
        t.seek = t.duration > 0. && info.Controls()?.IsPlaybackPositionEnabled()?;
    }
    Ok(t)
}
fn transport(session: &Session, c: Command) -> Result<()> {
    match c {
        Command::Play => session.TryTogglePlayPauseAsync()?,
        Command::Previous => session.TrySkipPreviousAsync()?,
        Command::Next => session.TrySkipNextAsync()?,
        Command::Seek(pos) => session.TryChangePlaybackPositionAsync(pos)?,
        _ => return Ok(()),
    }
    .join()?;
    Ok(())
}
fn audio(device: &IMMDeviceEnumerator, cmd: Option<Command>) -> Result<Audio> {
    unsafe {
        let end: IAudioEndpointVolume = device
            .GetDefaultAudioEndpoint(eRender, eMultimedia)?
            .Activate(CLSCTX_ALL, None)?;
        let mute = end.GetMute()?.as_bool();
        match cmd {
            Some(Command::Volume(v)) => {
                end.SetMasterVolumeLevelScalar(v.min(100) as f32 / 100., std::ptr::null())?;
                if v > 0 && mute {
                    end.SetMute(false, std::ptr::null())?
                }
            }
            Some(Command::Mute) => end.SetMute(!mute, std::ptr::null())?,
            _ => {}
        }
        Ok(Audio {
            volume: (end.GetMasterVolumeLevelScalar()? * 100.).round() as u8,
            muted: end.GetMute()?.as_bool(),
        })
    }
}
pub struct Services {
    pub updates: Receiver<Update>,
    sound: Sender<Command>,
    media: Sender<Command>,
}
impl Services {
    pub fn send(&self, c: Command) {
        let _ = match c {
            Command::Volume(_) | Command::Mute => self.sound.send(c),
            _ => self.media.send(c),
        };
    }
    pub fn start() -> Self {
        let (tx, updates) = channel();
        let (sound, rx) = channel();
        let (media, requests) = channel();
        let out = tx.clone();
        thread::spawn(move || {
            if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
                return;
            }
            let Ok(devices): Result<IMMDeviceEnumerator> =
                (unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) })
            else {
                return;
            };
            let mut command = None;
            let mut last = None;
            loop {
                if let Ok(a) = audio(&devices, command) {
                    if Some(a) != last {
                        if out.send(Update::Audio(a)).is_err() {
                            break;
                        }
                        last = Some(a);
                    }
                }
                command = rx.recv_timeout(Duration::from_millis(220)).ok();
            }
        });
        let out = tx.clone();
        thread::spawn(move || {
            if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
                return;
            }
            let mut old = Track::default();
            loop {
                let Ok(manager) = Manager::RequestAsync().and_then(|f| f.join()) else {
                    thread::sleep(Duration::from_secs(8));
                    continue;
                };
                let started = Instant::now();
                while started.elapsed().as_secs() < 300 {
                    let track = preferred(&manager)
                        .and_then(|s| read_track(&s, &old))
                        .unwrap_or_default();
                    if old != track {
                        if out.send(Update::Media(track.clone())).is_err() {
                            return;
                        }
                        old = track;
                    }
                    if let Ok(c) =
                        requests.recv_timeout(Duration::from_millis(if old.title.is_empty() {
                            1200
                        } else {
                            650
                        }))
                    {
                        if let Ok(s) = preferred(&manager) {
                            let _ = transport(&s, c);
                        }
                        thread::sleep(Duration::from_millis(70));
                    }
                }
            }
        });
        thread::spawn(move || {
            let Ok(conn) = WMIConnection::with_namespace_path(r"ROOT\WMI") else {
                return;
            };
            let mut last = None;
            loop {
                let Ok(rows) = conn.raw_query::<HashMap<String, Variant>>(
                    "SELECT CurrentBrightness FROM WmiMonitorBrightness WHERE Active=TRUE",
                ) else {
                    return;
                };
                let Some(Variant::UI1(level)) =
                    rows.first().and_then(|row| row.get("CurrentBrightness"))
                else {
                    return;
                };
                if last != Some(*level) {
                    if tx.send(Update::Bright(*level)).is_err() {
                        break;
                    }
                    last = Some(*level)
                }
                thread::sleep(Duration::from_millis(850));
            }
        });
        Self {
            updates,
            sound,
            media,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cpu_is_averaged_with_the_last_reading() {
        assert_eq!(smooth(None, 40), 40);
        assert_eq!(smooth(Some(10), 40), 25);
        assert_eq!(smooth(Some(100), 99), 100);
    }
}
