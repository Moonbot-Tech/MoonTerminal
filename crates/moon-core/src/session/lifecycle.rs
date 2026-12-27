//! Session startup, reconciliation, reconnects, feed draining, closed-trade recovery and status.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::config::{AppConfig, ServerConfig};
use crate::db::{ReportAxisLoad, ReportTx};
use crate::feed::{
    self, ConnStatus, CoreTgEvent, CoreTimeOffsetStatus, EngineActionResult, ExchangeId,
    FeedHandle, FeedMsg, FeedWakeTx,
};
use crate::market::{CatalogLookup, MarketDataMode, MarketDataSource, MarketStore};
use crate::session::core_time_offset::OffsetSource;
use crate::venue::CoreVenue;

use super::{
    ConnSummary, CoreId, CoreSession, CoreStore, DrainStats, LicenseSummary, SessionManager,
    conn_sig, key_dial, orderbook_kind_for_exchange,
};

mod catchup_markets;
mod listing_slots;

pub(crate) use listing_slots::load as tape_listings;

#[cfg(test)]
mod identity_stale_tests;
#[cfg(test)]
mod order_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tg_event_tests;
#[cfg(test)]
mod trade_sound_tests;

/// A sync completion forces a pass; otherwise enumerate each connected core once per hour.
fn catchup_due(last: Option<Instant>, now: Instant, synced_now: bool) -> bool {
    synced_now
        || last.is_none_or(|last| now.saturating_duration_since(last) >= Duration::from_secs(3600))
}

/// Raw replica identity and close seconds preserve keyset ordering independently of UTC correction.
struct CatchupRow {
    rec_id: i64,
    coin: String,
    buy: crate::db::ReportStamp,
    close: crate::db::ReportStamp,
    closedate: i64,
    emulator: bool,
}

const CATCHUP_PAGE: usize = 1000;

/// Only attributable gaps can prevent a listing from completing.
#[derive(Default)]
struct ListingProgress {
    skipped: usize,
}

impl ListingProgress {
    /// Permanent attribution gaps own no key; only transient unresolved rows veto maintenance.
    fn resolved_page(&mut self, rows: usize, submitted: usize, unattributable: usize) {
        self.page(rows.saturating_sub(unattributable), submitted);
    }
    /// Accumulate attributable gaps after resolution.
    fn page(&mut self, rows: usize, submitted: usize) {
        self.skipped = self.skipped.saturating_add(rows.saturating_sub(submitted));
    }

    /// Only a listing with no unresolved identities may authorize emulator subtraction.
    fn complete(&self) -> bool {
        self.skipped == 0
    }
}

/// Resolve optional replica columns once for a listing, while keeping later pages index-bounded.
struct CatchupSql {
    first: String,
    next: String,
}

/// Build both keyset statements over closes at or after the edge, without retaining a reader
/// permit between pages.
fn catchup_sql(conn: &rusqlite::Connection) -> rusqlite::Result<CatchupSql> {
    let mut schema = conn.prepare("PRAGMA table_info(orders_rep)")?;
    let cols = schema
        .query_map([], |row| row.get::<_, String>(1))?
        .map(|name| name.map(|name| name.to_ascii_lowercase()))
        .collect::<rusqlite::Result<HashSet<_>>>()?;
    if !["core_uid", "newrecid", "coin", "buydate", "closedate"]
        .iter()
        .all(|name| cols.contains(*name))
    {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let buy_ms = if cols.contains("buydatems") {
        "BuyDateMs"
    } else {
        "NULL"
    };
    let close_ms = if cols.contains("closedatems") {
        "CloseDateMs"
    } else {
        "NULL"
    };
    let deleted = if cols.contains("deleted") {
        "AND COALESCE(deleted, 0) = 0"
    } else {
        ""
    };
    let emulator = if cols.contains("emulator") {
        "COALESCE(emulator, 0)"
    } else {
        "0"
    };
    let select = format!(
        "SELECT newrecid, COALESCE(coin, ''), COALESCE(buydate, 0), {buy_ms}, closedate, {close_ms}, {emulator} FROM orders_rep \
        WHERE core_uid = ?1 AND closedate > 0 AND closedate >= ?2 {deleted}"
    );
    let order = format!(" ORDER BY closedate DESC, newrecid DESC LIMIT {CATCHUP_PAGE}");
    Ok(CatchupSql {
        first: format!("{select}{order}"),
        next: format!("{select} AND closedate <= ?3 AND (closedate < ?3 OR newrecid < ?4){order}"),
    })
}

/// Read a bounded page using the schema already resolved for this listing.
fn catchup_page(
    conn: &rusqlite::Connection,
    sql: &CatchupSql,
    core: CoreId,
    cutoff: i64,
    after: Option<(i64, i64)>,
) -> rusqlite::Result<Vec<CatchupRow>> {
    let mut stmt = conn.prepare(if after.is_some() {
        &sql.next
    } else {
        &sql.first
    })?;
    let map = |row: &rusqlite::Row<'_>| {
        let closedate = row.get(4)?;
        Ok(CatchupRow {
            rec_id: row.get(0)?,
            coin: row.get(1)?,
            buy: crate::db::ReportStamp::resolve(row.get(2)?, row.get(3)?),
            close: crate::db::ReportStamp::resolve(closedate, row.get(5)?),
            closedate,
            emulator: row.get::<_, i64>(6)? != 0,
        })
    };
    let rows = if let Some((close, rec)) = after {
        stmt.query_map(rusqlite::params![core as i64, cutoff, close, rec], map)?
    } else {
        stmt.query_map(rusqlite::params![core as i64, cutoff], map)?
    };
    rows.collect()
}

/// Start at most one listing per core; the guard also resets when the worker unwinds.
fn spawn_catchup(running: Arc<AtomicBool>, work: impl FnOnce() + Send + 'static) -> bool {
    if running
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return false;
    }
    let guard = CatchupRunning(running);
    std::thread::Builder::new()
        .name("tape-catchup-list".into())
        .spawn(move || {
            let _guard = guard;
            work();
        })
        .is_ok()
}

/// Release the per-core scheduling guard after completion or a failed thread spawn.
struct CatchupRunning(Arc<AtomicBool>);
impl Drop for CatchupRunning {
    /// Permit a later hourly or reconnect-triggered listing.
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Exclude open, invalid and too-old rows after lifting both stamps onto true UTC.
fn catchup_stamps(
    row: &CatchupRow,
    axis: &crate::db::ReportAxis,
    core: CoreId,
    now_ms: i64,
) -> Option<(i64, i64)> {
    if row.closedate <= 0 {
        return None;
    }
    let (open, close) = axis.stamp_pair_to_utc_ms(row.buy, row.close, core);
    (open > 0 && close >= open && close >= crate::market::tape_recorder::catchup::edge_ms(now_ms))
        .then_some((open, close))
}

/// Whether the Entry/Exit tuner can replay a listed row: the tuner's own millisecond-stamp gate
/// ([`crate::db::tuner::ticks::deals::has_ms_stamps`]) over the row's raw stamps, where a stamp
/// that fell back to whole seconds counts as absent.
fn tuner_can_replay(row: &CatchupRow) -> bool {
    let ms = |stamp: crate::db::ReportStamp| match stamp {
        crate::db::ReportStamp::Millis(ms) => ms,
        crate::db::ReportStamp::Seconds(_) => 0,
    };
    crate::db::tuner::ticks::deals::has_ms_stamps(ms(row.buy), ms(row.close))
}

/// Count a distinct core/coin once after its venue and catalog are known, independently of deals.
/// This diagnostic latch never vetoes resolution: a later catalog may resolve the same coin.
fn latch_unknown(
    latched: &mut HashSet<String>,
    coin: &str,
    catalog_ready: bool,
    venue_ready: bool,
) -> bool {
    catalog_ready && venue_ready && latched.insert(coin.to_owned())
}

/// Oldest entry, in milliseconds, still announced to Telegram as one happening now.
const TG_OPEN_FRESH_MS: i64 = 120_000;

/// Whether an entry at `open_ms` is one happening now, not an open trade resent after a
/// reconnect. A stamp the axis could not lift (`<= 0`) is not. The window is two-sided: until
/// the core's clock offset is measured its stamps are its own wall clock, and a clock running
/// ahead must not make every resent trade look like a new one.
pub(super) fn tg_open_is_fresh(open_ms: i64, now_ms: i64) -> bool {
    open_ms > 0 && now_ms.saturating_sub(open_ms).abs() <= TG_OPEN_FRESH_MS
}

/// Keep a core's Telegram events for the bot, each stamped in true UTC: an entry by its own
/// stamp, a detect by its arrival. An entry further than [`TG_OPEN_FRESH_MS`] from now is
/// dropped — the open-row check after a reconnect resends every open trade, and those are no
/// entries now — and one already filed for this core is not filed again (a reconnect, or a new
/// report schema, announces its open rows anew).
///
/// Args:
///     data: The core's store.
///     axis: Its true-UTC report axis.
///     core: The core that produced them.
///     events: Its events of one drain tick.
fn file_tg_events(
    data: &mut super::store::CoreData,
    axis: &crate::db::ReportAxis,
    core: CoreId,
    events: Vec<CoreTgEvent>,
) {
    let now_ms = crate::util::now_unix_ms_i64();
    for event in events {
        let at_utc_ms = match &event {
            CoreTgEvent::Opened {
                buy, rec_id, coin, ..
            } => {
                let open_ms = axis.stamp_to_utc_ms(*buy, core);
                if !tg_open_is_fresh(open_ms, now_ms) {
                    log::debug!(
                        "telegram: entry of {coin} on core {core} not announced: {} ms from now",
                        now_ms.saturating_sub(open_ms)
                    );
                    continue;
                }
                if !data.tg_opened_once(*rec_id) {
                    continue;
                }
                open_ms
            }
            CoreTgEvent::Detect { .. } => now_ms,
        };
        data.push_tg_event(at_utc_ms, event);
    }
}

/// Position of `id` in the configured order; ids missing from `order` rank last.
pub(super) fn rank_of(order: &[CoreId], id: CoreId) -> usize {
    order.iter().position(|o| *o == id).unwrap_or(order.len())
}

/// Where `id` must be inserted into `existing` to keep it ranked by the configured order.
///
/// Operates on ids so ordering can be checked without constructing live feed handles.
/// Unranked ids tie at the tail and do not displace configured cores.
pub(super) fn insert_index(existing: &[CoreId], order: &[CoreId], id: CoreId) -> usize {
    let target = rank_of(order, id);
    existing
        .iter()
        .position(|core| rank_of(order, *core) > target)
        .unwrap_or(existing.len())
}

impl SessionManager {
    /// Bracket an actual service restart from either host. A refusal only cancels
    /// the matching grace period. An outage already in progress stays visible.
    pub fn service_restart(&mut self, id: CoreId, started: Instant, refused: bool) {
        if let Some(data) = self.store.core_mut(id) {
            data.service_restart(started, refused);
        }
    }

    /// Publish one decision to the status bar, the panel and the warning engine.
    /// Return whether a loss or restart wait changed without a new status event.
    pub fn refresh_link_warnings(&mut self, now: Instant) -> bool {
        use super::core_update::CoreUpdatePhase;
        let mut changed = false;
        for session in &self.sessions {
            let updating = matches!(
                self.core_update_phase(session.id),
                Some(CoreUpdatePhase::Sent { .. } | CoreUpdatePhase::Waiting { .. })
            );
            if let Some(data) = self.store.core_mut(session.id) {
                changed |= data.settle_restart(now);
                let lost = !updating && data.lost_connection(now);
                changed |= lost != data.link_lost;
                data.link_lost = lost;
            }
        }
        changed
    }

    /// Register a session at its configured position for every insertion path.
    ///
    /// Also publishes the core's name for log labels: every line that identifies a core by id
    /// resolves the name through the registry, and this is the one place a session comes into being.
    fn insert_session(&mut self, session: CoreSession) {
        crate::feed::set_core_name(session.id, &session.name);
        let existing: Vec<CoreId> = self.sessions.iter().map(|s| s.id).collect();
        let at = insert_index(&existing, &self.config_order, session.id);
        self.sessions.insert(at, session);
    }

    /// Start sessions for every active server in an active group, preserving config order.
    ///
    /// The optional report channel is cloned into each feed. Initial connection attempts spread
    /// over 1.5 seconds without delaying the caller; a single core starts immediately.
    pub fn start(
        config: &AppConfig,
        epoch_ms: f64,
        reports: Option<&ReportTx>,
        feed_wake: Option<FeedWakeTx>,
    ) -> Self {
        let market = MarketStore::shared(epoch_ms);
        let market_source = MarketDataSource::new(market.clone());
        // The optional local kline cache preserves candle history across restarts. The station's
        // market source keeps none; the station opens the file on its own, once and lazily
        // (`moon_ai::mcp::candle_cache`), for its AI tool `market_candles`
        // (`automation::candles`) and the Mini App tick chart's minute history. The terminal lends
        // this one to the same tool (`moon_ai::mcp::Host::candles`).
        if !crate::feed::station::enabled() {
            market_source.init_kline_cache(crate::config::paths::klines_db_path());
        }
        let mut mgr = Self {
            blacklists_sent: std::sync::Mutex::new(HashMap::new()),
            trade_sounds: Vec::new(),
            trade_sound_epochs: HashMap::new(),
            catchup_last: HashMap::new(),
            catchup_unknown: HashMap::new(),
            catchup_running: HashMap::new(),
            sessions: Vec::new(),
            config_order: config.servers.iter().map(|s| s.id).collect(),
            feed_wake,
            order_retirement: Default::default(),
            store: CoreStore::default(),
            market,
            market_source,
            mode: MarketDataMode::default(),
            core_venue: HashMap::new(),
            core_base: HashMap::new(),
            core_market: HashMap::new(),
            core_spot_currencies: HashMap::new(),
            market_switches: Vec::new(),
            core_provider: HashMap::new(),
            providers: HashMap::new(),
            ready_lapses: Default::default(),
            silent_providers: Default::default(),
            wanted: HashMap::new(),
            pending_drop: HashMap::new(),
            wanted_orderbook: HashMap::new(),
            pending_ob_drop: HashMap::new(),
            last_cmd: HashMap::new(),
            compact_split: Default::default(),
            core_updates: crate::session::core_update::CoreUpdateQueue::default(),
            identity_respawns: Default::default(),
            dial_confirmed: Default::default(),
        };
        let active: Vec<_> = config
            .servers
            .iter()
            .filter(|s| s.active && config.group(&s.group).active)
            .collect();
        for (index, s) in active.iter().enumerate() {
            feed::arm_startup_delay(index, active.len());
            let s = key_dial::dialed(s, &mgr.dial_confirmed);
            mgr.spawn_core(&s, conn_sig(&s), config.chart_memory_percent, reports);
        }
        if mgr.sessions.is_empty() {
            log::warn!("нет серверов в конфиге — добавь ядра в Настройках");
        }
        mgr.seed_time_offsets();
        mgr
    }

    /// Publish one `FeedMsg::TimeOffset` per core with a durable segment, so a restart does not
    /// show a previously-measured core as "never measured" until its next live sample arrives.
    ///
    /// [`ReportAxisLoad::load`] reads the stored measurements through the report database's
    /// adapter. A read failure is logged and skipped because an empty axis could misrepresent
    /// a core with a measured offset as unmeasured.
    ///
    /// Returns:
    ///     Nothing; each active core with a durable segment receives its seeded status.
    fn seed_time_offsets(&mut self) {
        let conn = match crate::db::open_reader() {
            Ok(conn) => conn,
            // A fresh install genuinely has no replica file yet — not a failure to seed from.
            Err(crate::db::ReadFail::NotReady) => return,
            Err(e) => {
                log::error!("core_time_offset: читатель БД недоступен для сида при старте: {e:?}");
                return;
            }
        };
        let axis = match crate::db::ReportAxis::load(&conn, &jiff::tz::TimeZone::UTC) {
            Ok(axis) => axis,
            Err(e) => {
                log::error!("core_time_offset: не удалось прочитать сохранённые смещения: {e:?}");
                return;
            }
        };
        let now_ms = crate::util::now_unix_ms_i64();
        for core_uid in axis.measured_cores() {
            let Some(segment) = axis.segment_at(core_uid, now_ms.div_euclid(1_000)) else {
                continue;
            };
            if let Some(core) = self.store.core_mut(core_uid) {
                // Apply through the retained core so seeded offsets also advance the fleet epoch.
                core.apply(FeedMsg::TimeOffset(CoreTimeOffsetStatus {
                    offset_secs: Some(segment.offset_secs),
                    // The segment's OWN start, not the seed time: a value measured last week must
                    // not come back from a restart claiming it was measured at boot. That is the
                    // whole reason `segment_at` returns the segment rather than just its offset.
                    observed_at_utc: segment.from_utc.saturating_mul(1_000),
                    // The source that stored the segment in force. The writer stores only a
                    // CHANGED offset, so a core whose offset has not moved since the log era is
                    // seeded with the log's label; the first connection's Ping confirmation then
                    // replaces this status with a live one (`PingOffset::Confirmed`).
                    source: crate::db::latest_offset_source(&conn, core_uid)
                        .map_or(OffsetSource::None, |label| OffsetSource::from_label(&label)),
                }));
            }
        }
    }

    /// Start a core feed thread with `feed::spawn` and register its market client.
    fn spawn_feed(&self, server: ServerConfig, mem: u16, reports: Option<&ReportTx>) -> FeedHandle {
        let id = server.id;
        // Registered whether or not the recorder is on: switching it on must find every core.
        crate::market::tape_recorder::core_up(&server);
        // A new client may be on another exchange: it is no source until it names one.
        crate::market::price_recorder::core_down(id);
        let handle = feed::spawn(
            server,
            mem,
            reports.cloned(),
            self.feed_wake.clone(),
            Some(self.market.clone()),
        );
        self.market_source.set_client(id, handle.client.clone());
        handle
    }

    /// Clear a core's market coordination state.
    ///
    /// After a respawn or reconnect, later `Identity` and `CoreBase` events may repopulate the key
    /// and base before coordination recomputes the provider role and last command. Removal leaves
    /// this state absent.
    fn clear_core_coordination(&mut self, id: CoreId) {
        self.blacklists_sent
            .get_mut()
            .unwrap_or_else(|err| err.into_inner())
            .retain(|(core, _), _| *core != id);
        self.store
            .temp_ban_intents
            .get_mut()
            .unwrap_or_else(|err| err.into_inner())
            .remove_core(id);
        self.catchup_last.remove(&id);
        // An in-flight listing may finish after removal; its old diagnostic set cannot rejoin.
        self.catchup_unknown.remove(&id);
        self.trade_sound_epochs.remove(&id);
        self.trade_sounds.retain(|(core, _, _)| *core != id);
        self.core_venue.remove(&id);
        self.core_base.remove(&id);
        self.core_market.remove(&id);
        self.core_spot_currencies.remove(&id);
        self.core_provider.remove(&id);
        self.providers.retain(|_, prov| *prov != id);
        // A new client is a fresh chance: the silence belonged to the connection just dropped.
        self.silent_providers.forget(id);
        self.last_cmd.remove(&id);
    }

    /// Reconcile live sessions with the config without restarting unaffected feeds.
    ///
    /// Adds active cores, removes inactive or deleted cores, respawns feeds whose connection
    /// fields changed, updates metadata in place, and restores config order.
    pub fn reconcile(&mut self, config: &AppConfig, reports: Option<&ReportTx>) {
        let mem = config.chart_memory_percent;
        // Refresh the rank table first: a reorder or a newly added server must be visible to
        // every insertion made below.
        self.config_order = config.servers.iter().map(|s| s.id).collect();
        // An existing session may now rank differently — a server was added, removed, or the
        // import rewrote the list — and reordering touches no feed thread. This is CONFIG
        // order, which decides where a reactivated session is inserted; the order the user
        // sees is applied separately by `session::core_order`.
        let order = self.config_order.clone();
        self.sessions.sort_by_key(|s| rank_of(&order, s.id));
        let desired: Vec<ServerConfig> = config
            .servers
            .iter()
            .filter(|s| s.active && config.group(&s.group).active)
            .map(|s| key_dial::dialed(s, &self.dial_confirmed))
            .collect();
        let desired_ids: HashSet<CoreId> = desired.iter().map(|s| s.id).collect();

        // Stop cores removed from the active server and group set.
        let removed: Vec<CoreId> = self
            .sessions
            .iter()
            .map(|s| s.id)
            .filter(|id| !desired_ids.contains(id))
            .collect();
        for id in removed {
            self.drop_core(id);
        }

        // Start new cores, respawn changed connections, and update other metadata in place.
        for s in &desired {
            let sig = conn_sig(s);
            match self.sessions.iter().position(|x| x.id == s.id) {
                None => self.spawn_core(s, sig, mem, reports),
                Some(idx) => {
                    // A rename alone does not touch the connection, so the label registry has to be
                    // updated here too — otherwise logs keep the old name until the next respawn.
                    feed::set_core_name(s.id, &s.name);
                    self.sessions[idx].name = s.name.clone();
                    self.sessions[idx].group = s.group.clone();
                    if self.sessions[idx].conn_sig != sig {
                        // Connection changes require a fresh feed handle.
                        self.respawn_session(
                            s.clone(),
                            sig,
                            mem,
                            reports,
                            "reconnect (config changed)",
                        );
                    }
                }
            }
        }
    }

    /// Start and register a new core at its configured position.
    fn spawn_core(&mut self, s: &ServerConfig, sig: u64, mem: u16, reports: Option<&ReportTx>) {
        let id = s.id;
        // Reject duplicate CoreIds before `spawn_feed` registers a market client. Dropping a
        // rejected handle afterwards would clear the existing session's client slot.
        if self.sessions.iter().any(|x| x.id == id) {
            log::warn!("duplicate CoreId {id} — вторая сессия не поднята");
            return;
        }
        self.store.ensure(id);
        // Publish the name BEFORE the feed thread starts: its first lines are logged from that
        // thread and would otherwise carry a bare id.
        feed::set_core_name(id, &s.name);
        let handle = self.spawn_feed(s.clone(), mem, reports);
        self.insert_session(CoreSession {
            id,
            name: s.name.clone(),
            group: s.group.clone(),
            conn_sig: sig,
            handle,
        });
        log::info!("session up: core={}", crate::feed::core_label(id));
    }

    /// Replace a core feed or insert the missing session, then reset provider coordination.
    ///
    /// Args:
    ///     server: Updated configuration used to spawn the replacement feed.
    ///     sig: Connection-sensitive configuration signature.
    ///     mem: Chart-history memory budget.
    ///     reports: Optional report-database channel.
    ///     why: Diagnostic reason logged after replacement.
    ///
    /// Returns:
    ///     Nothing; session, connection-scoped state, and coordination update in place.
    fn respawn_session(
        &mut self,
        server: ServerConfig,
        sig: u64,
        mem: u16,
        reports: Option<&ReportTx>,
        why: &str,
    ) {
        let id = server.id;
        let name = server.name.clone();
        let group = server.group.clone();
        // Before the replacement thread starts, for the same reason as in `spawn_core`.
        feed::set_core_name(id, &name);
        let handle = self.spawn_feed(server, mem, reports);
        match self.sessions.iter_mut().find(|s| s.id == id) {
            Some(sess) => {
                sess.handle = handle; // Dropping the old handle stops its feed thread.
                sess.conn_sig = sig;
                // A rename arrives as a respawn, so log labels follow it from here on.
                crate::feed::set_core_name(id, &name);
                sess.name = name;
                sess.group = group;
            }
            None => self.insert_session(CoreSession {
                id,
                name,
                group,
                conn_sig: sig,
                handle,
            }),
        }
        self.store.ensure(id);
        if let Some(core) = self.store.core_mut(id) {
            core.begin_connection_attempt();
        }
        self.clear_core_coordination(id);
        log::info!("{why}: core={}", crate::feed::core_label(id));
    }

    /// Stop a removed or deactivated core and clear its account data, market client, and
    /// coordination state. Dropping the session terminates its feed thread.
    fn drop_core(&mut self, id: CoreId) {
        self.sessions.retain(|s| s.id != id); // Dropping FeedHandle terminates the thread.
        crate::feed::forget_stop_core(id);
        self.store.remove(id);
        self.market_source.remove_client(id);
        self.clear_core_coordination(id);
        self.wanted.remove(&id);
        self.pending_drop.retain(|(core, _), _| *core != id);
        self.wanted_orderbook.remove(&id);
        self.pending_ob_drop.retain(|(core, _), _| *core != id);
        self.identity_respawns.forget(id);
        crate::market::tape_recorder::core_down(id);
        crate::market::price_recorder::core_down(id);
        log::info!("session down: core={}", crate::feed::core_label(id));
        // Release the name AFTER the line above, so the last line still names the core; a later id
        // reuse must not inherit it.
        crate::feed::clear_core_name(id);
    }

    /// Messages that can change a sound scan, including the silent seed a core gets the first
    /// time a scan sees it.
    ///
    /// Price wakes and plain trade rows are absent: those scans read detect, order, problem, and
    /// config revisions. `Status` is the first live sight of a core, so it has to request that
    /// seed before a later detect arrives.
    fn sound_input_msg(msg: &FeedMsg) -> bool {
        matches!(
            msg,
            FeedMsg::Status(_)
                | FeedMsg::Detects(_)
                | FeedMsg::Orders(_)
                | FeedMsg::OrderLines(_)
                | FeedMsg::Problems(_)
                | FeedMsg::CoreConfig { .. }
                | FeedMsg::TradeSounds(_)
        )
    }

    /// Drain every core channel into the session stores.
    ///
    /// Account messages go to `CoreStore`. Live and synthetic feeds publish market payloads to the
    /// read model or `MarketStore` and send only a lightweight `MarketDataChanged` wake-up here.
    /// Identity messages populate `core_venue`. This event-driven drain is independent of the
    /// coordination loop that calls `set_open`; the result separates general UI state from data
    /// that can change chart pixels. Saturated order disposal retains one batch and stops feed
    /// consumption until the worker's next wake, without blocking or replaying publication.
    pub fn drain(&mut self) -> DrainStats {
        let mut stats = DrainStats::default();
        if !self.order_retirement.retry(self.feed_wake.clone()) {
            return stats;
        }
        let mut synced = HashSet::new();
        'feed: for sess in &self.sessions {
            while let Ok(msg) = sess.handle.rx.try_recv() {
                stats.any = true;
                stats.sound_inputs |= Self::sound_input_msg(&msg);
                match msg {
                    FeedMsg::ReportSync(progress) => {
                        if let Some(core) = self.store.core_mut(sess.id) {
                            if core.report_sync.is_some() && progress.is_none() {
                                synced.insert(sess.id);
                            }
                            core.apply(FeedMsg::ReportSync(progress));
                            stats.ui_state = true;
                        }
                    }
                    FeedMsg::Status(status) => {
                        self.trade_sound_epochs
                            .insert(sess.id, std::sync::Arc::new(()));
                        // A queued edge from before a connection boundary must not sound after it.
                        self.trade_sounds.retain(|(core, _, _)| *core != sess.id);
                        if let Some(core) = self.store.core_mut(sess.id) {
                            core.apply(FeedMsg::Status(status));
                            stats.ui_state = true;
                        }
                    }
                    FeedMsg::TradeSounds(sounds) => {
                        let room = 256usize.saturating_sub(self.trade_sounds.len());
                        if let Some(venue) = self.core_venue.get(&sess.id) {
                            self.trade_sounds.extend(
                                sounds
                                    .into_iter()
                                    .take(room)
                                    .map(|s| (sess.id, venue.id, s)),
                            );
                        }
                        stats.ui_state = true;
                    }
                    FeedMsg::Identity { id, dex, reported } => {
                        self.trade_sound_epochs
                            .insert(sess.id, std::sync::Arc::new(()));
                        self.trade_sounds.retain(|(core, _, _)| *core != sess.id);
                        // One insert replaces the whole entry, so a reconnect onto a different
                        // venue cannot leave the previous caption or DEX name behind.
                        let venue = CoreVenue::identify(id.code, &dex, Some(&reported));
                        // The replay address's spelling (`MarketDataSource::replay_address`),
                        // which the recorders' keys and donors are matched by.
                        let exchange_key = format!("{}:{:08x}", venue.id.code, venue.id.dex);
                        crate::market::price_recorder::core_exchange(
                            sess.id,
                            &exchange_key,
                            self.core_base.get(&sess.id).and_then(|base| {
                                super::coordinator::election::normalize_currency(base)
                            }),
                        );
                        crate::market::tape_recorder::core_exchange(sess.id, exchange_key);
                        self.core_venue.insert(sess.id, venue);
                        stats.identity = true;
                        self.market_source
                            .set_orderbook_kind(sess.id, orderbook_kind_for_exchange(id));
                        stats.ui_state = true;
                    }
                    FeedMsg::IdentityStale(cause) => {
                        // The venue stays until the respawn clears it: dropping it now would
                        // strip the core's provider role for the whole debounce window, while the
                        // fresh client replaces it within one connect.
                        log::info!(
                            "core {} identity stale ({cause:?}), respawn requested",
                            crate::feed::core_label(sess.id)
                        );
                        self.identity_respawns.request(sess.id);
                        if let Some(core) = self.store.core_mut(sess.id) {
                            if cause == crate::feed::IdentityStaleCause::MarketChanged {
                                core.expect_market_switch();
                            }
                            core.forget_exchange_key();
                        }
                        Self::note_market_switch(&mut self.market_switches, sess.id, cause);
                        stats.ui_state = true;
                    }
                    FeedMsg::CoreBase { base } => {
                        if let Some(venue) = self.core_venue.get(&sess.id) {
                            let exchange_key = format!("{}:{:08x}", venue.id.code, venue.id.dex);
                            crate::market::price_recorder::core_exchange(
                                sess.id,
                                &exchange_key,
                                super::coordinator::election::normalize_currency(&base),
                            );
                        }
                        self.core_base.insert(sess.id, base);
                        stats.ui_state = true;
                    }
                    FeedMsg::CoreMarket(market) => {
                        self.core_market.insert(sess.id, market);
                        stats.ui_state = true;
                    }
                    FeedMsg::SpotCurrencies(offered) => {
                        self.core_spot_currencies.insert(sess.id, offered);
                        stats.ui_state = true;
                    }
                    FeedMsg::ChartArchiveAnswered {
                        market,
                        epoch,
                        ticket,
                        answer,
                    } => {
                        self.market_source
                            .archive_answered(sess.id, &market, epoch, ticket, &answer);
                    }
                    FeedMsg::RestartConfirmed => {
                        // The client was kept across the core's restart: the chart archive gate
                        // asks the new process again what the departed one answered, as a respawn
                        // made it do.
                        self.market_source.archive_restart_confirmed(sess.id);
                    }
                    FeedMsg::MarketCatalogChanged => stats.market_catalog = true,
                    FeedMsg::MarketDataChanged(markets) => {
                        // The provider snapshot also serves readers with no chart subscriptions.
                        stats.market_data = true;
                        if !markets.is_empty() {
                            self.market_source.mark_dirty(sess.id, &markets);
                        }
                    }
                    FeedMsg::Orders(orders) => {
                        if let Some(core) = self.store.core_mut(sess.id) {
                            let before = core.order_lines_rev;
                            let admitted = core.apply_for_drain(
                                FeedMsg::Orders(orders),
                                &mut self.order_retirement,
                                self.feed_wake.clone(),
                            );
                            stats.order_lines_data |= core.order_lines_rev != before;
                            stats.ui_state = true;
                            if !admitted {
                                break 'feed;
                            }
                        }
                    }
                    FeedMsg::OrderLines(orders) => {
                        if let Some(core) = self.store.core_mut(sess.id) {
                            let before = core.order_lines_rev;
                            let admitted = core.apply_for_drain(
                                FeedMsg::OrderLines(orders),
                                &mut self.order_retirement,
                                self.feed_wake.clone(),
                            );
                            let changed = core.order_lines_rev != before;
                            stats.order_lines_data |= changed;
                            stats.ui_state |= changed;
                            if !admitted {
                                break 'feed;
                            }
                        }
                    }
                    FeedMsg::Problems(problems) => {
                        // Gated like `OrderLines` rather than falling into the catch-all below:
                        // the core republishes its complete diagnostics list on every reconnect and
                        // again for each newly confirmed row, so an unconditional wake would repaint
                        // for a list that did not change. This is also what makes `problems_rev` a
                        // real gate rather than a counter nobody consults.
                        if let Some(core) = self.store.core_mut(sess.id) {
                            let before = core.problems_rev;
                            core.apply(FeedMsg::Problems(problems));
                            stats.ui_state |= core.problems_rev != before;
                        }
                    }
                    FeedMsg::Folders(folders) => {
                        // Gated for the same reason as `Problems`: the tree is republished whenever
                        // the strategies move, which on a busy account is constantly, and only an
                        // actual difference is worth a repaint.
                        if let Some(core) = self.store.core_mut(sess.id) {
                            let before = core.folders_rev;
                            core.apply(FeedMsg::Folders(folders));
                            stats.ui_state |= core.folders_rev != before;
                        }
                    }
                    FeedMsg::TelegramEvents(events) => {
                        // Not `ui_state`: only the bot reads them.
                        let axis = self.true_utc_axis(sess.id);
                        if let Some(core) = self.store.core_mut(sess.id) {
                            file_tg_events(core, &axis, sess.id, events);
                        }
                    }
                    FeedMsg::TradeOpened {
                        rec_id,
                        coin,
                        quote,
                        buy,
                        emulator,
                    } => {
                        // Not `ui_state` either: only the tape and price recorders listen.
                        self.record_opened_trade(sess.id, rec_id, &coin, &quote, buy, emulator);
                    }
                    FeedMsg::TradeClosed {
                        rec_id,
                        coin,
                        quote,
                        buy,
                        close,
                        emulator,
                    } => {
                        // Not `ui_state`: nothing on screen changes; the prints go to the replay
                        // worker's own store. Every step that cannot resolve simply files
                        // nothing — the next window pages the venue as it always did.
                        self.capture_closed_trade(
                            sess.id, rec_id, &coin, &quote, buy, close, emulator,
                        );
                    }
                    traces @ FeedMsg::ReportTraces { .. } => {
                        // Not `ui_state`: the answer is for the trace resolver, which wakes its
                        // own consumers, and a backfill can file hundreds of these in a minute.
                        if let Some(core) = self.store.core_mut(sess.id) {
                            core.apply(traces);
                            stats.report_traces = true;
                        }
                    }
                    FeedMsg::Endpoint(endpoint) => {
                        // The tape recorder's donor dials the address this feed resolved, so the
                        // recorder's one thread never waits on DNS (`StationLink::connect`).
                        crate::market::tape_recorder::core_endpoint(sess.id, endpoint);
                        if let Some(core) = self.store.core_mut(sess.id) {
                            core.apply(FeedMsg::Endpoint(endpoint));
                            stats.ui_state = true;
                        }
                    }
                    telemetry @ FeedMsg::SysStatus(_) => {
                        // The warning sampler reads every sample and publishes its own UI edge.
                        // A health ping is not a change to orders, charts, or account controls —
                        // except the core's Compact mode, which the core lists badge and which
                        // changes only with a restart of the core, so it wakes the UI on its edge.
                        //
                        // The Ping also settles this terminal's own waits, and the deployer
                        // switch's no-answer toast is queued on it: the queue going from empty to
                        // non-empty is what the active window's shell must wake for, to drain it
                        // (`take_engine_action_toasts`) — a quiet core sends nothing else that
                        // would.
                        if let Some(core) = self.store.core_mut(sess.id) {
                            let before = core.sys.extreme_memory_mode;
                            let had_toasts = core.has_engine_actions();
                            core.apply(telemetry);
                            stats.ui_state |= core.sys.extreme_memory_mode != before
                                || (!had_toasts && core.has_engine_actions());
                        }
                    }
                    other => {
                        let blacklist_echo = match &other {
                            FeedMsg::ClientSettings(_) => Some(false),
                            FeedMsg::Strategies(_) => Some(true),
                            _ => None,
                        };
                        let temp_ban_echo = matches!(&other, FeedMsg::TempBlacklist(_));
                        // The core's ChartServer switch lives in this config; on, it reopens the
                        // chart markets the archive gate held back while it was off.
                        if let FeedMsg::CoreConfig { config, .. } = &other {
                            if config.interface.auto_request_charts {
                                self.market_source.archive_switch_on(sess.id);
                            }
                        }
                        if let Some(core) = self.store.core_mut(sess.id) {
                            core.apply(other);
                            stats.ui_state = true;
                        }
                        if let Some(strategies) = blacklist_echo {
                            self.observe_blacklist_echo(sess.id, strategies);
                        }
                        if temp_ban_echo {
                            self.observe_temp_ban_echo(sess.id);
                        }
                    }
                }
            }
        }
        if crate::market::tape_recorder::catchup::enabled() {
            // Every session, connected or not — but not a server switched off in the config: it
            // has no session, could never list, and would hold the retention barrier forever.
            // The cost, chosen by LinKvo on 2026-10-16: its trades are not known to retention,
            // so tape under them goes by age alone — one straddling the edge loses its older
            // part, and on a shared market it gets no shelter from another core's emulator or
            // tuner-unusable subtraction.
            crate::market::tape_recorder::catchup::require_listings(
                self.sessions.iter().map(|sess| sess.id).collect(),
            );
            let now = Instant::now();
            let generation = crate::market::tape_recorder::catchup::relist_gen();
            let cores: Vec<_> = self
                .sessions
                .iter()
                .filter(|sess| {
                    self.store.core(sess.id).is_some_and(|core| {
                        core.status == ConnStatus::Ready && core.report_sync.is_none()
                    }) && catchup_due(
                        self.catchup_last.get(&sess.id).copied(),
                        now,
                        synced.contains(&sess.id)
                            || crate::market::tape_recorder::catchup::listing_generation(sess.id)
                                != Some(generation),
                    )
                })
                .map(|sess| sess.id)
                .collect();
            for core in cores {
                if self.list_tape_catchup(core) {
                    self.catchup_last.insert(core, now);
                }
            }
        }
        stats
    }

    /// Trigger background enumeration; closes arriving during a listing wait for the next pass.
    /// Each page owns and drops its reader permit before resolving and submitting rows.
    fn list_tape_catchup(&mut self, core: CoreId) -> bool {
        let Ok(address) = self.market_source.replay_address(core) else {
            return false;
        };
        // Known trade windows protect tape even when public venue addressing is unavailable.
        let venue = address.venue;
        let archive = moon_market_record::tape::catchup::executor::CoreArchive {
            key: moon_market_record::ids::ArchiveKey {
                venue,
                exchange_key: address.exchange_key.clone(),
            },
            read: Arc::new(move |key, span| {
                debug_assert_eq!(key.exchange_key, address.exchange_key);
                debug_assert_eq!(key.venue, address.venue);
                address.history.capture_core_span_answer(
                    &address,
                    &span.market,
                    span.from_ms,
                    span.to_ms,
                    Some(Instant::now() + crate::market::tape_recorder::catchup::ARCHIVE_WAIT),
                )
            }),
        };
        let catalog_ready = self.market_source.tradable_coins(core).is_some();
        if !catalog_ready {
            return false;
        }
        let Some(quote) = self.market_source.traded_quote(core) else {
            return false;
        };
        let now_ms = crate::util::now_unix_ms_i64();
        let generation = crate::market::tape_recorder::catchup::relist_gen();
        let axis = self.true_utc_axis(core);
        let cutoff = axis.from_utc(
            crate::market::tape_recorder::catchup::edge_ms(now_ms).div_euclid(1000),
            core,
        );
        let source = self.market_source.clone();
        let unknown = self.catchup_unknown.entry(core).or_default().clone();
        let running = self.catchup_running.entry(core).or_default().clone();
        let spawned = spawn_catchup(running, move || {
            let queued = Instant::now();
            // Started when due, read in turn: at most a few cores list at once (#1081).
            let _slot = listing_slots::acquire();
            if crate::market::tape_recorder::catchup::relist_gen() != generation {
                // A retention change while this listing waited: its completion would be
                // discarded, and its core relists for the new generation once this one is gone.
                return;
            }
            let started = Instant::now();
            let mut listing = ListingProgress::default();
            let (mut rows, mut submitted) = (0_usize, 0_usize);
            let mut after = None;
            let mut sql = None;
            let mut markets = catchup_markets::CoinMarkets::default();
            loop {
                let page = match (|| {
                    // The listing reads `orders_rep` alone: the valuation cache stays detached.
                    let conn = crate::db::open_reader_with(crate::db::AttachSet::STRATEGIES_ONLY)
                        .map_err(|error| format!("{error:?}"))?;
                    if sql.is_none() {
                        sql = Some(catchup_sql(&conn).map_err(|error| error.to_string())?);
                    }
                    catchup_page(
                        &conn,
                        sql.as_ref().expect("resolved schema"),
                        core,
                        cutoff,
                        after,
                    )
                    .map_err(|error| error.to_string())
                })() {
                    Ok(page) => page,
                    Err(error) => {
                        // Seen in the station journal: retention keeps every market's tape while
                        // this core stays unlisted, and the core lists again on its next pass.
                        log::warn!(
                            "[x] tape catch-up core={core}: listing stopped after {rows} rows, replica page unavailable: {error}; {}",
                            crate::metrics::memory_now()
                        );
                        return;
                    }
                };
                let Some(last) = page.last() else {
                    break;
                };
                after = Some((last.closedate, last.rec_id));
                let mut trades = Vec::new();
                let mut unresolved = 0;
                for row in &page {
                    let id = crate::market::tape_recorder::TradeId {
                        core,
                        rec_id: row.rec_id,
                    };
                    let Some((open_ms, close_ms)) = catchup_stamps(row, &axis, core, now_ms) else {
                        continue;
                    };
                    // One snapshot answers the row and versions the answer (`CoinMarkets`).
                    // Reading it is paid on every row, hits too, so it counts as resolving.
                    let reading = Instant::now();
                    let lookup = source.catalog_lookup(core);
                    let traded_quote = source.traded_quote(core);
                    markets.spent += reading.elapsed();
                    let resolved = markets.resolve(
                        || {
                            (
                                lookup.as_ref().map(CatalogLookup::markets_version),
                                source.catalog_revision(core),
                                traded_quote.clone(),
                                source.exchange_of(core),
                            )
                        },
                        &row.coin,
                        || {
                            lookup.as_ref().and_then(|lookup| {
                                lookup.resolve_market(&quote, traded_quote.clone(), &row.coin)
                            })
                        },
                    );
                    let Some(market) = resolved else {
                        if source.tradable_coins(core).is_none() {
                            unresolved += 1;
                        }
                        if latch_unknown(
                            &mut unknown.lock().unwrap_or_else(|error| error.into_inner()),
                            &row.coin,
                            source.tradable_coins(core).is_some(),
                            source.replay_address(core).is_ok(),
                        ) {
                            crate::market::tape_recorder::catchup::note_no_route();
                        }
                        continue;
                    };
                    trades.push(crate::market::tape_recorder::catchup::CatchupTrade {
                        id,
                        exchange: archive.key.exchange_key.clone(),
                        market,
                        venue,
                        core: Some(archive.clone()),
                        open_ms,
                        close_ms,
                        emulator: row.emulator,
                        tunable: tuner_can_replay(row),
                    });
                }
                // Permanently unattributable rows protect no market and must not stall all keys.
                listing.resolved_page(
                    page.len(),
                    trades.len(),
                    page.len().saturating_sub(trades.len() + unresolved),
                );
                rows += page.len();
                submitted += trades.len();
                crate::market::tape_recorder::catchup::submit(trades);
                if page.len() < CATCHUP_PAGE {
                    break;
                }
            }
            log::info!(
                "tape catch-up core={core}: listed {rows} rows ({submitted} resolved) in {:.1} s ({} market searches, {:.2} s resolving), after {:.1} s waiting for a listing slot, {}",
                started.elapsed().as_secs_f64(),
                markets.searched,
                markets.spent.as_secs_f64(),
                started.duration_since(queued).as_secs_f64(),
                crate::metrics::memory_now()
            );
            if listing.complete() {
                crate::market::tape_recorder::catchup::listed(core, generation);
            }
        });
        if spawned {
            crate::market::tape_recorder::catchup::listing_started(core, generation);
        }
        spawned
    }

    /// File a just-closed trade's prints from its core's retained archive.
    ///
    /// Resolves the row the way the trade window does — the coin through the core's catalog,
    /// the core-local stamps through the core's measured clock offset, the exchange through the
    /// live provider — and hands the result to the replay worker, which copies what the archive
    /// holds. Silent at every step that cannot resolve: an offline provider, a coin the catalog
    /// does not know, a clock never measured (then the stamps are taken as they are, which is
    /// what the report itself shows).
    ///
    /// Args:
    ///     core: The core that closed the trade.
    ///     rec_id: The trade's report row.
    ///     coin: The row's coin token.
    ///     quote: The core's quote setting.
    ///     buy: Entry stamp, core-local.
    ///     close: Exit stamp, core-local.
    ///     emulator: The row's emulator flag; unknown values retain recording behavior.
    fn capture_closed_trade(
        &self,
        core: CoreId,
        rec_id: i64,
        coin: &str,
        quote: &str,
        buy: crate::db::ReportStamp,
        close: crate::db::ReportStamp,
        emulator: Option<bool>,
    ) {
        let Some(market) = self.market_source.resolve_market(core, quote, coin) else {
            log::debug!("[x] trade-replay capture: {coin} resolves to no market on core {core}");
            return;
        };
        let Ok(address) = self.market_source.replay_address(core) else {
            log::debug!("[x] trade-replay capture: core {core} has no replay address yet");
            return;
        };
        let (open_ms, close_ms) = self
            .true_utc_axis(core)
            .stamp_pair_to_utc_ms(buy, close, core);
        if open_ms <= 0 || close_ms < open_ms {
            return;
        }
        crate::market::price_recorder::trade_closed(
            &address.exchange_key,
            &market,
            crate::market::tape_recorder::TradeId { core, rec_id },
            open_ms,
            close_ms,
            emulator,
        );
        // Recording and core catch-up use exchange identity even without a public venue route.
        crate::market::tape_recorder::trade_closed(
            &address.exchange_key,
            &market,
            crate::market::tape_recorder::TradeId { core, rec_id },
            open_ms,
            close_ms,
            emulator,
            address.venue,
        );
        // `trades.sqlite` is the terminal's capture; a station keeps its tape in the recorder's
        // own file and never opens this one (STATION.md §4.3).
        if crate::feed::station::enabled() {
            return;
        }
        crate::market::trade_replay::worker::capture(
            crate::market::trade_replay::worker::CaptureRequest {
                address,
                market,
                open_ms,
                close_ms,
                // The setting's margin, whose floor is the tuner's run-up and tail
                // (`MODEL_PAD_MS`): the capture is what the tuner reads a closed trade's tape
                // from, and they must be in the tile or every closed trade re-walks the venue
                // for the seconds the ring held for free.
                margin_ms: crate::market::trade_replay::margin_ms(),
                long_position_ms: crate::market::trade_replay::long_position_ms(),
            },
        );
    }

    /// Hand a just-opened trade to the tape and price recorders, resolved the way
    /// [`Self::capture_closed_trade`] resolves a close. Nothing is resolved while both recorders
    /// are off.
    ///
    /// Args:
    ///     core: The core that opened the trade.
    ///     rec_id: The trade's report row.
    ///     coin: The row's coin token.
    ///     quote: The core's quote setting.
    ///     buy: Entry stamp, core-local.
    ///     emulator: Unknown values stay recordable; known emulator trades follow the switch.
    fn record_opened_trade(
        &self,
        core: CoreId,
        rec_id: i64,
        coin: &str,
        quote: &str,
        buy: crate::db::ReportStamp,
        emulator: Option<bool>,
    ) {
        let tape = crate::market::tape_recorder::enabled();
        let prices = crate::market::price_recorder::enabled();
        if !tape && !prices {
            return;
        }
        let Some(market) = self.market_source.resolve_market(core, quote, coin) else {
            log::debug!("[x] recorders: open of {coin} resolves to no market on core {core}");
            return;
        };
        // A venue the exchange directory does not know resolves too (`venue: None`) and is
        // recorded like any other.
        let Ok(address) = self.market_source.replay_address(core) else {
            log::debug!("[x] recorders: core {core} has no replay address yet");
            return;
        };
        let open_ms = self.true_utc_axis(core).stamp_to_utc_ms(buy, core);
        if open_ms <= 0 {
            log::debug!("[x] recorders: open of {coin} on core {core} has no usable stamp");
            return;
        }
        let trade = crate::market::tape_recorder::TradeId { core, rec_id };
        if prices {
            crate::market::price_recorder::trade_opened(
                &address.exchange_key,
                &market,
                trade,
                open_ms,
                emulator,
            );
        }
        if tape {
            crate::market::tape_recorder::trade_opened(
                &address.exchange_key,
                &market,
                trade,
                open_ms,
                emulator,
            );
        }
    }

    /// The time axis that lifts `core`'s report stamps onto true UTC through its measured clock
    /// offset — the stamps as they are when the offset was never measured, which is what the
    /// report itself shows.
    fn true_utc_axis(&self, core: CoreId) -> crate::db::ReportAxis {
        let measured = self
            .store
            .core(core)
            .and_then(|c| {
                let offset_secs = c.time_offset.offset_secs?;
                Some((
                    core,
                    vec![crate::db::OffsetSegment {
                        from_utc: c.time_offset.observed_at_utc.div_euclid(1_000),
                        offset_secs,
                    }],
                ))
            })
            .into_iter()
            .collect();
        crate::db::ReportAxis::from_measured(measured, jiff::tz::TimeZone::UTC)
    }

    /// Current connection token for delayed trade playback; removal makes it unavailable.
    pub fn trade_sound_epoch(&self, core: CoreId) -> Option<&std::sync::Arc<()>> {
        self.trade_sound_epochs.get(&core)
    }

    /// Transfer captured edges to the UI playback lane, which owns delayed authorization.
    pub fn take_trade_sounds(
        &mut self,
    ) -> Vec<(CoreId, ExchangeId, crate::feed::trade_sound::TradeSound)> {
        std::mem::take(&mut self.trade_sounds)
    }

    /// Debug-only stress fixture for the dev panel fill button.
    ///
    /// Production/default terminal builds deliberately do not enable MoonProto's
    /// diagnostics feature. The real hook is available only through the explicit
    /// `moonproto-diagnostics` feature, which `moon-ui-gpui/debug-tools` enables
    /// for local/manual stress runs.
    #[cfg(feature = "moonproto-diagnostics")]
    pub fn diag_fill_market_history_to_capacity(
        &self,
        core: CoreId,
        market: &str,
        now_ms: i64,
        span_ms: i64,
    ) -> bool {
        let provider = self
            .market_source
            .provider_of_market(core, market)
            .unwrap_or(core);
        let Some(sess) = self.sessions.iter().find(|s| s.id == provider) else {
            log::warn!(
                "diag history fill skipped: provider core={} not found",
                crate::feed::core_label(provider)
            );
            return false;
        };
        let Some(client) = sess.handle.client.get() else {
            log::warn!(
                "diag history fill skipped: provider core={} has no MoonProto client",
                crate::feed::core_label(provider)
            );
            return false;
        };

        match client.diag_fill_market_history_to_capacity(market, now_ms, span_ms) {
            Ok(filled) => {
                log::info!(
                    "diag history fill: core={} provider={} market={market} \
                     span_ms={span_ms} filled={filled}",
                    crate::feed::core_label(core),
                    crate::feed::core_label(provider),
                );
                filled
            }
            Err(err) => {
                log::warn!(
                    "diag history fill failed: core={} provider={} \
                     market={market} span_ms={span_ms}: {err:#}",
                    crate::feed::core_label(core),
                    crate::feed::core_label(provider)
                );
                false
            }
        }
    }

    /// Same public method in production builds: the button path stays compiled,
    /// but hidden MoonProto diagnostics are not pulled into the dependency graph.
    #[cfg(not(feature = "moonproto-diagnostics"))]
    pub fn diag_fill_market_history_to_capacity(
        &self,
        core: CoreId,
        market: &str,
        now_ms: i64,
        span_ms: i64,
    ) -> bool {
        let provider = self
            .market_source
            .provider_of_market(core, market)
            .unwrap_or(core);
        log::warn!(
            "diag history fill disabled: MoonProto diagnostics feature is forbidden in terminal \
             core={} provider={} market={market} now_ms={now_ms} span_ms={span_ms}",
            crate::feed::core_label(core),
            crate::feed::core_label(provider)
        );
        false
    }

    /// Drain queued Engine action results from every core as `(core name, result)` pairs.
    ///
    /// Only the active window's shell calls this method, so each toast appears exactly once; at
    /// most one OS window is active at a time.
    pub fn take_engine_action_toasts(&mut self) -> Vec<(String, EngineActionResult)> {
        let mut out = Vec::new();
        for sess in &self.sessions {
            if let Some(core) = self.store.core_mut(sess.id) {
                for r in core.take_engine_actions() {
                    out.push((sess.name.clone(), r));
                }
            }
        }
        out
    }

    /// Remember a core whose market changed, for [`Self::take_market_switches`].
    ///
    /// Only `MarketChanged` counts: a restart keeps the core's markets, so its charts stay valid.
    /// Recorded whether or not the respawn is deferred to a running update, since the old markets
    /// are gone either way.
    ///
    /// An associated function over the one field, because the drain calls it while it iterates
    /// `self.sessions`.
    fn note_market_switch(
        switches: &mut Vec<CoreId>,
        core: CoreId,
        cause: crate::feed::IdentityStaleCause,
    ) {
        if cause == crate::feed::IdentityStaleCause::MarketChanged && !switches.contains(&core) {
            switches.push(core);
        }
    }

    /// Drain the cores that changed market (exchange, spot currency or Hyperliquid DEX) since the
    /// last call.
    ///
    /// Single consumer, the UI: every chart of such a core shows a market the core no longer has,
    /// and MoonBot asks clients to drop that selection.
    pub fn take_market_switches(&mut self) -> Vec<CoreId> {
        std::mem::take(&mut self.market_switches)
    }

    /// Drain the offers to restart a Compact core as `(core, core name, coins)` triples.
    ///
    /// Same single consumer as [`Self::take_engine_action_toasts`]. The core id travels with the
    /// name because the toast's button restarts that exact core, and display names can repeat.
    pub fn take_restart_offers(&mut self) -> Vec<(CoreId, String, Vec<String>)> {
        let mut out = Vec::new();
        for sess in &self.sessions {
            if let Some(coins) = self
                .store
                .core_mut(sess.id)
                .and_then(|core| core.take_restart_offer())
            {
                out.push((sess.id, sess.name.clone(), coins));
            }
        }
        out
    }

    /// Return an owned snapshot of every core's connection status for Settings window badges.
    pub fn status_map(&self) -> HashMap<CoreId, ConnStatus> {
        self.store.statuses().collect()
    }

    /// Return the retained connection FAULT of every core that has one, for the Settings badges.
    ///
    /// Separate from [`Self::status_map`] rather than folded into it: most cores never have a
    /// fault, so the map stays small, and the two are consumed by different code paths — the badge
    /// colour reads the status, only the tooltip reads the reason.
    ///
    /// Returns:
    ///     A core-id-keyed snapshot containing only cores with a retained fault.
    pub fn fault_map(&self) -> HashMap<CoreId, crate::feed::ConnFault> {
        self.sessions
            .iter()
            .filter_map(|s| {
                self.store
                    .core(s.id)
                    .and_then(|d| d.fault.clone())
                    .map(|f| (s.id, f))
            })
            .collect()
    }

    /// Return the retained STARTUP snapshot of every core, for the Settings badges.
    ///
    /// The still-syncing verdict is derived from the startup snapshot rather than from a fault —
    /// a core that merely never finished coming up produces no failure event at all — so the
    /// tooltip needs both maps.
    ///
    /// Returns:
    ///     A core-id-keyed startup snapshot for every core still retained by the session store.
    pub fn startup_map(&self) -> HashMap<CoreId, crate::feed::CoreStartupStatus> {
        self.sessions
            .iter()
            .filter_map(|s| self.store.core(s.id).map(|d| (s.id, d.startup)))
            .collect()
    }

    /// Summarize connections in one group as ready/total counts and non-ready core details.
    ///
    /// A group corresponds to an OS window, so each status bar reports only its own group.
    /// Every core that still has a session is counted with that group.
    /// How many cores have not settled yet — still `Connecting`, or partway through an init
    /// `Stage`. A session with no store entry at all counts as pending: it has not reported.
    ///
    /// "Settled" deliberately includes `Failed` and `Disconnected`. The question this answers is
    /// "has the machine finished coming up", not "is every core healthy" — a core that will never
    /// connect must not hold a caller forever. Callers that need a WORKING core must check for
    /// `Ready` themselves.
    ///
    /// Exists for diagnostic runs, which otherwise sleep a fixed interval before measuring: that is
    /// wrong in both directions, wasteful with one core and far too short with twenty.
    pub fn cores_pending(&self) -> usize {
        self.sessions
            .iter()
            .filter(|s| {
                let st = self
                    .store
                    .core(s.id)
                    .map(|d| d.status.clone())
                    .unwrap_or(ConnStatus::Connecting);
                matches!(st, ConnStatus::Connecting | ConnStatus::Stage(_))
            })
            .count()
    }

    /// The report handle of a core's live client, `None` when it has no client right now.
    ///
    /// For the Storage tab's re-download: the report writer re-declares the full-history sync on
    /// this handle after it committed the wipe, so the two cannot interleave.
    pub fn live_reports(&self, core: CoreId) -> Option<moonproto::MoonReports> {
        let sess = self.sessions.iter().find(|s| s.id == core)?;
        sess.handle.client.get().map(|client| client.reports())
    }

    /// Summarize one window group's connection state with the evidence needed for its status bar.
    ///
    /// A non-ready row carries its retained fault and startup snapshot as well as its coarse
    /// status, because the bar must explain the current retry without reaching back into the store
    /// after it has made the group-scoped snapshot.
    ///
    /// Args:
    ///     group: Configured window group whose sessions are summarized.
    ///
    /// Returns:
    ///     Ready and total counts plus canonically ordered non-ready core diagnostics.
    pub fn conn_summary_group(&self, group: &str) -> ConnSummary {
        let mut total = 0;
        let mut ready = 0;
        let mut down = Vec::new();
        let mut report_sync = Vec::new();
        for s in self.sessions.iter().filter(|s| s.group == group) {
            total += 1;
            let core = self.store.core(s.id);
            let st = core
                .map(|d| d.status.clone())
                .unwrap_or(ConnStatus::Connecting);
            if st == ConnStatus::Ready {
                ready += 1;
                if let Some(progress) = core.and_then(|d| d.report_sync) {
                    report_sync.push(crate::session::ReportSyncRow {
                        id: s.id,
                        name: s.name.clone(),
                        progress,
                    });
                }
            } else {
                down.push(crate::session::ConnDown {
                    id: s.id,
                    name: s.name.clone(),
                    status: st,
                    fault: core.and_then(|d| d.fault.clone()),
                    startup: core.map(|d| d.startup).unwrap_or_default(),
                });
            }
        }
        ConnSummary {
            ready,
            total,
            down,
            report_sync,
        }
    }

    /// Summarize license state for the cores in one group.
    ///
    /// License data arrives after connection and initialization, so `known` may be less than
    /// `total`; the UI must represent that distinction.
    pub fn license_summary_group(&self, group: &str) -> LicenseSummary {
        let mut out = LicenseSummary::default();
        for s in self.sessions.iter().filter(|s| s.group == group) {
            out.total += 1;
            let Some(core) = self.store.core(s.id) else {
                continue;
            };
            let Some(license) = core.license else {
                continue;
            };
            out.known += 1;
            if license.paid_version {
                out.paid += 1;
            } else {
                out.free += 1;
            }
            out.moon_credits += i64::from(license.moon_credits);
            out.moon_credits_hold += i64::from(license.moon_credits_hold);
            out.moon_credits_auction += i64::from(license.moon_credits_auction);
        }
        out
    }

    /// Reconnect one active core from the current config and reset its provider role.
    ///
    /// Args:
    ///     id: Core to reconnect.
    ///     config: Live application config, read for the core's current server/group state.
    ///     reports: Optional report-database channel.
    ///
    /// Returns:
    ///     Whether the respawn was actually issued. `false` means the core is absent from the
    ///     current configuration, or its server or group is inactive.
    pub fn reconnect(
        &mut self,
        id: CoreId,
        config: &AppConfig,
        reports: Option<&ReportTx>,
    ) -> bool {
        let Some(server) = config
            .servers
            .iter()
            .find(|s| s.id == id)
            .map(|s| key_dial::dialed(s, &self.dial_confirmed))
        else {
            return false;
        };
        if !(server.active && config.group(&server.group).active) {
            return false;
        }
        // Refresh ranks because reconnect may insert a missing session without reconciliation.
        self.config_order = config.servers.iter().map(|s| s.id).collect();
        let sig = conn_sig(&server);
        // Any respawn reads the identity afresh, so a deferred identity request is now moot.
        self.identity_respawns.fulfilled(id);
        self.respawn_session(
            server,
            sig,
            config.chart_memory_percent,
            reports,
            "reconnect",
        );
        true
    }
}
