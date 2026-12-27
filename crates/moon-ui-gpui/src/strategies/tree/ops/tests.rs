use super::*;
use moon_core::feed::{SchemaField, SchemaFieldUi, SchemaKind, SchemaSection, StrategyRow};
use moon_strategy_ops::plan::paste_plan;

fn row(id: u64, name: &str, path: &str, checked: bool) -> StrategyRow {
    StrategyRow {
        id,
        name: name.to_string(),
        kind: "Long".to_string(),
        kind_ordinal: 1,
        folder_path: path.to_string(),
        last_edit_ms: 0,
        active: Some(checked),
        checked,
        is_short: false,
        fields: vec![
            (STRATEGY_NAME_FIELD.to_string(), name.to_string()),
            ("Amount".to_string(), "10".to_string()),
        ],
    }
}

fn field(name: &str, default: Option<&str>) -> SchemaField {
    SchemaField {
        name: name.to_string(),
        type_name: "String".to_string(),
        ui: SchemaFieldUi::Edit,
        picklist: vec![],
        default: default.map(str::to_string),
    }
}

fn kind() -> SchemaKind {
    SchemaKind {
        ordinal: 1,
        name: "Long".to_string(),
        sections: vec![SchemaSection {
            title: "main".to_string(),
            fields: vec![
                field(STRATEGY_NAME_FIELD, None),
                field("Amount", Some("100")),
                field("Spread", Some("0.5")),
            ],
        }],
    }
}

#[test]
fn rows_under_includes_nested() {
    let rows = vec![
        row(1, "s1", "a/b", false),
        row(2, "s2", "a/b/c", false),
        row(3, "s3", "a/x", false),
    ];
    let under = rows_under(&rows, &split_path("a/b"));
    let ids: Vec<u64> = under.iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![1, 2]);
}

/// Multi-select must not treat a disabled strategy as permission to delete its folder, whether the
/// row sits directly in that folder or in a descendant.
#[test]
fn multi_select_folder_delete_skips_folders_with_only_disabled_strategies() {
    let rows = vec![
        row(1, "direct-disabled", "occupied", false),
        row(2, "nested-disabled", "parent/child/deep", false),
    ];
    let folders = vec![
        (7, "empty".to_string()),
        (7, "occupied".to_string()),
        (7, "parent".to_string()),
    ];

    let plan = empty_folder_delete_plan(&[(7, rows.as_slice())], &folders);

    assert_eq!(plan.skipped_non_empty, 2);
    assert_eq!(plan.targets.len(), 1);
    assert_eq!(plan.targets[0].path, "empty");
    assert_eq!(plan.targets[0].core, 7);
}

/// The all-cores cleanup shares the same strict occupancy rule and still deletes genuinely empty
/// folders on every core.
#[test]
fn all_cores_folder_cleanup_never_deletes_a_disabled_strategys_folder() {
    let core_a = vec![row(11, "disabled", "keep/nested", false)];
    let core_b = Vec::new();
    let folders = vec![
        (7, "empty-a".to_string()),
        (7, "keep".to_string()),
        (8, "empty-b".to_string()),
    ];

    let plan =
        empty_folder_delete_plan(&[(7, core_a.as_slice()), (8, core_b.as_slice())], &folders);

    assert_eq!(plan.skipped_non_empty, 1);
    assert_eq!(
        plan.targets
            .iter()
            .map(|target| (target.core, target.path.as_str()))
            .collect::<Vec<_>>(),
        vec![(7, "empty-a"), (8, "empty-b")]
    );
    assert!(plan.targets.iter().all(|target| target.path != "keep"));
}

#[test]
fn new_strategy_uses_defaults_and_name() {
    let ns = new_strategy(&kind(), "My Strat", "folder/x");
    assert_eq!(ns.kind_ordinal, 1);
    assert_eq!(ns.folder_path, "folder/x");
    // The name is stored in the StrategyName field.
    let name = ns.fields.iter().find(|(n, _)| n == STRATEGY_NAME_FIELD);
    assert_eq!(
        name,
        Some(&(STRATEGY_NAME_FIELD.to_string(), "My Strat".to_string()))
    );
    // Schema defaults are preserved.
    let amount = ns.fields.iter().find(|(n, _)| n == "Amount");
    assert_eq!(amount.map(|(_, v)| v.as_str()), Some("100"));
    let spread = ns.fields.iter().find(|(n, _)| n == "Spread");
    assert_eq!(spread.map(|(_, v)| v.as_str()), Some("0.5"));
}

/// A `[Strategy]` text written by a terminal before #884 still pastes, escapes and path included.
///
/// Plausible edit this catches: the reader is retired together with the old writer, and a folder
/// a user shared that way last month stops pasting.
#[test]
fn a_former_strategy_block_text_still_pastes() {
    let text = "[Strategy]\nKind=MoonShot\nKindOrdinal=7\nPath=fld/sub\nName=S (2)\n\
                StrategyName=S (2)\nFormula=a\\nb\\\\c\n\n";
    let clip = vec![ClipItem {
        kind_ordinal: 7,
        kind: "MoonShot".to_string(),
        name: "S (2)".to_string(),
        rel_path: split_path("fld/sub"),
        fields: vec![
            (STRATEGY_NAME_FIELD.to_string(), "S (2)".to_string()),
            ("Formula".to_string(), "a\nb\\c".to_string()),
        ],
        // Text comes from another terminal, where a strategy id names a different strategy.
        src: None,
        checked: false,
    }];
    assert_eq!(clip_from_text(text), Some(clip));
    assert_eq!(clip_from_text("случайный текст"), None);
}

/// Build the clipboard a copy makes, with no schema at hand.
fn clipboard(items: &[ClipItem]) -> Clipboard {
    make_clipboard(items.iter().map(|item| (item.clone(), None)).collect())
}

/// Hiding ChartWall must not rewrite a saved strategy's text payload or ordinal, but every paste
/// entry point must refuse to create another one, including an unchanged in-app clipboard.
#[test]
fn chart_wall_text_roundtrips_unchanged_but_cannot_be_pasted() {
    let clip = vec![ClipItem {
        kind_ordinal: 19,
        kind: "Unknown".to_string(),
        name: "UNIT_01".to_string(),
        rel_path: split_path("folder"),
        fields: vec![
            (STRATEGY_NAME_FIELD.to_string(), "UNIT_01".to_string()),
            ("SignalType".to_string(), "ChartWall".to_string()),
            ("CustomValue".to_string(), "17.25".to_string()),
        ],
        src: None,
        checked: false,
    }];
    let own = clipboard(&clip);
    let text = own.text.clone();

    assert_eq!(resolve_clipboard(None, Some(&text), &[]), None);
    assert_eq!(resolve_clipboard(Some(&own), Some(&text), &[]), None);
    assert_eq!(resolve_clipboard(Some(&own), None, &[]), None);
    assert!(paste_plan(&clip, &[], &HashSet::new()).is_empty());

    let spoofed = ClipItem {
        kind_ordinal: 6,
        kind: "Chart Wall".to_string(),
        ..clip[0].clone()
    };
    let named_only = ClipItem {
        kind: "ChartWall".to_string(),
        fields: vec![("SignalType".to_string(), "MoonShot".to_string())],
        ..spoofed.clone()
    };
    for item in [spoofed, named_only] {
        let own = clipboard(std::slice::from_ref(&item));
        assert_eq!(resolve_clipboard(None, Some(&own.text), &[]), None);
        assert_eq!(resolve_clipboard(Some(&own), Some(&own.text), &[]), None);
        assert!(paste_plan(&[item], &[], &HashSet::new()).is_empty());
    }

    let hidden_row = StrategyRow {
        id: 9,
        name: "UNIT_01".to_string(),
        kind: "Unknown".to_string(),
        kind_ordinal: 19,
        folder_path: String::new(),
        last_edit_ms: 0,
        active: Some(false),
        checked: false,
        is_short: false,
        fields: Vec::new(),
    };
    let cut = CutOrigin {
        group: None,
        rows: vec![(7, 9)],
        folders: Vec::new(),
    };
    let source = vec![hidden_row];
    assert!(
        cut_carry_plan(&[(7, source.as_slice())], &cut, 8).is_empty(),
        "a rejected cross-core copy must not schedule retirement of the source"
    );
}

#[test]
fn folder_clip_keeps_the_displayed_selection_only_for_a_local_copy() {
    let rows = vec![
        row(1, "off", "f", true),
        row(2, "on", "f/sub", false),
        row(3, "also on", "f", true),
    ];
    let mut staged =
        std::collections::HashMap::from([((7, 1), false), ((7, 2), true), ((8, 3), false)]);
    let path = split_path("f");
    let items = folder_clip(7, &rows, &path, &staged);
    staged.clear();
    assert_eq!(
        items.iter().map(|item| item.checked).collect::<Vec<_>>(),
        [false, true, true]
    );
    assert!(
        folder_clip(7, &rows, &[], &staged)
            .iter()
            .all(|item| !item.checked)
    );
    assert!(!copy_rows(&[(7, &rows[0])])[0].checked);
    assert!(
        copy_folder(&rows, &path).iter().all(|item| !item.checked),
        "cut"
    );
    let own = clipboard(&items);
    let marked =
        gpui::ClipboardItem::new_string_with_metadata(own.text.clone(), own.marker.clone());
    let plain = gpui::ClipboardItem::new_string(own.text.clone());
    for (item, matches) in [(Some(marked), true), (Some(plain), false), (None, true)] {
        let (local, text) = super::super::dnd::strategy_clipboard(Some(&own), item);
        assert_eq!(clipboard_matches_internal(local, text.as_deref()), matches);
        assert_eq!(
            resolve_clipboard(local, text.as_deref(), &[]),
            matches.then(|| items.clone())
        );
    }
}

/// The text clipboard must NOT carry a source id across terminals.
///
/// Plausible edit this catches: `src` is written into the clipboard text for symmetry, and a
/// strategy shared by message then anchors itself to whatever unrelated strategy holds that id
/// here.
#[test]
fn the_text_clipboard_drops_the_source_anchor() {
    let clip = copy_rows(&[(7, &row(42, "S", "fld", false))]);
    assert_eq!(clip[0].src, Some((7, 42)), "an in-app copy remembers it");
    // A live row names its kind in `SignalType`; this fixture's schema has no such field.
    let mut item = clip[0].clone();
    item.fields
        .push(("SignalType".to_string(), "Long".to_string()));
    let own = make_clipboard(vec![(item, Some(&kind()))]);
    let external = own.text.replace("Active=0", "Active=1");
    assert!(external.contains("Active=1"));
    let parsed = resolve_clipboard(None, Some(&external), &[kind()]).expect("round trip");
    assert!(!parsed[0].checked);
    assert_eq!(parsed[0].src, None, "text sharing must not carry it");
}

/// Dropping `tree/ops.rs:cut_retire_plan`'s identity checks or letting a checked row into
/// `delete_rows` retires an edited or running source after a cross-core cut; retiring a folder
/// with an uncarried row deletes a strategy the destination never received.
#[test]
fn cut_retire_plan_retires_only_unchanged_disabled_carried_rows() {
    let rows = vec![
        row(11, "unchanged", "source/folder", false),
        row(12, "still-running", "source/folder", true),
        row(
            13,
            "different-folder-spelling",
            r"source\folder/nested",
            false,
        ),
        row(14, "renamed-after-copy", "source/folder", false),
        row(15, "moved-after-copy", "elsewhere", false),
        row(16, "created-after-copy", "source/folder/new", false),
    ];
    let mut carried = rows[..5]
        .iter()
        .map(StrategyRow::delete_target)
        .collect::<Vec<_>>();
    carried[2].folder_path = "source/folder/nested".into();
    carried[3].name = "before-rename".into();
    carried[4].folder_path = "source/folder".into();
    let retire = cut_retire_plan(&rows, &carried, &[split_path("source/folder")]);

    assert_eq!(retire.delete_rows, vec![rows[0].delete_target()]);
    assert_eq!(
        retire.kept_enabled, 1,
        "the running row stays at the source"
    );
    assert_eq!(
        retire.kept_changed, 3,
        "the renamed row and rows with different folder identities must stay at the source"
    );
    assert!(
        retire.empty_folders.is_empty(),
        "the folder contains a row created after copy, so it cannot be retired"
    );
}

/// Returning an empty vector from `tree/ops.rs:cut_move_plan` loses a same-core cut-paste and
/// sends the user through the clipboard-create path; allowing a self-targeted folder move would
/// create an impossible recursive path.
#[test]
fn cut_move_plan_preserves_original_ids_and_refuses_recursive_folder_targets() {
    let core = 7;
    let rows = vec![
        row(11, "row", "source/row", false),
        row(21, "folder-a", "source/folder", false),
        row(22, "folder-b", "source/folder/nested", false),
    ];
    let cut = CutOrigin {
        group: None,
        rows: vec![(core, 11)],
        folders: vec![(core, split_path("source/folder"))],
    };

    let intents = cut_move_plan(&rows, &cut, core, &split_path("target"));
    let mut moved_ids: Vec<u64> = intents
        .iter()
        .flat_map(|intent| intent.moves.iter().map(|(id, _)| *id))
        .collect();
    moved_ids.sort_unstable();
    assert_eq!(
        moved_ids,
        vec![11, 21, 22],
        "same-core cut must carry original ids"
    );
    assert!(intents.iter().any(|intent| {
        intent.rebase == Some(("source/folder".to_string(), "target/folder".to_string()))
    }));

    let folder_only = CutOrigin {
        group: None,
        rows: vec![],
        folders: vec![(core, split_path("source/folder"))],
    };
    assert!(cut_move_plan(&rows, &folder_only, core, &split_path("source/folder")).is_empty());
    assert!(
        cut_move_plan(
            &rows,
            &folder_only,
            core,
            &split_path("source/folder/nested")
        )
        .is_empty()
    );
}

/// #1256: a copy is dated on the target core's own wall clock, to the minute, in MoonBot's
/// `yyyy-mm-dd hh:nn` form. Catches dropping the offset (UTC on a +03:00 core), applying it with
/// the wrong sign, rounding the seconds up, and an offset that carries the date across midnight.
#[test]
fn a_new_strategy_is_dated_on_the_cores_wall_clock() {
    // 2026-11-05 13:34:59 UTC.
    let now_ms = 1_793_885_699_000;
    assert_eq!(edit_date_now(now_ms, Some(3 * 3600)), "2026-11-05 16:34");
    assert_eq!(edit_date_now(now_ms, Some(0)), "2026-11-05 13:34");
    assert_eq!(edit_date_now(now_ms, Some(-8 * 3600)), "2026-11-05 05:34");
    // 2026-11-05 22:10:00 UTC on a +05:00 core is already the next day there.
    assert_eq!(
        edit_date_now(1_793_916_600_000, Some(5 * 3600)),
        "2026-11-06 03:10"
    );
}

/// Each reason a paste placed nothing is told apart, so none borrows another's wording (#543).
#[test]
fn a_paste_block_names_the_real_reason() {
    let chapter = "##Begin_Partial\r\n#Chapters=Stops\r\nStopLoss=-2\r\n##End_Partial";
    let strategy = "##Begin_Strategy\r\nActive=0\r\nStrategyName=A\r\n##End_Strategy";
    assert_eq!(PasteBlock::of(None), PasteBlock::Empty);
    assert_eq!(PasteBlock::of(Some("  \r\n")), PasteBlock::Empty);
    assert_eq!(PasteBlock::of(Some(chapter)), PasteBlock::Section);
    assert_eq!(
        PasteBlock::of(Some(strategy)),
        PasteBlock::NotForCore,
        "a strategy the core refused is still a strategy"
    );
    assert_eq!(PasteBlock::of(Some("hello")), PasteBlock::Unrecognized);
}

#[test]
fn an_empty_folder_still_has_a_move_even_without_server_folders() {
    let src = MoveSources::Folders(vec![split_path("before/empty")]);
    assert_eq!(
        move_to_folder_plan(&[], &src, &split_path("after")),
        vec![MoveIntent {
            moves: vec![],
            rebase: Some(("before/empty".into(), "after/empty".into()))
        }]
    );
    assert!(move_to_folder_plan(&[], &src, &split_path("before")).is_empty());
    let rows = [row(12, "test", "before", false)];
    assert!(
        move_to_folder_plan(
            &rows,
            &MoveSources::Strategies(vec![12]),
            &split_path("before")
        )
        .is_empty()
    );
}
