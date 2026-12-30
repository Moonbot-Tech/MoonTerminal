//! Signature-gated caches for the asset table and the wallet section.

use super::*;
use moon_core::account::AccountIdentity;
use moon_core::config::{AppConfig, ServerConfig};
use moon_core::session::CoreStore;
use moon_core::session::store::CoreData;
use moon_core::venue::CoreVenue;

/// Folds every configured id and total mode without allocating, including out-of-scope cores.
pub(super) fn total_modes_sig(servers: &[moon_core::config::ServerConfig]) -> u64 {
    servers.iter().fold(0u64, |sig, server| {
        sig.wrapping_mul(31)
            .wrapping_add(server.id)
            .wrapping_mul(31)
            .wrapping_add(server.total_mode as u64)
    })
}

#[cfg(test)]
mod tests;

/// Hashes cached captions and fallback-quote configuration that have no data revision.
pub(super) fn asset_labels_sig<'a>(
    cores: impl Iterator<Item = (CoreId, &'a str)>,
    servers: &[moon_core::config::ServerConfig],
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for (id, name) in cores {
        id.hash(&mut h);
        name.hash(&mut h);
    }
    for server in servers {
        server.id.hash(&mut h);
        server.market.hash(&mut h);
    }
    h.finish()
}

/// Cache work selected from explicit full-row, sale-marker, and periodic inputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AssetsRefresh {
    /// Replace every cache and retry missing transfer snapshots.
    Full,
    /// Replace sale markers while retaining rows, balances, and wallet caches.
    SaleOnly,
    /// Keep every cache and skip notification.
    None,
}

/// Retries catalogue-dependent rows on admitted clock ticks until their markets resolve.
pub(super) fn market_rebuild_due(
    step: crate::panels::common::GateStep,
    has_unresolved_market: bool,
) -> bool {
    use crate::panels::common::GateStep;
    step == GateStep::Rebuild || (step == GateStep::Repaint && has_unresolved_market)
}

/// Gives full-key changes and admitted gate ticks priority over order-only marker refreshes.
pub(super) fn assets_refresh(
    prev_key: Option<(u64, u64)>,
    key: (u64, u64),
    prev_sale: Option<u64>,
    sale: u64,
    gate_due: bool,
) -> AssetsRefresh {
    if prev_key != Some(key) || gate_due {
        AssetsRefresh::Full
    } else if prev_sale != Some(sale) {
        AssetsRefresh::SaleOnly
    } else {
        AssetsRefresh::None
    }
}

/// Advance represented identities together with the work admitted by the existing render gate.
pub(super) fn assets_observe_step(
    prev_key: Option<(u64, u64)>,
    key: (u64, u64),
    prev_sale: Option<u64>,
    sale: u64,
    gate_due: bool,
) -> (AssetsRefresh, Option<(u64, u64)>, Option<u64>) {
    let refresh = assets_refresh(prev_key, key, prev_sale, sale, gate_due);
    match refresh {
        AssetsRefresh::Full => (refresh, Some(key), Some(sale)),
        AssetsRefresh::SaleOnly => (refresh, prev_key, Some(sale)),
        AssetsRefresh::None => (refresh, prev_key, prev_sale),
    }
}

/// Clock ticks retry missing snapshots without replacing retained row or wallet caches.
pub(super) fn repaint_retries_transfers(
    refresh: AssetsRefresh,
    step: crate::panels::common::GateStep,
) -> bool {
    step == crate::panels::common::GateStep::Repaint && refresh != AssetsRefresh::Full
}

/// Combines full-cache and order-only identities for the existing repaint gate.
pub(super) fn mix(assets: u64, sale: u64) -> u64 {
    assets.wrapping_mul(31).wrapping_add(sale)
}

/// A publication is not a reply: it can be empty, retained from the old connection,
/// or contain only a different wallet. Ask once for all wallets on each ready connection.
fn wallet_request_due(last: Option<(u64, u64)>, ready: bool, connection: (u64, u64)) -> bool {
    ready && last != Some(connection)
}

/// Folds scoped order revisions in canonical core order for sale-marker invalidation.
pub(super) fn sale_revisions_sig(cores: impl Iterator<Item = (CoreId, u64)>) -> u64 {
    cores.fold(0u64, |sig, (id, rev)| {
        sig.wrapping_mul(31)
            .wrapping_add(id)
            .wrapping_mul(31)
            .wrapping_add(rev)
    })
}

/// Returns the order-only identity of the cores represented by the cached sale markers.
pub(super) fn sale_sig(b: &Backend, cores: &[(CoreId, String)]) -> u64 {
    let store = b.session.store();
    sale_revisions_sig(
        cores
            .iter()
            .map(|(id, _)| (*id, store.core(*id).map_or(0, |core| core.orders_table_rev))),
    )
}

impl AssetsView {
    /// Full-cache signature for data, trust, captions, fallback quotes and account-total settings.
    pub(super) fn assets_sig(&self, b: &Backend) -> u64 {
        use std::hash::{Hash, Hasher};
        let store = b.session.store();
        // The footer total folds cores by account and per-core setting; neither bumps a data
        // revision (a Settings change, or `AuthCheck` arriving after the balance), so both enter
        // the signature directly. Configured modes use one allocation-free fold, including
        // out-of-scope settings whose changes can conservatively trigger an extra rebuild.
        // One hasher for every merge key: the key holds strings, so it is hashed, but only once.
        let mut keys = std::collections::hash_map::DefaultHasher::new();
        let cores = self.query_cores(b);
        let labels = asset_labels_sig(
            cores.iter().map(|(id, name)| (*id, name.as_str())),
            &b.config.servers,
        );
        // The wallet core's brand names and hides the wallet columns, and a venue that lands after
        // the wallets moves no data revision. Neither the merge keys (absent on a core that states
        // no account identity) nor the query cores (the wallet core may sit outside the filter)
        // are sure to carry it, so it is hashed on its own.
        self.effective_wallet_core(b)
            .and_then(|core| core_brand(b, core))
            .hash(&mut keys);
        // The idle-money marks judge each account by ALL its cores, the hidden ones included, so
        // every configured core's wallet account and wallet revision enter here: a sibling outside
        // the filter that refreshes, or an account identity that lands after the wallets, moves
        // no revision of the scoped cores.
        idle_sig(b).hash(&mut keys);
        let sig = cores
            .iter()
            // Include CoreId so canonical reordering invalidates the cache when state is unchanged.
            .map(|(id, _)| (*id, store.core(*id)))
            .fold(0u64, |a, (id, core)| {
                b.session.account_merge_key(id).hash(&mut keys);
                let a = a.wrapping_mul(31).wrapping_add(id);
                let Some(c) = core else {
                    return a;
                };
                a.wrapping_mul(31)
                    .wrapping_add(c.assets_rev)
                    .wrapping_mul(31)
                    .wrapping_add(c.transfer_rev)
                    .wrapping_mul(31)
                    .wrapping_add(c.operation_incarnation())
                    // Hash the rendered trust state rather than selected ingredients. Status
                    // transitions bump no data revision, but they can change `balance_state()`
                    // and must therefore invalidate the rendered balance immediately.
                    .wrapping_mul(31)
                    .wrapping_add(c.balance_state().code())
                    // The footer total has a trust state of its own, which can go stale while the
                    // row stays unpriced.
                    .wrapping_mul(31)
                    .wrapping_add(c.account_state().code())
                    // The Compact note above the footer names these cores; a mode reported by a
                    // later Ping moves no data revision, and a quiet account would keep the old
                    // note until some unrelated balance event.
                    .wrapping_mul(31)
                    .wrapping_add(u64::from(c.is_compact()))
            });
        sig.wrapping_mul(31)
            .wrapping_add(keys.finish())
            .wrapping_mul(31)
            .wrapping_add(labels)
            .wrapping_mul(31)
            .wrapping_add(total_modes_sig(&b.config.servers))
    }

    /// Full-row cache identity from the asset/balance signature and dust threshold. Kept in one
    /// place because the backend observer and `rebuild_cache` must use the same identity.
    pub(super) fn cache_key(&self, sig: u64) -> (u64, u64) {
        (sig, self.min_value_usd.to_bits())
    }

    /// Rebuild all render caches from one backend snapshot.
    ///
    /// Args:
    ///     b: Backend snapshot providing full validity and effective query scopes.
    ///
    /// Returns:
    ///     Nothing; retained state is reconciled and every render cache is replaced in place.
    pub(super) fn rebuild_cache(&mut self, b: &Backend) {
        if self.gate.defer_if_inactive() {
            return;
        }
        crate::diag::bump(&crate::diag::ASSETS_REBUILD);
        let _rebuild_us = crate::diag::scope(&crate::diag::ASSETS_REBUILD_US);
        let sig = self.assets_sig(b);
        // Cache membership data; the dropdown ranks again at render time.
        let cores: Vec<(CoreId, String)> = self.scope_cores(b).into_iter().collect();
        let valid: Vec<CoreId> = cores.iter().map(|(core, _)| *core).collect();
        let query_cores = self.query_cores(b);
        let effective: Vec<CoreId> = query_cores.iter().map(|(core, _)| *core).collect();
        if self.block.owns_display() {
            // A stopped core drops out of the query, never out of the next picker edit.
            super::reconcile_wallet(&valid, &effective, &mut self.selected_core);
        } else {
            super::reconcile_retained_assets_state(
                &valid,
                &effective,
                &mut self.sel_cores,
                &mut self.selected_core,
            );
        }
        self.cached_cores = query_cores;
        let store = b.session.store();
        self.cached_compact_cores = self
            .cached_cores
            .iter()
            .filter(|(core, _)| store.core(*core).is_some_and(CoreData::is_compact))
            .map(|(_, name)| name.clone())
            .collect();
        // Retained filters were reconciled against `cores`, the full configured/live universe;
        // `cached_cores` is intentionally only the effective query scope.
        self.request_missing_transfers(b);
        self.order_marks = Rc::new(self.collect_order_marks(b));
        self.sale_sig = Some(sale_sig(b, &self.cached_cores));
        // Apply the header sort here, over the collector's default order: rows are rebuilt on data
        // changes — each core publishes about once a second, and the staggered publishes of a
        // multi-core scope reach the gate's 4 Hz cap (`assets_rebuild` in the render diagnostics) —
        // so it costs one pass per rebuild and nothing per repaint. With no active sort this is a no-op and `collect`'s
        // descending-value order stands.
        // Losing the last selected core above can turn a Classic filter back into "all".
        let current = self.query_cores(b);
        let mut entries = self.collect(b, &current);
        let markets = b.session.market_source();
        self.has_unresolved_market = entries.iter().any(|entry| {
            !entry.market_exists
                || markets
                    .market_label(entry.core, &entry.row.market)
                    .canonic
                    .is_empty()
        });
        self.sort_entries(&mut entries);
        self.cached_entries = Rc::new(entries);
        self.cached_aggs = Rc::new(Self::per_core(b, current));
        // The roster's measured width is a property of these aggregates, so it dies with them.
        // Clearing rather than recomputing: measuring needs an `App` this method does not have,
        // and the first `render` that actually shows the wallets section refills it.
        self.cached_roster_auto_w = None;
        self.cached_all_futures = self.all_scope_cores_futures(b);
        self.rebuild_wallet_cache(b);
        self.rebuild_idle(b);
        // Skip non-finite row values so one bad price cannot turn the whole Σ into `NaN`, but
        // COUNT what was skipped — a silently shortened sum is indistinguishable from an honest
        // one, and the footer needs to say so.
        // Sum exactly what the rows DISPLAY, so Σ is the sum of the column above it.
        let (mut sum, mut excluded) = (0.0f64, 0usize);
        for e in self.cached_entries.iter() {
            if e.display_value.is_finite() {
                sum += e.display_value;
            } else {
                excluded += 1;
            }
        }
        self.cached_total_value = sum;
        self.cached_value_excluded = excluded;
        self.cached_scope_marker = self.scope_marker(b);
        self.cache_sig = Some(self.cache_key(sig));
    }

    /// Only live panels may ask a core for a fresh wallet snapshot.
    pub(super) fn request_missing_transfers(&mut self, b: &Backend) {
        if self.block.is_preview() {
            return;
        }
        let store = b.session.store();
        for &(id, _) in &self.cached_cores {
            let Some(data) = store.core(id) else { continue };
            let ready = matches!(data.status, moon_core::feed::ConnStatus::Ready);
            let connection = (data.operation_incarnation(), data.conn_epoch);
            if !wallet_request_due(self.wallet_requests.get(&id).copied(), ready, connection) {
                continue;
            }
            match b.session.refresh_transfer_assets(id) {
                Ok(()) => {
                    self.wallet_requests.insert(id, connection);
                }
                Err(error) => log::warn!(
                    "assets initial refresh failed for {}: {error}",
                    moon_core::feed::core_label(id)
                ),
            }
        }
    }

    /// Build the wallet-detail cache identity from effective scope and transfer data.
    ///
    /// Args:
    ///     b: Backend snapshot providing workspace ownership and transfer revisions.
    ///
    /// Returns:
    ///     Effective wallet core, its brand, its transfer revision, and the dust-threshold bit
    ///     pattern. The brand is part of the key because it decides which columns exist and what
    ///     they are called, and a core's venue can arrive after its wallets without moving the
    ///     transfer revision.
    pub(super) fn wallet_cache_key(&self, b: &Backend) -> WalletCacheKey {
        let selected_core = self.effective_wallet_core(b);
        let data = selected_core.and_then(|core| b.session.store().core(core));
        let brand = selected_core.and_then(|core| core_brand(b, core));
        (
            selected_core,
            brand,
            data.map_or(0, |cd| cd.transfer_rev),
            self.min_value_usd.to_bits(),
            data.map_or(0, |cd| cd.operation_incarnation()),
        )
    }

    /// Refresh displayed wallets and retire open transfers only when the host changes.
    pub(super) fn rebuild_wallet_cache(&mut self, b: &Backend) {
        let key = self.wallet_cache_key(b);
        if self.cached_wallet_key == Some(key) {
            return;
        }
        if self.cached_wallet_key.map(|k| (k.0, k.4)) != Some((key.0, key.4)) {
            self.wallet_revision = self.wallet_revision.wrapping_add(1);
        }
        let Some(core) = key.0 else {
            self.cached_wallets = Rc::new(Vec::new());
            self.cached_wallet_key = Some(key);
            return;
        };
        let Some(cd) = b.session.store().core(core) else {
            self.cached_wallets = Rc::new(Vec::new());
            self.cached_wallet_key = Some(key);
            return;
        };
        let brand = key.1;
        let mut snapshots = Vec::new();
        for kind in WalletKind::ALL {
            let all_items = cd.transfer_assets.wallet(kind);
            let total_count = all_items.len();
            if !kind.is_shown(brand, total_count) {
                continue;
            }
            let thr = self.min_value_usd;
            let mut rows: Vec<TransferAssetRow> = all_items
                .iter()
                .filter(|a| super::wallets::above_dust(a.value_usdt, thr))
                .cloned()
                .collect();
            rows.sort_by(|a, b| {
                b.value_usdt
                    .partial_cmp(&a.value_usdt)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            snapshots.push(WalletColumnSnapshot {
                kind,
                brand,
                total_count,
                rows,
            });
        }
        self.cached_wallets = Rc::new(snapshots);
        self.cached_wallet_key = Some(key);
    }

    /// Recompute the idle-money marks of the wallets core list ([`super::idle`]).
    ///
    /// Include every configured core, even those outside the panel scope or switched off.
    /// The mark lands on the account's first visible core only after every possible member
    /// can be accounted for.
    /// Reads `cached_aggs`, so it runs after they are rebuilt.
    pub(super) fn rebuild_idle(&mut self, b: &Backend) {
        let store = b.session.store();
        let venues = b.session.core_venues();
        let visible: std::collections::HashSet<CoreId> =
            self.cached_cores.iter().map(|(id, _)| *id).collect();
        // The cores the footer total counts — the same aggregates it is summed from, so the idle
        // sum beside it cannot disagree about a core set to stay out of the total.
        let counted: std::collections::HashSet<CoreId> = self
            .cached_aggs
            .iter()
            .filter(|agg| agg.mode != moon_core::config::TotalMode::Exclude)
            .map(|agg| agg.id)
            .collect();
        let mut inputs = idle_inputs(&b.config, store, |id| {
            (venues.get(&id), b.session.account_identity(id))
        });
        for input in &mut inputs {
            input.visible = visible.contains(&input.core);
            input.counted = counted.contains(&input.core);
        }
        let report = super::idle::idle_report(&inputs, self.min_value_usd);
        // The footer's share stays in unix-ms: the tooltip words its age as it opens
        // (`AssetsView::footer_tip`), in the clock zone and against the day of that moment.
        self.cached_idle_footer = super::idle::footer_idle(&report);
        self.cached_idle = Rc::new(report);
    }
}

/// Whether a core is connected and ready right now — the only state in which the idle-money
/// marks take its exchange account for established (`idle::IdleInput::ready`).
fn core_ready(core: &CoreData) -> bool {
    core.status == moon_core::feed::ConnStatus::Ready
}

/// Whether the terminal is configured to connect to this core, including its group switch.
fn idle_connection_enabled(config: &AppConfig, server: &ServerConfig) -> bool {
    server.active
        && config
            .group_ref(&server.group)
            .is_none_or(|group| group.active)
}

/// Build wallet inputs in canonical order. Cores without a ready connection may trade from an
/// account on any exchange, so only ready connections supply venue, account and wallet data.
pub(super) fn idle_inputs<'a>(
    config: &AppConfig,
    store: &'a CoreStore,
    identity: impl Fn(CoreId) -> (Option<&'a CoreVenue>, Option<AccountIdentity>),
) -> Vec<super::idle::IdleInput<'a>> {
    let mut inputs: Vec<_> = config
        .servers
        .iter()
        .map(|server| {
            let id = server.id;
            let core = store
                .core(id)
                .filter(|core| idle_connection_enabled(config, server) && core_ready(core));
            let (reported_venue, account) = core.map_or((None, None), |_| identity(id));
            let venue = reported_venue.and_then(CoreVenue::resolved);
            super::idle::IdleInput {
                core: id,
                visible: false,
                counted: false,
                ready: core.is_some(),
                exchange_known: reported_venue.is_some(),
                venue,
                key: moon_core::venue::wallets_key(venue, account),
                wallets: core
                    .filter(|cd| cd.transfer_rev > 0)
                    .map(|cd| &cd.transfer_assets),
                seen_ms: core.map_or([0; 3], |cd| cd.transfer_seen_ms),
            }
        })
        .collect();
    CoreOrder::new(config).sort_by(&mut inputs, |input| input.core);
    inputs
}

/// Invalidate idle marks when configured membership, connection eligibility, or ready wallet
/// inputs change. An absent session can still withhold a mark until its core leaves the config.
fn idle_sig(b: &Backend) -> u64 {
    use std::hash::{Hash, Hasher};
    let store = b.session.store();
    let venues = b.session.core_venues();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for server in &b.config.servers {
        let id = server.id;
        id.hash(&mut h);
        let enabled = idle_connection_enabled(&b.config, server);
        enabled.hash(&mut h);
        let core = store.core(id).filter(|core| enabled && core_ready(core));
        core.is_some().hash(&mut h);
        if let Some(core) = core {
            let reported_venue = venues.get(&id);
            let venue = reported_venue.and_then(CoreVenue::resolved);
            reported_venue.is_some().hash(&mut h);
            venue.hash(&mut h);
            moon_core::venue::wallets_key(venue, b.session.account_identity(id)).hash(&mut h);
            core.transfer_rev.hash(&mut h);
        }
    }
    h.finish()
}
