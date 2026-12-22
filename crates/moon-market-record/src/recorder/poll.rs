//! Explicit public-data polls using the host's route catalog and request gate.

use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use moon_tape_model::coverage::Coverage;

use super::{
    ChartCandle, PriceSample, Span, Symbol, TradeBatch, TradeRequest, TradeSource, bar_ms,
};
use crate::fetch::kline_walk::{KlineWalk, WalkEnd, walk_klines};
use crate::fetch::{gate, paging, rest, venue_caps};
use crate::tape::catchup::executor::{RestPoll, poll_rest};

/// Poll only the exact stretches the venue's recent-trades paginator can confirm.
pub struct RestTradePoll(ureq::Agent);

impl Default for RestTradePoll {
    /// Build the same HTTPS agent as the replay worker.
    fn default() -> Self {
        Self(rest::agent())
    }
}

impl TradeSource for RestTradePoll {
    /// Keep confirmed coverage from interrupted walks without vouching for unanswered pages.
    fn poll(&self, request: TradeRequest<'_>) -> Result<TradeBatch> {
        Self::poll_with(
            request,
            gate::shared(),
            |route, market, from, to, cursor| {
                rest::fetch_trades(&self.0, route, market, from, to, cursor)
            },
        )
    }
}

impl RestTradePoll {
    /// Preserve the pager's unknown-symbol verdict when no confirmed trade span survived.
    pub(super) fn poll_with(
        request: TradeRequest<'_>,
        gate: &gate::ReplayGate,
        fetch: impl FnMut(
            venue_caps::TradeRoute,
            &str,
            i64,
            i64,
            Option<rest::TradeCursor>,
        ) -> Result<rest::TradePage, rest::FetchError>,
    ) -> Result<TradeBatch> {
        let symbol = request.symbol;
        let route = venue_caps::trade_route(symbol.venue).context("no recent-trade route")?;
        let missing = Coverage::one(request.span);
        let outcome = poll_rest(
            RestPoll {
                market: &symbol.market,
                missing: &missing,
                route,
                now_ms: request.now_ms,
                max_ticks: Some(request.max_ticks),
            },
            gate,
            fetch,
        );
        match outcome.fault {
            Some(fault) if outcome.file.is_empty() => {
                let message = format!("trade poll {:?}: {}", fault.reason, fault.detail);
                if outcome.rest_stop == Some(paging::TickAbandon::UnknownSymbol) {
                    return Err(rest::FetchError::UnknownSymbol).context(message);
                }
                anyhow::bail!(message)
            }
            _ => Ok(TradeBatch {
                covered: outcome.file,
                ticks: outcome.ticks,
            }),
        }
    }
}

/// Poll best bid and ask on the Binance Spot market-data endpoint.
pub struct RestQuotePoll(ureq::Agent);

impl Default for RestQuotePoll {
    /// Build the same HTTPS agent as the replay worker.
    fn default() -> Self {
        Self(rest::agent())
    }
}

impl RestQuotePoll {
    /// Spend the single-symbol weight. A snapshot carries its local receive time.
    pub fn poll(&self, symbol: &Symbol) -> Result<Option<PriceSample>> {
        let gate = gate::shared();
        Self::poll_with(
            symbol,
            gate,
            |host| {
                // A quote is of its moment: later there is nothing to ask for.
                gate.pace_as(
                    gate::Priority::Now,
                    host,
                    gate::MIN_INTERVAL,
                    venue_caps::BINANCE_SPOT_BOOK_TICKER_WEIGHT,
                );
            },
            || {
                let result = rest::fetch_book_ticker(&self.0, &symbol.market);
                (result, rest::exchange_notice())
            },
        )
    }

    /// Recheck admission immediately after pacing and preserve newly reported refusal headers.
    pub(super) fn poll_with(
        symbol: &Symbol,
        gate: &gate::ReplayGate,
        pace: impl FnOnce(&'static str),
        fetch: impl FnOnce() -> (
            Result<Option<PriceSample>, rest::FetchError>,
            rest::ExchangeNotice,
        ),
    ) -> Result<Option<PriceSample>> {
        ensure!(
            venue_caps::kline_route(symbol.venue) == Some(venue_caps::KlineRoute::BinanceSpot),
            "no book-ticker route for this venue"
        );
        ensure!(!symbol.market.is_empty(), "book ticker requires a symbol");

        let host = venue_caps::KlineRoute::BinanceSpot.host();
        gate.claim(host, Instant::now())
            .map_err(|seconds| anyhow::anyhow!("{host} blocked for {seconds}s"))?;
        pace(host);
        let asked_at = Instant::now();
        gate.claim(host, asked_at)
            .map_err(|seconds| anyhow::anyhow!("{host} blocked for {seconds}s"))?;
        let (sample, notice) = fetch();
        if notice.status != 0 {
            gate.clear(host, asked_at);
        }
        let effect = gate::absorb_response_notice(gate, host, &notice);
        if matches!(&sample, Err(rest::FetchError::Transient(_)))
            && effect == gate::NoticeEffect::None
        {
            gate.refuse(host, Instant::now());
        }
        sample.map_err(|error| anyhow::anyhow!("book ticker: {error:?}"))
    }
}

/// Poll historical venue candles through the same page walker as chart replay.
pub struct RestKlinePoll(ureq::Agent);

impl Default for RestKlinePoll {
    /// Build the same HTTPS agent as the replay worker.
    fn default() -> Self {
        Self(rest::agent())
    }
}

impl RestKlinePoll {
    /// Clip to the page budget before allocating the walk and return only answered rows.
    pub fn poll(
        &self,
        symbol: &Symbol,
        (from, to): Span,
        max_pages: usize,
    ) -> Result<Vec<ChartCandle>> {
        ensure!(
            max_pages > 0 && symbol.bar_minutes > 0,
            "invalid candle poll limits"
        );
        if from > to {
            return Ok(Vec::new());
        }
        let route = venue_caps::kline_route(symbol.venue).context("no candle route")?;
        let interval = bar_ms(symbol.bar_minutes);
        let page_bars = route.page_bars(symbol.bar_minutes);
        let page_width = interval.saturating_mul(page_bars as i64);
        let budget = page_width.saturating_mul(i64::try_from(max_pages).unwrap_or(i64::MAX));
        let end = from.saturating_add(budget - 1).min(to);
        let pages = paging::page_spans(from, end, interval, page_bars);
        let category = venue_caps::bybit_category(symbol.venue, &symbol.market);
        let gate = gate::shared();
        let asked_at = Instant::now();
        gate.claim(route.host(), asked_at)
            .map_err(|seconds| anyhow::anyhow!("{} blocked for {seconds}s", route.host()))?;
        let walk = walk_klines(
            &self.0,
            gate,
            gate::Priority::Background,
            route,
            symbol.bar_minutes,
            &symbol.market,
            category,
            &pages,
            asked_at,
            asked_at + Duration::from_secs(180),
            &AtomicBool::new(false),
        );
        Self::finish(walk)
    }

    /// Keep partial rows and report a refusal only when the walk returned no candles.
    pub(super) fn finish(walk: KlineWalk) -> Result<Vec<ChartCandle>> {
        if walk.rows.is_empty() && walk.end != WalkEnd::Done {
            let message = format!("candle poll: {:?}", walk.end);
            if walk.end == WalkEnd::UnknownSymbol {
                return Err(rest::FetchError::UnknownSymbol).context(message);
            }
            anyhow::bail!(message);
        }
        Ok(walk.rows)
    }
}
