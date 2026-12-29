//! Start and search are one panel: typing turns the first into the second.
use crate::state::*;
use crate::ui::*;
use livepixel_core::i18n::tr;
use livepixel_core::{rect, Rect};

const PAD: f32 = 18.0;
const COLS: usize = 6;
const TILE: f32 = 92.0;
pub const ROWS: usize = 7;
const ROW: f32 = 50.0;
/// The card next to the results: its picture, names and button, and a line for everything else that can be done.
const CARD: f32 = 198.0;
const LINE: f32 = 34.0;

/// What is pinned in Start: the user's choice, or else the taskbar's pins.
pub fn pinned(st: &State) -> Vec<String> {
    match &st.cfg.bar.start_pins {
        Some(p) => p.clone(),
        None if st.cfg.bar.search_first => st.pins().iter().take(COLS).cloned().collect(),
        None => st.pins().to_vec(),
    }
}
/// The apps listed below the pins.
fn listed(st: &State) -> &[livepixel_platform::apps::App] {
    if st.cfg.search.all_apps {
        &st.apps
    } else {
        &[]
    }
}
pub fn can_ask(st: &State) -> bool {
    st.cfg.bar.ask && !st.draft(Field::Search).trim().is_empty()
}
/// Long enough to mean something, and wanted.
pub fn worth_asking(st: &State) -> bool {
    let q = st.draft(Field::Search).trim();
    can_ask(st) && (!q.is_ascii() || q.len() >= 2)
}
fn searching(st: &State) -> bool {
    !st.draft(Field::Search).trim().is_empty()
}

pub fn size(st: &State, ctx: Ctx) -> (f32, f32) {
    if st.chat.open {
        return (640.0, 520.0f32.min(ctx.h - 24.0));
    }
    if searching(st) {
        let list = (st.results.len().min(ROWS) as f32 * ROW).max(CARD + 3.0 * LINE);
        // Enough for any of them, so that it stays as it is while going through the list.
        let list = st.results.iter().take(ROWS).map(|h| CARD + h.more.len() as f32 * LINE).fold(list, f32::max);
        return (800.0f32.min(ctx.w - 24.0), PAD + 48.0 + 12.0 + list + 12.0 + 20.0 + PAD);
    }
    let pins = pinned(st).len().div_ceil(COLS).clamp(1, 3) as f32;
    let recent = if st.cfg.search.recent { st.recent.len().min(6).div_ceil(2) as f32 } else { 0.0 };
    // Pins, recent files and the beginning of all apps, so that it is clear there is more below.
    let apps = if listed(st).is_empty() { 0.0 } else { 34.0 + 2.4 * TILE };
    let list = 30.0 + pins * TILE + if recent > 0.0 { 34.0 + recent * 48.0 } else { 0.0 } + apps;
    (640.0, (PAD + 48.0 + 12.0 + list + 10.0 + 40.0 + PAD).min(ctx.h - 24.0))
}

pub fn draw(ui: &mut Ui) {
    let (st, c) = (ui.st, ui.c);
    let mut a = ui.p.area().inset(PAD, PAD);
    let top = a.cut_top(48.0);
    let hint = if st.chat.open { "Ask a follow-up" } else if st.cfg.bar.ask { "Search apps and settings, or ask anything" } else { "Search apps and Windows settings" };
    ui.field(top, Field::Search, hint, Some(if st.chat.open { g::EDIT } else { g::SEARCH }), 15.0);
    a.cut_top(12.0);
    if st.chat.open {
        return conversation(ui, a);
    }
    if searching(st) {
        return results(ui, a);
    }
    let mut foot = a.cut_bottom(40.0);
    a.cut_bottom(10.0);
    let list = 30.0
        + pinned(st).len().div_ceil(COLS).max(1) as f32 * TILE
        + if recent(st) > 0 { 34.0 + recent(st).div_ceil(2) as f32 * 48.0 } else { 0.0 }
        + if listed(st).is_empty() { 0.0 } else { 34.0 + listed(st).len().div_ceil(COLS) as f32 * TILE };
    ui.out.body = Some((a, list));

    let me = foot.cut_left(260.0);
    let pic = rect(me.x, me.cy() - 15.0, 30.0, 30.0);
    ui.p.fill(pic, 15.0, c.accent);
    let name = if st.user.is_empty() { &st.cfg.general.name } else { &st.user };
    let initial: String = name.chars().next().unwrap_or('S').to_uppercase().collect();
    ui.center(&initial, pic, 13.5, 600, c.on_accent);
    ui.text(name, rect(pic.right() + 10.0, me.y, me.w - 40.0, me.h), 13.0, 600, c.text);
    ui.spot(me.inset(-4.0, 1.0), tr("Account settings"), 16.0, Act::Url("ms-settings:yourinfo".into()));
    if st.cfg.bar.ask && !st.chat.exchanges.is_empty() {
        let r = foot.cut_right(172.0);
        ui.button(r.center(164.0, 34.0), None, "Last conversation", Kind::Quiet, Act::Chat(true));
    }
    for (gl, l, act) in [
        // Behind a menu, so that no single click turns the computer off.
        (g::POWER, tr("Power"), Act::Open(What::Menu(Menu::Power))),
        (g::LOCK, tr("Lock"), Act::Session(Session::Lock)),

    ] {
        let b = foot.cut_right(40.0);
        ui.icon_button(b.center(36.0, 36.0), gl, l, act).tip = Some(l.into());
    }
}
fn recent(st: &State) -> usize {
    if st.cfg.search.recent {
        st.recent.len().min(6)
    } else {
        0
    }
}

fn tile(ui: &mut Ui, r: Rect, id: &str) {
    let name = ui.st.app_name(id);
    let q = r.inset(4.0, 3.0);
    ui.spot(q, &name, 16.0, Act::Launch(id.into())).alt = Act::Open(What::Menu(Menu::StartApp(id.into())));
    let key = ui.st.cfg.bar.icons.get(id).map_or(id, |s| s.as_str());
    ui.picture(&IconRef::App(key.into()), rect(q.cx() - 20.0, q.y + 12.0, 40.0, 40.0));
    ui.center(&name, rect(q.x + 5.0, q.bottom() - 28.0, q.w - 10.0, 20.0), 12.0, 400, ui.c.text);
}

/// Questions and answers, the newest first, so that it is in sight without scrolling.
fn conversation(ui: &mut Ui, mut a: Rect) {
    let (st, c) = (ui.st, ui.c);
    let mut foot = a.cut_bottom(36.0);
    a.cut_bottom(10.0);
    let height: f32 = st.chat.exchanges.iter().enumerate().map(|(i, _)| exchange(ui, i, a.w).2 + GAP).sum();
    ui.out.body = Some((a, height.max(a.h)));
    ui.button(foot.cut_left(84.0).inset(0.0, 1.0), None, "Search", Kind::Normal, Act::Chat(false));
    foot.cut_left(8.0);
    ui.button(foot.cut_left(150.0).inset(0.0, 1.0), None, "New conversation", Kind::Quiet, Act::ChatNew);
    if st.chat.waiting.is_some() {
        ui.button(foot.cut_right(70.0).inset(0.0, 1.0), None, "Stop", Kind::Normal, Act::ChatStop);
    } else {
        ui.right("Runs on this PC. Answers can be wrong.", foot, 11.5, 400, c.faint);
    }
}
const GAP: f32 = 12.0;
/// What an exchange says now, with the heights of the question and of all of it.
fn exchange(ui: &Ui, i: usize, w: f32) -> (String, f32, f32) {
    let st = ui.st;
    let e = &st.chat.exchanges[i];
    let waiting = st.chat.waiting.is_some() && i + 1 == st.chat.exchanges.len();
    let mut said = crate::ask::shown(&e.answer);
    if let Some(why) = &e.failed {
        said = if said.is_empty() { why.clone() } else { format!("{said}\n\n{why}") };
    } else if said.is_empty() {
        said = if waiting { "Thinking…" } else { "Stopped." }.into();
    }
    let q = ui.p.height(&e.question, 13.0, 600, w - 72.0).ceil();
    let h = 14.0 + q + 7.0 + ui.p.height(&said, 14.0, 400, w - 32.0).ceil() + 15.0;
    (said, q, h)
}
fn talk(ui: &mut Ui) {
    let (st, c) = (ui.st, ui.c);
    let area = ui.p.area();
    let mut y = area.y;
    for i in (0..st.chat.exchanges.len()).rev() {
        let (said, q, h) = exchange(ui, i, area.w);
        let r = rect(area.x, y, area.w, h);
        y += h + GAP;
        ui.card(r);
        let e = &st.chat.exchanges[i];
        let style = livepixel_compose::TextStyle { size: 13.0, weight: 600, align: livepixel_compose::Align::Left, color: c.dim, wrap: true };
        ui.p.text(&e.question, rect(r.x + 16.0, r.y + 14.0, r.w - 72.0, q + 1.0), style);
        let bad = e.failed.is_some() && e.answer.is_empty();
        ui.para(&said, rect(r.x + 16.0, r.y + 14.0 + q + 7.0, r.w - 32.0, 4000.0), 14.0, if bad { c.warn } else { c.text });
        if !crate::ask::shown(&e.answer).is_empty() {
            ui.icon_button(rect(r.right() - 42.0, r.y + 8.0, 30.0, 30.0), g::COPY, "Copy answer", Act::Copy(crate::ask::shown(&e.answer)));
        }
    }
}

pub fn body(ui: &mut Ui) {
    if ui.st.chat.open {
        return talk(ui);
    }
    let (st, c) = (ui.st, ui.c);
    let mut a = ui.p.area();
    ui.text("Favourites", a.cut_top(30.0).inset(6.0, 0.0), 13.0, 600, c.dim);
    let pins = pinned(st);
    if pins.is_empty() {
        ui.text(tr("Right-click an app to pin it here"), a.cut_top(TILE).inset(6.0, 0.0), 13.0, 400, c.faint);
    }
    for row in pins.chunks(COLS) {
        for (id, r) in row.iter().zip(a.cut_top(TILE).columns(COLS, 0.0)) {
            tile(ui, r, id);
        }
    }
    if recent(st) > 0 {
        ui.text(tr("Recent"), a.cut_top(34.0).inset(6.0, 0.0), 13.0, 600, c.dim);
        for row in st.recent[..recent(st)].chunks(2) {
            for ((name, path), mut r) in row.iter().zip(a.cut_top(48.0).columns(2, 6.0)) {
                r = r.inset(2.0, 2.0);
                ui.spot(r, name, 12.0, Act::Url(path.clone())).alt = Act::Open(What::Menu(Menu::File(path.clone())));
                r.cut_left(8.0);
                ui.picture(&IconRef::File(path.clone()), r.cut_left(28.0).center(26.0, 26.0));
                r.cut_left(10.0);
                ui.text(name, r, 12.5, 400, c.text);
            }
        }
    }
    // The list takes a moment after the start.
    if !listed(st).is_empty() {
        ui.text(tr("All apps"), a.cut_top(34.0).inset(6.0, 0.0), 13.0, 600, c.dim);
    }
    for row in listed(st).chunks(COLS) {
        for (app, r) in row.iter().zip(a.cut_top(TILE).columns(COLS, 0.0)) {
            tile(ui, r, &app.id);
        }
    }
}

fn results(ui: &mut Ui, mut a: Rect) {
    let (st, c) = (ui.st, ui.c);
    if st.results.is_empty() {
        if can_ask(st) {
            let mut prompt = a.center(a.w, 68.0);
            ui.button(prompt.cut_top(36.0).center(176.0, 36.0), None, "Ask on this PC", Kind::Normal, Act::AskStart);
            let hint = if worth_asking(st) { "Press Enter or pause for an answer" } else { "Press Enter for an answer" };
            ui.center(hint, prompt, 12.0, 400, c.dim);
        } else {
            ui.empty(a, g::SEARCH, tr("Nothing found"), st.draft(Field::Search));
        }
        return;
    }
    let mut foot = a.cut_bottom(20.0);
    for (key, what) in [("Enter", tr("Open")), ("Ctrl + Enter", tr("As administrator")), ("↑ ↓", tr("Choose")), ("Esc", tr("Close"))] {
        let w = ui.p.measure(key, 11.0, 600) + 12.0;
        let k = foot.cut_left(w);
        ui.p.fill(k, 6.0, c.track);
        ui.center(key, k, 11.0, 600, c.dim);
        foot.cut_left(7.0);
        let w = ui.p.measure(what, 11.5, 400) + 18.0;
        ui.text(what, foot.cut_left(w), 11.5, 400, c.faint);
    }
    a.cut_bottom(12.0);
    let mut side = a.cut_right(a.w * 0.4);
    a.cut_right(14.0);
    for (i, h) in st.results.iter().take(ROWS).enumerate() {
        let r = a.cut_top(ROW);
        let q = r.inset(0.0, 1.5);
        if i == st.selected {
            ui.out.ring = Some((q, 13.0));
        }
        let s = ui.spot(q, &format!("{}. {}", h.title, h.kind), 13.0, Act::Result(i));
        s.role = Role::Radio(i == st.selected);
        s.alt = match (&h.act, &h.icon) {
            (Act::Launch(id), _) => Act::Open(What::Menu(Menu::StartApp(id.clone()))),
            (_, IconRef::File(p)) => Act::Open(What::Menu(Menu::File(p.clone()))),
            _ => Act::None,
        };
        let mut r = q.inset(10.0, 0.0);
        ui.picture(&h.icon, r.cut_left(30.0).center(28.0, 28.0));
        r.cut_left(12.0);
        let w = ui.p.measure(h.kind, 11.5, 400) + 4.0;
        ui.right(h.kind, r.cut_right(w), 11.5, 400, c.faint);
        r.cut_right(8.0);
        if h.sub.is_empty() {
            ui.text(&h.title, r, 13.5, 600, c.text);
        } else {
            ui.text(&h.title, rect(r.x, r.y + 5.0, r.w, 20.0), 13.5, 600, c.text);
            ui.text(&h.sub, rect(r.x, r.y + 24.0, r.w, 17.0), 11.5, 400, c.dim);
        }
    }
    let Some(h) = st.results.get(st.selected) else { return };
    ui.card(side);
    side = side.inset(14.0, 16.0);
    let file = matches!(h.icon, IconRef::File(_));
    let pic = side.cut_top(if file { 76.0 } else { 62.0 });
    match &h.icon {
        IconRef::File(p) => ui.picture(&IconRef::File(format!("preview:{p}")), pic.center(110.0, 72.0)),
        i => ui.picture(i, pic.center(58.0, 58.0)),
    }
    side.cut_top(10.0);
    ui.center(&h.title, side.cut_top(24.0), 16.0, 600, c.text);
    ui.center(if h.sub.is_empty() { h.kind } else { &h.sub }, side.cut_top(20.0), 12.0, 400, c.dim);
    side.cut_top(12.0);
    ui.button(side.cut_top(36.0), None, tr("Open"), Kind::Primary, Act::Result(st.selected));
    for (gl, l, act) in &h.more {
        if side.h < LINE {
            break;
        }
        side.cut_top(2.0);
        let mut r = side.cut_top(32.0);
        let bad = *gl == g::DELETE;
        ui.spot(r, l, 10.0, act.clone());
        r.cut_left(10.0);
        ui.p.icon(*gl, r.cut_left(18.0), 14.0, if bad { c.bad } else { c.dim });
        r.cut_left(10.0);
        ui.text(l, r, 13.0, 400, if bad { c.bad } else { c.text });
    }
}
