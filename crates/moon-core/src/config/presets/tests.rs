//! Preset file, topology, migration and switching regressions.

use serde_json::json;

use super::*;
use crate::config::{LiteCfg, ProfileAge, WindowLayout, toml_io};

mod bars;
mod blocks;
mod own_wire;
mod supported;
mod v1_golden;
mod windows;

/// A truncated file must fail before any settings are returned.
#[test]
fn malformed_file_is_refused() {
    assert!(matches!(parse_preset("{"), Err(PresetError::Malformed(_))));
}

/// A version check limited to future files would accidentally accept version zero.
#[test]
fn accepts_only_supported_formats() {
    for version in [1, 2, 4, 5, 6, 7] {
        let file = json!({
            "format": version, "id": "user.sample", "name": {"text": "Test"},
            "mode": "manual", "sections": {}
        });
        assert!(parse_preset(&file.to_string()).is_ok());
    }
    for version in [0, 3, PRESET_FORMAT_VERSION + 1] {
        let file = json!({
            "format": version, "id": "builtin.scalping", "name": {"key": "presets.name.scalping"},
            "mode": "manual", "sections": {}
        });
        assert_eq!(
            parse_preset(&file.to_string()),
            Err(PresetError::UnsupportedFormat(version))
        );
    }
}

/// Bypassing the registry would let an import overwrite machine-specific widths.
#[test]
fn invalid_columns_reject_the_whole_preset() {
    let file = json!({
        "format": 1, "id": "mine.manual", "name": {"text": "My setup"}, "mode": "manual",
        "sections": {
            "lite": {"cfg": {"on": true}},
            "columns": {
                "report": {"visible": [], "order": [], "widths": [240]},
                "orders": {"visible": [], "order": []}
            }
        }
    });
    assert!(matches!(
        parse_preset(&file.to_string()),
        Err(PresetError::InvalidSection { key, reason })
            if key == "columns" && reason.contains("widths")
    ));
}

/// Forward-compatible local storage must not leak opaque data into shared files.
#[test]
fn unknown_sections_survive_storage_but_never_export() {
    let future = json!({"nested": [true, null, {"value": 7}]});
    let file = json!({
        "format": 1, "id": "builtin.full_auto", "name": {"key": "presets.name.full_auto"},
        "mode": "auto", "sections": {"future_thing": future, "mode": "auto"}
    });
    let preset = parse_local_preset(&file.to_string()).expect("future section is opaque");
    assert_eq!(preset.sections.get("future_thing"), Some(&future));
    assert_eq!(parse_local_preset(&to_json(&preset)).as_ref(), Ok(&preset));
    let exported = parse_local_preset(&to_export_json(&preset)).expect("portable preset");
    assert_eq!(
        exported.sections,
        Sections::from([("mode".into(), json!("auto"))])
    );
}

/// Validate nested fields even where normal layout loads tolerate extra keys.
#[test]
fn import_rejects_unknown_nested_settings() {
    for (key, payload) in [
        ("lite", json!({"cfg": {"on": true, "unknown": 1}})),
        ("detects", json!({"mini": {"unknown": true}})),
    ] {
        let file = json!({
            "format": 1, "id": "user.a", "name": {"text": "Setup"},
            "mode": "manual", "sections": {(key): payload}
        });
        assert!(matches!(
            parse_preset(&file.to_string()),
            Err(PresetError::InvalidSection { reason, .. }) if reason.contains("unknown")
        ));
    }
}

/// Size limits must reject valid but oversized JSON and count text as characters.
#[test]
fn import_bounds_bytes_and_name_length() {
    let file = |count| {
        json!({
            "format": 1, "id": "user.a", "name": {"text": "é".repeat(count)},
            "mode": "manual", "sections": {"lite": {"cfg": {"on": true}}}
        })
        .to_string()
    };
    let mut valid = file(64);
    assert!(parse_preset(&valid).is_ok());
    assert!(matches!(
        parse_preset(&file(65)),
        Err(PresetError::Malformed(_))
    ));
    valid.push_str(&" ".repeat((2 << 20) - valid.len()));
    assert!(matches!(
        parse_preset(&valid),
        Err(PresetError::Malformed(_))
    ));
}

/// A portable fixed panel must keep its height and header through pruning.
#[test]
fn dock_panel_options_survive_filtering_and_import() {
    let panel = PresetNode::Panel {
        name: "Report".into(),
        fixed_px: Some(140.0),
        bare: true,
    };
    let mut topology = PresetTopology {
        center: panel.clone(),
        ..Default::default()
    };
    topology.retain_panels(|name| name == "Report");
    let file = json!({
        "format": 1, "id": "user.a", "name": {"text": "Setup"},
        "mode": "manual", "sections": {"manual_dock": topology}
    });
    let preset = parse_preset(&file.to_string()).expect("valid panel");
    let dock = preset.sections.get("manual_dock").expect("dock");
    let restored: PresetTopology = serde_json::from_value(dock.clone()).expect("restore panel");
    assert_eq!(restored.center, panel);
}

/// A future display option must not make an otherwise supported layout unreadable.
#[test]
fn legacy_dock_accepts_additive_topology_fields() {
    let file = json!({
        "format": 1, "id": "user.a", "name": {"text": "Setup"}, "mode": "manual",
        "sections": {"manual_dock": {
            "center": {"kind": "panel", "name": "ExchangeBooks", "future_node": 42}, "future_option": true
        }}
    });
    let preset = parse_preset(&file.to_string()).expect("compatible topology");
    let restored = parse_preset(&to_json(&preset)).expect("round trip");
    assert_eq!(restored.sections["manual_dock"]["future_option"], true);
    assert_eq!(
        restored.sections["manual_dock"]["center"]["future_node"],
        42
    );
}

/// A column keeps its width when its bottom panel moves to another window.
#[test]
fn collapsed_column_keeps_outer_dimension() {
    let mut dock: PresetTopology = serde_json::from_value(json!({"center":{
        "kind":"split","axis":"vertical","fixed_px":340,"children":[
            [{"kind":"panel","name":"Coins"},null],
            [{"kind":"panel","name":"BtcMini","fixed_px":152},0]
        ]
    }}))
    .expect("dock");
    for (removed, survivor) in [("Coins", "BtcMini"), ("BtcMini", "Coins")] {
        let mut copy = dock.clone();
        copy.retain_panels(|name| name != removed);
        assert_eq!(copy.panel_names(), [survivor]);
        assert_eq!(json!(copy.center)["fixed_px"], 340.0);
    }
    let mut tabbed = json!(dock);
    tabbed["center"]["children"][0][0] = json!({
        "kind":"tabs","panels":["Orders","Report"],"active":"Orders"
    });
    let mut tabbed: PresetTopology = serde_json::from_value(tabbed).expect("tabbed column");
    tabbed.retain_panels(|name| name != "BtcMini");
    assert_eq!(json!(tabbed.center)["fixed_px"], 340.0);
    assert_eq!(tabbed.panel_names(), ["Orders", "Report"]);
    dock.retain_panels(|_| false);
    assert_eq!(dock.center, PresetNode::Empty);
}

/// An old user definition has the same initial style as a new default panel.
#[test]
fn legacy_dock_only_marks_an_explicit_style_change_as_edited() {
    let dock = json!({"center": {"kind": "panel", "name": "ExchangeBooks"}});
    let mut sections = Sections::from([("manual_dock".into(), dock)]);
    let preset = user::snapshot("Setup", PresetMode::Manual, sections.clone()).expect("preset");
    let id = preset.id.clone();
    let mut state = PresetState::default();
    state.users.push(preset);
    state.remember("A", &id, sections.clone());
    assert!(!state.is_edited("A", &id, |_| Sections::new()));
    for style in ["ladder", "bars"] {
        sections.get_mut("manual_dock").expect("dock")["exchange_books"] = json!(style);
        state.remember("A", &id, sections.clone());
        assert!(state.is_edited("A", &id, |_| Sections::new()));
    }
    let reset = state.reset("A", &id, |_| Sections::new());
    assert!(reset["manual_dock"].get("exchange_books").is_none());

    // A copy with an explicit default and an older dock journal must agree after resolution.
    state.users[0]
        .sections
        .get_mut("manual_dock")
        .expect("dock")["exchange_books"] = json!("bars");
    state.remember("A", &id, reset);
    assert!(!state.is_edited("A", &id, |_| Sections::new()));
    assert_eq!(
        state.resolved("A", &id, |_| Sections::new())["manual_dock"]["exchange_books"],
        "bars"
    );
}

/// The new default belongs to the destination even if its remembered tabs were rearranged.
#[test]
fn legacy_dock_inherits_the_destination_style_until_the_user_picks_one() {
    let mut state = PresetState::default();
    let id = PresetId::builtin("style_moonbot");
    let factory = |_: &PresetId| {
        Sections::from([(
            "manual_dock".into(),
            json!({
                "center": {"kind": "panel", "name": "ExchangeBooks"}, "exchange_books": "bars"
            }),
        )])
    };
    let center = json!({"kind": "tabs", "panels": ["Orders", "ExchangeBooks"]});
    let mut dock = json!({"center": center});
    let remember = |state: &mut PresetState, dock| {
        state.remember("A", &id, Sections::from([("manual_dock".into(), dock)]));
    };
    remember(&mut state, dock.clone());
    let plan = state.switch_plan("A", PresetMode::Manual, &id, Sections::new(), factory);
    assert_eq!(plan["manual_dock"]["center"], center);
    assert_eq!(plan["manual_dock"]["exchange_books"], "bars");
    assert_eq!(state.resolved("A", &id, factory), plan);
    dock["exchange_books"] = json!("ladder");
    remember(&mut state, dock);
    assert_eq!(
        state.resolved("A", &id, factory)["manual_dock"]["exchange_books"],
        "ladder"
    );
    remember(&mut state, json!({"center": {"kind": "empty"}}));
    assert!(
        state.resolved("A", &id, factory)["manual_dock"]
            .get("exchange_books")
            .is_none()
    );
}

/// Auto rail edits travel with the preset and use the same bounds as workspace preferences.
#[test]
fn auto_rail_width_round_trips_only_in_auto() {
    for (mode, key, width, valid) in [
        ("auto", "auto_dock", 410., true),
        ("auto", "auto_dock", 51., false),
        ("auto", "auto_dock", 561., false),
        ("manual", "manual_dock", 410., false),
    ] {
        let file = json!({
            "format": 1, "id": "user.a", "name": {"text": "Setup"},
            "mode": mode, "sections": {(key): {"center": {"kind":"panel","name":"Report"}, "rail_width": width}}
        });
        let parsed = parse_preset(&file.to_string());
        assert_eq!(parsed.is_ok(), valid);
        if let Ok(preset) = parsed {
            let dock: PresetTopology =
                serde_json::from_value(preset.sections[key].clone()).expect("dock");
            assert_eq!(dock.auto_rail_width(), 410.);
        }
    }
}

/// Impossible sizes and dangling active tabs must fail before either dock is applied.
#[test]
fn dock_rejects_invalid_height_split_and_active_tab() {
    let empty = json!({"kind": "empty"});
    for center in [
        json!({"kind": "panel", "name": "Report", "fixed_px": 0}),
        json!({"kind": "panel", "name": "Report", "fixed_px": 4001}),
        json!({"kind": "tabs", "panels": ["Report"], "active": "Orders"}),
        json!({"kind": "split", "axis": "vertical", "children": [[empty, 0.6], [empty, 0.6]]}),
    ] {
        for (key, mode) in [("manual_dock", "manual"), ("auto_dock", "auto")] {
            let file = json!({
                "format": 1, "id": "user.a", "name": {"text": "Setup"},
                "mode": mode, "sections": {(key): {"center": center}}
            });
            assert!(matches!(
                parse_preset(&file.to_string()),
                Err(PresetError::InvalidSection { reason, .. }) if reason.contains("invalid dock")
            ));
        }
    }
}

/// Storing pixels would break scaling and ignoring minimums would clip narrow panels.
#[test]
fn dock_fractions_scale_and_respect_panel_minimums() {
    for extent in [800.0, 1600.0] {
        let fraction = frac_from_px(317.0, extent);
        assert!((px_from_frac(fraction, extent, 220.0) - 317.0).abs() <= 1.0);
    }
    assert_eq!(
        px_from_frac(frac_from_px(200.0, 800.0), 1600.0, 220.0),
        400.0
    );
    assert_eq!(px_from_frac(0.1, 800.0, 220.0), 220.0);
    assert_eq!(frac_from_px(42.0, 0.0), 0.0);
    assert_eq!(frac_from_px(900.0, 800.0), 1.0);
    assert_eq!(frac_from_px(-1.0, 800.0), 0.0);
}

/// Filtering only the leaves would leave blank dock space or a dangling active tab.
#[test]
fn missing_panels_collapse_empty_docks_and_single_child_splits() {
    let unknown = PresetNode::Panel {
        name: "Future".into(),
        fixed_px: None,
        bare: false,
    };
    let mut topology = PresetTopology {
        center: PresetNode::Split {
            fixed_px: None,
            axis: Axis::Horizontal,
            children: vec![
                (unknown, Some(0.25)),
                (
                    PresetNode::Tabs {
                        panels: vec!["Report".into(), "Extra".into()],
                        active: Some("Extra".into()),
                    },
                    None,
                ),
            ],
        },
        left: Some((
            PresetNode::Tabs {
                panels: vec!["Unavailable".into()],
                active: None,
            },
            0.2,
        )),
        ..Default::default()
    };
    assert_eq!(
        topology.panel_names(),
        ["Future", "Report", "Extra", "Unavailable"]
    );
    topology.retain_panels(|name| name == "Report");
    assert_eq!(
        topology.center,
        PresetNode::Tabs {
            panels: vec!["Report".into()],
            active: None,
        }
    );
    assert!(topology.left.is_none());
}

/// Seeding built-ins on upgrade would replace the user's live layouts at startup.
#[test]
fn established_groups_keep_personal_workspaces() {
    let groups = ["GROUP_A".to_owned(), "GROUP_B".to_owned()];
    let capture = |group: &str, mode: PresetMode| {
        Sections::from([
            ("mode".into(), json!(mode)),
            ("lite".into(), json!({"cfg": {"on": group == "GROUP_A"}})),
        ])
    };
    let state = init_state(None, ProfileAge::Established, &groups, capture);
    for group in &groups {
        let selection = state.groups.get(group).expect("group initialized");
        assert_eq!(selection.active_manual.0, "mine.manual");
        assert_eq!(state.active_auto.0, "mine.auto");
        let baseline = state.baselines.get(group).expect("frozen layouts");
        assert_eq!(&selection.memory, baseline);
        for mode in [PresetMode::Manual, PresetMode::Auto] {
            assert_eq!(
                baseline.get(&state.active(group, mode)),
                Some(&capture(group, mode))
            );
        }
    }
    assert!(state.profile_memory.is_empty());
    assert!(state.pending_first_apply.is_empty());
}

/// Repeating the first-run seed on reload would overwrite a window's later choices.
#[test]
fn first_run_queues_each_window_only_once() {
    let groups = ["GROUP_A".to_owned(), "GROUP_B".to_owned()];
    let mut state = init_state(None, ProfileAge::FirstRun, &groups, |_, _| {
        panic!("no personal capture on first run")
    });
    for group in &groups {
        assert_eq!(
            state.active(group, PresetMode::Manual).0,
            "builtin.style_moonbot"
        );
        assert_eq!(state.active(group, PresetMode::Auto).0, "builtin.full_auto");
        assert!(state.pending_first_apply.remove(group));
    }
    state.group_mut("GROUP_A").active_manual = PresetId::builtin("arbitrage");
    state.group_mut("GROUP_B").active_manual = PresetId::builtin("scalping");
    let existing = init_state(
        Some(state),
        ProfileAge::FirstRun,
        &["GROUP_A".into(), "GROUP_C".into()],
        |group, _| {
            assert_eq!(group, "GROUP_C");
            Sections::new()
        },
    );
    assert!(existing.pending_first_apply.is_empty());
    assert_eq!(
        existing.active("GROUP_B", PresetMode::Manual).0,
        "builtin.scalping"
    );
    assert_eq!(
        existing.active("GROUP_A", PresetMode::Manual).0,
        "builtin.arbitrage"
    );
    assert_eq!(
        existing.active("GROUP_C", PresetMode::Auto).0,
        "builtin.full_auto"
    );
}

/// Saving under the destination would swap the two presets' edits and defeat reset.
#[test]
fn switching_restores_captured_edits_until_reset() {
    let mut state = PresetState::default();
    let mode = PresetMode::Manual;
    let group = "GROUP_A";
    let a = state.active(group, mode);
    let b = PresetId::builtin("scalping");
    let x = Sections::from([("lite".into(), json!({"cfg": {"size_buttons": 5}}))]);
    let y = Sections::from([("lite".into(), json!({"cfg": {"size_buttons": 2}}))]);
    let defaults = Sections::from([("lite".into(), json!({"cfg": {"size_buttons": 3}}))]);
    let first = state.switch_plan(group, mode, &b, x.clone(), |id| {
        assert_eq!(id, &b);
        defaults.clone()
    });
    assert_eq!(state.group_mut(group).memory.get(&a), Some(&x));
    assert!(!state.group_mut(group).memory.contains_key(&b));
    let with_rows = |mut sections: Sections| {
        sections.insert("bars".into(), json!("derive"));
        sections
    };
    assert_eq!(first, with_rows(defaults.clone()));
    assert_eq!(state.active(group, mode), b);
    assert_eq!(state.active(group, PresetMode::Auto).0, "mine.auto");

    let bytes = serde_json::to_vec(&state).expect("serializable memory keys");
    let mut state: PresetState = serde_json::from_slice(&bytes).expect("restore captured edits");
    let second = state.switch_plan(group, mode, &a, y.clone(), |_| defaults.clone());
    assert_eq!(state.group_mut(group).memory.get(&b), Some(&y));
    assert_eq!(second, with_rows(x));
    assert_eq!(state.active(group, mode), a);

    assert_eq!(
        state.reset(group, &a, |_| defaults.clone()),
        with_rows(defaults)
    );
    let memory = &state.group_mut(group).memory;
    assert!(!memory.contains_key(&a));
    assert_eq!(memory.get(&b), Some(&y));
}

/// Changing Auto in another window must preserve local edits and the shared reset snapshot.
#[test]
fn shared_auto_has_one_selection_and_dock() {
    let mode = PresetMode::Auto;
    let dock = Sections::from([("auto_dock".into(), json!({"center":{"kind":"empty"}}))]);
    let mut state = init_state(
        None,
        ProfileAge::Established,
        &["A".into(), "B".into()],
        |_, m| {
            if m == mode {
                dock.clone()
            } else {
                Sections::new()
            }
        },
    );
    let mine = PresetId::from(MINE_AUTO);
    assert_eq!(state.auto_baselines[&mine], dock);
    assert!(state.groups["A"].memory[&mine].is_empty());
    let edit = Sections::from([(
        "auto_dock".into(),
        json!({"center":{"kind":"panel","name":"Report"}}),
    )]);
    state.switch_plan("A", mode, &mode_default(mode), edit.clone(), |_| {
        Sections::new()
    });
    assert_eq!(state.active("B", mode), mode_default(mode));
    state.switch_plan(
        "A",
        PresetMode::Manual,
        &PresetId::builtin("arbitrage"),
        Sections::new(),
        |_| Sections::new(),
    );
    assert_eq!(state.active("B", PresetMode::Manual).0, MINE_MANUAL);
    let with_defaults = |mut sections: Sections| {
        for key in ["blocks", "auto_blocks"] {
            sections.insert(key.into(), json!({"entries": {}, "shown": []}));
        }
        sections
    };
    let edited = with_defaults(edit);
    assert_eq!(state.resolved("B", &mine, |_| Sections::new()), edited);
    assert_eq!(
        state.reset("B", &mine, |_| Sections::new()),
        with_defaults(dock)
    );
    state.undo_reset(state.reset_generation).expect("undo");
    assert_eq!(state.resolved("B", &mine, |_| Sections::new()), edited);
}

/// A shared visibility edit must not overwrite another window's column order.
#[test]
fn columns_follow_each_window_independently() {
    let mut state = PresetState::default();
    let mode = PresetMode::Manual;
    let a = PresetId::builtin("scalping");
    let b = PresetId::builtin("arbitrage");
    let capture = |column| {
        let table = json!({"visible": [column], "order": [column]});
        Sections::from([("columns".into(), json!({"report": table, "orders": table}))])
    };
    for (group, column) in [("A", "Price"), ("B", "Size")] {
        state.group_mut(group).active_manual = a.clone();
        state.switch_plan(group, mode, &b, capture(column), |_| Sections::new());
    }
    for (group, column) in [("A", "Price"), ("B", "Size")] {
        let plan = state.switch_plan(group, mode, &a, Sections::new(), |_| Sections::new());
        for table in ["report", "orders"] {
            assert_eq!(plan["columns"][table]["order"], json!([column]));
            assert_eq!(plan["columns"][table]["visible"], json!(["Size"]));
        }
    }
}

/// A reset must return the original upgrade snapshot, even after leaving and editing it.
#[test]
fn personal_reset_and_undo_preserve_the_upgrade() {
    let mode = PresetMode::Manual;
    let original = Sections::from([("lite".into(), json!({"cfg": {"on": true}}))]);
    let edit = Sections::from([("lite".into(), json!({"cfg": {"on": false}}))]);
    let mut state = init_state(None, ProfileAge::Established, &["A".into()], |_, _| {
        original.clone()
    });
    let mine = state.active("A", mode);
    let arbitrage = PresetId::builtin("arbitrage");
    let factory = |_: &PresetId| Sections::new();
    assert!(!state.is_edited("A", &arbitrage, factory));
    assert!(!state.is_edited("A", &mine, factory));
    state.switch_plan("A", mode, &arbitrage, edit.clone(), factory);
    assert!(state.is_edited("A", &mine, factory));
    state.switch_plan("A", mode, &mine, original.clone(), factory);
    assert!(state.is_edited("A", &arbitrage, factory));
    let mut target = original.clone();
    target.insert("bars".into(), json!("derive"));
    assert_eq!(state.reset("A", &mine, factory), target);
    assert!(!state.is_edited("A", &mine, factory));
    assert_eq!(
        state.undo_reset(state.reset_generation),
        Some(("A".into(), mine.clone()))
    );
    assert_eq!(state.group_mut("A").memory.get(&mine), Some(&edit));
    assert!(state.undo_reset(state.reset_generation).is_none());
    assert_eq!(state.reset("A", &mine, factory), target);
}

/// Empty captures must not suppress the factory and partial captures must keep its dock.
#[test]
fn only_remembered_keys_override_factory_sections() {
    let mut state = PresetState::default();
    let mode = PresetMode::Manual;
    let a = state.active("A", mode);
    let b = mode_default(mode);
    let defaults = Sections::from([
        ("manual_dock".into(), json!({"center": {"kind": "empty"}})),
        ("lite".into(), json!({"cfg": {"on": false}})),
    ]);
    let factory = |_: &PresetId| defaults.clone();
    let unknown = Sections::from([("future".into(), json!(true))]);
    state.switch_plan("A", mode, &b, unknown, factory);
    assert!(!state.group_mut("A").memory.contains_key(&a));
    let edit = Sections::from([("lite".into(), json!({"cfg": {"on": true}}))]);
    let plan = state.switch_plan("A", mode, &a, edit.clone(), factory);
    let mut expected = defaults.clone();
    expected.insert("blocks".into(), json!({"entries": {}, "shown": []}));
    expected.insert("bars".into(), json!("derive"));
    assert_eq!(plan, expected);
    let partial = state.switch_plan("A", mode, &b, Sections::new(), factory);
    assert_eq!(partial.get("lite"), edit.get("lite"));
    assert_eq!(partial.get("manual_dock"), defaults.get("manual_dock"));
}

/// An invalid or future file must survive attempts to save fallback settings.
#[test]
fn unreadable_state_is_distinct_from_absence_and_protected() {
    let dir = tempfile::tempdir().expect("private config");
    let path = dir.path().join("presets.json");
    assert_eq!(PresetState::load_from(&path), LoadResult::Absent);
    let future = json!({"format": PRESET_FORMAT_VERSION + 1}).to_string();
    for input in ["{", r#"{"format":0}"#, future.as_str()] {
        std::fs::write(&path, input).expect("fixture");
        assert_eq!(PresetState::load_from(&path), LoadResult::Unreadable);
        assert!(toml_io::write_atomic(&path, b"{}", "presets.json").is_err());
        assert_eq!(std::fs::read_to_string(&path).expect("original"), input);
    }
}

/// Legacy visibility and shortcut rules remain effective until this group opts out.
#[test]
fn lite_falls_back_to_the_global_layout_per_group() {
    let mut layout = WindowLayout::default();
    assert!(layout.lite_for("A").is_none());
    layout.lite = Some(LiteCfg {
        on: true,
        ..Default::default()
    });
    layout.lite_by_group.insert("A".into(), LiteCfg::default());
    layout.lite_silence_by_group.insert("A".into(), false);
    let saved = toml::to_string(&layout).expect("layout");
    let restored: WindowLayout = toml::from_str(&saved).expect("restore");
    assert!(restored.lite_for("B").expect("legacy").on);
    assert!(restored.lite_silences("B"));
    assert!(!restored.lite_for("A").expect("override").on);
    assert!(!restored.lite_silences("A"));
}

/// A panel can occupy only one slot, including across side docks.
#[test]
fn phase_one_regression_duplicate_dock_names() {
    let file = json!({"format":1,"id":"user.sample","name":{"text":"Sample"},"mode":"manual",
        "sections":{"manual_dock":{"center":{"kind":"panel","name":"Report"},
        "right":[{"kind":"tabs","panels":["Report"]},0.25]}}});
    assert!(matches!(
        parse_preset(&file.to_string()),
        Err(PresetError::InvalidSection { .. })
    ));
}

/// Values outside the supported button range must never reach the TOML writer.
#[test]
fn phase_one_regression_lite_counts() {
    for (field, count) in [
        ("size_buttons", 0),
        ("sell_buttons", 7),
        ("size_buttons", 1u64 << 63),
    ] {
        let file = json!({"format":1,"id":"user.sample","name":{"text":"Sample"},"mode":"manual",
            "sections":{"lite":{"cfg":{(field):count}}}});
        assert!(matches!(
            parse_preset(&file.to_string()),
            Err(PresetError::InvalidSection { .. })
        ));
    }
}

/// A real group named * must not replace another group's personal settings.
#[test]
fn phase_one_regression_star_group() {
    let mut state = init_state(
        None,
        ProfileAge::Established,
        &["GROUP_A".into(), "*".into()],
        |g, _| {
            Sections::from([(
                "detects".into(),
                json!({"size": if g == "*" { 2 } else { 1 }}),
            )])
        },
    );
    let reset = state.reset("GROUP_A", &MINE_MANUAL.into(), |_| Sections::new());
    assert_eq!(reset["detects"]["size"], 1);
}

/// Shared visibility cannot erase the destination's order when a second group has no memory.
#[test]
fn phase_one_regression_first_visit_orders() {
    let mut state = PresetState::default();
    let id = PresetId::builtin("arbitrage");
    let columns = |visible, order| {
        let table = json!({"visible":[visible],"order":[order]});
        Sections::from([("columns".into(), json!({"orders":table,"report":table}))])
    };
    state.remember("A", &id, columns("Size", "Size"));
    let result = state.resolved("B", &id, |_| columns("Price", "Price"));
    assert_eq!(result, columns("Size", "Price"));
}

/// Old reset messages must expire even when the user returns to the same selection.
#[test]
fn phase_one_regression_stale_reset() {
    let mut state = PresetState::default();
    let id = PresetId::from(MINE_MANUAL);
    state.reset("A", &id, |_| Sections::new());
    for destination in [PresetId::builtin("arbitrage"), id] {
        state.switch_plan(
            "A",
            PresetMode::Manual,
            &destination,
            Sections::new(),
            |_| Sections::new(),
        );
    }
    assert!(state.undo_reset(state.reset_generation).is_none());
}

/// Metadata must survive both local storage and the sanitized export.
#[test]
fn phase_one_regression_description_round_trip() {
    let file = json!({"format":1,"id":"user.sample","name":{"text":"Sample"},"mode":"manual",
        "description":{"text":"Local layout"},"sections":{}});
    let preset = parse_preset(&file.to_string()).expect("valid file");
    for text in [to_json(&preset), to_export_json(&preset)] {
        let decoded: serde_json::Value = serde_json::from_str(&text).expect("serialized");
        assert_eq!(decoded.get("description"), file.get("description"));
    }
}

/// Reserved ids and localization keys belong only to trusted definitions.
#[test]
fn imported_files_cannot_impersonate_builtins() {
    for (id, name) in [
        ("builtin.scalping", json!({"text":"Sample"})),
        ("mine.manual", json!({"text":"Sample"})),
        ("user.", json!({"text":"Sample"})),
        ("user.sample", json!({"key":"presets.name.scalping"})),
    ] {
        let file =
            json!({"format":1,"id":id,"name":name,"mode":"manual","sections":{}}).to_string();
        assert!(parse_local_preset(&file).is_ok());
        assert!(parse_preset(&file).is_err());
    }
}

/// A second reset owns its own notification even without an intervening switch.
#[test]
fn reset_requires_the_current_notification() {
    let mut state = PresetState::default();
    let id = MINE_MANUAL.into();
    state.reset("A", &id, |_| Sections::new());
    let old = state.reset_generation;
    state.reset("A", &id, |_| Sections::new());
    assert!(state.undo_reset(old).is_none());
    assert!(state.undo_reset(state.reset_generation).is_some());
}

/// Built-in descriptions may use a localized key on the trusted path.
#[test]
fn shipped_description_preserves_key() {
    let source = json!({"format":1,"id":"builtin.scalping","name":{"key":"presets.name.scalping"},"description":{"key":"presets.description.scalping"},"mode":"manual","sections":{}});
    let preset = parse_local_preset(&source.to_string()).expect("trusted file");
    for text in [to_json(&preset), to_export_json(&preset)] {
        let saved: serde_json::Value = serde_json::from_str(&text).expect("serialized");
        assert_eq!(saved.get("description"), source.get("description"));
    }
}

/// A Classic recovery guard protects just the first real dock dump, not intervening edits.
#[test]
fn p2_fix_guard_keeps_non_dock_edits_until_an_actual_dump() {
    let group = "GROUP_A";
    let id = PresetId::from(MINE_MANUAL);
    let mut state = PresetState::default();
    let dock = |name: &str| json!({"center":{"kind":"panel","name":name}});
    state.remember(
        group,
        &id,
        Sections::from([("manual_dock".into(), dock("Report"))]),
    );
    state.group_mut(group).skip_manual_capture = true;
    state.remember(
        group,
        &id,
        Sections::from([("lite".into(), json!({"cfg":{"on":true}}))]),
    );
    let entry = &state.groups[group];
    assert!(entry.skip_manual_capture);
    assert_eq!(entry.memory[&id]["lite"]["cfg"]["on"], true);
    state.remember(
        group,
        &id,
        Sections::from([
            ("manual_dock".into(), dock("Orders")),
            ("detects".into(), json!({"width":270})),
        ]),
    );
    let entry = &state.groups[group];
    assert!(!entry.skip_manual_capture);
    assert_eq!(entry.memory[&id]["manual_dock"], dock("Report"));
    assert_eq!(entry.memory[&id]["detects"]["width"], 270);
}

/// A future tab must leave valid siblings usable and remain available to the skip notice.
#[test]
fn p2_fix_unknown_tab_does_not_veto_supported_siblings() {
    let source = json!({"format":1,"id":"user.sample","name":{"text":"Sample"},"mode":"manual","sections":{"chart_tabs":["main","future_tab","add"]}});
    let parsed = parse_preset(&source.to_string()).expect("forward compatible strip");
    assert_eq!(
        parsed.sections["chart_tabs"],
        source["sections"]["chart_tabs"]
    );
    use super::sections::chart_tabs::{TabKind, split};
    let (wanted, skipped) = split(&parsed.sections["chart_tabs"]).expect("valid list");
    assert_eq!(wanted, [TabKind::Main, TabKind::Add]);
    assert_eq!(skipped, ["future_tab"]);
    let exported = parse_preset(&to_export_json(&parsed)).expect("portable strip");
    assert_eq!(exported.sections["chart_tabs"], json!(["main", "add"]));
}
