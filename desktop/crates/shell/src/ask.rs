//! Bridge from the shared, on-device answer engine to the Windows shell thread.
#[path = "../../../../src/answers.rs"]
mod engine;
pub use engine::{shown, Chat, Part};
use crate::jobs::{Link, Msg};
use livepixel_platform::util::thread;

pub fn start(link: &Link, n: u64, job: engine::Generation) {
    let link = link.clone();
    thread("answer", move || job.run(|part| link.send(Msg::Answer(n, part))));
}
