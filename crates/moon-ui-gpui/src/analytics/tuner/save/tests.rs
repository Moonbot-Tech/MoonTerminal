//! Confirmation and dispatch of concrete strategy targets.

use super::{inline_current, write_source};
use crate::analytics::tuner::shared::{SaveDialog, SaveTarget};
use moon_core::feed::{
    ConnStatus, FeedMsg, SchemaField, SchemaFieldUi, SchemaKind, SchemaSection, StrategyEditPhase,
    StrategyEditRow, StrategyRow, StrategySchemaModel,
};
use moon_core::session::store::CoreData;
use std::collections::HashMap;

fn live_core(values: Vec<(String, String)>) -> CoreData {
    let mut data = CoreData::new();
    data.apply(FeedMsg::Status(ConnStatus::Ready));
    let fields = [
        ("SellByCustomEMA", ""),
        ("CoinsBlackList", ""),
        ("CoinsWhiteList", ""),
        ("Comment", ""),
        ("MinVolume", "100"),
        ("MaxVolume", "100000"),
        ("WorkingTime", ""),
        ("WorkingWeekTime", ""),
        ("IgnoreTime", "No"),
        ("FundingBefore", "0"),
        ("IgnoreFilters", "Yes"),
    ]
    .map(|(name, default)| SchemaField {
        name: name.into(),
        type_name: "String".into(),
        ui: SchemaFieldUi::Edit,
        picklist: vec![],
        default: Some(default.into()),
    });
    data.apply(FeedMsg::StrategySchema(StrategySchemaModel {
        kinds: vec![SchemaKind {
            ordinal: 1,
            name: "Test".into(),
            sections: vec![SchemaSection {
                title: "Test".into(),
                fields: fields.to_vec(),
            }],
        }],
    }));
    data.apply(FeedMsg::Strategies(vec![StrategyRow {
        id: 101,
        name: "A".into(),
        kind: "Test".into(),
        kind_ordinal: 1,
        folder_path: String::new(),
        checked: false,
        last_edit_ms: 0,
        active: None,
        is_short: false,
        fields: values,
    }]));
    data
}

/// Classic's shared strategy id must keep each core's unedited formula digits on save and copy.
#[test]
fn classic_custom_ema_save_and_copy_keep_each_cores_formula() {
    let targets = [target(101, 11), target(101, 22)];
    let sources = HashMap::from([
        (
            11,
            vec![
                (
                    "SellByCustomEMA".into(),
                    "EMA(5s,1s)>0.2 AND EMA(15s,1s)<-0.5".into(),
                ),
                ("StopLoss".into(), "2".into()),
            ],
        ),
        (
            22,
            vec![
                (
                    "SellByCustomEMA".into(),
                    "EMA(5s,1s)>0.3 AND EMA(15s,1s)<-0.8".into(),
                ),
                ("StopLoss".into(), "3".into()),
            ],
        ),
    ]);
    let edits = vec![("SellByCustomEMA#1".into(), "0.4".into())];
    let expected = moon_core::db::tuner::ticks::params::formula_identity(
        &sources[&11].iter().cloned().collect(),
    )
    .unwrap();
    for (target, expected_formula, stop) in [
        (&targets[0], "EMA(5s,1s)>0.4 AND EMA(15s,1s)<-0.5", "2"),
        (&targets[1], "EMA(5s,1s)>0.4 AND EMA(15s,1s)<-0.8", "3"),
    ] {
        let core = target.core;
        let data = live_core(sources[&core].clone());
        let (_, source) = write_source(Some(&data), target, None).unwrap();
        let changes = super::target_changes(
            &super::formula_source(source, &edits),
            &edits,
            Some(&expected),
        )
        .unwrap();
        assert_eq!(edits[0].0, "SellByCustomEMA#1");
        assert_eq!(
            changes,
            vec![("SellByCustomEMA".into(), expected_formula.into())]
        );
        let copied: HashMap<_, _> = super::copy_target_fields(source, &changes, None)
            .into_iter()
            .collect();
        assert_eq!(copied["SellByCustomEMA"], expected_formula);
        assert_eq!(copied["StopLoss"], stop);
        assert!(!copied.contains_key("SellByCustomEMA#1"));
    }
}

/// Folding a shared draft before choosing its target would overwrite other targets' thresholds.
#[test]
fn changes_of_folds_custom_ema_slots_into_each_targets_formula() {
    let draft = HashMap::from([("SellByCustomEMA#1".into(), "0.4".into())]);
    let edits = crate::analytics::tuner::ticks::state::changes_of(&draft);
    assert_eq!(edits, vec![("SellByCustomEMA#1".into(), "0.4".into())]);
    for (source, expected) in [
        (
            "EMA(5s,1s)>0.2 AND EMA(15s,1s)<-0.5",
            "EMA(5s,1s)>0.4 AND EMA(15s,1s)<-0.5",
        ),
        (
            "EMA(5s,1s)>0.3 AND EMA(15s,1s)<-0.8",
            "EMA(5s,1s)>0.4 AND EMA(15s,1s)<-0.8",
        ),
    ] {
        let own = HashMap::from([("SellByCustomEMA".into(), source.into())]);
        let identity = moon_core::db::tuner::ticks::params::formula_identity(&own);
        let payload = super::target_changes(&own, &edits, identity.as_ref()).expect("valid target");
        assert_eq!(payload, vec![("SellByCustomEMA".into(), expected.into())]);
    }
    assert_eq!(
        draft.get("SellByCustomEMA#1").map(String::as_str),
        Some("0.4")
    );
    assert!(super::target_changes(&HashMap::new(), &edits, None).is_none());
}

/// Slot existence alone must not authorize a draft on changed windows, comparisons or sentinels.
#[test]
fn custom_ema_save_and_copy_refuse_changed_formula_identity() {
    let source = HashMap::from([("SellByCustomEMA".into(), "EMA(5s,1s) > 0.2".into())]);
    let expected = moon_core::db::tuner::ticks::params::formula_identity(&source).unwrap();
    let edits = vec![("SellByCustomEMA#1".into(), "0.4".into())];
    let mut draft = crate::analytics::tuner::ticks::state::TicksState::default();
    draft.capture_formula_identity(Some(expected.clone()));
    draft.set_variant("SellByCustomEMA#1", "0.4".into());
    let targets = [target(101, 11), target(101, 22)];
    for changed in ["EMA(60s,1s) < 0.2", "EMA(60s,1s) > 0.2", "EMA(5s,1s) < 0.2"] {
        let sources = HashMap::from([
            (11, source.clone()),
            (
                22,
                HashMap::from([("SellByCustomEMA".into(), changed.into())]),
            ),
        ]);
        draft.capture_formula_identity(moon_core::db::tuner::ticks::params::formula_identity(
            &sources[&22],
        ));
        assert_eq!(draft.formula_identity.as_ref(), Some(&expected));
        let saved: Option<Vec<_>> = targets
            .iter()
            .map(|target| {
                super::target_changes(
                    &sources[&target.core],
                    &edits,
                    draft.formula_identity.as_ref(),
                )
            })
            .collect();
        assert!(saved.is_none(), "stale save or copy accepted: {changed}");
    }
    let original = HashMap::from([(
        "SellByCustomEMA".into(),
        "EMA(5s,1s)>0.2 AND EMA(15s,1s)>888".into(),
    )]);
    let identity = moon_core::db::tuner::ticks::params::formula_identity(&original).unwrap();
    let changed_mask = HashMap::from([(
        "SellByCustomEMA".into(),
        "EMA(5s,1s)>0.2 AND EMA(15s,1s)>0.3".into(),
    )]);
    assert!(super::target_changes(&changed_mask, &edits, Some(&identity)).is_none());
    assert!(super::target_changes(&source, &edits, None).is_none());
}

/// Restoring shared-only rendering hides edits on a mixed save while confirmation sends them.
#[test]
fn seam_mixed_save_preview_lists_every_targets_exact_rows() {
    let targets = vec![target(101, 11), target(202, 22)];
    let dlg = SaveDialog {
        targets,
        changes: Vec::new(),
        olds: Vec::new(),
        per_target: Some(vec![
            vec![
                ("DropsPriceDelta".into(), "3".into()),
                ("MinVolume".into(), "20".into()),
            ],
            vec![("MinVolume".into(), "20".into())],
        ]),
        per_target_olds: vec![vec![Some("2".into()), None], vec![Some("10".into())]],
        ..Default::default()
    };
    let groups = super::save_preview_groups(&dlg).expect("aligned payload");
    let rows: Vec<_> = groups
        .iter()
        .flat_map(|group| {
            group
                .changes
                .iter()
                .enumerate()
                .map(move |(i, (key, value))| {
                    (
                        group.name,
                        key.as_str(),
                        group.olds.get(i).and_then(Option::as_deref),
                        value.as_str(),
                    )
                })
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            (Some("strategy-101"), "DropsPriceDelta", Some("2"), "3"),
            (Some("strategy-101"), "MinVolume", None, "20"),
            (Some("strategy-202"), "MinVolume", Some("10"), "20"),
        ]
    );
    let mut malformed = dlg;
    malformed
        .per_target
        .as_mut()
        .expect("individual edits")
        .pop();
    assert!(super::save_preview_groups(&malformed).is_none());
}

/// Build one concrete Save target without involving Analytics UI state.
fn target(sid: i64, core: u64) -> SaveTarget {
    SaveTarget {
        sid,
        core,
        name: format!("strategy-{sid}"),
    }
}

#[test]
fn check_every_address_against_its_own_core_before_any_dispatch() {
    let a = live_core(vec![]);
    let mut b = CoreData::new();
    let targets = [target(101, 11), target(101, 22)];
    let plan = |b: &CoreData, allowed: Option<&[u64]>| {
        targets
            .iter()
            .zip([&a, b])
            .map(|(target, data)| write_source(Some(data), target, allowed).map(|_| target.core))
            .collect::<Result<Vec<_>, _>>()
    };
    assert_eq!(plan(&b, None), Err("analytics.purge.gate_offline"));
    b.apply(FeedMsg::Status(ConnStatus::Ready));
    assert_eq!(plan(&b, None), Err("strat.tree_empty_loading"));
    b.apply(FeedMsg::Strategies(a.strategies.clone()));
    assert_eq!(plan(&b, None), Err("strat.no_schema"));
    b.apply(FeedMsg::StrategySchema(a.schema.clone().unwrap()));
    assert_eq!(
        plan(&b, Some(&[11])),
        Err("analytics.purge.gate_out_of_workspace")
    );
    assert_eq!(plan(&b, Some(&[11, 22])), Ok(vec![11, 22]));
    b.apply(FeedMsg::Strategies(vec![]));
    assert_eq!(plan(&b, None), Err("analytics.write_missing"));
}

#[test]
fn a_new_client_must_publish_its_own_lists_even_after_ready() {
    let mut data = live_core(vec![("CoinsBlackList".into(), "ETH".into())]);
    let target = target(101, 11);
    let list = |data: &CoreData| {
        write_source(Some(data), &target, None)
            .ok()
            .and_then(|(_, source)| source.text("CoinsBlackList").map(str::to_owned))
    };
    data.strategy_edits.push(StrategyEditRow {
        id: 101,
        phase: StrategyEditPhase::Pending,
        submitted_at_ms: 0,
        fields: vec![("CoinsBlackList".into(), "ETH,XRP".into())],
    });
    data.apply(FeedMsg::Status(ConnStatus::Stage("reconnecting".into())));
    data.apply(FeedMsg::Status(ConnStatus::Ready));
    assert_eq!(list(&data).as_deref(), Some("ETH,XRP"));

    data.apply(FeedMsg::Status(ConnStatus::Connecting));
    data.apply(FeedMsg::Status(ConnStatus::Ready));
    assert_eq!(list(&data), None);
    assert_eq!(data.strategies.len(), 1);
    assert!(data.strategy_edits.is_empty());
    let fresh = live_core(vec![("CoinsBlackList".into(), "ETH,SOL".into())]);
    data.apply(FeedMsg::Strategies(fresh.strategies.clone()));
    assert_eq!(list(&data), None, "retained schema");
    data.apply(FeedMsg::StrategySchema(fresh.schema.unwrap()));
    assert_eq!(list(&data).as_deref(), Some("ETH,SOL"));

    data.apply(FeedMsg::CoreProcessRestarted);
    assert_eq!(list(&data), None);
    let mut retained = fresh.strategies.clone();
    retained[0].name = "partial".into();
    data.apply(FeedMsg::StrategiesRetained(retained));
    assert_eq!(data.strategies[0].name, "partial");
    assert_eq!(list(&data), None);
    data.apply(FeedMsg::Strategies(fresh.strategies));
    assert_eq!(list(&data).as_deref(), Some("ETH,SOL"));
}

#[test]
fn losing_the_last_other_coin_needs_an_explicit_clear_on_this_target() {
    use crate::analytics::tuner::coins::state::PendingDelta;
    let delta = PendingDelta {
        removed_wl: vec!["BTC".into()],
        ..Default::default()
    };
    let apply = |coins: &str, previewed| {
        let data = live_core(vec![("CoinsWhiteList".into(), coins.into())]);
        let (_, source) = write_source(Some(&data), &target(101, 11), None).unwrap();
        delta.apply_to(source, None, previewed)
    };
    assert_eq!(apply("BTC,ETH", None).unwrap()[0].1, "ETH");
    assert!(apply("BTC", Some(&[])).is_none());
    let black = ["CoinsBlackList".to_string()];
    let white = ["CoinsWhiteList".to_string()];
    assert!(apply("BTC", Some(&black)).is_none());
    assert_eq!(apply("BTC", Some(&white)).unwrap()[0].1, "");
    assert_eq!(apply("BTC,SOL", Some(&[])).unwrap()[0].1, "SOL");
}

#[test]
fn latest_coin_list_and_pending_comment_survive_confirmation_and_copy() {
    use crate::analytics::tuner::coins::state::PendingDelta;
    let mut data = live_core(vec![
        ("CoinsBlackList".into(), "ETH".into()),
        ("Comment".into(), "first".into()),
    ]);
    let target = target(101, 11);
    let delta = PendingDelta {
        added_bl: vec!["BTC".into()],
        removed_bl: vec!["ETH".into()],
        ..Default::default()
    };
    let (_, source) = write_source(Some(&data), &target, None).unwrap();
    assert_eq!(delta.apply_to(source, None, None).unwrap()[0].1, "BTC");
    let card = moon_core::db::tuner::StratFilters::from_live(source);
    assert_eq!(card.bounds["dvol"], (Some(100.), Some(100000.)));
    assert!(card.factory.contains("dvol"));
    data.strategy_edits.push(StrategyEditRow {
        id: 101,
        submitted_at_ms: 1,
        phase: StrategyEditPhase::Pending,
        fields: vec![
            ("CoinsBlackList".into(), "ETH,SOL_0626".into()),
            ("Comment".into(), "latest".into()),
        ],
    });
    let (_, source) = write_source(Some(&data), &target, None).unwrap();
    let edits = delta.apply_to(source, None, None).unwrap();
    assert_eq!(edits, [("CoinsBlackList".into(), "BTC,SOL_0626".into())]);
    let copied: HashMap<_, _> = super::copy_target_fields(source, &edits, None)
        .into_iter()
        .collect();
    assert_eq!(copied["Comment"], "latest");
    assert_eq!(copied["CoinsBlackList"], "BTC,SOL_0626");

    data.strategy_edits[0].phase = StrategyEditPhase::TimedOut;
    let (_, source) = write_source(Some(&data), &target, None).unwrap();
    assert_eq!(delta.apply_to(source, None, None).unwrap(), edits);
    let latest = "ETH,SOL_0626,XRP";
    let copied: HashMap<_, _> = super::copy_target_fields(source, &[], Some(latest))
        .into_iter()
        .collect();
    assert_eq!(copied["Comment"], "latest");
    assert_eq!(copied["CoinsBlackList"], latest);
    let edits = delta.apply_to(source, Some(latest), None).unwrap();
    let copied: HashMap<_, _> = super::copy_target_fields(source, &edits, Some(latest))
        .into_iter()
        .collect();
    assert_eq!(copied["CoinsBlackList"], "BTC,SOL_0626,XRP");
}

#[test]
fn a_weekday_edit_keeps_each_live_daily_window_and_wakes_stored_limits() {
    use crate::analytics::tuner::{filter::wake, time::state::TimeTunerState};
    let _locale = crate::test_locale::force("en");
    let mut grid = TimeTunerState::load();
    grid.bounds[0][0] = ("1".into(), "5".into());
    grid.ign_filters_cur = true;
    grid.ignore_cur = true;
    let changes = grid.changes();
    assert!(!changes.iter().any(|(key, _)| key == "WorkingTime"));
    for (core, window) in [(11, "10:00-11:00"), (22, "5-10")] {
        let data = live_core(vec![
            ("WorkingTime".into(), window.into()),
            ("IgnoreTime".into(), "YES".into()),
            ("FundingBefore".into(), "60".into()),
        ]);
        let (_, source) = write_source(Some(&data), &target(101, core), None).unwrap();
        let card = moon_core::db::tuner::StratFilters::from_live(source);
        assert_eq!(
            grid.retained_windows(source, &changes),
            [format!("WorkingTime={window}")]
        );
        let warnings = wake::warnings(&card, &changes, false).join(" ");
        assert!(warnings.contains("MaxVolume"));
        assert!(warnings.contains("FundingBefore = 60"));
        for remaining in ["IgnoreFilters", "IgnoreTime"] {
            let partial = changes
                .iter()
                .filter(|(name, _)| name != remaining)
                .cloned()
                .collect::<Vec<_>>();
            assert!(
                !wake::warnings(&card, &partial, false)
                    .join(" ")
                    .contains("FundingBefore")
            );
        }
        assert_eq!(wake::warnings(&card, &changes, true).len(), 1);
        assert!(grid.retained_windows(source, &[]).is_empty());
    }
}

#[test]
fn inline_confirmation_checks_the_whole_selection_and_variant() {
    let mut draft = crate::analytics::tuner::ticks::state::TicksState::default();
    draft.set_variant("StopLoss", "1.7".into());
    let write = SaveDialog {
        targets: vec![target(303, 33), target(303, 44)],
        changes: draft.variant_changes(),
        ..Default::default()
    };
    let current = draft.variant_changes();
    assert!(inline_current(&write, &write.targets, &current));
    assert!(!inline_current(&write, &write.targets[..1], &current));
    assert!(!inline_current(
        &write,
        &[target(303, 33), target(304, 44)],
        &current
    ));
    draft.set_variant("StopLoss", "2.6".into());
    assert!(!inline_current(
        &write,
        &write.targets,
        &draft.variant_changes()
    ));
    assert_eq!(draft.variant_changes(), [("StopLoss".into(), "2.6".into())]);
}
/// The dialog's real backdrop over a control of the page, closed by a click or a key.
struct BackdropProbe {
    focus: gpui::FocusHandle,
    tab: crate::analytics::Tab,
    dialog: Option<()>,
    pressed_under: usize,
}

impl gpui::Render for BackdropProbe {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{InteractiveElement, ParentElement, StatefulInteractiveElement, Styled};
        gpui::div()
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event, _, cx| {
                super::take_on_escape(this.tab, event, &mut this.dialog);
                cx.notify();
            }))
            .child(
                gpui::div()
                    .id("under")
                    .size_full()
                    .on_click(cx.listener(|this, _, _, _| this.pressed_under += 1)),
            )
            .children(self.dialog.map(|()| {
                super::save_backdrop(moon_ui::MoonPalette::active(cx)).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.dialog = None;
                        cx.notify();
                    },
                ))
            }))
    }
}

/// The click that closes the write dialog must not also press what it was drawn over, and Escape
/// closes it too.
#[gpui::test]
fn the_backdrop_click_stays_with_the_dialog(cx: &mut gpui::TestAppContext) {
    let window = cx.open_window(gpui::size(gpui::px(300.), gpui::px(200.)), |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        BackdropProbe {
            focus,
            tab: crate::analytics::Tab::Strategies,
            dialog: Some(()),
            pressed_under: 0,
        }
    });
    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    visual.simulate_frame();
    let at = gpui::point(gpui::px(20.), gpui::px(20.));
    let state = |visual: &mut gpui::VisualTestContext| {
        window
            .update(visual, |probe, _, _| {
                (probe.dialog.is_some(), probe.pressed_under)
            })
            .expect("window")
    };
    visual.simulate_click(at, gpui::Modifiers::none());
    assert_eq!(state(&mut visual), (false, 0));
    visual.simulate_frame();
    visual.simulate_click(at, gpui::Modifiers::none());
    assert_eq!(state(&mut visual), (false, 1), "the control under it works");

    window
        .update(&mut visual, |probe, _, cx| {
            probe.dialog = Some(());
            probe.tab = crate::analytics::Tab::Summary;
            cx.notify();
        })
        .expect("window");
    visual.simulate_frame();
    visual.simulate_keystrokes("a");
    assert!(state(&mut visual).0);
    visual.simulate_keystrokes("escape");
    assert!(state(&mut visual).0, "it is not drawn on another tab");
    window
        .update(&mut visual, |probe, _, _| {
            probe.tab = crate::analytics::Tab::Strategies;
        })
        .expect("window");
    visual.simulate_keystrokes("escape");
    assert!(!state(&mut visual).0);
}
