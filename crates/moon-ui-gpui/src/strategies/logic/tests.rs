//! Unit tests for the folder-count accumulator and the selection-pruning visibility filter.
//!
//! The oracle is [`naive_folder_counts`], a straightforward scan of every strategy for each
//! folder. Its algorithm and traversal order are independent of the accumulator, so agreement
//! between them checks the result rather than restating the implementation.

use std::collections::{HashMap, HashSet};

use moon_core::feed::{ExchangeId, StrategyRow};
use moon_core::session::core_order::ExchangeSection;
use moon_core::session::{CoreId, CoreStore};
use moon_core::strat_db::stats::HeadRow;
use moon_core::venue::CoreVenue;

use super::{
    FolderChecks, FolderCounts, StrategyRowCache, filter_hidden_keys, subtree_check_targets,
    subtree_displayed_all_checked, subtree_folder_paths, visible_strategy_keys,
};
use crate::strategies::filter::{PreparedFilter, StrategyFilter};
use moon_core::feed::strategy_path::path_segments;

/// Returns whether one row sits at or below a folder prefix, spelled out segment by segment.
///
/// The oracles' shared half. It stays a hand-written scan over [`path_segments`] rather than a call
/// to the production predicate, or the tests below would compare an expression with itself.
fn naive_under(row: &StrategyRow, prefix: &[String]) -> bool {
    let parts: Vec<String> = path_segments(&row.folder_path).collect();
    parts.len() >= prefix.len() && prefix.iter().zip(parts.iter()).all(|(a, b)| a == b)
}

/// Counts strategies at or below `prefix` by rescanning the whole list as a test-only oracle.
fn naive_folder_counts(
    strategies: &[StrategyRow],
    filter: &PreparedFilter,
    prefix: &[String],
) -> (usize, usize) {
    let mut active = 0;
    let mut total = 0;
    for r in strategies {
        if !filter.counts(r) || !naive_under(r, prefix) {
            continue;
        }
        total += 1;
        if r.checked {
            active += 1;
        }
    }
    (active, total)
}

/// Builds a strategy row with explicit values for every input used by folder counting.
fn row(id: u64, folder_path: &str, kind_ordinal: u8, is_short: bool, checked: bool) -> StrategyRow {
    StrategyRow {
        id,
        name: format!("s{id}"),
        kind: "Test".to_string(),
        kind_ordinal,
        folder_path: folder_path.to_string(),
        last_edit_ms: 0,
        active: Some(checked),
        checked,
        is_short,
        fields: Vec::new(),
    }
}

/// Paths chosen to exercise every branch of `path_segments`: plain nesting, a slash with a
/// whitespace neighbour (ONE folder in MoonBot), doubled and edge separators, a literal
/// backslash, and a strategy sitting directly at a folder that also has children.
fn corpus() -> Vec<StrategyRow> {
    vec![
        row(1, "", 0, false, true),
        row(2, "a", 0, false, true),
        row(3, "a", 1, true, false),
        row(4, "a/b", 0, false, true),
        row(5, "a/b/c", 0, false, false),
        row(6, "a/b/c", 1, false, true),
        row(7, r#""EMA / ORGANIC""#, 0, false, true),
        row(8, r#""EMA / ORGANIC"/deep"#, 0, true, true),
        row(9, "/a", 0, false, false),
        row(10, "a//b", 0, false, true),
        row(11, "a\\b", 1, true, true),
        row(12, r#""a/ b""#, 0, false, true),
        row(13, " /a", 0, false, true),
        row(14, "z", 0, false, false),
    ]
}

/// Every folder prefix the corpus can produce, plus prefixes that no strategy occupies.
fn prefixes() -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = vec![
        Vec::new(),
        vec!["a".into()],
        vec!["a".into(), "b".into()],
        vec!["a".into(), "b".into(), "c".into()],
        vec![r"a\b".into()],
        vec!["EMA / ORGANIC".into()],
        vec!["EMA / ORGANIC".into(), "deep".into()],
        vec!["z".into()],
        vec!["a/ b".into()],
        vec![" /a".into()],
        // Occupied by nothing: a UI-only folder created before its first strategy.
        vec!["ghost".into()],
        vec!["a".into(), "ghost".into()],
    ];
    out.sort();
    out
}

/// Feeds every row, exactly as `tree::moon::build` does: the kind/direction gate lives inside
/// `add`, so pre-filtering here would hide a regression in that gate.
fn accumulate(rows: &[StrategyRow], filter: &PreparedFilter) -> FolderCounts {
    let mut counts = FolderCounts::default();
    for (at, r) in rows.iter().enumerate() {
        counts.add(r, filter, at);
    }
    counts
}

/// Builds a prepared filter with independently chosen values for each ROW-level dimension.
///
/// The exchange filter takes no parameter: it never reaches [`PreparedFilter`], because it selects
/// whole cores and the folder counts under test are per core.
fn filter(search: &str, kind: Option<u8>, dir: Option<bool>, active_only: bool) -> PreparedFilter {
    StrategyFilter {
        search: search.to_string(),
        kind,
        dir,
        exchange: None,
        active_only,
        quick: None,
    }
    .prepare()
}

/// Changing `FolderCounts::add` prefix accumulation would corrupt folder count captions.
#[test]
fn the_accumulator_agrees_with_the_naive_scan_for_every_prefix() {
    let rows = corpus();
    // Cross the corpus with the filter combinations that counting actually honours.
    for (kind, dir) in [
        (None, None),
        (Some(0), None),
        (Some(1), None),
        (None, Some(true)),
        (None, Some(false)),
        (Some(0), Some(false)),
        (Some(1), Some(true)),
        (Some(7), None),
    ] {
        let f = filter("", kind, dir, false);
        let counts = accumulate(&rows, &f);
        for prefix in prefixes() {
            let want = naive_folder_counts(&rows, &f, &prefix);
            let got = if prefix.is_empty() {
                counts.root()
            } else {
                counts.for_path(&moon_core::feed::strategy_path::join_path(&prefix))
            };
            assert_eq!(
                got, want,
                "prefix {prefix:?} under kind={kind:?} dir={dir:?}"
            );
        }
    }
}

/// Applying the search gate in `FolderCounts::add` would shrink captions while filtering.
#[test]
fn counting_ignores_the_search_text() {
    // The accumulator applies its own gate, so a search matching nothing must leave every folder
    // caption untouched.
    let rows = corpus();
    let plain = accumulate(&rows, &filter("", None, None, false));
    let noisy = accumulate(&rows, &filter("no-such-name", None, None, false));
    assert_eq!(plain.root(), noisy.root());
    for prefix in prefixes() {
        let key = moon_core::feed::strategy_path::join_path(&prefix);
        assert_eq!(plain.for_path(&key), noisy.for_path(&key), "prefix {key}");
    }
}

/// Returning a nonzero fallback from `FolderCounts::for_path` would mislabel empty UI folders.
#[test]
fn an_unoccupied_folder_counts_zero() {
    let counts = accumulate(&corpus(), &filter("", None, None, false));
    assert_eq!(counts.for_path("ghost"), (0, 0));
    assert_eq!(counts.for_path("a/ghost"), (0, 0));
}

/// Omitting an accepted row from `FolderCounts::root` would undercount the core caption.
#[test]
fn the_root_counts_every_filtered_strategy() {
    // The core's own caption reads `root()`, which must equal what the naive scan reports for the
    // empty prefix — the oracle, not a recount of the same predicate.
    let rows = corpus();
    let f = filter("", Some(0), None, false);
    assert_eq!(
        accumulate(&rows, &f).root(),
        naive_folder_counts(&rows, &f, &[])
    );
}

/// Counting only descendants in `FolderCounts::add` would omit direct rows from ancestor captions.
#[test]
fn a_strategy_at_a_folder_counts_in_that_folder_and_its_ancestors() {
    // Row 4 sits directly in `a/b`, which also has the child `a/b/c`.
    let rows = vec![
        row(4, "a/b", 0, false, true),
        row(5, "a/b/c", 0, false, true),
    ];
    let counts = accumulate(&rows, &filter("", None, None, false));
    assert_eq!(counts.for_path("a/b"), (2, 2));
    assert_eq!(counts.for_path("a/b/c"), (1, 1));
    assert_eq!(counts.for_path("a"), (2, 2));
    assert_eq!(counts.root(), (2, 2));
}

/// Adding active-only visibility to `FolderCounts::add` would reduce the core and folder totals
/// when unchecked rows are hidden, so captions would stop describing the configured strategy set.
#[test]
fn counting_ignores_active_only_visibility() {
    let rows = vec![
        row(1, "folder", 0, false, true),
        row(2, "folder", 0, false, false),
    ];
    let counts = accumulate(&rows, &filter("", None, None, true));
    assert_eq!(counts.root(), (1, 2));
    assert_eq!(counts.for_path("folder"), (1, 2));
}

/// Changing the joined count key independently of `path_segments` would attach counts to wrong folders.
#[test]
fn the_joined_key_round_trips_through_the_window_splitter() {
    // The accumulator keys folders by the joined prefix while the tree keys them by the same
    // join; both must re-split to the segments they were built from, or a folder's caption would
    // read another folder's numbers.
    for r in corpus() {
        let segs: Vec<String> = path_segments(&r.folder_path).collect();
        let joined = moon_core::feed::strategy_path::join_path(&segs);
        let resplit: Vec<String> = path_segments(&joined).collect();
        assert_eq!(segs, resplit, "path {:?}", r.folder_path);
    }
}

/// `logic.rs:selected_keys` returning the retained set unchanged would let a hidden Classic
/// selection drive copy, delete, version, parameter, or edit actions on another core in Auto mode.
#[test]
fn hidden_classic_selection_cannot_drive_auto_actions() {
    let retained = vec![(11, 101), (22, 202), (11, 303)];

    assert_eq!(
        visible_strategy_keys(retained.clone(), Some(&[22])),
        vec![(22, 202)]
    );
    assert_eq!(retained, vec![(11, 101), (22, 202), (11, 303)]);
    assert_eq!(
        visible_strategy_keys(retained.clone(), None),
        retained,
        "Classic must restore the retained selection unchanged"
    );

    let logic = include_str!("../logic.rs");
    let selected_keys = logic
        .split("pub(super) fn selected_keys(")
        .nth(1)
        .and_then(|tail| tail.split("\n}").next())
        .expect("effective selection adapter must exist");
    assert!(selected_keys.contains("visible_strategy_keys"));

    let actions = include_str!("../actions.rs");
    assert!(actions.contains("strategy_action_authorized"));
    assert!(actions.contains("pub(super) fn start_stop_plan"));
    assert!(actions.contains("field_edit_plan_authorized"));
    // The buttons still dispatch a plan built during the frame that rendered them, rather than one
    // resolved at click time — it now comes from the pane cache. Only that link is asserted here;
    // `tree::pane_cache::tests` owns the rest of the chain, and this test is about authority.
    assert!(include_str!("../tree/mod.rs").contains("pane.plan.clone()"));
    assert!(actions.contains("fn apply_start_stop("));
}

/// Lists what one bulk checkbox covers by rescanning the whole list, as a test-only oracle.
///
/// Membership is spelled out here independently of the production predicate: visibility comes from
/// `matches` (search and active-only included, unlike the counters), and the folder test compares
/// segments rather than string prefixes.
fn naive_check_targets(
    strategies: &[StrategyRow],
    filter: &PreparedFilter,
    prefix: &[String],
) -> Vec<(u64, bool)> {
    strategies
        .iter()
        .filter(|r| filter.matches(r) && naive_under(r, prefix))
        .map(|r| (r.id, r.checked))
        .collect()
}

/// A folder's bulk checkbox stages exactly the rows the tree drew under it — no more, because a
/// click that reached a filtered-out strategy would start something the user cannot see, and no
/// fewer, because a missed row leaves the folder half-applied.
#[test]
fn a_bulk_check_covers_exactly_the_visible_subtree() {
    let rows = corpus();
    for f in [
        filter("", None, None, false),
        filter("s4", None, None, false),
        filter("", Some(0), None, false),
        filter("", None, Some(true), false),
        filter("", None, None, true),
    ] {
        for prefix in prefixes() {
            assert_eq!(
                subtree_check_targets(&rows, &prefix, &f),
                naive_check_targets(&rows, &f, &prefix),
                "prefix {prefix:?}"
            );
        }
    }
}

/// The core root spells its subtree as the empty path, which must cover every visible row —
/// including the strategies sitting outside any folder. Reading the empty path as "no folder
/// matched" instead would make the core checkbox stage nothing at all.
#[test]
fn the_core_root_covers_every_visible_row() {
    let rows = corpus();
    let f = filter("", None, None, false);
    let all: Vec<(u64, bool)> = rows.iter().map(|r| (r.id, r.checked)).collect();

    assert_eq!(subtree_check_targets(&rows, &[], &f), all);
}

/// Folder coverage is compared segment by segment. Matching the joined path as a string prefix
/// would make `test` swallow `testing`, and one click would stage a sibling folder's strategies.
#[test]
fn a_folder_never_swallows_its_longer_sibling() {
    let rows = vec![
        row(1, "test", 0, false, false),
        row(2, "testing", 0, false, false),
        row(3, "test/inner", 0, false, false),
    ];
    let f = filter("", None, None, false);

    assert_eq!(
        subtree_check_targets(&rows, &["test".to_string()], &f),
        vec![(1, false), (3, false)]
    );
}

/// A click on a folder acts on the whole subtree, and the tree draws nested folders as rows of
/// their own: leaving their boxes alone shows a checked parent above unchecked children whose
/// strategies it just staged — the exact mismatch reported against the first cut of the feature.
#[test]
fn a_bulk_click_carries_every_folder_row_below_it() {
    let rows = vec![
        row(1, "test", 0, false, false),
        row(2, "test/emulators", 0, false, false),
        row(3, "test/reals/deep", 0, false, false),
        row(4, "other/inner", 0, false, false),
    ];
    let f = filter("", None, None, false);

    assert_eq!(
        subtree_folder_paths(&rows, &["test".to_string()], &f),
        vec![
            "test/emulators".to_string(),
            "test/reals".to_string(),
            "test/reals/deep".to_string(),
        ],
        "every descendant folder, including an intermediate one holding no strategy of its own"
    );
    assert_eq!(
        subtree_folder_paths(&rows, &[], &f),
        vec![
            "other".to_string(),
            "other/inner".to_string(),
            "test".to_string(),
            "test/emulators".to_string(),
            "test/reals".to_string(),
            "test/reals/deep".to_string(),
        ],
        "the core root carries every folder in the core"
    );
}

/// The carried folders come from the same visible rows the strategies do, so a search that hides a
/// whole subfolder must leave that folder's box out of the click as well.
#[test]
fn a_hidden_subfolder_is_not_carried() {
    let rows = vec![
        row(1, "test/emulators", 0, false, false),
        row(2, "test/reals", 0, false, false),
    ];

    assert_eq!(
        subtree_folder_paths(
            &rows,
            &["test".to_string()],
            &filter("s1", None, None, false)
        ),
        vec!["test/emulators".to_string()]
    );
}

/// Displayed checkbox for one covered strategy: staged overlay when present, else the server flag.
///
/// Built here so the derive tests below never read the expected tick from
/// [`subtree_displayed_all_checked`] itself.
fn displayed_vals(
    targets: &[(u64, bool)],
    staged: &HashMap<(u64, u64), bool>,
    core: u64,
) -> Vec<bool> {
    targets
        .iter()
        .map(|(id, server)| staged.get(&(core, *id)).copied().unwrap_or(*server))
        .collect()
}

/// Folder box is on only when coverage is non-empty and every displayed value is true.
///
/// Count comparison, not iterator `.all` / `.any`, so the named production edit of swapping those
/// two combinators cannot make the oracle agree with a wrong helper.
fn expect_all_checked(displayed: &[bool]) -> bool {
    !displayed.is_empty() && displayed.iter().filter(|v| **v).count() == displayed.len()
}

/// `logic.rs:subtree_displayed_all_checked` replacing `.all(` with `.any(` would tick a mixed
/// folder while at least one visible child checkbox is empty.
#[test]
fn a_mixed_folder_displays_unchecked() {
    let core = 11u64;
    let empty: HashMap<(u64, u64), bool> = HashMap::new();

    let mixed = [(1, true), (2, false)];
    let mixed_shown = displayed_vals(&mixed, &empty, core);
    assert_eq!(mixed_shown, vec![true, false]);
    assert!(
        !expect_all_checked(&mixed_shown),
        "oracle: mixed coverage is not all-checked"
    );
    assert!(
        !subtree_displayed_all_checked(&mixed, &empty, core),
        "a mixed folder box must stay empty"
    );

    let all_on = [(1, true), (2, true)];
    let all_shown = displayed_vals(&all_on, &empty, core);
    assert_eq!(all_shown, vec![true, true]);
    assert!(expect_all_checked(&all_shown));
    assert!(subtree_displayed_all_checked(&all_on, &empty, core));

    let mut overlay = HashMap::new();
    overlay.insert((core, 2), false);
    let overlay_mixed = [(1, true), (2, true)];
    let overlay_shown = displayed_vals(&overlay_mixed, &overlay, core);
    assert_eq!(overlay_shown, vec![true, false]);
    assert!(!expect_all_checked(&overlay_shown));
    assert!(
        !subtree_displayed_all_checked(&overlay_mixed, &overlay, core),
        "a staged-off child must uncheck the folder even when the server flags are all on"
    );
}

/// The core's list for the sound field is extended with the terminal's own sounds, never
/// replaced by them and never duplicated against them: the core's `BABYTOY` and the terminal's
/// embedded `babytoy` are one row, and a file only this terminal has is a new row.
///
/// Plausible breakage: returning the core's list as soon as it is non-empty — which it is, the
/// core sends its eighteen plus `NONE` — leaves every file in the terminal's folder out of the
/// strategy editor, which is the one place a strategy's sound is chosen.
#[test]
fn the_sound_field_merges_the_terminal_sounds_into_the_core_list() {
    let field = moon_core::feed::SchemaField {
        name: "SoundKind".to_string(),
        type_name: "String".to_string(),
        ui: moon_core::feed::SchemaFieldUi::Combo,
        // A core whose Moonbot knows one sound this terminal lacks, and spells another in its
        // own case.
        picklist: vec![
            "Alarm".to_string(),
            "babytoy".to_string(),
            "CoreOnly".to_string(),
            "NONE".to_string(),
        ],
        default: None,
    };
    let rows = super::effective_picklist(&field, "BABYTOY.wav");
    assert_eq!(
        &rows[..4],
        &["Alarm", "babytoy", "CoreOnly", "NONE"],
        "the core's list leads, in its order and spelling"
    );
    assert!(
        rows.iter().any(|r| r == "ding1"),
        "a sound the core did not list is appended from the terminal"
    );
    assert_eq!(
        rows.iter()
            .filter(|r| r.eq_ignore_ascii_case("babytoy"))
            .count(),
        1,
        "the terminal's copy of a core-listed sound is not a second row"
    );
    assert_eq!(
        rows.iter().filter(|r| *r == "NONE").count(),
        1,
        "the core's own NONE is not doubled"
    );
    assert!(
        !rows.iter().any(|r| r == "BABYTOY.wav"),
        "the stored value matches a row by stem and is not appended"
    );
    let bare = moon_core::feed::SchemaField {
        picklist: Vec::new(),
        ui: moon_core::feed::SchemaFieldUi::Edit,
        ..field
    };
    assert_eq!(
        super::field_control(&bare),
        super::FieldControl::Picklist,
        "a core that declares the sound field as plain text still gets the terminal's dropdown"
    );
    let rows = super::effective_picklist(&bare, "");
    assert_eq!(
        rows[0], "NONE",
        "with no core list, NONE leads the terminal's own"
    );
    assert!(rows.iter().any(|r| r == "ding1"));
}

/// A schema field of the given type, rendered as a text entry.
fn edit_field(type_name: &str) -> moon_core::feed::SchemaField {
    moon_core::feed::SchemaField {
        name: "MShotPrice".to_string(),
        type_name: type_name.to_string(),
        ui: moon_core::feed::SchemaFieldUi::Edit,
        picklist: Vec::new(),
        default: None,
    }
}

/// Reintroducing text heuristics would replace ordinary inputs and drop their caret.
/// Defaults exercise text-bearing schema metadata; draft text is excluded from the API entirely.
#[test]
fn memo_classification_keeps_plain_strings_single_line() {
    let long_name = "DROPS_01 - LONG REBOUND AFTER DROPS [XXXX0000]";
    assert_eq!(long_name.len(), 46);
    for name in ["StrategyName", "Comment", "ChannelName"] {
        let mut field = edit_field("String");
        field.name = name.to_string();
        for text in [
            "CORE_A",
            "(2) CORE_A",
            "CORE_A (",
            "CORE_A )",
            "CORE_A <",
            "CORE_A >",
            "CORE_A &",
            "CORE_A |",
            long_name,
            "CORE_A\nCORE_A",
            "",
        ] {
            field.default = Some(text.to_string());
            assert!(!super::is_memo_field(&field), "{name}: {text:?}");
        }
    }
}

/// Removing formula-name detection would collapse empty or short formulas into plain inputs;
/// applying it to numeric EMA fields would expand ordinary numeric controls instead.
#[test]
fn memo_classification_keeps_formula_fields_multiline() {
    for name in ["Custom", "Formula", "EMA", "Condition", "Filter"] {
        let mut field = edit_field("String");
        field.name = name.to_string();
        for text in ["", "1", "EMA(60s, 1) > 2", "1\n& 2", "1"] {
            field.default = Some(text.to_string());
            assert!(super::is_memo_field(&field), "{name}: {text:?}");
        }
        field.type_name = "Double".to_string();
        assert!(!super::is_memo_field(&field), "numeric {name}");
    }
}

/// The row has to mark what the sender will refuse, or pressing Apply looks like it worked and the
/// old value comes back unexplained. A decimal comma is NOT refused — it is the separator a Russian
/// keyboard produces, and rejecting it here would fail the very input this marker exists for.
#[test]
fn a_rejected_draft_is_the_one_the_core_would_refuse() {
    assert!(!super::draft_rejected(&edit_field("Double"), "0,5"));
    assert!(!super::draft_rejected(&edit_field("Double"), "0.5"));
    assert!(super::draft_rejected(&edit_field("Double"), "0,5%"));
    assert!(super::draft_rejected(&edit_field("Int32"), "2.5"));
    // Clearing a numeric field is not an edit the core can carry out: for one strategy the field
    // always resolves to a value, so an empty control means the text was deleted.
    assert!(super::draft_rejected(&edit_field("Double"), ""));
}

/// The gate follows the CONTROL the row draws, not the schema's UI kind. A combo whose picklist
/// the schema left empty is drawn as a plain text input by `params.rs`, so exempting it by its kind
/// alone would leave the one control that can hold bad text unmarked.
#[test]
fn a_combo_without_a_picklist_is_free_text_and_can_be_rejected() {
    let mut combo = edit_field("Double");
    combo.ui = moon_core::feed::SchemaFieldUi::Combo;
    assert!(super::draft_rejected(&combo, "0,5%"));
    combo.picklist = vec!["1".to_string(), "2".to_string()];
    assert!(!super::draft_rejected(&combo, "0,5%"));
}

/// A checkbox has two states and a combo hands back an entry from its own list, so neither can
/// carry text the sender refuses; a color field is a string and takes anything.
#[test]
fn a_checkbox_a_colour_or_a_string_is_never_rejected() {
    let mut checkbox = edit_field("Bool");
    checkbox.ui = moon_core::feed::SchemaFieldUi::Checkbox;
    assert!(!super::draft_rejected(&checkbox, ""));
    let mut color = edit_field("String");
    color.ui = moon_core::feed::SchemaFieldUi::Color;
    assert!(!super::draft_rejected(&color, "FF00AA"));
    assert!(!super::draft_rejected(&edit_field("String"), ""));
}

/// Names every folder of a built node in the order the tree would draw them, depth first.
///
/// Written as its own walk rather than by calling the renderer, so the assertion below compares the
/// structure with an expectation instead of with the production traversal.
fn folder_order(node: &super::FolderNode, prefix: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (name, child) in node.children() {
        let path = match prefix.is_empty() {
            true => name.to_string(),
            false => format!("{prefix}/{name}"),
        };
        out.push(path.clone());
        out.extend(folder_order(child, &path));
    }
    out
}

/// The core's strategy list is an ORDER the operator arranged, and moonproto synchronizes it as the
/// row sequence of a Full snapshot. So a folder belongs where it first appears in that sequence —
/// not where a byte-wise alphabet would put it, which is what the previous `BTreeMap` did and which
/// sorted `Zeta` above `alpha` and every Cyrillic name after every Latin one.
#[test]
fn folders_follow_the_cores_own_strategy_order() {
    let rows = [
        row(1, "Zeta", 0, false, true),
        row(2, "alpha", 0, false, true),
        row(3, "Zeta/inner", 0, false, true),
        row(4, "омега", 0, false, true),
        row(5, "alpha", 0, false, true),
    ];
    let node = super::build_node(rows.iter());
    assert_eq!(
        folder_order(&node, ""),
        vec!["Zeta", "Zeta/inner", "alpha", "омега"]
    );
}

/// A folder's strategies stay in the order the core sent them, which is the same claim one level
/// down: the rows inside one folder are a sequence, not a set.
#[test]
fn strategies_inside_a_folder_keep_the_cores_order() {
    let rows = [
        row(7, "a", 0, false, true),
        row(3, "a", 0, false, true),
        row(5, "a", 0, false, true),
    ];
    let node = super::build_node(rows.iter());
    let (_, folder) = node.children().next().expect("one folder");
    let ids: Vec<u64> = folder.strategies.iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![7, 3, 5]);
}

/// An empty folder appears in no strategy's path, so it has no place in the core's order and is
/// appended after the folders that do. Two rows are the point of the case: `ensure_folder` must
/// find the existing `a` rather than append a second one beside it.
#[test]
fn an_empty_folder_is_appended_without_duplicating_a_live_one() {
    let rows = [row(1, "b", 0, false, true), row(2, "a", 0, false, true)];
    let mut node = super::build_node(rows.iter());
    super::ensure_folder(&mut node, &["a".to_string(), "ghost".to_string()]);
    super::ensure_folder(&mut node, &["zz".to_string()]);
    assert_eq!(folder_order(&node, ""), vec!["b", "a", "a/ghost", "zz"]);
}

/// Removing shared stem matching duplicates a core archive name and loses its selection.
/// The core spelling must remain the row value sent by the existing click handler.
#[test]
fn sound_archive_picklist_preserves_the_core_name_and_selection() {
    let field = moon_core::feed::SchemaField {
        name: "SoundKind".into(),
        type_name: "String".into(),
        ui: moon_core::feed::SchemaFieldUi::Combo,
        picklist: vec!["NONE".into(), "sounds/babytoy".into()],
        default: None,
    };
    let rows = super::effective_picklist(&field, "sounds/babytoy");
    assert_eq!(
        rows.iter()
            .filter(|row| row.as_str() == "sounds/babytoy")
            .count(),
        1
    );
    assert!(!rows.iter().any(|row| row.eq_ignore_ascii_case("babytoy")));
    assert_eq!(
        rows.iter()
            .filter(|row| super::picklist_row_is(&field, row, "sounds/babytoy"))
            .count(),
        1
    );
    assert!(!super::picklist_row_is(&field, "sounds/", "sounds/"));
}

/// A sound dropdown row this terminal cannot play carries `sounds.missing_mark`; a row it can
/// play, and Moonbot's `NONE`, do not.
///
/// Plausible breakage: baking the mark into [`super::effective_picklist`] would send
/// `CoreOnly (no file)` to the core, and marking before the folder scan would flash the mark
/// on every custom name at startup, when the folder may still hold the file. Marking `NONE`
/// would tell the user that silence is a missing wav.
#[test]
fn the_sound_picklist_marks_a_missing_name_and_not_an_existing_one() {
    let field = moon_core::feed::SchemaField {
        name: "SoundKind".to_string(),
        type_name: "String".to_string(),
        ui: moon_core::feed::SchemaFieldUi::Combo,
        picklist: vec![
            "Alarm".to_string(),
            "babytoy".to_string(),
            "CoreOnly".to_string(),
            "NONE".to_string(),
            "sounds/NotHere.wav".to_string(),
        ],
        default: None,
    };
    let other = moon_core::feed::SchemaField {
        name: "SignalType".to_string(),
        ..field.clone()
    };

    crate::media::sound::tests::with_unscanned_embedded(|| {
        assert_eq!(super::picklist_missing_mark(&field, "CoreOnly"), None);
        assert_eq!(
            super::picklist_missing_mark(&field, "sounds/NotHere.wav"),
            None
        );
    });

    let _locale = crate::test_locale::force("en");
    crate::media::sound::tests::with_scanned_embedded(|| {
        assert_eq!(
            super::picklist_missing_mark(&field, "CoreOnly").as_deref(),
            Some("no file")
        );
        assert_eq!(
            super::picklist_missing_mark(&field, "sounds/NotHere.wav").as_deref(),
            Some("no file"),
            "a folder prefix and a .wav suffix are the same missing sound"
        );
        assert_eq!(super::picklist_missing_mark(&field, "ding1"), None);
        assert_eq!(super::picklist_missing_mark(&field, "Alarm"), None);
        assert_eq!(super::picklist_missing_mark(&field, "BABYTOY.wav"), None);
        assert_eq!(super::picklist_missing_mark(&field, "NONE"), None);
        assert_eq!(super::picklist_missing_mark(&field, "none.wav"), None);
        assert_eq!(super::picklist_missing_mark(&other, "CoreOnly"), None);

        let rows = super::effective_picklist(&field, "sounds/NotHere.wav");
        assert!(
            rows.iter().any(|row| row == "sounds/NotHere.wav"),
            "the stored spelling stays in the list"
        );
        assert!(
            rows.iter().all(|row| !row.contains("no file")),
            "the mark must not become the value a click sends"
        );
    });

    let params = include_str!("../params/editors.rs");
    let arm_at = params
        .find("FieldControl::Picklist =>")
        .expect("picklist arm");
    let arm = &params[arm_at..arm_at + params[arm_at..].find("_ =>").expect("free-text arm")];
    assert!(
        arm.contains("picklist_missing_mark"),
        "the dropdown must ask which rows are missing"
    );
    assert!(
        arm.contains(".right_label(mark)"),
        "a missing row must carry the mark as MoonUI's muted trailing text"
    );
    assert!(
        arm.contains("format!(\"{value} ({mark})\")"),
        "the closed trigger shows the same mark on the stored value"
    );
}

/// Builds a live strategy row carrying only what the filter predicates read.
fn named_row(id: u64, name: &str, folder_path: &str) -> StrategyRow {
    StrategyRow {
        id,
        name: name.to_string(),
        kind: "Test".to_string(),
        kind_ordinal: 0,
        folder_path: folder_path.to_string(),
        last_edit_ms: 0,
        active: Some(true),
        checked: true,
        is_short: false,
        fields: Vec::new(),
    }
}

/// Returning the raw `SignalType` for ordinal 19 exposes ChartWall in the closed dropdown and in
/// persisted version views; changing the stored field itself would break the saved strategy.
#[test]
fn hidden_kind_signal_type_displays_unknown_without_rewriting_the_field() {
    let mut row = named_row(1, "UNIT_01", "");
    row.kind = "Unknown".to_string();
    row.kind_ordinal = 19;
    row.fields = vec![
        ("SignalType".to_string(), "ChartWall".to_string()),
        ("CustomValue".to_string(), "ChartWall".to_string()),
    ];
    let field = |name: &str| moon_core::feed::SchemaField {
        name: name.to_string(),
        type_name: "String".to_string(),
        ui: moon_core::feed::SchemaFieldUi::Combo,
        picklist: Vec::new(),
        default: None,
    };

    let signal = field("SignalType");
    assert_eq!(super::field_value(&row, &signal), "Unknown");
    assert_eq!(super::field_value(&row, &field("CustomValue")), "ChartWall");
    assert_eq!(row.fields[0].1, "ChartWall");

    let pending = moon_core::feed::StrategyEditRow {
        id: row.id,
        phase: moon_core::feed::StrategyEditPhase::Pending,
        submitted_at_ms: 0,
        fields: row.fields.clone(),
    };
    assert!(
        super::pending_changed_fields(&pending, &row, std::slice::from_ref(&signal)).is_empty(),
        "an unchanged raw value must not look different from its display label"
    );
    assert_eq!(
        super::pending_field_value(Some(&pending), &row, &signal),
        None
    );

    let mut changed = pending;
    changed.fields[0].1 = "MoonShot".to_string();
    assert_eq!(
        super::pending_field_value(Some(&changed), &row, &signal).as_deref(),
        Some("MoonShot")
    );
}

/// Builds a store holding one core whose live rows are exactly `rows`.
fn store_with(core: CoreId, rows: Vec<StrategyRow>) -> CoreStore {
    let mut store = CoreStore::default();
    store.ensure(core);
    store.core_mut(core).expect("ensured core").strategies = rows;
    store
}

/// Builds stored filter state that only searches by name.
fn search_filter(search: &str) -> StrategyFilter {
    StrategyFilter {
        search: search.to_string(),
        kind: None,
        dir: None,
        exchange: None,
        active_only: false,
        quick: None,
    }
}

/// Builds a Deleted-folder row with the only fields the name check reads.
fn deleted_head(core: CoreId, id: i64, name: &str) -> HeadRow {
    HeadRow {
        core_uid: core,
        strategy_id: id,
        name: name.to_string(),
        kind: "Test".to_string(),
        kind_ordinal: 0,
        folder_path: String::new(),
        is_short: false,
    }
}

/// Dropping the `prepared.matches` check in `filter_hidden_keys` would leave a selected row the
/// search hides still selected, so a bulk action would act on strategies nobody can see.
#[test]
fn a_search_hides_the_selected_rows_it_rejects() {
    let store = store_with(
        1,
        vec![named_row(1, "EMA_Fast", ""), named_row(2, "Hook_M1", "")],
    );
    let hidden = filter_hidden_keys(
        [(1, 1), (1, 2)],
        &store,
        &search_filter("ema"),
        &HashMap::new(),
        &HashMap::new(),
    );
    assert_eq!(hidden, HashSet::from([(1, 2)]));
}

/// Judging visibility by the tree's flattened order instead of by the filter would empty the
/// selection whenever the user collapses a folder: a row deep in a folder that the search shows
/// must stay selectable whatever the expansion state, which the function never even receives.
#[test]
fn a_row_inside_a_folder_is_judged_by_the_filter_alone() {
    let store = store_with(1, vec![named_row(1, "EMA_Fast", "Group/Sub")]);
    let hidden = filter_hidden_keys(
        [(1, 1)],
        &store,
        &search_filter("ema"),
        &HashMap::new(),
        &HashMap::new(),
    );
    assert!(hidden.is_empty());
}

/// In `filter_hidden_keys`, marking a key with no live row and no Deleted-folder entry as hidden
/// instead of kept makes Apply silently drop selected strategies whose row has not loaded yet.
#[test]
fn a_key_with_no_row_and_no_deleted_entry_is_kept() {
    let store = store_with(1, vec![named_row(1, "EMA_Fast", "")]);
    // The search would reject any name; unknown is not hidden. Core 5 is not in the store at all.
    let hidden = filter_hidden_keys(
        [(1, 77), (5, 1)],
        &store,
        &search_filter("zzz"),
        &HashMap::new(),
        &HashMap::new(),
    );
    assert!(hidden.is_empty());
}

/// Skipping `core_matches` in `filter_hidden_keys` would keep selected rows of a core the exchange
/// filter removed from the tree, so an action would reach a core the user filtered out.
#[test]
fn the_exchange_filter_hides_every_row_of_a_filtered_out_core() {
    let store = store_with(1, vec![named_row(1, "EMA_Fast", "")]);
    let mut on_other_exchange = search_filter("ema");
    on_other_exchange.exchange = Some(ExchangeSection::Venue(ExchangeId::new(250)));
    // Core 1 has reported no venue, so it is Unidentified and sits outside the chosen section.
    let hidden = filter_hidden_keys(
        [(1, 1)],
        &store,
        &on_other_exchange,
        &HashMap::new(),
        &HashMap::new(),
    );
    assert_eq!(hidden, HashSet::from([(1, 1)]));

    // The same row under a core reporting that very venue stays.
    let venues = HashMap::from([(1, CoreVenue::identify(250, "", Some("Synthetic Venue")))]);
    let hidden = filter_hidden_keys(
        [(1, 1)],
        &store,
        &on_other_exchange,
        &venues,
        &HashMap::new(),
    );
    assert!(hidden.is_empty());
}

/// A Deleted-folder strategy has no live row, so only its NAME is tested: rejecting it on kind,
/// direction or the active-only switch (which a `HeadRow` cannot satisfy) would hide every
/// deleted strategy the moment any of them is on.
#[test]
fn a_deleted_strategy_is_hidden_by_name_only() {
    let store = store_with(1, Vec::new());
    let deleted = HashMap::from([(1, vec![deleted_head(1, 50, "Old_Hook")])]);

    let rejected = filter_hidden_keys(
        [(1, 50)],
        &store,
        &search_filter("ema"),
        &HashMap::new(),
        &deleted,
    );
    assert_eq!(rejected, HashSet::from([(1, 50)]));

    let mut narrowed = search_filter("hook");
    narrowed.kind = Some(9);
    narrowed.dir = Some(true);
    narrowed.active_only = true;
    let accepted = filter_hidden_keys([(1, 50)], &store, &narrowed, &HashMap::new(), &deleted);
    assert!(accepted.is_empty());
}

/// Return the median of several synthetic timing samples in milliseconds.
fn median_ms(mut samples: Vec<f64>) -> f64 {
    samples.sort_by(f64::total_cmp);
    samples[samples.len() / 2]
}

/// Time one closure repeatedly without letting the optimizer remove its result.
fn sample_ms<T>(iterations: usize, mut work: impl FnMut() -> T) -> Vec<f64> {
    (0..iterations)
        .map(|_| {
            let started = std::time::Instant::now();
            std::hint::black_box(work());
            started.elapsed().as_secs_f64() * 1_000.0
        })
        .collect()
}

/// Build ten cores of 1,700 field-bearing strategies and select every row.
fn heavy_selection() -> (CoreStore, Vec<(CoreId, u64)>) {
    let mut store = CoreStore::default();
    let mut selected = Vec::new();
    for core in 1..=10u64 {
        let rows = (1..=1_700u64)
            .map(|id| StrategyRow {
                id,
                name: format!("Synthetic {id}"),
                kind: "MoonShot".into(),
                kind_ordinal: (id % 3) as u8,
                folder_path: format!("Folder{id}"),
                last_edit_ms: 0,
                active: None,
                checked: id % 2 == 0,
                is_short: false,
                fields: (0..16)
                    .map(|field| (format!("Field{field}"), format!("{}", id + field)))
                    .collect(),
            })
            .collect();
        selected.extend((1..=1_700).map(|id| (core, id)));
        store.ensure(core);
        store.core_mut(core).expect("ensured core").strategies = rows;
    }
    (store, selected)
}

/// Cached lookups must keep first-match semantics and share rows until the list revision moves.
#[test]
fn strategy_row_cache_preserves_identity_and_revision_invalidation() {
    let mut store = store_with(
        1,
        vec![
            named_row(7, "first", "Folder"),
            named_row(7, "duplicate", "Folder"),
        ],
    );
    let mut cache = StrategyRowCache::default();
    let core = store.core_mut(1).expect("core");
    assert_eq!(cache.row(core, 7).expect("row").name, "first");
    let shared = cache.shared_row(core, 7).expect("shared");
    let again = cache.shared_row(core, 7).expect("shared");
    assert!(std::sync::Arc::ptr_eq(&shared, &again));
    core.strategies[0].name = "updated".into();
    core.strategies_rev += 1;
    let updated = cache.shared_row(core, 7).expect("updated");
    assert_eq!(updated.name, "updated");
    assert!(!std::sync::Arc::ptr_eq(&shared, &updated));

    core.strategies = vec![named_row(7, "recreated", "Folder")];
    let recreated = cache.shared_row(core, 7).expect("recreated");
    assert_eq!(recreated.name, "recreated");
    assert!(!std::sync::Arc::ptr_eq(&updated, &recreated));
}

/// Aggregated folder boxes must match the original subtree scan under filters and staged edits.
#[test]
fn folder_checks_agree_with_the_naive_scan() {
    let rows = corpus();
    let core = 11u64;
    let mut staged = HashMap::new();
    staged.insert((core, 2), false);
    staged.insert((core, 3), true);
    for f in [
        filter("", None, None, false),
        filter("s4", None, None, false),
        filter("", Some(0), None, false),
        filter("", None, Some(true), false),
        filter("", None, None, true),
    ] {
        let mut checks = FolderChecks::default();
        for row in &rows {
            checks.add(row, &f, &staged, core);
        }
        for prefix in prefixes() {
            let expected = subtree_displayed_all_checked(
                &subtree_check_targets(&rows, &prefix, &f),
                &staged,
                core,
            );
            let actual = if prefix.is_empty() {
                checks.root()
            } else {
                checks.for_path(&moon_core::feed::strategy_path::join_path(&prefix))
            };
            assert_eq!(actual, expected, "prefix {prefix:?}");
        }
    }
}

/// Measure selected-row lookup and ownership work at the heavy Strategies selection size.
#[test]
#[ignore = "scale probe: run by hand with --ignored --nocapture"]
fn scale_probe_strategy_selection_17k() {
    let (store, selected) = heavy_selection();
    let naive = median_ms(sample_ms(3, || {
        for &(core, id) in &selected {
            std::hint::black_box(super::row(&store, core, id));
        }
    }));
    let naive_owned = median_ms(sample_ms(3, || {
        selected
            .iter()
            .filter_map(|&(core, id)| {
                super::row(&store, core, id).map(|row| ((core, id), row.clone()))
            })
            .collect::<Vec<_>>()
    }));
    let mut caches: HashMap<CoreId, StrategyRowCache> = HashMap::new();
    let lookups = median_ms(sample_ms(3, || {
        for &(core, id) in &selected {
            let data = store.core(core).expect("core");
            std::hint::black_box(caches.entry(core).or_default().row(data, id));
        }
    }));
    let shared = median_ms(sample_ms(3, || {
        selected
            .iter()
            .map(|&(core, id)| {
                let data = store.core(core).expect("core");
                (
                    (core, id),
                    caches.entry(core).or_default().shared_row(data, id),
                )
            })
            .collect::<Vec<_>>()
    }));
    println!(
        "[probe] strategies_select=17000 naive_lookups={naive:.3}ms cached_lookups={lookups:.6}ms naive_lookup_and_clone={naive_owned:.3}ms cached_shared={shared:.6}ms"
    );
}

/// Measure folder-checkbox aggregation over 1,700 single-strategy folders in each of ten cores.
#[test]
#[ignore = "scale probe: run by hand with --ignored --nocapture"]
fn scale_probe_folder_checks_1700_per_core() {
    let (store, _) = heavy_selection();
    let filter = filter("", None, None, false);
    let staged = HashMap::new();
    let naive = median_ms(sample_ms(3, || {
        for core in 1..=10u64 {
            let rows = &store.core(core).expect("core").strategies;
            for row in rows {
                let path = vec![row.folder_path.clone()];
                let targets = subtree_check_targets(rows, &path, &filter);
                std::hint::black_box(subtree_displayed_all_checked(&targets, &staged, core));
            }
        }
    }));
    let aggregated = median_ms(sample_ms(3, || {
        for core in 1..=10u64 {
            let rows = &store.core(core).expect("core").strategies;
            let mut checks = FolderChecks::default();
            for row in rows {
                checks.add(row, &filter, &staged, core);
            }
            for row in rows {
                std::hint::black_box(checks.for_path(&row.folder_path));
            }
        }
    }));
    println!("[probe] folder_checks=10x1700 naive={naive:.3}ms aggregated={aggregated:.3}ms");
}

/// An omitted text field still has the header date, even on the first snapshot after connecting.
#[test]
fn edit_date_uses_snapshot_header_only_when_text_is_empty() {
    let mut strategy = row(17, "", 1, false, false);
    strategy.last_edit_ms = 1_700_000_000_000;
    let mut field = edit_field("String");
    field.name = super::super::tree::ops::LAST_EDIT_DATE_FIELD.into();
    assert_eq!(
        super::field_value(&strategy, &field),
        "2023-11-14 22:13 UTC"
    );
    strategy
        .fields
        .push((field.name.clone(), "2023-11-15 01:13".into()));
    assert_eq!(super::field_value(&strategy, &field), "2023-11-15 01:13");
}

/// A folder named `EMA/USDT` (quoted on the wire, MoonBot 7.74 F6+) is ONE folder in the tree and
/// its counts, never the same as `EMA` holding `USDT`.
#[test]
fn a_quoted_slash_folder_is_one_folder_apart_from_the_nested_pair() {
    let rows = vec![
        row(1, r#""EMA/USDT""#, 0, false, true),
        row(2, "EMA/USDT", 0, false, true),
        row(3, "EMA/USDT", 0, false, true),
    ];
    let counts = accumulate(&rows, &filter("", None, None, false));
    assert_eq!(counts.for_path(r#""EMA/USDT""#).1, 1);
    assert_eq!(counts.for_path("EMA/USDT").1, 2);
    assert_eq!(counts.for_path("EMA").1, 2);
    let tree = super::build_node(rows.iter());
    let names: Vec<&str> = tree
        .children
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(names, vec!["EMA/USDT", "EMA"]);
}
