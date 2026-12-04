//! The core's saved trade chart (MoonBot 7.73 N12) as the window's last source of prints.
//!
//! A window asks for it at most once, and only when its replay left the trade itself without
//! prints ([`saved_chart::classify`]) — never on every open. A core that cannot be asked yet —
//! not connected, its build not reported — is asked once it can, from the backend observer; an
//! older build or a Compact core is not asked at all. The saved trades are filed into the
//! replay's tick store by `moon-core`, and the window then fetches again through its ordinary
//! request, so one path draws the prints whichever source brought them; a reopen finds them held
//! and asks nothing. The saved Last and Mark lines are laid where the price file's lines would
//! be, and give way to the file whenever it holds the stretch. A failure leaves one line of
//! reason under the chart and is not retried on its own: reopening the window asks again, and so
//! does the Retry an empty or failed replay offers — a chart already drawn offers none.

use std::rc::Rc;
use std::sync::mpsc;

use gpui::*;
use moon_core::market::trade_replay::saved_chart::{
    self, ChartGap, SavedChartFailure, SavedChartRequest, SavedChartSkip, SavedTrades,
};
use rust_i18n::t;

use super::{Host, TradeWindowView};

/// Where this window stands with its trade's saved chart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SavedChartState {
    /// Not asked yet.
    Idle,
    /// Not asked, and not asked again from this window: the core's build predates N12 or it runs
    /// Compact, or the trade has no `ReportUID`. The reason is in the log; the window shows
    /// nothing, since nothing was attempted. A reason that passes on its own — the core not
    /// connected, its build not reported yet — leaves the window [`Self::Idle`] instead, so its
    /// next replay answer asks again.
    NotAsked,
    /// Asked; no answer yet.
    Asking,
    /// Answered. `None` when the core sent no trade section.
    Answered(Option<SavedTrades>),
    /// The core's answer was a failure.
    Failed(SavedChartFailure),
}

impl TradeWindowView {
    /// Fold one replay answer's verdict into the window and ask when it calls for it now.
    ///
    /// Args:
    ///     gap: The answer's [`saved_chart::classify`].
    ///     cx: View context.
    pub(super) fn note_chart_gap(&mut self, gap: ChartGap, cx: &mut Context<Self>) {
        self.chart_gap = gap;
        if gap == ChartGap::Now {
            self.ask_saved_chart(cx);
        }
    }

    /// The replay request of `sequence` sent its last answer: ask now if that answer left the
    /// trade without prints for a reason only the end could settle.
    ///
    /// Args:
    ///     sequence: The request that ended.
    ///     cx: View context.
    pub(super) fn fetch_settled(&mut self, sequence: u64, cx: &mut Context<Self>) {
        if sequence == self.sequence && self.chart_gap != ChartGap::None {
            // The request's last answer is final: a gap that waited for the end is due now, also
            // for the backend observer should the core not be askable yet.
            self.chart_gap = ChartGap::Now;
            self.ask_saved_chart(cx);
        }
    }

    /// Ask again once the core can be asked: called from the backend observer. Cheap while there
    /// is nothing to do — the window not idle, no gap due, the core not ready, or its build or
    /// the letter that decides it still unknown — so a notification costs a few compares, looks
    /// up nothing and logs nothing; a 7.73 core that never reports its letter stays that way for
    /// the whole connection. A known build goes on to the ask, which settles it — asked, or final
    /// for an older build or a Compact core — except while a ready core's client or market
    /// address is still being handed over, a moment in which each notification repeats the
    /// lookup and a debug line until it settles.
    ///
    /// Args:
    ///     cx: View context.
    pub(super) fn retry_saved_chart(&mut self, cx: &mut Context<Self>) {
        if self.saved_chart != SavedChartState::Idle || self.chart_gap != ChartGap::Now {
            return;
        }
        let askable = self
            .backend
            .read(cx)
            .session
            .store()
            .core(self.core)
            .is_some_and(|core| {
                matches!(core.status, moon_core::feed::ConnStatus::Ready)
                    && !matches!(
                        saved_chart::askable(
                            core.server_version,
                            core.server_version_suffix.as_deref(),
                            core.is_compact(),
                        ),
                        Err(SavedChartSkip::VersionUnknown)
                    )
            });
        if askable {
            self.ask_saved_chart(cx);
        }
    }

    /// Ask the trade's core for its saved chart, once per window.
    ///
    /// Not from the tuner's pane: walking a deal table would ask the core for every row it passes.
    /// A trade opened in its own window files its prints, and the pane then finds them held.
    fn ask_saved_chart(&mut self, cx: &mut Context<Self>) {
        if self.saved_chart != SavedChartState::Idle
            || !self.load_ticks
            || !matches!(self.host, Host::Window { .. })
        {
            return;
        }
        let Some(report_uid) = self.record.report_uid else {
            self.saved_chart = SavedChartState::NotAsked;
            return;
        };
        let (reply, rx) = mpsc::channel();
        let asked = {
            let backend = self.backend.read(cx);
            // No address is a core not connected: a passing reason, so the window stays idle.
            let Ok(address) = backend.session.market_source().replay_address(self.core) else {
                return;
            };
            backend.session.request_saved_chart(SavedChartRequest {
                core: self.core,
                report_uid,
                // The lines only when the price file left the window without them; still unknown
                // is asked too, since the read is local and nearly always done by now.
                with_prices: self.stored_prices_held != Some(true),
                address,
                market: self.market.clone(),
                reply,
            })
        };
        match asked {
            Ok(()) => {}
            // Asked again on the window's next replay answer — a Retry, a reopen of the ticks.
            Err(skip) if skip.passes() => return,
            Err(_) => {
                self.saved_chart = SavedChartState::NotAsked;
                return;
            }
        }
        self.saved_chart = SavedChartState::Asking;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            // A dropped sender is the request dying with its thread: told as an interruption.
            let answer = executor
                .spawn(async move { rx.recv().unwrap_or(Err(SavedChartFailure::Interrupted)) })
                .await;
            let _ = cx.update(|cx| this.update(cx, |this, cx| this.apply_saved_chart(answer, cx)));
        })
        .detach();
    }

    /// Take the core's answer: lay its lines, and fetch again when it filed prints, so the window
    /// draws them through its ordinary request.
    fn apply_saved_chart(&mut self, answer: saved_chart::SavedChartAnswer, cx: &mut Context<Self>) {
        match answer {
            Ok(chart) => {
                if let Some(lines) = chart.prices {
                    let lines = Rc::new(lines);
                    self.saved_prices = Some(lines.clone());
                    if self.stored_prices_held != Some(true) {
                        self.panel.update(cx, |panel, pcx| {
                            panel.attach_stored_prices(Some(lines), pcx)
                        });
                    }
                }
                let filed = chart.trades.is_some_and(|trades| trades.covered.is_some());
                self.saved_chart = SavedChartState::Answered(chart.trades);
                if filed {
                    self.fetch(cx);
                }
            }
            Err(failure) => self.saved_chart = SavedChartState::Failed(failure),
        }
        cx.notify();
    }

    /// The Retry button: an explicit ask, so a saved chart that failed may be asked for again.
    pub(super) fn retry(&mut self, cx: &mut Context<Self>) {
        if matches!(self.saved_chart, SavedChartState::Failed(_)) {
            self.saved_chart = SavedChartState::Idle;
        }
        self.fetch(cx);
    }

    /// The one line the window adds about the saved chart, or `None` when there is nothing to
    /// say: never asked, or the prints it brought are on the chart.
    pub(super) fn saved_chart_note(&self) -> Option<String> {
        let text = match &self.saved_chart {
            SavedChartState::Idle | SavedChartState::NotAsked => return None,
            SavedChartState::Asking => t!("trade_window.saved_chart.asking"),
            SavedChartState::Answered(Some(SavedTrades {
                covered: Some(_), ..
            })) => return None,
            SavedChartState::Answered(_) => t!("trade_window.saved_chart.no_trades"),
            SavedChartState::Failed(failure) => match failure {
                SavedChartFailure::FileUnavailable => t!("trade_window.saved_chart.unavailable"),
                // The core's own words went to the log.
                SavedChartFailure::Refused { .. } => t!("trade_window.saved_chart.refused"),
                SavedChartFailure::TimedOut => t!("trade_window.saved_chart.timed_out"),
                SavedChartFailure::Interrupted => t!("trade_window.saved_chart.interrupted"),
                SavedChartFailure::InvalidResponse => t!("trade_window.saved_chart.invalid"),
            },
        };
        Some(text.to_string())
    }
}
