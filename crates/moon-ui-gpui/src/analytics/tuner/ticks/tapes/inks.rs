//! How the page tells "now", V1 and the trades the cores really made apart: one ink and one small
//! mark for each, the same at a column's head, on the chart, on the strip and in the list. Green
//! and red are profit and loss on this page and the accent is what is selected, so none of them is
//! an ink here.

use gpui::*;
use moon_ui::MoonPalette;
use rust_i18n::t;

use crate::design::{self, moon};

/// The size of the mark at a word, before scaling.
pub(in crate::analytics::tuner) const MARK_W: f32 = 7.0;

/// The mark of an ink.
pub(in crate::analytics::tuner) fn dot(ink: u32, cx: &App) -> Div {
    div()
        .flex_none()
        .size(design::ui_px(cx, MARK_W))
        .rounded_full()
        .bg(moon(ink))
}

/// Whose a trade is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum Side {
    /// The strategy as it stands.
    Now,
    V1,
    /// Made by a core.
    Real,
}

impl Side {
    pub(super) const ALL: [Self; 3] = [Self::Now, Self::V1, Self::Real];

    pub(super) fn ink(self, p: MoonPalette) -> u32 {
        match self {
            Self::Now => p.text,
            Self::V1 => p.blue,
            Self::Real => p.text_muted,
        }
    }

    pub(super) fn name(self) -> SharedString {
        let key = match self {
            Self::Now => "analytics.backtest.col.now",
            Self::V1 => "analytics.backtest.col.v1",
            Self::Real => "backtest_chart.lane_real",
        };
        t!(key).to_string().into()
    }

    /// The mark that stands at the name.
    pub(super) fn mark(self, p: MoonPalette, cx: &App) -> Div {
        dot(self.ink(p), cx)
    }
}
