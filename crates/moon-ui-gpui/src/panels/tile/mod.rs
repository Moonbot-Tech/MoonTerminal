//! Read-only figures for a user-defined tile.

pub(crate) mod cache;
mod face;
pub(crate) mod labels;
pub(crate) mod live;
mod plot;
pub(crate) mod report;
pub(crate) mod samples;

pub(crate) use face::Face;

/// Windows awaiting native retirement can still receive frames and timer wakes.
fn hidden(window: &gpui::Window, backend: &crate::Backend, cx: &gpui::App) -> bool {
    crate::window::preset_window::retired(backend, window.window_handle()) || minimized(window, cx)
}

use moon_core::config::presets::library::{Figure, ReportMetric};
use moon_core::db::QuoteCurrency;

/// Match Report's native check, including when a minimized window stops painting.
#[cfg(not(test))]
fn minimized(window: &gpui::Window, _: &gpui::App) -> bool {
    crate::window::windowing::minimized_state(window) == Some(true)
}

/// TestWindow has no underlying platform handle to query.
#[cfg(test)]
fn minimized(window: &gpui::Window, cx: &gpui::App) -> bool {
    cx.try_global::<tests::Minimized>()
        .is_some_and(|hidden| hidden.0 == window.window_handle().window_id())
}

/// Only a successful read can supply a number, including a real zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Gap {
    NoCore,
    Offline,
    Awaiting,
    Stale,
    Excluded,
    Unpriced,
    NoTrades,
    NoOrders,
    PartialOrders { answered: usize, selected: usize },
    NoLosses,
    NoMarket,
    NoHistory,
    NoPing,
    Incomplete,
    InvalidPeriod,
}

/// A native Report amount must retain its quote when the footer has no conversion.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Unit {
    Money(QuoteCurrency),
    Count,
    Percent,
    Ratio,
    Milliseconds,
}

/// A scalar with the unit of its source and any rows omitted by the average-order rule.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Number {
    pub value: f64,
    pub unit: Unit,
    pub excluded_orders: i64,
}

impl Number {
    /// Non-finite results cannot be rendered as usable money or ratios.
    fn new(value: f64, unit: Unit) -> Result<Self, Gap> {
        value
            .is_finite()
            .then_some(Self {
                value,
                unit,
                excluded_orders: 0,
            })
            .ok_or(Gap::Incomplete)
    }

    /// Precision is a property of the displayed metric, independent of the window's width.
    pub(crate) fn digits(self, figure: &Figure) -> usize {
        match (self.unit, figure) {
            (Unit::Count | Unit::Milliseconds, _) => 0,
            (
                Unit::Percent,
                Figure::Report {
                    metric: ReportMetric::WinRate,
                    ..
                },
            ) => 1,
            _ => 2,
        }
    }

    /// A signed percentage still has a neutral line. Only signed money conveys gain or loss.
    pub(crate) fn signed_money(self, figure: &Figure) -> bool {
        matches!(self.unit, Unit::Money(_))
            && matches!(
                figure,
                Figure::OpenPnl
                    | Figure::Report {
                        metric: ReportMetric::Profit,
                        ..
                    }
            )
    }
}

#[cfg(test)]
pub(crate) mod tests;
