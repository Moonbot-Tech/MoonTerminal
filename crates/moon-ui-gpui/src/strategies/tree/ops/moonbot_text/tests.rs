//! Message-format regressions for strategy exports and folder batches pasted from MoonBot.

use super::{
    PartialClip, draft_from_grid, expand_magnitude, grid_text, parse, parse_partial, write,
    write_partial,
};
use crate::strategies::tree::ops::{
    ClipItem, Clipboard, clipboard_matches_internal, make_clipboard, resolve_clipboard,
};
use moon_core::feed::{SchemaField, SchemaFieldUi, SchemaKind, SchemaSection};
use moon_strategy_ops::plan::paste_plan;
use std::collections::HashSet;

/// Reduced reproduction of the user's standalone MoonHook export, retaining literal field syntax.
const HOOK: &str = "##Begin_Strategy
Active=0
FVersion=12
StrategyName=HOOK_01 - SHARP SPIKE REBOUNDS [DJM5KYPJ]
LastEditDate=2026-09-10 12:00
SignalType=MoonHook
EmulatorMode=NO
SilentNoCharts=YES
HookDetectDepth=1.6
CoinsWhiteList=
StopLoss=-0.55
Comment=literal \\n and a=b
##End_Strategy";

/// Reduced reproduction of the second strategy in the user's folder export.
const DROPS: &str = "##Begin_Strategy
Active=0
StrategyName=DROPS_01 - SHARP SPIKE REBOUNDS [WNA7QX76]
Comment=Каскадный сброс 3.2% за 6с
SignalType=DropsDetection
DropsMaxTime=6
DropsPriceDelta=3.2
MaxPosition=0
##End_Strategy";

/// Destination schema exposes protocol ordinals separately from display names.
fn kinds() -> Vec<SchemaKind> {
    vec![
        SchemaKind {
            ordinal: 20,
            name: "MoonHook".into(),
            sections: vec![],
        },
        SchemaKind {
            ordinal: 2,
            name: "Drops".into(),
            sections: vec![],
        },
        SchemaKind {
            ordinal: 19,
            name: "ChartWall".into(),
            sections: vec![],
        },
    ]
}

/// A MoonBot message that names the hidden kind must not create it, alone or beside a valid row.
#[test]
fn chart_wall_moonbot_exports_are_rejected_atomically() {
    let hidden = HOOK.replace("SignalType=MoonHook", "SignalType=ChartWall");
    assert_eq!(parse(&hidden, &kinds()), None);
    assert_eq!(parse(&format!("{HOOK}\n{hidden}"), &kinds()), None);
    assert_eq!(resolve_clipboard(None, Some(&hidden), &kinds()), None);
}

/// Literal values must survive external parsing rather than taking the internal unescape path.
#[test]
fn standalone_export_keeps_kind_name_and_literal_fields() {
    let clip = resolve_clipboard(None, Some(&HOOK.replace('\n', "\r\n")), &kinds()).unwrap();
    assert_eq!(clip.len(), 1);
    assert_eq!(clip[0].kind_ordinal, 20);
    assert_eq!(clip[0].name, "HOOK_01 - SHARP SPIKE REBOUNDS [DJM5KYPJ]");
    assert!(clip[0].rel_path.is_empty());
    assert_eq!(clip[0].src, None);
    for (key, value) in [
        ("StopLoss", "-0.55"),
        ("CoinsWhiteList", ""),
        ("Comment", "literal \\n and a=b"),
        ("SilentNoCharts", "YES"),
    ] {
        assert!(clip[0].fields.contains(&(key.into(), value.into())));
    }
}

/// A slash inside the exported folder name stays in that one folder: the destination path quotes it
/// (MoonBot 7.74 F6+), and both strategies land beneath it.
#[test]
fn folder_export_pastes_both_strategies_under_the_named_folder() {
    let text =
        format!("#Begin_Folder SPIKE / SHARP SPIKE REBOUNDS LLM\n{HOOK}\n{DROPS}\n#End_Folder ");
    let clip = resolve_clipboard(None, Some(&text), &kinds()).unwrap();
    assert_eq!(clip.len(), 2);
    assert_eq!(clip[1].kind_ordinal, 2);
    assert_eq!(clip[1].rel_path, ["SPIKE / SHARP SPIKE REBOUNDS LLM"]);
    let plan = paste_plan(&clip, &["Destination".into()], &HashSet::new());
    assert_eq!(plan.len(), 2);
    for item in &plan {
        assert_eq!(
            item.folder_path,
            r#"Destination/"SPIKE / SHARP SPIKE REBOUNDS LLM""#
        );
        assert_eq!(item.insert_after, None);
    }
    assert!(
        plan[1]
            .fields
            .contains(&("Comment".into(), "Каскадный сброс 3.2% за 6с".into()))
    );
}

/// Nested folder boundaries and message code fences must not become fields or lose siblings.
#[test]
fn fenced_nested_folders_preserve_each_strategy_placement() {
    let text = format!(
        "\u{feff}```ini\n#Begin_Folder Parent\n#Begin_Folder Child\n{HOOK}\n#End_Folder\n{DROPS}\n#End_Folder\n```"
    );
    let clip = parse(&text, &kinds()).unwrap();
    assert_eq!(clip[0].rel_path, ["Parent", "Child"]);
    assert_eq!(clip[1].rel_path, ["Parent"]);
}

/// Never create a partial folder or silently infer a kind when a message was truncated or unknown.
#[test]
fn malformed_batch_never_returns_its_valid_prefix() {
    for text in [
        format!("{HOOK}\n##Begin_Strategy\nStrategyName=unfinished"),
        format!("#Begin_Folder missing_end\n{HOOK}"),
        format!("{HOOK}\n#End_Folder"),
        format!(
            "{HOOK}\n{}",
            DROPS.replace("DropsDetection", "UnknownFutureType")
        ),
        HOOK.replace("StrategyName=", "MissingName="),
        HOOK.replace("Active=0", "Active=0\nActive=1"),
    ] {
        assert!(
            parse(&text, &kinds()).is_none(),
            "accepted malformed batch: {text}"
        );
    }
}

/// A fresh external copy supersedes retained local text; an unchanged local copy keeps its anchor.
#[test]
fn external_clipboard_supersedes_old_local_copy_without_losing_unchanged_anchors() {
    let mut items = parse(HOOK, &kinds()).unwrap();
    items[0].src = Some((7, 42));
    let local: Clipboard = make_clipboard(vec![(items[0].clone(), None)]);
    let external = resolve_clipboard(Some(&local), Some(DROPS), &kinds()).unwrap();
    assert_eq!(
        external[0].name,
        "DROPS_01 - SHARP SPIKE REBOUNDS [WNA7QX76]"
    );
    assert_eq!(external[0].src, None);
    // The system clipboard may hand the text back with either line break.
    let own_text = local.text.replace("\r\n", "\n");
    assert!(clipboard_matches_internal(Some(&local), Some(&own_text)));
    assert!(clipboard_matches_internal(Some(&local), Some(&local.text)));
    assert!(!clipboard_matches_internal(Some(&local), Some(DROPS)));
    assert!(!clipboard_matches_internal(
        Some(&local),
        Some("unrelated message")
    ));
    assert_eq!(
        resolve_clipboard(Some(&local), Some(&own_text), &kinds()),
        Some(items.clone())
    );
    assert_eq!(
        resolve_clipboard(Some(&local), None, &kinds()),
        Some(items.clone())
    );
    assert!(resolve_clipboard(Some(&local), Some("unrelated message"), &kinds()).is_none());
    assert!(resolve_clipboard(Some(&local), Some("##Begin_Strategy"), &kinds()).is_none());
}

/// The volume and delta lines of the user's MainShotL export, exactly as MoonBot's grid printed
/// them — the eleven fields the core's parser refused on 2026-09-17 — beside a string field that
/// happens to look like one of them.
const SHOT: &str = "##Begin_Strategy
StrategyName=MainShotL
SignalType=MoonShot
MinVolume=1400000
MaxVolume=100000M
MaxHourlyVolume=1000M
MinHourlyVolFast=30k
MaxHourlyVolFast=1000000M
Delta_3h_Max=1E11k
Delta2_Max=20.00k
Delta3_Max=1000000.00k
Delta_BTC_24_Max=5E08k
Delta_Market_Max=1E09k
MinuteVolDeltaMax=62.00
Comment=10k
Unknown_Field=10k
##End_Strategy";

fn field(name: &str, type_name: &str) -> SchemaField {
    SchemaField {
        name: name.into(),
        type_name: type_name.into(),
        ui: SchemaFieldUi::Edit,
        picklist: vec![],
        default: None,
    }
}

/// A MoonShot kind whose schema types the fields the way the live core does.
fn shot_kinds() -> Vec<SchemaKind> {
    vec![SchemaKind {
        ordinal: 6,
        name: "MoonShot".into(),
        sections: vec![SchemaSection {
            title: "Filters / Volume".into(),
            fields: vec![
                field("MinVolume", "Int64"),
                field("MaxVolume", "Int64"),
                field("MaxHourlyVolume", "Int64"),
                field("MinHourlyVolFast", "Int64"),
                field("MaxHourlyVolFast", "Int64"),
                field("Delta_3h_Max", "Double"),
                field("Delta2_Max", "Double"),
                field("Delta3_Max", "Double"),
                field("Delta_BTC_24_Max", "Double"),
                field("Delta_Market_Max", "Double"),
                field("MinuteVolDeltaMax", "Double"),
                field("Comment", "String"),
            ],
        }],
    }]
}

/// Every suffixed number lands as the value the core echoed after the same export was pasted into
/// MoonBot itself; a string field and a field the schema does not know keep their text.
#[test]
fn grid_magnitude_suffixes_expand_to_the_core_values() {
    let clip = parse(SHOT, &shot_kinds()).unwrap();
    for (key, value) in [
        ("MinVolume", "1400000"),
        ("MaxVolume", "100000000000"),
        ("MaxHourlyVolume", "1000000000"),
        ("MinHourlyVolFast", "30000"),
        ("MaxHourlyVolFast", "1000000000000"),
        ("Delta_3h_Max", "100000000000000"),
        ("Delta2_Max", "20000"),
        ("Delta3_Max", "1000000000"),
        ("Delta_BTC_24_Max", "500000000000"),
        ("Delta_Market_Max", "1000000000000"),
        ("MinuteVolDeltaMax", "62.00"),
        ("Comment", "10k"),
        ("Unknown_Field", "10k"),
    ] {
        assert!(
            clip[0].fields.contains(&(key.into(), value.into())),
            "{key}: {:?}",
            clip[0].fields.iter().find(|(k, _)| k == key)
        );
    }
}

/// The expansion is exact decimal arithmetic, and anything that is not a number with a suffix is
/// left for the field parser to refuse.
#[test]
fn magnitude_expansion_is_exact_and_refuses_non_numbers() {
    for (raw, expected) in [
        ("0.1k", "100"),
        ("1.5k", "1500"),
        ("-1.5k", "-1500"),
        ("1,5k", "1500"),
        ("0.0001k", "0.1"),
        ("1E-5k", "0.01"),
        ("1.2345k", "1234.5"),
        ("0k", "0"),
        ("-0k", "0"),
        (" 7M ", "7000000"),
        ("2.5M", "2500000"),
        ("12K", "12000"),
        ("10m", "10000000"),
    ] {
        assert_eq!(expand_magnitude(raw).as_deref(), Some(expected), "{raw}");
    }
    for raw in [
        "",
        "k",
        "M",
        "1400000",
        "62.00",
        "YES",
        "abck",
        "1.2.3k",
        "1Ek",
        "1e400k",
        "1E-2147483648k",
        "1Gk",
        "--1k",
        "1k k",
    ] {
        assert_eq!(expand_magnitude(raw), None, "{raw}");
    }
}

/// The user's export: `SignalType=DropsDetection` is MoonBot's name for Drops, and `StrategyName`
/// is the row title. Stripping either here would create the strategy under the wrong kind or with
/// no name. Service keys stay in the clip; the create path drops them once it knows the schema.
const USER_EXPORT: &str = "\
#Begin_Folder DIPBUY - LONG REBOUND AFTER DROPS LLM
##Begin_Strategy
Active=0
FVersion=12
StrategyName=DROPS_02 - LONG REBOUND AFTER DROPS [94HQE5E7]
LastEditDate=2026-09-25 12:00
SignalType=DropsDetection
buyPrice=0.3
SellPrice=2.2
##End_Strategy
#End_Folder
";

#[test]
fn the_user_export_keeps_drops_detection_and_the_strategy_name() {
    let clip = parse(USER_EXPORT, &kinds()).expect("sample export");
    assert_eq!(clip.len(), 1);
    assert_eq!(clip[0].kind_ordinal, 2);
    assert_eq!(clip[0].kind, "Drops");
    assert_eq!(
        clip[0].name,
        "DROPS_02 - LONG REBOUND AFTER DROPS [94HQE5E7]"
    );
    assert!(
        clip[0]
            .fields
            .contains(&("SignalType".into(), "DropsDetection".into()))
    );
    assert!(clip[0].fields.contains(&("Active".into(), "0".into())));
    assert!(clip[0].fields.iter().any(|(key, _)| key == "FVersion"));
}

// --- Writing MoonBot's format (#884) ---------------------------------------

/// What MoonBot's strategy window does with a pasted text, reduced to the rules that decide
/// whether a strategy is created: the text must open with one of its four markers, every
/// `##Begin_Strategy` must stand at the start of its line and be followed by `Active=` with a
/// value it reads as a boolean, and `FVersion=` must be the line after that — without it MoonBot
/// upgrades the strategy as a version-0 one. Returns the strategy count it would create, `None`
/// when it would do nothing.
fn moonbot_would_paste(text: &str) -> Option<usize> {
    if ![
        "#Begin_Folder",
        "##Begin_Strategy",
        "##MultiSelection",
        "##Begin_Partial",
    ]
    .iter()
    .any(|marker| text.starts_with(marker))
    {
        return None;
    }
    let lines: Vec<&str> = text.lines().collect();
    let mut count = 0;
    for (at, line) in lines.iter().enumerate() {
        if !line.starts_with("##Begin_Strategy") {
            continue;
        }
        let active = lines.get(at + 1)?.trim().strip_prefix("Active=")?;
        if !["0", "1", "True", "False"].contains(&active.trim()) {
            return None;
        }
        lines.get(at + 2)?.trim().strip_prefix("FVersion=")?;
        count += 1;
    }
    Some(count)
}

fn typed(name: &str, type_name: &str, default: Option<&str>) -> SchemaField {
    SchemaField {
        default: default.map(str::to_string),
        ..field(name, type_name)
    }
}

/// The Drops kind as a live core names it — schema kind names are MoonBot's `SignalType`
/// spellings — with the defaults the core's schema states.
fn live_drops() -> SchemaKind {
    SchemaKind {
        ordinal: 2,
        name: "DropsDetection".into(),
        sections: vec![SchemaSection {
            title: "Main".into(),
            fields: vec![
                typed("StrategyName", "String", None),
                typed("Comment", "String", None),
                typed("SignalType", "String", Some("DropsDetection")),
                typed("UseStopLoss", "Bool", Some("Yes")),
                typed("StopLoss", "Double", Some("-5")),
                typed("DropsMaxTime", "Int32", None),
                typed("DropsPriceDelta", "Double", Some("2")),
                typed("EmulatorMode", "Bool", None),
                typed("MaxPosition", "Double", Some("1")),
            ],
        }],
    }
}

fn live_hook() -> SchemaKind {
    SchemaKind {
        ordinal: 20,
        name: "MoonHook".into(),
        sections: vec![SchemaSection {
            title: "Main".into(),
            fields: vec![
                typed("StrategyName", "String", None),
                typed("SignalType", "String", Some("DropsDetection")),
                typed("HookDetectDepth", "Double", None),
                typed("SilentNoCharts", "Bool", None),
            ],
        }],
    }
}

/// A Drops row as the core sends it: every field at its default is absent, `SignalType` included.
fn drops_item(name: &str, rel_path: &[&str]) -> ClipItem {
    ClipItem {
        kind_ordinal: 2,
        kind: "Drops".into(),
        name: name.into(),
        rel_path: rel_path.iter().map(|s| s.to_string()).collect(),
        fields: vec![
            ("StrategyName".into(), name.into()),
            ("Comment".into(), "first line\nsecond line".into()),
            ("DropsMaxTime".into(), "6".into()),
            ("EmulatorMode".into(), "Yes".into()),
        ],
        src: None,
        checked: false,
    }
}

fn hook_item(name: &str, rel_path: &[&str]) -> ClipItem {
    ClipItem {
        kind_ordinal: 20,
        kind: "MoonHook".into(),
        name: name.into(),
        rel_path: rel_path.iter().map(|s| s.to_string()).collect(),
        fields: vec![
            ("StrategyName".into(), name.into()),
            ("SignalType".into(), "MoonHook".into()),
            ("HookDetectDepth".into(), "1.6".into()),
        ],
        src: None,
        checked: false,
    }
}

/// The folder from the report in #884, written the way MoonBot's own folder export is: nested
/// `#Begin_Folder` lines, a header of `Active` then `FVersion`, the short copy of the fields, and
/// the fields MoonBot always writes filled from the schema where the row omits its default.
///
/// Plausible edits this catches: `Active` moved below a field or dropped (MoonBot then refuses
/// the strategy), `FVersion` dropped (MoonBot rewrites parameters as for a version-0 strategy),
/// `SignalType` left out of a Drops row, or every schema default written instead of the short copy.
#[test]
fn a_folder_is_written_as_moonbots_folder_export() {
    let drops = live_drops();
    let item = drops_item("DROPS_01", &["HookTrigShot", "1.5%", "SShot 1.5%"]);
    let text = write(&[(&item, Some(&drops))]);
    let expected = [
        "#Begin_Folder HookTrigShot",
        "#Begin_Folder 1.5%",
        "#Begin_Folder SShot 1.5%",
        "##Begin_Strategy",
        "   Active=0",
        "   FVersion=12",
        "  StrategyName=DROPS_01",
        "  Comment=first line second line",
        "  SignalType=DropsDetection",
        "  DropsMaxTime=6",
        "  EmulatorMode=YES",
        "  UseStopLoss=YES",
        "  StopLoss=-5",
        "  DropsPriceDelta=2",
        "##End_Strategy",
        "#End_Folder",
        "#End_Folder",
        "#End_Folder",
        "",
    ]
    .join("\r\n");
    assert_eq!(text, expected);
    assert_eq!(moonbot_would_paste(&text), Some(1));
}

/// Each shape of copy opens with the marker MoonBot's paste dispatches on.
///
/// Plausible edits this catches: two loose strategies written without `##MultiSelection` (MoonBot
/// then takes only the first), or a whole core written with a loose strategy first (MoonBot reads
/// a folder text only when it opens with a folder, so nothing at all would be pasted).
#[test]
fn every_copy_shape_opens_with_a_marker_moonbot_pastes() {
    let (drops, hook) = (live_drops(), live_hook());
    let one = hook_item("ONE", &[]);
    let two = drops_item("TWO", &[]);
    let nested = hook_item("NESTED", &["Folder"]);

    let single = write(&[(&one, Some(&hook))]);
    assert!(single.starts_with("##Begin_Strategy\r\n"));
    assert_eq!(moonbot_would_paste(&single), Some(1));

    let several = write(&[(&one, Some(&hook)), (&two, Some(&drops))]);
    assert!(several.starts_with("##MultiSelection\r\n##Begin_Strategy\r\n"));
    assert_eq!(moonbot_would_paste(&several), Some(2));

    let core = write(&[
        (&one, Some(&hook)),
        (&nested, Some(&hook)),
        (&two, Some(&drops)),
    ]);
    assert!(core.starts_with("#Begin_Folder Folder\r\n"), "{core}");
    let folder_end = core.find("#End_Folder").unwrap();
    let one_at = core.find("StrategyName=ONE").unwrap();
    assert!(one_at > folder_end);
    assert!(core.find("StrategyName=TWO").unwrap() > one_at);
    assert_eq!(moonbot_would_paste(&core), Some(3));
}

/// What a copy writes pastes back into a terminal as the same strategies in the same folders, and
/// the copy that wrote it still recognises it as its own.
///
/// Plausible edits this catches: the writer and the reader drifting apart (a marker spelled
/// differently, `##MultiSelection` refused on paste), or a folder name with a spaced slash split
/// in two on the way back.
#[test]
fn a_written_copy_pastes_back_unchanged() {
    let kinds = vec![live_drops(), live_hook()];
    let items = vec![
        hook_item("HOOK", &[]),
        drops_item("DROPS", &["SPIKE / SHARP", "Inner"]),
        hook_item("SECOND", &["SPIKE / SHARP"]),
        drops_item("LOOSE", &[]),
    ];
    let own = make_clipboard(
        items
            .iter()
            .map(|item| {
                let kind = kinds.iter().find(|k| k.ordinal == item.kind_ordinal);
                (item.clone(), kind)
            })
            .collect(),
    );
    assert!(clipboard_matches_internal(Some(&own), Some(&own.text)));
    assert_eq!(
        resolve_clipboard(Some(&own), Some(&own.text), &kinds),
        Some(items.clone()),
        "the copy itself keeps its exact items"
    );

    let pasted = resolve_clipboard(None, Some(&own.text), &kinds).expect("a terminal pastes it");
    let summary = |clip: &[ClipItem]| -> Vec<(u8, String, Vec<String>)> {
        let mut out: Vec<_> = clip
            .iter()
            .map(|i| (i.kind_ordinal, i.name.clone(), i.rel_path.clone()))
            .collect();
        out.sort();
        out
    };
    assert_eq!(summary(&pasted), summary(&items));
    let hook = pasted.iter().find(|i| i.name == "HOOK").unwrap();
    assert!(
        hook.fields
            .contains(&("HookDetectDepth".into(), "1.6".into()))
    );

    // The shape of MoonBot's own multi-strategy copy, which the terminal now also takes.
    let multi = write(&[(&items[0], Some(&kinds[1])), (&items[3], Some(&kinds[0]))]);
    let pasted = parse(&multi, &kinds).expect("##MultiSelection pastes");
    assert_eq!(pasted.len(), 2);
}

/// MoonBot loads a strategy whose text has no `SignalType` line as its default kind, Drops; a
/// copy written without a schema at hand produces exactly that text for a Drops row.
#[test]
fn a_strategy_without_signal_type_pastes_as_drops() {
    let item = drops_item("NO_SCHEMA", &[]);
    let text = write(&[(&item, None)]);
    assert!(!text.contains("SignalType="));
    let pasted = parse(&text, &[live_drops()]).expect("pastes as MoonBot's default kind");
    assert_eq!(pasted[0].kind_ordinal, 2);
}

/// MoonBot's «Copy Chapter» on Stops followed by «Add Chapter» on Sell order, byte for byte as
/// its clipboard holds it: CRLF, unindented field lines, and no line break after the end marker.
const MB_CHAPTERS: &str = "##Begin_Partial\r\n#Chapters=Stops, Sell order\r\nUseStopLoss=YES\r\nStopLoss=-2.5000\r\nSellPrice=1.20\r\nVolLongInterval=30k\r\n##End_Partial";

#[test]
fn moonbot_chapter_copy_parses_with_its_fields_in_order() {
    let clip = parse_partial(MB_CHAPTERS).expect("MoonBot's own chapter clipboard");
    assert_eq!(clip.chapters, "Stops, Sell order");
    let names: Vec<&str> = clip.fields.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        ["UseStopLoss", "StopLoss", "SellPrice", "VolLongInterval"]
    );
    assert_eq!(clip.fields[1].1, "-2.5000");
}

#[test]
fn written_chapter_text_keeps_the_shape_moonbot_reads() {
    // MoonBot compares the first line whole, requires the chapter line second, and matches a
    // field by the text before `=`: an indent there would make it drop the field silently.
    let clip = PartialClip {
        chapters: "Stops".into(),
        fields: vec![
            ("UseStopLoss".into(), "YES".into()),
            ("Comment".into(), "two\nlines".into()),
        ],
    };
    let text = write_partial(&clip);
    let lines: Vec<&str> = text.split("\r\n").collect();
    assert_eq!(
        lines,
        [
            "##Begin_Partial",
            "#Chapters=Stops",
            "UseStopLoss=YES",
            "Comment=two lines",
            "##End_Partial"
        ]
    );
    assert_eq!(
        parse_partial(&text).map(|c| c.fields.len()),
        Some(2),
        "the terminal reads back what it wrote"
    );
}

#[test]
fn chapter_parse_refuses_what_is_not_a_chapter_clipboard() {
    assert!(
        parse_partial(HOOK).is_none(),
        "a whole strategy is not a section"
    );
    assert!(parse_partial("##Begin_Partial\r\nStopLoss=1\r\n##End_Partial").is_none());
    assert!(parse_partial("##Begin_Partial\r\n#Chapters=\r\nStopLoss=1").is_none());
    assert!(parse_partial("##Begin_Partial\r\n#Chapters=Stops\r\n##End_Partial").is_none());
    assert!(
        parse_partial("##Begin_Partial\r\n#Chapters=Stops\r\nStopLoss=1\r\nbroken line").is_none(),
        "a malformed line rejects the whole text instead of applying the lines before it"
    );
}

#[test]
fn chapter_parse_keeps_the_first_value_and_stops_at_the_end_marker() {
    let text = "```\n##Begin_Partial\n#chapters=Stops\nStopLoss=-1\nstoploss=-9\n##End_Partial\nTail=1\n```";
    let clip = parse_partial(text).expect("fenced, case-insensitive markers");
    assert_eq!(
        clip.fields,
        vec![("StopLoss".to_string(), "-1".to_string())]
    );
}

#[test]
fn grid_values_become_the_drafts_the_editor_would_stage() {
    let size = field("VolLongInterval", "Double");
    assert_eq!(draft_from_grid(&size, "30k").as_deref(), Some("30000"));
    assert_eq!(draft_from_grid(&size, " 2.5 ").as_deref(), Some("2.5"));
    let check = field("UseStopLoss", "Bool");
    assert_eq!(draft_from_grid(&check, "YES").as_deref(), Some("Yes"));
    assert_eq!(draft_from_grid(&check, "0").as_deref(), Some("No"));
    assert_eq!(draft_from_grid(&check, "maybe"), None);
    let text = field("Comment", "String");
    assert_eq!(draft_from_grid(&text, "10k").as_deref(), Some("10k"));
    assert_eq!(
        grid_text(&check, "Yes"),
        "YES",
        "MoonBot's spelling on copy"
    );
}

#[test]
fn an_unchecked_box_without_a_default_is_copied_as_no() {
    // The core omits a field equal to its zero default, so the panel reads such a box as "".
    let check = field("UseStopLoss", "Bool");
    assert_eq!(grid_text(&check, ""), "NO");
    assert_eq!(draft_from_grid(&check, "").as_deref(), Some("No"));
    assert_eq!(grid_text(&field("StopLoss", "Double"), ""), "0");
    assert_eq!(grid_text(&field("Comment", "String"), ""), "");
}
