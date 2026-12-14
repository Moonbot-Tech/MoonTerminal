use super::*;
use crate::feed::types::{SchemaFieldUi, SchemaKind, SchemaSection};

fn row(id: u64, kind: &str, fields: &[(&str, &str)]) -> StrategyRow {
    StrategyRow {
        id,
        name: format!("s{id}"),
        kind: kind.to_string(),
        kind_ordinal: 0,
        folder_path: String::new(),
        checked: true,
        last_edit_ms: 0,
        active: None,
        is_short: false,
        fields: fields
            .iter()
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .collect(),
    }
}

fn off(mut r: StrategyRow) -> StrategyRow {
    r.checked = false;
    r
}

fn field(name: &str, type_name: &str, default: Option<&str>) -> SchemaField {
    SchemaField {
        name: name.to_string(),
        type_name: type_name.to_string(),
        ui: SchemaFieldUi::Edit,
        picklist: Vec::new(),
        default: default.map(str::to_string),
    }
}

/// One kind with every trigger field; `with_key: false` drops `TriggerKey`, as MoonShot does.
fn kind(ordinal: u8, name: &str, with_key: bool) -> SchemaKind {
    let fields = TRIGGER_FIELDS
        .iter()
        .filter(|f| with_key || **f != "TriggerKey")
        .map(|f| match *f {
            "TriggerSeconds" => field(f, "Int32", Some("60")),
            "TriggerSecondsBL" => field(f, "Int32", Some("0")),
            "ActiveTrigger" | "TriggerAllMarkets" | "ClearTriggersBelow" | "ClearTriggersAbove"
            | "TriggerByAllKeys" | "CancelByTriggerBL" => field(f, "Bool", Some("NO")),
            "TriggerKey" | "TriggerKeyBuy" | "TriggerKeyProfit" | "TriggerKeyLoss" => {
                field(f, "Int32", Some("0"))
            }
            _ => field(f, "String", None),
        })
        .collect();
    SchemaKind {
        ordinal,
        name: name.to_string(),
        sections: vec![SchemaSection {
            title: "Triggers Master / Slave".to_string(),
            fields,
        }],
    }
}

fn kinds(issues: &[Issue]) -> Vec<IssueKind> {
    issues.iter().map(|i| i.kind.clone()).collect()
}

#[test]
fn a_setter_and_a_listener_make_a_live_key() {
    let map = CoreKeys::build(
        &[
            row(1, "Pump", &[("TriggerKey", "10")]),
            row(2, "Hook", &[("TriggerByKey", "10=30")]),
        ],
        None,
    );
    let use_ = &map.keys[&10];
    assert_eq!(use_.setters, vec![(1, SetVia::Signal)]);
    assert_eq!(use_.starters, vec![(2, 30)]);
    assert!(!map.key_dead(10));
    assert!(map.issues.is_empty(), "{:?}", map.issues);
}

#[test]
fn trigger_seconds_defaults_to_sixty_and_a_zero_time_falls_back_to_it() {
    // MoonDoc: `90=0` does not turn key 90 off; the common time applies.
    let map = CoreKeys::build(
        &[
            row(1, "Pump", &[("TriggerKey", "90")]),
            row(2, "Hook", &[("TriggerByKey", "90=0")]),
        ],
        None,
    );
    let s = &map.strategies[&2];
    assert_eq!(s.starts, vec![StartKey { key: 90, secs: 60 }]);
    assert!(s.runs());
}

#[test]
fn list_times_take_k_and_m_suffixes_and_ignore_decimals() {
    let tokens = parse_list("3=16k 4=2m 5=1.5k 6=abc 7").expect("valid keys");
    let secs: Vec<Option<u32>> = tokens.iter().map(|t| t.secs).collect();
    assert_eq!(secs, vec![Some(16_000), Some(2_000_000), None, None, None]);
    assert!(parse_list("1 x 3").is_none());
}

#[test]
fn a_non_numeric_key_blocks_the_strategy_but_not_in_clear_trigger_keys() {
    let map = CoreKeys::build(
        &[
            row(1, "Hook", &[("TriggerKeysBL", "5 abc")]),
            row(2, "Hook", &[("ClearTriggerKeys", "7 x")]),
        ],
        None,
    );
    assert_eq!(
        map.strategies[&1].idle,
        Some(IdleReason::Blocked(ListField::TriggerKeysBL))
    );
    assert!(map.strategies[&2].idle.is_none());
    assert!(kinds(&map.issues).contains(&IssueKind::WrongList(ListField::ClearTriggerKeys)));
}

#[test]
fn a_time_in_sell_by_trigger_bl_is_a_syntax_error() {
    let map = CoreKeys::build(
        &[row(
            1,
            "Hook",
            &[("TriggerKeysBL", "72=60"), ("SellByTriggerBL", "72=60")],
        )],
        None,
    );
    assert_eq!(
        map.strategies[&1].idle,
        Some(IdleReason::Blocked(ListField::SellByTriggerBL))
    );
}

#[test]
fn sell_needs_the_key_in_the_blacklist() {
    let map = CoreKeys::build(
        &[
            row(1, "Pump", &[("TriggerKey", "71"), ("TriggerKeyLoss", "74")]),
            row(
                2,
                "Drop",
                &[("TriggerKeysBL", "71=600"), ("SellByTriggerBL", "71 74")],
            ),
        ],
        None,
    );
    let issues = kinds(&map.issues);
    assert!(issues.contains(&IssueKind::SellNotInBlacklist { key: 74 }));
    assert!(!issues.contains(&IssueKind::SellNotInBlacklist { key: 71 }));
    let blocks = &map.strategies[&2].blocks;
    assert!(blocks[0].sell);
}

#[test]
fn a_blacklist_key_with_zero_lifetime_is_flagged_and_its_line_is_dead() {
    // TriggerSecondsBL defaults to 0, so a bare blacklist key does nothing.
    let map = CoreKeys::build(
        &[
            row(1, "Pump", &[("TriggerKey", "5")]),
            row(2, "Hook", &[("TriggerKeysBL", "5")]),
        ],
        None,
    );
    assert!(kinds(&map.issues).contains(&IssueKind::ZeroBlockWindow { key: 5 }));
    assert!(map.key_dead(5));
}

#[test]
fn nobody_sets_and_nobody_listens_are_key_level_remarks() {
    let map = CoreKeys::build(
        &[
            row(1, "Shot", &[("TriggerByKey", "100")]),
            row(2, "Pump", &[("TriggerKey", "33")]),
        ],
        None,
    );
    let issues = kinds(&map.issues);
    assert!(issues.contains(&IssueKind::NoSetter { key: 100 }));
    assert!(issues.contains(&IssueKind::NoListener { key: 33 }));
    // Key-level remarks belong to every strategy touching the key.
    assert_eq!(map.issues_of(1).count(), 1);
    assert_eq!(map.issues_of(2).count(), 1);
    assert_eq!(
        map.strategies[&1].idle,
        Some(IdleReason::Unfed {
            all_keys: false,
            misses: vec![(100, MissReason::NoSetter)]
        })
    );
}

#[test]
fn news_keys_are_never_free_and_never_orphaned() {
    let map = CoreKeys::build(&[row(1, "Pump", &[("TriggerByKey", "201=300")])], None);
    assert!(map.issues.is_empty(), "{:?}", map.issues);
    assert!(map.strategies[&1].runs());
    assert!(!map.free.contains(&201));
    assert!(!map.free.contains(&202));
    assert_eq!(map.free.len(), 200);
    assert_eq!(map.free_runs(), vec![(1, 200)]);
}

#[test]
fn free_numbers_skip_every_used_key() {
    let map = CoreKeys::build(
        &[
            row(1, "Pump", &[("TriggerKey", "2")]),
            row(
                2,
                "Hook",
                &[("TriggerByKey", "2 4"), ("ClearTriggerKeys", "5")],
            ),
        ],
        None,
    );
    assert_eq!(&map.free_runs()[..2], &[(1, 1), (3, 3)]);
    assert_eq!(map.free_runs()[2], (6, 200));
}

#[test]
fn a_stopped_master_leaves_its_listeners_idle_through_the_chain() {
    let map = CoreKeys::build(
        &[
            off(row(1, "Pump", &[("TriggerKey", "10")])),
            row(2, "Hook", &[("TriggerByKey", "10"), ("TriggerKey", "20")]),
            row(3, "Drop", &[("TriggerByKey", "20")]),
        ],
        None,
    );
    assert!(
        map.strategies[&1].idle.is_none(),
        "an off strategy is off, not idle"
    );
    assert_eq!(
        map.strategies[&2].idle,
        Some(IdleReason::Unfed {
            all_keys: false,
            misses: vec![(10, MissReason::SettersIdle(vec![1]))]
        })
    );
    assert!(map.strategies[&3].idle.is_some());
    assert!(map.key_dead(10));
    assert!(map.key_dead(20));
    let sum = map.summary();
    assert_eq!((sum.off, sum.idle), (1, 2));
}

#[test]
fn a_ring_of_listeners_without_a_running_setter_stays_idle() {
    let map = CoreKeys::build(
        &[
            row(1, "Hook", &[("TriggerByKey", "1"), ("TriggerKey", "2")]),
            row(2, "Hook", &[("TriggerByKey", "2"), ("TriggerKey", "1")]),
        ],
        None,
    );
    assert!(map.strategies[&1].idle.is_some());
    assert!(map.strategies[&2].idle.is_some());
}

#[test]
fn all_keys_needs_every_start_key_fed() {
    let map = CoreKeys::build(
        &[
            row(1, "Pump", &[("TriggerKey", "40")]),
            row(
                2,
                "Shot",
                &[("TriggerByKey", "40 41"), ("TriggerByAllKeys", "YES")],
            ),
        ],
        None,
    );
    assert_eq!(
        map.strategies[&2].idle,
        Some(IdleReason::Unfed {
            all_keys: true,
            misses: vec![(41, MissReason::NoSetter)]
        })
    );
}

#[test]
fn moonshot_holds_its_buy_key_and_has_no_trigger_key() {
    let schema = StrategySchemaModel {
        kinds: vec![kind(0, "MoonShot", false)],
    };
    let map = CoreKeys::build(
        &[row(
            1,
            "MoonShot",
            &[
                ("TriggerKey", "9"),
                ("TriggerKeyBuy", "11"),
                ("ActiveTrigger", "YES"),
            ],
        )],
        Some(&schema),
    );
    let s = &map.strategies[&1];
    // A stray TriggerKey the kind does not have is ignored.
    assert_eq!(
        s.sets,
        vec![SetKey {
            key: 11,
            via: SetVia::Buy
        }]
    );
    assert!(!kinds(&map.issues).contains(&IssueKind::ActiveWithoutKey));
}

#[test]
fn active_trigger_without_its_key_is_a_remark() {
    let map = CoreKeys::build(
        &[row(
            1,
            "Hook",
            &[("ActiveTrigger", "YES"), ("TriggerKeyProfit", "5")],
        )],
        None,
    );
    assert!(kinds(&map.issues).contains(&IssueKind::ActiveWithoutKey));
}

#[test]
fn a_manual_strategy_lights_trigger_key_only_with_active_trigger() {
    let map = CoreKeys::build(&[row(1, "Manual", &[("TriggerKey", "5")])], None);
    assert!(map.strategies[&1].sets.is_empty());
    assert!(kinds(&map.issues).contains(&IssueKind::ManualKeyNeedsActive));
    let map = CoreKeys::build(
        &[row(
            1,
            "Manual",
            &[("TriggerKey", "5"), ("ActiveTrigger", "YES")],
        )],
        None,
    );
    assert_eq!(map.strategies[&1].sets.len(), 1);
}

#[test]
fn schema_defaults_fill_omitted_fields() {
    // Cores omit fields equal to their defaults; a schema default of 30 must reach the start key.
    let mut k = kind(0, "Hook", true);
    for f in &mut k.sections[0].fields {
        if f.name == "TriggerSeconds" {
            f.default = Some("30".to_string());
        }
    }
    let schema = StrategySchemaModel { kinds: vec![k] };
    let map = CoreKeys::build(&[row(1, "Hook", &[("TriggerByKey", "7")])], Some(&schema));
    assert_eq!(map.strategies[&1].starts[0].secs, 30);
}

#[test]
fn clear_below_and_above_resolve_against_used_keys() {
    let map = CoreKeys::build(
        &[
            row(
                1,
                "Pump",
                &[
                    ("TriggerKey", "73"),
                    ("ClearTriggersBelow", "YES"),
                    ("ClearTriggersAbove", "YES"),
                ],
            ),
            row(2, "Pump", &[("TriggerKey", "70")]),
            row(3, "Hook", &[("TriggerByKey", "70 73 90")]),
        ],
        None,
    );
    assert_eq!(map.keys[&70].wipers, vec![1]);
    assert_eq!(map.keys[&90].wipers, vec![1]);
    assert!(map.keys[&73].wipers.is_empty(), "its own key is not wiped");
}

#[test]
fn out_of_range_keys_are_reported_and_ignored() {
    let map = CoreKeys::build(
        &[row(
            1,
            "Pump",
            &[("TriggerKey", "250"), ("TriggerByKey", "0 300 5")],
        )],
        None,
    );
    let s = &map.strategies[&1];
    assert!(s.sets.is_empty());
    assert_eq!(s.starts.iter().map(|x| x.key).collect::<Vec<_>>(), vec![5]);
    let issues = kinds(&map.issues);
    assert!(issues.contains(&IssueKind::KeyOutOfRange {
        field: "TriggerKey",
        key: 250
    }));
    assert!(issues.contains(&IssueKind::KeyOutOfRange {
        field: "TriggerByKey",
        key: 300
    }));
}

#[test]
fn a_self_blocking_strategy_keeps_its_key_alive() {
    let map = CoreKeys::build(
        &[row(
            1,
            "Hook",
            &[
                ("TriggerKey", "101"),
                ("TriggerKeysBL", "101"),
                ("TriggerSecondsBL", "300"),
            ],
        )],
        None,
    );
    assert!(!map.key_dead(101));
    assert!(map.issues.is_empty(), "{:?}", map.issues);
}

#[test]
fn profit_and_loss_on_one_number_are_two_setters_of_one_key() {
    let map = CoreKeys::build(
        &[
            row(
                1,
                "Manual",
                &[("TriggerKeyProfit", "43"), ("TriggerKeyLoss", "43")],
            ),
            row(2, "Shot", &[("TriggerByKey", "43")]),
        ],
        None,
    );
    assert_eq!(map.keys[&43].setters.len(), 2);
    assert!(!map.key_dead(43));
}

#[test]
fn strategies_without_keys_are_kept_but_not_counted() {
    let map = CoreKeys::build(
        &[
            row(1, "Spread", &[]),
            row(2, "Pump", &[("TriggerKey", "1")]),
        ],
        None,
    );
    assert!(map.strategies.contains_key(&1));
    assert!(!map.strategies[&1].has_keys());
    assert_eq!(map.summary().strategies, 1);
    assert_eq!(map.tracked().map(|s| s.id).collect::<Vec<_>>(), vec![2]);
}

#[test]
fn runs_groups_consecutive_numbers() {
    assert_eq!(runs(&[]), vec![]);
    assert_eq!(runs(&[1, 2, 3, 5, 7, 8]), vec![(1, 3), (5, 5), (7, 8)]);
}

#[test]
fn a_keyless_strategy_blocked_by_a_list_error_is_still_reported() {
    let map = CoreKeys::build(&[row(1, "Hook", &[("TriggerKeysBL", "x")])], None);
    assert!(!map.strategies[&1].has_keys());
    assert_eq!(map.tracked().map(|s| s.id).collect::<Vec<_>>(), vec![1]);
    let sum = map.summary();
    assert_eq!((sum.strategies, sum.idle, sum.issues), (1, 1, 1));
}

#[test]
fn links_join_strategies_into_bundles_and_a_self_link_joins_nothing() {
    let map = CoreKeys::build(
        &[
            row(1, "Pump", &[("TriggerKey", "10")]),
            row(2, "Hook", &[("TriggerByKey", "10"), ("TriggerKey", "20")]),
            row(3, "Drop", &[("TriggerByKey", "20=30")]),
            row(
                4,
                "Hook",
                &[
                    ("TriggerKey", "101"),
                    ("TriggerKeysBL", "101"),
                    ("TriggerSecondsBL", "300"),
                ],
            ),
        ],
        None,
    );
    assert_eq!(
        map.bundles,
        vec![Bundle {
            ids: vec![1, 2, 3],
            keys: vec![10, 20]
        }]
    );
    assert!(map.bundle_of(4).is_none());
    let roles: Vec<(u64, u64, u16, EdgeRole)> = map
        .edges
        .iter()
        .map(|e| (e.from, e.to, e.key, e.role))
        .collect();
    assert_eq!(
        roles,
        vec![
            (1, 2, 10, EdgeRole::Start),
            (2, 3, 20, EdgeRole::Start),
            (4, 4, 101, EdgeRole::Block),
        ]
    );
    assert!(map.edges.iter().all(|e| e.live));
}

#[test]
fn a_sell_listener_is_a_sell_link_and_a_dead_end_makes_the_link_dead() {
    let map = CoreKeys::build(
        &[
            off(row(1, "Pump", &[("TriggerKey", "72")])),
            row(
                2,
                "Hook",
                &[("TriggerKeysBL", "72=600"), ("SellByTriggerBL", "72")],
            ),
        ],
        None,
    );
    assert_eq!(map.edges.len(), 1);
    assert_eq!(map.edges[0].role, EdgeRole::Sell);
    assert!(!map.edges[0].live);
    assert!(map.key_dead(72));
}
