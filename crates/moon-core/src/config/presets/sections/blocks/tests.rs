//! Public and profile-only choices at the instance boundary.

use super::*;
use crate::config::presets::{parse_local_preset, parse_preset, to_export_json, to_json};
use serde_json::json;

/// A reserved set must leave space for the next local chart created by the reader.
#[test]
fn set_address_cannot_exhaust_the_issuer() {
    let value = json!({"entries":{"ChartTabs":{"settings":{"kind":"chart","tabs":[
        {"id":"set","kind":"custom","coin":"stack","core":"active","set":u32::MAX}
    ]}}}});
    assert!(BLOCKS.validate(&value, PresetMode::Manual).is_err());
}

/// A chart with two independent choices and private workspace identifiers.
fn chart() -> Value {
    json!({"kind":"chart","tabs":[
        {"id":"main","kind":"main","coin":"stack","core":{"uid":987654},"set":876543},
        {"id":"add","kind":"add","coin":"shared","core":"active"}
    ],"shown":"main"})
}

/// Different ids cannot give one block two Main stacks. Separate blocks and
/// the original list of tab kinds remain valid.
#[test]
fn one_main_per_chart_block() {
    let mut file = json!({"format":1,"id":"user.sample","name":{"text":"Sample"},"mode":"manual",
        "sections":{"chart_tabs":["main","add","custom"]}});
    let old = parse_local_preset(&file.to_string()).unwrap();
    assert_eq!(old.sections["chart_tabs"], json!(["main", "add", "custom"]));
    file["format"] = json!(2);
    file["sections"] = json!({"blocks":{"entries":{
        "ChartTabs":{"settings":chart()}, "ChartTabs~copy":{"settings":chart()}
    }}});
    assert!(parse_local_preset(&file.to_string()).is_ok());
    file["sections"]["blocks"]["entries"]["ChartTabs~copy"]["settings"]["tabs"][1]["kind"] =
        json!("main");
    assert!(parse_local_preset(&file.to_string()).is_err());
    assert!(parse_preset(&file.to_string()).is_err());
    file["format"] = json!(1);
    assert!(parse_local_preset(&file.to_string()).is_ok());
}

/// The picker exports a fresh snapshot even for built-ins and unsaved edits.
/// A bad second Main must leave an existing destination byte-for-byte intact.
#[test]
fn export_checks_the_snapshot_before_replacing_a_file() {
    use crate::config::presets::{PresetError, Sections, user};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sample.json");
    let mut block = chart();
    let snapshot = |settings: &Value| {
        let entries = json!({"entries":{"ChartTabs":{"settings":settings}}});
        user::snapshot(
            "Sample",
            PresetMode::Manual,
            Sections::from([("blocks".into(), entries)]),
        )
        .unwrap()
    };
    user::export(&path, &snapshot(&block)).unwrap();
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(
        parse_preset(&saved)
            .unwrap()
            .sections
            .contains_key("blocks")
    );
    block["tabs"][1]["kind"] = json!("main");
    assert!(matches!(user::export(&path, &snapshot(&block)),
        Err(PresetError::InvalidSection { key, .. }) if key == "blocks"));
    assert_eq!(std::fs::read_to_string(path).unwrap(), saved);
}

/// Reject wrong kinds, unknown names, excessive counts and ambiguous selections.
#[test]
fn rejects_bad_entries_before_application() {
    let check = |v: Value| BLOCKS.validate(&v, PresetMode::Manual).is_ok();
    assert!(!check(json!({"entries":{"Orders":{"settings":chart()}}})));
    assert!(!check(json!({"entries":{"ChartTabs~x":{}}})));
    let mut entries = BTreeMap::new();
    for i in 0..64 {
        entries.insert(format!("Log~{i:04}"), json!({}));
    }
    assert!(check(json!({"entries":entries})));
    entries.insert("Log".into(), json!({}));
    assert!(!check(json!({"entries":entries})));
    let mut v = json!({"entries":{"ChartTabs":{"settings":chart()}}});
    assert!(check(v.clone()));
    v["entries"]["ChartTabs"]["settings"]["shown"] = json!("lost");
    assert!(!check(v.clone()));
    v["entries"]["ChartTabs"]["settings"]["shown"] = json!("main");
    v["entries"]["ChartTabs"]["settings"]["tabs"][1]["id"] = json!("main");
    assert!(!check(v.clone()));
    let tabs = (0..17)
        .map(|id| json!({"id":id.to_string(),"kind":"add","core":"active","coin":"stack"}))
        .collect::<Vec<_>>();
    v["entries"]["ChartTabs"]["settings"] = json!({"kind":"chart","tabs":tabs});
    assert!(!check(v));
    assert!(
        AUTO_BLOCKS
            .validate(&json!({}), PresetMode::Manual)
            .is_err()
    );
}

/// Both import and export use the same portable projection, local saves retain UIDs.
#[test]
fn no_local_references_cross_the_wire() {
    let table = json!({"cores":{"uids":[987654,876543]},"columns":{"visible":["side","private"],"order":["private","core"]}});
    let mut orders = table.clone();
    orders["kind"] = json!("table");
    let file = json!({"format":2,"id":"user.sample","name":{"text":"Sample"},"mode":"manual",
    "sections":{"blocks":{"entries":{
        "ChartTabs":{"label":"private","settings":chart()},
        "ExchangeBooks":{"settings":{"kind":"books","coin":"shared","venues":[
            {"venue":{"exchange":"1:0","spot":true},"core":{"uid":987654},"on":true}]}},
        "Orders":{"settings":orders},
        "Report":{"settings":{"kind":"report","table":table,"filters":{"overview_cores":[987654]}}}
    }}}})
    .to_string();
    let local = parse_local_preset(&file).expect("local");
    assert!(to_json(&local).contains("987654"));
    let exported = to_export_json(&local);
    let imported = parse_preset(&file).expect("import");
    assert_eq!(parse_local_preset(&exported).expect("portable"), imported);
    for private in [
        "987654",
        "876543",
        "private",
        "\"label\"",
        "\"set\"",
        "\"uid\"",
    ] {
        assert!(!exported.contains(private), "{private}");
    }
    let entries = &imported.sections["blocks"]["entries"];
    assert_eq!(entries["Orders"]["settings"]["cores"], "all");
    assert_eq!(
        entries["Orders"]["settings"]["columns"]["visible"],
        json!(["side"])
    );
    assert_eq!(
        entries["ChartTabs"]["settings"]["tabs"][0]["core"],
        "active"
    );
    assert_eq!(
        entries["ExchangeBooks"]["settings"]["venues"][0]["core"],
        "active"
    );
}

/// Navigation is neutral. Local entries replace whole shared instances.
#[test]
fn choices_are_local_to_each_instance() {
    let base = json!({"entries":{"ChartTabs":{"settings":chart()}}});
    let mut current =
        json!({"entries":{"ChartTabs":{"settings":chart()},"News":{}},"shown":["News"]});
    current["entries"]["ChartTabs"]["settings"]["shown"] = json!("add");
    assert!(BLOCKS.equivalent(&base, &current));
    current["entries"]["ChartTabs"]["header"] = json!(false);
    assert!(!BLOCKS.equivalent(&base, &current));
    let local: BlocksSection = serde_json::from_value(current).expect("local");
    let shared: BlocksSection = serde_json::from_value(json!({"entries":{
        "ChartTabs":{"header":true},"ChartTabs~copy":{"header":true}
    }}))
    .expect("shared");
    assert_eq!(
        effective(Some(&shared), &local, "ChartTabs").and_then(|e| e.header),
        Some(false)
    );
    assert_eq!(
        effective(Some(&shared), &local, "ChartTabs~copy").and_then(|e| e.header),
        Some(true)
    );
    assert!(effective(None, &local, "ChartTabs~copy").is_none());
}

/// Private strategy queries must never travel with an otherwise portable filter.
#[test]
fn report_mask_stays_on_this_machine() {
    let mut v = json!({"entries":{"Report":{"settings":{"kind":"report","table":{"cores":"all"},
        "filters":{"strategy_name_mask":"private","overview_cores":[42],"show_open":false}}}}});
    BLOCKS.sanitize(&mut v);
    let filters = &v["entries"]["Report"]["settings"]["filters"];
    assert_eq!(filters["show_open"], false);
    assert!(filters["strategy_name_mask"].is_null() && filters["overview_cores"].is_null());
}

/// Block views must reject the same damaged values as their standalone sections.
#[test]
fn nested_views_reject_lossy_decoding() {
    let detects = json!({"entries":{"Detects":{"settings":{"kind":"detects","view":{"size":99}}}}});
    assert!(BLOCKS.validate(&detects, PresetMode::Manual).is_err());
    let mut tab = chart();
    tab["tabs"][0]["view"] = json!({"chart_graphics":{"last_price_line":"broken"}});
    assert!(
        BLOCKS
            .validate(
                &json!({"entries":{"ChartTabs":{"settings":tab}}}),
                PresetMode::Manual
            )
            .is_err()
    );
}

/// A private label alone must not force recipients to upgrade.
#[test]
fn label_only_export_is_legacy() {
    let mut v = json!({"entries":{"News":{"label":"Private"}}});
    BLOCKS.sanitize(&mut v);
    assert_eq!(v["entries"], json!({}));
    assert_eq!(BLOCKS.format(&json!({"entries":{"Log":{}}})), 1);
}

/// The allowlist must not erase a valid column or pass through an arbitrary string.
#[test]
fn table_keys_survive_only_for_their_own_kind() {
    for (name, key) in [
        ("Assets", "qty"),
        ("CoreStatus", "cpu_proc"),
        ("Coins", "vol24"),
        ("Alerts", "figure"),
    ] {
        let mut v = json!({"entries":{(name):{"settings":{"kind":"table","cores":"all",
            "columns":{"order":["private",key],"visible":[key,"private"]}}}}});
        BLOCKS.sanitize(&mut v);
        let columns = &v["entries"][name]["settings"]["columns"];
        assert_eq!(columns["visible"], json!([key]));
        assert_eq!(columns["order"], json!([key]));
    }
}

/// A different selected tab must not make a local copy of shared settings look edited.
#[test]
fn auto_navigation_follows_shared_settings() {
    let shared = json!({"entries":{"ChartTabs":{"settings":chart()}}});
    let mut local = shared.clone();
    local["entries"]["ChartTabs"]["settings"]["shown"] = json!("add");
    assert!(BlocksSection::equivalent_over(
        &json!({}),
        &local,
        Some(&shared)
    ));
    local["entries"]["ChartTabs"]["header"] = json!(false);
    assert!(!BlocksSection::equivalent_over(
        &json!({}),
        &local,
        Some(&shared)
    ));
}

/// Selection and market names are single-line identifiers from bounded collections.
#[test]
fn invalid_selection_and_market_are_rejected() {
    for v in [
        json!({"shown":["Orders~bad"]}),
        json!({"shown":vec!["News";65]}),
        json!({"entries":{"ExchangeBooks":{"settings":{"kind":"books","coin":{"fixed":" "}}}}}),
    ] {
        assert!(BLOCKS.validate(&v, PresetMode::Manual).is_err());
    }
}

/// Optional local identifiers accept explicit absence without admitting unknown keys.
#[test]
fn omitted_local_fields_accept_null() {
    let mut tab = chart();
    tab["tabs"][0]["set"] = Value::Null;
    let v = json!({"entries":{"ChartTabs":{"settings":tab,"label":null}}});
    BLOCKS
        .validate(&v, PresetMode::Manual)
        .expect("optional fields");
    assert!(
        BLOCKS
            .validate(
                &json!({"entries":{"News":{"extra":null}}}),
                PresetMode::Manual
            )
            .is_err()
    );
}

/// The local codec keeps explicit All distinct from inheritance and rejects ambiguous sets.
#[test]
fn tablefix_table_choices_validate_and_travel_without_ids() {
    let make = |ids: Value, real: Value| {
        json!({"entries":{
            "Orders":{"settings":{"kind":"table","cores":{"uids":ids},"real":real}},
            "Report":{"settings":{"kind":"report","table":{"cores":{"uids":ids},"real":real}}}
        }})
    };
    for kind in [json!("real"), json!("emu"), json!("all"), Value::Null] {
        let mut v = make(json!([4, 7]), kind.clone());
        BLOCKS
            .validate(&v, PresetMode::Manual)
            .expect("local choices");
        BLOCKS.sanitize(&mut v);
        for key in ["/entries/Orders/settings", "/entries/Report/settings/table"] {
            let table = v.pointer(key).expect("portable table");
            assert_eq!(table["cores"], "all");
            assert_eq!(table["real"], kind);
        }
    }
    for ids in [
        json!([]),
        json!([4, 4]),
        json!((0..1025).collect::<Vec<_>>()),
    ] {
        assert!(
            BLOCKS
                .validate(&make(ids, json!("all")), PresetMode::Manual)
                .is_err()
        );
    }
    assert!(
        BLOCKS
            .validate(&make(json!([4]), json!("unknown")), PresetMode::Manual)
            .is_err()
    );
}
