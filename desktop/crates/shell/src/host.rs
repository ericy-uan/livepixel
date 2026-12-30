//! Host policy for the companion. No external installer, updater or separate startup entry.
use livepixel_core::config::{Agents, Clock, Config, Count, Edge, Hide, Element, Theme};
use livepixel_platform::{util,wins};
use std::path::PathBuf;
use windows::Win32::{Foundation::{CloseHandle,HWND},System::Threading::{OpenProcess,WaitForSingleObject,PROCESS_SYNCHRONIZE,INFINITE}};
const APPEARANCE:&str="LivePixel.settings.json";
fn local(name:&str)->PathBuf {std::env::current_exe().unwrap_or_default().with_file_name(name)}
#[path="../../../../src/options.rs"]
mod options;
use options::Prefs;

pub fn settings(){
    let _=std::process::Command::new(local("LivePixelSettings.exe")).spawn();
}
pub fn watch_owner(){
    let Ok(s)=std::env::var("LIVEPIXEL_OWNER") else{return};
    let Ok(pid)=s.parse::<u32>() else{return};
    std::thread::spawn(move ||{
        unsafe {
            if let Ok(h)=OpenProcess(PROCESS_SYNCHRONIZE,false,pid) {
                WaitForSingleObject(h,INFINITE);
                let _=CloseHandle(h);
            }
        }
        // The owner can exit during initial window creation.
        for _ in 0..120 {
            if crate::win::call(crate::win::Call::Quit).is_some(){break}
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    });
}
pub fn excluded(c:&Config,what:&str)->bool{
    if !c.bar.exceptions.iter().any(|(scope,_)| scope==what||scope=="all"){return false}
    let pid=wins::pid(HWND(wins::foreground() as *mut _));
    util::process_path(pid).is_some_and(|path|options::blocked(&c.bar.exceptions,what,&path))
}
fn list(v:&[String])->Vec<String>{
    v.iter().map(|s|s.strip_prefix("shell:AppsFolder\\").unwrap_or(s).to_owned()).collect()
}
pub fn configure(c:&mut Config){
    apply(c,&Prefs::load());
}
fn apply(c:&mut Config,p:&Prefs){
    use Element::*;
    let g=&mut c.general;
    g.welcomed=true;
    g.replace_taskbar=true;
    g.win_key=p.win_key;
    g.alt_tab=p.alt_tab;
    g.media_keys=false;
    g.clips_key=p.bar_clipboard;
    g.updates=false;
    g.clock=Clock::H24;
    c.look.tint=p.opacity as f32/100.;
    c.look.accent="#eeeeee".into();
    // Designed dark; the theme of Windows does not change it.
    c.look.theme=Theme::Dark;
    c.look.album_colour=false;
    c.games.step_aside=false;
    c.home.notifications=false;
    c.alerts.in_pill=false;
    c.alerts.agents=Agents::Off;
    c.alerts.shots=false;
    c.alerts.codes=false;
    c.feeds.clipboard=p.bar_clipboard;
    c.feeds.calendars.clear();
    c.feeds.github.clear();
    c.ai.t3=false;
    c.ai.claude=p.bar_claude;
    c.ai.codex=p.bar_ai;
    c.ai.count=Count::Left;
    c.ai.sources.clear();
    c.ai.warn=false;
    c.search.files=false;
    c.search.recent=false;
    c.search.all_apps=!p.search_first;
    c.weather.town=None;
    let b=&mut c.bar;
    b.edge=Edge::Bottom;
    b.hide=Hide::Never;
    b.all_screens=p.all_monitors;
    b.reserve_space=p.reserve_space;
    b.magnify=p.magnify;
    b.floating_panels=p.floating_panels;
    b.scale=p.bar_scale as f32/100.;
    b.gap=p.bar_gap as f32/b.scale;
    b.hide_fullscreen=p.hide_fullscreen;
    b.action_centre=p.action_centre;
    b.notification_button=p.notification_button;
    b.screen_time=p.screen_time;
    b.search_first=p.search_first;
    b.ip_weather=p.weather;
    b.compact=p.bar_layout=="compact";
    b.exceptions=p.exclusions.clone();
    b.blocked=if p.block_shortcuts{blocked(&p.blocked_keys,&own_shortcuts())}else{vec![]};
    b.ask=p.ask_ai;
    b.ask_model=p.ai_model.clone();
    b.ask_web=p.ai_web;
    b.order=if b.compact {vec![Pill, Apps, Status]} else {
        p.elements.iter().filter_map(|s|match s.as_str(){
            "disk"=>Some(Disk),"cpu"=>Some(Cpu),"gpu"=>Some(Gpu),"memory"=>Some(Memory),"network"=>Some(Network),
            "status"=>Some(Status),"apps"=>Some(Apps),"pill"=>Some(Pill),"tray"=>Some(Tray),
            "show-desktop"=>Some(ShowDesktop),"wallpaper"=>Some(Wallpaper),_=>None
        }).collect()
    };
    for (on,item) in [(p.bar_ai||p.bar_claude,Ai),(p.screen_time,ScreenTime)] {
        if on{let at=b.order.iter().position(|i|*i==ShowDesktop).unwrap_or(b.order.len());b.order.insert(at,item);}
    }
    if p.custom_pins{b.pins=Some(list(&p.pinned));}
    b.start_pins=p.custom_favourites.then(||list(&p.favourites));
    c.repair();
}
/// The keys behind the names in the settings, without those that LivePixel answers itself.
fn blocked(names:&[String],own:&[u16])->Vec<u16>{
    let mut out=vec![];
    for name in names {
        match name.as_str() {
            "1-9"=>out.extend(0x31..=0x39),
            "Tab"=>out.push(0x09),
            "Space"=>out.push(0x20),
            "Arrows"=>out.extend(0x25..=0x28),
            "Home"=>out.push(0x24),
            "Pause"=>out.push(0x13),
            "Comma"=>out.push(0xBC),
            // The emoji panel answers to the semicolon too.
            "Period"=>out.extend([0xBE,0xBA]),
            s if s.len()==1 => out.push(s.as_bytes()[0] as u16),
            _=>{}
        }
    }
    out.retain(|k|!own.contains(k));
    out
}
/// Shortcuts such as Win+J in the list of LivePixel. Registered ones never arrive if the hook keeps them.
fn own_shortcuts()->Vec<u16>{
    let text=std::fs::read_to_string(local("LivePixel.shortcuts.txt")).unwrap_or_default();
    text.lines().filter(|l|!l.trim_start().starts_with('#')).filter_map(|l|{
        let (keys,_)=l.split_once('=')?;
        let keys=keys.trim().to_ascii_uppercase();
        let last=keys.strip_prefix("WIN+")?;
        (last.len()==1).then(||last.as_bytes()[0] as u16)
    }).collect()
}

/// The timer that the dynamic island and the bar share. Times are Unix milliseconds.
#[derive(Clone,Debug,PartialEq,serde::Serialize,serde::Deserialize)]
pub struct Kept {
    pub total:i64,
    pub ends:i64,
    pub paused:Option<i64>,
    #[serde(default)]
    pub focus:bool,
}
const TIMER:&str="LivePixel.timer.json";
pub fn unix()->i64{
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as i64
}
/// `None` when nobody has written one yet; the inner `None` when there is no timer.
pub fn read_timer()->Option<Option<Kept>>{
    let kept=serde_json::from_slice::<Option<Kept>>(&std::fs::read(local(TIMER)).ok()?).ok()?;
    Some(kept.filter(|k|k.paused.is_some()||k.ends>unix()))
}
pub fn write_timer(t:Option<Kept>){
    if std::env::var_os("LIVEPIXEL_BAR_TEST").is_some(){return}
    let Ok(bytes)=serde_json::to_vec(&t) else{return};
    if livepixel_core::store::write_atomic(&local(TIMER),&bytes).is_err(){return}
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{FindWindowW,PostMessageW,WM_APP};
        use windows::Win32::Foundation::{LPARAM,WPARAM};
        if let Ok(h)=FindWindowW(windows::core::w!("LivePixel.Overlay.1"),None) {
            let _=PostMessageW(Some(h),WM_APP+9,WPARAM(0),LPARAM(0));
        }
    }
}
/// Whether the dynamic island is on any screen. Its other windows of this class have no size worth seeing.
pub fn visible()->bool{
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW,IsWindowVisible};
    let mut last=None;
    unsafe {
        while let Ok(h)=FindWindowExW(None,last,windows::core::w!("LivePixel.Overlay.1"),None) {
            if IsWindowVisible(h).as_bool(){return true}
            last=Some(h);
        }
    }
    false
}
/// Keep context-menu pinning and the graphical editor in sync. Do not touch any other field.
pub fn save_pins(c:&Config){
    if std::env::var_os("LIVEPIXEL_BAR_TEST").is_some(){return}
    // A file that cannot be read now must not be replaced by default settings.
    let old=std::fs::read(local(APPEARANCE));
    let mut p=match &old {
        Ok(b)=>match serde_json::from_slice::<Prefs>(b){Ok(p)=>p.normalized(),Err(_)=>return},
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Prefs::default(),
        Err(_)=>return
    };
    p.custom_pins=c.bar.pins.is_some();
    p.pinned=c.bar.pins.clone().unwrap_or_default();
    p.custom_favourites=c.bar.start_pins.is_some();
    p.favourites=c.bar.start_pins.clone().unwrap_or_default();
    if let Ok(value)=serde_json::to_vec_pretty(&p){
        let _=livepixel_core::store::write_atomic(&local(APPEARANCE),&value);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_of_keys(){
        let all=options::BLOCKABLE.map(str::to_string);
        assert_eq!(blocked(&all,&[]).len(),25+9+1+1+4+1+2+1+1);
        assert_eq!(blocked(&["J".into(),"Q".into()],&[0x4A]),[0x51]);
        let mut c=Config::default();
        apply(&mut c,&Prefs::default());
        assert!(c.bar.blocked.is_empty() && c.bar.ask);
        apply(&mut c,&Prefs{block_shortcuts:true,..Prefs::default()});
        assert!(c.bar.blocked.contains(&0x51) && !c.bar.blocked.contains(&0x45));
    }
    #[test]
    fn default_privacy_and_layout(){
        let mut c=Config::default();
        apply(&mut c,&Prefs::default());
        assert!(!c.feeds.clipboard && !c.bar.screen_time && !c.reads_notifications());
        assert!(!c.general.updates && !c.ai.codex && !c.ai.claude && !c.ai.t3);
        assert!(c.bar.all_screens && c.general.alt_tab && c.bar.action_centre && c.bar.reserve_space && c.bar.search_first && c.bar.hide_fullscreen);
        assert_eq!(c.bar.gap,10.);
        assert_eq!(c.bar.order,vec![Element::Network,Element::Disk,Element::Memory,Element::Gpu,Element::Cpu,Element::Status,Element::Pill,Element::Apps]);
        assert!(c.look.theme==Theme::Dark);
        apply(&mut c,&Prefs{bar_claude:true,..Prefs::default()});
        assert!(c.ai.claude && !c.ai.codex && c.bar.order.contains(&Element::Ai));
        let p=Prefs{bar_layout:"compact".into(),custom_favourites:true,favourites:vec!["shell:AppsFolder\\app1".into()],..Prefs::default()};
        apply(&mut c,&p);
        assert_eq!(c.bar.order,vec![Element::Pill,Element::Apps,Element::Status]);
        assert_eq!(c.bar.start_pins,Some(vec!["app1".into()]));
    }
}
