use std::collections::BTreeSet;

use super::{BACKTEST_WORDS, PerAxis, TicksAxis};
use crate::analytics::tuner::ticks::state::{TicksData, TicksState};
use crate::analytics::tuner::ticks::summary::{SummaryModel, Verdict};

/// Mutation: one state for both axes — the second would show, and Save would write, the first
/// one's values.
#[test]
fn the_two_axes_share_neither_v1_nor_its_ranges() {
    let mut axes = PerAxis::new(TicksState::new);
    axes[TicksAxis::Model].set_variant("SellPrice", "1.5".into());
    axes[TicksAxis::Model].set_checked(&["StopLoss"], false);
    axes[TicksAxis::Backtest].set_variant("MinVolume", "7".into());
    assert_eq!(
        axes[TicksAxis::Model].variant_changes(),
        [("SellPrice".to_string(), "1.5".to_string())]
    );
    assert_eq!(
        axes[TicksAxis::Backtest].variant_changes(),
        [("MinVolume".to_string(), "7".to_string())]
    );
    assert!(axes[TicksAxis::Backtest].locked.is_empty());

    // Nor their settings on disk: each axis writes the slot it is restored from.
    let mut layout = moon_core::config::WindowLayout::default();
    axes[TicksAxis::Model].iters = "40".into();
    for axis in [TicksAxis::Model, TicksAxis::Backtest] {
        *axis.layout_slot(&mut layout) = Some(axes[axis].saved());
    }
    let first = layout.analytics_ticks.expect("the first axis' block");
    let second = layout.analytics_backtest.expect("the second axis' block");
    assert_eq!((first.iters, second.iters), (Some(40), None));
    assert_eq!(first.locked, ["StopLoss"]);
    assert!(second.locked.is_empty());
}

/// A completion names its axis by the lane and the generation it was started under: moving one
/// axis' does not make the other's answer stale, and does not let it land there either.
#[test]
fn leaving_one_axis_keeps_the_others_generation_and_search() {
    use moon_core::db::tuner::threshold_search::SearchHandle;
    let mut axes = PerAxis::new(TicksState::new);
    let handle = SearchHandle::new();
    axes[TicksAxis::Backtest].start_search(
        handle.clone(),
        4,
        1,
        std::time::Instant::now(),
        None,
        (1, 0),
        0.0,
    );
    let before = axes[TicksAxis::Backtest].sugg_seq;
    axes[TicksAxis::Model].invalidate();
    assert_ne!(axes[TicksAxis::Model].seq, axes[TicksAxis::Backtest].seq);
    assert_eq!(axes[TicksAxis::Backtest].sugg_seq, before);
    assert!(!handle.is_cancelled());
    // Both at once is a change of the scope they share.
    axes.invalidate();
    assert!(handle.is_cancelled());
}

/// Every text the backtest says for itself exists, and none lies in the dictionary unused.
/// Mutation: rename a key in one place only.
#[test]
fn the_backtests_own_words_are_the_ones_the_dictionary_has() {
    let text = include_str!("../../../../../../../locales/en/analytics.en.yml");
    let keys: BTreeSet<&str> = text
        .lines()
        .filter_map(|line| line.split_once(':'))
        .map(|(key, _)| key)
        .collect();
    let said: BTreeSet<&str> = BACKTEST_WORDS.iter().map(|(_, own)| *own).collect();
    // The texts the backtest alone has.
    let sources = [
        include_str!("../tapes/card.rs"),
        include_str!("../tapes/facts.rs"),
        include_str!("../tapes/figures.rs"),
        include_str!("../tapes/library.rs"),
        include_str!("../tapes/pane.rs"),
        include_str!("../tapes/pane/list.rs"),
        include_str!("../tapes/rows.rs"),
        include_str!("../tapes/sets_panel.rs"),
        include_str!("../tapes/words.rs"),
        include_str!("../summary.rs"),
        include_str!("../variants.rs"),
        include_str!("../../kpi.rs"),
    ];
    for (model, own) in BACKTEST_WORDS {
        assert!(keys.contains(model), "{model} is no key of the page");
        assert!(keys.contains(own), "{own} is not translated");
    }
    for key in keys.iter().filter(|k| k.starts_with("analytics.backtest.")) {
        let literal = format!("\"{key}\"");
        // A heading's tooltip is found by the column's own key.
        let heading = key.replace(".col_tip.", ".col.");
        let literal = if heading == *key {
            literal
        } else {
            "col_tip.{}".into()
        };
        let used = said.contains(key) || sources.iter().any(|source| source.contains(&literal));
        assert!(used, "{key} is said nowhere");
    }
    assert_eq!(
        TicksAxis::Model.words("analytics.ticks.sum.apply"),
        "analytics.ticks.sum.apply"
    );
    assert_ne!(
        TicksAxis::Backtest.words("analytics.ticks.sum.apply"),
        "analytics.ticks.sum.apply"
    );
}

/// A published grid of one filter field, one of the strategy's own kind, and one the model knows.
fn with_grid(state: &mut TicksState) {
    use crate::analytics::tuner::ticks::sections::{GridRow, GridSection, RowRole};
    use moon_core::db::tuner::ticks::params::schema::section;
    use moon_core::db::tuner::ticks::{TICK_PARAMS, params::TickParam};
    let made = |key: &'static str, title: &str| -> &'static TickParam {
        Box::leak(Box::new(TickParam {
            key,
            section: section(title),
            kinds: &[],
            not_kinds: &[],
            ..TICK_PARAMS[0]
        }))
    };
    let known = TICK_PARAMS.iter().find(|p| p.key == "SellPrice");
    let knobs = [
        made("MinVolume", "Filters / Volume"),
        made("PriceSpread", "Strategy settings"),
        known.expect("the take"),
    ];
    let grid: Vec<GridSection> = knobs
        .into_iter()
        .map(|knob| GridSection {
            section: knob.section,
            rows: vec![GridRow {
                scalar: true,
                key: knob.key.into(),
                role: RowRole::Knob(knob),
            }],
        })
        .collect();
    let data = TicksData {
        grid: grid.into(),
        ..TicksData::default()
    };
    state.publish(Ok(data), false);
}

/// The backtest searches what "Entry/Exit" does and the kind's own fields until told otherwise; a
/// tick of the user's survives the next grid and a restart.
///
/// Mutation: give the defaults on every publish, and the filter the user ticked is unticked.
#[test]
fn the_backtest_ticks_its_own_fields_and_keeps_the_users() {
    let mut state = TicksState::new(TicksAxis::Backtest);
    with_grid(&mut state);
    let unticked = |state: &TicksState| state.locked.iter().cloned().collect::<Vec<_>>();
    assert_eq!(unticked(&state), ["MinVolume"]);
    state.set_checked(&["MinVolume"], true);
    state.set_checked(&["SellPrice"], false);
    with_grid(&mut state);
    assert_eq!(unticked(&state), ["SellPrice"]);

    let mut next = TicksState::new(TicksAxis::Backtest);
    next.restore(&state.saved());
    with_grid(&mut next);
    assert_eq!(unticked(&next), ["SellPrice"]);

    let mut model = TicksState::new(TicksAxis::Model);
    with_grid(&mut model);
    assert!(model.locked.is_empty());
}

/// A value of V1 whose field the scope's strategies do not have is neither shown, run nor saved,
/// and stands again once a strategy that has it is selected; a reset leaves it alone.
///
/// Mutation: hand out the whole column, and a field of another kind is written into the strategy.
#[test]
fn a_foreign_value_waits_in_the_column() {
    let mut state = TicksState::new(TicksAxis::Backtest);
    for (key, value) in [("PriceSpread", "0.9"), ("MShotPrice", "4")] {
        state.set_variant(key, value.into());
    }
    let changes = |state: &TicksState| {
        let changes = state.variant_changes().into_iter();
        changes.map(|(key, _)| key).collect::<Vec<_>>()
    };
    assert_eq!(
        changes(&state),
        ["MShotPrice", "PriceSpread"],
        "no grid yet"
    );
    with_grid(&mut state);
    assert_eq!(changes(&state), ["PriceSpread"]);
    state.forget_changes();
    assert!(!state.has_changes());
    assert_eq!(
        state.variant.get("MShotPrice").map(String::as_str),
        Some("4")
    );
}

/// The card of an axis without an engine names that, whatever V1 holds: "too few" or "not checked"
/// would blame the sample.
#[test]
fn the_card_blames_the_missing_engine_and_not_the_sample() {
    // The verdict carries translated text, and the dictionary does not fit a test thread's stack.
    let _locale = crate::test_locale::force("en");
    let mut state = TicksState::new(TicksAxis::Backtest);
    state.set_variant("SellPrice", "2".into());
    let model = SummaryModel::from_state(&state, "S1".into(), false);
    assert_eq!(
        matches!(model.verdict, Verdict::NoEngine(_)),
        !TicksAxis::Backtest.ready()
    );
    let model = SummaryModel::from_state(&TicksState::default(), "S1".into(), false);
    assert!(!matches!(model.verdict, Verdict::NoEngine(_)));
}
