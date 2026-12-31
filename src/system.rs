use crate::shell::news;
use livepixel_platform::{
    audio::Output,
    media::{answer, Players, Watch},
    power::panel,
    util::thread,
};
use std::{
    sync::{
        mpsc::{channel, Receiver, RecvTimeoutError, Sender},
        Arc,
    },
    thread::sleep,
    time::{Duration, Instant},
};
use windows::{
    core::Result,
    Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session,
        GlobalSystemMediaTransportControlsSessionMediaProperties as Properties,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    },
    Storage::Streams::DataReader,
    Win32::{
        Foundation::FILETIME,
        Media::Audio::Endpoints::IAudioEndpointVolume,
        System::{Power::*, SystemInformation::*, Threading::GetSystemTimes},
    },
};

#[derive(Clone, Default)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub source: String,
    pub playing: bool,
    /// Seconds into the song when it was read, when that was, and how fast it plays.
    pub position: f64,
    pub at: Option<Instant>,
    pub rate: f64,
    pub duration: f64,
    pub start: i64,
    pub seek: bool,
    pub art: Option<Arc<Vec<u8>>>,
}
impl Track {
    /// Seconds into the song at this moment. A song that just goes on is not read again.
    pub fn now(&self) -> f64 {
        let since = self.at.filter(|_| self.playing).map_or(0., |at| at.elapsed().as_secs_f64());
        (self.position + since * self.rate).clamp(0., self.duration)
    }
}
impl PartialEq for Track {
    fn eq(&self, o: &Self) -> bool {
        let all = |t: &Self| (t.playing, t.rate, t.duration, t.start, t.seek);
        (&self.title, &self.artist, &self.source, &self.art) == (&o.title, &o.artist, &o.source, &o.art) && all(self) == all(o) && (self.now() - o.now()).abs() < 0.4
    }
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
    let stream = answer(p.Thumbnail()?.OpenReadAsync()?)?;
    let size = stream.Size()?;
    if size == 0 || size > 5_000_000 {
        return Ok(None);
    }
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    let count = answer(reader.LoadAsync(size as u32)?)?;
    let mut bytes = vec![0; count as usize];
    reader.ReadBytes(&mut bytes)?;
    Ok(Some(Arc::new(bytes)))
}
// Prefer a playing Spotify session, then active playback, then paused Spotify.
fn preferred(sessions: &[Watch], current: Option<Session>) -> Option<Session> {
    let mut best = None;
    let mut high = 0;
    for s in sessions.iter().map(|w| &w.session) {
        let spotify = s
            .SourceAppUserModelId()
            .unwrap_or_default()
            .to_string()
            .to_lowercase()
            .contains("spotify");
        let playing =
            s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).ok() == Some(Status::Playing);
        let rank =
            1 + (playing as i32) * 4 + (spotify as i32) * 2 + (Some(s) == current.as_ref()) as i32;
        if rank > high {
            high = rank;
            best = Some(s.clone())
        }
    }
    best.or(current)
}
/// Title and cover are asked for only if they may be others than those of `old`.
fn read_track(session: &Session, old: &Track, song: bool) -> Result<Track> {
    let info = session.GetPlaybackInfo()?;
    let mut t = Track {
        playing: info.PlaybackStatus()? == Status::Playing,
        rate: info.PlaybackRate().and_then(|v| v.Value()).unwrap_or(1.),
        // Not every player says how long a song is: then it has no length, not the one of the song before.
        position: 0.,
        at: None,
        duration: 0.,
        start: 0,
        seek: false,
        ..old.clone()
    };
    if song {
        let p = answer(session.TryGetMediaPropertiesAsync()?)?;
        t.title = p.Title()?.to_string();
        t.artist = p.Artist()?.to_string();
        t.source = session.SourceAppUserModelId().unwrap_or_default().to_string();
        if t.title.is_empty() {
            t.title = "Media session".into()
        }
        let new = thumbnail(&p).ok().flatten();
        // Some players take the cover away for a moment.
        if new.is_some() || (&t.title, &t.artist) != (&old.title, &old.artist) {
            t.art = new
        }
    }
    if let Ok(timeline) = session.GetTimelineProperties() {
        t.start = timeline.StartTime()?.Duration;
        t.duration = ((timeline.EndTime()?.Duration - t.start) as f64 / 1e7).max(0.);
        t.position = (timeline.Position()?.Duration - t.start) as f64 / 1e7;
        t.at = Some(Instant::now());
        if t.playing {
            let elapsed = (ticks(unsafe { GetSystemTimeAsFileTime() }) as i64
                - timeline.LastUpdatedTime()?.UniversalTime) as f64
                / 1e7;
            if (0.0..86400.).contains(&elapsed) {
                t.position += elapsed * t.rate
            }
        }
        t.position = t.position.clamp(0., t.duration);
        t.seek = t.duration > 0. && info.Controls()?.IsPlaybackPositionEnabled()?;
    }
    Ok(t)
}
fn transport(session: &Session, c: Command) -> Result<()> {
    answer(match c {
        Command::Play => session.TryTogglePlayPauseAsync()?,
        Command::Previous => session.TrySkipPreviousAsync()?,
        Command::Next => session.TrySkipNextAsync()?,
        Command::Seek(pos) => session.TryChangePlaybackPositionAsync(pos)?,
        _ => return Ok(()),
    })?;
    Ok(())
}
fn audio(end: &IAudioEndpointVolume, todo: &[Command]) -> Result<Audio> {
    unsafe {
        for c in todo {
            let mute = end.GetMute()?.as_bool();
            match c {
                Command::Volume(v) => {
                    end.SetMasterVolumeLevelScalar((*v).min(100) as f32 / 100., std::ptr::null())?;
                    if *v > 0 && mute {
                        end.SetMute(false, std::ptr::null())?
                    }
                }
                Command::Mute => end.SetMute(!mute, std::ptr::null())?,
                _ => {}
            }
        }
        Ok(Audio {
            volume: (end.GetMasterVolumeLevelScalar()? * 100.).round() as u8,
            muted: end.GetMute()?.as_bool(),
        })
    }
}
/// Windows tells what changes. This catches what it may forget, such as a sound service that was started anew.
const ROUND: Duration = Duration::from_secs(10);
/// A title or a cover may come after the news of it. It is asked for again so many times, this far apart.
const TRIES: u32 = 10;
const AGAIN: Duration = Duration::from_secs(1);
/// Tells of the volume, and changes it. Nothing in the queue means that it is another one now.
fn sound(queue: Receiver<Option<Command>>, own: Sender<Option<Command>>, out: Sender<Update>) {
    let Ok(mut output) = Output::new(move || { let _ = own.send(None); }) else { return };
    let (mut todo, mut last) = (vec![], None);
    loop {
        for _ in 0..2 {
            match output.volume().map(|v| audio(v, &todo)) {
                Some(Ok(a)) if last != Some(a) => {
                    last = Some(a);
                    if out.send(Update::Audio(a)).is_err() {
                        return;
                    }
                    news()
                }
                // Open it again, once.
                Some(Err(_)) => {
                    output.close();
                    continue;
                }
                _ => {}
            }
            break;
        }
        let first = match queue.recv_timeout(ROUND) {
            Err(RecvTimeoutError::Disconnected) => return,
            first => first.ok(),
        };
        // A dragged slider sends many of them.
        todo = first.into_iter().chain(queue.try_iter()).flatten().collect()
    }
}
/// What the music hears from Windows and from the island.
#[derive(Clone, Copy)]
enum Note {
    /// Players came or went.
    Players,
    /// Another title or cover.
    Song,
    /// Played, paused or moved.
    Other,
    Do(Command),
}
/// Tells of the music, and controls it.
fn music(queue: Receiver<Note>, own: Sender<Note>, out: Sender<Update>) {
    let mut old = Track::default();
    let mut todo = vec![];
    loop {
        let Ok(players) = Players::new(&own, Note::Players) else {
            sleep(Duration::from_secs(8));
            continue;
        };
        let begun = Instant::now();
        let (mut all, mut song, mut look) = (true, true, true);
        let mut sessions: Vec<Watch> = vec![];
        let mut shown: Option<Session> = None;
        let (mut tried, mut tries, mut asked, mut pause) = (None, 0, begun, AGAIN);
        while begun.elapsed().as_secs() < 300 {
            if all {
                let list = players.manager.GetSessions().into_iter().flatten();
                sessions = list.filter_map(|s| Watch::new(s, &own, Note::Song, Note::Other).ok()).collect()
            }
            let best = preferred(&sessions, players.manager.GetCurrentSession().ok());
            if let Some(s) = &best {
                for c in todo.drain(..) {
                    let _ = transport(s, c);
                }
            }
            todo.clear();
            if all || song || look {
                // Another player, or one that did not tell its title. That one is not asked at every word of any player.
                song |= best != shown && (best != tried || asked.elapsed() >= ROUND.max(pause));
                let before = Instant::now();
                let track = match &best {
                    Some(s) if song || best == shown => read_track(s, &old, song).unwrap_or_default(),
                    // Nothing to show of a player whose title is not known.
                    _ => Track::default(),
                };
                if song {
                    // One that takes long to answer is left alone for longer each time: nobody else is heard meanwhile.
                    pause = if before.elapsed() < AGAIN { AGAIN } else { pause * 2 };
                    asked = Instant::now()
                }
                // Without a title it was not read, and the next time has to try again.
                shown = best.clone().filter(|_| !track.title.is_empty());
                if old != track {
                    if out.send(Update::Media(track.clone())).is_err() {
                        return;
                    }
                    news();
                    old = track
                }
            }
            if tried != best {
                (tried, tries, pause) = (best, 0, AGAIN)
            }
            let lacks = tried.is_some() && (shown.is_none() || old.art.is_none()) && tries < TRIES;
            let first = queue.recv_timeout(if lacks { ROUND.min(pause.saturating_sub(asked.elapsed())) } else { ROUND });
            // Players tell every change several times over.
            if !matches!(first, Err(_) | Ok(Note::Do(_))) {
                sleep(Duration::from_millis(40))
            }
            // Some players tell more often than that how far they are.
            (all, song, look) = (false, lacks && asked.elapsed() >= pause, first.is_err());
            tries += song as u32;
            for n in first.into_iter().chain(queue.try_iter()) {
                match n {
                    Note::Players => (all, tries) = (true, 0),
                    Note::Song => (song, tries) = (true, 0),
                    Note::Other => look = true,
                    Note::Do(c) => todo.push(c),
                }
            }
        }
    }
}
/// Tells of the brightness of the laptop's own screen.
fn light(out: Sender<Update>) {
    let mut last = None;
    loop {
        let level = panel(None).map(|v| (v * 100.).round() as u8);
        if let Some(v) = level.filter(|_| last != level) {
            last = level;
            if out.send(Update::Bright(v)).is_err() {
                return;
            }
            news()
        }
        sleep(Duration::from_millis(850))
    }
}
pub struct Services {
    pub updates: Receiver<Update>,
    sound: Sender<Option<Command>>,
    media: Sender<Note>,
}
impl Services {
    pub fn send(&self, c: Command) {
        match c {
            Command::Volume(_) | Command::Mute => drop(self.sound.send(Some(c))),
            _ => drop(self.media.send(Note::Do(c))),
        }
    }
    pub fn start() -> Self {
        let (tx, updates) = channel();
        let (sound_tx, sound_rx) = channel();
        let (media_tx, media_rx) = channel();
        let (out, own) = (tx.clone(), sound_tx.clone());
        thread("sound", move || sound(sound_rx, own, out));
        let (out, own) = (tx.clone(), media_tx.clone());
        thread("music", move || music(media_rx, own, out));
        thread("brightness", move || light(tx));
        Self { updates, sound: sound_tx, media: media_tx }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_song_that_goes_on_is_the_same() {
        let t = Track { title: "a".into(), playing: true, position: 20., at: Instant::now().checked_sub(Duration::from_secs(10)), rate: 1., duration: 100., ..Default::default() };
        assert!((t.now() - 30.).abs() < 0.1);
        assert!(t == Track { position: 30., at: Some(Instant::now()), ..t.clone() });
        assert!(t != Track { position: 33., at: Some(Instant::now()), ..t.clone() }, "somebody went on in it");
        assert!(t != Track { playing: false, ..t.clone() });
        assert_eq!(Track { playing: false, ..t.clone() }.now(), 20.);
        assert_eq!(Track { duration: 25., ..t.clone() }.now(), 25., "never past the end");
        assert_eq!(Track::default().now(), 0.);
    }
    /// Prints what the threads tell for some seconds, or for as many as LIVEPIXEL_LISTEN says, and what a look costs.
    #[test]
    #[ignore = "Listens to the players and the sound of this computer"]
    fn live_services() {
        let s = Services::start();
        let begun = Instant::now();
        let long = std::env::var("LIVEPIXEL_LISTEN").ok().and_then(|v| v.parse().ok()).unwrap_or(2);
        while let Ok(u) = s.updates.recv_timeout(Duration::from_secs(long).saturating_sub(begun.elapsed())) {
            print!("{} ", humantime());
            match u {
                Update::Media(t) => println!("music: {} characters, playing {}, {:.1} of {:.1} s, cover {:?}", t.title.chars().count(), t.playing, t.now(), t.duration, t.art.map(|a| a.len())),
                Update::Audio(a) => println!("volume {} muted {}", a.volume, a.muted),
                Update::Bright(v) => println!("brightness {v}"),
            }
        }
        crate::cost::time("brightness", 20, || { panel(None); });
        let tx = channel::<Note>().0;
        if let Ok(p) = Players::new(&tx, Note::Players) {
            let list = || p.manager.GetSessions().into_iter().flatten();
            println!("{} players, the same object when asked again: {}", list().count(), list().zip(list()).all(|(a, b)| a == b));
            crate::cost::time("current player", 20, || drop(p.manager.GetCurrentSession()));
            if let Some(s) = list().next() {
                crate::cost::time("where a song is", 20, || drop(read_track(&s, &Track::default(), false)));
                crate::cost::time("title and cover", 5, || drop(read_track(&s, &Track::default(), true)));
            }
        }
        let (tell, told) = channel();
        if let Ok(mut o) = Output::new(move || { let _ = tell.send(()); }) {
            crate::cost::time("volume", 20, || drop(o.volume().map(|v| audio(v, &[]))));
            // A tenth of a percent away and back, which nobody hears.
            if let Some(v) = o.volume() {
                let set = |x: f32| unsafe { v.SetMasterVolumeLevelScalar(x, std::ptr::null()).unwrap() };
                let was = unsafe { v.GetMasterVolumeLevelScalar().unwrap() };
                let at = Instant::now();
                set((was - 0.001).abs());
                let heard = told.recv_timeout(Duration::from_secs(1));
                println!("volume moved, told: {} after {:?}", heard.is_ok(), at.elapsed());
                set(was);
                assert!(heard.is_ok());
            }
        }
    }
    fn humantime() -> String {
        let t = unsafe { GetLocalTime() };
        format!("{:02}.{:03}", t.wSecond, t.wMilliseconds)
    }
    #[test]
    fn cpu_is_averaged_with_the_last_reading() {
        assert_eq!(smooth(None, 40), 40);
        assert_eq!(smooth(Some(10), 40), 25);
        assert_eq!(smooth(Some(100), 99), 100);
    }
}
