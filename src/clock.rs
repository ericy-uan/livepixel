use std::time::{Duration, Instant};
#[derive(Default)]
pub struct Watch {
    pub start: Option<Instant>,
    stored: Duration,
}
impl Watch {
    pub fn elapsed(&self, now: Instant) -> Duration {
        self.stored
            + self
                .start
                .map(|t| now.saturating_duration_since(t))
                .unwrap_or_default()
    }
    pub fn toggle(&mut self, now: Instant) {
        if self.start.is_some() {
            self.stored = self.elapsed(now);
            self.start = None
        } else {
            self.start = Some(now)
        }
    }
    pub fn reset(&mut self) {
        *self = Self::default()
    }
}
/// The timer as the taskbar and the island tell each other about it. Times are Unix milliseconds.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Kept {
    pub total: i64,
    /// When it ends, while it runs.
    pub ends: i64,
    /// What is left, while it is paused.
    pub paused: Option<i64>,
    /// Started as a focus session on the taskbar.
    #[serde(default)]
    pub focus: bool,
}
pub struct Timer {
    pub seconds: u64,
    pub watch: Watch,
    pub finished: bool,
    focus: bool,
}
impl Default for Timer {
    fn default() -> Self {
        Self {
            seconds: 300,
            watch: Watch::default(),
            finished: false,
            focus: false,
        }
    }
}
const LONGEST: u64 = 599 * 60;
pub fn unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
impl Timer {
    fn total(&self) -> Duration {
        Duration::from_secs(self.seconds)
    }
    // Rounded up, so a fresh timer shows its full time and 0:00 means that it is over.
    pub fn left(&self, now: Instant) -> u64 {
        self.total()
            .saturating_sub(self.watch.elapsed(now))
            .as_millis()
            .div_ceil(1000) as u64
    }
    /// Running or paused part of the way.
    pub fn active(&self) -> bool {
        !self.finished && (self.watch.start.is_some() || self.watch.stored > Duration::ZERO)
    }
    pub fn preset(&mut self, minutes: u64) {
        self.seconds = (minutes * 60).clamp(60, LONGEST);
        self.watch.reset();
        self.finished = false
    }
    pub fn reset(&mut self) {
        self.watch.reset();
        self.finished = false
    }
    /// Longer or shorter by whole minutes. A timer that is under way keeps going. True if it changed.
    pub fn wind(&mut self, minutes: i64, now: Instant) -> bool {
        if self.finished {
            self.reset()
        }
        let used = self.watch.elapsed(now).as_secs();
        // At least one minute to go, or it would end by scrolling.
        let next = (self.seconds as i64 + minutes * 60).clamp(60, LONGEST as i64) as u64;
        if next == self.seconds || (minutes < 0 && self.active() && next < used + 60) {
            return false;
        }
        self.seconds = next;
        true
    }
    pub fn tick(&mut self, now: Instant) -> bool {
        if !self.finished && self.watch.start.is_some() && self.left(now) == 0 {
            self.watch.toggle(now);
            self.finished = true;
            true
        } else {
            false
        }
    }
    pub fn toggle(&mut self, now: Instant) {
        if self.finished {
            self.reset()
        }
        self.watch.toggle(now)
    }
    pub fn shared(&self, now: Instant) -> Option<Kept> {
        self.active().then(|| {
            let left = self.total().saturating_sub(self.watch.elapsed(now)).as_millis() as i64;
            Kept {
                total: self.seconds as i64,
                ends: unix() + left,
                paused: self.watch.start.is_none().then_some(left),
                focus: self.focus,
            }
        })
    }
    /// Take over what the taskbar says. `None`: it was stopped there.
    pub fn adopt(&mut self, kept: Option<&Kept>, now: Instant) {
        let Some(k) = kept else {
            if self.active() {
                self.reset()
            }
            return;
        };
        self.seconds = k.total.clamp(1, 7 * 86400) as u64;
        self.finished = false;
        self.focus = k.focus;
        let left = k.paused.unwrap_or(k.ends - unix()).max(0) as u64;
        self.watch = Watch {
            start: k.paused.is_none().then_some(now),
            stored: self.total().saturating_sub(Duration::from_millis(left)),
        };
    }
}
pub fn format_time(s: u64) -> String {
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pause_and_resume() {
        let t = Instant::now();
        let mut s = Watch::default();
        s.toggle(t);
        s.toggle(t + Duration::from_secs(4));
        s.toggle(t + Duration::from_secs(9));
        assert_eq!(s.elapsed(t + Duration::from_secs(10)).as_secs(), 5);
        s.reset();
        assert_eq!(s.elapsed(t).as_secs(), 0);
    }
    #[test]
    fn timer_fires_once() {
        let t = Instant::now();
        let mut s = Timer::default();
        s.preset(1);
        s.toggle(t);
        assert_eq!(s.left(t + Duration::from_millis(59990)), 1);
        assert!(s.tick(t + Duration::from_secs(60)));
        assert!(!s.tick(t + Duration::from_secs(61)));
        s.toggle(t + Duration::from_secs(62));
        assert_eq!(s.left(t + Duration::from_secs(62)), 60)
    }
    #[test]
    fn scrolling_changes_one_minute() {
        let t = Instant::now();
        let mut s = Timer::default();
        assert!(s.wind(1, t) && s.seconds == 360);
        assert!(s.wind(-2, t) && s.seconds == 240);
        s.toggle(t);
        let later = t + Duration::from_secs(150);
        assert!(!s.wind(-1, later), "it never ends by scrolling");
        assert!(s.wind(1, later));
        assert_eq!(s.left(later), 150);
        s.preset(1);
        assert!(!s.wind(-1, t));
    }
    #[test]
    fn both_sides_agree() {
        let t = Instant::now();
        let (mut a, mut b) = (Timer::default(), Timer::default());
        a.preset(15);
        assert!(a.shared(t).is_none());
        a.toggle(t);
        b.adopt(a.shared(t).as_ref(), t);
        assert!(b.active() && (899..=900).contains(&b.left(t)));
        a.toggle(t + Duration::from_secs(30));
        b.adopt(a.shared(t + Duration::from_secs(30)).as_ref(), t);
        assert!(b.watch.start.is_none() && b.left(t) == 870);
        b.adopt(None, t);
        assert!(!b.active());
    }
    #[test]
    fn hour_display() {
        assert_eq!(format_time(3599), "59:59");
        assert_eq!(format_time(3601), "1:00:01");
    }
}
