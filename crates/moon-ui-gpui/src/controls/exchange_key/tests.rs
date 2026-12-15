//! The key must be readable to its last character, with its button beside it, however narrow the
//! column and whatever the language.

use gpui::{
    AppContext, Context, InteractiveElement, IntoElement, ParentElement, Render, Styled,
    VisualTestContext, Window, div, px, size,
};
use moon_core::config::{Language, UiThemeMode};
use moon_ui::{MoonTheme, Root};

use super::{CoreKey, exchange_key};

/// The narrowest column either page gives the key.
const COLUMN: f32 = 260.0;

/// One key block in a column of [`COLUMN`].
struct Host(CoreKey);

impl Render for Host {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            div()
                .debug_selector(|| "column".to_owned())
                .w(px(COLUMN))
                .child(exchange_key("key", &self.0, cx)),
        )
    }
}

/// Lay `key` out and return the window it stands in.
fn open(cx: &mut gpui::TestAppContext, key: CoreKey) -> VisualTestContext {
    let handle = cx.open_window(size(px(500.0), px(400.0)), |window, cx| {
        let host = cx.new(|_| Host(key));
        Root::new(host, window, cx)
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    for _ in 0..3 {
        visual.update(|window, app| {
            let _ = window.draw(app);
        });
    }
    visual
}

/// A key cut at the edge, or a button pushed out by a long word for "Copy", would leave the user
/// comparing half a key. The long key takes more height than a short one: it wraps, and nothing
/// of it is clipped away.
#[gpui::test]
fn a_long_key_wraps_beside_its_copy_button(cx: &mut gpui::TestAppContext) {
    cx.update(moon_ui::init);
    cx.update(|app| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.0),
            app,
        )
    });
    for language in Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        let at = language.code();
        let mut short = open(cx, CoreKey::Set("KEY".into()));
        let one_line = short.debug_bounds("key").expect("short key").size.height;
        let mut long = open(cx, CoreKey::Set("K".repeat(64).into()));
        let column = long.debug_bounds("column").expect("column");
        let key = long.debug_bounds("key").expect("key");
        let copy = long.debug_bounds("key-copy").expect("copy");
        assert!(key.size.height > one_line * 1.5, "the key must wrap ({at})");
        assert!(key.right() <= copy.left(), "key over its button ({at})");
        assert!(
            copy.right() <= column.right() + px(0.5),
            "button out ({at})"
        );
    }
}

/// Without a key there is nothing to copy, and the reason takes the key's place.
#[gpui::test]
fn a_missing_key_offers_no_copy(cx: &mut gpui::TestAppContext) {
    cx.update(moon_ui::init);
    let _locale = crate::test_locale::force("en");
    for key in [CoreKey::Unread, CoreKey::NotReported, CoreKey::NotSet] {
        let mut visual = open(cx, key);
        assert!(visual.debug_bounds("key").is_some());
        assert!(visual.debug_bounds("key-copy").is_none());
    }
}
