//! What something costs, in processor cycles: unlike the time it takes, that hardly depends on what else runs.
use std::time::Instant;
use windows::Win32::{Foundation::HANDLE, System::Threading::{GetCurrentProcess, GetCurrentThread}};

#[link(name = "kernel32")]
extern "system" {
    fn QueryThreadCycleTime(thread: HANDLE, cycles: *mut u64) -> i32;
    fn QueryProcessCycleTime(process: HANDLE, cycles: *mut u64) -> i32;
}

/// Runs `f` `n` times. Prints millions of cycles for one run, on this thread and in the whole program, and how long it took.
pub fn time(name: &str, n: u32, mut f: impl FnMut()) -> f64 {
    let cycles = || {
        let (mut own, mut all) = (0, 0);
        unsafe {
            QueryThreadCycleTime(GetCurrentThread(), &mut own);
            QueryProcessCycleTime(GetCurrentProcess(), &mut all);
        }
        [own, all]
    };
    let (at, before) = (Instant::now(), cycles());
    (0..n).for_each(|_| f());
    let after = cycles();
    let mega = |i: usize| (after[i] - before[i]) as f64 / 1e6 / n as f64;
    println!("{name:<42}{:>10.3} M cycles{:>10.3} in all{:>10.3} ms", mega(0), mega(1), at.elapsed().as_secs_f64() * 1000. / n as f64);
    mega(1)
}