//! The terminal's pull from its station (STATION.md §4.9): the tape around closed trades, their
//! order traces and the market-list prices around them, what the station holds of what the
//! terminal lacks. Each request is one `ctl`
//! on the shared administrator session; an idle pull does not keep its login open.

use moon_core::feed::types::Tick;
use moon_core::market::trade_replay::TileSource;
use moon_core::market::trade_replay::trade_cache::decode_prints;
use moon_core::station_api::{
    Answer, MAX_TAPE_ITEMS, MAX_TAPE_SPANS, MAX_TRACE_UIDS, PriceHeld, PriceKey, PricePiece,
    Request, Status, StrategyChainPage, StrategyHead, StrategySummary, StrategyVersion, TapeResume,
    TapeWant, TradeTraces,
};

use super::api::call;
use super::{AdminConn, admin_conn, current_helper_status};
use crate::ssh::Target;

/// A pull's administrator identity and its initially checked helper.
pub struct Pull {
    conn: AdminConn,
}

/// What a tape pull brought.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TapeCount {
    /// Covered stretches filed.
    pub pieces: usize,
    /// Prints in them.
    pub prints: usize,
    /// Requests it took.
    pub requests: usize,
    /// Ended by its `stop` before everything was asked.
    pub stopped: bool,
}

impl Pull {
    /// Connect as the administrator and bring the helper up to date.
    pub fn open(target: &Target) -> anyhow::Result<Self> {
        let conn = admin_conn(target)?;
        current_helper_status(&conn)?;
        Ok(Self { conn })
    }

    /// Ask the station for `wants` and hand every covered stretch it holds to `file`:
    /// `(want, from_ms, to_ms, prints, source)` — the stretch is covered, the prints are all of
    /// it, and the source is the one the station filed them under, `None` when it does not say.
    ///
    /// Args:
    ///     wants: Stretches of markets the terminal lacks; split here to the API's bounds.
    ///     stop: Asked before every request; `true` ends the pull there, with what came so far.
    ///     file: Where each answered stretch goes.
    pub fn tape(
        &self,
        wants: Vec<TapeWant>,
        stop: impl Fn() -> bool,
        mut file: impl FnMut(&TapeWant, i64, i64, Vec<Tick>, Option<TileSource>),
    ) -> anyhow::Result<TapeCount> {
        let mut count = TapeCount::default();
        for chunk in bounded(wants).chunks(MAX_TAPE_ITEMS) {
            let mut items = chunk.to_vec();
            loop {
                if stop() {
                    count.stopped = true;
                    return Ok(count);
                }
                count.requests += 1;
                let tape = match call(
                    &self.conn,
                    &Request::TapeFetch {
                        items: items.clone(),
                    },
                )? {
                    Answer::Tape(tape) => tape,
                    other => anyhow::bail!("the station answered {other:?} to a tape request"),
                };
                for piece in &tape.pieces {
                    let want = items
                        .get(piece.item as usize)
                        .ok_or_else(|| anyhow::anyhow!("a piece for item {}", piece.item))?;
                    let prints = decode_prints(&piece.prints)
                        .ok_or_else(|| anyhow::anyhow!("undecodable prints of {}", want.market))?;
                    count.pieces += 1;
                    count.prints += prints.len();
                    let source = piece.source.map(TileSource::from_code);
                    file(want, piece.from_ms, piece.to_ms, prints, source);
                }
                let Some(resume) = tape.resume else {
                    break;
                };
                let next = resume_from(&items, &resume);
                // A station that stops without getting further would loop this forever.
                anyhow::ensure!(
                    next != items && !next.is_empty(),
                    "the station's tape answer did not get further ({resume:?})"
                );
                items = next;
            }
        }
        Ok(count)
    }

    /// The archived traces of these trades of one core, each handed to `each` as it arrives — a
    /// later request failing keeps what came before; a trade the station holds none for is never
    /// handed.
    pub fn traces(
        &self,
        core_uid: u64,
        report_uids: &[i64],
        mut each: impl FnMut(TradeTraces),
    ) -> anyhow::Result<()> {
        let mut left = report_uids;
        while !left.is_empty() {
            let chunk = &left[..left.len().min(MAX_TRACE_UIDS)];
            let request = Request::TracesFetch {
                core_uid,
                report_uids: chunk.to_vec(),
            };
            let traces = match call(&self.conn, &request)? {
                Answer::Traces(traces) => traces,
                other => anyhow::bail!("the station answered {other:?} to a traces request"),
            };
            // An answer over its budget covers fewer than were asked; one covering none would
            // loop here forever.
            let answered = (traces.answered as usize).min(chunk.len());
            anyhow::ensure!(answered > 0, "the station's traces answer covered no trade");
            traces.trades.into_iter().for_each(&mut each);
            left = &left[answered..];
        }
        Ok(())
    }
}

impl Pull {
    /// The station's status, for what it can do and the cores it has.
    pub fn status(&self) -> anyhow::Result<Status> {
        match call(&self.conn, &Request::Status)? {
            Answer::Status(status) => Ok(*status),
            other => anyhow::bail!("the station answered {other:?} to a status request"),
        }
    }

    /// The summary of every strategy the station's archive holds, all pages.
    pub fn strategy_index(&self) -> anyhow::Result<Vec<StrategySummary>> {
        let mut held = Vec::new();
        let mut after = None;
        loop {
            let index = match call(
                &self.conn,
                &Request::StrategiesIndex {
                    after: after.clone(),
                },
            )? {
                Answer::StrategyIndex(index) => index,
                other => anyhow::bail!("the station answered {other:?} to a strategy listing"),
            };
            held.extend(index.strategies);
            let Some(resume) = index.resume else {
                return Ok(held);
            };
            // A station that stops without getting further would loop this forever.
            anyhow::ensure!(
                after.as_ref().is_none_or(|was| resume > *was),
                "the station's strategy listing did not get further ({resume:?})"
            );
            after = Some(resume);
        }
    }

    /// One strategy's whole chain on the station, all pages.
    pub fn strategy_chain(
        &self,
        core_uid: u64,
        strategy_id: i64,
    ) -> anyhow::Result<(Option<StrategyHead>, Vec<StrategyVersion>)> {
        let mut head = None;
        let mut versions = Vec::new();
        let mut after_from = None;
        loop {
            let page = match call(
                &self.conn,
                &Request::StrategiesFetch {
                    core_uid,
                    strategy_id,
                    after_from,
                },
            )? {
                Answer::StrategyChain(page) => page,
                other => anyhow::bail!("the station answered {other:?} to a chain request"),
            };
            head = head.or(page.head);
            versions.extend(moon_core::strat_db::sync::unpack(&page.versions)?);
            let Some(resume) = page.resume else {
                return Ok((head, versions));
            };
            anyhow::ensure!(
                after_from.is_none_or(|was| resume > was),
                "the station's chain did not get further ({resume})"
            );
            after_from = Some(resume);
        }
    }

    /// Hand the station one page of a chain to merge.
    ///
    /// Returns:
    ///     Whether the chain's merge has run: the answer to its last page.
    pub fn strategy_put(
        &self,
        core_uid: u64,
        strategy_id: i64,
        page: StrategyChainPage,
    ) -> anyhow::Result<bool> {
        match call(
            &self.conn,
            &Request::StrategiesPut {
                core_uid,
                strategy_id,
                page,
            },
        )? {
            Answer::StrategyPut { merged } => Ok(merged),
            other => anyhow::bail!("the station answered {other:?} to a chain page"),
        }
    }

    /// Whether the station answers the price requests: its status says so. An older station
    /// would refuse them unparsed, so it is never sent one.
    pub fn prices_supported(&self) -> anyhow::Result<bool> {
        match call(&self.conn, &Request::Status)? {
            Answer::Status(status) => Ok(status.prices_pull),
            other => anyhow::bail!("the station answered {other:?} to a status request"),
        }
    }

    /// Every stretch of prices the station holds that ends at or after `since_ms`, all pages.
    pub fn price_index(
        &self,
        since_ms: i64,
        stop: impl Fn() -> bool,
    ) -> anyhow::Result<Vec<PriceHeld>> {
        let mut held = Vec::new();
        let mut after: Option<PriceKey> = None;
        loop {
            if stop() {
                anyhow::bail!("stopped while listing the station's prices");
            }
            let index = match call(
                &self.conn,
                &Request::PricesIndex {
                    since_ms,
                    after: after.clone(),
                },
            )? {
                Answer::PriceIndex(index) => index,
                other => anyhow::bail!("the station answered {other:?} to a price listing"),
            };
            held.extend(index.markets);
            let Some(resume) = index.resume else {
                return Ok(held);
            };
            // A station that stops without getting further would loop this forever.
            anyhow::ensure!(
                after.as_ref().is_none_or(|was| resume > *was),
                "the station's price listing did not get further ({resume:?})"
            );
            after = Some(resume);
        }
    }

    /// Ask the station for `wants` of its prices and hand every piece to `file`, as
    /// [`Pull::tape`] does for prints.
    pub fn prices(
        &self,
        wants: Vec<TapeWant>,
        stop: impl Fn() -> bool,
        mut file: impl FnMut(&TapeWant, &PricePiece) -> anyhow::Result<()>,
    ) -> anyhow::Result<PriceCount> {
        let mut count = PriceCount::default();
        for chunk in bounded(wants).chunks(MAX_TAPE_ITEMS) {
            let mut items = chunk.to_vec();
            loop {
                if stop() {
                    count.stopped = true;
                    return Ok(count);
                }
                count.requests += 1;
                let prices = match call(
                    &self.conn,
                    &Request::PricesFetch {
                        items: items.clone(),
                    },
                )? {
                    Answer::Prices(prices) => prices,
                    other => anyhow::bail!("the station answered {other:?} to a price request"),
                };
                for piece in &prices.pieces {
                    let want = items
                        .get(piece.item as usize)
                        .ok_or_else(|| anyhow::anyhow!("a piece for item {}", piece.item))?;
                    count.pieces += 1;
                    file(want, piece)?;
                }
                let Some(resume) = prices.resume else {
                    break;
                };
                let next = resume_from(&items, &resume);
                anyhow::ensure!(
                    next != items && !next.is_empty(),
                    "the station's price answer did not get further ({resume:?})"
                );
                items = next;
            }
        }
        Ok(count)
    }
}

/// What a price pull brought.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PriceCount {
    /// Pieces handed on.
    pub pieces: usize,
    /// Requests it took.
    pub requests: usize,
    /// Ended by its `stop` before everything was asked.
    pub stopped: bool,
}

/// Split every want past [`MAX_TAPE_SPANS`] stretches into several of the same market; empty
/// ones are dropped.
fn bounded(wants: Vec<TapeWant>) -> Vec<TapeWant> {
    let mut out = Vec::new();
    for want in wants {
        for spans in want.spans.chunks(MAX_TAPE_SPANS) {
            out.push(TapeWant {
                exchange: want.exchange.clone(),
                market: want.market.clone(),
                spans: spans.to_vec(),
            });
        }
    }
    out
}

/// The request that goes on from where an answer stopped: the items from `resume.item`, the
/// first of them cut to start at `resume.from_ms`.
pub(crate) fn resume_from(items: &[TapeWant], resume: &TapeResume) -> Vec<TapeWant> {
    let mut next: Vec<TapeWant> = items.iter().skip(resume.item as usize).cloned().collect();
    if let Some(first) = next.first_mut() {
        first.spans = first
            .spans
            .iter()
            .filter(|(_, to)| *to >= resume.from_ms)
            .map(|&(from, to)| (from.max(resume.from_ms), to))
            .collect();
        if first.spans.is_empty() {
            next.remove(0);
        }
    }
    next
}

#[cfg(test)]
mod tests;
