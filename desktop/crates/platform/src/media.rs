//! What is playing, from whichever app plays it.
use crate::image::{self, Pixels};
use crate::Post;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::*;
use windows::Storage::Streams::*;
use windows_future::{AsyncOperationCompletedHandler, IAsyncOperation};

type Session = GlobalSystemMediaTransportControlsSession;
type Manager = GlobalSystemMediaTransportControlsSessionManager;

#[derive(Clone, Debug)]
pub struct Track {
    pub app: String,
    pub title: String,
    pub artist: String,
    pub cover: Option<Arc<Pixels>>,
    pub playing: bool,
    /// Seconds at the moment `at`.
    pub position: f64,
    pub duration: f64,
    pub at: Instant,
    pub can_next: bool,
    pub can_prev: bool,
    pub can_seek: bool,
    /// How many apps offer something to play.
    pub sources: usize,
}
impl Track {
    pub fn now(&self) -> f64 {
        let p = self.position + if self.playing { self.at.elapsed().as_secs_f64() } else { 0.0 };
        if self.duration > 0.0 {
            p.min(self.duration)
        } else {
            p
        }
    }
}
impl PartialEq for Track {
    fn eq(&self, o: &Self) -> bool {
        let same_cover = match (&self.cover, &o.cover) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        same_cover
            && (&self.app, &self.title, &self.artist, self.playing, self.duration, self.can_next, self.can_prev, self.can_seek, self.sources)
                == (&o.app, &o.title, &o.artist, o.playing, o.duration, o.can_next, o.can_prev, o.can_seek, o.sources)
            && (self.now() - o.now()).abs() < 1.5
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cmd {
    /// Sessions came or went; look again.
    Sessions,
    /// Something about the current one changed.
    Changed,
    /// Title or cover changed.
    Song,
    Toggle,
    Next,
    Prev,
    Seek(f64),
    /// Follow the next app that has something to play.
    Other,
    Players,
    Preview(u64, Button),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Previous,
    Play,
    Pause,
    Next,
}

/// Window previews need only the transport state, even for players that are not current.
#[derive(Clone, Debug, PartialEq)]
pub struct Player {
    pub key: u64,
    pub app: String,
    pub playing: bool,
    pub can_play_pause: bool,
    pub can_prev: bool,
    pub can_next: bool,
}

struct Transport {
    key: u64,
    app: String,
    session: Session,
    token: i64,
}
impl Transport {
    fn new(key: u64, session: Session, tx: &Sender<Cmd>) -> Result<Self> {
        let app = session.SourceAppUserModelId()?.to_string();
        let tx = tx.clone();
        let token = session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
            let _ = tx.send(Cmd::Players);
            Ok(())
        }))?;
        Ok(Self { key, app, session, token })
    }

    fn state(&self) -> Result<Player> {
        let info = self.session.GetPlaybackInfo()?;
        let c = info.Controls()?;
        let playing = info.PlaybackStatus()? == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
        Ok(Player {
            key: self.key,
            app: self.app.clone(),
            playing,
            can_play_pause: c.IsPlayPauseToggleEnabled()? || if playing { c.IsPauseEnabled()? } else { c.IsPlayEnabled()? },
            can_prev: c.IsPreviousEnabled()?,
            can_next: c.IsNextEnabled()?,
        })
    }

    fn press(&self, button: Button) -> Result<()> {
        let s = &self.session;
        let info = s.GetPlaybackInfo()?;
        let c = info.Controls()?;
        let playing = info.PlaybackStatus()? == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
        match button {
            Button::Previous if c.IsPreviousEnabled()? => {
                s.TrySkipPreviousAsync()?;
            }
            Button::Next if c.IsNextEnabled()? => {
                s.TrySkipNextAsync()?;
            }
            Button::Pause if playing && c.IsPauseEnabled()? => {
                s.TryPauseAsync()?;
            }
            Button::Play if !playing && c.IsPlayEnabled()? => {
                s.TryPlayAsync()?;
            }
            Button::Play | Button::Pause if playing == (button == Button::Pause) && c.IsPlayPauseToggleEnabled()? => {
                s.TryTogglePlayPauseAsync()?;
            }
            _ => {}
        }
        Ok(())
    }
}
impl Drop for Transport {
    fn drop(&mut self) {
        let _ = self.session.RemovePlaybackInfoChanged(self.token);
    }
}

const TICKS: f64 = 1e7;

/// Players answer from their own program. One that hangs must not keep the others waiting for good.
const PATIENCE: Duration = Duration::from_secs(5);
/// One that did not answer is asked again after this, and each further time after twice as long: nobody else is heard
/// while it is waited for.
const AGAIN: Duration = Duration::from_secs(1);
/// What a player answers, if it does so in time.
pub fn answer<T: RuntimeType>(asked: IAsyncOperation<T>) -> Result<T> {
    within(PATIENCE, asked)
}
fn within<T: RuntimeType>(patience: Duration, asked: IAsyncOperation<T>) -> Result<T> {
    let (tell, told) = channel();
    asked.SetCompleted(&AsyncOperationCompletedHandler::new(move |_, _| {
        let _ = tell.send(());
        Ok(())
    }))?;
    if told.recv_timeout(patience).is_err() {
        let _ = asked.Cancel();
    }
    asked.GetResults()
}

/// Nothing if it cannot be shown, and an error if it did not come.
fn cover(r: &IRandomAccessStreamReference) -> Result<Option<Pixels>> {
    let s = answer(r.OpenReadAsync()?)?;
    let n = s.Size()?;
    if n == 0 || n > 20_000_000 {
        return Ok(None);
    }
    let rd = DataReader::CreateDataReader(&s.GetInputStreamAt(0)?)?;
    answer(rd.LoadAsync(n as u32)?)?;
    let mut b = vec![0u8; n as usize];
    rd.ReadBytes(&mut b)?;
    Ok(image::decode(&b, 400).ok())
}

/// Listens to one player for as long as it is kept.
pub struct Watch {
    pub session: Session,
    tokens: [i64; 3],
}
impl Watch {
    /// Another title or cover sends `song`, anything else `other`.
    pub fn new<T: Clone + Send + 'static>(session: Session, tx: &Sender<T>, song: T, other: T) -> Result<Watch> {
        let send = |c: T| {
            let tx = tx.clone();
            move || {
                let _ = tx.send(c.clone());
                Ok(())
            }
        };
        let (a, b, c) = (send(song), send(other.clone()), send(other));
        let tokens = [
            session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| a()))?,
            session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| b()))?,
            session.TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| c()))?,
        ];
        Ok(Watch { session, tokens })
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.session.RemoveMediaPropertiesChanged(self.tokens[0]);
        let _ = self.session.RemovePlaybackInfoChanged(self.tokens[1]);
        let _ = self.session.RemoveTimelinePropertiesChanged(self.tokens[2]);
    }
}

/// All players there are. Tells when one comes, goes or becomes the current one, for as long as it is kept.
pub struct Players {
    pub manager: Manager,
    tokens: [i64; 2],
}
impl Players {
    pub fn new<T: Clone + Send + 'static>(tx: &Sender<T>, news: T) -> Result<Players> {
        let manager = Manager::RequestAsync()?.join()?;
        let send = || {
            let (tx, news) = (tx.clone(), news.clone());
            move || {
                let _ = tx.send(news.clone());
                Ok(())
            }
        };
        let (a, b) = (send(), send());
        let tokens = [
            manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| a()))?,
            manager.SessionsChanged(&TypedEventHandler::new(move |_, _| b()))?,
        ];
        Ok(Players { manager, tokens })
    }
}
impl Drop for Players {
    fn drop(&mut self) {
        let _ = self.manager.RemoveCurrentSessionChanged(self.tokens[0]);
        let _ = self.manager.RemoveSessionsChanged(self.tokens[1]);
    }
}

fn read(s: &Session, song: &(String, String, Option<Arc<Pixels>>), sources: usize) -> Result<Track> {
    let i = s.GetPlaybackInfo()?;
    let c = i.Controls()?;
    let t = s.GetTimelineProperties()?;
    let playing = i.PlaybackStatus()? == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
    let end = t.EndTime()?.Duration as f64 / TICKS - t.StartTime()?.Duration as f64 / TICKS;
    // The position is as old as its timestamp says.
    let stamp = t.LastUpdatedTime()?.UniversalTime as f64 / TICKS - 11_644_473_600.0;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    let age = if playing && stamp > 1e9 { (now - stamp).clamp(0.0, 6.0 * 3600.0) } else { 0.0 };
    Ok(Track {
        app: s.SourceAppUserModelId()?.to_string(),
        title: song.0.clone(),
        artist: song.1.clone(),
        cover: song.2.clone(),
        playing,
        position: (t.Position()?.Duration as f64 / TICKS + age).max(0.0),
        duration: end.max(0.0),
        at: Instant::now(),
        can_next: c.IsNextEnabled()?,
        can_prev: c.IsPreviousEnabled()?,
        can_seek: c.IsPlaybackPositionEnabled()? && end > 0.0,
        sources,
    })
}

pub fn start(post: Post<Option<Track>>, post_players: Post<Vec<Player>>) -> Sender<Cmd> {
    let (tx, rx) = channel();
    let own = tx.clone();
    crate::util::thread("media", move || {
        let Ok(everyone) = Players::new(&own, Cmd::Sessions) else { return };
        let m = &everyone.manager;
        let mut watch: Option<Watch> = None;
        let mut picked: Option<String> = None;
        let mut song = (String::new(), String::new(), None);
        let mut last: Option<Track> = None;
        // When to ask once more for a title or a cover that did not come. The player tells nobody when it can answer.
        let (mut owed, mut pause) = (None, AGAIN);
        let mut cmd = Cmd::Sessions;
        let mut transports = Vec::new();
        let mut players = Vec::new();
        let mut sequence = 0;
        let mut all: Vec<Session> = vec![];
        loop {
            if cmd == Cmd::Sessions {
                all = m.GetSessions().map(|v| v.into_iter().collect()).unwrap_or_default();
                // A stale preview click must never control a replacement session.
                transports = all
                    .iter()
                    .filter_map(|s| {
                        sequence += 1;
                        Transport::new(sequence, s.clone(), &own).ok()
                    })
                    .collect();
            }
            if let Cmd::Preview(key, button) = cmd {
                if let Some(p) = transports.iter().find(|p| p.key == key) {
                    let _ = p.press(button);
                }
            }
            if matches!(cmd, Cmd::Sessions | Cmd::Players) {
                let next: Vec<_> = transports.iter().filter_map(|p| p.state().ok()).collect();
                if players != next {
                    players = next;
                    post_players(players.clone());
                }
            }
            let name = |s: &Session| s.SourceAppUserModelId().map(|h| h.to_string()).unwrap_or_default();
            if cmd == Cmd::Other && all.len() > 1 {
                let at = watch.as_ref().and_then(|w| all.iter().position(|s| name(s) == name(&w.session))).unwrap_or(0);
                picked = Some(name(&all[(at + 1) % all.len()]));
            }
            if matches!(cmd, Cmd::Sessions | Cmd::Other) || watch.is_none() {
                let chosen = picked.as_ref().and_then(|p| all.iter().find(|s| name(s) == *p).cloned()).or_else(|| m.GetCurrentSession().ok());
                let same = matches!((&watch, &chosen), (Some(w), Some(c)) if w.session == *c);
                if !same {
                    watch = chosen.and_then(|c| Watch::new(c, &own, Cmd::Song, Cmd::Changed).ok());
                    // Not under the title of another one, if this one does not tell its own.
                    (song, pause) = (Default::default(), AGAIN);
                    cmd = Cmd::Song;
                }
            }
            if let Some(w) = &watch {
                let s = &w.session;
                let _ = match cmd {
                    Cmd::Toggle => s.TryTogglePlayPauseAsync().map(|_| ()),
                    Cmd::Next => s.TrySkipNextAsync().map(|_| ()),
                    Cmd::Prev => s.TrySkipPreviousAsync().map(|_| ()),
                    Cmd::Seek(t) => s.TryChangePlaybackPositionAsync((t * TICKS) as i64).map(|_| ()),
                    _ => Ok(()),
                };
                if cmd == Cmd::Song {
                    let told = s.TryGetMediaPropertiesAsync().and_then(answer).and_then(|p| {
                        let title = p.Title().map(|t| t.to_string()).unwrap_or_default();
                        let artist = p.Artist().map(|t| t.to_string()).unwrap_or_default();
                        if song.0 != title || song.1 != artist {
                            song = (title, artist, None);
                        }
                        let new = p.Thumbnail().ok().map_or(Ok(None), |t| cover(&t))?;
                        // Keep the same picture object when nothing changed, so nothing is redrawn.
                        if song.2.as_deref() != new.as_ref() {
                            song.2 = new.map(Arc::new);
                        }
                        Ok(())
                    });
                    owed = told.is_err().then(|| Instant::now() + pause);
                    if owed.is_none() {
                        pause = AGAIN;
                    }
                }
            } else {
                (song, owed) = Default::default();
            }
            let now = watch.as_ref().and_then(|w| read(&w.session, &song, all.len()).ok()).filter(|t| !t.title.is_empty());
            if now != last {
                last = now.clone();
                post(now);
            }
            cmd = match rx.recv_timeout(owed.map_or(Duration::MAX, |at| at.saturating_duration_since(Instant::now()))) {
                Ok(c) => c,
                Err(RecvTimeoutError::Timeout) => {
                    pause *= 2;
                    Cmd::Song
                }
                Err(_) => break,
            };
            // Players announce every change several times over.
            while cmd == Cmd::Changed {
                match rx.try_recv() {
                    Ok(c) => cmd = c,
                    Err(_) => break,
                }
            }
        }
    });
    tx
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_player_that_hangs_is_not_waited_for() {
        let soon = Duration::from_millis(50);
        assert_eq!(answer(IAsyncOperation::spawn(|| Ok(7))), Ok(7));
        // Answered before anybody asks for it.
        let quick = IAsyncOperation::spawn(|| Ok(8));
        std::thread::sleep(soon);
        assert_eq!(answer(quick), Ok(8));
        let (go, wait) = channel::<()>();
        let begun = Instant::now();
        let hangs = IAsyncOperation::spawn(move || {
            let _ = wait.recv();
            Ok(9)
        });
        assert!(within(soon, hangs).is_err());
        assert!(begun.elapsed() < Duration::from_secs(2));
        drop(go);
    }
}
