//! What a cell asks of the terminal around the grid: to open its coin, and the alerts set on it.
//!
//! The alerts are the chart's own: armed lines in the figure store, held by the cores. A cell keeps
//! none of its own beside them ([`super::alerts`]).

use gpui::{App, Entity};
use moon_core::config::RulerDrag;
use moon_core::config::auto_figures::TfId;
use moon_core::figures::{Figure, Grab, drag_figure};
use moon_core::session::CoreId;

use super::select::MarketId;
use crate::Backend;
use crate::mini_chart;
use crate::screener::open::open_coin;

/// An alert line, and the core that holds it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct AlertLine {
    pub(super) core: CoreId,
    pub(super) figure: Figure,
}

/// The terminal as a cell sees it. A trait so that a cell can be tested without one.
///
/// Asked from events and from the pulse, never while a cell draws: a draw that reads the `Backend`
/// is repeated for every order in the terminal.
pub(super) trait CellHost {
    /// Open a coin as the Screener's setting says, on the timeframe the cell shows it on.
    fn open(&self, core: CoreId, market: String, tf: TfId, cx: &mut App);

    /// The modifier that turns a drag into the percent ruler, the chart's own.
    fn ruler_drag(&self, cx: &App) -> RulerDrag;

    /// Moves with every change of any figure: while it stands, [`Self::alert_lines`] answers the same.
    fn figures_rev(&self, cx: &App) -> u64;

    /// The alert lines set on the market, on whichever core of its exchange, that a mini chart draws.
    fn alert_lines(&self, id: &MarketId, cx: &App) -> Vec<AlertLine>;

    /// Whether the core is there to take an alert or to drop one.
    fn can_command(&self, core: CoreId, cx: &App) -> bool;

    /// Set an alert at `price`: everything or nothing (`Backend::place_alert_line`).
    fn place_alert(&self, core: CoreId, market: &str, price: f64, cx: &mut App);

    /// Move the line of an alert by `(ms, price)`, and the alert with it.
    fn move_alert(&self, line: &AlertLine, market: &str, by: (f64, f64), cx: &mut App);

    /// Delete the line of an alert, and the alert with it.
    fn remove_alert(&self, line: &AlertLine, market: &str, cx: &mut App);
}

impl CellHost for Entity<Backend> {
    fn open(&self, core: CoreId, market: String, tf: TfId, cx: &mut App) {
        open_coin(self, (core, market), Some(tf), cx);
    }

    fn ruler_drag(&self, cx: &App) -> RulerDrag {
        self.read(cx).ruler_drag()
    }

    fn figures_rev(&self, cx: &App) -> u64 {
        self.read(cx).figures.borrow().rev()
    }

    fn alert_lines(&self, id: &MarketId, cx: &App) -> Vec<AlertLine> {
        let b = self.read(cx);
        let venues = b.session.core_venues();
        let here = |core: CoreId| venues.get(&core).is_some_and(|v| v.id == id.exchange());
        let store = b.figures.borrow();
        let mut lines: Vec<AlertLine> = store
            .all()
            .filter(|(core, market, figure)| {
                figure.alert
                    && *market == id.market
                    && mini_chart::draws(&figure.kind)
                    && here(*core)
            })
            .map(|(core, _, figure)| AlertLine {
                core,
                figure: figure.clone(),
            })
            .collect();
        // The store keeps no order, and lines that only changed places are the same lines.
        lines.sort_by_key(|line| (line.core, line.figure.id));
        lines
    }

    fn can_command(&self, core: CoreId, cx: &App) -> bool {
        self.read(cx).core_can_command(core)
    }

    fn place_alert(&self, core: CoreId, market: &str, price: f64, cx: &mut App) {
        self.update(cx, |b, cx| {
            b.place_alert_line(core, market, price);
            cx.notify();
        });
    }

    fn move_alert(&self, line: &AlertLine, market: &str, (ms, price): (f64, f64), cx: &mut App) {
        self.update(cx, |b, cx| {
            b.edit_figure(line.core, market, line.figure.id, |figure| {
                drag_figure(figure, Grab::Body, ms, price)
            });
            cx.notify();
        });
    }

    fn remove_alert(&self, line: &AlertLine, market: &str, cx: &mut App) {
        self.update(cx, |b, cx| {
            b.remove_figure(line.core, market, line.figure.id);
            cx.notify();
        });
    }
}
