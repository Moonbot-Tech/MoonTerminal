//! Serializes complete ClientSettings mutations and manual orders for one core.
//!
//! MoonProto sends ClientSettings as a singleton full snapshot. A later packet can replace an
//! earlier pending packet, so every producer must share this queue. Manual orders form barriers:
//! an order goes out only once every mutation queued BEFORE it is done with — echoed by the core,
//! or abandoned after [`MAX_EXIT_ATTEMPTS`] — and a later settings generation cannot overtake it.
//! What stands behind an order never holds it back: the order is the barrier those wait on.

use std::collections::VecDeque;

use moonproto::MoonClient;

use super::convert::{apply_client_settings_edit, client_settings_from_proto};
use crate::config::{GroupExitSettings, TakeProfitMode};
use crate::feed::{ClientSettingsEdit, FeedTx, trade};

/// What the queued order becomes on the wire, and what its price MEANS.
///
/// A type rather than a flag because the two carry different payloads: only an immediate order can
/// name an absolute sell target. A pending is priced by the CORE when its trigger fires — it applies
/// its own pending spread there — so a target derived from the trigger would be off by that spread,
/// and the variant makes that absence unspellable rather than conventional.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ManualOrderKind {
    /// Ordinary order placed at [`ManualOrder::price`], carrying the visible sell target with it.
    /// `0.0` means no target, and the core then applies its own settings or the order's strategy.
    Immediate { planned_sell: f64 },
    /// Pending order whose [`ManualOrder::price`] is the trigger CONDITION, not an entry price.
    Pending,
}

/// One manual order waiting behind its group-settings generation.
#[derive(Clone, Debug)]
pub(super) struct ManualOrder {
    /// Released only after this click passes the settings barrier and reaches the trading client.
    pub arm: Option<crate::feed::StopArm>,
    /// Target market on the selected core.
    pub market: String,
    /// Position side.
    pub short: bool,
    /// Entry price, or — for [`ManualOrderKind::Pending`] — the trigger condition to watch.
    pub price: f64,
    /// Base-currency quantity already converted from the visible USD equivalent.
    pub size: f64,
    /// Optional core-owned strategy.
    pub strategy_id: Option<u64>,
    /// Whether this order must wait for the core to confirm the visible exit generation.
    ///
    /// `false` for an order the core will not read those settings for anyway — a manual-strategy
    /// order, whose sell comes from `planned_sell_price` or the strategy and whose stop is applied
    /// to the order itself. Waiting there costs a full retry budget of round trips before the
    /// order goes out, which is the delay a trader feels between the click and the order.
    ///
    /// `true` is also what makes the order BARE on the core's side: the generation it waits for
    /// includes the core's own manual-strategy switch being off, because a zero `StratID` is not
    /// "no strategy" but "whatever that switch names" (see [`SettingsMutation::NoManualStrategy`]).
    /// The budget above is per mutation the order waits behind: a core contesting both the exits
    /// and the switch holds it for two of them, each abandoned in turn.
    pub sync_exit: bool,
    /// Which wire command this becomes, and the payload only that one carries.
    ///
    /// Moonbot's own model for the immediate case: the visible take profit is a property of the
    /// ORDER, not of the manual strategy — clicking a preset changes no strategy.
    pub kind: ManualOrderKind,
    /// Visible settings that must be confirmed before placement.
    pub exit: GroupExitSettings,
}

/// A targeted mutation of the complete ClientSettings snapshot.
#[derive(Clone, Debug)]
enum SettingsMutation {
    /// Existing targeted toolbar/core-settings edit.
    Edit(ClientSettingsEdit),
    /// Blacklist flag and text, formerly sent through an independent full-snapshot path.
    Blacklist { on: bool, text: String },
    /// Temporary-blacklist rows to set and to drop, merged into the snapshot at SEND time.
    ///
    /// A delta rather than a list because the core writes this list too — a cloud signal or an
    /// exchange rate limit adds its own rows — and a list captured in the UI would erase whatever
    /// arrived in between.
    TempBlacklist {
        adds: Vec<(String, std::time::Duration)>,
        removes: Vec<String>,
    },
    /// Complete visible group exit state.
    GroupExit(GroupExitSettings),
    /// The core's own manual-strategy switch off, so a bare order stays bare.
    ///
    /// A zero `StratID` has no "deliberately none" reading on the wire: when the core's
    /// `use_manual_strategy` is on it substitutes the strategy that switch names into the order,
    /// and the order this terminal priced from the group's TP/SL then sells and trails by that
    /// strategy instead — that is how an order placed with the terminal's mode OFF followed a hook
    /// strategy on 2026-09-13. Queued only ahead of an order that carries no strategy; an order
    /// that names one leaves the switch alone, because an explicit id is honoured regardless of it
    /// and Moonbot's own screen stays where its user put it.
    NoManualStrategy,
}

/// What a sent packet asked of the temporary blacklist: per symbol, the remaining time it must
/// hold, or `None` for a symbol it must no longer hold at all.
///
/// Only the symbols the packet TOUCHED. The rest of the list belongs to the core — it adds rows of
/// its own for a cloud signal or an exchange rate limit — and demanding the whole list back
/// unchanged would treat the core's own edit as a refusal of ours.
type TempExpectation = Vec<(String, Option<std::time::Duration>)>;

/// Fold one delta into the expectation, last demand per symbol winning.
fn compose_temp_expectation(
    expectation: &mut TempExpectation,
    adds: &[(String, std::time::Duration)],
    removes: &[String],
) {
    let mut set = |symbol: &str, want: Option<std::time::Duration>| match expectation
        .iter_mut()
        .find(|(held, _)| held.eq_ignore_ascii_case(symbol))
    {
        Some(entry) => entry.1 = want,
        None => expectation.push((symbol.to_string(), want)),
    };
    for symbol in removes {
        set(symbol, None);
    }
    for (symbol, remaining) in adds {
        set(symbol, Some(*remaining));
    }
}

/// Whether the core's snapshot shows what a sent packet's TempBL deltas asked for.
fn temp_expectation_met(
    settings: &moonproto::ClientSettingsCommand,
    expectation: &TempExpectation,
) -> bool {
    expectation.iter().all(|(symbol, want)| {
        let held = crate::feed::temp_blacklist_held(settings, symbol);
        match (want, held) {
            // A row the core keeps at an expired value is not a row it still holds: demanding it
            // disappear entirely would leave a lift that can never be confirmed.
            (None, held) => held.is_none_or(|held| held.is_zero()),
            (Some(_), None) => false,
            (Some(want), Some(held)) => temp_ban_matches(held, *want),
        }
    })
}

/// One queue operation; an order is a serialization barrier between settings generations.
#[derive(Clone, Debug)]
enum SequenceOp {
    /// Idempotent settings mutation.
    Mutation(SettingsMutation),
    /// Manual order released only after every preceding mutation is echoed.
    Order(ManualOrder),
}

/// Pure next action selected from a retained settings snapshot.
// `Send` owns the settings snapshot this queue is about to write. Boxing it allocates on that path.
#[allow(clippy::large_enum_variant)]
enum SequenceAction {
    /// No work is currently possible or required.
    Idle,
    /// Send this complete snapshot and confirm the listed prefix mutation count on echo.
    Send {
        settings: moonproto::ClientSettingsCommand,
        mutation_count: usize,
        /// What this packet's TempBL deltas asked for, to be checked against the echo beside the
        /// projection. Empty whenever the packet touched no temporary blacklist.
        temp_expectation: TempExpectation,
    },
    /// Place one order, then continue planning against the same confirmed snapshot.
    Place(ManualOrder),
}

/// Sends of one settings generation that may go unconfirmed before it is abandoned.
///
/// A manual order waits behind its own exit generation, so a core that never echoes that
/// generation back would hold the order forever — which is exactly what a core does while a manual
/// strategy owns the sell price and it keeps rewriting `x_sell` under us. Three attempts tell a
/// lost packet from a value this core will not hold, and the fourth releases the order rather than
/// leaving the trader with a chart click that silently does nothing.
const MAX_EXIT_ATTEMPTS: u8 = 3;

/// How long one connection may withhold an echo before its send counts as unconfirmed.
///
/// The deadline spends the existing retry budget instead of dropping live state blindly: after
/// three silent round trips the head mutation is abandoned and the queue advances.
const ECHO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Per-core serializer for every complete ClientSettings write and gated manual order.
pub(in crate::feed) struct ClientSettingsSequence {
    queue: VecDeque<SequenceOp>,
    waiting_since: Option<std::time::Instant>,
    pending_confirmation: Option<(crate::feed::ClientSettings, TempExpectation, usize)>,
    /// Consecutive sends of the head mutation that came back unconfirmed; see
    /// [`MAX_EXIT_ATTEMPTS`]. Cleared whenever the queue actually advances.
    attempts: u8,
    /// The temporary bans of the retained snapshot as the core sent them, and when they were first
    /// seen. The rows themselves tell a new snapshot: the feed drives this queue before it reads
    /// the event that announces one, and a stamp of the event alone would age fresh rows by old
    /// hours. The event clears it, for rows that come back the same to the last bit.
    bans_seen: Option<(std::time::Instant, Vec<(String, f64)>)>,
    /// The AI client's temporary ban still on its way through the queue.
    automation: Option<PendingTempBan>,
}

/// A temporary-blacklist action of an AI client, until the queue is done with it.
struct PendingTempBan {
    adds: Vec<(String, std::time::Duration)>,
    removes: Vec<String>,
    reply: std::sync::mpsc::SyncSender<std::result::Result<crate::automation::Receipt, String>>,
}

/// What a ban that ran out since the snapshot is planned with, and at or below which none is sent.
///
/// Not zero: a lift of a row at zero counts as done, and the coin menu, which still shows the row,
/// would keep offering a lift that sends nothing.
const RUN_OUT: std::time::Duration = std::time::Duration::from_secs(1);

/// Take the time gone since the snapshot arrived off its temporary bans.
///
/// The core clears its whole list on every settings packet and takes the rows it is sent. It sends
/// its own settings only when they change, so rows returned as they came would give every ban its
/// past hours back.
fn age_temp_blacklist(settings: &mut moonproto::ClientSettingsCommand, age: std::time::Duration) {
    let rows = crate::feed::temp_blacklist_rows(settings);
    settings.set_temp_blacklist_entries(rows.into_iter().map(|row| {
        let left = row.remaining.saturating_sub(age);
        (row.symbol, left.max(RUN_OUT.min(row.remaining)))
    }));
}

/// Leave out of a packet the bans that have run out: the core would start them again.
fn drop_run_out(settings: &mut moonproto::ClientSettingsCommand) {
    let mut rows = crate::feed::temp_blacklist_rows(settings);
    rows.retain(|row| row.remaining > RUN_OUT);
    settings.set_temp_blacklist_entries(rows.into_iter().map(|row| (row.symbol, row.remaining)));
}

impl ClientSettingsSequence {
    /// Create an empty serializer for a newly connected client.
    pub(in crate::feed) fn new() -> Self {
        Self {
            queue: VecDeque::new(),
            waiting_since: None,
            pending_confirmation: None,
            attempts: 0,
            bans_seen: None,
            automation: None,
        }
    }

    /// Queue an AI client's temporary ban through the same writer as the coin menu's.
    ///
    /// Queued is not done: the reply says so, and [`Self::observe_automation`] sends the outcome.
    pub(super) fn submit_automation(
        &mut self,
        client: &MoonClient,
        request: &crate::automation::Submission,
    ) -> anyhow::Result<()> {
        let crate::automation::Action::TempBlacklist { markets, hours } = &request.action else {
            anyhow::bail!("not a temporary blacklist action");
        };
        anyhow::ensure!(
            self.automation.is_none(),
            "another temporary ban on this core is on its way; read its result and preview again"
        );
        crate::automation::temp_blacklist::admit(client, markets, *hours)?;
        request.admitted(client)?;
        let (adds, removes) = crate::automation::temp_blacklist::delta(markets, *hours);
        self.enqueue_temp_blacklist(adds.clone(), removes.clone());
        let _ = request.reply.try_send(Ok(serde_json::json!({
            "status":"submitted","pending":true,"execution_confirmed":false
        })
        .into()));
        self.automation = Some(PendingTempBan {
            adds,
            removes,
            reply: request.reply.clone(),
        });
        Ok(())
    }

    /// Tell the AI client how its ban ended, once no temporary ban is left in the queue.
    ///
    /// The core's rows alone would not do: a lift asked while an earlier ban of the same market is
    /// still on its way finds no row and would be told as done before it was sent. The queue ends
    /// every write by itself, by the core's echo or after its retries.
    fn observe_automation(&mut self, settings: &moonproto::ClientSettingsCommand) {
        let queued = |op: &SequenceOp| {
            matches!(
                op,
                SequenceOp::Mutation(SettingsMutation::TempBlacklist { .. })
            )
        };
        if self.automation.is_none() || self.queue.iter().any(queued) {
            return;
        }
        let Some(pending) = self.automation.take() else {
            return;
        };
        let result = if temp_blacklist_satisfied(settings, &pending.adds, &pending.removes) {
            serde_json::json!({"status":"confirmed","execution_confirmed":true,
                "confirmation":"The core's own settings show it. A standing entry it cancels is confirmed separately: read core_state section orders."})
        } else {
            serde_json::json!({"status":"unknown","execution_confirmed":false,
                "reason":"It was sent, and the core's settings do not show it. Read core_state section temp_blacklist before asking again."})
        };
        let _ = pending.reply.try_send(Ok(result.into()));
    }

    /// The retained settings with their temporary bans as they stand at `now`.
    fn aged(
        &mut self,
        retained: &moonproto::ClientSettingsCommand,
        now: std::time::Instant,
    ) -> moonproto::ClientSettingsCommand {
        let seen_at = self.see_bans(retained, now);
        let mut settings = retained.clone();
        age_temp_blacklist(&mut settings, now.saturating_duration_since(seen_at));
        settings
    }

    /// When the retained bans were first seen: `now` for rows that differ from the last ones.
    fn see_bans(
        &mut self,
        retained: &moonproto::ClientSettingsCommand,
        now: std::time::Instant,
    ) -> std::time::Instant {
        let rows = || {
            retained
                .temp_blacklist_entries()
                .map(|row| (row.symbol, row.remaining_days()))
        };
        match &self.bans_seen {
            Some((at, seen))
                if rows().eq(seen.iter().map(|(name, days)| (name.as_str(), *days))) =>
            {
                *at
            }
            _ => {
                let seen = rows()
                    .map(|(name, days)| (name.to_string(), days))
                    .collect();
                self.bans_seen = Some((now, seen));
                now
            }
        }
    }

    /// Drop work whose echo belonged to the old connection before a reconnect attempt.
    ///
    /// Neither an unsent mutation nor an order priced from the old link has a confirmation path
    /// now. The next user action starts a fresh generation instead of growing a queue behind a
    /// packet the dropped client can never answer.
    pub(in crate::feed) fn prepare_reconnect(&mut self) {
        if let Some(pending) = self.automation.take() {
            let lost = serde_json::json!({"status":"unknown","execution_confirmed":false,
                "reason":"The connection was lost before the core showed it. Read core_state section temp_blacklist before asking again."});
            let _ = pending.reply.try_send(Ok(lost.into()));
        }
        self.queue.clear();
        self.waiting_since = None;
        self.pending_confirmation = None;
        self.attempts = 0;
    }

    /// A reconnect or process restart ends the confirmation path for every queued order.
    /// Dropping an order also disconnects its stop receipt without affecting later clicks.
    pub(in crate::feed) fn drop_lost_connection(&mut self, server_id: u64, tx: &FeedTx) {
        for op in self.queue.drain(..) {
            if let SequenceOp::Order(order) = op {
                log::warn!(
                    "{} lost connection before placing {}",
                    crate::feed::core_label(server_id),
                    order.market
                );
                super::service::command_failed(
                    tx,
                    super::service::entry_key(
                        order.short,
                        matches!(order.kind, ManualOrderKind::Pending),
                    ),
                    order.market,
                    "dropped: the core is not connected".into(),
                );
            }
        }
        self.prepare_reconnect();
    }

    /// Queue a targeted ClientSettings edit without dropping it when no snapshot exists yet.
    pub(super) fn enqueue_edit(&mut self, edit: ClientSettingsEdit) {
        self.queue
            .push_back(SequenceOp::Mutation(SettingsMutation::Edit(edit)));
    }

    /// Queue a temporary-blacklist delta through the same full-snapshot serializer.
    pub(super) fn enqueue_temp_blacklist(
        &mut self,
        adds: Vec<(String, std::time::Duration)>,
        removes: Vec<String>,
    ) {
        self.queue
            .push_back(SequenceOp::Mutation(SettingsMutation::TempBlacklist {
                adds,
                removes,
            }));
    }

    /// Queue a blacklist edit through the same full-snapshot serializer.
    pub(super) fn enqueue_blacklist(&mut self, on: bool, text: String) {
        self.queue
            .push_back(SequenceOp::Mutation(SettingsMutation::Blacklist {
                on,
                text,
            }));
    }

    /// Queue a proactive group-settings synchronization.
    pub(super) fn enqueue_group_exit(&mut self, exit: GroupExitSettings) {
        self.queue
            .push_back(SequenceOp::Mutation(SettingsMutation::GroupExit(exit)));
    }

    /// Queue an order behind its complete group-exit generation.
    pub(super) fn enqueue_order(&mut self, order: ManualOrder) {
        // The barrier exists so an order cannot go out under someone else's TP/SL. An order that
        // does not read them needs no barrier — and pays a full round trip for one it would ignore.
        if order.sync_exit {
            self.enqueue_group_exit(order.exit);
            // Part of the same generation: an order priced under the group's exits must also be
            // the one the core reads those exits for, which it is not while its own switch would
            // hand the order to a manual strategy. Folded into the same packet as the exits by
            // `next_action`, so this costs no extra round trip.
            //
            // For a PENDING as well, although moonproto documents a bare pending as one the core
            // does not hand its manual strategy to: that sentence has not been checked against a
            // live core, the pending waits for its trigger anyway, and the flip costs it one echo
            // only on a core whose switch is on. The money side of that trade is the cheaper one.
            if order.strategy_id.is_none() {
                self.queue
                    .push_back(SequenceOp::Mutation(SettingsMutation::NoManualStrategy));
            }
        }
        self.queue.push_back(SequenceOp::Order(order));
    }

    /// Record a successful full-snapshot send so later commands cannot overtake its echo.
    fn observe_send_success(
        &mut self,
        settings: &moonproto::ClientSettingsCommand,
        mutation_count: usize,
        temp_expectation: TempExpectation,
    ) {
        self.waiting_since = Some(std::time::Instant::now());
        self.pending_confirmation = Some((
            client_settings_from_proto(settings),
            temp_expectation,
            mutation_count,
        ));
        self.attempts = self.attempts.saturating_add(1);
    }

    /// Whether every queued compact write has been echoed by the core.
    ///
    /// The safe-share sequence beside this one asks before sending: `build_shared_config` overlays
    /// the RETAINED compact snapshot, so a full-config packet built while a compact edit is still
    /// in flight carries that edit's pre-change values and reverts it on arrival. A silent echo
    /// spends the retry budget after [`ECHO_TIMEOUT`], so this gate cannot hold the queue forever.
    ///
    /// The gate is deliberately ONE-WAY. A compact write issued while a safe-share packet is still
    /// unechoed can revert the fields the two channels share (`g_take_profit`, `trailing_drop`,
    /// `vol_drop_level`, the blacklist), and the symmetric gate would fix that — but this queue also
    /// carries MANUAL ORDERS, and holding those behind a settings echo is a worse trade than a
    /// window of a few hundred milliseconds in which the toolbar and the settings popup are driven
    /// at once. Closing it properly means merging the two queues, not gating this one.
    pub(in crate::feed) fn is_idle(&self) -> bool {
        self.queue.is_empty() && self.waiting_since.is_none()
    }

    /// Allow the next plan after a ClientSettingsUpdated echo.
    pub(super) fn observe_update(&mut self) {
        self.bans_seen = None;
        self.waiting_since = None;
    }

    /// Drive queued settings and orders against the client's retained snapshot.
    ///
    /// Returns whether at least one order was submitted so the caller may publish a best-effort
    /// order snapshot immediately.
    pub(super) fn drive(&mut self, client: &MoonClient, server_id: u64, tx: &FeedTx) -> bool {
        let Some(snapshot) = client.snapshot() else {
            return false;
        };
        let Some(retained) = snapshot.settings().client_settings.as_ref() else {
            return false;
        };
        let now = std::time::Instant::now();
        // Also with nothing to send: this is what notes when the rows arrived.
        self.see_bans(retained, now);
        if self.is_idle() && self.automation.is_none() {
            return false;
        }
        let settings = self.aged(retained, now);
        let order_submitted = self.drive_queue(client, &snapshot, &settings, server_id, tx);
        self.observe_automation(&settings);
        order_submitted
    }

    /// Send, wait or place until the queue has nothing it may do now.
    fn drive_queue(
        &mut self,
        client: &MoonClient,
        snapshot: &moonproto::MoonStateSnapshot,
        settings: &moonproto::ClientSettingsCommand,
        server_id: u64,
        tx: &FeedTx,
    ) -> bool {
        let mut order_submitted = false;
        loop {
            match self.next_action(settings, server_id) {
                SequenceAction::Idle => return order_submitted,
                SequenceAction::Send {
                    settings: mut next,
                    mutation_count,
                    temp_expectation,
                } => {
                    drop_run_out(&mut next);
                    match client.settings().send(next.clone()) {
                        Ok(()) => {
                            self.observe_send_success(&next, mutation_count, temp_expectation);
                            log::info!(
                                "{} serialized client settings sent",
                                crate::feed::core_label(server_id)
                            );
                        }
                        Err(error) => {
                            log::warn!(
                                "{} serialized client settings failed: {error}",
                                crate::feed::core_label(server_id)
                            );
                        }
                    }
                    return order_submitted;
                }
                SequenceAction::Place(order) => {
                    // Exclude orders that appeared while this click waited for settings.
                    let known = order
                        .arm
                        .as_ref()
                        .map(|_| trade::market_uids(snapshot, &order.market));
                    let result = match order.kind {
                        ManualOrderKind::Immediate { planned_sell } => trade::place_order(
                            client,
                            server_id,
                            &order.market,
                            order.short,
                            order.price,
                            order.size,
                            order.strategy_id,
                            order.exit.use_stop_market,
                            planned_sell,
                        ),
                        // The same barrier, the same size, the same strategy rules — only the
                        // command and the meaning of the price differ, so a pending goes out
                        // through this branch rather than through a queue of its own.
                        ManualOrderKind::Pending => trade::place_pending_order(
                            client,
                            server_id,
                            &order.market,
                            order.short,
                            order.price,
                            order.size,
                            order.strategy_id,
                            order.exit.use_stop_market,
                        ),
                    };
                    match result {
                        Ok(()) => {
                            if let Some((arm, known)) = order.arm.zip(known) {
                                let _ = arm.try_send((std::time::Instant::now(), known));
                            }
                            order_submitted = true;
                        }
                        Err(error) => super::service::command_failed(
                            tx,
                            super::service::entry_key(
                                order.short,
                                matches!(order.kind, ManualOrderKind::Pending),
                            ),
                            order.market,
                            error,
                        ),
                    }
                }
            }
        }
    }

    /// Select the next action, expiring a silent echo before discarding confirmed mutations.
    fn next_action(
        &mut self,
        settings: &moonproto::ClientSettingsCommand,
        server_id: u64,
    ) -> SequenceAction {
        if let Some(sent) = self.waiting_since {
            if sent.elapsed() < ECHO_TIMEOUT {
                return SequenceAction::Idle;
            }
            self.waiting_since = None;
            self.pending_confirmation = None;
        }
        if let Some((expected, expected_temp, mutation_count)) = self.pending_confirmation.take() {
            // Two halves, because the packet carries two kinds of state: everything the projection
            // covers, compared as a whole, and the TempBL rows, which are deliberately outside it
            // (`feed::TempBlacklistRow` says why) and would otherwise let an echo carrying none of
            // them retire a ban the core never took.
            if client_settings_from_proto(settings) == expected
                && temp_expectation_met(settings, &expected_temp)
            {
                for _ in 0..mutation_count {
                    if !matches!(self.queue.front(), Some(SequenceOp::Mutation(_))) {
                        break;
                    }
                    self.queue.pop_front();
                }
                self.attempts = 0;
            }
        }
        loop {
            match self.queue.front() {
                Some(SequenceOp::Mutation(mutation)) if mutation_satisfied(settings, mutation) => {
                    self.queue.pop_front();
                    self.attempts = 0;
                }
                Some(SequenceOp::Mutation(mutation)) if self.attempts >= MAX_EXIT_ATTEMPTS => {
                    // Named in the log, with the state that actually decides it: from the outside
                    // an abandoned mutation and a core that simply agreed look identical. Which
                    // state that is depends on the mutation — printing the exit generation under a
                    // dropped temporary ban would describe a subsystem the ban never touched.
                    let (wanted, holds) = match mutation {
                        SettingsMutation::TempBlacklist { adds, removes } => (
                            format!("temp blacklist adds {adds:?} removes {removes:?}"),
                            format!("{:?}", crate::feed::temp_blacklist_rows(settings)),
                        ),
                        SettingsMutation::GroupExit(exit) => (
                            format!("exit generation {exit:?}"),
                            format!(
                                "{:?}",
                                client_settings_from_proto(settings).group_exit_settings()
                            ),
                        ),
                        // Named with its consequence, because for this mutation the fallback
                        // below is NOT harmless: the order behind it goes out under a zero
                        // StratID, and the switch the core kept on hands it to the strategy that
                        // switch names — the very thing the mutation was queued to prevent.
                        SettingsMutation::NoManualStrategy => {
                            let market = self
                                .queue
                                .iter()
                                .find_map(|op| match op {
                                    SequenceOp::Order(order) => Some(order.market.as_str()),
                                    SequenceOp::Mutation(_) => None,
                                })
                                .unwrap_or("?");
                            (
                                format!(
                                    "the core's own manual-strategy switch off; the {market} order \
                                     behind it WILL be attached to the strategy that switch names"
                                ),
                                format!(
                                    "use_manual_strategy={} manual_strategy_id={}",
                                    settings.use_manual_strategy, settings.manual_strategy_id
                                ),
                            )
                        }
                        SettingsMutation::Edit(edit) => {
                            (format!("{edit:?}"), held_edit_value(settings, *edit))
                        }
                        SettingsMutation::Blacklist { on, text } => (
                            format!("blacklist enabled={on} text={text:?}"),
                            format!(
                                "blacklist enabled={} text={:?}",
                                settings.use_coins_black_list, settings.coins_black_list_text
                            ),
                        ),
                    };
                    log::warn!(
                        "{} did not accept a settings mutation after {MAX_EXIT_ATTEMPTS} attempts, dropping it: wanted {wanted}, core holds {holds}",
                        crate::feed::core_label(server_id),
                    );
                    // This core will not hold the generation we asked for — it rewrites the field
                    // itself, which is what a manual strategy owning the sell price does. Drop the
                    // mutation instead of re-sending it forever: the order behind it is the thing
                    // the trader is waiting on, and it goes out under the core's own values, which
                    // are the ones the core would have used anyway. For `NoManualStrategy` that
                    // last clause is the defect itself, not a consolation — hence the wording of
                    // its `wanted` above; a click that silently does nothing was judged the worse
                    // of the two, as it was for the exits.
                    self.queue.pop_front();
                    self.attempts = 0;
                }
                Some(SequenceOp::Mutation(_)) => {
                    let mut next = settings.clone();
                    let mut mutation_count = 0;
                    let mut temp_expectation = TempExpectation::new();
                    for op in &self.queue {
                        let SequenceOp::Mutation(mutation) = op else {
                            break;
                        };
                        apply_mutation(&mut next, mutation);
                        // Composed the same way the snapshot is: two clicks on one coin leave the
                        // LAST one's demand, and checking the first against the echo would fail on
                        // a packet that was applied exactly as asked.
                        if let SettingsMutation::TempBlacklist { adds, removes } = mutation {
                            compose_temp_expectation(&mut temp_expectation, adds, removes);
                        }
                        mutation_count += 1;
                    }
                    return SequenceAction::Send {
                        settings: next,
                        mutation_count,
                        temp_expectation,
                    };
                }
                Some(SequenceOp::Order(_)) => {
                    // There is nothing left to wait for. Every mutation this order had to follow
                    // stood BEFORE it and has already been confirmed or abandoned — that is what
                    // brought the order to the head of the queue. Mutations behind it belong to
                    // LATER clicks and can never be sent first, because this order is the barrier
                    // they queue behind: waiting on one is a deadlock in which each holds the
                    // other, and every further click only lengthens the queue that cannot move.
                    let Some(SequenceOp::Order(order)) = self.queue.pop_front() else {
                        unreachable!("front was checked as an order");
                    };
                    return SequenceAction::Place(order);
                }
                None => return SequenceAction::Idle,
            }
        }
    }
}

/// Show the field a rejected edit actually targeted, including the mode for a TP.
fn held_edit_value(
    settings: &moonproto::ClientSettingsCommand,
    edit: ClientSettingsEdit,
) -> String {
    use ClientSettingsEdit::*;
    match edit {
        EmuMode(_) => format!("emu_mode={}", settings.emu_mode),
        SignOrders(_) => format!("sign_orders={}", settings.sign_orders),
        PanicIfPriceDrop(_) => format!("panic_if_price_drop={}", settings.panic_if_price_drop),
        UseStopMarket(_) => format!("use_stop_market={}", settings.use_stop_market),
        StopLossPct(_) => format!("price_drop_level={}", settings.price_drop_level),
        SetFixedSellPct { slot, .. } => {
            format!("S{slot}={:?}", settings.fixed_sell_preset_percent(slot))
        }
        SelectFixedSellSlot(_) | EngageMainTakeProfit => format!(
            "fixed_sell_mode={} slot={}",
            settings.fixed_sell_mode,
            settings.selected_fixed_sell_slot()
        ),
        TakeProfit { .. } | ScalpTakeProfit(_) => {
            let current = client_settings_from_proto(settings);
            format!(
                "TP={}% {:?} fixed_sell_mode={}",
                current.take_profit_main_pct, current.take_profit_mode, current.fixed_sell_mode
            )
        }
    }
}

/// Apply one idempotent mutation to a complete retained settings snapshot.
fn apply_mutation(settings: &mut moonproto::ClientSettingsCommand, mutation: &SettingsMutation) {
    match mutation {
        SettingsMutation::Edit(edit) => apply_client_settings_edit(settings, *edit),
        SettingsMutation::Blacklist { on, text } => {
            settings.use_coins_black_list = *on;
            settings.coins_black_list_text.clone_from(text);
        }
        SettingsMutation::NoManualStrategy => settings.use_manual_strategy = false,
        SettingsMutation::TempBlacklist { adds, removes } => {
            apply_temp_blacklist(settings, adds, removes);
        }
        SettingsMutation::GroupExit(exit) => apply_group_exit_settings(settings, *exit),
    }
}

/// Merge a temporary-blacklist delta into the snapshot about to be sent.
///
/// Reads the rows out of THIS snapshot rather than from anything the caller captured, which is the
/// whole point of carrying a delta: a row the core added while the click was travelling survives.
/// An existing symbol keeps the CORE's spelling and only its remaining time is replaced, so a
/// terminal that says `ada` cannot fork the core's own `ADAUSDT` row into a second one.
fn apply_temp_blacklist(
    settings: &mut moonproto::ClientSettingsCommand,
    adds: &[(String, std::time::Duration)],
    removes: &[String],
) {
    let mut rows = crate::feed::temp_blacklist_rows(settings);
    rows.retain(|row| {
        !removes
            .iter()
            .any(|drop| drop.eq_ignore_ascii_case(&row.symbol))
    });
    for (symbol, remaining) in adds {
        match rows
            .iter_mut()
            .find(|row| row.symbol.eq_ignore_ascii_case(symbol))
        {
            Some(row) => row.remaining = *remaining,
            None => rows.push(crate::feed::TempBlacklistRow {
                symbol: symbol.clone(),
                remaining: *remaining,
            }),
        }
    }
    settings.set_temp_blacklist_entries(rows.into_iter().map(|row| (row.symbol, row.remaining)));
}

/// How far BELOW the requested time the core's row may sit and still be the ban we asked for.
///
/// Only downward, and only by the drift between the send and the echo: the row starts counting the
/// moment the core takes it, and a couple of round trips plus the core's own rounding is all that
/// legitimately separates the two. A tolerance that also reached UPWARD — or one scaled to the
/// request, which for a day-long ban is over an hour — would swallow the user's own gesture:
/// clicking "24 h" on a ban with 23 h left is a refresh, and it must send.
const TEMP_BLACKLIST_DRIFT: std::time::Duration = std::time::Duration::from_secs(120);

/// Whether a row the core holds is the ban that was asked for.
fn temp_ban_matches(held: std::time::Duration, requested: std::time::Duration) -> bool {
    // A hair ABOVE the request is the core rounding up, not a different ban; far above is the ban
    // somebody else set, and re-asking for the shorter one is exactly what the user clicked.
    held <= requested.saturating_add(std::time::Duration::from_secs(5))
        && held.saturating_add(TEMP_BLACKLIST_DRIFT) >= requested
}

/// Whether the snapshot already holds exactly the temporary-blacklist state this delta asks for.
///
/// Expressed as the same expectation the echo is judged by, rather than as a second predicate over
/// the same rows: the "already there, do not send" test and the "the core took it" test must agree
/// about the tolerance, the case rule and what an expired row means, and two copies agree only
/// until one is edited.
fn temp_blacklist_satisfied(
    settings: &moonproto::ClientSettingsCommand,
    adds: &[(String, std::time::Duration)],
    removes: &[String],
) -> bool {
    let mut expectation = TempExpectation::new();
    compose_temp_expectation(&mut expectation, adds, removes);
    temp_expectation_met(settings, &expectation)
}

/// Return whether the core already holds what this mutation asks for.
fn mutation_satisfied(
    settings: &moonproto::ClientSettingsCommand,
    mutation: &SettingsMutation,
) -> bool {
    // TempBL rows are outside the projection every other mutation is judged by — see
    // `feed::TempBlacklistRow` for why they must stay out of it — so comparing projections here
    // would call this mutation satisfied the moment it was queued and drop it unsent.
    if let SettingsMutation::TempBlacklist { adds, removes } = mutation {
        return temp_blacklist_satisfied(settings, adds, removes);
    }
    let before = client_settings_from_proto(settings);
    let mut after = settings.clone();
    apply_mutation(&mut after, mutation);
    before == client_settings_from_proto(&after)
}

/// Patch every visible group exit field while preserving invisible core-owned settings.
fn apply_group_exit_settings(
    settings: &mut moonproto::ClientSettingsCommand,
    exit: GroupExitSettings,
) {
    let edit = match exit.take_profit_mode {
        TakeProfitMode::Scalp => ClientSettingsEdit::ScalpTakeProfit(exit.take_profit_pct),
        TakeProfitMode::Normal | TakeProfitMode::Extended => ClientSettingsEdit::TakeProfit {
            pct: exit.take_profit_pct,
            extended: exit.take_profit_mode == TakeProfitMode::Extended,
        },
    };
    apply_client_settings_edit(settings, edit);
    for (index, pct) in exit.fixed_sell_pcts.into_iter().enumerate() {
        apply_client_settings_edit(
            settings,
            ClientSettingsEdit::SetFixedSellPct {
                slot: index + 1,
                pct,
            },
        );
    }
    if let Some(slot) = exit.fixed_sell_slot {
        apply_client_settings_edit(settings, ClientSettingsEdit::SelectFixedSellSlot(slot));
    } else {
        apply_client_settings_edit(settings, ClientSettingsEdit::EngageMainTakeProfit);
    }
    apply_client_settings_edit(
        settings,
        ClientSettingsEdit::StopLossPct(exit.stop_loss_pct),
    );
    apply_client_settings_edit(
        settings,
        ClientSettingsEdit::PanicIfPriceDrop(exit.stop_loss_enabled),
    );
    apply_client_settings_edit(
        settings,
        ClientSettingsEdit::UseStopMarket(exit.use_stop_market),
    );
}

#[cfg(test)]
mod tests;
