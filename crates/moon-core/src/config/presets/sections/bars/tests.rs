//! Derivation, validation and journal boundaries for button rows.

use super::*;
use crate::config::presets::{
    Area, Draft, EditOp, PresetState, drafts::KeptDraft, edit::DraftRecord, user,
};
use serde_json::json;

/// A second read of a legacy preset must not generate a different editor selection.
#[test]
fn old_choices_keep_their_order_ids_and_hidden_counts() {
    let sections = Sections::from([(
        "lite".into(),
        json!({
            "cfg": {"on":true,"controls":{"header.workspace_mode":false,"header.clock":true,
                    "toolbar.size_buttons":false,"toolbar.sell_buttons":true},
                    "size_buttons":2,"sell_buttons":0},
            "silence_hidden_hotkeys":true
        }),
    )]);
    let original = sections.clone();
    let read = || effective(&sections, PresetMode::Manual, None, &|_| false).expect("old preset");
    let bars = read();
    assert_eq!(bars, read());
    assert!(!bars.stored);
    assert_eq!(bounds(&bars, &|_| RowState::Shown), (2, 0));
    let ids = |bar| {
        bars.rows
            .row(&bar)
            .expect("row")
            .iter()
            .map(|item| item.place().as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ids(BarId::Header),
        [
            "header.logo",
            "header.workspace_mode",
            "header.preset",
            "header.core",
            "header.trade_mode",
            "header.update",
            "header.clock",
            "header.window_buttons"
        ]
    );
    assert_eq!(
        ids(BarId::Trading),
        ["trading.size_buttons", "trading.stop_loss"]
    );
    assert_eq!(sections, original);

    let legacy = LiteCfg {
        on: true,
        size_buttons: 5,
        sell_buttons: 2,
        ..LiteCfg::default()
    };
    let inherited = effective(&Sections::new(), PresetMode::Auto, Some(&legacy), &|k| {
        k == "chart.history"
    })
    .unwrap();
    assert_eq!(bounds(&inherited, &|_| RowState::Shown), (5, 2));
    assert_eq!(
        inherited.rows.row(&BarId::Chart).unwrap()[0].key(),
        "chart.history"
    );
    let stored = Sections::from([("auto_bars".into(), json!(bars.rows))]);
    let explicit = effective(&stored, PresetMode::Auto, Some(&legacy), &|_| true).unwrap();
    assert!(explicit.stored);
    assert_eq!(explicit.rows, bars.rows);
}

/// A present, malformed section must not be reinterpreted as a request to derive old defaults.
#[test]
fn invalid_places_counts_and_anchors_are_rejected_on_read() {
    let original = json!(derive(&|_| true, 6, 6));
    let decode = |row: &Value| BarsSection::deserialize(row);
    assert!(decode(&original).is_ok());
    let mutate = |path: &str, value: Value| {
        let mut bad = original.clone();
        *bad.pointer_mut(path).expect("fixture item") = value;
        assert!(decode(&bad).is_err(), "{path} accepted");
    };
    mutate("/header/2/place", json!("header.workspace_mode"));
    mutate("/header/2/key", json!("header.clock"));
    mutate("/trading/1/count", json!(0));
    mutate("/trading/1/count", json!(7));
    mutate("/trading/1/count", json!(null));
    mutate("/trading/4/kind", json!("unknown"));
    mutate("/header/3/place", json!("header.core~oops!"));
    mutate("/chart", json!(null));
    for name in ["Orders", "Buttons~abc", "Buttons~A123", "Buttons~123456789"] {
        let mut bad = original.clone();
        bad.as_object_mut().unwrap().insert(name.into(), json!([]));
        assert!(decode(&bad).is_err(), "{name}");
    }
    let mut bad = original.clone();
    let order_size = bad
        .get_mut("trading")
        .unwrap()
        .as_array_mut()
        .unwrap()
        .remove(1);
    bad.get_mut("chart")
        .unwrap()
        .as_array_mut()
        .unwrap()
        .push(order_size);
    assert!(decode(&bad).is_err());
    let mut bad = original.clone();
    bad.get_mut("header")
        .unwrap()
        .as_array_mut()
        .unwrap()
        .swap(0, 1);
    assert!(decode(&bad).is_err());
    let mut bad = original.clone();
    let repeat = bad.pointer("/chart/0").unwrap().clone();
    bad.get_mut("chart")
        .unwrap()
        .as_array_mut()
        .unwrap()
        .push(repeat);
    assert!(decode(&bad).is_err());
    let mut bad = original;
    bad.get_mut("header")
        .unwrap()
        .as_array_mut()
        .unwrap()
        .remove(3);
    assert!(decode(&bad).is_err());
}

/// A valid version-three draft can refer to an older definition whose only row edit is in redo.
fn keep(state: &mut PresetState, draft: Draft) {
    state.drafts.put(KeptDraft::new(
        Some("A".into()),
        None,
        "Sample".into(),
        DraftRecord {
            definition_hash: String::new(),
            import_widened: false,
            draft,
        },
    ));
}

/// Mixed records must never be downgraded just because a draft is open.
#[test]
fn journal_covers_live_memory_and_both_history_branches() {
    let mut state = PresetState::default();
    let bars = derive(&|_| false, 1, 0);
    let p = user::snapshot("Sample", PresetMode::Manual, Sections::new()).unwrap();
    let id = p.id.clone();
    let mut draft = Draft::open(p, &[], 12, Default::default(), Default::default()).unwrap();
    let area = Area {
        size: [1200., 700.],
        gap: 8.,
    };
    keep(&mut state, draft.clone());
    assert_eq!(state.wire_format(), 3);
    let original = state.journal_bytes().unwrap();
    let next = Sections::from([("bars".into(), json!(bars))]);
    state.remember("A", &id, next.clone());
    assert_eq!(state.wire_format(), 4);
    state.forget_section("A", &id, "bars");
    assert_eq!(state.wire_format(), 3);
    state.live_auto.bars = Some(bars.clone());
    assert_eq!(state.wire_format(), 4);
    state.live_auto.bars = None;
    state.group_mut("A").live_manual.bars = Some(bars.clone());
    let reopened: PresetState = serde_json::from_slice(&state.journal_bytes().unwrap()).unwrap();
    assert_eq!(reopened.format, 4);
    assert_eq!(reopened.groups["A"].live_manual.bars, Some(bars));
    state.groups.clear();
    assert_eq!(state.journal_bytes().unwrap(), original);
    draft
        .apply(EditOp::Replace(next), area)
        .expect("changed opaque section");
    keep(&mut state, draft.clone());
    assert_eq!(state.wire_format(), 4);
    assert!(draft.undo());
    keep(&mut state, draft.clone());
    assert_eq!(state.wire_format(), 4, "redo needs a row reader");
    assert!(draft.redo());
    draft
        .apply(EditOp::Replace(Sections::new()), area)
        .expect("reset");
    keep(&mut state, draft);
    assert_eq!(state.wire_format(), 4, "undo needs a row reader");
}

/// The full order includes fixed neighbours even when the fixture has no release to announce.
#[test]
fn full_rows_pin_the_update_rate_and_stop_loss_anchors() {
    let full = derive(&|_| true, 6, 6);
    let keys = |row| {
        full.row(&row)
            .unwrap()
            .iter()
            .map(Item::key)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        keys(BarId::Header),
        [
            "header.logo",
            "header.workspace_mode",
            "header.preset",
            "header.core",
            "header.market_badge",
            "header.trade_mode",
            "header.core_gear",
            "header.balance",
            "header.manual_strategy",
            "header.update",
            "header.ticker",
            "header.quiet",
            "header.clock",
            "header.window_buttons",
        ]
    );
    assert_eq!(
        keys(BarId::Trading),
        [
            "toolbar.own_trade",
            "toolbar.size_buttons",
            "toolbar.leverage",
            "toolbar.stop_loss",
            "toolbar.take_profit",
            "toolbar.sell_buttons",
            "toolbar.live",
            "toolbar.profit_monitor",
            "toolbar.screener",
            "toolbar.strategies",
            "toolbar.analytics",
            "toolbar.settings",
        ]
    );
}

/// The UI supplies the actual legacy baseline. Only a genuine departure needs a version-four file.
#[test]
fn returning_to_the_derived_order_recovers_the_original_file_and_memory() {
    use crate::config::presets::{
        edit::bars::{BarOp, Source, apply},
        to_json,
    };
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let sections =
            Sections::from([("lite".into(), json!({"cfg":{"on":true,"size_buttons":2}}))]);
        let mut preset = user::snapshot("Sample", mode, sections).unwrap();
        let original = to_json(&preset);
        let reference = effective(&preset.sections, mode, None, &|k| k == "header.clock")
            .unwrap()
            .rows;
        let mut changed = reference.clone();
        let key = for_mode(mode).key();
        let clock = PlaceId("header.clock".into());
        let index = reference
            .row(&BarId::Header)
            .unwrap()
            .iter()
            .position(|i| i.place() == &clock)
            .unwrap();
        let move_to = |row, index| BarOp::Place {
            source: Source::Move(clock.clone()),
            row,
            index,
        };
        let mut state = PresetState::default();
        apply(&mut changed, &move_to(BarId::Chart, 0), 2).unwrap();
        preset
            .sections
            .insert(key.into(), collapse(&changed, &reference));
        assert_eq!(crate::config::presets::format_of(&preset.sections), 4);
        state.remember("A", &preset.id, preset.sections.clone());
        assert_eq!(state.wire_format(), 4);
        apply(&mut changed, &move_to(BarId::Header, index), 3).unwrap();
        preset
            .sections
            .insert(key.into(), collapse(&changed, &reference));
        assert_eq!(preset.sections[key], "derive");
        assert_eq!(to_json(&preset), original);
        state.remember("A", &preset.id, preset.sections.clone());
        assert_eq!(state.wire_format(), 1);
    }
}

/// A bad live row is discarded in isolation, preserving both the selected identity and the blocks.
#[test]
fn corrupt_live_rows_do_not_reset_the_group() {
    use crate::config::presets::{PresetId, sections::blocks::BlockEntry};
    let mut state = PresetState::default();
    let group = state.group_mut("A");
    group.active_manual = PresetId::builtin("arbitrage");
    group.live_manual.blocks.entries.insert(
        "Orders".into(),
        BlockEntry {
            header: Some(false),
            label: Some("Sample".into()),
            ..Default::default()
        },
    );
    let expected = group.clone();
    group.live_manual.bars = Some(derive(&|_| true, 4, 3));
    let mut raw = json!(state);
    *raw.pointer_mut("/groups/A/live_manual/bars/trading/1/count")
        .unwrap() = json!(0);
    let restored: PresetState = serde_json::from_value(raw).expect("other settings still readable");
    assert_eq!(restored.groups["A"], expected);
    assert_eq!(restored.wire_format(), 2);
}

/// A button panel in a legacy dock starts empty without materializing a new section.
#[test]
fn inherited_rows_follow_empty_panel_slots_without_changing_the_definition() {
    let input = Sections::from([(
        "manual_dock".into(),
        json!({
            "center":{"kind":"panel","name":"Buttons"}
        }),
    )]);
    let rows = effective(&input, PresetMode::Manual, None, &|_| true).unwrap();
    assert!(
        rows.rows
            .row(&BarId::Panel("Buttons".into()))
            .unwrap()
            .is_empty()
    );
    assert_eq!(crate::config::presets::format_of(&input), 1);
    assert!(!input.contains_key("bars"));
}
