//! Exercise the real picker layout at the group window's resize floor.

use super::{LiteControl, MoonPalette, editable, popup_width, presets};
use crate::window::group_window::{GROUP_WINDOW_MIN_H, GROUP_WINDOW_MIN_W};
use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, Styled,
    Window, div, px,
};
use moon_core::config::presets::PresetId;
use std::rc::Rc;

/// A real catalogue with a long user name and every action available.
struct Probe(Entity<moon_ui::MoonInputState>);

impl Render for Probe {
    /// Reserve the same two borders and 12 px insets as the picker popover.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = [
            presets::Row {
                id: PresetId::builtin("full"),
                name: "Full".into(),
                description: "All controls".into(),
                active: false,
                edited: false,
                own: false,
            },
            presets::Row {
                id: PresetId::user("example"),
                name: "W".repeat(64),
                description: "W".repeat(160),
                active: true,
                edited: true,
                own: true,
            },
        ];
        div()
            .w(px(GROUP_WINDOW_MIN_W))
            .h(px(GROUP_WINDOW_MIN_H))
            .child(
                div()
                    .debug_selector(|| "picker".into())
                    .w(px(popup_width(GROUP_WINDOW_MIN_W, cx)))
                    .border_1()
                    .p(px(12.))
                    .child(presets::catalogue(
                        &list,
                        Some(&self.0),
                        None,
                        Rc::new(|_, _, _| {}),
                        MoonPalette::active(cx),
                        cx,
                    )),
            )
    }
}

/// A long name must not create another line or push action hitboxes beyond the window.
#[gpui::test]
fn narrow_picker_has_single_line_rows_and_disjoint_actions(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    let _locale = crate::test_locale::force("ru");
    cx.update(|app| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(
                moon_core::config::UiThemeMode::Light,
                1.,
            ),
            app,
        )
    });
    let window = cx.add_window(|w, c| Probe(c.new(|cx| moon_ui::MoonInputState::new(w, cx))));
    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    for _ in 0..3 {
        visual.update(|w, c| {
            let _ = w.draw(c);
        });
    }
    let popup = visual.debug_bounds("picker").expect("picker");
    assert!(popup.size.width <= px(GROUP_WINDOW_MIN_W));
    let a = visual.debug_bounds("preset-row-0").expect("first row");
    let b = visual.debug_bounds("preset-row-1").expect("long row");
    assert!(
        b.size.height <= a.size.height + px(2.) && b.size.height <= px(38.),
        "{a:?} {b:?}"
    );
    let actions = [
        "preset-import",
        "preset-export",
        "preset-save-as",
        "preset-reset",
        "preset-save",
        "preset-cancel",
    ];
    for (i, key) in actions.iter().enumerate() {
        let hit = visual.debug_bounds(key).expect("action");
        assert!(
            hit.size.width > px(0.) && hit.left() >= popup.left() && hit.right() <= popup.right(),
            "{key} {hit:?} {popup:?}"
        );
        for other in &actions[..i] {
            let prev = visual.debug_bounds(other).expect("earlier action");
            assert!(
                hit.left() >= prev.right()
                    || prev.left() >= hit.right()
                    || hit.top() >= prev.bottom()
                    || prev.top() >= hit.bottom(),
                "{key} and {other}"
            );
        }
    }
}

/// Hiding a single Full control cannot silently turn on the newcomer's other restrictions.
#[test]
fn editing_full_starts_from_everything_visible() {
    let cfg = editable(Default::default());
    assert_eq!(cfg.sell_buttons(), 6);
    assert_eq!(cfg.size_buttons(), 6);
    assert!(
        LiteControl::ALL
            .iter()
            .all(|c| !crate::chrome::lite::stored_hides(Some(&cfg), *c))
    );
}
