//! Held tick coverage, hydration and answers.

use super::trade_cache::TradeCache;
use super::*;
use moon_market_record::units;

/// What the store proves exhaustive inside `focus`, seeded by a walk's own `harvest`: every
/// harvest stretch widened over the tiles abutting it, plus every run of tiles the store holds
/// inside the focus, all clipped to the focus.
///
/// The walk's stretches are not in the store yet — the answer is composed before they are
/// filed — so they seed the extension rather than being found by it. Two stretches a held tile
/// sits between coalesce through that tile; two with unwalked ground between them stay two.
///
/// Args:
///     store: The worker's tiles.
///     key: Exchange key and market.
///     focus: The window's own focus spans, the outer bound of what is served.
///     harvest: The walk's stretches, or none when nothing was walked.
///
/// Returns:
///     The served coverage; empty when neither the store nor the walk holds any of the focus.
pub(super) fn held_coverage(
    store: &TickTileStore,
    key: &TileKey,
    focus: &Coverage,
    harvest: Coverage,
) -> Coverage {
    let mut runs = Coverage::none();
    for &span in harvest.spans() {
        runs.add(store.extend_over(key, span));
    }
    for &span in focus.spans() {
        for run in store.coverage_runs(key, span) {
            runs.add(run);
        }
    }
    runs.clip(focus)
}

/// A run of prints in coins, and whether its quantities could be read as such.
pub(super) type Run = (Vec<Tick>, bool);

/// Every held run of prints inside `covered`, one per tile, in ascending order across the stretches.
///
/// Args:
///     value: What a contract of the market's public route is worth.
pub(super) fn read_coverage(
    store: &TickTileStore,
    key: &TileKey,
    covered: &Coverage,
    value: super::venue_caps::TickValue,
) -> Vec<Run> {
    let value = units::worth_on(&key.0, value);
    let spans = covered.spans().iter();
    spans
        .flat_map(|&span| store.read_in_coins(key, span, value))
        .collect()
}

/// Prints a walk just fetched from the venue, as a run beside the held ones.
pub(super) fn fetched_run(mut ticks: Vec<Tick>, value: super::venue_caps::TickValue) -> Run {
    let sized = units::to_coins(&mut ticks, TileSource::Venue, value);
    (ticks, sized)
}

/// One ascending run of prints in coins for the chart, and the band's per-second slots summed over
/// every tile. Summing per tile and merging keeps a tile's slots whole when the run is later
/// thinned for drawing.
///
/// When some tile's quantities could not be read as coins ([`units::to_coins`]) there are no slots
/// at all: the band and the ruler take a covered second without a slot for one that traded nothing,
/// and hand over to the bars only when no slot exists. Its prints are still drawn.
///
/// Args:
///     runs: The runs in any order.
///
/// Returns:
///     Every print ascending by time, and the merged slots.
pub(super) fn flatten_runs(runs: Vec<Run>) -> (Vec<Tick>, Vec<crate::market::source::SideSlot>) {
    let mut ticks = Vec::new();
    let mut slots = Vec::new();
    let mut sized = true;
    for (run, coins) in runs {
        sized &= coins;
        slots.extend(crate::market::source::side_slots_of_ticks(&run));
        ticks.extend(run);
    }
    if !sized {
        slots.clear();
    }
    ticks.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
    (ticks, crate::market::source::merge_side_slots(slots))
}

/// Hydrate the tile store from the disk around one focus.
///
/// The disk is the tile store's memory across a restart: whatever it holds around the focus is
/// inserted FIRST, so what the stage decides is decided against everything ever fetched or
/// captured for this market, not only what this session saw. A read that times out hydrates
/// nothing and costs at worst a fetch the disk could have spared.
///
/// Brief locks plan the gaps and insert the result; disk I/O runs with no tile lock held.
/// A read waits on the cache thread for up to its timeout, and a progress publisher or another
/// held-data query must not pay for a disk it never asked about. A filing invalidates only its
/// market's inspected tiles; failed reads leave those tiles retryable.
///
/// Returns whether every read it needed succeeded; without a disk there is nothing to read.
pub(super) fn hydrate(
    tiles: &Mutex<TickTileStore>,
    persisted: Option<&super::trade_cache::TradeCache>,
    key: &TileKey,
    focus: &Coverage,
) -> bool {
    let Some(cache) = persisted else {
        return true;
    };
    hydrate_with(
        tiles,
        key,
        focus,
        || trade_cache::market_revision(key),
        |from, to| cache.read(&key.0, &key.1, from, to),
    )
}

/// Revision and read seams keep repeat, failure and concurrent-filing tests deterministic.
fn hydrate_with(
    tiles: &Mutex<TickTileStore>,
    key: &TileKey,
    focus: &Coverage,
    revision: impl Fn() -> u64,
    read: impl FnMut(i64, i64) -> Option<Vec<trade_cache::StoredSpan>>,
) -> bool {
    hydrate_into(tiles, key, focus, revision, read, None)
}

/// [`hydrate_with`], optionally mirroring the focus into `answer`: the tiles held when the plan
/// was taken plus every disk read, so another reader evicting shared tiles between the plan and
/// the answer cannot shrink what this query proves held.
fn hydrate_into(
    tiles: &Mutex<TickTileStore>,
    key: &TileKey,
    focus: &Coverage,
    revision: impl Fn() -> u64,
    mut read: impl FnMut(i64, i64) -> Option<Vec<trade_cache::StoredSpan>>,
    mut answer: Option<&mut TickTileStore>,
) -> bool {
    // Sample before reading: a filing during I/O must invalidate the next query too.
    let revision = revision();
    let (generation, needed) = {
        let mut store = lock_tiles(tiles);
        if let Some(answer) = answer.as_deref_mut() {
            *answer = store.snapshot(key, focus);
        }
        store.hydration_plan(key, focus, revision)
    };
    let mut settled = true;
    for &(from, to) in needed.spans() {
        match read(from, to) {
            Some(spans) => {
                if let Some(answer) = answer.as_deref_mut() {
                    for span in &spans {
                        answer.insert_uncapped(
                            key.clone(),
                            span.from_ms,
                            span.to_ms,
                            span.ticks.clone(),
                            span.source,
                        );
                    }
                }
                lock_tiles(tiles).hydrate_from(key, generation, revision, (from, to), spans);
            }
            None => settled = false,
        }
    }
    settled
}

/// Answer a [`TickQuery`]: hydrate the tiles from the disk around the asked stretches, then
/// read what they hold inside them. The same two steps the tick stage runs before deciding
/// what to fetch, with the fetch left out.
///
/// Args:
///     tiles: The worker's tile store.
///     query: The stretches asked for.
pub(super) fn held_answer(tiles: &Mutex<TickTileStore>, query: &TickQuery) -> TickAnswer {
    let key: TileKey = (query.exchange_key.clone(), query.market.clone());
    held_by(
        tiles,
        &key,
        &query.spans,
        query.tick_value,
        TradeCache::read,
    )
}

/// [`held_answer`] for a caller that waits for the file however long it is busy.
pub(super) fn held_answer_waiting(
    tiles: &Mutex<TickTileStore>,
    key: &TileKey,
    spans: &Coverage,
    value: venue_caps::TickValue,
) -> TickAnswer {
    held_by(tiles, key, spans, value, TradeCache::read_waiting)
}

/// What a tape file of a process that does not own it holds of some stretches of a market: the
/// answer [`super::held_waiting`] gives of this process's own store, put together by the same rules.
/// The station's recorder has its file open and no store of the terminal's kind. Blocks.
///
/// Args:
///     file: The file.
///     key: Exchange key and market, as the file spells them.
///     spans: The stretches asked for.
///     value: What a contract of the market's public route is worth.
pub fn held_in_file(
    file: &trade_cache::TapeFile,
    key: &TileKey,
    spans: &Coverage,
    value: venue_caps::TickValue,
) -> rusqlite::Result<TickAnswer> {
    let mut held = TickTileStore::default();
    for &(from, to) in spans.spans() {
        for span in file.spans(&key.0, &key.1, from, to)? {
            let span = span?;
            held.insert_uncapped(
                key.clone(),
                span.from_ms,
                span.to_ms,
                span.ticks,
                span.source,
            );
        }
    }
    Ok(compose_answer(&held, key, spans, value, true))
}

/// The answer over the stretches, the file asked by `read`.
fn held_by(
    tiles: &Mutex<TickTileStore>,
    key: &TileKey,
    spans: &Coverage,
    value: venue_caps::TickValue,
    read: impl Fn(&TradeCache, &str, &str, i64, i64) -> Option<Vec<trade_cache::StoredSpan>>,
) -> TickAnswer {
    match trade_cache::handle() {
        Some(cache) => answer_with(
            tiles,
            key,
            spans,
            value,
            || trade_cache::market_revision(key),
            |from, to| read(&cache, &key.0, &key.1, from, to),
        ),
        None => {
            let mirror = lock_tiles(tiles).snapshot(key, spans);
            compose_answer(&mirror, key, spans, value, true)
        }
    }
}

/// Seams of [`held_answer`]. The answer is composed from this query's own mirror of the store,
/// never re-read from the shared one: parallel held readers insert and evict between the plan
/// and the answer, and the answer must equal what a serial read of the same tiles and disk gives.
fn answer_with(
    tiles: &Mutex<TickTileStore>,
    key: &TileKey,
    focus: &Coverage,
    value: super::venue_caps::TickValue,
    revision: impl Fn() -> u64,
    read: impl FnMut(i64, i64) -> Option<Vec<trade_cache::StoredSpan>>,
) -> TickAnswer {
    let mut mirror = TickTileStore::default();
    let settled = hydrate_into(tiles, key, focus, revision, read, Some(&mut mirror));
    compose_answer(&mirror, key, focus, value, settled)
}

/// The held coverage of `focus` and every print inside it, ascending, in coins.
fn compose_answer(
    mirror: &TickTileStore,
    key: &TileKey,
    focus: &Coverage,
    value: super::venue_caps::TickValue,
    settled: bool,
) -> TickAnswer {
    let covered = held_coverage(mirror, key, focus, Coverage::none());
    let runs = read_coverage(mirror, key, &covered, value);
    let sized = runs.iter().all(|(_, coins)| *coins);
    let mut ticks: Vec<Tick> = runs.into_iter().flat_map(|(run, _)| run).collect();
    ticks.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
    TickAnswer {
        ticks,
        covered,
        settled,
        sized,
    }
}

#[cfg(test)]
mod tests;
