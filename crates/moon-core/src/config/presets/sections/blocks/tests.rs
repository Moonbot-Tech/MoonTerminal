//! Public and profile-only choices at the instance boundary.

use super::*;
use crate::config::presets::{parse_local_preset, parse_preset, to_export_json, to_json};
use serde_json::json;

/// A chart with two independent choices and private workspace identifiers.
fn chart() -> Value {
    json!({"kind":"chart","tabs":[
        {"id":"main","kind":"main","coin":"stack","core":{"uid":987654},"set":876543},
        {"id":"add","kind":"add","coin":"shared","core":"active"}
    ],"shown":"main"})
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
    let table = json!({"cores":{"uid":987654},"columns":{"visible":["side","private"],"order":["private","core"]}});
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
