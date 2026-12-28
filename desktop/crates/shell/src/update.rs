//! LivePixel updates are installed with the parent. No remote source or hand-over.
use crate::jobs::{Link,Msg};
use livepixel_core::release::Release;
use std::path::PathBuf;
#[allow(dead_code)]
pub enum Answer {
    Newest(Release),
    /// There is no release, or none this program could use.
    Nothing,
    Silence,
}

/// What is remembered between two runs.
pub fn memory_file() -> PathBuf {
    crate::app::file("update.json")
}
pub fn clean(){}
pub fn look(link:&Link){link.send(Msg::Release(Answer::Nothing));}
pub fn fetch(link:&Link,_:Release,_:bool){link.send(Msg::Updated(Err("Update LivePixel as a single package.".into())));}
