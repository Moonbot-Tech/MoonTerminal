//! File output must not inherit the editor language or raw transport errors.
use super::*;
use moon_core::{
    market::trade_replay::TickThinning,
    problem_report::{clean::Cleaner, compose, input::Origin},
};

/// Dropping typed replay state loses the headline or attributes a missing tick series to candles.
#[test]
fn replay_facts_reach_the_russian_file() {
    for (state, expected) in [
        (
            TradeWindowState::Empty(TradeReplayEmpty::NoDataInWindow),
            "по рынку нет данных",
        ),
        (
            TradeWindowState::Failed(TradeReplayFailure::RateLimited { retry_in_s: 9 }),
            "повтор через 9 с",
        ),
        (
            TradeWindowState::Failed(TradeReplayFailure::Transient {
                diagnostic: "PRIVATE_DETAIL".into(),
            }),
            "можно повторить",
        ),
        (
            TradeWindowState::Ready {
                source: TradeReplaySource::Klines1m,
                tf_min: 5,
                tick_status: TickStatus::NoTrades,
                thinning: TickThinning::Raw,
                partial: false,
                ends: false,
                brand: None,
            },
            "за этот период сделок нет",
        ),
    ] {
        let mut i = crate::problem_report::work::tests::input(String::new());
        let mut facts = display(&state);
        facts.local_screen = Some("English overlay".into());
        i.origin = Origin::Deal {
            trade: Trade {
                order: Order {
                    uid: 7,
                    ..Default::default()
                },
                newrecid: None,
                report_uid: None,
                opened: None,
                closed: None,
                offset_secs: None,
            },
            display: facts,
        };
        let report = compose::compose(&i, &mut Cleaner::new(Default::default()).unwrap(), &[]);
        let text = &report.text;
        assert!(text.contains(expected), "{expected}");
        assert!(!text.contains("PRIVATE_DETAIL") && !text.contains("English overlay"));
        if state.reportable() {
            assert!(text.split("ОТКРЫТО ИЗ").next().unwrap().contains(expected));
        } else {
            assert!(text.contains("свечи биржи") && text.contains("интервал 5 мин"));
        }
    }
}
