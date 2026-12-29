use super::*;

/// A deal of the run by when it closed; the market at its entry is `d1m` and `dvol`.
fn deal(close_ms: i64, profit: f64, lead_ms: i64, entry: [f32; 2]) -> RunDeal {
    RunDeal {
        coin: "XALPHA".into(),
        entry_ms: close_ms - 5_000,
        close_ms,
        profit,
        entry: Some(entry.to_vec()),
        lead_ms,
    }
}

fn run(deals: Vec<RunDeal>) -> RunSample {
    RunSample {
        core: 7,
        strategy_id: 9,
        strategy_name: "Shot".into(),
        currency: Some("USDC".into()),
        fields: &["d1m", "dvol"],
        deals,
        tapes: 2,
        of_tapes: 2,
    }
}

/// The searches ask for columns in their own order, some of which no run tells.
#[test]
fn a_column_is_found_by_its_name_and_an_untold_one_is_empty() {
    let run = run(vec![
        deal(20_000, -1.0, 0, [3.0, 4.0]),
        deal(10_000, 2.0, 0, [1.0, 2.0]),
    ]);
    let loaded = run.loaded(&["dvol", "lev", "d1m"]);
    let rows: Vec<_> = (loaded.trades.iter())
        .map(|trade| (trade.close_ms, trade.profit_usdt, trade.entry.clone()))
        .collect();
    assert_eq!(
        rows,
        [
            (10_000, Some(2.0), vec![Some(2.0), None, Some(1.0)]),
            (20_000, Some(-1.0), vec![Some(4.0), None, Some(3.0)]),
        ]
    );
}

/// A mark price no run is given is zero in every deal: a bound fitted on it would be on nothing.
#[test]
fn a_figure_the_run_was_never_given_is_not_told() {
    let mut run = run(vec![
        deal(1, 0.0, 0, [0.0, 0.0]),
        deal(2, 0.0, 0, [0.5, 0.0]),
    ]);
    run.fields = &["btc1hdelta", "dmark"];
    assert!(run.tells("btc1hdelta") && !run.tells("dmark") && !run.tells("d1m"));
    let unknown = run.may_be_unknown(["btc1hdelta", "dmark"].into_iter());
    assert_eq!(unknown[0], json!({"field":"btc1hdelta","deals":1}));
    // Zero is a figure like any other where the run always has it.
    run.fields = &["d1m", "d5m"];
    assert!(run.tells("d5m"));
}

#[test]
fn deals_entered_before_the_tape_held_enough_are_counted() {
    let run = run(vec![
        deal(1, 0.0, 6_000, [0.0; 2]),
        deal(2, 0.0, 15 * 60_000, [0.0; 2]),
    ]);
    let short = run.short_of_tape();
    let of = |name: &str| {
        let row = (short.as_array().unwrap().iter()).find(|row| row["field"] == name);
        row.map(|row| row["deals"].as_u64().unwrap())
    };
    assert_eq!((of("d15m"), of("d1m"), of("d5s")), (Some(1), Some(1), None));
}
