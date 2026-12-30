//! The marks of the AI services. That of Codex comes along, others are taken from their own apps on this computer.
use crate::state::State;
use crate::ui::{letter, Ui};
use livepixel_compose::Bitmap;
use livepixel_core::Rect;
use livepixel_platform::{apps::App, image};

const CODEX_MARK: &str = "livepixel:embedded/codex.png";

/// Known by id first: the Codex app calls itself ChatGPT.
fn find<'a>(apps: &'a [App], maker: &str) -> Option<&'a App> {
    if maker.is_empty() {
        return None;
    }
    let maker = maker.to_lowercase();
    let by_id = |a: &App| {
        let id = a.id.to_lowercase();
        match maker.as_str() {
            "codex" => id.starts_with("openai.codex"),
            "claude" => id.contains("anthropicclaude") || id.starts_with("claude_"),
            _ => false,
        }
    };
    apps.iter()
        .find(|a| by_id(a))
        .or_else(|| apps.iter().find(|a| a.name.to_lowercase() == maker))
        .or_else(|| apps.iter().find(|a| a.name.to_lowercase().starts_with(&maker)))
}

/// The app of an AI service, if it is installed.
pub fn app_id(st: &State, maker: &str) -> Option<String> {
    find(&st.apps, maker).map(|a| a.id.clone())
}

/// Its mark, or a letter when there is none.
pub fn logo(ui: &Ui, maker: &str, r: Rect) {
    if !ui.p.sees(r) {
        return;
    }
    if maker.eq_ignore_ascii_case("codex") {
        // These bitmaps retain a graphics device after painting. Keep the
        // embedded mark in the same lifetime as all other shell pictures.
        let mut icons = ui.st.icons.borrow_mut();
        let mark = icons.entry(CODEX_MARK.into()).or_insert_with(|| {
            image::decode(include_bytes!("../../../../src/codex.png"), 0)
                .ok().map(|p| Bitmap::new(p.w, p.h, p.bgra))
        });
        return match mark.as_ref() {
            Some(b) => ui.p.image_fit(b, r, 1.0),
            None => ui.p.icon('\u{e99a}', r, r.w / 1.16, ui.c.text),
        };
    }
    // Asking for a missing icon also has it loaded.
    match app_id(ui.st, maker).and_then(|id| ui.st.icon(&id)) {
        Some(b) => ui.p.image_fit(&b, r, 1.0),
        None => letter(ui.p, &ui.c, maker, r),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLAUDE: &str = "com.squirrel.AnthropicClaude.claude";
    const CODEX: &str = "OpenAI.Codex_2p2nqsd0c76g0!App";

    fn app(name: &str, id: &str) -> App {
        App { name: name.into(), id: id.into(), ..Default::default() }
    }

    fn id<'a>(apps: &'a [App], maker: &str) -> Option<&'a str> {
        find(apps, maker).map(|a| a.id.as_str())
    }

    #[test]
    fn the_apps_of_the_services_are_found_by_id() {
        let apps = [app("Claude Code URL Handler", "handler"), app("ChatGPT", CODEX), app("Claude", CLAUDE)];
        assert_eq!(id(&apps, "Claude"), Some(CLAUDE));
        assert_eq!(id(&apps, "Codex"), Some(CODEX));
        // Another publisher hash and suffix, and the Claude of the Store.
        let apps = [app("ChatGPT", "openai.codex_abc123!Other"), app("Claude", "Claude_pzs8sxrjxfjjc!Claude")];
        assert_eq!(id(&apps, "codex"), Some("openai.codex_abc123!Other"));
        assert_eq!(id(&apps, "Claude"), Some("Claude_pzs8sxrjxfjjc!Claude"));
    }

    #[test]
    fn others_are_found_by_name() {
        let apps = [app("Cursor Helper", "helper"), app("cursor", "cursor.id"), app("Zed Preview", "zed")];
        assert_eq!(id(&apps, "Cursor"), Some("cursor.id"));
        assert_eq!(id(&apps, "Zed"), Some("zed"));
        assert_eq!(id(&apps, "Gemini"), None);
        assert_eq!(id(&apps, "Ünïcode"), None);
        assert_eq!(id(&apps, ""), None);
    }

    #[test]
    fn nothing_installed_finds_nothing() {
        assert_eq!(id(&[], "Claude"), None);
        assert_eq!(id(&[], "Codex"), None);
    }
}
