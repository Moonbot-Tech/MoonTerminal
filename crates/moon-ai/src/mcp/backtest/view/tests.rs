use super::*;

/// A closed deal by its two moments and its result; without an exit it is open.
fn deal(entry_ms: f64, exit_ms: Option<f64>, net: f64) -> Deal {
    Deal {
        strategy: 0,
        short: false,
        closed: exit_ms.is_some(),
        entry_ms,
        entry_price: 100.0,
        exit: exit_ms.map(|at| (at, 100.0 + net)),
        reason: None,
        qty: 1.0,
        fees: 0.1,
        net,
        percent: net,
        snapshot: None,
    }
}

#[test]
fn drawdown_follows_the_closes_and_an_open_position_is_no_result() {
    // Entered first and closed last: by the entries the fall would be 3, by the closes it is 5.
    let deals = [
        deal(1.0, Some(40.0), -5.0),
        deal(2.0, Some(10.0), 4.0),
        deal(3.0, Some(20.0), 3.0),
        deal(4.0, None, -50.0),
    ];
    let told = figures(deals.iter());
    assert_eq!((&told["closed"], &told["wins"]), (&json!(3), &json!(2)));
    assert_eq!(
        (&told["net"], &told["max_drawdown"]),
        (&json!(2.0), &json!(5.0))
    );
    assert_eq!(
        (&told["open_at_tape_end"], &told["open_net"]),
        (&json!(1), &json!(-50.0))
    );
}

#[test]
fn a_tape_without_an_answer_keeps_the_places_of_the_others() {
    let tapes = [
        vec![Err("no".to_owned()), Ok(vec![deal(1.0, Some(2.0), 1.0)])],
        vec![Ok(vec![deal(3.0, Some(4.0), 2.0)]), Ok(Vec::new())],
    ];
    let of = |variant| -> Vec<_> {
        all_deals(&tapes, variant)
            .map(|(at, deal)| (at, deal.net))
            .collect()
    };
    assert_eq!((of(0), of(1)), (vec![(1, 2.0)], vec![(0, 1.0)]));
}

#[test]
fn names_are_spelt_as_the_other_answers_spell_them() {
    assert_eq!(snake("StopLoss"), "stop_loss");
    assert_eq!(snake("Buy"), "buy");
}

#[test]
fn a_figure_of_four_bytes_shows_only_the_digits_it_has() {
    let mut values = [0.0; SNAPSHOT_FIELDS.len()];
    (values[0], values[1]) = (1.0404041, f32::NAN);
    let told = snapshot_cells(Some(&EntrySnapshot {
        values,
        lag_tp_ms: 27,
    }));
    assert_eq!(json!(told[..3]).to_string(), "[1.0404041,null,0.0]");
    assert_eq!(told.last(), Some(&json!(27)));
    // A deal without one keeps the columns of the others.
    assert_eq!(snapshot_cells(None).len(), told.len());
}
