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

/// Small enough to see what the assistant does.
const ACTING: (f32, f32) = (470.0, 300.0);
/// A conversation with bubbles. While the assistant works, only its task is shown.
fn threaded(st: &State) -> bool {
    st.chat.open && !st.acting && st.chat.exchanges.len() > 1
}
fn in_view(st: &State) -> std::ops::Range<usize> {
    let n = st.chat.exchanges.len();
    if st.acting { n.saturating_sub(1)..n } else { 0..n }
}

pub fn size(st: &State, ctx: Ctx) -> (f32, f32) {
    if st.acting {
        return (ACTING.0.min(ctx.w - 24.0), ACTING.1.min(ctx.h - 24.0));
    }
    if st.chat.open {
        let (width, height): (f32, f32) = if st.chat.exchanges.len() > 1 { (704.0, 570.0) } else { (640.0, 370.0) };
        return (width.min(ctx.w - 24.0), height.min(ctx.h - 24.0));
    }
    if searching(st) {
        if st.results.is_empty() && can_ask(st) {
            // Keep the search field aligned with the first reply. Do not reserve
            // room for an app list once the launcher has no matches.
            return (640.0f32.min(ctx.w - 24.0), 164.0f32.min(ctx.h - 24.0));
        }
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

/// Preserve the desktop hue, but protect text even over a white document or
/// black wallpaper at the lowest glass opacity. Only the expanded Start page
/// gets this treatment. The island and taskbar keep their own opacity.
fn readable(ui: &mut Ui) {
    use livepixel_core::color::Color;
    let ink = if ui.c.dark { Color::WHITE } else { Color::BLACK };
    ui.c.dim = ink.alpha(0.88);
    ui.c.faint = ink.alpha(0.76);
    if ui.c.dark {
        ui.c.raised = Color::WHITE.alpha(0.11);
    }
}
pub fn draw(ui: &mut Ui) {
    readable(ui);
    let (st, c) = (ui.st, ui.c);
    let area = ui.p.area();
    let minimum = if c.dark { 0.57 } else { 0.52 };
    let extra = ((minimum - c.tint.0.a) / (1.0 - c.tint.0.a)).clamp(0.0, 1.0);
    if extra > 0.0 {
        let shade = if c.dark { livepixel_core::color::Color::BLACK } else { livepixel_core::color::Color::WHITE };
        ui.p.fill(area, super::radius(&What::Start, area.h), shade.alpha(extra));
    }
    let mut a = area.inset(PAD, PAD);
    if st.acting {
        return conversation(ui, a, false);
    }
    let threaded = threaded(st);
    let mut field = if threaded { a.cut_bottom(48.0) } else { a.cut_top(48.0) };
    let hint = if st.chat.open { "Ask a follow-up" } else if st.cfg.bar.ask { "Search apps and settings, or ask anything" } else { "Search apps and Windows settings" };
    if st.chat.open {
        ui.icon_button(field.cut_right(44.0).inset(0.0, 2.0), g::UP, "Send follow-up", Act::AskStart);
        field.cut_right(6.0);
    }
    ui.field(field, Field::Search, hint, Some(if st.chat.open { g::EDIT } else { g::SEARCH }), 15.0);
    if threaded { a.cut_bottom(12.0); } else { a.cut_top(12.0); }
    if st.chat.open {
        return conversation(ui, a, threaded);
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

/// Keep a single reply compact. The first follow-up grows the same glass into a thread.
fn conversation(ui: &mut Ui, mut a: Rect, threaded: bool) {
    let (st, c) = (ui.st, ui.c);
    let mut controls = if threaded { a.cut_top(34.0) } else { a.cut_bottom(34.0) };
    if threaded {
        a.cut_top(12.0);
    } else {
        a.cut_bottom(10.0);
    }
    if !st.chat.works() {
        ui.button(controls.cut_left(98.0), Some(g::BACK), "Search", Kind::Normal, Act::SearchAgain);
        controls.cut_left(10.0);
    }
    if st.chat.waiting.is_some() {
        let stop = ui.button(controls.cut_right(72.0), None, "Stop", Kind::Normal, Act::ChatStop);
        if let Some(turn) = st.chat.exchanges.last() {
            stop.detail = st.chat.loading.map(loading_label).unwrap_or_else(|| turn.timing.label(true));
        }
    } else if !st.acting {
        ui.button(controls.cut_right(108.0), Some(g::ADD), "New chat", Kind::Normal, Act::ChatNew);
    }
    let model = st.chat.exchanges.last().map(|e| &e.model).filter(|m| !m.is_empty()).unwrap_or(&st.cfg.bar.ask_model);
    let before = st.chat.exchanges.last().map(|e| e.question.as_str());
    let ready = st.cfg.bar.ask_web && crate::ask::context::needs_web(st.draft(Field::Search), before);
    let label = if st.chat.works() { "Working   ·   Esc stops".to_owned() }
        else if ready { "Will check live sources".to_string() }
        else if model.is_empty() { "On this PC".to_owned() }
        else { format!("{model}   ·   On this PC") };
    ui.center(&label, controls.inset(6.0, 0.0), 12.0, 500, c.dim);
    let height = in_view(st).map(|i| exchange(ui, i, a.w, threaded).height + GAP).sum::<f32>();
    ui.out.body = Some((a, height.max(a.h)));
}
const GAP: f32 = 12.0;
const INSET: f32 = 15.0;
fn loading_label(percent: u8) -> String {
    if percent == 0 { "Loading model   ·   0%".into() }
    else { format!("Loading model   ·   ≈{percent}%") }
}
/// An answer. Steps of the assistant get an icon in place of the sign they are saved with. Returns the
/// height, and only measures without a colour.
fn flow(ui: &Ui, said: &str, r: Rect, color: Option<livepixel_core::color::Color>) -> f32 {
    const COLUMN: f32 = 24.0;
    let c = ui.c;
    let step = |l: &str| {
        let mark = l.chars().next()?;
        let text = l[mark.len_utf8()..].strip_prefix("  ")?;
        let (icon, col) = match mark {
            '✓' => ("check", c.text),
            '✕' => ("close", c.warn),
            '●' => ("arrow", c.text),
            '○' => ("\u{ecca}", c.faint),
            _ => return None,
        };
        Some((icon, col, text.to_string()))
    };
    let (mut y, mut words) = (0.0, String::new());
    let say = |words: &mut String, y: &mut f32| {
        let text = std::mem::take(words);
        let text = text.trim_end();
        if !text.is_empty() {
            *y += if *y > 0.0 { 8.0 } else { 0.0 };
            if let Some(color) = color {
                ui.para(text, rect(r.x, r.y + *y, r.w, r.h), 14.0, color);
            }
            *y += ui.p.height(text, 14.0, 400, r.w);
        }
    };
    for l in said.lines() {
        let Some((icon, col, text)) = step(l) else {
            if !words.is_empty() || !l.trim().is_empty() {
                words.push_str(l);
                words.push('\n');
            }
            continue;
        };
        let first = !words.trim().is_empty();
        say(&mut words, &mut y);
        y += if first { 9.0 } else if y > 0.0 { 5.0 } else { 0.0 };
        let h = ui.p.height(&text, 14.0, 400, r.w - COLUMN);
        if color.is_some() {
            let line = ui.p.height("X", 14.0, 400, r.w);
            ui.p.cool(icon, rect(r.x, r.y + y, 16.0, line), 16.0, col);
            ui.para(&text, rect(r.x + COLUMN, r.y + y, r.w - COLUMN, r.h), 14.0, if icon == "\u{ecca}" { c.dim } else { c.text });
        }
        y += h;
    }
    say(&mut words, &mut y);
    y
}
struct ExchangeLayout {
    said: String,
    question: Rect,
    reply: Rect,
    height: f32,
    waiting: bool,
}
fn exchange(ui: &Ui, i: usize, w: f32, threaded: bool) -> ExchangeLayout {
    let chat = &ui.st.chat;
    let e = &chat.exchanges[i];
    let waiting = chat.waiting.is_some() && i + 1 == chat.exchanges.len();
    let mut said = e.plan.as_ref().map_or_else(|| crate::ask::shown(&e.answer), |p| p.text());
    if let Some(why) = &e.failed {
        said = if said.is_empty() { why.clone() } else { format!("{said}\n\n{why}") };
    } else if said.is_empty() {
        said = if waiting { chat.loading.map(loading_label).unwrap_or_else(|| e.timing.label(true)) } else { "Stopped.".into() };
    }
    let limit = w - 4.0;
    let qw = if threaded { (ui.p.measure(&e.question, 14.0, 400) + 2.0 * INSET + 2.0).max(46.0).min(w * 0.76) } else { limit };
    let refs = &e.references;
    let min_width = if refs.sources.len() > 1 { 440.0 } else { 350.0 };
    let aw = if threaded { (ui.p.measure(&said, 14.0, 400) + 2.0 * INSET + 2.0).max(min_width).min(w * 0.84) } else { limit };
    let qh = ui.p.height(&e.question, 14.0, 400, qw - 2.0 * INSET).ceil() + 22.0;
    let links = if refs.sources.is_empty() && refs.note.is_empty() { 0.0 } else { 32.0 };
    let ah = flow(ui, &said, rect(0.0, 0.0, aw - 2.0 * INSET, f32::MAX), None).ceil() + 49.0 + links;
    let question = rect(w - qw - 2.0, 2.0, qw, qh);
    let reply = rect(2.0, qh + if threaded { 10.0 } else { -5.0 }, aw, ah);
    ExchangeLayout { said, question, reply, height: reply.bottom() + 2.0, waiting }
}
fn bubble(ui: &Ui, r: Rect, mine: bool) {
    let c = ui.c;
    let body = if mine { c.track.mix(c.raised, 0.6) } else { c.card };
    if c.dark {
        ui.p.fill(r, 18.0, livepixel_core::color::Color::BLACK.alpha(if mine { 0.20 } else { 0.26 }));
    }
    ui.p.fill_gradient(r, 18.0, &[(0.0, body.mix(c.rim, 0.12)), (0.62, body), (1.0, body.mix(c.rim, 0.04))], false);
    ui.p.stroke(r, 18.0, 0.75, c.line.mix(c.rim, 0.35));
}
fn talk(ui: &mut Ui) {
    let (st, c) = (ui.st, ui.c);
    let area = ui.p.area();
    let mut y = area.y;
    let threaded = threaded(st);
    for i in in_view(st) {
        let e = &st.chat.exchanges[i];
        let item = exchange(ui, i, area.w, threaded);
        let q = item.question.offset(area.x, y);
        let r = item.reply.offset(area.x, y);
        y += item.height + GAP;
        if threaded {
            bubble(ui, q, true);
            bubble(ui, r, false);
        } else {
            bubble(ui, rect(q.x, q.y, q.w, r.bottom() - q.y), false);
        }
        ui.para(&e.question, q.inset(INSET, 11.0), 14.0, if threaded { c.text } else { c.dim });
        let bad = e.failed.is_some() && e.answer.is_empty();
        flow(ui, &item.said, r.inset(INSET, 11.0), Some(if bad { c.warn } else { c.text }));
        let refs = &e.references;
        let mut sources = rect(r.x + INSET, r.bottom() - 60.0, r.w - 2.0 * INSET, 24.0);
        if !refs.note.is_empty() {
            ui.p.icon(g::GLOBE, sources.cut_left(20.0), 12.0, c.dim);
            ui.text(&refs.note, sources, 11.5, 500, c.dim);
        } else if !refs.sources.is_empty() {
            let count = refs.sources.len().min(3);
            let max = (sources.w + 6.0) / count as f32 - 6.0;
            for (index, source) in refs.sources.iter().take(count).enumerate() {
                if !crate::ask::context::safe_link(&source.url) { continue }
                let numbered;
                let name = if source.label == "Wikipedia" {
                    &source.title
                } else if refs.sources.iter().filter(|s| s.label == source.label).count() > 1 {
                    numbered = format!("{} · {}", source.label, index + 1);
                    &numbered
                } else {
                    &source.label
                };
                let width = (ui.p.measure(name, 11.0, 500) + 34.0).min(max);
                let chip = sources.cut_left(width);
                sources.cut_left(6.0);
                ui.p.fill(chip, 12.0, c.well);
                ui.p.stroke(chip, 12.0, 0.8, c.line);
                let mut label = chip.inset(8.0, 0.0);
                ui.p.icon(g::GLOBE, label.cut_left(13.0), 10.5, c.dim);
                label.cut_left(4.0);
                ui.text(name, label, 11.0, 500, c.text);
                let title = format!("{} · {}", source.label, source.title);
                let target = ui.spot(chip, &title, 12.0, Act::Url(source.url.clone()));
                target.tip = Some(title);
            }
        }
        if let Some(percent) = st.chat.loading.filter(|_| item.waiting) {
            let track = rect(r.x + INSET, r.bottom() - 21.0, r.w - 2.0 * INSET, 6.0);
            ui.p.fill(track, 3.0, c.text.alpha(0.12));
            if percent > 0 {
                let fill = rect(track.x, track.y, track.w * f32::from(percent) / 100.0, track.h);
                ui.p.fill_gradient(fill, 3.0, &[(0.0, c.text.alpha(0.5)), (1.0, c.text.alpha(0.92))], true);
            }
        } else if e.plan.is_some() {
            ui.text(&e.timing.label(false), rect(r.x + INSET, r.bottom() - 30.0, r.w - 2.0 * INSET, 22.0), 11.5, 400, c.dim);
        } else if !crate::ask::shown(&e.answer).is_empty() {
            let line = rect(r.x + INSET, r.bottom() - 30.0, r.w - 61.0, 22.0);
            ui.text(&e.timing.label(item.waiting), line, 11.5, 400, c.dim);
            ui.icon_button(rect(r.right() - 38.0, r.bottom() - 34.0, 30.0, 30.0), g::COPY, "Copy answer", Act::Copy(crate::ask::shown(&e.answer)));
        }
    }
}

pub fn body(ui: &mut Ui) {
    readable(ui);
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
            let lookup = st.cfg.bar.ask_web && crate::ask::context::needs_web(st.draft(Field::Search), None);
            let (icon, label) = if lookup { (Some(g::GLOBE), "Ask with live sources") } else { (None, "Ask on this PC") };
            ui.button(prompt.cut_top(36.0).center(198.0, 36.0), icon, label, Kind::Normal, Act::AskStart);
            let hint = if worth_asking(st) { "Sends after 1.5 s   ·   Press Enter to ask now" } else { "Press Enter for an answer" };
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
