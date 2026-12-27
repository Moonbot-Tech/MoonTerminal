//! Demand-driven core chart archive.
//!
//! A live trades subscription only starts filling MoonProto's retained rings once the client is
//! connected, so a chart opened later shows crosses, liquidations and the price line beginning at
//! connect time and nothing before it. The core, however, already holds that history. One
//! `request_chart` per open market pulls it and MoonProto merges it into the SAME retained rings
//! the chart already reads — deduplicated against the live tail, oldest row first. Once the core
//! answered, the same market's ChartServer archive deepens it further: see [`server`].
//!
//! This module owns only the DEMAND side: who asks and when to stop asking. The archive arrives as
//! `Event::MarketHistory`, which the feed turns into
//! [`MarketDirtyFlags::HISTORY_ARCHIVE`](crate::feed::MarketDirtyFlags::HISTORY_ARCHIVE) so open
//! charts re-read their window; see [`super::bump_market_revisions`].
//!
//! # Why there is no resend timer here
//!
//! The obvious design — "re-ask if no `Ready` arrives within a minute" — is wrong against this
//! server. MoonProto's `poll_market_history` keeps a request registered and re-issues the WHOLE
//! archive every 15 seconds of silence, with no attempt cap, and emits no `Failed` for a core that
//! simply never answers (`runtime_loop/pending.rs`). A terminal-side resend therefore does not
//! replace a lost request; it adds a second endlessly-retrying multi-megabyte transfer beside the
//! first. Retry belongs to MoonProto, so this module sends at most once per installed client and
//! core process, then stops. If that request never completes, the market keeps live-only history
//! until the next reconnect — which installs a new client, bumps [`SharedMoonClient`]'s epoch, and
//! asks again — or until the core restarts: the feed keeps its client across a same-market
//! restart, and once MoonProto confirms the new process the session tells this gate
//! ([`ArchiveGate::new_process`]). Markets the departed process answered are asked of the new one
//! again — its own archive, then ChartServer — which fills the restart's hole; requests MoonProto
//! still owns are left to it, because it re-sends an unanswered request to the new process itself
//! and a second send here would be exactly the duplicate transfer this section forbids. A sleep
//! of the computer is treated the same way ([`crate::util::wake`]): the feed resumes under the
//! kept client with a hole the live tail never saw, so every provider's answered markets are
//! reopened once per wake ([`GateState::catch_up_wake`]) and asked again — archive, then
//! ChartServer, whose trades and ten hours of mini-candles cover most of a night.
//! The one exception is a ChartServer request the core answered "busy" (503): that is an answer,
//! not silence, so it is asked again a few seconds later, a bounded number of times.
//!
//! # Why the demand lives on the chart read path
//!
//! The natural-looking home is the front where a market becomes wanted
//! (`session::coordinator::set_open`), which already fires once per market. It is the wrong one:
//! that front is crossed while a restored layout still has no connected client, and the request
//! needs a live snapshot. Readiness is asynchronous, so the demand has to be re-offered until it
//! can be met — which is what a read path naturally does, and why the sibling CoinCard requests
//! live there too. The gate below is that readiness retry, not a scheduler.
//!
//! # Waiting for the answer
//!
//! The tuner's tape stage files what the ring holds into its tiles and sends the rest to the
//! venue, so a ring copied before the archive lands costs the venue the whole stretch the archive
//! would have held — and a venue with no route (Bybit, Hyperliquid) answers Missing. That reader
//! therefore waits for the core's answer ([`ArchiveGate::request_and_wait`]), bounded by
//! [`ARCHIVE_WAIT`], and for the ChartServer download the answer sets off. Only the FIRST answer
//! per market, client, core process and wake is ever waited for: once it is [`Outcome::Answered`] the
//! ring holds the archive plus the live tail since, and every later row of that market copies at
//! once. The same holds once one wait ran out ([`Outcome::Overdue`]): a core older than Moonbot
//! 7.73 N5 never answers MoonProto's archive request at all, and without that mark every later row
//! of such a market would sit out the whole wait again. The answer reaches the gate through the
//! core's feed (`FeedMsg::ChartArchiveAnswered`), from any core — not through the chart's dirty
//! flags, which only an elected provider with an open chart raises.
//!
//! [`SharedMoonClient`]: crate::feed::SharedMoonClient

mod server;

use std::collections::{HashMap, HashSet};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use moonproto::MoonClient;

use super::market_diag;
use crate::feed::ChartArchiveAnswer;
use crate::session::CoreId;
pub use server::ServerChartResult;
use server::{ManualAsk, SERVER_IN_FLIGHT, Server};
pub(super) use server::{ManualRefusal, wanted as server_chart_wanted};

/// Wait before retrying a request the client REFUSED to send.
///
/// This is not the server saying no — it is `MoonClient` rejecting locally, because its own fresh
/// snapshot does not (yet) place the market in the retained trades scope, or because its runtime
/// has stopped. The first resolves within seconds of connecting, so the wait is short.
const ARCHIVE_SEND_RETRY: Duration = Duration::from_secs(3);

/// Refusals per market and client epoch before giving up until the next reconnect or restart.
///
/// A refusal costs nothing on the wire, but once the runtime is gone every refusal repeats, one
/// per open chart every [`ARCHIVE_SEND_RETRY`]. About a minute of trying is enough.
const ARCHIVE_MAX_REFUSALS: u32 = 20;

/// Minimum spacing between archive sends, across every provider and market.
///
/// Restoring a saved layout opens every chart in the same frame, and each archive is a separate
/// multi-megabyte transfer that MoonProto merges on ONE history-worker thread — the same thread
/// that feeds every market's live tail. Firing them together stalls it. Spacing the sends costs a
/// few hundred milliseconds of history arriving later and keeps the live tail moving.
const ARCHIVE_SEND_SPACING: Duration = Duration::from_millis(200);

pub(crate) use moon_market_record::ids::ARCHIVE_WAIT;

/// How long [`ArchiveGate::request_and_wait`] sleeps between looks at its own client: an answer
/// wakes it at once, a reconnect only shows on the next look.
const WAIT_SLICE: Duration = Duration::from_millis(250);

/// What became of this market's archive request under one installed client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// The client took the request. MoonProto owns it from here, retry included, so this is final
    /// for this client whether or not `Ready` ever arrives.
    Accepted,
    /// The core answered an accepted request — merged it into the retained rings, or failed it.
    /// Final for this client like [`Self::Accepted`]; the difference is that nobody waits on it.
    Answered,
    /// Accepted, and a reader already waited the full [`ARCHIVE_WAIT`] for it in vain. Nobody
    /// waits on it again under this client; a late answer still moves it to [`Self::Answered`].
    Overdue,
    /// The client refused to send it. Bounded and spaced; a refusal cannot exist without the time
    /// it happened, which is why this carries both.
    Refused { count: u32, at: Instant },
    /// Answered or refused by a core process that has since restarted on the same market, under
    /// the client the feed kept ([`ArchiveGate::new_process`]), or before the computer slept
    /// ([`GateState::catch_up_wake`]): asked again.
    Restarted,
}

/// One market's archive-request state for one installed client.
struct ArchiveRequest {
    /// The [`crate::feed::SharedMoonClient`] epoch this state describes. A different epoch is a
    /// different client with empty retained rings, so the archive must be asked for again.
    epoch: u64,
    /// The core's own archive (`request_chart`).
    outcome: Outcome,
    /// The ChartServer archive, asked once [`Self::outcome`] is answered.
    server: Server,
}

impl ArchiveRequest {
    /// A market's state right after its core archive was claimed or refused, before any
    /// ChartServer request.
    fn new(epoch: u64, outcome: Outcome) -> Self {
        Self {
            epoch,
            outcome,
            server: Server::Unasked,
        }
    }

    /// Whether a ChartServer request may go out now: the core's own archive answered and the
    /// ChartServer half is due.
    fn server_due(&self, now: Instant) -> bool {
        self.outcome == Outcome::Answered && self.server.due(now)
    }
}

/// How [`ArchiveGate::request_and_wait`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArchiveWait {
    /// The core answered: the rings hold whatever archive it had.
    Answered,
    /// The client refused to send; nothing is coming under this client for now.
    Refused,
    /// The deadline passed first, now or on an earlier wait for the same market under this
    /// client. MoonProto keeps the request and may still merge it later.
    TimedOut,
    /// The client was replaced while waiting — a reconnect. Its rings are not the ones to copy.
    Superseded,
}

/// Everything the archive demand side remembers, behind one lock.
///
/// The per-market state and the send clock are always consulted together on the same pass, so they
/// share a lock rather than nesting two.
#[derive(Default)]
pub(super) struct ArchiveGate {
    state: Mutex<GateState>,
    /// Signalled on every [`Outcome::Answered`] and on every send, for
    /// [`ArchiveGate::request_and_wait`].
    changed: Condvar,
}

#[derive(Default)]
struct GateState {
    /// Per provider, then per market, so the hot lookup can borrow the market name instead of
    /// allocating a key on every chart read.
    markets: HashMap<CoreId, HashMap<String, ArchiveRequest>>,
    /// When the last archive request of ANY market went out.
    last_send: Option<Instant>,
    /// Providers that refused ChartServer for every market, with the client epoch they refused
    /// under: a reconnect may meet an updated core, and a confirmed restart clears the entry for
    /// the same reason — the new process may run another build or licence.
    server_off: HashMap<CoreId, u64>,
    /// Manual ChartServer loads waiting for their answer, by provider and MoonProto ticket.
    manual: HashMap<(CoreId, u64), ManualAsk>,
    /// Answered manual loads, for the toast that reports each one.
    results: Vec<ServerChartResult>,
    /// The [`crate::util::wake::epoch`] every provider's markets were last reopened for.
    woke: u64,
}

impl GateState {
    /// The computer woke since the markets were last reopened for a wake: every provider's are
    /// reopened as a restart reopens one provider's ([`reopen_markets`]), so the next read of
    /// each open chart asks its core again and MoonProto splices the archive over the hole the
    /// sleep left. Checked under the lock [`ArchiveGate::request`] already holds: one atomic load
    /// per chart read, the walk only once per wake.
    fn catch_up_wake(&mut self, wake: u64) {
        if self.woke == wake {
            return;
        }
        self.woke = wake;
        let reopened: usize = self.markets.values_mut().map(reopen_markets).sum();
        market_diag(format!(
            "chart archive: woke from sleep, {reopened} market(s) to ask again"
        ));
    }

    /// The market's state under `epoch`, if it has one.
    fn current(&self, provider: CoreId, market: &str, epoch: u64) -> Option<&ArchiveRequest> {
        self.markets
            .get(&provider)
            .and_then(|markets| markets.get(market))
            .filter(|request| request.epoch == epoch)
    }

    /// The market's state under `epoch`, mutably.
    fn current_mut(
        &mut self,
        provider: CoreId,
        market: &str,
        epoch: u64,
    ) -> Option<&mut ArchiveRequest> {
        self.markets
            .get_mut(&provider)
            .and_then(|markets| markets.get_mut(market))
            .filter(|request| request.epoch == epoch)
    }

    /// Whether this provider may be asked for a ChartServer archive under `epoch`: it did not
    /// refuse ChartServer for every market, and fewer than [`SERVER_IN_FLIGHT`] of its downloads
    /// are under way.
    fn server_open(&self, provider: CoreId, epoch: u64) -> bool {
        if self.server_off.get(&provider) == Some(&epoch) {
            return false;
        }
        let in_flight = self.markets.get(&provider).map_or(0, |markets| {
            markets
                .values()
                .filter(|request| {
                    request.epoch == epoch
                        && matches!(
                            request.server,
                            Server::Sending { .. } | Server::Accepted { .. }
                        )
                })
                .count()
        });
        in_flight < SERVER_IN_FLIGHT
    }
}

/// Why this market was or was not asked, so a diagnostic can name the reason instead of leaving
/// "nothing happened" indistinguishable from "deliberately skipped".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    /// No state for this market under this client — never asked.
    SendFirst,
    /// State exists but belongs to a superseded client.
    SendNewClient,
    /// The core process that answered restarted under the same client, or the computer slept.
    SendNewProcess,
    /// A refusal whose retry window has elapsed.
    SendRetryRefusal,
    /// Already accepted by this client; MoonProto owns it.
    SkipAccepted,
    /// Refused recently; still inside the retry window.
    SkipRefusalWindow,
    /// Refused too many times for this client.
    SkipRefusalCap,
}

impl Decision {
    fn sends(self) -> bool {
        matches!(
            self,
            Self::SendFirst | Self::SendNewClient | Self::SendNewProcess | Self::SendRetryRefusal
        )
    }
}

/// Whether this market may be asked again, given what is already known about it.
///
/// `None`, or state belonging to a superseded client, always may: a new client means empty
/// retained rings.
fn decide(state: Option<&ArchiveRequest>, epoch: u64, now: Instant) -> Decision {
    let Some(state) = state else {
        return Decision::SendFirst;
    };
    if state.epoch != epoch {
        return Decision::SendNewClient;
    }
    match state.outcome {
        Outcome::Accepted | Outcome::Answered | Outcome::Overdue => Decision::SkipAccepted,
        Outcome::Refused { count, .. } if count >= ARCHIVE_MAX_REFUSALS => Decision::SkipRefusalCap,
        Outcome::Refused { at, .. } if now.duration_since(at) < ARCHIVE_SEND_RETRY => {
            Decision::SkipRefusalWindow
        }
        Outcome::Refused { .. } => Decision::SendRetryRefusal,
        Outcome::Restarted => Decision::SendNewProcess,
    }
}

/// Reopen one provider's markets after its session broke under the kept client — a core restart
/// ([`ArchiveGate::new_process`]) or a sleep ([`GateState::catch_up_wake`]); returns how many will
/// be asked again.
///
/// Answered and refused markets become [`Outcome::Restarted`], asked again on their next read.
/// An accepted, unanswered request stays MoonProto's, which re-sends it itself; so does a
/// ChartServer download in flight. Any other ChartServer half returns to unasked, so it follows
/// the new core archive in the usual order.
fn reopen_markets(markets: &mut HashMap<String, ArchiveRequest>) -> usize {
    let mut reopened = 0usize;
    for request in markets.values_mut() {
        if matches!(request.outcome, Outcome::Answered | Outcome::Refused { .. }) {
            request.outcome = Outcome::Restarted;
            reopened += 1;
        }
        if !matches!(
            request.server,
            Server::Sending { .. } | Server::Accepted { .. }
        ) {
            request.server = Server::Unasked;
        }
    }
    reopened
}

/// Whether enough time has passed since the previous archive send of any market.
fn spacing_allows(last_send: Option<Instant>, now: Instant) -> bool {
    last_send.is_none_or(|previous| now.duration_since(previous) >= ARCHIVE_SEND_SPACING)
}

impl ArchiveGate {
    /// Whether an answered core has no pending or retryable ChartServer work.
    /// A different reader reaching its deadline does not finish an accepted download.
    pub(super) fn replay_settled(&self, provider: CoreId, market: &str, epoch: u64) -> bool {
        let state = self.state.lock().expect("archive gate poisoned");
        state
            .current(provider, market, epoch)
            .is_some_and(|request| {
                request.outcome == Outcome::Answered
                    && !matches!(
                        request.server,
                        Server::Sending { .. } | Server::Accepted { .. }
                    )
                    && (state.server_off.get(&provider) == Some(&epoch)
                        || request.server.retry_at(Instant::now()).is_none())
            })
    }

    /// When local demand should be re-offered; accepted requests stay owned by MoonProto.
    /// A capped refusal is final for its client, while spacing and readiness refusals are not.
    /// A market whose core archive answered is re-offered for its ChartServer half while that is
    /// due — at once, or after a busy core's retry wait.
    pub(super) fn retry_at(
        &self,
        provider: CoreId,
        market: &str,
        epoch: u64,
        now: Instant,
    ) -> Option<Instant> {
        let state = self.state.lock().expect("archive gate poisoned");
        let request = state.current(provider, market, epoch);
        let spacing = state
            .last_send
            .map_or(now, |last| last + ARCHIVE_SEND_SPACING);
        match request.map(|request| (request.outcome, request.server)) {
            // A core that refused ChartServer for every market is not re-offered; a full in-flight
            // cap is, after a busy core's wait, so a reader that only reads on its own schedule
            // still comes back once a download finishes (the core answers each within ten
            // seconds, 504 at worst) without re-reading on every spacing tick meanwhile.
            Some((Outcome::Answered, server))
                if state.server_off.get(&provider) != Some(&epoch) =>
            {
                let cap = if state.server_open(provider, epoch) {
                    spacing
                } else {
                    now + server::SERVER_BUSY_RETRY
                };
                server.retry_at(now).map(|due| due.max(cap).max(now))
            }
            Some((Outcome::Accepted | Outcome::Answered | Outcome::Overdue, _)) => None,
            Some((Outcome::Refused { count, .. }, _)) if count >= ARCHIVE_MAX_REFUSALS => None,
            Some((Outcome::Refused { at, .. }, _)) => {
                Some((at + ARCHIVE_SEND_RETRY).max(spacing).max(now))
            }
            Some((Outcome::Restarted, _)) | None => Some(spacing.max(now)),
        }
    }

    /// Ask `client` for `market`'s accumulated chart archive, at most once per installed client,
    /// core process and wake, and — once that answered — for the ChartServer archive of the same
    /// market.
    ///
    /// Called from the chart history read, so the settled case — "already asked" — must stay cheap:
    /// one lock and one borrowed-key lookup, no allocation. Failures are diagnostics, not something
    /// the caller can act on; the chart keeps rendering live history either way.
    pub(super) fn request(&self, provider: CoreId, market: &str, client: &MoonClient, epoch: u64) {
        let now = Instant::now();
        // Claim the send under the lock, then RELEASE it before touching the client: the request
        // walks MoonProto's snapshot and posts to its runtime thread.
        //
        // The per-market entry is not written until phase two, so between the two the market looks
        // unasked. What closes that window is the spacing stamp taken here: a second caller for the
        // same market is turned away by it for [`ARCHIVE_SEND_SPACING`], while the send in between
        // is a synchronous local post that returns in microseconds.
        let (decision, claimed, server_candidate) = {
            let mut state = self.state.lock().expect("archive gate poisoned");
            state.catch_up_wake(crate::util::wake::epoch());
            let previous = state
                .markets
                .get(&provider)
                .and_then(|markets| markets.get(market));
            let decision = decide(previous, epoch, now);
            let server_candidate = !decision.sends()
                && previous.is_some_and(|request| request.server_due(now))
                && state.server_open(provider, epoch);
            let claimed = decision.sends() && spacing_allows(state.last_send, now);
            // Spacing is checked LAST, and its timestamp is written only for a send that actually
            // goes out: bumping it on a rejected attempt would push the next allowed send further
            // away on every frame and nothing would ever be sent.
            if claimed {
                state.last_send = Some(now);
            }
            (decision, claimed, server_candidate)
        };
        if server_candidate {
            self.request_server(provider, market, client, epoch);
            return;
        }
        if !claimed {
            // Throttled, and the reason is named: a repeat of an already-accepted market and a
            // market held back by spacing look identical from the outside, and telling them apart
            // is the whole point of this line.
            if super::market_diag_enabled()
                && super::market_diag_due(
                    format!("archive-skip:{provider}:{market}"),
                    Duration::from_secs(5),
                )
            {
                market_diag(format!(
                    "chart archive skipped {market} provider={provider} epoch={epoch}: {}",
                    if decision.sends() {
                        "spacing"
                    } else {
                        match decision {
                            Decision::SkipAccepted => "already accepted by this client",
                            Decision::SkipRefusalWindow => "refusal retry window",
                            Decision::SkipRefusalCap => "refusal cap",
                            _ => "unreachable",
                        }
                    }
                ));
            }
            return;
        }

        let result = client.history().request_chart(market);
        let refusals = {
            let mut state = self.state.lock().expect("archive gate poisoned");
            let markets = state.markets.entry(provider).or_default();
            // Carry the refusal count forward, but only from state for THIS client: a reconnect
            // between the claim and here starts the count over, as it should.
            let carried = match markets.get(market) {
                Some(previous) if previous.epoch == epoch => match previous.outcome {
                    Outcome::Refused { count, .. } => count,
                    Outcome::Accepted
                    | Outcome::Answered
                    | Outcome::Overdue
                    | Outcome::Restarted => 0,
                },
                _ => 0,
            };
            // A ChartServer download still in flight across a restart is MoonProto's to finish:
            // its answer is matched by ticket, so it must not be dropped for the re-ask, or it
            // would land on the new core-archive request as though the core had answered.
            let in_flight = markets
                .get(market)
                .filter(|previous| previous.epoch == epoch)
                .map(|previous| previous.server)
                .filter(|server| {
                    matches!(server, Server::Sending { .. } | Server::Accepted { .. })
                });
            let outcome = match &result {
                Ok(_) => Outcome::Accepted,
                Err(_) => Outcome::Refused {
                    count: carried + 1,
                    at: now,
                },
            };
            let mut request = ArchiveRequest::new(epoch, outcome);
            if let Some(server) = in_flight {
                request.server = server;
            }
            markets.insert(market.to_string(), request);
            carried + 1
        };
        self.changed.notify_all();
        match result {
            Ok(ticket) => market_diag(format!(
                "chart archive requested {market} provider={provider} epoch={epoch} \
                 why={decision:?} ticket={}",
                ticket.id()
            )),
            Err(e) => market_diag(format!(
                "chart archive request refused {market} provider={provider} \
                 ({refusals}/{ARCHIVE_MAX_REFUSALS}): {e}"
            )),
        }
    }

    /// Ask `client` for `market`'s ChartServer archive — the half that follows the core's own.
    ///
    /// Reached only for a candidate found under the lock. The core's switch is read from the
    /// client's snapshot outside the lock, then the send is claimed again under it — another
    /// reader may have claimed it meanwhile — and posted with the lock released.
    ///
    /// A market found switched off is marked [`Server::SwitchedOff`] and reopened by
    /// [`Self::switch_turned_on`] when the core's config arrives with the switch on: the coin menu
    /// hides the manual row while the switch is on, so nothing else would load it.
    fn request_server(&self, provider: CoreId, market: &str, client: &MoonClient, epoch: u64) {
        if !server::wanted(client) {
            let mut state = self.state.lock().expect("archive gate poisoned");
            if let Some(request) = state
                .current_mut(provider, market, epoch)
                .filter(|request| request.server == Server::Unasked)
            {
                request.server = Server::SwitchedOff;
                drop(state);
                self.changed.notify_all();
                market_diag(format!(
                    "chart server archive skipped {market} provider={provider}: switched off on the core"
                ));
            }
            return;
        }
        let now = Instant::now();
        let tries = {
            let mut state = self.state.lock().expect("archive gate poisoned");
            if !spacing_allows(state.last_send, now) || !state.server_open(provider, epoch) {
                return;
            }
            let Some(request) = state
                .current_mut(provider, market, epoch)
                .filter(|request| request.server_due(now))
            else {
                return;
            };
            let tries = request.server.tries().saturating_add(1);
            request.server = Server::Sending { tries };
            state.last_send = Some(now);
            tries
        };
        let result = client.history().request_server_chart(market);
        {
            let mut state = self.state.lock().expect("archive gate poisoned");
            if let Some(request) = state
                .current_mut(provider, market, epoch)
                .filter(|request| matches!(request.server, Server::Sending { .. }))
            {
                request.server = match &result {
                    Ok(ticket) => Server::Accepted {
                        ticket: ticket.id(),
                        tries,
                        waited: false,
                    },
                    Err(_) => Server::Skipped,
                };
            }
        }
        self.changed.notify_all();
        match result {
            Ok(ticket) => market_diag(format!(
                "chart server archive requested {market} provider={provider} epoch={epoch} \
                 try={tries} ticket={}",
                ticket.id()
            )),
            Err(e) => market_diag(format!(
                "chart server archive request refused {market} provider={provider}: {e}"
            )),
        }
    }

    /// Load `market`'s ChartServer archive through `client` now, on the user's word: no switch,
    /// no spacing, no once-per-client rule. The answer is queued for [`Self::take_results`].
    ///
    /// Only once the market's own core archive has answered under this client: that answer
    /// proves the core takes the archive command (7.73 N5 and newer). An older core drops the
    /// command without a word, MoonProto would repeat it every fifteen seconds for good, and the
    /// user would wait for a toast that never comes; a 7.73 N5 core answers ChartServer with 400,
    /// which the toast explains.
    ///
    /// Args:
    ///     provider: The core whose client holds the chart's rings.
    ///     core: The core the user clicked, named in the result.
    ///     market: Exchange-native market name.
    ///     client: `provider`'s installed client.
    ///     epoch: The client slot epoch `client` was installed under.
    ///
    /// Errors:
    ///     [`ManualRefusal::NotReady`] before the core archive answered; otherwise the client's
    ///     refusal to send (the market is not in its trades scope, or the client stopped).
    pub(super) fn request_manual(
        &self,
        provider: CoreId,
        core: CoreId,
        market: &str,
        client: &MoonClient,
        epoch: u64,
    ) -> Result<(), ManualRefusal> {
        let answered = self
            .state
            .lock()
            .expect("archive gate poisoned")
            .current(provider, market, epoch)
            .is_some_and(|request| request.outcome == Outcome::Answered);
        if !answered {
            return Err(ManualRefusal::NotReady);
        }
        let ticket = client
            .history()
            .request_server_chart(market)
            .map_err(|error| ManualRefusal::Client(error.to_string()))?;
        self.state
            .lock()
            .expect("archive gate poisoned")
            .manual
            .insert(
                (provider, ticket.id()),
                ManualAsk {
                    core,
                    market: market.to_string(),
                },
            );
        log::info!(
            "chart server archive {market}: manual load asked through core {} (ticket {})",
            crate::feed::core_label(provider),
            ticket.id()
        );
        Ok(())
    }

    /// Answered manual loads since the last call, oldest first.
    pub(super) fn take_results(&self) -> Vec<ServerChartResult> {
        std::mem::take(&mut self.state.lock().expect("archive gate poisoned").results)
    }

    /// The core answered request `ticket` for `market` — merged or failed — on `provider`'s feed,
    /// from the client installed under `epoch`.
    ///
    /// A manual load is matched by its ticket and queued for its toast. Otherwise the ticket tells
    /// the market's ChartServer download from its core archive; anything that is not the former is
    /// the latter. Only an [`Outcome::Accepted`] or [`Outcome::Overdue`] core request of that same
    /// epoch moves. A network reconnect keeps the provider's slot and bumps its epoch without
    /// forgetting the gate's entries, so an answer the previous connection sent can still be in
    /// the feed channel when the new client's request for the same market is already recorded;
    /// matched on the market alone it would settle a request the new core has not answered. An
    /// answer for a market this gate never sent, or already forgot, belongs to nobody waiting here.
    pub(super) fn answered(
        &self,
        provider: CoreId,
        market: &str,
        epoch: u64,
        ticket: u64,
        answer: &ChartArchiveAnswer,
    ) {
        let moved = {
            let mut state = self.state.lock().expect("archive gate poisoned");
            if let Some(ask) = state.manual.remove(&(provider, ticket)) {
                log::info!(
                    "chart server archive {} (manual, core {}): {answer:?}",
                    ask.market,
                    crate::feed::core_label(provider)
                );
                state.results.push(ServerChartResult {
                    core: ask.core,
                    market: ask.market,
                    answer: answer.clone(),
                });
                return;
            }
            let refuses_core_wide = answer.refuses_core_wide();
            let Some(request) = state.current_mut(provider, market, epoch) else {
                return;
            };
            match request.server {
                Server::Accepted {
                    ticket: asked,
                    tries,
                    ..
                } if asked == ticket => {
                    request.server = if answer.is_busy() {
                        Server::Busy {
                            tries,
                            at: Instant::now(),
                        }
                    } else {
                        Server::Answered
                    };
                    log::info!(
                        "chart server archive {market} core {}: {answer:?}",
                        crate::feed::core_label(provider)
                    );
                    if refuses_core_wide {
                        state.server_off.insert(provider, epoch);
                        log::info!(
                            "core {} refuses ChartServer downloads for this connection",
                            crate::feed::core_label(provider)
                        );
                    }
                    true
                }
                _ if matches!(request.outcome, Outcome::Accepted | Outcome::Overdue) => {
                    request.outcome = Outcome::Answered;
                    true
                }
                _ => false,
            }
        };
        if moved {
            self.changed.notify_all();
        }
    }

    /// [`Self::request`], then block until the core answers it — and the ChartServer download its
    /// answer sets off — or `deadline` passes.
    ///
    /// For a reader that COPIES the ring rather than rendering it live — the tuner's tape stage:
    /// a chart re-reads its window on the archive flag, a copy taken before the answer is final.
    /// Returns at once when the market was answered earlier under this client, when an earlier
    /// wait for it already ran out ([`Outcome::Overdue`]), or when the client refuses to send;
    /// spacing only delays the send, so a throttled request is retried until the deadline. `is_current` says whether `client` is still the one installed under `epoch`: a
    /// reconnect replaces it without telling the gate, and a send through the dead client would
    /// overwrite whatever the new one has already asked.
    pub(super) fn request_and_wait(
        &self,
        provider: CoreId,
        market: &str,
        client: &MoonClient,
        epoch: u64,
        deadline: Instant,
        is_current: impl Fn() -> bool,
    ) -> ArchiveWait {
        // One request() serves both halves: it decides by the market's state which one is due.
        self.wait_for_answer(
            provider,
            market,
            epoch,
            deadline,
            is_current,
            (
                || self.request(provider, market, client, epoch),
                || self.request(provider, market, client, epoch),
            ),
        )
    }

    /// The loop behind [`Self::request_and_wait`], with the sends passed in so the waiting can be
    /// tested without a live client: `sends.0` asks the core's archive, `sends.1` offers the
    /// ChartServer half once the core answered.
    fn wait_for_answer<Send: FnMut(), SendServer: FnMut()>(
        &self,
        provider: CoreId,
        market: &str,
        epoch: u64,
        deadline: Instant,
        is_current: impl Fn() -> bool,
        sends: (Send, SendServer),
    ) -> ArchiveWait {
        let (mut send, mut send_server) = sends;
        // Whether this reader has seen its own request recorded. Until then a missing entry is a
        // send still held back by spacing, and asking again is right; after it, a missing entry
        // means the gate forgot the provider — a respawn or a departed core — and asking again
        // would send through a client on its way out and record a claim under an epoch the next
        // slot starts over with.
        let mut seen = false;
        // Whether this reader already offered the ChartServer half; a half that stays unasked
        // after the offer (spacing, switched off) does not hold the copy back.
        let mut offered_server = false;
        loop {
            if !is_current() {
                return ArchiveWait::Superseded;
            }
            if !seen {
                send();
            }
            let mut state = self.state.lock().expect("archive gate poisoned");
            let now = Instant::now();
            let found = state
                .current(provider, market, epoch)
                .map(|request| (request.outcome, request.server));
            // A missing entry only means "gone" once this reader has seen its own recorded.
            let gone = found.is_none() && seen;
            seen |= found.is_some();
            match found {
                // The core restarted under this client while the reader waited: the client is the
                // same live one, so ask the new process, then wait for its answer as for any.
                Some((Outcome::Restarted, _)) if now < deadline => {
                    drop(state);
                    send();
                    let state = self.state.lock().expect("archive gate poisoned");
                    if state
                        .current(provider, market, epoch)
                        .is_some_and(|request| request.outcome == Outcome::Restarted)
                    {
                        // Held back by spacing: wait a slice rather than spin on the send.
                        drop(
                            self.changed
                                .wait_timeout(state, WAIT_SLICE.min(deadline - now))
                                .expect("archive gate poisoned"),
                        );
                    }
                }
                Some((Outcome::Answered, server)) => {
                    if server == Server::Unasked && !offered_server {
                        offered_server = true;
                        drop(state);
                        send_server();
                        continue;
                    }
                    if !server.holds_a_reader() {
                        return ArchiveWait::Answered;
                    }
                    if now >= deadline {
                        // The core's archive is in the ring; only the deeper download is late.
                        // The next reader of the market copies at once.
                        if let Some(request) = state.current_mut(provider, market, epoch) {
                            if let Server::Accepted { ticket, tries, .. } = request.server {
                                request.server = Server::Accepted {
                                    ticket,
                                    tries,
                                    waited: true,
                                };
                            }
                        }
                        return ArchiveWait::Answered;
                    }
                    let slice = WAIT_SLICE.min(deadline - now);
                    drop(
                        self.changed
                            .wait_timeout(state, slice)
                            .expect("archive gate poisoned"),
                    );
                }
                Some((Outcome::Refused { .. }, _)) => return ArchiveWait::Refused,
                Some((Outcome::Overdue, _)) => return ArchiveWait::TimedOut,
                None if gone => return ArchiveWait::Superseded,
                found if now >= deadline => {
                    // Only a request this client took can be overdue: an unsent one (spacing)
                    // is still asked by the next reader.
                    if found.map(|(outcome, _)| outcome) == Some(Outcome::Accepted) {
                        if let Some(request) = state.current_mut(provider, market, epoch) {
                            request.outcome = Outcome::Overdue;
                        }
                    }
                    return ArchiveWait::TimedOut;
                }
                // Sent and not answered yet, or not sent yet. Either way wait for a change, but
                // only one slice at a time: a reconnect replaces the client without a word to the
                // gate, and the loop must notice it well before the deadline.
                _ => {
                    let slice = WAIT_SLICE.min(deadline - now);
                    drop(
                        self.changed
                            .wait_timeout(state, slice)
                            .expect("archive gate poisoned"),
                    );
                }
            }
        }
    }

    /// `provider`'s core process restarted on the same market and MoonProto confirmed the new
    /// process on the client the feed kept.
    ///
    /// A respawn used to forget the provider; the kept client keeps its epoch, so the restart is
    /// told here instead, sorting each market by who owns its request now:
    ///
    /// - answered or refused by the departed process: [`Outcome::Restarted`], asked of the new
    ///   process on the next read — its archive covers the time the restart cost the live tail;
    /// - accepted and not answered: left as is. MoonProto keeps that request and re-sends the whole
    ///   archive to the new process after fifteen idle seconds (`runtime_loop/pending.rs`), and its
    ///   answer settles the entry as before; a second send would be a second transfer;
    /// - a ChartServer download in flight, and manual loads: left to MoonProto the same way, still
    ///   matched by ticket. Any other ChartServer half returns to unasked, so it follows the new
    ///   core archive in the usual order.
    ///
    /// The core-wide ChartServer refusal goes too: the new process may run another build or
    /// licence.
    pub(super) fn new_process(&self, provider: CoreId) {
        let reopened = {
            let mut state = self.state.lock().expect("archive gate poisoned");
            state.server_off.remove(&provider);
            state.markets.get_mut(&provider).map_or(0, reopen_markets)
        };
        self.changed.notify_all();
        market_diag(format!(
            "chart archive provider={provider} restarted: {reopened} market(s) to ask again"
        ));
    }

    /// `provider`'s core arrived with its ChartServer switch on: markets held back by it while it
    /// was off become due again, and load on their next read.
    ///
    /// Driven by the core's config message, which arrives only when its settings change, so the
    /// chart read path never reads the switch for a market that is already settled.
    pub(super) fn switch_turned_on(&self, provider: CoreId) {
        let reopened = {
            let mut state = self.state.lock().expect("archive gate poisoned");
            state.markets.get_mut(&provider).map_or(0, |markets| {
                markets
                    .values_mut()
                    .filter(|request| request.server == Server::SwitchedOff)
                    .map(|request| request.server = Server::Unasked)
                    .count()
            })
        };
        if reopened > 0 {
            self.changed.notify_all();
            market_diag(format!(
                "chart server archive provider={provider}: switched on, {reopened} market(s) due"
            ));
        }
    }

    /// Forget everything about one provider.
    pub(super) fn forget_provider(&self, provider: CoreId) {
        let dropped = {
            let mut state = self.state.lock().expect("archive gate poisoned");
            state.server_off.remove(&provider);
            state.manual.retain(|(asked, _), _| *asked != provider);
            state.markets.remove(&provider).map_or(0, |m| m.len())
        };
        if dropped > 0 {
            // A tape reader waiting on this provider's answer wakes, finds its request gone and
            // stops waiting ([`ArchiveWait::Superseded`]) without asking again.
            self.changed.notify_all();
            // A respawn hands over a whole new client slot whose epoch restarts, so this is the
            // path that lets an already-answered market ask again. Silent, it is indistinguishable
            // from a reconnect bumping the epoch — which is a different mechanism with a different
            // failure mode.
            market_diag(format!(
                "chart archive forgot provider={provider}: {dropped} market(s)"
            ));
        }
    }

    /// Keep only the providers still in use.
    pub(super) fn retain_providers(&self, keep: &HashSet<CoreId>) {
        let mut state = self.state.lock().expect("archive gate poisoned");
        state.markets.retain(|provider, _| keep.contains(provider));
        state
            .server_off
            .retain(|provider, _| keep.contains(provider));
        state
            .manual
            .retain(|(provider, _), _| keep.contains(provider));
        drop(state);
        self.changed.notify_all();
    }

    /// Forget every provider and reset the send clock.
    pub(super) fn clear(&self) {
        let mut state = self.state.lock().expect("archive gate poisoned");
        state.markets.clear();
        state.server_off.clear();
        state.manual.clear();
        state.last_send = None;
        drop(state);
        self.changed.notify_all();
    }
}

#[cfg(test)]
mod tests;
