//! The tour's steps, in the order they are shown.
//!
//! One step is one entry of a tour's list ([`Tour::steps`]): the control it points at and its two
//! locale keys. The recipe for a new step is in the module doc of [`super`].

use super::{ScreenerStop, TourTarget};
use crate::chrome::lite::LiteControl;

/// One step of the tour: what it points at and what it says.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TourStep {
    /// The control the step's popup stands beside and the ring frames.
    pub target: TourTarget,
    /// Locale key of the step's title (`locales/<lang>/tour.<lang>.yml`).
    pub title: &'static str,
    /// Locale key of the step's text.
    pub text: &'static str,
}

/// Which tour runs: each has its own window and its own steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tour {
    /// The newcomer's tour of the main window.
    Newcomer,
    /// The tour of the Screener window's coin table.
    Screener,
}

impl Tour {
    /// The tour's steps, first to last.
    pub(super) fn steps(self) -> &'static [TourStep] {
        match self {
            Tour::Newcomer => &STEPS,
            Tour::Screener => &SCREENER_STEPS,
        }
    }
}

/// Every step of the newcomer's tour, first to last.
///
/// The order follows the newcomer's first look at the window: how to get the hidden controls back,
/// which workspace they are in, then the trading row left to right from picking a coin to the exit
/// price, then the session switch and the three windows a newcomer opens first.
pub(crate) const STEPS: [TourStep; 10] = [
    TourStep {
        target: TourTarget::Presets,
        title: "tour.presets.title",
        text: "tour.presets.text",
    },
    TourStep {
        target: TourTarget::Lite(LiteControl::WorkspaceMode),
        title: "tour.workspace.title",
        text: "tour.workspace.text",
    },
    TourStep {
        target: TourTarget::Lite(LiteControl::ChartCoinSearch),
        title: "tour.coin_search.title",
        text: "tour.coin_search.text",
    },
    TourStep {
        target: TourTarget::Lite(LiteControl::SizeButtons),
        title: "tour.size.title",
        text: "tour.size.text",
    },
    TourStep {
        target: TourTarget::StopLoss,
        title: "tour.stop_loss.title",
        text: "tour.stop_loss.text",
    },
    TourStep {
        target: TourTarget::Lite(LiteControl::SellButtons),
        title: "tour.sell.title",
        text: "tour.sell.text",
    },
    TourStep {
        target: TourTarget::Lite(LiteControl::Live),
        title: "tour.live.title",
        text: "tour.live.text",
    },
    TourStep {
        target: TourTarget::Lite(LiteControl::Strategies),
        title: "tour.strategies.title",
        text: "tour.strategies.text",
    },
    TourStep {
        target: TourTarget::Lite(LiteControl::Screener),
        title: "tour.screener.title",
        text: "tour.screener.text",
    },
    TourStep {
        target: TourTarget::Lite(LiteControl::Settings),
        title: "tour.settings.title",
        text: "tour.settings.text",
    },
];

/// Every step of the Screener's tour: its tabs, then the coin tab's control bar left to right, then
/// the window's settings with the button that starts the tour.
const SCREENER_STEPS: [TourStep; 5] = [
    TourStep {
        target: TourTarget::Screener(ScreenerStop::Tabs),
        title: "tour.screener_tabs.title",
        text: "tour.screener_tabs.text",
    },
    TourStep {
        target: TourTarget::Screener(ScreenerStop::Cores),
        title: "tour.screener_cores.title",
        text: "tour.screener_cores.text",
    },
    TourStep {
        target: TourTarget::Screener(ScreenerStop::Preview),
        title: "tour.screener_preview.title",
        text: "tour.screener_preview.text",
    },
    TourStep {
        target: TourTarget::Screener(ScreenerStop::Columns),
        title: "tour.screener_columns.title",
        text: "tour.screener_columns.text",
    },
    TourStep {
        target: TourTarget::Screener(ScreenerStop::Settings),
        title: "tour.screener_settings.title",
        text: "tour.screener_settings.text",
    },
];
