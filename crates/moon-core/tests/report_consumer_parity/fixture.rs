//! Shared inputs for the model-only binary and the application parity test.

use std::{collections::HashMap, fmt::Write};

use super::{
    CoverageAggregate, FetchFailure, GroupKey, OffsetSegment, QuoteBreakdown, QuoteCurrency,
    Reason, ReportAxis, ReportStamp, SpotCandle, SpotRateSource, StrategyQuery, TradeFacts,
    TradeInput, TradeSource, ValuationPart, group_stats, resolve_historical_rate, value_trade_usdt,
};

/// First report day in true UTC seconds.
const FIRST: i64 = 1_704_067_200;
/// Switch to the second clock offset on the following UTC day.
const SECOND: i64 = FIRST + 86_400;
/// Synthetic core id shared by the fixture rows.
const CORE: u64 = 1;

/// A closed BTC/USDT candle at one fixture minute.
struct FixtureSource(i64);

impl SpotRateSource for FixtureSource {
    /// Serve only the explicit fixture market and range.
    fn candles(
        &self,
        provider: &'static str,
        symbol: &str,
        start: i64,
        end: i64,
    ) -> Result<Vec<SpotCandle>, FetchFailure> {
        if provider == "binance_spot" && symbol == "BTCUSDT" && (start..=end).contains(&self.0) {
            Ok(vec![SpotCandle {
                open_ms: self.0 * 1000,
                close_ms: self.0 * 1000 + 59_999,
                open: 2.0,
                close: 2.5,
            }])
        } else {
            Err(FetchFailure::Missing)
        }
    }
}

/// Render deterministic plain text using only the supplied API imports.
pub(super) fn render() -> String {
    let axis = ReportAxis::from_measured(
        HashMap::from([(
            CORE,
            vec![
                OffsetSegment {
                    from_utc: FIRST,
                    offset_secs: 3600,
                },
                OffsetSegment {
                    from_utc: SECOND,
                    offset_secs: 7200,
                },
            ],
        )]),
        jiff::tz::TimeZone::UTC,
    );
    let btc = QuoteCurrency::btc();
    let usdt = QuoteCurrency::usdt();
    let rub = QuoteCurrency::from_ticker("RUB").unwrap();
    let query = StrategyQuery::parse("unit !beta");
    let mut rendered = String::new();
    let mut trades = Vec::new();
    let mut profit_groups = Vec::new();
    let mut coverage_groups = Vec::new();
    let mut coverage = CoverageAggregate::default();
    for (rec, close, offset, sid, quote, profit) in [
        (1, FIRST + 5, 3600, 1, btc, 2.0),
        (2, FIRST + 10, 3600, 2, usdt, -2.0),
        (3, FIRST + 15, 3600, 1, btc, -4.0),
        (4, SECOND + 5, 7200, 2, usdt, 5.0),
        (5, SECOND + 10, 7200, 1, rub, 7.0),
        (6, SECOND + 15, 7200, 2, rub, -3.0),
    ] {
        let local = close + offset;
        let close_ms = axis.stamp_to_utc_ms(ReportStamp::Millis(local * 1000 + 125), CORE);
        let open_ms = axis.stamp_to_utc_ms(ReportStamp::Seconds(local - 2), CORE);
        let minute = close_ms.div_euclid(60_000) * 60;
        let ordinal = i64::from(quote.ordinal());
        let rate =
            resolve_historical_rate(&FixtureSource(minute), quote, minute, minute, minute, false)
                .ok();
        let input = TradeInput {
            source: TradeSource::Typed,
            core_uid: CORE as i64,
            row_id: rec,
            closedate: local,
            quote_ordinal: ordinal,
            profit_quote: profit,
            spent_quote: Some(10.0),
        };
        let (profit_usdt, volume_usdt) = match rate.as_ref() {
            Some(rate) => {
                let (profit, volume) = value_trade_usdt(&input, rate);
                (Some(profit), volume)
            }
            None => (None, None),
        };
        let (name, coin) = if sid == 1 {
            ("UNIT_ALPHA", "XALPHA")
        } else {
            ("UNIT_BETA", "XBETA")
        };
        writeln!(
            rendered,
            "{rec} {open_ms} {close_ms} {} rate={:?} profit={profit_usdt:?} match={}",
            quote.ticker(),
            rate.as_ref().map(|rate| rate.rate_usdt),
            query.matches(name),
        )
        .unwrap();
        trades.push(TradeFacts {
            core: CORE,
            rec,
            sid,
            coin: coin.into(),
            coin_key: coin.into(),
            short: false,
            lev: 1.0,
            open_ms: Some(open_ms),
            close_ms,
            hold_sec: Some(2),
            currency: Some(quote.ticker()),
            profit_native: Some(profit),
            profit_usdt,
            profit_pct: None,
            volume_usdt,
            volume_native: input.spent_quote,
            reason: Reason::SellPrice,
            name: name.into(),
            name_at_trade: None,
            sell_reason: None,
            channel_name: None,
            comment: None,
            entry: Vec::new(),
        });
        let valued = i64::from(profit_usdt.is_some());
        let unavailable = 1 - valued;
        let settled = profit_usdt.unwrap_or_default();
        let spent = volume_usdt.unwrap_or_default();
        let spent_rows = i64::from(volume_usdt.is_some());
        profit_groups.push((Some(ordinal), profit, 1));
        coverage_groups.push((
            Some(ordinal),
            1,
            valued,
            unavailable,
            settled,
            spent,
            spent_rows,
        ));
        coverage.add(1, valued, unavailable, settled, spent, spent_rows);
    }

    for (key, stats) in group_stats(&trades, |trade| GroupKey(vec![trade.name.clone()])) {
        writeln!(
            rendered,
            "{} trades={} valued_profit={:?} unvalued={}",
            key.0[0],
            stats.trades,
            stats.value("profit_usdt_sum"),
            stats.unvalued
        )
        .unwrap();
    }
    let mut breakdown = QuoteBreakdown::from_groups(profit_groups.iter().copied())
        .with_valuation(coverage.finish());
    breakdown.source_groups.profit = profit_groups;
    breakdown.source_groups.coverage = coverage_groups;
    for part in breakdown.valuation_split() {
        match part {
            ValuationPart::Usdt(totals) => writeln!(
                rendered,
                "USDT split {:.2}",
                totals.unified_usdt().unwrap().profit
            ),
            ValuationPart::Native(quote, totals) => writeln!(
                rendered,
                "{} split {:.2}",
                quote.ticker(),
                totals.totals[0].profit
            ),
            ValuationPart::Unknown(orders) => writeln!(rendered, "unknown {orders}"),
        }
        .unwrap();
    }
    rendered
}
