//! Keep the two optional private card fields visible independent of user preferences.

use super::{DetectField, chip};
use crate::panels::{DetectsPanel, detects::tests::detect_item};
use gpui::{App, ParentElement};
use moon_ui::MoonPalette;

impl DetectsPanel {
    /// A populated strip exposes the market, never the core or strategy behind it.
    pub(crate) fn strip_fixture(name: String, strategy: String, cx: &App) -> gpui::AnyElement {
        let mut item = detect_item(Some(1), "XALPHA", 0., 1);
        item.core_name = name;
        item.strat_name = strategy;
        super::super::strip::render(&[item].into(), &[0], 1., cx, |_| |_, _, _| {})
    }

    /// Keep the shipped and user-defined badge paths in the same card.
    pub(crate) fn identity_fixture(name: String, strategy: String, cx: &App) -> gpui::Div {
        let mut item = detect_item(Some(1), "XALPHA", 0., 1);
        item.kind = 2;
        let mut badges = moon_core::config::BadgesConfig::default();
        let custom = badges
            .entries
            .iter_mut()
            .find(|e| e.ordinal == item.kind)
            .unwrap();
        custom.code = if name.ends_with('A') { "ZXA" } else { "ZXB" }.into();
        item.core_name = name;
        item.strat_name = strategy;
        let p = MoonPalette::active(cx);
        moon_ui::h_flex()
            .children(
                [DetectField::Core, DetectField::Strategy, DetectField::Badge].map(|field| {
                    chip(
                        field,
                        false,
                        &item,
                        59,
                        160.,
                        2,
                        &badges,
                        p,
                        p.is_light(),
                        cx,
                    )
                    .expect("visible field")
                }),
            )
            .child(
                chip(
                    DetectField::Badge,
                    false,
                    &item,
                    59,
                    160.,
                    2,
                    &Default::default(),
                    p,
                    p.is_light(),
                    cx,
                )
                .expect("shipped badge"),
            )
    }
}
