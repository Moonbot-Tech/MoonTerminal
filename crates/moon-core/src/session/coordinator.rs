//! Market-plan coordinator: `Dedup` elects one provider per exchange and account currency and handles
//! failover, while in `PerCore` mode every core is its own provider. It computes served markets
//! from the union of open charts plus linger and distributes market roles to cores. This logic
//! extends the existing per-core feed and lives as `SessionManager` methods so the child module
//! can access the manager's fields.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use super::{CoreId, SessionManager};
use crate::feed::{ConnStatus, CoreCmd, ExchangeId};
use crate::market::MarketDataMode;

pub(crate) mod compact_split;
pub(crate) mod election;
pub(crate) mod silence;

/// Keep serving a market for this long after its last chart closes so a quick reopen does not
/// interrupt subscriptions or reads and reload history from scratch.
const UNSUB_DELAY: Duration = Duration::from_secs(5);

/// MoonProto's `ExchangeCode::FBinance`, Binance USDT Futures.
const BINANCE_FUTURES: u8 = 4;

/// Whether the market channel is on (`channels.markets`, or `MOON_MARKET_DIAG`/`MOON_RENDER_DIAG`).
fn market_diag_enabled() -> bool {
    crate::diagnostics::markets()
}

fn market_diag(msg: impl std::fmt::Display) {
    if market_diag_enabled() {
        log::info!("[market_diag] {msg}");
    }
}

impl SessionManager {
    /// Reconcile the markets currently held open as `(core, market)` pairs.
    /// This runs when desired market or order-book state is dirty and as an infrequent wall-clock
    /// fallback, not on every present or render frame. It re-elects providers, computes served
    /// markets per provider, and sends each core a market role only when that role changes.
    /// Returns whether catalog or per-market routing changed, invalidating their consumers.
    pub fn set_open(
        &mut self,
        desired: &[(CoreId, String)],
        desired_orderbook: &[(CoreId, String)],
    ) -> bool {
        let now = Instant::now();
        let providers_changed = self.reconcile_providers();
        self.sweep_coin_naming();
        self.sweep_arb_coverage();

        // 1. A provider's desired markets are the union of open charts routed to that quote group.
        //    The input is a list of pairs because one core may have several open markets
        //    across multiple panels; aggregate them into one set per provider.
        let mut desired_pm: HashMap<CoreId, HashSet<String>> = HashMap::new();
        for (core, market) in desired {
            if let Some(p) = self.market_source.provider_of_market(*core, market) {
                desired_pm.entry(p).or_default().insert(market.clone());
            }
        }
        // Aggregate markets requiring an order book per provider across all windows. The same
        // linger as candles: dropping the book the instant the last chart leaves made a quick
        // reopen wait on a cold subscribe while klines were still in the store.
        let mut orderbook_pm: HashMap<CoreId, HashSet<String>> = HashMap::new();
        for (core, market) in desired_orderbook {
            if let Some(p) = self.market_source.provider_of_market(*core, market) {
                orderbook_pm.entry(p).or_default().insert(market.clone());
            }
        }

        let (inserted, expired) = reconcile_linger(
            &mut self.wanted,
            &mut self.pending_drop,
            &desired_pm,
            now,
            UNSUB_DELAY,
        );
        for (p, m) in inserted {
            market_diag(format!("set_open reset provider={p} market={m}"));
            self.market_source.reset_market(p, &m);
        }
        for (p, m) in expired {
            self.market_source.drop_market(p, &m);
        }

        let _ = reconcile_linger(
            &mut self.wanted_orderbook,
            &mut self.pending_ob_drop,
            &orderbook_pm,
            now,
            UNSUB_DELAY,
        );

        // 3. Distribute roles to cores. A provider named in `core_provider` receives `(true, its
        //    markets)`; all other cores receive `(false, [])`. Send only changed roles.
        let provider_cores: HashSet<CoreId> = self.core_provider.values().copied().collect();
        let mut cmds: Vec<(CoreId, bool, Vec<String>, Vec<String>, Option<Vec<String>>)> =
            Vec::new();
        for sess in &self.sessions {
            let id = sess.id;
            // A split provider retains only the markets it owns; one that owns none stays
            // account-only, since an empty retain list would mean every market.
            let retain = self.compact_split.retain_of(id).map(<[String]>::to_vec);
            let is_prov =
                provider_cores.contains(&id) && retain.as_ref().is_none_or(|list| !list.is_empty());
            let retain = retain.filter(|_| is_prov);
            let mut markets: Vec<String> = if is_prov {
                self.wanted
                    .get(&id)
                    .map(|s| s.iter().cloned().collect())
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            markets.sort(); // Stable ordering allows direct comparison with `last_cmd`.
            // Order books stay a subset of `markets` (a book with no candle interest has nowhere
            // to live). Linger is already folded into `wanted_orderbook`, matching `wanted`.
            let mut orderbook_markets: Vec<String> = if is_prov {
                let lingering = self.wanted_orderbook.get(&id);
                markets
                    .iter()
                    .filter(|m| lingering.is_some_and(|s| s.contains(*m)))
                    .cloned()
                    .collect()
            } else {
                Vec::new()
            };
            orderbook_markets.sort();
            let role = (
                is_prov,
                markets.clone(),
                orderbook_markets.clone(),
                retain.clone(),
            );
            if self.last_cmd.get(&id) != Some(&role) {
                // A changed storage scope (provider flag or retained markets) may restart the
                // core's trade rings; its recorder cursors must not outlive them. No previous
                // role counts as changed: a provider that lost its role is forgotten here
                // (`reconcile_providers` drops its `last_cmd`) while the recorder still holds
                // its cursors, and MoonProto cleared its rings when it went account-only.
                let scope_changed = self
                    .last_cmd
                    .get(&id)
                    .is_none_or(|old| old.0 != role.0 || old.3 != role.3);
                if scope_changed && is_prov {
                    self.market_source.rescan_recorded_trades(id);
                }
                self.last_cmd.insert(id, role);
                cmds.push((id, is_prov, markets, orderbook_markets, retain));
            }
        }
        for (id, provider, markets, orderbook_markets, retain) in cmds {
            if let Some(s) = self.sessions.iter().find(|s| s.id == id) {
                market_diag(format!(
                    // `provider` here is the is-provider FLAG, not another core's id.
                    "set_open send {} provider={provider} markets={markets:?} \
                     orderbook={orderbook_markets:?}",
                    crate::feed::core_label(id)
                ));
                let _ = s.handle.cmd_tx.send(CoreCmd::SetMarket {
                    provider,
                    markets,
                    orderbook_markets,
                    retain,
                });
            }
        }
        providers_changed
    }

    /// Write each core's spelling of the coins the naming channel follows.
    ///
    /// Here rather than in the market source because the line needs the SERVER's name and its
    /// venue, which the source does not hold — and here rather than on a timer of its own because
    /// this tick already runs whenever the market state moves, and the channel costs one atomic
    /// load while it is off.
    fn sweep_coin_naming(&self) {
        if !crate::coin_naming::enabled() {
            return;
        }
        for sess in &self.sessions {
            let venue = self.venue_caption(sess.id);
            self.market_source
                .dump_coin_naming(sess.id, &sess.name, &venue);
        }
    }

    /// The caption a diagnostic line names a core's venue by.
    ///
    /// The directory's brand where it knows the platform, the core's own caption where it does
    /// not: an unnamed venue must still identify its row.
    fn venue_caption(&self, core: CoreId) -> String {
        self.core_venue
            .get(&core)
            .map(|venue| match venue.resolved() {
                Some(v) => v.brand.display().to_string(),
                None => venue.reported.clone(),
            })
            .unwrap_or_default()
    }

    /// Start a sweep of every core's arbitrage coverage when the channel is on and one is due.
    ///
    /// On this tick for the reason the naming sweep is: the line needs the server's name and its
    /// venue, and the off case costs one atomic load. The scan itself does NOT run here — it reads
    /// every market of every core once per watched venue, and this tick is the UI thread's — so it
    /// is handed to a thread of its own with a clone of the market source, which is an `Arc`.
    ///
    /// The venue is written with its platform code and DEX name beside the brand: the question the
    /// channel answers is per venue KIND, and `Binance` alone does not say spot from futures.
    fn sweep_arb_coverage(&self) {
        let Some(guard) = crate::arb_coverage::begin_sweep(crate::util::time::now_unix_ms_i64())
        else {
            return;
        };
        let cores: Vec<(CoreId, String, String)> = self
            .sessions
            .iter()
            .map(|sess| {
                let venue = match self.core_venue.get(&sess.id) {
                    Some(venue) => format!(
                        "{} code={} dex={:?}",
                        self.venue_caption(sess.id),
                        venue.id.code,
                        venue.dex
                    ),
                    None => "unidentified".to_string(),
                };
                (sess.id, sess.name.clone(), venue)
            })
            .collect();
        let source = self.market_source.clone();
        let spawned = std::thread::Builder::new()
            .name("arb-coverage".to_string())
            .spawn(move || {
                // Held for the whole sweep and dropped on every exit, a panic included, so a
                // failed sweep cannot leave the gate closed.
                let _guard = guard;
                for (core, name, venue) in cores {
                    // Switched off mid-sweep: the writer would discard the rest anyway, so do not
                    // read thirty catalogs to produce nothing.
                    if !crate::arb_coverage::enabled() {
                        break;
                    }
                    let now = crate::util::time::now_unix_ms_i64();
                    if let Some(coverage) = source.arb_coverage(core, now) {
                        crate::arb_coverage::record(core, &name, &venue, &coverage, now);
                    }
                }
            });
        if let Err(error) = spawned {
            // The guard went down with the closure, so the next period tries again.
            log::warn!("arb coverage sweep could not start: {error}");
        }
    }

    /// Map every core to itself as its own market-data provider, and send no market role.
    ///
    /// For a headless host (the station), which reads each core's catalog and addresses its
    /// trades by the core's own exchange but must never subscribe a core to its exchange's live
    /// trade stream — which only [`Self::set_open`]'s role commands do. Call it once after
    /// [`Self::start`] and again whenever a drain reports [`super::DrainStats::identity`].
    pub fn map_cores_to_themselves(&mut self) {
        self.set_market_mode(MarketDataMode::PerCore);
        self.reconcile_providers();
    }

    /// Rebuild core routing and retain one provider per exchange and account currency.
    /// `Dedup` prefers a Ready member that is not a confirmed Compact core and receives most of its
    /// markets' trades, then a Ready one that leaves most of them out
    /// ([`Self::leaves_most_trades_out`]), then a Ready Compact core, retaining the group's current
    /// provider among the best of those and falling back to its first available core when none are
    /// Ready (`election::elect`). A group whose elected provider is a Ready Compact core and that
    /// has two or more of them is split between them instead (`compact_split`): each becomes its
    /// own catalog provider and every market goes to one owner, re-assigned on every pass. A
    /// provider — elected or split owner — that stops being Ready keeps its role for
    /// `election::FAILOVER_GRACE` before failover or hand-over runs; the pass after the grace, at
    /// most a fallback tick later, moves it. A provider that stays Ready but delivers no trade for
    /// `silence::SILENCE_LIMIT` is ranked after its group's other Ready cores of its kind
    /// (`election::rank`) from that pass on ([`Self::watch_silent_providers`]). In `PerCore`, every
    /// core is its own provider.
    /// Returns whether effective catalog or quote-group routing changed.
    fn reconcile_providers(&mut self) -> bool {
        let now = Instant::now();
        self.watch_silent_providers(now);
        let serving: HashSet<CoreId> = self
            .providers
            .values()
            .copied()
            .chain(
                self.sessions
                    .iter()
                    .map(|s| s.id)
                    .filter(|core| self.compact_split.is_provider(*core)),
            )
            .collect();
        let sessions: HashSet<CoreId> = self.sessions.iter().map(|s| s.id).collect();
        self.ready_lapses.retain(|core| sessions.contains(&core));
        // In session order, like the cores they are paired with below.
        let partial: Vec<Option<bool>> = self
            .sessions
            .iter()
            .map(|s| self.leaves_most_trades_out(s.id))
            .collect();
        // Preserve session order so readiness ties never depend on HashMap iteration.
        let infos: Vec<election::ElectionCore<'_>> = self
            .sessions
            .iter()
            .zip(partial)
            .map(|(s, partial)| {
                let key = self.core_venue.get(&s.id).map(|venue| {
                    election::provider_identity(venue.id, self.core_market.get(&s.id))
                });
                let data = self.store.core(s.id);
                let ready = self.ready_lapses.election_ready(
                    s.id,
                    data.is_some_and(|d| matches!(d.status, ConnStatus::Ready)),
                    serving.contains(&s.id),
                    now,
                );
                election::ElectionCore {
                    id: s.id,
                    exchange: key,
                    currency: self.core_base.get(&s.id).map(String::as_str),
                    ready,
                    // Read on every pass like readiness, so the Ping that first reports the mode
                    // re-elects within the next `set_open` without a trigger of its own.
                    compact: data.and_then(|d| d.sys.extreme_memory_mode),
                    partial,
                    silent: self.silent_providers.is_silent(s.id),
                }
            })
            .collect();

        let mut new_core_provider: HashMap<CoreId, CoreId> = HashMap::new();
        let mut split_groups = Vec::new();

        match self.mode {
            MarketDataMode::PerCore => {
                for core in &infos {
                    new_core_provider.insert(core.id, core.id);
                }
                self.providers.clear();
                self.compact_split = Default::default();
            }
            MarketDataMode::Dedup => {
                let (elected, mut mapping) = election::elect(&infos, &self.providers);
                // A switch costs the group's tape, so it is worth one line in the app log.
                for (key, new) in &elected {
                    if let Some(old) = self.providers.get(key).filter(|old| *old != new) {
                        log::info!(
                            "market provider of {:?}/{} moved: core {old} -> core {new}",
                            key.exchange,
                            key.currency.as_deref().unwrap_or("?"),
                        );
                    }
                }
                // A group served only by Compact cores is split between them (`compact_split`).
                let split =
                    self.compact_split
                        .split(&self.market_source, &infos, &elected, &mut mapping);
                new_core_provider = mapping;
                split_groups = split.groups;
                // A key change may retain a tape. Drop only providers no longer elected anywhere,
                // counting the cores a split made providers of their own catalogs.
                let retained: HashSet<_> = elected
                    .values()
                    .copied()
                    .chain(
                        new_core_provider
                            .keys()
                            .copied()
                            .filter(|core| self.compact_split.is_provider(*core)),
                    )
                    .collect();
                let old_providers: HashSet<_> = self
                    .providers
                    .values()
                    .copied()
                    .chain(split.retired.iter().copied())
                    .collect();
                for old in old_providers {
                    if !retained.contains(&old) {
                        self.market_source.drop_provider(old);
                        self.wanted.remove(&old);
                        self.wanted_orderbook.remove(&old);
                        self.last_cmd.remove(&old);
                        self.pending_drop.retain(|(pp, _), _| *pp != old);
                        self.pending_ob_drop.retain(|(pp, _), _| *pp != old);
                    }
                }
                self.providers = elected;
            }
        }

        self.market_source.set_provider_map(&new_core_provider);
        // Catalogs stay within the core's group; individual markets may use another currency's
        // tape, but only on the exact same exchange (including the DEX identity). A split group
        // has no single provider to point a currency at: its markets go to their owners below.
        let mut overrides: HashMap<CoreId, HashMap<Box<str>, CoreId>> = HashMap::new();
        for core in &infos {
            for (key, &provider) in &self.providers {
                if split_groups.iter().any(|(split, _)| split == key) {
                    continue;
                }
                if core.exchange == Some(key.exchange)
                    && new_core_provider.get(&core.id) != Some(&provider)
                    && infos
                        .iter()
                        .any(|candidate| candidate.id == provider && candidate.ready)
                {
                    if let Some(currency) = &key.currency {
                        overrides
                            .entry(core.id)
                            .or_default()
                            .insert(currency.clone(), provider);
                    }
                }
            }
        }
        let overrides_changed = self.market_source.set_market_provider_overrides(&overrides);
        let owners_by_core = owners_by_core(&infos, &split_groups);
        let owners_changed = self.market_source.set_market_owners(&owners_by_core);
        // Stable provider exchange identities key the local kline cache, allowing cores on one
        // exchange to share cached data and preserving that cache across provider elections.
        let provider_exchange: HashMap<CoreId, ExchangeId> = new_core_provider
            .values()
            .filter_map(|p| self.core_venue.get(p).map(|venue| (*p, venue.id)))
            .collect();
        self.market_source.set_provider_exchanges(provider_exchange);
        // Every core's venue, not just the elected providers': the arbitrage column keeps a pane's
        // own exchange out of its own column, and a pane sits on a core whether or not that core
        // serves prices.
        self.market_source.set_core_venues(&self.core_venue);
        let changed =
            self.core_provider != new_core_provider || overrides_changed || owners_changed;
        self.core_provider = new_core_provider;
        changed
    }

    /// Whether `core`'s "No trades on markets" setting leaves most of its markets' trades out
    /// (`election::leaves_most_out`).
    ///
    /// Such a core looks healthy to everything else the election reads: it is Ready, not Compact,
    /// and the few markets it still receives keep it from being marked silent. Only a Binance USDT
    /// Futures core acts on the setting; elsewhere the text is a leftover of copied settings.
    ///
    /// Read from the retained settings on every pass, like readiness: the client asks for them by
    /// itself after every connect and the core sends them again after each change, so an edit is
    /// followed without a trigger of its own. The copy kept over a reconnect is used too — it is
    /// the best knowledge of a core that may be the first to come back — and the fresh one
    /// replaces it. Without a list this costs one comparison.
    ///
    /// Returns:
    ///     `Some(false)` too where the answer changes nothing: outside `Dedup` and for a Compact
    ///     core, which `election::rank` orders by its mode. `None` while the core's settings or its
    ///     market list have not arrived.
    fn leaves_most_trades_out(&self, core: CoreId) -> Option<bool> {
        let data = self.store.core(core)?;
        let acts = self.mode == MarketDataMode::Dedup
            && data.sys.extreme_memory_mode != Some(true)
            && self
                .core_venue
                .get(&core)
                .is_some_and(|venue| venue.id.code == BINANCE_FUTURES);
        if !acts {
            return Some(false);
        }
        let list = data
            .core_config
            .as_ref()?
            .special
            .no_trades_markets_text
            .trim();
        if list.is_empty() {
            return Some(false);
        }
        let tickers = self.market_source.traded_tickers(core)?;
        Some(election::leaves_most_out(list, &tickers))
    }

    /// Feed this pass's trade marks to `silence::SilentProviders`, before the election reads them.
    ///
    /// Watched are the Ready cores whose last role subscribed them to their core's whole trade
    /// stream: in `Dedup` mode, an elected provider outside a Compact split. A split owner keeps
    /// only its own markets' trades (`retain`), so its client stamps only those, and a handful of
    /// quiet markets would read as a silent core whose markets no other core holds. In `PerCore`
    /// mode every core serves only itself, so there is nothing to prefer instead.
    fn watch_silent_providers(&mut self, now: Instant) {
        let sessions: HashSet<CoreId> = self.sessions.iter().map(|s| s.id).collect();
        self.silent_providers
            .retain(|core| sessions.contains(&core));
        let watched: Vec<CoreId> = if self.mode == MarketDataMode::Dedup {
            self.sessions
                .iter()
                .map(|s| s.id)
                .filter(|id| {
                    self.last_cmd
                        .get(id)
                        .is_some_and(|(provider, _, _, retain)| *provider && retain.is_none())
                        && self
                            .store
                            .core(*id)
                            .is_some_and(|d| matches!(d.status, ConnStatus::Ready))
                })
                .collect()
        } else {
            Vec::new()
        };
        self.silent_providers
            .watch_only(|core| watched.contains(&core));
        for core in watched {
            let mark = self.market_source.trade_tail_mark(core);
            self.silent_providers.observe(core, mark, now);
        }
    }
}

/// Each core's per-market tape owners: the tables of every split group on the core's exchange.
///
/// Members of a split group need them to reach the markets other members own; a core of another
/// currency on the same exchange needs them in place of the currency override an unsplit group
/// gives it, which would point at one member that owns only part of the group. Markets of two
/// groups differ by their quote, so merging the tables never has two owners for one name; a core
/// on one split exchange shares its table without a copy.
///
/// Args:
///     infos: The election input, in session order.
///     groups: Each split group's market → owner table.
///
/// Returns:
///     Consumer core → market → owning core, only for cores on an exchange with a split group.
fn owners_by_core(
    infos: &[election::ElectionCore<'_>],
    groups: &[(
        election::ProviderKey,
        std::sync::Arc<HashMap<Box<str>, CoreId>>,
    )],
) -> HashMap<CoreId, std::sync::Arc<HashMap<Box<str>, CoreId>>> {
    let mut out: HashMap<CoreId, std::sync::Arc<HashMap<Box<str>, CoreId>>> = HashMap::new();
    for core in infos {
        let mut tables = groups
            .iter()
            .filter(|(key, _)| core.exchange == Some(key.exchange))
            .map(|(_, table)| table);
        let Some(first) = tables.next() else {
            continue;
        };
        let mut merged = std::sync::Arc::clone(first);
        for table in tables {
            let merged = std::sync::Arc::make_mut(&mut merged);
            for (market, owner) in table.iter() {
                merged.entry(market.clone()).or_insert(*owner);
            }
        }
        out.insert(core.id, merged);
    }
    out
}

/// Insert newly desired markets, linger the rest, and drop those whose linger has expired.
///
/// The same 5-second linger candles already used: cancelling a pending drop when the market is
/// wanted again is what makes a quick reopen free, and expiring on `now` rather than on the
/// next consumer is what eventually releases the subscription.
///
/// Args:
///     wanted: Markets currently served, including those still lingering.
///     pending: Deadline per `(provider, market)` that no consumer still wants.
///     desired: Markets with a live consumer, keyed by provider.
///     now: Coordinator clock.
///     delay: Linger after the last consumer leaves.
///
/// Returns:
///     Newly inserted markets, then expired ones, each as `(provider, market)`.
fn reconcile_linger(
    wanted: &mut HashMap<CoreId, HashSet<String>>,
    pending: &mut HashMap<(CoreId, String), Instant>,
    desired: &HashMap<CoreId, HashSet<String>>,
    now: Instant,
    delay: Duration,
) -> (Vec<(CoreId, String)>, Vec<(CoreId, String)>) {
    let mut inserted = Vec::new();
    for (provider, markets) in desired {
        let served = wanted.entry(*provider).or_default();
        for market in markets {
            pending.remove(&(*provider, market.clone()));
            if served.insert(market.clone()) {
                inserted.push((*provider, market.clone()));
            }
        }
    }

    let mut to_schedule = Vec::new();
    for (provider, markets) in wanted.iter() {
        for market in markets {
            let still = desired
                .get(provider)
                .is_some_and(|set| set.contains(market));
            if !still {
                to_schedule.push((*provider, market.clone()));
            }
        }
    }
    for key in to_schedule {
        pending.entry(key).or_insert(now + delay);
    }

    let expired: Vec<(CoreId, String)> = pending
        .iter()
        .filter(|(_, &deadline)| now >= deadline)
        .map(|(key, _)| key.clone())
        .collect();
    for (provider, market) in &expired {
        pending.remove(&(*provider, market.clone()));
        if let Some(served) = wanted.get_mut(provider) {
            served.remove(market);
        }
    }
    (inserted, expired)
}

#[cfg(test)]
mod tests;
