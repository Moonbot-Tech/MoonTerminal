//! Synthetic regressions for the batch auto-pick: grouping, per-strategy lists, cancellation.
use super::fixtures::{settings, shape, strategy_trades};
use super::*;
use crate::coin_pick::coin_pick_from_rows;

/// Interleave two strategies' trades the way one unsorted scan returns them.
fn interleaved(a: &[CoinTrade], b: &[CoinTrade]) -> Vec<KeyedTrade> {
    let mut out = Vec::new();
    for (x, y) in a.iter().zip(b.iter()) {
        out.push(KeyedTrade {
            key: "1@7".into(),
            trade: x.clone(),
        });
        out.push(KeyedTrade {
            key: "2@7".into(),
            trade: y.clone(),
        });
    }
    out
}

/// Mixing two strategies' rows into one fit, or handing one strategy another's lists, would
/// show a verdict on the column that pressing "Pick" on that strategy never gives.
#[test]
fn each_strategy_gets_the_pick_a_single_strategy_run_gives() {
    let a = strategy_trades(-10.0, 0);
    let b = strategy_trades(100.0, 1_000);
    let mut lists = HashMap::new();
    lists.insert(
        "2@7".to_string(),
        ManualLists {
            black: HashSet::from(["XBETA".to_string()]),
            white: HashSet::new(),
        },
    );
    let progress = BatchProgress::default();
    let picks = coin_picks_from_rows(interleaved(&a, &b), &lists, settings(), &progress)
        .expect("not cancelled");
    assert_eq!(picks.len(), 2);
    let single_a = coin_pick_from_rows(&a, &settings().params_for(None));
    let single_b = coin_pick_from_rows(&b, &settings().params_for(lists.get("2@7")));
    assert_eq!(shape(&picks["1@7"]), shape(&single_a));
    assert_eq!(shape(&picks["2@7"]), shape(&single_b));
    // The two strategies really do differ, so a swap above could not pass by accident.
    assert_ne!(shape(&single_a), shape(&single_b));
    assert_eq!(progress.counts(), (2, 2));
}

/// A strategy's saved blacklist is its manual baseline: dropping it would score the pick
/// against "as traded" and could label a coin the strategy already excludes as a finding.
#[test]
fn a_strategy_without_lists_is_fitted_against_none() {
    let a = strategy_trades(-10.0, 0);
    let rows: Vec<KeyedTrade> = a
        .iter()
        .map(|t| KeyedTrade {
            key: "1@7".into(),
            trade: t.clone(),
        })
        .collect();
    let mut listed = HashMap::new();
    listed.insert(
        "1@7".to_string(),
        ManualLists {
            black: HashSet::from(["XALPHA".to_string()]),
            white: HashSet::new(),
        },
    );
    let free = coin_picks_from_rows(
        rows.clone(),
        &HashMap::new(),
        settings(),
        &BatchProgress::default(),
    )
    .expect("not cancelled");
    let banned = coin_picks_from_rows(rows, &listed, settings(), &BatchProgress::default())
        .expect("not cancelled");
    assert_eq!(
        free["1@7"]
            .black
            .iter()
            .map(|c| c.token.as_str())
            .collect::<Vec<_>>(),
        ["XALPHA"]
    );
    assert!(banned["1@7"].black.is_empty());
}

/// A superseded batch must stop instead of finishing a fit nobody will publish.
#[test]
fn a_cancelled_batch_stops_and_returns_nothing() {
    let progress = BatchProgress::default();
    progress.cancel();
    let rows = interleaved(&strategy_trades(-10.0, 0), &strategy_trades(-10.0, 0));
    assert!(coin_picks_from_rows(rows, &HashMap::new(), settings(), &progress).is_none());
    assert_eq!(progress.counts().0, 0);
}
