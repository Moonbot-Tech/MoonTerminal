//! One-shot Station reads use the feed's existing SDK event owner.

use std::{
    sync::mpsc::SyncSender,
    time::{Duration, Instant},
};

use moonproto::{Event, MoonClient, state::MarketsEvent};
use serde_json::json;

use super::ChartTextWanted;
use crate::automation::markets::{MarketProbe, MarketProbeKind, MarketProbeReceipt};

mod books;

type Reply = SyncSender<MarketProbeReceipt>;
const RESTORE_RETRY: Duration = Duration::from_secs(2);

/// One outstanding stats refresh per SDK client, matched to its completion by the SDK request
/// UID. A late completion of an abandoned request carries its own UID and settles nothing.
#[derive(Default)]
enum StatsSlot {
    #[default]
    Idle,
    Waiting {
        reply: Reply,
        deadline: Instant,
        request_uid: u64,
    },
}

/// The Station feed's short-lived read requests and regular chart restoration.
#[derive(Default)]
pub(super) struct MarketProbes {
    books: books::Books,
    pub(super) queued: Vec<MarketProbe>,
    stats: StatsSlot,
    chart: Option<ChartRead>,
    restore_at: Option<Instant>,
}

/// A bounded selection with one exact native-market result.
struct ChartRead {
    market: String,
    requested_at_ms: i64,
    deadline: Instant,
    reply: Reply,
}

impl MarketProbes {
    pub(super) fn queue_book(&mut self, ask: crate::automation::markets::BookRequest) {
        self.books.queue(ask);
    }

    pub(super) fn drive_books(
        &mut self,
        client: &MoonClient,
        events: &[Event],
        ready: bool,
        role: &mut super::market_role::MarketRoleState,
        core: u64,
    ) {
        self.books.drive(client, events, ready, role, core);
    }

    /// Consume existing events before admitting new probes; cached or already queued chart rows
    /// cannot satisfy a new selection. The SDK has no wire ticket for same-market text.
    pub(super) fn drive(
        &mut self,
        client: &MoonClient,
        chart_text: &mut ChartTextWanted,
        events: &[Event],
        ready: bool,
        core_key: &str,
    ) {
        let now = Instant::now();
        self.observe_stats(events, now, core_key);
        if ready && self.restore_at.is_some_and(|due| now >= due) {
            self.restore(client, chart_text, now);
        }
        if let Some(chart) = &self.chart {
            if let Some(result) = chart_result(chart, events, ready, now, core_key) {
                let chart = self.chart.take().expect("active chart read");
                finish_chart(chart, result, || self.restore(client, chart_text, now));
            }
        }

        for probe in std::mem::take(&mut self.queued) {
            let result = if !ready || probe.deadline <= now || !probe.connection_current(client) {
                Some(MarketProbeReceipt::Failed(
                    "core changed or the request expired before dispatch".into(),
                ))
            } else {
                match probe.kind {
                    MarketProbeKind::Stats => match self.stats {
                        StatsSlot::Idle => match client.markets().refresh_stats() {
                            Ok(request_uid) => {
                                self.stats = StatsSlot::Waiting {
                                    reply: probe.reply.clone(),
                                    deadline: probe.deadline,
                                    request_uid,
                                };
                                None
                            }
                            Err(error) => Some(MarketProbeReceipt::Failed(bounded_text(
                                &error.to_string(),
                                240,
                                core_key,
                            ))),
                        },
                        StatsSlot::Waiting { .. } => Some(MarketProbeReceipt::StatsBusy),
                    },
                    MarketProbeKind::ChartText(market) if !self.chart_active() => {
                        match ChartTextWanted::request_filters(client, &market) {
                            Ok(()) => {
                                self.chart = Some(ChartRead {
                                    market,
                                    requested_at_ms: crate::util::now_unix_ms_i64(),
                                    deadline: probe.deadline,
                                    reply: probe.reply.clone(),
                                });
                                None
                            }
                            Err(error) => Some(MarketProbeReceipt::Failed(bounded_text(
                                &error.to_string(),
                                240,
                                core_key,
                            ))),
                        }
                    }
                    MarketProbeKind::ChartText(_) => Some(MarketProbeReceipt::Failed(
                        "chart text selection already in use or restoring".into(),
                    )),
                }
            };
            if let Some(result) = result {
                let _ = probe.reply.try_send(result);
            }
        }
    }

    /// Complete the outstanding request from its own completion; a completion with another UID
    /// belongs to an abandoned request and is ignored. Events are read before the deadline, so
    /// a completion drained together with the expiry still counts.
    fn observe_stats(&mut self, events: &[Event], now: Instant, core_key: &str) {
        for event in events {
            let StatsSlot::Waiting {
                request_uid: waiting,
                ..
            } = self.stats
            else {
                break;
            };
            let result = match event {
                Event::Markets(MarketsEvent::StatsUpdated { request_uid, count })
                    if *request_uid == waiting =>
                {
                    MarketProbeReceipt::Ready(json!({
                        "rows_applied":count,"source":"sdk_stats_updated",
                        "correlation":"sdk_request_uid",
                        "readback":"market_catalogue",
                        "receipt_at_ms":crate::util::now_unix_ms_i64()
                    }))
                }
                Event::Markets(MarketsEvent::StatsRefreshFailed {
                    request_uid,
                    message,
                }) if *request_uid == waiting => {
                    MarketProbeReceipt::Failed(bounded_text(message, 240, core_key))
                }
                _ => continue,
            };
            if let StatsSlot::Waiting { reply, .. } = std::mem::take(&mut self.stats) {
                let _ = reply.try_send(result);
            }
        }
        if matches!(self.stats, StatsSlot::Waiting { deadline, .. } if now >= deadline) {
            self.abandon_stats(
                "no stats completion before the deadline; a late reply can still update the retained figures",
            );
        }
    }

    /// Answer the outstanding request as unknown and free the slot. Any later completion of it
    /// carries its own UID and cannot settle a later request.
    fn abandon_stats(&mut self, reason: &str) {
        if let StatsSlot::Waiting { reply, .. } = std::mem::take(&mut self.stats) {
            let _ = reply.try_send(MarketProbeReceipt::Unknown(reason.into()));
        }
    }

    /// The one-shot owns the chart selection through completion and restoration.
    pub(super) fn chart_active(&self) -> bool {
        self.chart.is_some() || self.restore_at.is_some()
    }

    /// End pending observations at a link or process boundary without dispatching to the new core.
    pub(super) fn connection_lost(&mut self) {
        self.books.connection_lost();
        self.abandon_stats("connection lost before the stats completion");
        if let Some(chart) = self.chart.take() {
            let _ = chart.reply.try_send(MarketProbeReceipt::Unknown(
                "connection lost before chart receipt; regular intent will be restored once ready"
                    .into(),
            ));
            self.restore_at = Some(Instant::now());
        }
    }

    /// Restore the coordinator's current intent, which may have changed during the lease.
    fn restore(
        &mut self,
        client: &MoonClient,
        chart_text: &mut ChartTextWanted,
        now: Instant,
    ) -> bool {
        let queued = chart_text.apply_intent(client, now).is_ok();
        self.record_restore(chart_text, now, queued)
    }

    /// Keep a refused restore eligible to retry on the existing feed wake path.
    fn record_restore(
        &mut self,
        chart_text: &mut ChartTextWanted,
        now: Instant,
        queued: bool,
    ) -> bool {
        if !queued {
            // The one-shot selection may still be applied; the regular coordinator cannot keep
            // claiming its earlier intent is installed. Retry on the existing feed wake path.
            chart_text.begin_client();
        }
        self.restore_at = (!queued).then_some(now + RESTORE_RETRY);
        queued
    }

    /// Wake for the next local deadline even when the SDK sends no events.
    pub(super) fn wait(&self, now: Instant, ready: bool) -> Option<Duration> {
        let stats = match self.stats {
            StatsSlot::Waiting { deadline, .. } => Some(deadline),
            _ => None,
        };
        [
            stats,
            self.chart.as_ref().map(|chart| chart.deadline),
            if ready { self.restore_at } else { None },
        ]
        .into_iter()
        .flatten()
        .min()
        .map(|deadline| deadline.saturating_duration_since(now))
        .into_iter()
        .chain(self.books.wait(now))
        .min()
    }
}

/// Select only a fresh, same-market SDK event inside the local request window.
fn chart_result(
    chart: &ChartRead,
    events: &[Event],
    ready: bool,
    now: Instant,
    core_key: &str,
) -> Option<MarketProbeReceipt> {
    if !ready || now >= chart.deadline {
        return Some(MarketProbeReceipt::Unknown(
            "no matching chart text before deadline or connection loss".into(),
        ));
    }
    events.iter().find_map(|event| match event {
        Event::ChartText(rows) if rows.market_name == chart.market => {
            let filters: Vec<_> = rows.filter_lines.iter().take(32)
                .map(|line| bounded_text(line, 240, core_key)).collect();
            Some(MarketProbeReceipt::Ready(json!({"market":chart.market,"filter_lines":filters,
                "rows_truncated":rows.filter_lines.len()>filters.len(),
                "reported_filter_lines":rows.filter_lines.len(),"observed_filter_lines":filters.len(),
                "row_limit":32,"max_line_chars":240,"debug_requested":false,"requested_at_ms":chart.requested_at_ms,
                "source_at_ms":null,"receipt_at_ms":crate::util::now_unix_ms_i64(),
                "causal_request_match":null,
                "coverage":"Matched native market overlay received during the local request. Use the observed text for entry, EMA, session and penalty diagnosis where present. Strategy attribution, filter evaluation coverage and delayed same-market response causality are unknown."})))
        }
        _ => None,
    })
}

/// Return the result with explicit evidence of what the restore attempt established.
fn finish_chart(chart: ChartRead, mut result: MarketProbeReceipt, restore: impl FnOnce() -> bool) {
    // Restore this client's regular coordinator intent on both delivery and timeout.
    let restored = restore();
    if let MarketProbeReceipt::Ready(value) = &mut result {
        value["restore_queued"] = json!(restored);
    } else if !restored {
        result = MarketProbeReceipt::Unknown(
            "chart result unavailable; SDK refused immediate restore".into(),
        );
    }
    let _ = chart.reply.try_send(result);
}

/// Keep untrusted core text bounded and apply the existing diagnostic redaction.
fn bounded_text(text: &str, chars: usize, core_key: &str) -> String {
    crate::applog::redact::core_diagnostic(text, core_key)
        .chars()
        .take(chars)
        .collect()
}

#[cfg(test)]
mod tests;
