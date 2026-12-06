use super::*;
use crate::market::trade_replay::{
    TickThinning, TradeReplayFailure, TradeReplaySeries, TradeReplaySource,
};
use moonproto::{MoonTime, ReportChartPrice};

/// A trade held from 60 s to 120 s, with five minutes of margin and a ten-minute long threshold.
fn window(open_ms: i64, close_ms: i64) -> ReplayWindow {
    ReplayWindow {
        from_ms: 0,
        to_ms: close_ms + 600_000,
        open_ms,
        close_ms,
        margin_ms: 30_000,
        long_position_ms: 600_000,
        over_budget: false,
    }
}

/// A replay series of `source` covering `covered`, with `status` as its tick verdict.
fn series(source: TradeReplaySource, covered: Coverage, status: TickStatus) -> TradeReplaySeries {
    TradeReplaySeries {
        source,
        venue: None,
        window: window(60_000, 120_000),
        tf_ms: 60_000,
        candles: Vec::new(),
        ticks: Vec::new(),
        identity: 1,
        tick_status: status,
        thinning: TickThinning::Raw,
        partial: false,
        side_slots: Vec::new(),
        covered,
    }
}

fn row(time_ms: i64, price: f32, qty: f32) -> TradeHistoryRow {
    TradeHistoryRow {
        time: MoonTime::from_unix_millis(time_ms),
        price,
        qty,
    }
}

fn price(time_ms: i64, price: f32) -> ReportChartPrice {
    ReportChartPrice {
        time: MoonTime::from_unix_millis(time_ms),
        price,
    }
}

/// Ticks over the whole trade need nothing; ticks that stop inside it, candles for any reason the
/// reader did not choose, and an empty candle answer at its end all ask.
#[test]
fn only_a_trade_without_its_prints_asks() {
    let ready =
        |source, covered, status| TradeReplayOutcome::Ready(series(source, covered, status));
    let whole = Coverage::one((30_000, 150_000));
    assert_eq!(
        classify(&ready(
            TradeReplaySource::Ticks,
            whole.clone(),
            TickStatus::Served
        )),
        ChartGap::None
    );
    assert_eq!(
        classify(&ready(
            TradeReplaySource::CoreTicks,
            whole,
            TickStatus::Served
        )),
        ChartGap::None
    );
    // The prints stop ten seconds before the exit.
    assert_eq!(
        classify(&ready(
            TradeReplaySource::Ticks,
            Coverage::one((30_000, 110_000)),
            TickStatus::Served
        )),
        ChartGap::Now
    );
    for status in [
        TickStatus::NoRoute,
        TickStatus::AwaitingCore,
        TickStatus::OutOfRetention { retention_ms: 1 },
        TickStatus::Failed,
    ] {
        assert_eq!(
            classify(&ready(
                TradeReplaySource::Klines1m,
                Coverage::none(),
                status
            )),
            ChartGap::Now,
            "{status:?}"
        );
    }
    assert_eq!(
        classify(&ready(
            TradeReplaySource::Klines1m,
            Coverage::none(),
            TickStatus::Pending
        )),
        ChartGap::AtEnd
    );
    assert_eq!(
        classify(&ready(
            TradeReplaySource::Klines1m,
            Coverage::none(),
            TickStatus::Disabled
        )),
        ChartGap::None
    );
    assert_eq!(
        classify(&TradeReplayOutcome::Empty(TradeReplayEmpty::NoDataInWindow)),
        ChartGap::AtEnd
    );
    assert_eq!(
        classify(&TradeReplayOutcome::Empty(
            TradeReplayEmpty::CoreNotConnected
        )),
        ChartGap::None
    );
    assert_eq!(
        classify(&TradeReplayOutcome::Failed(
            TradeReplayFailure::UnknownSymbol
        )),
        ChartGap::None
    );
}

/// A long position is walked as its two ends by design: prints around both ends cover it, the
/// bars between them are not a gap.
#[test]
fn a_long_position_needs_only_its_two_ends() {
    let long = window(0, 3_600_000);
    let mut ends = series(
        TradeReplaySource::Ticks,
        Coverage::from_spans([(0, 30_000), (3_570_000, 3_600_000)]),
        TickStatus::Served,
    );
    ends.window = long;
    assert_eq!(trade_spans(long), ends.covered);
    assert_eq!(
        classify(&TradeReplayOutcome::Ready(ends.clone())),
        ChartGap::None
    );
    ends.covered = Coverage::one((0, 30_000));
    assert_eq!(classify(&TradeReplayOutcome::Ready(ends)), ChartGap::Now);
}

/// N12 and later is asked unless Compact; anything older is never asked.
#[test]
fn only_a_full_n12_core_is_asked() {
    assert_eq!(askable(Some(773), Some("N12"), false), Ok(()));
    assert_eq!(askable(Some(774), None, false), Ok(()));
    assert_eq!(
        askable(Some(773), Some("N11"), false),
        Err(SavedChartSkip::OldBuild)
    );
    // A build not reported yet is a moment after a reconnect, not an old core: it passes, and the
    // window asks once the build arrives; an old build and Compact stay put.
    assert_eq!(
        askable(None, None, false),
        Err(SavedChartSkip::VersionUnknown)
    );
    // 7.73 with no letter leaves the deciding letter unknown; the empty letter is the 7.73
    // release, and 7.72 needs no letter to be old.
    assert_eq!(
        askable(Some(773), None, false),
        Err(SavedChartSkip::VersionUnknown)
    );
    assert_eq!(
        askable(Some(773), Some(""), false),
        Err(SavedChartSkip::OldBuild)
    );
    assert_eq!(
        askable(Some(772), None, false),
        Err(SavedChartSkip::OldBuild)
    );
    assert!(SavedChartSkip::VersionUnknown.passes());
    assert!(!SavedChartSkip::OldBuild.passes());
    assert!(!SavedChartSkip::Compact.passes());
    assert_eq!(
        askable(Some(773), Some("N12"), true),
        Err(SavedChartSkip::Compact)
    );
}

/// The build half serves the station's edit-history gate with its own series start (N11): an
/// older build is final, a 7.73 number still missing its letter is not known yet.
#[test]
fn the_build_rule_is_shared_with_the_edit_history_gate() {
    let history = crate::feed::strategy_history_supported;
    assert_eq!(build_askable(Some(773), Some("N11"), history), Ok(()));
    assert_eq!(
        build_askable(Some(773), Some("N10"), history),
        Err(SavedChartSkip::OldBuild)
    );
    assert_eq!(
        build_askable(Some(773), None, history),
        Err(SavedChartSkip::VersionUnknown)
    );
    assert_eq!(
        build_askable(None, None, history),
        Err(SavedChartSkip::VersionUnknown)
    );
    assert_eq!(
        build_askable(Some(772), None, history),
        Err(SavedChartSkip::OldBuild)
    );
}

/// The rows become sorted prints with the quantity's sign as the side; a row with no price or no
/// time is dropped, and the coverage is exactly the first to the last print.
#[test]
fn saved_trades_become_prints_over_their_own_stretch() {
    let ticks = prints_of(&[
        row(3_000, 10.5, -2.0),
        row(1_000, 10.0, 1.5),
        row(2_000, 0.0, 1.0),
        row(0, 11.0, 1.0),
        row(2_500, f32::NAN, 1.0),
    ]);
    assert_eq!(ticks.len(), 2);
    assert_eq!(
        (ticks[0].time_ms, ticks[0].qty, ticks[0].side),
        (1_000.0, 1.5, Side::Buy)
    );
    assert_eq!(
        (ticks[1].time_ms, ticks[1].qty, ticks[1].side),
        (3_000.0, 2.0, Side::Sell)
    );
    assert_eq!(covered_by(&ticks), Some((1_000, 3_000)));
    assert_eq!(covered_by(&[]), None);
}

/// Last and Mark keep their own points as sent, inside one stretch over both; the average last
/// price is not carried, and nothing usable is no lines at all.
#[test]
fn saved_prices_become_one_stretch_of_last_and_mark() {
    let lines = price_lines_of(&ReportChartPrices {
        last_price: vec![price(2_000, 10.0), price(1_000, 9.0), price(1_500, -1.0)],
        last_avg_price: vec![price(500, 8.0), price(9_000, 8.0)],
        mark_price: vec![price(4_000, 9.5)],
    })
    .expect("lines");
    assert_eq!(lines.spans.len(), 1);
    let span = &lines.spans[0];
    assert_eq!((span.from_ms, span.to_ms), (1_000, 4_000));
    let times = |line: &[PricePoint]| line.iter().map(|p| p.time_ms).collect::<Vec<_>>();
    assert_eq!(times(&span.last), vec![1_000.0, 2_000.0]);
    assert_eq!(times(&span.mark), vec![4_000.0]);
    assert!(
        price_lines_of(&ReportChartPrices {
            last_price: Vec::new(),
            last_avg_price: vec![price(1_000, 1.0)],
            mark_price: vec![price(1_000, f32::NAN)],
        })
        .is_none()
    );
}

/// Prints are filed once over exactly their stretch; a successful empty section files nothing
/// and still answers, and an omitted section is told apart from an empty one.
#[test]
fn an_answer_files_its_prints_once_and_tells_empty_from_omitted() {
    let chart = |trades| ReportChart {
        report_uid: -7,
        trades,
        order_lines: None,
        mini_candles: None,
        prices: None,
    };
    let mut filed = Vec::new();
    let answer = answer_of(
        chart(Some(vec![row(5_000, 1.0, 1.0), row(4_000, 1.0, 1.0)])),
        |ticks, covered| filed.push((ticks.len(), covered)),
    );
    assert_eq!(filed, vec![(2, (4_000, 5_000))]);
    assert_eq!(
        answer.trades,
        Some(SavedTrades {
            prints: 2,
            covered: Some((4_000, 5_000))
        })
    );
    let empty = answer_of(chart(Some(Vec::new())), |_, _| panic!("nothing to file"));
    assert_eq!(
        empty.trades,
        Some(SavedTrades {
            prints: 0,
            covered: None
        })
    );
    let omitted = answer_of(chart(None), |_, _| panic!("nothing to file"));
    assert_eq!(omitted.trades, None);
}

/// FileUnavailable keeps its own name: the window says it may be there later, and the core's own
/// refusal text reaches the log line alone.
#[test]
fn failures_keep_their_kind() {
    assert_eq!(
        SavedChartFailure::from(ReportChartError::FileUnavailable),
        SavedChartFailure::FileUnavailable
    );
    assert_eq!(
        SavedChartFailure::from(ReportChartError::Core("queue full".into())),
        SavedChartFailure::Refused {
            diagnostic: "queue full".into()
        }
    );
    let line = answer_line(3, -9, true, &Err(SavedChartFailure::TimedOut));
    assert!(
        line.contains("uid=-9") && line.contains("err=timed out"),
        "{line}"
    );
}
