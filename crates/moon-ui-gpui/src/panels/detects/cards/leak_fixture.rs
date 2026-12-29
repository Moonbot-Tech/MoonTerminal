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

    /// Use the real chip layout including the core badge and fitted strategy name.
    pub(crate) fn identity_fixture(name: String, strategy: String, cx: &App) -> gpui::Div {
        let mut item = detect_item(Some(1), "XALPHA", 0., 1);
        item.core_name = name;
        item.strat_name = strategy;
        let p = MoonPalette::active(cx);
        moon_ui::h_flex().children([DetectField::Core, DetectField::Strategy].map(|field| {
            chip(
                field,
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
            .expect("visible field")
        }))
    }
}
