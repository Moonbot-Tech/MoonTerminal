//! A closed trade's saved chart, asked of its own core: MoonBot 7.73 N12's
//! `MoonReports::request_chart(ReportUID, sections)`.
//!
//! # Why
//!
//! A trade window's prints come from the core's retained ring, the tick tiles and their disk
//! (`trades.sqlite`), and a venue's public trade routes. A trade that closed while the terminal
//! was down has no close-time capture — that capture files only rows the feed saw open — and on
//! a venue whose public trades do not reach back to it, or do not exist, it ends as one-minute
//! candles or as nothing. The core keeps its own chart of every deal, and from N12 it serves it by
//! the report row's `ReportUID`. This module is that one extra source, and it is asked only for
//! the gap: [`classify`] says when a window's replay left the trade itself without prints.
//!
//! # One data path
//!
//! The saved trades are not drawn from here. They are filed into the tile store and
//! `trades.sqlite` as [`super::TileSource::Core`] tape over exactly the stretch they span
//! ([`super::worker::file_saved_prints`]), and the window re-reads through its ordinary request —
//! so the next open is served locally and does not ask the core while those prints are held
//! (a Storage trim that drops them makes the next open ask again). The saved Last and Mark
//! lines go back to the window as [`StoredPriceLines`], the shape the price file's lines already
//! take, and are drawn through the same overlay. The core's third price series, the average last
//! price, has no line on the chart and is not carried.
//!
//! # Threading
//!
//! MoonProto answers with a ticket polled by `try_result()`; no event wakes anyone. One thread,
//! `report-chart`, owns every pending ticket: it blocks on its inbox while nothing is pending and
//! polls every [`POLL`] while something is — never the UI thread and never the feed loop. Asks for
//! the same core, `ReportUID` and sections share one ticket.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use moonproto::state::TradeHistoryRow;
use moonproto::{ReportChart, ReportChartError, ReportChartPrices, ReportChartSections};

use super::{Coverage, ReplayWindow, TickStatus, TradeReplayEmpty, TradeReplayOutcome};
use crate::feed::types::{PricePoint, Side, Tick};
use crate::market::price_recorder::{StoredPriceLines, StoredPriceSpan};
use crate::market::source::ReplayAddress;
use crate::session::{CoreId, SessionManager};

#[cfg(test)]
mod tests;

/// How often the thread looks at its pending tickets. A saved chart is seconds of transfer, so a
/// tenth of a second of latency is invisible, and the thread sleeps between looks.
const POLL: Duration = Duration::from_millis(100);

/// When a replay answer calls for the saved chart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartGap {
    /// The trade has its prints, or asking cannot help: ticks switched off, an unusable window,
    /// a core that is not connected, a fetch that failed.
    None,
    /// The answer is final as far as the trade's prints go and lacks them: ask now.
    Now,
    /// The answer lacks the prints, but a later answer of the same request may still bring them:
    /// ask only if the request ends on it.
    AtEnd,
}

/// Which part of a replay must be prints for the trade itself to be covered: the position, and on
/// a long position its two ends, as the window asks for them ([`ReplayWindow::focus_spans`]).
/// The margins around it are context, not the trade.
///
/// Args:
///     window: The replay's window.
///
/// Returns:
///     The stretches that must be held as prints.
pub fn trade_spans(window: ReplayWindow) -> Coverage {
    window
        .focus_spans()
        .clip(&Coverage::one((window.open_ms, window.close_ms)))
}

/// Whether one replay answer leaves the trade without prints — the only case the saved chart is
/// asked for.
///
/// Args:
///     outcome: One answer of a trade window's replay request.
///
/// Returns:
///     When to ask; see [`ChartGap`].
pub fn classify(outcome: &TradeReplayOutcome) -> ChartGap {
    match outcome {
        TradeReplayOutcome::Ready(series) => {
            if series.source.is_ticks() && series.covered.covers(&trade_spans(series.window)) {
                return ChartGap::None;
            }
            match series.tick_status {
                // The reader switched the tick stage off: asking would pay for what they declined.
                TickStatus::Disabled => ChartGap::None,
                // The tick stage is still running; its own answer decides.
                TickStatus::Pending | TickStatus::Streaming => ChartGap::AtEnd,
                _ => ChartGap::Now,
            }
        }
        // The candle stage found nothing; a held-tape stage still follows it.
        TradeReplayOutcome::Empty(TradeReplayEmpty::NoDataInWindow) => ChartGap::AtEnd,
        // `NoEndpoint` runs no tick stage at all, so filed prints could not be shown; the rest
        // name a window or a core that cannot be asked.
        TradeReplayOutcome::Empty(_) | TradeReplayOutcome::Failed(_) => ChartGap::None,
    }
}

/// Why a saved chart was not asked for. Logged where it is decided; the window shows nothing for
/// it, since nothing was attempted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SavedChartSkip {
    /// The core is not connected.
    NotConnected,
    /// The core's build is not known yet: no number — it is reported after Ready, and after a
    /// core restart only once MoonProto confirms the new process's identity, so a window opened
    /// right after a reconnect sees this for a moment — or a 7.73 number with no letter, which
    /// decides.
    VersionUnknown,
    /// The core's build predates 7.73 N12 and would stay silent on the request.
    OldBuild,
    /// The core runs Compact (extreme RAM savings), which saves no trade chart.
    Compact,
    /// No live MoonProto client for the core.
    NoClient,
}

impl SavedChartSkip {
    /// Whether the reason may pass on its own — a reconnect, a build not reported yet — so the
    /// window asks again on its next replay answer, rather than a fact about this core's build or
    /// mode that only a reopen after an upgrade can change.
    pub fn passes(self) -> bool {
        matches!(
            self,
            Self::NotConnected | Self::VersionUnknown | Self::NoClient
        )
    }

    /// The log's word for the reason.
    fn as_str(self) -> &'static str {
        match self {
            Self::NotConnected => "core not connected",
            Self::VersionUnknown => "core build or its letter not reported yet",
            Self::OldBuild => "core build predates 7.73 N12",
            Self::Compact => "core runs Compact",
            Self::NoClient => "no client for the core",
        }
    }
}

/// Whether a core with this build and mode is asked for a saved chart.
///
/// An unknown build is a passing reason (`VersionUnknown`, asked again later) rather than a final
/// refusal: the number arrives after Ready, and after a core restart number and letter arrive
/// together once MoonProto confirms the new process's identity (`feed/live/publish_gate.rs`,
/// `RestartIdentity`). A missing letter matters only where the letter decides — the 7.73 series;
/// an explicit empty letter is the 7.73 release and is final.
///
/// Args:
///     version: `ServerInfo::server_version`.
///     suffix: `ServerInfo::version_suffix`.
///     compact: Whether the core reported Compact mode.
///
/// Returns:
///     `Ok` when it is asked, or the reason it is not.
pub fn askable(
    version: Option<u32>,
    suffix: Option<&str>,
    compact: bool,
) -> Result<(), SavedChartSkip> {
    build_askable(version, suffix, crate::feed::report_chart_supported)?;
    if compact {
        return Err(SavedChartSkip::Compact);
    }
    Ok(())
}

/// Whether a core with this build may be sent an addressed request that `supported` gates, with
/// an unknown build or a 7.73 number still missing its deciding letter told apart from a final
/// refusal. The build half of [`askable`], shared with the station's other core-held reads.
///
/// Args:
///     version: `ServerInfo::server_version`.
///     suffix: `ServerInfo::version_suffix`.
///     supported: The request's build rule, such as `feed::report_chart_supported`.
///
/// Returns:
///     `Ok` when it may be sent, else `VersionUnknown` or `OldBuild`.
pub fn build_askable(
    version: Option<u32>,
    suffix: Option<&str>,
    supported: fn(Option<u32>, Option<&str>) -> bool,
) -> Result<(), SavedChartSkip> {
    if version.is_none() {
        return Err(SavedChartSkip::VersionUnknown);
    }
    if !supported(version, suffix) {
        // Whether any letter could make this number supported — true only for the series whose
        // letter decides, so 7.72 and older stay final without restating the series number here.
        let letter_decides = suffix.is_none() && supported(version, Some("N4294967295"));
        return Err(match letter_decides {
            true => SavedChartSkip::VersionUnknown,
            false => SavedChartSkip::OldBuild,
        });
    }
    Ok(())
}

/// One window's ask for a trade's saved chart.
pub struct SavedChartRequest {
    /// The core that recorded the trade.
    pub core: CoreId,
    /// The report row's signed `ReportUID` — never `newRecID` or an order uid.
    pub report_uid: i64,
    /// Whether the Last and Mark lines are wanted too.
    pub with_prices: bool,
    /// Where the trade's prints are filed — the window's own replay address.
    pub address: ReplayAddress,
    /// Exchange-native market name.
    pub market: String,
    /// Where the answer goes. A dead receiver is a closed window, not an error.
    pub reply: Sender<SavedChartAnswer>,
}

/// The saved trades as they were filed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SavedTrades {
    /// How many usable prints the chart carried.
    pub prints: usize,
    /// The stretch filed — first to last print — or `None` when the chart carried none.
    pub covered: Option<(i64, i64)>,
}

/// A successful answer.
#[derive(Clone, Debug, Default)]
pub struct SavedChart {
    /// The trade section, `None` when the core did not send one.
    pub trades: Option<SavedTrades>,
    /// The Last and Mark lines, `None` when not asked for, not sent, or both empty.
    pub prices: Option<StoredPriceLines>,
}

/// Why a saved chart did not arrive. Each is a different sentence in the window; none of them is
/// remembered, so a later explicit open may ask again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SavedChartFailure {
    /// The core cannot reach the saved file now; it may be written later.
    FileUnavailable,
    /// The core refused. `diagnostic` is the core's own text, for the log only.
    Refused {
        /// The core's words, never rendered as the user's sentence.
        diagnostic: String,
    },
    /// The core did not answer in time.
    TimedOut,
    /// The connection changed, or the request could not be sent.
    Interrupted,
    /// The answer could not be read.
    InvalidResponse,
}

impl From<ReportChartError> for SavedChartFailure {
    fn from(error: ReportChartError) -> Self {
        match error {
            ReportChartError::FileUnavailable => Self::FileUnavailable,
            ReportChartError::TimedOut => Self::TimedOut,
            ReportChartError::Interrupted => Self::Interrupted,
            ReportChartError::InvalidResponse => Self::InvalidResponse,
            ReportChartError::Core(diagnostic) => Self::Refused { diagnostic },
        }
    }
}

impl std::fmt::Display for SavedChartFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FileUnavailable => f.write_str("file unavailable"),
            Self::Refused { diagnostic } => write!(f, "refused: {diagnostic}"),
            Self::TimedOut => f.write_str("timed out"),
            Self::Interrupted => f.write_str("interrupted"),
            Self::InvalidResponse => f.write_str("invalid response"),
        }
    }
}

/// One answer to a [`SavedChartRequest`].
pub type SavedChartAnswer = Result<SavedChart, SavedChartFailure>;

/// The saved trades as replay prints, ascending by time.
///
/// Times are already UTC: the core's chart carries `MoonTime`, never the core's local clock. A
/// row with no price, or a non-positive time, is not a print and is dropped.
///
/// Args:
///     rows: The chart's trade section.
///
/// Returns:
///     The prints, sorted, with the sign of each row's quantity as its side.
pub fn prints_of(rows: &[TradeHistoryRow]) -> Vec<Tick> {
    let mut ticks: Vec<Tick> = rows
        .iter()
        .filter(|row| row.unix_millis() > 0 && row.price.is_finite() && row.price > 0.0)
        .map(|row| Tick {
            time_ms: row.unix_millis() as f64,
            price: row.price,
            qty: row.quantity(),
            side: if row.is_buy() { Side::Buy } else { Side::Sell },
        })
        .collect();
    ticks.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
    ticks
}

/// The stretch the prints vouch for: first to last, nothing wider. Saved prints are the core's
/// whole record of that stretch, and nothing outside it.
///
/// Args:
///     ticks: Ascending prints.
///
/// Returns:
///     Inclusive bounds, or `None` without prints.
pub fn covered_by(ticks: &[Tick]) -> Option<(i64, i64)> {
    Some((ticks.first()?.time_ms as i64, ticks.last()?.time_ms as i64))
}

/// The saved Last and Mark series as one recorded stretch, the shape the price file's lines take.
///
/// One stretch over the hull of both series: inside a stretch the overlay replaces the rings'
/// points for both lines, and two stretches overlapping would let the second wipe what the first
/// laid. A series' points are kept as sent — no interpolation, no change filter — less any that is
/// not a price.
///
/// Args:
///     prices: The chart's price section.
///
/// Returns:
///     The lines, or `None` when neither series holds a usable point.
pub fn price_lines_of(prices: &ReportChartPrices) -> Option<StoredPriceLines> {
    let line = |points: &[moonproto::ReportChartPrice]| -> Vec<PricePoint> {
        let mut line: Vec<PricePoint> = points
            .iter()
            .filter(|p| p.time.unix_millis() > 0 && p.price.is_finite() && p.price > 0.0)
            .map(|p| PricePoint {
                time_ms: p.time.unix_millis() as f64,
                price: p.price,
            })
            .collect();
        line.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
        line
    };
    let last = line(prices.last_price.as_slice());
    let mark = line(prices.mark_price.as_slice());
    let ends = [last.first(), last.last(), mark.first(), mark.last()];
    let from_ms = ends.iter().flatten().map(|p| p.time_ms as i64).min()?;
    let to_ms = ends.iter().flatten().map(|p| p.time_ms as i64).max()?;
    Some(StoredPriceLines {
        spans: vec![StoredPriceSpan {
            from_ms,
            to_ms,
            last,
            mark,
        }],
    })
}

/// The sections a request asks for.
fn sections(with_prices: bool) -> ReportChartSections {
    match with_prices {
        true => ReportChartSections::TRADES | ReportChartSections::PRICES,
        false => ReportChartSections::TRADES,
    }
}

/// The log's word for the sections.
fn sections_label(with_prices: bool) -> &'static str {
    match with_prices {
        true => "trades+prices",
        false => "trades",
    }
}

/// Turn one chart into its answer, filing its trades on the way.
///
/// Args:
///     chart: The core's answer.
///     file: Files the prints over their stretch — the seam a test feeds without the worker.
///
/// Returns:
///     The answer for the window.
fn answer_of(chart: ReportChart, file: impl FnOnce(Vec<Tick>, (i64, i64))) -> SavedChart {
    let trades = chart.trades.map(|rows| {
        let ticks = prints_of(&rows);
        let covered = covered_by(&ticks);
        let prints = ticks.len();
        if let Some(covered) = covered {
            file(ticks, covered);
        }
        SavedTrades { prints, covered }
    });
    SavedChart {
        trades,
        prices: chart.prices.as_ref().and_then(price_lines_of),
    }
}

/// The one line per answer the channel promises.
fn answer_line(
    core: CoreId,
    report_uid: i64,
    with_prices: bool,
    answer: &SavedChartAnswer,
) -> String {
    let head = format!(
        "report-chart core={} uid={report_uid} sections={}",
        crate::feed::core_label(core),
        sections_label(with_prices)
    );
    match answer {
        Ok(chart) => {
            let trades = match chart.trades {
                Some(SavedTrades {
                    prints,
                    covered: Some((from_ms, to_ms)),
                }) => format!("{prints} filed={from_ms}..{to_ms}"),
                Some(SavedTrades { prints, .. }) => prints.to_string(),
                None => "none".to_string(),
            };
            let count = |line: fn(&StoredPriceSpan) -> usize| {
                chart
                    .prices
                    .as_ref()
                    .map(|lines| lines.spans.iter().map(line).sum::<usize>())
                    .unwrap_or(0)
            };
            format!(
                "{head} -> trades={trades} prices(last={} mark={})",
                count(|span| span.last.len()),
                count(|span| span.mark.len())
            )
        }
        Err(failure) => format!("{head} -> err={failure}"),
    }
}

/// Identity of one ask: asks with the same key share one ticket and one answer.
type AskKey = (CoreId, i64, bool);

/// What the thread is handed: the window's request and the client to send it through.
struct Job {
    request: SavedChartRequest,
    client: Arc<moonproto::MoonClient>,
}

/// One ticket in flight and everyone waiting on it.
struct Pending {
    key: AskKey,
    ticket: moonproto::ReportChartTicket,
    address: ReplayAddress,
    market: String,
    waiters: Vec<Sender<SavedChartAnswer>>,
}

/// The thread's inbox, starting the thread on first use.
fn inbox() -> Option<&'static Sender<Job>> {
    static INBOX: OnceLock<Option<Sender<Job>>> = OnceLock::new();
    INBOX
        .get_or_init(|| {
            let (tx, rx) = mpsc::channel::<Job>();
            match std::thread::Builder::new()
                .name("report-chart".into())
                .spawn(move || run(&rx))
            {
                Ok(_) => Some(tx),
                Err(error) => {
                    log::warn!("report-chart thread did not start: {error}");
                    None
                }
            }
        })
        .as_ref()
}

/// The thread: block while nothing is pending, poll every [`POLL`] while something is.
fn run(inbox: &Receiver<Job>) {
    let mut pending: Vec<Pending> = Vec::new();
    loop {
        let next = if pending.is_empty() {
            match inbox.recv() {
                Ok(job) => Some(job),
                Err(_) => return,
            }
        } else {
            match inbox.recv_timeout(POLL) {
                Ok(job) => Some(job),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        };
        for job in next
            .into_iter()
            .chain(std::iter::from_fn(|| inbox.try_recv().ok()))
        {
            admit(&mut pending, job);
        }
        poll(&mut pending);
    }
}

/// Join an ask to a ticket in flight, or send it.
///
/// Nothing answered is kept: the prints an answer filed are what makes a reopen local — its
/// replay then holds the trade and asks nothing — and a reopen that still lacks them, after a
/// Storage trim or on a core whose report database was replaced and reissued the same
/// `ReportUID` for another trade, must ask the core again rather than be told a stale answer.
fn admit(pending: &mut Vec<Pending>, job: Job) {
    let request = job.request;
    let key: AskKey = (request.core, request.report_uid, request.with_prices);
    if let Some(open) = pending.iter_mut().find(|open| open.key == key) {
        open.waiters.push(request.reply);
        return;
    }
    log::info!(
        "report-chart core={} uid={} sections={} market={} -> asked",
        crate::feed::core_label(request.core),
        request.report_uid,
        sections_label(request.with_prices),
        request.market
    );
    match job
        .client
        .reports()
        .request_chart(request.report_uid, sections(request.with_prices))
    {
        Ok(ticket) => pending.push(Pending {
            key,
            ticket,
            address: request.address,
            market: request.market,
            waiters: vec![request.reply],
        }),
        Err(error) => {
            log::warn!(
                "report-chart core={} uid={}: request not sent: {error}",
                crate::feed::core_label(request.core),
                request.report_uid
            );
            let _ = request.reply.send(Err(SavedChartFailure::Interrupted));
        }
    }
}

/// Resolve every ticket that has an answer, filing its trades, and keep the rest.
fn poll(pending: &mut Vec<Pending>) {
    pending.retain_mut(|open| {
        let answer = match open.ticket.try_result() {
            // Still downloading, or still queued: MoonProto holds a request made while the link
            // is not ready and sends it once it is. It resolves every ticket itself — a timeout
            // that starts when the request is sent and moves while pages arrive, an interruption
            // on a connection change, and a stopped runtime drops it — so nothing here cuts a
            // transfer that is still alive.
            Ok(None) => return true,
            Ok(Some(chart)) => Ok(answer_of(chart, |ticks, covered| {
                super::worker::file_saved_prints(&open.address, &open.market, ticks, covered);
            })),
            Err(error) => Err(SavedChartFailure::from(error)),
        };
        let (core, report_uid, with_prices) = open.key;
        let line = answer_line(core, report_uid, with_prices, &answer);
        match &answer {
            Ok(_) => log::info!("{line}"),
            Err(_) => log::warn!("{line}"),
        }
        for waiter in open.waiters.drain(..) {
            let _ = waiter.send(answer.clone());
        }
        false
    });
}

impl SessionManager {
    /// Ask a trade's core for its saved chart, if that core can answer.
    ///
    /// Returns at once; the answer arrives on `request.reply`. A core that is not connected,
    /// predates 7.73 N12, runs Compact, or has no live client is not asked, and one log line says
    /// which — the line a live check reads to confirm an older core was left alone.
    ///
    /// Args:
    ///     request: The trade, its address and where to answer.
    ///
    /// Returns:
    ///     `Ok` once queued, or why nothing was asked.
    pub fn request_saved_chart(&self, request: SavedChartRequest) -> Result<(), SavedChartSkip> {
        let core = request.core;
        let report_uid = request.report_uid;
        let verdict = self
            .store()
            .core(core)
            .filter(|data| matches!(data.status, crate::feed::ConnStatus::Ready))
            .ok_or(SavedChartSkip::NotConnected)
            .and_then(|data| {
                askable(
                    data.server_version,
                    data.server_version_suffix.as_deref(),
                    data.is_compact(),
                )
            })
            .and_then(|()| {
                self.market_source()
                    .core_client(core)
                    .ok_or(SavedChartSkip::NoClient)
            });
        let client = match verdict {
            Ok(client) => client,
            Err(skip) => {
                // A passing reason is asked about again as the core comes back, so it would repeat
                // per replay answer; only a final one earns the info line a live check reads.
                let level = match skip.passes() {
                    true => log::Level::Debug,
                    false => log::Level::Info,
                };
                log::log!(
                    level,
                    "report-chart core={} uid={report_uid}: not asked ({})",
                    crate::feed::core_label(core),
                    skip.as_str()
                );
                return Err(skip);
            }
        };
        let Some(inbox) = inbox() else {
            return Err(SavedChartSkip::NoClient);
        };
        let reply = request.reply.clone();
        if inbox.send(Job { request, client }).is_err() {
            let _ = reply.send(Err(SavedChartFailure::Interrupted));
        }
        Ok(())
    }
}
