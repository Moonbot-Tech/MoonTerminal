//! Scope and save rules for the By-filter Detect group.
//!
//! The grid itself is a GPUI tree this binary crate cannot click. These tests drive the
//! decisions the grid, the master checkbox, and Save call.

use super::{changes_by_target, drops_only_scope, master_bit, offer_field};
use std::collections::HashMap;

use moon_core::db::analytics::GroupStat;
use moon_core::db::tuner::FieldClass;

/// Restoring the old no-holdout early return would hide material growth in the default mode.
#[test]
fn polish_default_full_history_summary_shows_material_staleness() {
    let split = super::state::SearchSplit {
        train: Default::default(),
        holdout: None,
        fact_holdout: None,
        composed: None,
        compose_skipped: None,
    };
    let stats = |n| {
        vec![moon_core::db::tuner::VarStats {
            n,
            ..Default::default()
        }]
    };
    let baseline = super::super::freshness::SampleSnapshot::from_count(100, 100);
    assert!(!split.should_show_summary(baseline.materially_changed(Some(&stats(101)), 100)));
    assert!(split.should_show_summary(baseline.materially_changed(Some(&stats(105)), 100)));
}

fn row(key: &str, kind: &str) -> GroupStat {
    GroupStat {
        key: key.to_string(),
        kind: kind.to_string(),
        ..GroupStat::default()
    }
}

fn sample() -> Vec<GroupStat> {
    vec![
        row("7@1", "DropsDetection"),
        row("8@1", "MoonShot"),
        row("9@2", "Drops"),
        row("10@1", "PumpDetection"),
        row("11@1", ""),
    ]
}

/// A scope that is not entirely Drops must not count as Drops-only.
///
/// The oracle is the kind text on each loaded row, not the function's own boolean.
///
/// Breakage this pins: treating an empty selection as "no strategies" and then accepting
/// the vacuous case, or accepting the schema spelling `Drops` only when the export spelling
/// `DropsDetection` is what the row actually stores. Either one shows xPriceDelta on a
/// MoonShot scope, and Save then writes `DropsPriceDelta` into that strategy.
#[test]
fn a_scope_is_drops_only_only_when_every_strategy_is_drops() {
    let rows = sample();
    assert!(!drops_only_scope(&[], &[]));
    assert!(!drops_only_scope(&rows, &[]), "the loaded list is mixed");
    assert!(!drops_only_scope(&rows, &[(7, Some(1)), (8, Some(1))]));
    assert!(!drops_only_scope(&rows, &[(8, Some(1))]));
    assert!(!drops_only_scope(&rows, &[(10, Some(1))]));
    assert!(!drops_only_scope(&rows, &[(11, Some(1))]));
    assert!(
        !drops_only_scope(&rows, &[(99, Some(1))]),
        "a selected key the list does not contain is not Drops"
    );
    assert!(
        !drops_only_scope(&rows, &[(7, None)]),
        "a bare id does not match a per-core row"
    );

    assert!(drops_only_scope(&rows, &[(7, Some(1))]));
    assert!(drops_only_scope(&rows, &[(9, Some(2))]));
    assert!(drops_only_scope(&rows, &[(7, Some(1)), (9, Some(2))]));

    let spelled = vec![row("1@1", " dropsdetection "), row("2@1", "DROPS")];
    assert!(drops_only_scope(&spelled, &[]));
    let moon = vec![row("1@1", "MoonShot")];
    assert!(!drops_only_scope(&moon, &[]));
}

/// The report still says Drops when the target was just changed to MoonShot.
#[test]
fn save_keeps_a_detect_parameter_only_for_a_drops_strategy() {
    let mut state = super::state::TunerState::load(None, None, None, None, None, false);
    let index = |col| {
        moon_core::db::tuner::FIELDS
            .iter()
            .position(|f| f.col == col)
            .unwrap()
    };
    state.bounds[0][index("xpricedelta")].0 = "3".into();
    let build = |kind| {
        state
            .build_strategy_changes(&state.strat, false, true, kind)
            .0
    };
    for kind in ["MoonShot", "PumpDetection", ""] {
        assert!(build(kind).is_empty(), "nothing to stamp on {kind}");
    }
    let detect = vec![("DropsPriceDelta".to_string(), "3".to_string())];
    for kind in ["DropsDetection", "Drops", " drops "] {
        assert_eq!(build(kind), detect);
    }

    state.bounds[0][index("lev")].0 = "2".into();
    let build = |kind| {
        state
            .build_strategy_changes(&state.strat, false, true, kind)
            .0
    };
    let (preview, per_target) = changes_by_target(vec![build("Drops"), build("MoonShot")]);
    assert!(preview.is_empty(), "mixed targets cannot share a preview");
    let tailored = per_target.unwrap();
    assert!(tailored[0].contains(&detect[0]));
    assert_eq!(tailored[1], vec![("MinLeverage".into(), "2".into())]);
    let (shared, mixed) = changes_by_target(vec![build("Drops"), build("DropsDetection")]);
    assert!(mixed.is_none());
    assert_eq!(shared, tailored[0]);
}

/// Two strategies fitted together can have different slots available for the same period.
#[test]
fn each_target_keeps_its_own_delta_period() {
    let mut state = super::state::TunerState::load(None, None, None, None, None, false);
    let hour = moon_core::db::tuner::FIELDS
        .iter()
        .position(|f| f.col == "d1h")
        .unwrap();
    state.bounds[0][hour].0 = "1.5".into();
    let mut a = moon_core::db::tuner::StratFilters::default();
    a.slots.push((2, "d1h", Some(1.0), None));
    let mut b = moon_core::db::tuner::StratFilters::default();
    b.foreign_slots.push((2, "2h".into()));
    b.slots.push((3, "d1h", Some(2.0), None));
    for (card, own, other) in [(a, 2, 3), (b, 3, 2)] {
        let (changes, warns) = state.build_strategy_changes(&card, true, false, "MoonShot");
        assert!(warns.is_empty());
        assert!(changes.contains(&(format!("Delta{own}_Min"), "1.5".into())));
        assert!(
            !changes
                .iter()
                .any(|(k, _)| k.starts_with(&format!("Delta{other}_")))
        );
    }
}

/// The Detect group is the only one the scope can hide.
#[test]
fn a_detect_field_is_offered_only_on_a_drops_scope() {
    assert!(!offer_field(FieldClass::Detect, false));
    assert!(offer_field(FieldClass::Detect, true));
    for class in [
        FieldClass::Base,
        FieldClass::Filter,
        FieldClass::Volume,
        FieldClass::Delta,
        FieldClass::Ping,
    ] {
        assert!(
            offer_field(class, false),
            "{class:?} stays on a mixed scope"
        );
    }
}

/// The master switch must not tick a hidden Detect field, and must clear one when it turns all off.
///
/// The four corners are the oracle: on/off crossed with offered/hidden, plus an unmapped field.
#[test]
fn the_master_switch_leaves_a_hidden_detect_field_unticked() {
    assert!(master_bit(false, true, true, true));
    assert!(!master_bit(false, true, true, false));
    assert!(
        master_bit(true, true, true, false),
        "all-on does not clear a hidden tick the user already had"
    );
    assert!(!master_bit(true, false, true, false));
    assert!(!master_bit(false, true, false, true));
}

/// The grid must consult the offer decision. Driving the GPUI tree is not available here.
///
/// Breakage this pins: drawing every `FIELDS` row again, which puts the Detect group back on
/// a MoonShot scope while the pure predicate still says it is hidden.
#[test]
fn the_fields_grid_skips_a_field_the_scope_does_not_offer() {
    let source = include_str!("mod.rs").replace("\r\n", "\n");
    let body = source
        .split_once("fn filter_table(")
        .expect("filter_table")
        .1
        .split("\n    fn ")
        .next()
        .expect("filter_table body");
    assert!(
        body.contains("if !offer_field(field.class, drops_only)"),
        "the row loop must skip a field the scope does not offer"
    );
    assert!(
        body.contains("all_mapped_enabled(drops_only)"),
        "the master tick must use the same scope the rows do"
    );
}

/// A bulk save over a futures and a spot strategy (#1160): the spot target loses the leverage
/// bound and the `IgnoreBase` it alone cleared, the futures target keeps both, so the targets
/// no longer share one list. Breakage this pins: `changes_by_target` skipping the schema fit, or
/// fitting before the per-target split and collapsing both lists into the futures one.
#[test]
fn a_mixed_venue_save_tailors_each_target_to_its_schema() {
    let changes: Vec<(String, String)> = [
        ("MaxLeverage", "20"),
        ("BinancePriceBug", "1.5"),
        ("IgnoreBase", "NO"),
        ("IgnorePing", "NO"),
        ("IgnoreFilters", "NO"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let fit = |futures| {
        super::schema_fit::fit_to_schema(
            changes.clone(),
            |key| futures || key != "MaxLeverage",
            &HashMap::new(),
        )
    };
    let (preview, per_target) = changes_by_target(vec![fit(true), fit(false)]);
    assert!(preview.is_empty());
    let per_target = per_target.expect("the two venues differ");
    assert_eq!(per_target[0], changes);
    let spot_keys: Vec<&str> = per_target[1].iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        spot_keys,
        ["BinancePriceBug", "IgnorePing", "IgnoreFilters"]
    );
}
