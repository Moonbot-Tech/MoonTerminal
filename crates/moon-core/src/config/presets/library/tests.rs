//! Library identity, import boundaries and recovery from damage.

use super::*;
use crate::config::KeySlot;
use serde_json::json;

mod profile;
mod transfer;

thread_local! {
    /// Count records visited by a point lookup independently of timings and CPU load.
    pub(super) static VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A retired or unknown id costs no scan. Lookup of a card behind damaged entries visits
/// that row alone, including after another edit has changed its position.
#[test]
fn point_lookup_never_walks_the_picker_order() {
    let mut source = Library::default();
    let first = source.add(button(KeySlot::CancelBuy)).unwrap();
    let last = source.add(profit(TableCores::All)).unwrap();
    let mut rows = vec![Value::Null; 256];
    rows.extend(source.entries().map(|row| json!(row)));
    let mut library = Library::parse(&json!({"format":1, "entries":rows}).to_string())
        .unwrap()
        .library;
    let check = |library: &Library, present| {
        VISITS.set(0);
        assert_eq!(library.get(last), Some(&profit(TableCores::All)));
        assert_eq!(library.get(first).is_some(), present);
        assert!(VISITS.get() <= 2, "visited {} records", VISITS.get());
    };
    check(&library, true);
    let removed = library.delete(first).unwrap();
    check(&library, false);
    library.restore(removed).unwrap();
    check(&library, true);
}

/// Damaged copies that preceded the authoritative row cannot conflict with its tombstone.
/// Both a direct delete and a staged one must round-trip without losing unrelated opaque rows.
#[test]
fn deleting_a_recovered_duplicate_reopens_as_a_writable_library() {
    let mut source = Library::default();
    let id = source.add(button(KeySlot::CancelBuy)).unwrap();
    let neighbour = source.add(profit(TableCores::Active)).unwrap();
    let text = json!({"format":1, "entries":[
        {"id":id, "block":null}, null, {"id":id, "block":"unsupported"},
        source.entries().next().unwrap(), source.entries().nth(1).unwrap()
    ]})
    .to_string();
    let original = Library::parse(&text).unwrap().library;
    assert_eq!(original.get(id), source.get(id));
    let mut edits = Edits::default();
    edits.set(&original, id, None).unwrap();
    let mut direct = original.clone();
    let removed = direct.delete(id).unwrap();
    for saved in [direct.clone(), edits.project(&original).unwrap()] {
        let undone = saved.revert(&original, &saved, &[id]).unwrap();
        assert_eq!(
            undone.entries().map(|e| e.id).collect::<Vec<_>>(),
            [id, neighbour]
        );
        let mut reopened = Library::parse(&saved.to_json().unwrap()).unwrap().library;
        assert!(reopened.removed(id));
        assert_eq!(reopened.get(neighbour), source.get(neighbour));
        assert_eq!(reopened.skipped_count(), 1);
        reopened.duplicate(neighbour).unwrap();
    }
    direct.restore(removed).unwrap();
    assert_eq!(
        direct.entries().map(|e| e.id).collect::<Vec<_>>(),
        [id, neighbour]
    );
}

/// A report tile exercises both the local core list and the nested period.
fn profit(cores: TableCores) -> OwnBlock {
    OwnBlock::Tile(Tile {
        title: Some("Profit".into()),
        figure: Figure::Report {
            metric: ReportMetric::Profit,
            period: TilePeriod::Days7,
        },
        cores,
        view: TileView::NumberAndLine,
    })
}

/// A label is specific to its command, even when both actions are trading keys.
fn button(slot: KeySlot) -> OwnBlock {
    OwnBlock::Button(Button {
        action: Some(ButtonAction::Key(slot)),
        label: Some("Exit".into()),
        icon: Some(ButtonIcon::ArrowDown),
        color: ButtonColor::Red,
    })
}

/// Old files remain readable, but invisible controls must not defeat import deduplication.
#[test]
fn legacy_caption_controls_do_not_hide_or_duplicate_cards() {
    let mut source = Library::default();
    let id = source.add(button(KeySlot::PanicSell)).unwrap();
    let tile = source.add(profit(TableCores::All)).unwrap();
    let controls = "\u{061c}\u{200e}\u{200f}\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}\u{2066}\u{2067}\u{2068}\u{2069}\u{200b}\u{2060}\u{feff}";
    let wire = source
        .to_json()
        .unwrap()
        .replace("Exit", &format!("Ex{controls}it"))
        .replace("Profit", &format!("A{controls}\u{200c}\u{200d}B"));
    let mut loaded = Library::parse(&wire).unwrap().library;
    assert_eq!(loaded.skipped_count(), 0);
    assert_eq!(
        &loaded.get(id).unwrap().portable().block,
        source.get(id).unwrap()
    );
    let OwnBlock::Tile(value) = loaded.get(tile).unwrap().portable().block else {
        panic!("missing tile")
    };
    assert_eq!(value.title.as_deref(), Some("A\u{200c}\u{200d}B"));
    let imported = |label: &str| {
        let mut card = json!(source.get(id).unwrap().portable());
        card["block"]["label"] = json!(label);
        serde_json::from_value::<PortableBlock>(card).unwrap()
    };
    let copy = imported("Ex\u{202e}it\u{200b}");
    let empty = imported(controls);
    let original = loaded.clone();
    let reused = loaded.import(copy.clone()).unwrap();
    assert_eq!(reused.id, id);
    assert!(!reused.added);
    let clean_tile = loaded.get(tile).unwrap().portable();
    assert_eq!(loaded.import(clean_tile).unwrap().id, tile);
    assert_eq!(loaded, original);
    assert!(!source.import(copy).unwrap().added);
    let added = source.import(empty).unwrap();
    assert!(matches!(
        source.get(added.id),
        Some(OwnBlock::Button(Button { label: None, .. }))
    ));
}

/// A duplicate must survive a restart and an edit to the source as its own definition.
#[test]
fn edit_copy_delete_and_undo_preserve_identity_and_order() {
    let mut library = Library::default();
    let first = library.add(button(KeySlot::PanicSell)).unwrap();
    let second = library.duplicate(first).unwrap();
    assert_ne!(first, second);
    let tile = library.add(profit(TableCores::Active)).unwrap();
    let mut library = Library::parse(&library.to_json().unwrap()).unwrap().library;
    library.change(first, button(KeySlot::CancelBuy)).unwrap();
    let OwnBlock::Button(changed) = library.get(first).unwrap() else {
        panic!("lost button");
    };
    assert_eq!(changed.action, Some(ButtonAction::Key(KeySlot::CancelBuy)));
    assert_eq!(changed.label, None);
    assert_eq!(library.get(second), Some(&button(KeySlot::PanicSell)));
    assert!(library.change(first, profit(TableCores::All)).is_err());

    let removed = library.delete(second).unwrap();
    assert!(library.get(second).is_none());
    let imported = library.import(removed.block.portable()).unwrap();
    assert_ne!(imported.id, second);
    library.restore(removed).unwrap();
    assert_eq!(
        library.entries().map(|e| e.id).collect::<Vec<_>>(),
        [first, second, tile, imported.id]
    );
    assert_eq!(library.get(tile), Some(&profit(TableCores::Active)));
}

/// One unreadable action must not discard the good neighbours or overwrite a duplicate id.
#[test]
fn damaged_entries_are_isolated_after_envelope_validation() {
    let mut library = Library::default();
    let a = library.add(button(KeySlot::CancelBuy)).unwrap();
    let b = library.add(profit(TableCores::Uids(vec![7, 11]))).unwrap();
    let text = json!({
        "format": 1,
        "entries": [
            library.entries().next().unwrap(),
            {"id": a, "block": profit(TableCores::All)},
            {"id":"00000000-0000-4000-8000-000000000033",
             "block":{"kind":"button","action":{"key":"manual_strategy.1"}}},
            null,
            {"id":"00000000-0000-4000-8000-000000000034",
             "block": profit(TableCores::Uids(vec![]))},
            library.entries().nth(1).unwrap(),
        ]
    })
    .to_string();
    let decoded = Library::parse(&text).unwrap();
    assert_eq!(decoded.skipped, [2, 3, 4]);
    assert_eq!(decoded.duplicates, [1]);
    assert_eq!(decoded.library.skipped_count(), 3);
    assert_eq!(decoded.library.get(a), Some(&button(KeySlot::CancelBuy)));
    assert_eq!(
        decoded.library.get(b),
        Some(&profit(TableCores::Uids(vec![7, 11])))
    );
    let mut repaired = decoded.library;
    repaired.delete(a).unwrap();
    let reopened = Library::parse(&repaired.to_json().unwrap()).unwrap();
    assert!(reopened.library.get(a).is_none());
    assert!(reopened.duplicates.is_empty());
    assert_eq!(reopened.library.skipped_count(), 3);
    assert!(Library::parse(&format!("{text} broken")).is_err());
    assert!(Library::parse(r#"{"format":1,"entries":{} }"#).is_err());
}

/// A later envelope can replace the whole payload. It must yield no writable library.
#[test]
fn newer_format_is_refused_before_decoding_its_unknown_shape() {
    let future = r#"{"format":2,"cards":{"new":"shape"}}"#;
    assert!(matches!(
        Library::parse(future),
        Err(PresetError::UnsupportedFormat(2))
    ));
    assert!(Library::parse(r#"{"format":0,"entries":[]}"#).is_err());
    assert!(Library::parse(r#"{"entries":[]}"#).is_err());
    assert!(Library::parse(&" ".repeat(MAX_PRESET_BYTES + 1)).is_err());
}

/// A foreign uid may also exist locally. It must never silently select that local core.
#[test]
fn portable_import_reports_widening_and_deduplicates_by_content() {
    let mut source = Library::default();
    let original = source.add(profit(TableCores::Uids(vec![91427]))).unwrap();
    let text = serde_json::to_string(&source.get(original).unwrap().portable()).unwrap();
    assert!(!text.contains("91427"));
    assert!(!text.contains("uids"));
    assert!(source.to_json().unwrap().contains("91427"));
    let mut target = Library::default();
    let pinned = target.add(profit(TableCores::Uids(vec![91427]))).unwrap();
    let first = target.import(serde_json::from_str(&text).unwrap()).unwrap();
    assert!(first.added && first.widened);
    assert_ne!(first.id, original);
    assert_ne!(first.id, pinned);
    assert_eq!(target.get(first.id), Some(&profit(TableCores::All)));
    let again = target.import(serde_json::from_str(&text).unwrap()).unwrap();
    assert_eq!(first.id, again.id);
    assert!(again.widened && !again.added);
    let all = target.import(profit(TableCores::All).portable()).unwrap();
    assert!(!all.widened && !all.added);
    let different = target
        .import(profit(TableCores::Active).portable())
        .unwrap();
    assert!(different.added && !different.widened);
    assert_ne!(different.id, first.id);
    let tampered = json!({"block": profit(TableCores::Uids(vec![42])), "widened": false});
    let stripped = target
        .import(serde_json::from_value(tampered).unwrap())
        .unwrap();
    assert!(stripped.widened);
    assert_eq!(stripped.id, first.id);
}

/// A local edit is validated as strictly as an imported card, before publishing any change.
#[test]
fn invalid_local_or_imported_values_leave_the_library_untouched() {
    let mut library = Library::default();
    let id = library.add(button(KeySlot::OrderSize(2))).unwrap();
    let before = library.to_json().unwrap();
    assert!(
        library
            .change(id, button(KeySlot::ManualStrategy(0)))
            .is_err()
    );
    assert!(library.add(profit(TableCores::Uids(vec![1, 1]))).is_err());
    let mut invalid = button(KeySlot::SplitOrderX);
    if let OwnBlock::Button(button) = &mut invalid {
        button.label = Some("two\nlines".into());
    }
    assert!(library.change(id, invalid).is_err());
    let raw = json!({"block":{"kind":"button","account":"UNIT_01"}});
    assert!(serde_json::from_value::<PortableBlock>(raw).is_err());
    assert_eq!(library.to_json().unwrap(), before);
}

/// A draft can change both the command and its text before publishing them together.
#[test]
fn action_changes_only_clear_the_old_caption() {
    let mut library = Library::default();
    let id = library.add(button(KeySlot::CancelBuy)).unwrap();
    let mut changed = button(KeySlot::NewShort);
    if let OwnBlock::Button(edit) = &mut changed {
        edit.label = Some("Reduce".into());
    }
    library.change(id, changed.clone()).unwrap();
    assert_eq!(library.get(id), Some(&changed));
    let json = serde_json::to_string(&changed.portable()).unwrap();
    assert!(json.contains("Reduce"));
}

/// Opaque definitions keep their surrounding order through edits, deletion and undo.
#[test]
fn saving_good_edits_preserves_all_unsupported_records_in_place() {
    let mut source = Library::default();
    let first = source.add(button(KeySlot::CancelBuy)).unwrap();
    let second = source.add(profit(TableCores::All)).unwrap();
    let original = serde_json::from_str::<Value>(&source.to_json().unwrap()).unwrap();
    let unknown = json!({
        "id": "00000000-0000-4000-8000-000000000033",
        "block": {"kind":"button", "action":{"key":"toggle_live"}, "future":[1,{"u": "✓"}]}
    });
    let text = json!({
        "format": 1,
        "entries": [null, original["entries"][0], unknown, original["entries"][1], "bad"]
    })
    .to_string();
    let mut library = Library::parse(&text).unwrap().library;
    assert_eq!(library.skipped_count(), 3);
    assert_eq!(library.entries().count(), 2);
    let deleted = library.delete(first).unwrap();
    library.change(second, profit(TableCores::Active)).unwrap();
    let saved: Value = serde_json::from_str(&library.to_json().unwrap()).unwrap();
    assert_eq!(saved["entries"][1], unknown);
    library.restore(deleted).unwrap();
    library.add(button(KeySlot::PanicSell)).unwrap();
    let output = library.to_json().unwrap();
    let saved: Value = serde_json::from_str(&output).unwrap();
    assert!(saved["entries"][0].is_null());
    assert_eq!(saved["entries"][2], unknown);
    assert_eq!(saved["entries"][4], "bad");
    let reread = Library::parse(&output).unwrap();
    assert_eq!(reread.skipped, [0, 2, 4]);
    assert_eq!(reread.library, library);
}

/// A large opaque entry counts against the ceiling just as an editable one does.
#[test]
fn an_oversize_add_change_duplicate_import_or_restore_never_replaces_the_good_state() {
    let mut library = Library::default();
    let id = library.add(button(KeySlot::CancelBuy)).unwrap();
    let second = library.add(profit(TableCores::All)).unwrap();
    let removed = library.delete(second).unwrap();
    let original: Value = serde_json::from_str(&library.to_json().unwrap()).unwrap();
    let base = json!({"format":1, "entries":[original["entries"][0], ""]}).to_string();
    let large = base.replacen(
        "\"\"",
        &format!("\"{}\"", "x".repeat(MAX_PRESET_BYTES - base.len())),
        1,
    );
    let mut library = Library::parse(&large).unwrap().library;
    let before = library.clone();
    assert!(library.add(button(KeySlot::NewLong)).is_err());
    let mut changed = button(KeySlot::CancelBuy);
    if let OwnBlock::Button(edit) = &mut changed {
        edit.label = Some("X".repeat(64));
    }
    assert!(library.change(id, changed).is_err());
    assert!(library.duplicate(id).is_err());
    assert!(
        library
            .import(button(KeySlot::NewShort).portable())
            .is_err()
    );
    assert!(library.restore(removed).is_err());
    let same = library
        .import(button(KeySlot::CancelBuy).portable())
        .unwrap();
    assert_eq!(same.id, id);
    assert_eq!(before, library);
    assert_eq!(library.to_json().unwrap().len(), MAX_PRESET_BYTES);
}

/// A typed coin interval survives a copy without accepting a Report period or a blank coin.
#[test]
fn coin_intervals_are_independent_of_report_periods() {
    let mut library = Library::default();
    for period in [CoinPeriod::Hour1, CoinPeriod::Hours3, CoinPeriod::Hours24] {
        let tile = OwnBlock::Tile(Tile {
            title: None,
            figure: Figure::CoinChange {
                coin: "XALPHA".into(),
                period,
            },
            cores: TableCores::All,
            view: TileView::Number,
        });
        assert!(library.import(tile.portable()).unwrap().added);
    }
    let text = library.to_json().unwrap();
    assert_eq!(Library::parse(&text).unwrap().library, library);
    assert_eq!(
        Library::parse(&text.replace("XALPHA", " "))
            .unwrap()
            .skipped,
        [0, 1, 2]
    );
    assert_eq!(
        Library::parse(&text.replace("hours3", "today"))
            .unwrap()
            .skipped,
        [1]
    );
}
