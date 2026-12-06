//! What a version list shows of a diff.

use super::*;

/// Regression target: returning a changed coin list whole, kilobytes per version.
#[test]
fn a_long_changed_value_is_shown_as_its_size() {
    let list = (0..80)
        .map(|i| format!("COIN{i}"))
        .collect::<Vec<_>>()
        .join(",");
    let raw = json!({"CoinsBlackList":{"old":"A,B","new":list},"StopLoss":{"old":-1.5,"new":-2}})
        .to_string();
    let diff = changed(Some(&raw));
    assert_eq!(diff["StopLoss"], json!({"old":-1.5,"new":-2}));
    assert_eq!(diff["CoinsBlackList"]["old"], "A,B");
    assert_eq!(diff["CoinsBlackList"]["new"]["items"], 80);
    assert!(changed(None).is_null());
    assert!(changed(Some("not json")).is_null());
}

/// A coin list separated by spaces, as MoonBot accepts it (#1448), counts each coin, not one.
#[test]
fn a_space_separated_list_counts_each_coin() {
    let list = (0..60)
        .map(|i| format!("COIN{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let raw = json!({"CoinsBlackList":{"old":"A B","new":format!("ANC GALA {list}")}}).to_string();
    let diff = changed(Some(&raw));
    assert_eq!(diff["CoinsBlackList"]["new"]["items"], 62);
}

/// A long free-text field keeps the comma count it always had: a comment of words with one comma
/// is two items, not a word count (#1448 changed coin lists only).
#[test]
fn a_long_comment_keeps_its_comma_count() {
    let comment = "watch the big green candles before the night session opens on the main venues, and do not chase anything that has already doubled today or tripled this week on thin volume";
    assert!(comment.chars().count() > LONG_VALUE);
    let raw = json!({"Comment":{"old":"x","new":comment}}).to_string();
    let diff = changed(Some(&raw));
    assert_eq!(diff["Comment"]["new"]["items"], 2);
}

/// A high-bit strategy id and an observation boundary must not become fill-time attribution.
#[test]
fn at_time_values_keep_observation_boundaries_and_missing_coverage() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE strategy_versions(core_uid INTEGER,strategy_id INTEGER,valid_from INTEGER,valid_to INTEGER,raw_json TEXT);").unwrap();
    conn.execute(
        "INSERT INTO strategy_versions VALUES(79,-1,100,200,?1)",
        [json!({"PumpVolEMA":2,"PumpVolPerSec":"18446744073709551615"}).to_string()],
    )
    .unwrap();
    let answer = archive_observation(
        at_instant(
            &conn,
            79,
            -1,
            150,
            &["pumpvolema".into(), "EmulatorMode".into()],
            Some(100),
        )
        .unwrap(),
    );
    assert_eq!(answer["time_basis"], "archive_observation");
    assert!(
        answer["time_semantics"]
            .as_str()
            .unwrap()
            .contains("do not prove effective settings")
    );
    assert_eq!(answer["valid_from_ms"], 100);
    assert_eq!(answer["valid_to_ms"], 200);
    assert_eq!(answer["fields"], json!({"PumpVolEMA":2}));
    assert_eq!(answer["absent_fields"], json!(["EmulatorMode"]));
    assert_eq!(
        answer["field_value_origins"],
        json!({"PumpVolEMA":"unknown","EmulatorMode":"unknown"})
    );
    let after_closed_interval =
        archive_observation(at_instant(&conn, 79, -1, 250, &[], Some(100)).unwrap());
    assert_eq!(
        after_closed_interval["valid_to_ms"], 200,
        "preserve the latest-observation archive algorithm"
    );
    assert_eq!(after_closed_interval["fields"]["PumpVolEMA"], 2);
    assert!(
        after_closed_interval["time_semantics"]
            .as_str()
            .unwrap()
            .contains("interval may already have ended")
    );
    let earlier = archive_observation(at_instant(&conn, 79, -1, 99, &[], Some(100)).unwrap());
    assert!(earlier["version"].is_null());
    assert_eq!(earlier["history_since_ms"], 100);
    assert_eq!(earlier["time_basis"], "archive_observation");
}

#[test]
fn captured_origins_do_not_turn_defaults_into_saved_values() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE strategy_versions(core_uid INTEGER,strategy_id INTEGER,valid_from INTEGER,valid_to INTEGER,raw_json TEXT);").unwrap();
    let mut raw = json!({"SellPrice":2.5,"StopLoss":-5,"MissingDefault":null,"__vendor":{"x":1}});
    raw[crate::strat_db::SAVED_FIELDS_KEY] = json!(["SellPrice"]);
    conn.execute(
        "INSERT INTO strategy_versions VALUES(79,4,100,NULL,?1)",
        [raw.to_string()],
    )
    .unwrap();
    let answer = at_instant(&conn, 79, 4, 101, &[], Some(100)).unwrap();
    assert_eq!(
        answer["fields"],
        json!({"SellPrice":2.5,"StopLoss":-5,"MissingDefault":null})
    );
    assert_eq!(
        answer["field_value_origins"],
        json!({
            "SellPrice":"saved_core_snapshot","StopLoss":"schema_default_candidate","MissingDefault":"unknown"
        })
    );
    let selected = at_instant(
        &conn,
        79,
        4,
        101,
        &["stoploss".into(), "Missing".into()],
        Some(100),
    )
    .unwrap();
    assert_eq!(selected["fields"], json!({"StopLoss":-5}));
    assert_eq!(
        selected["field_value_origins"],
        json!({"StopLoss":"schema_default_candidate","Missing":"unknown"})
    );
}

/// A disconnected observer can recover the pre-edit stop from the core; an uncovered entry cannot.
#[test]
fn core_edits_resolve_changes_on_both_sides_of_entry() {
    use moonproto::{MoonTime, StrategyHistory, StrategyHistoryChange, StrategyHistoryEdit};
    let time = MoonTime::from_unix_millis;
    let edit = |id, at, old: &str, new: &str| StrategyHistoryEdit {
        id,
        at: time(at),
        client_id: u64::MAX,
        changes: vec![StrategyHistoryChange {
            field: "StopLoss".into(),
            old: old.into(),
            new: new.into(),
        }],
    };
    let history = StrategyHistory {
        strategy_id: 1,
        from: time(0),
        until: time(100),
        since: time(20),
        // The journal orders edit IDs, even when the core's wall clock goes backwards.
        edits: vec![
            edit(1, 70, "-1", "-2"),
            edit(2, 60, "-2", "-3"),
            edit(3, 60, "-3", "-4"),
            edit(4, 65, "-4", "-5"),
            edit(5, 61, "-5", "-6"),
        ],
    };
    let mut args = super::CoreInterval {
        core: "7".into(),
        strategy_id: "1".into(),
        from_ms: 0,
        to_ms: 100,
        at_ms: Some(40),
        fields: vec!["StopLoss".into(), "Size".into()],
        offset: 1,
    };
    let answer = super::core_edits(&args, &history);
    assert_eq!(answer["field_edit_evidence"]["StopLoss"]["value"], "-2");
    assert_eq!(
        answer["field_edit_evidence"]["StopLoss"]["relation"],
        "after"
    );
    assert_eq!(answer["field_edit_evidence"]["StopLoss"]["edit_ms"], 60);
    assert_eq!(answer["field_edit_evidence"]["StopLoss"]["edit_id"], "2");
    assert_eq!(answer["unknown_fields"], serde_json::json!(["Size"]));
    assert_eq!(answer["changes"][0]["client_id"], u64::MAX.to_string());
    let ordered_ids: Vec<_> = answer["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|change| change["edit_id"].as_str().unwrap())
        .collect();
    assert_eq!(ordered_ids, ["2", "3", "4", "5"]);
    args.at_ms = Some(60);
    let tied = super::core_edits(&args, &history);
    assert_eq!(
        tied["field_edit_evidence"]["StopLoss"],
        json!({"value":"-4","edit_id":"3","edit_ms":60,"relation":"at_or_before"})
    );
    let meaning = tied["meaning"].as_str().unwrap();
    assert!(meaning.contains("trade timestamp"));
    assert!(meaning.contains("cannot establish their relative order"));
    args.at_ms = Some(67);
    assert_eq!(
        super::core_edits(&args, &history)["field_edit_evidence"]["StopLoss"],
        json!({"value":"-5","edit_id":"4","edit_ms":65,"relation":"at_or_before"})
    );
    args.at_ms = Some(19);
    let uncovered = super::core_edits(&args, &history);
    assert_eq!(uncovered["field_edit_evidence"], json!({}));
    assert_eq!(uncovered["history_since_ms"], 20);
    assert_eq!(uncovered["partial_coverage"], true);
    assert_eq!(uncovered["unknown_fields"], json!(["StopLoss", "Size"]));
}

#[test]
fn core_edit_page_preserves_scope_fields_and_same_time_edit_order() {
    use moonproto::{MoonTime, StrategyHistory, StrategyHistoryChange, StrategyHistoryEdit};
    let fields =
        serde_json::json!({"core":"9","strategy_id":"99","from_ms":1,"to_ms":100,"fields":["k"]});
    let args = serde_json::from_value(fields.clone()).unwrap();
    let time = MoonTime::from_unix_millis;
    let history = StrategyHistory {
        strategy_id: 99,
        from: time(1),
        until: time(100),
        since: time(1),
        edits: (0..51)
            .map(|id| StrategyHistoryEdit {
                id,
                at: time(20),
                client_id: 0,
                changes: vec![StrategyHistoryChange {
                    field: "K".into(),
                    old: "previous".into(),
                    new: id.to_string(),
                }],
            })
            .collect(),
    };
    let page = super::core_edits(&args, &history);
    assert_eq!(page["changes"].as_array().unwrap().len(), 50);
    let mut absent_fields = fields.clone();
    absent_fields["fields"] = json!(["Missing"]);
    let absent = super::core_edits(&serde_json::from_value(absent_fields).unwrap(), &history);
    assert_eq!(absent["changes"], json!([]));
    for interval in [&page, &absent] {
        for key in [
            "at_ms",
            "field_edit_evidence",
            "field_edit_evidence_omitted",
            "unknown_fields",
        ] {
            assert!(interval.get(key).is_none(), "{key}: {interval}");
        }
    }
    let mut expected = fields;
    expected["offset"] = serde_json::json!(50);
    assert_eq!(page["next_page"]["arguments"], expected);
    let tail = super::core_edits(&serde_json::from_value(expected).unwrap(), &history);
    assert_eq!(tail["changes"][0]["edit_id"], "50");
    assert_eq!(tail["has_more"], false);
}
