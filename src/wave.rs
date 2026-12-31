//! How loud each part of the music is, from bass to treble. It listens to a copy of what Windows
//! plays, in memory only: nothing is stored, no microphone is opened and the sound stays as it is.
use std::{
    collections::VecDeque,
    f32::consts::PI,
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};
use windows::{
    core::{Interface, Result},
    Win32::{Media::Audio::{Endpoints::*, *}, System::Com::*},
};
pub const BARS: usize = 13;
/// Samples looked at together: about 43 ms.
const N: usize = 2048;
/// Sound has no imaginary part, so two samples share a number, and there is half as much to work out.
const M: usize = N / 2;
const LOW: f32 = 45.;
const HIGH: f32 = 14000.;
/// Between two looks.
const STEP: Duration = Duration::from_millis(30);
/// Quieter than this is silence, in decibels below full scale.
const SILENCE: f32 = -72.;
/// From the loudest bar down to an empty one.
const RANGE: f32 = 30.;

#[derive(Default)]
struct State {
    source: String,
    levels: [f32; BARS],
    over: bool,
}
pub struct Wave(Arc<(Mutex<State>, Condvar)>);
fn matches(source: &str, process: &str) -> bool {
    let process = process.to_lowercase();
    let source = source.to_lowercase();
    if process == "system sounds" || process.len() < 2 {
        return false;
    }
    source == process
        || source.trim_end_matches(".exe") == process
        || source
            .rsplit(['\\', '/'])
            .next()
            .is_some_and(|s| s.trim_end_matches(".exe") == process)
        || source
            .split(['!', '.', '_', '-', ':', '\\', '/'])
            .any(|name| name == process)
        || (process == "spotify" && source.contains("spotify"))
        || matches!(process.as_str(), "msedge" | "msedgewebview2")
            && source.contains("microsoftedge")
        || process == "chrome" && source.contains("chrome")
        || process == "music.ui" && source.contains("zunemusic")
}
/// How strong each frequency is.
struct Spectrum {
    window: Vec<f32>,
    /// Half a circle in 1, 2, 4 … `M` steps, one after the other: cosine and minus sine.
    turns: Vec<(f32, f32)>,
    re: Vec<f32>,
    im: Vec<f32>,
}
impl Spectrum {
    fn new() -> Self {
        let turn = |i: usize| {
            let steps = 1 << i.max(1).ilog2();
            let a = -PI * i.saturating_sub(steps) as f32 / steps as f32;
            (a.cos(), a.sin())
        };
        Self {
            window: (0..N)
                .map(|i| 0.5 - 0.5 * (2. * PI * i as f32 / N as f32).cos())
                .collect(),
            turns: (0..2 * M).map(turn).collect(),
            re: vec![0.; M],
            im: vec![0.; M],
        }
    }
    /// The fast Fourier transform of `N` samples.
    fn read(&mut self, samples: &VecDeque<f32>) {
        let mut s = samples.iter().zip(&self.window).map(|(s, w)| s * w);
        for k in 0..M {
            let at = ((k as u32).reverse_bits() >> (32 - M.ilog2())) as usize;
            (self.re[at], self.im[at]) = (s.next().unwrap_or(0.), s.next().unwrap_or(0.))
        }
        let mut half = 1;
        while half < M {
            let turns = &self.turns[half..2 * half];
            for (re, im) in self.re.chunks_exact_mut(2 * half).zip(self.im.chunks_exact_mut(2 * half)) {
                let ((ar, br), (ai, bi)) = (re.split_at_mut(half), im.split_at_mut(half));
                for ((((ar, ai), br), bi), (c, s)) in ar.iter_mut().zip(ai).zip(br).zip(bi).zip(turns) {
                    let (xr, xi) = (*br * c - *bi * s, *br * s + *bi * c);
                    (*br, *bi) = (*ar - xr, *ai - xi);
                    (*ar, *ai) = (*ar + xr, *ai + xi)
                }
            }
            half *= 2
        }
    }
    /// The square of how strong frequency `k` is, from 1 to `M` - 1.
    fn power(&self, k: usize) -> f32 {
        // What the even and the odd samples have in them, taken apart again and put together.
        let (a, b, c, d) = (self.re[k], self.im[k], self.re[M - k], self.im[M - k]);
        let (even, odd, (tc, ts)) = ((a + c, b - d), (b + d, c - a), self.turns[M + k]);
        let (x, y) = (even.0 + tc * odd.0 - ts * odd.1, even.1 + tc * odd.1 + ts * odd.0);
        (x * x + y * y) / 4.
    }
}
/// The part of the spectrum that belongs to a bar, and how much it is raised.
fn band(i: usize, rate: f32) -> (usize, usize, f32) {
    let edge = |k: usize| LOW * (HIGH / LOW).powf(k as f32 / BARS as f32);
    let bin = |f: f32| (f * N as f32 / rate).round() as usize;
    let from = bin(edge(i)).clamp(1, M - 1);
    // Music gets quieter towards the treble; this evens it out.
    (from, bin(edge(i + 1)).clamp(from + 1, M), 3.4 * (edge(i) / 200.).log2().max(0.))
}
/// Turns samples into the heights of the bars.
struct Bars {
    spectrum: Spectrum,
    /// The bands at this rate.
    rate: f32,
    bands: [(usize, usize, f32); BARS],
    /// Slowly falling loudness of the loudest bar, so quiet songs fill the space too.
    top: f32,
    /// How loud the music has been on the whole lately.
    usually: f32,
    /// What each bar usually shows.
    usual: [f32; BARS],
    levels: [f32; BARS],
}
impl Bars {
    fn new() -> Self {
        Self {
            spectrum: Spectrum::new(),
            rate: 0.,
            bands: [(1, 2, 0.); BARS],
            top: SILENCE,
            usually: SILENCE,
            usual: [0.4; BARS],
            levels: [0.; BARS],
        }
    }
    fn look(&mut self, samples: &VecDeque<f32>, rate: f32) -> [f32; BARS] {
        if self.rate != rate {
            self.rate = rate;
            self.bands = std::array::from_fn(|i| band(i, rate))
        }
        self.spectrum.read(samples);
        let loud = self.bands.map(|(from, to, tilt)| {
            let peak = (from..to).map(|k| self.spectrum.power(k)).fold(0., f32::max).sqrt() * 4. / N as f32;
            20. * peak.max(1e-6).log10() + if peak > 2.5e-4 { tilt } else { 0. }
        });
        let peak = loud.iter().copied().fold(f32::MIN, f32::max);
        self.top = peak.max(self.top - 0.07);
        let mut want = [0.; BARS];
        if peak > SILENCE {
            let plain = loud.map(|v| (1. - (self.top - v) / RANGE).clamp(0., 1.));
            let mean = plain.iter().sum::<f32>() / BARS as f32;
            // A louder moment lifts all bars, a softer one lets them sink: 9 dB are the whole way.
            let whole = 10. * (loud.iter().map(|v| 10f32.powf(v / 10.)).sum::<f32>() / BARS as f32).log10();
            if self.usually <= SILENCE {
                self.usually = whole
            }
            let swell = (1. + (whole - self.usually) / 9.).clamp(0.3, 1.45);
            self.usually += (whole - self.usually) * 0.02;
            for i in 0..BARS {
                let beside = (plain[i.saturating_sub(1)] + plain[(i + 1).min(BARS - 1)]) / 2.;
                // Away from all bars, from the two next to it, and from what this bar usually shows.
                let v = mean
                    + (plain[i] - mean) * 2.2
                    + (plain[i] - beside) * 0.7
                    + (plain[i] - self.usual[i]) * 1.5;
                want[i] = (v.clamp(0., 1.).powf(1.45) * swell).min(1.);
                self.usual[i] += (plain[i] - self.usual[i]) * 0.03;
            }
        } else {
            self.top = SILENCE;
            self.usually = SILENCE;
        }
        for (level, want) in self.levels.iter_mut().zip(want) {
            // Up at once, down a little slower.
            *level += (want - *level) * if want > *level { 0.88 } else { 0.42 };
            if *level < 0.004 {
                *level = 0.
            }
        }
        self.levels
    }
}

/// Whether this app is playing on this output.
unsafe fn plays(device: &IMMDevice, source: &str) -> Result<bool> {
    let m: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
    let all = m.GetSessionEnumerator()?;
    for i in 0..all.GetCount()? {
        let Ok(s) = all.GetSession(i) else { continue };
        if s.GetState().ok() != Some(AudioSessionStateActive) {
            continue;
        }
        let name = s
            .cast::<IAudioSessionControl2>()
            .and_then(|c| c.GetProcessId())
            .ok()
            .and_then(|pid| crate::mixer::process_name(pid));
        if name.is_some_and(|name| matches(source, &name)) {
            return Ok(true);
        }
    }
    Ok(false)
}
/// The output the app plays on. Windows lets it use another one than the desktop.
unsafe fn output(source: &str) -> Result<(IMMDevice, String)> {
    let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let mut device = e.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
    if !plays(&device, source).unwrap_or(false) {
        let all = e.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for i in 0..all.GetCount()? {
            if let Ok(d) = all.Item(i) {
                if plays(&d, source).unwrap_or(false) {
                    device = d;
                    break;
                }
            }
        }
    }
    let id = device.GetId()?;
    let name = id.to_string().unwrap_or_default();
    CoTaskMemFree(Some(id.0 as _));
    Ok((device, name))
}
struct Tap {
    id: String,
    client: IAudioClient,
    stream: IAudioCaptureClient,
    /// Of an output that leaves this to Windows. Then the copy is as much softer as the output is.
    volume: Option<IAudioEndpointVolume>,
    channels: usize,
    bits: u16,
    rate: f32,
    heard: Instant,
    samples: VecDeque<f32>,
}
impl Tap {
    unsafe fn open(device: &IMMDevice, id: String) -> Result<Self> {
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let format = client.GetMixFormat()?;
        let f = std::ptr::read_unaligned(format);
        // Loopback hands over a copy of the mix; it cannot change it.
        let ready = client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            2_000_000,
            0,
            format,
            None,
        );
        CoTaskMemFree(Some(format as _));
        ready?;
        let stream: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        let volume = device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok();
        let volume = volume.filter(|v| v.QueryHardwareSupport().is_ok_and(|does| does & ENDPOINT_HARDWARE_SUPPORT_VOLUME == 0));
        Ok(Self {
            id,
            client,
            stream,
            volume,
            channels: f.nChannels.max(1) as usize,
            bits: f.wBitsPerSample,
            rate: f.nSamplesPerSec as f32,
            heard: Instant::now(),
            samples: std::iter::repeat_n(0., N).collect(),
        })
    }
    /// What makes the copy as loud as the music is. At a low volume the treble would count as silence otherwise.
    unsafe fn gain(&self) -> f32 {
        let level = self.volume.as_ref().and_then(|v| v.GetMasterVolumeLevel().ok()).unwrap_or(0.);
        10f32.powf(-level / 20.)
    }
    fn add(&mut self, v: f32) {
        self.samples.pop_front();
        self.samples.push_back(if v.is_finite() { v } else { 0. })
    }
    unsafe fn pump(&mut self) -> Result<()> {
        let gain = self.gain();
        while self.stream.GetNextPacketSize()? > 0 {
            let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
            self.stream
                .GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
            let quiet = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
            let count = self.channels;
            for i in 0..frames as usize {
                let mut sum = 0.;
                if !quiet {
                    for c in 0..count {
                        let at = i * count + c;
                        sum += match self.bits {
                            // The shared mix of Windows is always floating point at this size.
                            32 => data.cast::<f32>().add(at).read_unaligned(),
                            16 => data.cast::<i16>().add(at).read_unaligned() as f32 / 32768.,
                            _ => 0.,
                        }
                    }
                }
                self.add(sum * gain / count as f32)
            }
            self.stream.ReleaseBuffer(frames)?;
            self.heard = Instant::now()
        }
        // Nothing arrives while nothing plays.
        if self.heard.elapsed() > Duration::from_millis(90) {
            self.samples.iter_mut().for_each(|s| *s = 0.)
        }
        Ok(())
    }
}
impl Drop for Tap {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}
/// Fewer bars for the small view, each the highest of its neighbours.
pub fn few(l: &[f32; BARS]) -> [f32; 5] {
    [0..3, 3..5, 5..8, 8..10, 10..13].map(|r| l[r].iter().copied().fold(0., f32::max))
}
impl Wave {
    pub fn new() -> Self {
        let shared = Arc::new((Mutex::new(State::default()), Condvar::new()));
        let mine = shared.clone();
        livepixel_platform::util::thread("music bars", move || unsafe {
            let mut tap: Option<Tap> = None;
            let mut bars = Bars::new();
            let mut last = String::new();
            let mut next = Instant::now();
            loop {
                let mut s = mine.0.lock().unwrap();
                // Until there is music. The sound is let go first, and then this is asked again: it may have come meanwhile.
                while s.source.is_empty() && !s.over {
                    last.clear();
                    s = if let Some(t) = tap.take() {
                        drop(s);
                        drop(t);
                        mine.0.lock().unwrap()
                    } else {
                        mine.1.wait(s).unwrap()
                    }
                }
                if s.over {
                    return;
                }
                let source = s.source.clone();
                drop(s);
                if last != source || tap.is_none() || Instant::now() >= next {
                    if last != source {
                        bars = Bars::new()
                    }
                    last.clone_from(&source);
                    if let Ok((device, id)) = output(&source) {
                        if tap.as_ref().is_none_or(|t| t.id != id) {
                            tap = Tap::open(&device, id).ok()
                        }
                    }
                    next = Instant::now() + Duration::from_millis(2500)
                }
                let heard = tap.as_mut().and_then(|t| {
                    t.pump().ok()?;
                    Some(bars.look(&t.samples, t.rate))
                });
                if heard.is_none() {
                    tap = None
                }
                let levels = heard.unwrap_or([0.; BARS]);
                {
                    let mut s = mine.0.lock().unwrap();
                    if s.source == source {
                        s.levels = levels
                    }
                }
                thread::sleep(if tap.is_some() { STEP } else { Duration::from_millis(500) });
            }
        });
        Self(shared)
    }
    pub fn get(&self, source: &str) -> [f32; BARS] {
        let mut s = self.0 .0.lock().unwrap();
        if s.source != source {
            s.levels.fill(0.);
            s.source = source.to_owned();
            self.0 .1.notify_one()
        }
        s.levels
    }
}
impl Drop for Wave {
    fn drop(&mut self) {
        self.0 .0.lock().unwrap().over = true;
        self.0 .1.notify_one()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn tones(parts: &[(f32, f32)]) -> VecDeque<f32> {
        (0..N)
            .map(|i| {
                let t = i as f32 / 48000.;
                parts.iter().map(|(f, a)| a * (2. * PI * f * t).sin()).sum()
            })
            .collect()
    }
    fn settled(s: &VecDeque<f32>) -> [f32; BARS] {
        let mut b = Bars::new();
        (0..12).map(|_| b.look(s, 48000.)).last().unwrap()
    }
    /// Noise, always the same.
    fn noise() -> VecDeque<f32> {
        let mut seed = 1u32;
        (0..N)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                seed as f32 / u32::MAX as f32 - 0.5
            })
            .collect()
    }
    #[test]
    fn the_spectrum_is_what_it_is_by_definition() {
        let (sound, mut s) = (noise(), Spectrum::new());
        s.read(&sound);
        for k in [1, 2, 3, 5, 64, 100, 511, 512, 513, 777, 1000, M - 1] {
            let (mut re, mut im) = (0f64, 0f64);
            for (i, v) in sound.iter().enumerate() {
                let a = -std::f64::consts::TAU * (i * k % N) as f64 / N as f64;
                let v = *v as f64 * s.window[i] as f64;
                (re, im) = (re + v * a.cos(), im + v * a.sin())
            }
            let (is, fast) = (re.hypot(im), s.power(k).sqrt() as f64);
            assert!((is - fast).abs() < 2e-3, "{k}: {is} {fast}");
        }
    }
    #[test]
    #[ignore = "Measures, on a computer with nothing else to do"]
    fn cost_of_the_bars() {
        let (sound, mut b) = (noise(), Bars::new());
        crate::cost::time("the bars: one look at the music", 300, || { std::hint::black_box(b.look(&sound, 48000.)); });
    }
    #[test]
    fn each_bar_is_its_own_part_of_the_sound() {
        let bass = settled(&tones(&[(60., 0.3)]));
        assert!(bass[0] > 0.8 && bass[6..].iter().all(|v| *v < 0.1), "{bass:?}");
        let treble = settled(&tones(&[(9000., 0.3)]));
        assert!(treble[11] > 0.8 && treble[..8].iter().all(|v| *v < 0.1), "{treble:?}");
        assert!(few(&bass)[0] > 0.8 && few(&treble)[4] > 0.8);
    }
    #[test]
    fn differences_are_enlarged_and_silence_is_flat() {
        // 6 dB apart, which would be a fifth of the height.
        let two = settled(&tones(&[(150., 0.2), (190., 0.2), (1000., 0.02)]));
        let high = two.iter().copied().fold(0., f32::max);
        assert!(high > 0.8 && two.iter().filter(|v| **v < 0.2).count() > 4, "{two:?}");
        assert_eq!(settled(&tones(&[])), [0.; BARS]);
    }
    #[test]
    fn a_softer_moment_is_much_lower() {
        let mut b = Bars::new();
        let (loud, soft) = (tones(&[(400., 0.3)]), tones(&[(400., 0.15)]));
        let before = (0..60).map(|_| b.look(&loud, 48000.)).last().unwrap();
        let after = (0..8).map(|_| b.look(&soft, 48000.)).last().unwrap();
        let top = |l: [f32; BARS]| l.iter().copied().fold(0., f32::max);
        // Half the amplitude, 6 dB.
        assert!(top(before) > 0.95 && top(after) < 0.45, "{} {}", top(before), top(after));
    }
    #[test]
    fn quiet_songs_fill_the_space_too() {
        let quiet = settled(&tones(&[(400., 0.01)]));
        assert!(quiet.iter().copied().fold(0., f32::max) > 0.8, "{quiet:?}");
    }
    #[test]
    fn apps_are_recognised() {
        assert!(matches("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify", "Spotify"));
        assert!(!matches("Music", "System sounds"));
        assert!(!matches("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify", "Music"));
        assert!(matches("Microsoft.MicrosoftEdge_8wekyb3d8bbwe!MicrosoftEdge", "msedge"));
        assert!(matches(r"C:\Music\foobar2000.exe", "foobar2000"));
    }
    #[test]
    #[ignore = "Listens to the Windows output for a moment without playing anything"]
    fn live_output() {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
            {
                let (device, id) = output("Spotify").unwrap();
                let mut tap = Tap::open(&device, id).unwrap();
                let mut bars = Bars::new();
                let (mut low, mut high) = ([1f32; BARS], [0f32; BARS]);
                let (meter, mut loud): (IAudioMeterInformation, _) = (device.Activate(CLSCTX_ALL, None).unwrap(), [0f32; 2]);
                for i in 0..70 {
                    thread::sleep(STEP);
                    tap.pump().unwrap();
                    let l = bars.look(&tap.samples, tap.rate);
                    // Windows measures before the volume. With both sides of the sound in one it can only be softer here.
                    loud = [loud[0].max(meter.GetPeakValue().unwrap()), tap.samples.iter().fold(loud[1], |m, v| m.max(v.abs()))];
                    assert!(l.iter().all(|v| (0. ..=1.).contains(v)));
                    if i > 10 {
                        for k in 0..BARS {
                            low[k] = low[k].min(l[k]);
                            high[k] = high[k].max(l[k])
                        }
                    }
                }
                println!("{} Hz, {} channels, {} bits", tap.rate, tap.channels, tap.bits);
                println!("lowest  {low:.2?}\nhighest {high:.2?}");
                println!("raised {:.1} times; loudest {:.3} here, {:.3} by Windows", tap.gain(), loud[1], loud[0]);
                crate::cost::time("asking for the volume", 100, || { std::hint::black_box(tap.gain()); });
                // The meter tells of every third moment only. A wrong idea of the volume would be off by far more.
                assert!(loud[1] < loud[0] * 4. + 0.01 && loud[1] > loud[0] / 20. - 0.01, "{loud:?}");
            }
            CoUninitialize();
        }
    }
}