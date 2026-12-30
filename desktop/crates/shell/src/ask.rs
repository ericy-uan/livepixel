//! Bridge from the shared, on-device answer engine to the Windows shell thread.
#[path = "../../../../src/answers.rs"]
mod engine;
pub use engine::{context, local_model::StartSession, shown, Cancel, Chat, Consent, Exchange, Generation, Mark, Part, Plan, Role};
use crate::jobs::{Link, Msg};
use livepixel_platform::util::thread;

pub fn start(link: &Link, n: u64, job: Generation) {
    let link = link.clone();
    thread("answer", move || job.run(|part| link.send(Msg::Answer(n, part))));
}
/// The same for something to do on this computer.
pub fn act(link: &Link, n: u64, job: Generation, task: crate::agent::Job) {
    let link = link.clone();
    thread("assistant", move || crate::agent::run(task, job, |part| link.send(Msg::Answer(n, part))));
}

use livepixel_motion::Spring;
use std::time::{Duration, Instant};

const DELAY: Duration = Duration::from_millis(1500);

/// The deadline and the fill use one clock. Interrupting the spring takes its
/// current position, even on a fast repeat or a second edit during the return.
#[derive(Clone, Debug, Default)]
pub struct Countdown {
    start: Option<Instant>,
    from: f32,
}
impl Countdown {
    pub fn restart(&mut self, now: Instant, reduced_motion: bool) {
        self.from = if reduced_motion { 0.0 } else { self.fill(now) };
        self.start = Some(now);
    }
    pub fn remaining(&self, now: Instant) -> Option<Duration> {
        self.start.map(|start| DELAY.saturating_sub(now.saturating_duration_since(start)))
    }
    pub fn fill(&self, now: Instant) -> f32 {
        let Some(left) = self.remaining(now) else { return 0.0 };
        let elapsed = (DELAY - left).as_secs_f32();
        if self.from <= 0.0 { return elapsed / DELAY.as_secs_f32(); }
        // Cross the origin in 60 ms, then bounce lightly off the left edge.
        let rewind = Spring::new(52.0, 0.67).sample(self.from, 0.0, 0.0, elapsed).0.abs();
        let advance = (elapsed - 0.06).max(0.0) / (DELAY.as_secs_f32() - 0.06);
        (rewind + advance).min(1.0)
    }
}

#[cfg(test)]
mod countdown_tests {
    use super::*;
    #[test]
    fn every_edit_owns_a_full_delay_and_rewinds_from_the_visible_position() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut c = Countdown::default();
        assert_eq!(c.remaining(start), None);
        c.restart(start, false);
        assert_eq!(c.fill(at(750)), 0.5);
        c.restart(at(750), false);
        assert_eq!(c.fill(at(750)), 0.5);
        assert!(c.fill(at(780)) > 0.08 && c.fill(at(780)) < 0.4);
        assert!(c.fill(at(810)) < 0.02 && c.fill(at(845)) > 0.04);
        let visible = c.fill(at(845));
        c.restart(at(845), false);
        assert_eq!(c.fill(at(845)), visible);
        assert_eq!(c.remaining(at(2344)), Some(Duration::from_millis(1)));
        assert_eq!(c.remaining(at(2345)), Some(Duration::ZERO));
        assert_eq!(c.fill(at(2345)), 1.0);
        c.restart(at(2346), true);
        assert_eq!(c.fill(at(2346)), 0.0);
    }
}
