use super::*;
use moonproto::{StrategyFieldType, StrategyFields, StrategyKind};

#[test]
fn editable_floats_round_trip_through_the_copy_text() {
    for value in [
        FieldValue::Double(0.00012345),
        FieldValue::Single(0.00012345),
    ] {
        let text = fmt_field(&value);
        assert_eq!(text, "0.00012345");
        assert_eq!(
            moon_strategy_ops::fields::fv_from_str(Some(&value), None, &text),
            Some(value)
        );
    }
}

/// `0` in KeepInChart/AddToChart is a MEANING, so garbage has to yield `None` — and with it the
/// caller's default — rather than quietly folding to zero and reading as one of those meanings.
#[test]
fn garbage_is_none_not_zero() {
    assert_eq!(field_num(&FieldValue::Double(f64::NAN)), None);
    assert_eq!(field_num(&FieldValue::Single(f32::NAN)), None);
    assert_eq!(field_num(&FieldValue::Double(f64::INFINITY)), None);
    assert_eq!(field_num(&FieldValue::Int32(-1)), None);
    assert_eq!(field_num(&FieldValue::Int64(-1)), None);
    assert_eq!(field_num(&FieldValue::String("60".into())), None);
}

/// Too large is garbage too: neither wrapping modulo 2^32, which would fake a `0`, nor
/// saturating, which would open AddToChart tab number 4294967295.
#[test]
fn oversized_is_none_neither_wraps_nor_saturates() {
    assert_eq!(field_num(&FieldValue::UInt64(1u64 << 32)), None);
    assert_eq!(field_num(&FieldValue::Int64(1i64 << 32)), None);
    assert_eq!(field_num(&FieldValue::Double(1e30)), None);
    // The upper bound itself is a value, not garbage.
    assert_eq!(
        field_num(&FieldValue::UInt64(u32::MAX as u64)),
        Some(u32::MAX)
    );
}

#[test]
fn plain_values_pass_through() {
    assert_eq!(field_num(&FieldValue::Int32(0)), Some(0));
    assert_eq!(field_num(&FieldValue::Int32(60)), Some(60));
    assert_eq!(field_num(&FieldValue::Double(60.0)), Some(60));
    assert_eq!(field_num(&FieldValue::Bool(true)), Some(1));
}

/// A `SoundKind` value is a file name, not an entry in a list this crate keeps.
///
/// Plausible breakage: reinstating a whitelist of the embedded stems here would turn a user's own
/// `MYSOUND.wav` — legitimately named by a Moonbot strategy — back into "no sound field", which the
/// caller then reads as the schema default. The player is the one place that knows which names
/// exist, and it reports a missing one rather than swallowing it.
#[test]
fn a_sound_kind_is_normalized_not_filtered() {
    assert_eq!(sound_stem("BABYTOY"), Some("babytoy".into()));
    assert_eq!(sound_stem(" ding1.wav "), Some("ding1".into()));
    assert_eq!(sound_stem("MySound.WAV"), Some("mysound".into()));
    assert_eq!(
        sound_stem("NotEmbedded"),
        Some("notembedded".into()),
        "an unknown name must travel to the player, which reports it; dropping it here is silent"
    );
}

/// `NONE` and an empty value both mean silence, in either spelling Moonbot uses.
#[test]
fn none_and_empty_mean_silence() {
    assert_eq!(sound_stem("NONE"), None);
    assert_eq!(sound_stem("none"), None);
    assert_eq!(sound_stem(""), None);
    assert_eq!(sound_stem("   "), None);
    assert_eq!(
        sound_stem(".wav"),
        None,
        "an extension with no stem names nothing"
    );
}

/// Bypassing shared normalization makes archive-prefixed strategy alerts miss the catalog.
#[test]
fn strategy_sound_ignores_archive_folders() {
    assert_eq!(sound_stem("sounds/hook"), Some("hook".into()));
    assert_eq!(sound_stem(r"sounds\hook"), Some("hook".into()));
    assert_eq!(sound_stem("sounds/"), None);
}

/// A snapshot whose only interesting state is the fields a test names.
///
/// Id 9 makes the identifier fallback `strat 9`, so a test that expected a real name and got the
/// fallback cannot pass by accident.
fn snapshot_with(pairs: &[(&str, FieldValue)]) -> StrategySnapshot {
    let mut fields = StrategyFields::new();
    for (name, value) in pairs {
        fields.insert(*name, value.clone());
    }
    StrategySnapshot::new(
        9,
        1,
        0,
        false,
        moonproto::StrategyKind::MOON_SHOT,
        "",
        fields,
    )
}

/// An omitted timing field is the caller's default, and the three callers do not share one.
///
/// `KeepAlert` waits a minute, `AddToChart` means "do not add", and `KeepInChart` waits a minute
/// only when no schema can say that the omitted field was the zero meaning "keep forever".
/// Collapsing the three to one number would open a chart tab for a strategy that asked for none,
/// or drop a detect alert immediately.
#[test]
fn missing_timing_fields_take_their_own_defaults() {
    let params = alert_params(&snapshot_with(&[]), None);
    assert!(!params.sound_alert);
    assert_eq!(params.sound_name, None);
    assert_eq!(params.keep_alert_secs, 60);
    assert_eq!(params.add_to_chart, 0);
    assert_eq!(params.keep_in_chart_secs, 60);
}

/// Zero stored on the strategy is a meaning — "keep forever", "do not add" — not a missing field.
///
/// The server omits a field that still equals its schema default, so a zero that DID arrive has
/// already been judged different from that default. Treating it as absent would replace a chart
/// the user pinned with the sixty-second fallback.
#[test]
fn a_stored_zero_stays_zero() {
    let params = alert_params(
        &snapshot_with(&[
            ("KeepAlert", FieldValue::Int32(0)),
            ("KeepInChart", FieldValue::UInt32(0)),
            ("AddToChart", FieldValue::UInt32(2)),
        ]),
        None,
    );
    assert_eq!(params.keep_alert_secs, 0);
    assert_eq!(params.keep_in_chart_secs, 0);
    assert_eq!(params.add_to_chart, 2);
}

/// A present field that cannot be read falls back to the caller's default, never to zero.
///
/// Zero in `KeepInChart` and `AddToChart` is itself a meaning. Folding NaN, a negative, or a
/// string onto that meaning would pin a chart forever or refuse to add one because a value failed
/// to parse.
#[test]
fn garbage_in_a_present_timing_field_uses_the_caller_default() {
    let params = alert_params(
        &snapshot_with(&[
            ("KeepAlert", FieldValue::Int32(-1)),
            ("KeepInChart", FieldValue::Double(f64::NAN)),
            ("AddToChart", FieldValue::String("4".into())),
        ]),
        None,
    );
    assert_eq!(params.keep_alert_secs, 60);
    assert_eq!(params.keep_in_chart_secs, 60);
    assert_eq!(
        params.add_to_chart, 0,
        "text in a numeric field is not parsed as that number"
    );
}

/// The sound the strategy names plays even when `SoundAlert` is off.
///
/// The flag decides whether an alert is raised. The stem is a separate field, and dropping it
/// whenever the flag is false would silence a strategy that named `DING1` the moment that flag
/// is the one the server bothered to send.
#[test]
fn a_named_sound_plays_while_the_alert_flag_is_off() {
    let params = alert_params(
        &snapshot_with(&[
            ("SoundAlert", FieldValue::Bool(false)),
            ("SoundKind", FieldValue::String("sounds/DING1.wav".into())),
        ]),
        None,
    );
    assert!(!params.sound_alert);
    assert_eq!(params.sound_name, Some("ding1".into()));
}

/// No strategy behind a detect prints nothing. A strategy that exists is never nameless.
///
/// An alert is a drawn chart object and has no snapshot; an empty card label is how a caption
/// tells those apart from a strategy the core simply did not name. The unnamed strategy still
/// has an id, including when the only characters in its name are invisible.
#[test]
fn an_absent_detect_is_nameless_and_a_blank_strategy_uses_its_id() {
    assert_eq!(detect_strat_name(None), "");
    assert_eq!(
        detect_strat_name(Some(&snapshot_with(&[]))),
        "strat 9",
        "a missing StrategyName is the identifier, not a blank caption"
    );
    assert_eq!(
        detect_strat_name(Some(&snapshot_with(&[(
            "StrategyName",
            FieldValue::String(String::new())
        )]))),
        "strat 9"
    );
    assert_eq!(
        detect_strat_name(Some(&snapshot_with(&[(
            "StrategyName",
            FieldValue::String("\u{200b}\u{202e}".into()),
        )]))),
        "strat 9",
        "bidi and zero-width marks are not a name"
    );
    assert_eq!(
        strat_display_name(&snapshot_with(&[(
            "StrategyName",
            FieldValue::String("   ".into())
        )])),
        "strat 9"
    );
}

/// Leading blanks are removed before the length cut, and a newline does not survive into the caption.
///
/// The cut is [`crate::feed::DETECT_STRAT_NAME_KEEP`] characters of the trimmed name. Cutting the
/// raw string first spends that budget on the padding, and a name that is only blanks inside the
/// window then falls through to `strat <id>` — the answer reserved for a strategy that sent no
/// name at all. A newline is a control character, so it becomes a space; joining the two words
/// would rename the strategy.
#[test]
fn the_strategy_name_is_trimmed_before_the_length_cut() {
    let keep = crate::feed::DETECT_STRAT_NAME_KEEP;
    let padded = format!("{}Moon", " ".repeat(keep));
    assert_eq!(
        detect_strat_name(Some(&snapshot_with(&[(
            "StrategyName",
            FieldValue::String(padded),
        )]))),
        "Moon",
        "padding wider than the cut must not erase the name"
    );
    let long = format!("{}{}", " ".repeat(keep), "B".repeat(keep + 10));
    assert_eq!(
        detect_strat_name(Some(&snapshot_with(&[(
            "StrategyName",
            FieldValue::String(long),
        )]))),
        "B".repeat(keep)
    );
    assert_eq!(
        detect_strat_name(Some(&snapshot_with(&[(
            "StrategyName",
            FieldValue::String("  Foo\nBar  ".into()),
        )]))),
        "Foo Bar"
    );
}

fn known(
    name: &str,
    type_id: StrategyFieldType,
    default_value: Option<FieldValue>,
    visible_ordinals: &[u8],
) -> KnownStrategyField {
    KnownStrategyField {
        name: name.to_string(),
        type_id,
        default_value,
        visible_ordinals: visible_ordinals.to_vec(),
    }
}

fn snap(
    checked: bool,
    kind: StrategyKind,
    path: &str,
    fields: &[(&str, FieldValue)],
) -> StrategySnapshot {
    let mut built = StrategyFields::new();
    for (name, value) in fields {
        built.insert(*name, value.clone());
    }
    StrategySnapshot::new(1, 12, 5, checked, kind, path, built)
}

/// A paste that comes back Adjusted used to say only that the core saved something else. The note
/// has to name the one field that actually differs, and it must not name a field the echo omitted
/// because the value was already the schema default — that omission is how the core stores a
/// default, and reporting it would flag every untouched field.
#[test]
fn an_adjustment_names_the_field_that_differs_and_ignores_a_default() {
    let drops = StrategyKind::DROPS.ordinal();
    let known = vec![
        known(
            "buyPrice",
            StrategyFieldType::Double,
            Some(FieldValue::Double(0.0)),
            &[drops],
        ),
        known(
            "stopLoss",
            StrategyFieldType::Double,
            Some(FieldValue::Double(-1.0)),
            &[drops],
        ),
        known(
            "keepAlert",
            StrategyFieldType::Int32,
            Some(FieldValue::Int32(60)),
            &[drops],
        ),
        known("orderSize", StrategyFieldType::Int32, None, &[drops]),
    ];
    let desired = snap(
        false,
        StrategyKind::DROPS,
        "folder",
        &[
            ("buyPrice", FieldValue::Double(0.2)),
            ("stopLoss", FieldValue::Double(-1.0)),
            ("orderSize", FieldValue::Int32(0)),
        ],
    );
    let echo = snap(
        false,
        StrategyKind::DROPS,
        "folder",
        &[
            ("buyPrice", FieldValue::Double(0.3)),
            ("keepAlert", FieldValue::Int32(60)),
        ],
    );
    let changes = field_changes_against(&known, &desired, &echo);
    assert_eq!(
        changes,
        vec![StrategyFieldChange {
            name: "buyPrice".to_string(),
            sent: "0.2".to_string(),
            saved: "0.3".to_string(),
        }]
    );

    let bumped = snap(
        false,
        StrategyKind::DROPS,
        "folder",
        &[("orderSize", FieldValue::Int32(5))],
    );
    let omitted = snap(false, StrategyKind::DROPS, "folder", &[]);
    let implicit = field_changes_against(&known, &bumped, &omitted);
    assert_eq!(
        implicit,
        vec![StrategyFieldChange {
            name: "orderSize".to_string(),
            sent: "5".to_string(),
            saved: "0".to_string(),
        }]
    );

    let checked = snap(true, StrategyKind::DROPS, "folder", &[]);
    assert_eq!(
        field_changes_against(&[], &checked, &omitted)
            .iter()
            .map(|change| change.name.as_str())
            .collect::<Vec<_>>(),
        vec!["checked"]
    );
    let moved = snap(false, StrategyKind::DROPS, "other", &[]);
    assert_eq!(
        field_changes_against(&[], &omitted, &moved)
            .iter()
            .map(|change| change.name.as_str())
            .collect::<Vec<_>>(),
        vec!["path"]
    );
    let waves = snap(false, StrategyKind::WAVES, "folder", &[]);
    let kind_change = field_changes_against(&[], &omitted, &waves);
    assert_eq!(kind_change.len(), 1);
    assert_eq!(kind_change[0].name, "kind");
    assert_eq!(kind_change[0].sent, "Drops");
    assert_eq!(kind_change[0].saved, "Waves");
}

fn log_change(name: &str, sent: &str, saved: &str) -> StrategyFieldChange {
    StrategyFieldChange {
        name: name.to_string(),
        sent: sent.to_string(),
        saved: saved.to_string(),
    }
}

fn snapshot_at(strategy_id: u64, fields: &[(&str, FieldValue)]) -> StrategySnapshot {
    let mut built = StrategyFields::new();
    for (name, value) in fields {
        built.insert(*name, value.clone());
    }
    StrategySnapshot::new(
        strategy_id,
        1,
        0,
        false,
        StrategyKind::DROPS,
        "folder",
        built,
    )
}

/// The Adjusted log line splices this text in after the revision pair. No differences must stay
/// an empty splice: a leading space with nothing after it would read as a trailing blank on a
/// line that did not change.
#[test]
fn an_empty_adjustment_log_is_blank() {
    assert_eq!(format_adjustment_log(&[]), "");
}

/// Under the preview cap the whole list is named and the remainder counter stays off. A counter
/// that fires at zero would print `+0` on every ordinary one- or two-field adjustment.
#[test]
fn an_adjustment_log_under_the_preview_cap_has_no_remainder() {
    let changes = [log_change("a", "1", "2"), log_change("b", "3", "4")];
    assert_eq!(format_adjustment_log(&changes), " a: 1 -> 2, b: 3 -> 4");
}

/// Past the cap the log keeps the first three differences and replaces the rest with a count.
/// The fourth name must not appear: the cap exists so a wide paste does not dump every field
/// into the log line.
#[test]
fn an_adjustment_log_past_the_preview_cap_names_the_remainder() {
    let changes = [
        log_change("a", "1", "2"),
        log_change("b", "3", "4"),
        log_change("c", "5", "6"),
        log_change("hidden", "7", "8"),
    ];
    assert_eq!(
        format_adjustment_log(&changes),
        " a: 1 -> 2, b: 3 -> 4, c: 5 -> 6 +1"
    );
}

/// A dump the database stores is the kind's schema defaults with the snapshot's explicit fields
/// laid on top. The server omits a field that still equals its default, so a dump that kept only
/// explicit fields would record a vanished stop as "never set", and a dump that let defaults
/// paint last would throw away the price the user actually sent.
#[test]
fn a_dump_keeps_a_default_the_snapshot_omitted_and_lets_an_explicit_field_win() {
    let mut defaults = std::collections::HashMap::new();
    defaults.insert(
        StrategyKind::DROPS.ordinal(),
        vec![
            ("buyPrice".to_string(), FieldValue::Double(0.0)),
            ("stopLoss".to_string(), FieldValue::Double(-1.0)),
        ],
    );
    let snapshot = snapshot_at(
        7,
        &[
            ("buyPrice", FieldValue::Double(0.4)),
            ("Short", FieldValue::Bool(true)),
        ],
    );
    let dump = strat_db_dump(&snapshot, &defaults, true);
    let expect = serde_json::json!({
        "Short": true,
        "buyPrice": 0.4,
        "stopLoss": -1.0,
    });
    let mut values = dump.fields;
    let saved = values.remove(crate::strat_db::SAVED_FIELDS_KEY).unwrap();
    assert_eq!(values, expect.as_object().unwrap().clone());
    assert_eq!(saved.as_array().unwrap().len(), 2);
    assert!(
        saved
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("buyPrice"))
    );
    assert!(
        saved
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("Short"))
    );
}

/// Defaults are per kind. A map that only knows another kind must not leak that kind's fields
/// into a Drops dump, or every strategy would inherit a neighbour's parameters.
#[test]
fn a_dump_does_not_borrow_another_kinds_defaults() {
    let mut defaults = std::collections::HashMap::new();
    defaults.insert(
        StrategyKind::DROPS.ordinal().wrapping_add(1),
        vec![("onlyOther".to_string(), FieldValue::Bool(true))],
    );
    let snapshot = snapshot_at(7, &[("buyPrice", FieldValue::Double(1.0))]);
    let dump = strat_db_dump(&snapshot, &defaults, false);
    let expect = serde_json::json!({
        "buyPrice": 1.0,
        "__station_saved_fields_v1": ["buyPrice"],
    });
    assert_eq!(dump.fields, expect.as_object().unwrap().clone());
}

/// Orders join `strategyid` as the Delphi signed value the core writes. The high bit of the
/// server's u64 id is a negative i64, not zero and not the unsigned magnitude.
#[test]
fn a_dump_keeps_the_delphi_signed_strategy_id() {
    let high = strat_db_dump(
        &snapshot_at(1u64 << 63, &[]),
        &std::collections::HashMap::new(),
        false,
    );
    assert_eq!(high.strategy_id, i64::MIN);
    let small = strat_db_dump(
        &snapshot_at(42, &[]),
        &std::collections::HashMap::new(),
        false,
    );
    assert_eq!(small.strategy_id, 42);
}

/// Relabelling the hidden kind must leave its saved ordinal and field payload intact; replacing
/// `Unknown` with the core's display name again would reintroduce ChartWall in reports and orders.
#[test]
fn chart_wall_keeps_saved_data_but_uses_the_unknown_kind_label() {
    let snapshot = snap(
        false,
        StrategyKind::CHART_WALL,
        "folder",
        &[
            ("StrategyName", FieldValue::String("UNIT_01".into())),
            ("SignalType", FieldValue::String("ChartWall".into())),
            ("CustomValue", FieldValue::Double(17.25)),
        ],
    );
    let dump = strat_db_dump(&snapshot, &std::collections::HashMap::new(), false);

    assert!(strategy_kind_is_hidden(snapshot.kind().ordinal()));
    assert!(!strategy_kind_is_hidden(StrategyKind::DROPS.ordinal()));
    assert_eq!(dump.kind_ordinal, StrategyKind::CHART_WALL.ordinal());
    assert_eq!(dump.kind, "Unknown");
    let serialized = serde_json::to_string(&dump.fields).expect("saved fields serialize");
    let parsed: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&serialized).expect("saved fields parse");
    assert_eq!(parsed, dump.fields);
    assert_eq!(parsed["SignalType"], "ChartWall");
}

/// Using the core's schema name directly for ordinal 19 would bypass the unknown-kind fallback in
/// schema-backed type controls, even though every public kind must keep its authoritative name.
#[test]
fn schema_kind_names_hide_only_chart_wall() {
    assert_eq!(schema_kind_name(19, "ChartWall"), "Unknown");
    assert_eq!(schema_kind_name(6, "MoonShot"), "MoonShot");
    assert_eq!(schema_kind_name(2, "DropsDetection"), "DropsDetection");
}
