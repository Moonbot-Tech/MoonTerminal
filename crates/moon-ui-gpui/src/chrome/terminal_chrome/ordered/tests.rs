//! Fitting a required visitor cannot depend on the presence of its owner's current painter.

use gpui::{Context, IntoElement, Render, Styled, Window, div, px};
use moon_core::config::presets::sections::bars::controls::{CORE, SIZES, STOP, TRADE_MODE, UPDATE};
use moon_ui::MoonPalette;

use super::{Drawn, Entry, fit_stored};
use crate::{
    chrome::controls::PopupAnchor, shell::presets::tests::terminal::Terminal,
    window::group_window::GROUP_WINDOW_MIN_W,
};

/// The only copy of a mandatory control stays visible even when the four together require
/// another line. A second copy and a long optional prefix do not displace it.
#[test]
fn every_required_action_survives_the_narrowest_budget() {
    let mut app = Terminal::app();
    let (_, visual) = app.add_window_view(|_, _| Required);
    visual.update(|w, cx| {
        w.refresh();
        let _ = w.draw(cx);
    });
}

/// Intrinsic measurements of the brand require a current rendering view.
struct Required;

impl Render for Required {
    /// Provide synthetic rigid widths independently of other strips' painters.
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = GROUP_WINDOW_MIN_W / 2.;
        let mut entries: Vec<_> = [
            ("header.clock", false, 130.),
            (CORE, true, 110.),
            (CORE, false, 110.),
            (TRADE_MODE, true, 80.),
            (SIZES, true, 290.),
            (STOP, true, 120.),
            (UPDATE, true, 32.),
        ]
        .into_iter()
        .map(|(key, required, width)| Entry {
            key,
            place: key,
            required,
            after_update: false,
            width,
            form: 0,
            folded: false,
            sizes: None,
            face: Drawn {
                narrow_menu: None,
                width,
                body: div().w(px(width)).into_any_element(),
                folded: Vec::new(),
                anchor: PopupAnchor::new(key.into()),
            },
        })
        .collect();
        let mark = super::header_brand(div(), false, MoonPalette::active(cx), cx);
        let brand = super::fit::natural_width("measure-mark", mark, w, cx);
        let (fit, breaks) = fit_stored(&mut entries, 200., width, brand, cx);
        let visible: Vec<_> = entries
            .iter()
            .filter(|e| !e.folded)
            .map(|e| e.key)
            .collect();
        assert_eq!(visible, [CORE, TRADE_MODE, SIZES, STOP, UPDATE]);
        assert!(fit.stacked);
        let mut line = 0.;
        for (index, entry) in entries.iter().filter(|entry| !entry.folded).enumerate() {
            if breaks.contains(&index) {
                line = 0.;
            }
            line += entry.width;
            assert!(line <= width, "mandatory controls would overlap at {index}");
        }
        div()
    }
}
