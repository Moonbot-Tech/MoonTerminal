//! Coverage-keyed store of fetched trade prints, so a window is answered from what an earlier
//! window already paid for and only the uncovered remainder goes to the venue.
//!
//! # Why this exists beside the outcome ring
//!
//! The ring in the replay worker is keyed by the EXACT window a trade asked for, and every trade
//! gets its own window, so two trades on one market never share an entry even when the first
//! window's tick span holds the second whole — the second window pages the same prints from the
//! venue again while the first sits beside it already showing them (#632). Bars never had this
//! problem: they are served from the shared kline cache by COVERAGE. This store gives the ticks
//! the same shape — tiles of `(from_ms, to_ms)` per `(exchange, market)` — and a window is answered
//! from the tiles it already holds, fetching only the gaps.
//!
//! # Invariants
//!
//! - Tiles of one key never overlap. [`Tick`] carries no exchange trade id,
//!   so an overlap would be a double count nothing downstream can detect; [`TickTileStore::insert`]
//!   clips a new span to the gaps it actually fills.
//! - A tile's ticks are RAW — the prints as the source answered them, before `fit_ticks` thins
//!   them — because the volume band is summed from every print, and the thinning is a
//!   per-window decision (`fetch::paging::TICK_BUDGET` against the union served), not a property of
//!   the data.
//! - An EMPTY tile is a real answer: the source was asked and held no print there. It costs no
//!   ticks, and it is what turns "no trades" into an answer a later window inherits.
//! - Memory is bounded by ticks held ([`TILE_STORE_MAX_TICKS`]) and by tile count
//!   ([`TILE_STORE_MAX_TILES`]); eviction is oldest-inserted first and never touches the tiles of
//!   the insert in progress, so one wide harvest is held rather than discarded on arrival. The
//!   private copy one query answers from is outside both: it holds the tiles and stored rows that
//!   touch what was asked, and lives for the answer ([`TickTileStore::insert_uncapped`]).
//! - Keyed by exchange and market, never by core: the prints are public, and a trade on another
//!   core over the same market is served from the same tiles.
//! - Every tile names its SOURCE, and the source says what its quantities count: a core sends
//!   coins, a venue's route may send contracts. The tile keeps them as answered; a reader turns
//!   them into coins with [`crate::units::to_coins`].

use std::collections::HashMap;

use moon_tape_model::coverage::Coverage;

use crate::fetch::paging::TickPlan;
use crate::fetch::venue_caps::TickValue;
use crate::units;
use moon_tape_model::tape::{Tick, ticks_inside};

/// Ceiling on raw ticks held across every tile.
///
/// A `Tick` is 24 bytes, so this is about 8 MB: a busy perpetual prints 50–100 a second, a thin
/// alt a handful, so this holds a few hours of the former or a day of the latter. It was eight
/// tick budgets while the budget was 40 000, and kept that absolute size when the serve budget
/// grew (#938): the budget bounds what one window draws, not what the tiles hold, so the two
/// need not move together. A run past this is not lost — eviction drops the oldest tiles, and
/// `trades.sqlite` still holds them for the next hydrate.
#[doc(hidden)]
pub const TILE_STORE_MAX_TICKS: usize = 320_000;

/// Ceiling on tile count, so a long run of EMPTY tiles — which cost no ticks — still cannot grow
/// the store without bound.
#[doc(hidden)]
pub const TILE_STORE_MAX_TILES: usize = 256;

/// What one key of the store identifies: the exchange key the kline cache files under
/// (`ReplayAddress::exchange_key`, the platform code plus the DEX discriminator — spot and
/// linear of one brand are DIFFERENT platforms, their markets frequently named identically, and
/// two HIP-3 DEXes under one platform differ only in the discriminator) and the exchange-native
/// market name. The same string keys the persisted store, so the disk and the memory can never
/// file one market under two names.
#[doc(hidden)]
pub type TileKey = (String, String);

/// Where a tile's prints came from, which is also what their quantities count: a core sends coins,
/// the venue's route may send contracts ([`crate::units`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileSource {
    /// The venue's public trade route.
    Venue,
    /// A core's retained trade archive, copied when the trade closed.
    Core,
    /// A station that did not say which of its own sources answered (STATION.md §4.9).
    Station,
    /// A file somebody gave the user ([`crate::share`]); its quantities are coins
    /// everywhere, as a core's are.
    File,
    /// A code this build does not know — a newer build's source. Kept as its code, so a row this
    /// build moves or rewrites keeps the provenance it was filed with.
    Unknown(i64),
}

impl TileSource {
    /// The stable code the persisted store files this source under.
    pub const fn code(self) -> i64 {
        match self {
            Self::Venue => 0,
            Self::Core => 1,
            Self::Station => 2,
            Self::File => 3,
            Self::Unknown(code) => code,
        }
    }

    /// Inverse of [`Self::code`].
    pub const fn from_code(code: i64) -> Self {
        match code {
            0 => Self::Venue,
            1 => Self::Core,
            2 => Self::Station,
            3 => Self::File,
            code => Self::Unknown(code),
        }
    }
}

/// One contiguous span a source was asked for, with every print it answered.
#[derive(Clone, Debug)]
#[doc(hidden)]
pub struct TickTile {
    /// First millisecond covered, inclusive.
    pub from_ms: i64,
    /// Last millisecond covered, inclusive.
    pub to_ms: i64,
    /// Ascending by time, every one inside `[from_ms, to_ms]`. Empty is an answer.
    pub ticks: Vec<Tick>,
    /// Who answered.
    pub source: TileSource,
    /// Insertion order across every key; eviction removes the smallest.
    seq: u64,
}

/// The tiles of every key, each key's tiles sorted by `from_ms` and pairwise disjoint.
#[derive(Debug, Default)]
#[doc(hidden)]
pub struct TickTileStore {
    tiles: HashMap<TileKey, Vec<TickTile>>,
    next_seq: u64,
    held_ticks: usize,
    tile_count: usize,
    /// Last observed filing and tiles still needing inspection at that revision.
    hydrated: HashMap<TileKey, (u64, Coverage)>,
    /// Reject disk reads that started before a Storage trim discarded the tiles.
    generation: u64,
}

impl TickTileStore {
    /// Clear tiles and freshness together, invalidating disk reads already in flight.
    pub fn forget(&mut self) {
        let generation = self.generation.wrapping_add(1);
        *self = Self::default();
        self.generation = generation;
    }

    /// Gaps need disk data; held tiles need another inspection only after a market filing.
    pub fn hydration_plan(
        &mut self,
        key: &TileKey,
        focus: &Coverage,
        revision: u64,
    ) -> (u64, Coverage) {
        let held = Coverage::from_spans(
            self.tiles
                .get(key)
                .into_iter()
                .flatten()
                .map(|tile| (tile.from_ms, tile.to_ms)),
        );
        let mut needed = focus.minus(&held);
        if !held.is_empty() {
            let entry = self.hydrated.entry(key.clone()).or_insert_with(|| {
                (
                    revision,
                    if revision == 0 {
                        Coverage::none()
                    } else {
                        held.clone()
                    },
                )
            });
            if entry.0 != revision {
                *entry = (revision, held.clone());
            }
            entry.1 = entry.1.clip(&held);
            for &span in entry.1.clip(focus).spans() {
                needed.add(span);
            }
        }
        (self.generation, needed)
    }

    /// A store holding copies of `key`'s tiles that intersect `focus`, and nothing else.
    pub fn snapshot(&self, key: &TileKey, focus: &Coverage) -> Self {
        let mut copy = Self::default();
        let tiles: Vec<TickTile> = self
            .tiles
            .get(key)
            .into_iter()
            .flatten()
            .filter(|tile| {
                focus
                    .spans()
                    .iter()
                    .any(|&(from, to)| tile.to_ms >= from && tile.from_ms <= to)
            })
            .cloned()
            .collect();
        if !tiles.is_empty() {
            copy.held_ticks = tiles.iter().map(|tile| tile.ticks.len()).sum();
            copy.tile_count = tiles.len();
            copy.next_seq = self.next_seq;
            copy.tiles.insert(key.clone(), tiles);
        }
        copy
    }

    /// File a successful disk read only if no trim replaced the store while it was waiting.
    pub fn hydrate_from(
        &mut self,
        key: &TileKey,
        generation: u64,
        revision: u64,
        asked: (i64, i64),
        spans: Vec<super::trade::StoredSpan>,
    ) {
        if self.generation != generation {
            return;
        }
        let mut checked = Coverage::one(asked);
        for span in spans {
            checked.add((span.from_ms, span.to_ms));
            self.insert(
                key.clone(),
                span.from_ms,
                span.to_ms,
                span.ticks,
                span.source,
            );
        }
        let held = Coverage::from_spans(
            self.tiles
                .get(key)
                .into_iter()
                .flatten()
                .map(|tile| (tile.from_ms, tile.to_ms)),
        );
        // Do not retain metadata for evicted tiles or misses: its size follows the tile limit.
        if held.is_empty() {
            return;
        }
        let entry = self.hydrated.entry(key.clone()).or_default();
        // An older concurrent read must not acknowledge a newer filing's inspection.
        if entry.0 > revision {
            return;
        }
        if entry.0 != revision {
            *entry = (revision, held.clone());
        }
        entry.1 = entry.1.minus(&checked).clip(&held);
    }

    /// Sub-spans of `[from_ms, to_ms]` no tile of `key` covers, ascending and disjoint.
    ///
    /// Args:
    ///     key: Exchange key and market.
    ///     from_ms: Left edge, inclusive.
    ///     to_ms: Right edge, inclusive.
    ///
    /// Returns:
    ///     Empty when the span is covered whole; the whole span when nothing covers any of it;
    ///     nothing at all for an inverted span.
    pub fn gaps(&self, key: &TileKey, from_ms: i64, to_ms: i64) -> Vec<(i64, i64)> {
        let held: Vec<(i64, i64)> = self
            .overlapping(key, from_ms, to_ms)
            .map(|t| (t.from_ms, t.to_ms))
            .collect();
        gaps_between(&held, from_ms, to_ms)
    }

    /// Whether `[from_ms, to_ms]` is covered whole, with no gap of any width.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn covers(&self, key: &TileKey, from_ms: i64, to_ms: i64) -> bool {
        from_ms <= to_ms && self.gaps(key, from_ms, to_ms).is_empty()
    }

    /// Every print held inside `[from_ms, to_ms]`, ascending by time, source dropped.
    ///
    /// Answers whatever is held, covered or not: the caller decides coverage through
    /// [`Self::coverage_runs`] or [`Self::covers`] first, and this only collects.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn read(&self, key: &TileKey, from_ms: i64, to_ms: i64) -> Vec<Tick> {
        self.read_in_coins(key, (from_ms, to_ms), TickValue::Base)
            .into_iter()
            .flat_map(|(ticks, _)| ticks)
            .collect()
    }

    /// Whether every contributing print is native, including newly captured tail tiles.
    /// Empty venue answers do not change the source of the visible prints.
    pub fn only_core_prints(&self, key: &TileKey, spans: &Coverage) -> bool {
        let mut found = false;
        for &(from, to) in spans.spans() {
            for tile in self.overlapping(key, from, to) {
                if tile
                    .ticks
                    .iter()
                    .any(|tick| (from..=to).contains(&(tick.time_ms as i64)))
                {
                    if tile.source != TileSource::Core {
                        return false;
                    }
                    found = true;
                }
            }
        }
        found
    }

    /// Every print held inside `[from_ms, to_ms]` in coins, one run per tile in ascending tile order,
    /// each with whether its quantities could be read as coins ([`units::part_in_coins`]). A run per
    /// tile so the band's slots are summed whole per tile.
    pub fn read_in_coins(
        &self,
        key: &TileKey,
        (from_ms, to_ms): (i64, i64),
        value: TickValue,
    ) -> Vec<(Vec<Tick>, bool)> {
        self.overlapping(key, from_ms, to_ms)
            .map(|tile| units::part_in_coins(&tile.ticks, tile.source, value, (from_ms, to_ms)))
            .collect()
    }

    /// Widen `span` over every tile that overlaps or abuts it, repeatedly, until no tile touches
    /// the result — the contiguous run `span` would belong to if it were a tile itself.
    ///
    /// `span` need not be covered: a walk's own just-fetched coverage, not yet inserted, is the
    /// caller's usual seed. The result always contains `span`.
    pub fn extend_over(&self, key: &TileKey, span: (i64, i64)) -> (i64, i64) {
        let Some(tiles) = self.tiles.get(key) else {
            return span;
        };
        let mut run = span;
        let mut grew = true;
        while grew {
            grew = false;
            for tile in tiles {
                let touches = tile.from_ms <= run.1.saturating_add(1)
                    && tile.to_ms >= run.0.saturating_sub(1);
                if touches && (tile.from_ms < run.0 || tile.to_ms > run.1) {
                    run = (run.0.min(tile.from_ms), run.1.max(tile.to_ms));
                    grew = true;
                }
            }
        }
        run
    }

    /// Every contiguous covered run that overlaps `seed`, ascending; empty when no tile does.
    ///
    /// Each run is the full stretch its tiles form (see [`Self::extend_over`]), so a run may
    /// reach past the seed on either side; the caller clips. Two runs with a hole between them
    /// come back as two — a series carries them as two, and withholds bars inside each.
    pub fn coverage_runs(&self, key: &TileKey, seed: (i64, i64)) -> Vec<(i64, i64)> {
        let mut runs: Vec<(i64, i64)> = Vec::new();
        for tile in self.overlapping(key, seed.0, seed.1) {
            // A run is everything its tiles touch, so a tile that starts inside one is part of it.
            if runs.last().is_none_or(|run| tile.from_ms > run.1) {
                runs.push(self.extend_over(key, (tile.from_ms, tile.to_ms)));
            }
        }
        runs
    }

    /// Record one answered span: whatever of `[from_ms, to_ms]` is not yet covered becomes a
    /// tile holding the prints of `ticks` that fall inside it.
    ///
    /// The caller must have fetched the WHOLE span — every print inside it — or the clip below
    /// turns an unfetched stretch into a false "the market was quiet here". Ticks outside the span
    /// and non-finite stamps are dropped; the rest are sorted once here so every later read is
    /// already ascending.
    ///
    /// Args:
    ///     key: Exchange key and market.
    ///     from_ms: Left edge, inclusive.
    ///     to_ms: Right edge, inclusive.
    ///     ticks: Every print the source answered for the span, any order.
    ///     source: Who answered.
    pub fn insert(
        &mut self,
        key: TileKey,
        from_ms: i64,
        to_ms: i64,
        ticks: Vec<Tick>,
        source: TileSource,
    ) {
        self.insert_uncapped(key, from_ms, to_ms, ticks, source);
        self.evict();
    }

    /// [`Self::insert`] that lets nothing go: for the private copy of one query, whose earlier part
    /// would fall out of the very answer it is for. Never for a store that outlives a query.
    pub fn insert_uncapped(
        &mut self,
        key: TileKey,
        from_ms: i64,
        to_ms: i64,
        mut ticks: Vec<Tick>,
        source: TileSource,
    ) {
        let gaps = self.gaps(&key, from_ms, to_ms);
        if gaps.is_empty() {
            return;
        }
        ticks.retain(|t| t.time_ms.is_finite());
        ticks.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
        let seq = self.next_seq;
        self.next_seq += 1;
        let tiles = self.tiles.entry(key).or_default();
        for (gap_from, gap_to) in gaps {
            let inside = ticks_inside(&ticks, (gap_from, gap_to)).to_vec();
            self.held_ticks += inside.len();
            self.tile_count += 1;
            tiles.push(TickTile {
                from_ms: gap_from,
                to_ms: gap_to,
                ticks: inside,
                source,
                seq,
            });
        }
        tiles.sort_by_key(|t| t.from_ms);
    }

    /// Raw ticks held across every tile.
    #[cfg(test)]
    pub fn held_ticks(&self) -> usize {
        self.held_ticks
    }

    /// Tiles of `key` that intersect `[from_ms, to_ms]`, in ascending order.
    fn overlapping(
        &self,
        key: &TileKey,
        from_ms: i64,
        to_ms: i64,
    ) -> impl Iterator<Item = &TickTile> {
        self.tiles
            .get(key)
            .into_iter()
            .flatten()
            .filter(move |t| t.to_ms >= from_ms && t.from_ms <= to_ms)
    }

    /// Drop oldest-inserted tiles until both ceilings hold, never one of the latest insert.
    fn evict(&mut self) {
        while self.held_ticks > TILE_STORE_MAX_TICKS || self.tile_count > TILE_STORE_MAX_TILES {
            let oldest = self
                .tiles
                .iter()
                .flat_map(|(key, tiles)| tiles.iter().map(move |t| (t.seq, key.clone())))
                .filter(|(seq, _)| seq + 1 != self.next_seq)
                .min_by_key(|(seq, _)| *seq);
            let Some((seq, key)) = oldest else {
                return;
            };
            let Some(tiles) = self.tiles.get_mut(&key) else {
                return;
            };
            let Some(index) = tiles.iter().position(|t| t.seq == seq) else {
                return;
            };
            let removed = tiles.remove(index);
            self.held_ticks -= removed.ticks.len();
            self.tile_count -= 1;
            if tiles.is_empty() {
                self.tiles.remove(&key);
                self.hydrated.remove(&key);
            }
        }
    }
}

/// Sub-spans of `[from_ms, to_ms]` that `held` leaves uncovered, ascending and disjoint.
///
/// The one coverage rule of this module, shared with the persisted store so the disk and the
/// memory can never disagree about what a span still owes. `held` is ascending and pairwise
/// disjoint; spans in it outside the range are skipped.
///
/// Args:
///     held: Covered spans, ascending, disjoint.
///     from_ms: Left edge, inclusive.
///     to_ms: Right edge, inclusive.
///
/// Returns:
///     Empty when the range is covered whole or inverted; the whole range when nothing covers
///     any of it.
#[doc(hidden)]
pub fn gaps_between(held: &[(i64, i64)], from_ms: i64, to_ms: i64) -> Vec<(i64, i64)> {
    if from_ms > to_ms {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut cursor = from_ms;
    for &(held_from, held_to) in held {
        if held_to < cursor || held_from > to_ms {
            continue;
        }
        if held_from > cursor {
            out.push((cursor, held_from - 1));
        }
        cursor = cursor.max(held_to.saturating_add(1));
        if cursor > to_ms {
            break;
        }
    }
    if cursor <= to_ms {
        out.push((cursor, to_ms));
    }
    out
}

/// The part of `plan` the store does not already answer: every slice minus the tiles covering
/// it, split into its uncovered sub-spans, in an order that keeps the walk's completed prefix
/// contiguous with what the store holds.
///
/// That order is what keeps a streamed snapshot growing from one edge. `paginate_ticks` reports
/// its coverage as the completed slices coalesced where they abut, and `serve_ticks` widens each
/// stretch over the tiles the store holds beside it — so a residual sub-span walked from the edge
/// that touches what came before it (the `from` edge when those reach `from - 1`, the `to` edge
/// when they reach `to + 1`) joins the published stretch at once, while the other order publishes
/// an island first and joins it only when the sub-span completes. Correctness does not depend on
/// it: a stretch never claims ground between two completed slices that neither the walk nor the
/// store covers. The first slice of a plan touches nothing, and either order is the same for it.
///
/// Args:
///     plan: The window's own tiles, in fetch order.
///     store: What is already held.
///     key: Exchange key and market.
///
/// Returns:
///     The residual plan; empty `slices` means nothing needs fetching. `trade_len` and
///     `focus_len` count the residual sub-spans that came from the trade and focus prefixes.
#[doc(hidden)]
pub fn residual_plan(plan: &TickPlan, store: &TickTileStore, key: &TileKey) -> TickPlan {
    let mut slices = Vec::new();
    let mut trade_len = 0;
    let mut focus_len = 0;
    for (index, &(from_ms, to_ms)) in plan.slices.iter().enumerate() {
        let mut gaps = store.gaps(key, from_ms, to_ms);
        let before = &plan.slices[..index];
        // A predecessor reaching `to_ms + 1` starts no later than it and ends past `to_ms`;
        // written without the bare `+ 1` so a stamp at the type's edge cannot wrap.
        let touches_right = before
            .iter()
            .any(|s| s.0 <= to_ms.saturating_add(1) && s.1 > to_ms);
        let touches_left = before
            .iter()
            .any(|s| s.0 < from_ms && s.1 >= from_ms.saturating_sub(1));
        if touches_right && !touches_left {
            gaps.reverse();
        }
        slices.extend(gaps);
        if index + 1 == plan.trade_len {
            trade_len = slices.len();
        }
        if index + 1 == plan.focus_len {
            focus_len = slices.len();
        }
    }
    TickPlan {
        slices,
        trade_len,
        focus_len,
    }
}

#[cfg(test)]
mod tests;
