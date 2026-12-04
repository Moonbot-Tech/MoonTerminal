//! The panel's half of the core's kept order lines: when to ask the core for them.
//!
//! A chart asks each pane's core for the order lines the core's own chart still keeps on that
//! pane's market (MoonBot 7.73 N5+), once per opening: when a market appears in a pane, and again
//! after the core reconnects, since the answer links to order uids of one session. The answer
//! lands in the store and the engine's order pass draws it; nothing here reads it. Never on a
//! timer: the core's kept lines change only as orders close, and those this terminal sees live.

use std::collections::HashSet;
use std::hash::{Hash, Hasher};

use gpui::*;
use moon_core::feed::ConnStatus;
use moon_core::session::CoreId;

use super::ChartPanel;

/// What the panel remembers between syncs.
#[derive(Default)]
pub(super) struct CoreLinesState {
    /// The `(core, market, connection epoch)` targets already asked about. Holds only what the
    /// panes show now, so a market that leaves the chart and comes back is asked about again.
    asked: HashSet<(CoreId, String, u64)>,
    /// Signature of the panes' `(core, market, Ready, connection epoch)` at the last gated call,
    /// so the backend-notify path — the feed's rate — does nothing while none of it moved.
    last_sig: u64,
}

impl ChartPanel {
    /// [`Self::request_core_order_lines`] behind a signature of what decides it, for the
    /// backend-notify path: a sync on every feed drain must not copy the graphics and rebuild the
    /// target set when no pane's market, core state or connection changed.
    ///
    /// Args:
    ///     cx: Panel context.
    pub(super) fn request_core_order_lines_if_moved(&mut self, cx: &mut Context<Self>) {
        if self.historical {
            return;
        }
        let sig = {
            let store = self.backend.read(cx).session.store();
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            self.chart.for_each_target(|core, market| {
                core.hash(&mut hasher);
                market.hash(&mut hasher);
                if let Some(data) = store.core(core) {
                    (data.status == ConnStatus::Ready).hash(&mut hasher);
                    data.conn_epoch.hash(&mut hasher);
                }
            });
            hasher.finish()
        };
        if sig == self.core_lines.last_sig {
            return;
        }
        self.core_lines.last_sig = sig;
        self.request_core_order_lines(cx);
    }

    /// Ask each pane's core for its kept order lines on the pane's market, where not yet asked.
    ///
    /// A live chart with the tab's switch on only; a core not yet Ready is asked once it is.
    ///
    /// Args:
    ///     cx: Panel context.
    pub(super) fn request_core_order_lines(&mut self, cx: &mut Context<Self>) {
        if self.historical || !self.effective_chart_graphics(cx).core_order_lines {
            return;
        }
        let backend = self.backend.read(cx);
        let store = backend.session.store();
        let shown: HashSet<(CoreId, String, u64)> = (0..self.chart.pane_count())
            .filter_map(|idx| self.chart.pane_target(idx))
            .filter_map(|(core, market)| {
                let data = store.core(core)?;
                (data.status == ConnStatus::Ready).then_some((core, market, data.conn_epoch))
            })
            .collect();
        for target in shown.difference(&self.core_lines.asked) {
            if let Err(error) = backend
                .session
                .request_core_order_lines(target.0, &target.1)
            {
                log::debug!("order lines for {} not asked: {error}", target.1);
            }
        }
        // Every shown target is recorded, a failed send and an unanswered request included: the
        // channel refuses only for a core that is gone, and a core older than MoonBot 7.73 N5
        // never answers, so asking again on each sync would poll it for nothing. A target is
        // asked again when its market comes back into a pane or its core reconnects.
        self.core_lines.asked = shown;
    }
}
