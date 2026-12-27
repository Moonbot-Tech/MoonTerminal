use super::super::fields::ChipKind;
use super::super::state::CoinLists;
use super::{build, build_white, list_changes};
use moon_core::db::coin_lists::{CoinListEntries, CoinListRow, CoinListRows};
use std::collections::HashSet;

/// A fixed reference point, so the fixtures read as dates rather than magic numbers.
const NOW: i64 = 1_784_000_000_000;
const DAY: i64 = 86_400_000;

fn row(coin: &str, entries: &[&str], core: &str, since: Option<i64>) -> CoinListRow {
    CoinListRow {
        coin: coin.to_string(),
        entries: entries.iter().map(|e| e.to_string()).collect(),
        core_uid: 1,
        core_name: core.to_string(),
        since_ms: since,
        before_ms: None,
    }
}

fn set(items: &[&str]) -> HashSet<String> {
    items.iter().map(|s| s.to_string()).collect()
}

fn white_row(coin: &str, entries: &[&str]) -> CoinListEntries {
    CoinListEntries {
        coin: coin.to_string(),
        entries: entries.iter().map(|e| e.to_string()).collect(),
        core_uid: 1,
    }
}

fn lists(black: &[&str], white: &[&str]) -> CoinLists {
    CoinLists {
        black: set(black),
        white: set(white),
    }
}

fn texts(coins: &[super::PickCoin]) -> Vec<String> {
    coins.iter().map(|c| c.text.to_string()).collect()
}

/// The field is the WORKING list, not what the database holds: a coin ticked in the table
/// must appear here, and one unticked must leave. Rendering the saved value instead made
/// the field sit still while the badge beside it counted the edits.
#[test]
fn the_field_follows_the_edit_not_the_saved_list() {
    let _locale = crate::test_locale::force("en");
    let data = CoinListRows {
        white: Vec::new(),
        black: vec![row("BTC", &["BTC"], "BB1", Some(NOW - DAY))],
    };
    // Ticked but not saved.
    let f = build(
        &data,
        &set(&["BTC", "ETH"]),
        &set(&["BTC"]),
        &jiff::tz::TimeZone::UTC,
    );
    assert_eq!(texts(&f), vec!["ETH", "BTC"], "the new tick leads");
    assert_eq!(f[0].kind, ChipKind::Added);
    assert_eq!(f[1].kind, ChipKind::Saved);

    // Unticked: still drawn, but as a removal to undo — not as a listed coin.
    let f = build(&data, &set(&[]), &set(&["BTC"]), &jiff::tz::TimeZone::UTC);
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].kind, ChipKind::Removed);
}

/// A pending tick has no date and no core — claiming either would say the strategy
/// already holds it.
#[test]
fn a_pending_tick_claims_no_date_and_no_core() {
    let _locale = crate::test_locale::force("en");
    let f = build(
        &CoinListRows::default(),
        &set(&["ETH"]),
        &set(&[]),
        &jiff::tz::TimeZone::UTC,
    );
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].at, None);
    assert_eq!(f[0].alpha, 1.0, "just added — the brightest there is");
    assert!(!f[0].tip.contains('·') || f[0].tip.matches('·').count() == 1);
}

/// The value is the entries AS WRITTEN. A list holding `BTC, BTC_0626, BTC_0925` matches
/// one coin but holds three entries, and writing back only `BTC` would delete two.
#[test]
fn every_written_entry_survives_the_fold() {
    let data = CoinListRows {
        white: Vec::new(),
        black: vec![row(
            "BTC",
            &["BTC", "BTC_0626", "BTC_0925"],
            "BB1",
            Some(NOW - DAY),
        )],
    };
    let f = build(
        &data,
        &set(&["BTC"]),
        &set(&["BTC"]),
        &jiff::tz::TimeZone::UTC,
    );
    assert_eq!(texts(&f), vec!["BTC", "BTC_0626", "BTC_0925"]);
}

/// Across cores an EXACT date outranks a bound: the read already suppresses the bound
/// wherever it knows the real thing, and merging on "whichever is later" put one core's
/// "no later than" over another core's actual date.
#[test]
fn an_exact_date_outranks_another_cores_bound() {
    let mut bound = row("MAGMA", &["MAGMA"], "GateF", None);
    bound.before_ms = Some(NOW - DAY);
    bound.core_uid = 2;
    let exact = row("MAGMA", &["MAGMA"], "BB1", Some(NOW - 40 * DAY));
    let f = build(
        &CoinListRows {
            white: Vec::new(),
            black: vec![bound, exact],
        },
        &set(&["MAGMA"]),
        &set(&["MAGMA"]),
        &jiff::tz::TimeZone::UTC,
    );
    assert_eq!(f.len(), 1);
    assert_eq!(
        f[0].at,
        Some(NOW - 40 * DAY),
        "the real date, not the bound"
    );
}

/// Brightness is an ABSOLUTE age, so two coins added minutes apart look the same however
/// the rest of the list is spread. Normalising over the list's own span rendered a
/// One date for the whole list means every coin in it is equally the latest, so nothing
/// is dimmed - whatever day that was. The ramp answers "which of these came last", not
/// "how old is this", and most real lists carry exactly one date.
#[test]
fn a_single_date_list_is_uniformly_bright() {
    for age in [0, 400 * DAY] {
        let data = CoinListRows {
            white: Vec::new(),
            black: vec![
                row("A", &["A"], "BB1", Some(NOW - age)),
                row("B", &["B"], "BB1", Some(NOW - age)),
            ],
        };
        let f = build(
            &data,
            &set(&["A", "B"]),
            &set(&["A", "B"]),
            &jiff::tz::TimeZone::UTC,
        );
        assert!(
            f.iter().all(|c| c.alpha == 1.0),
            "a list saved in one go is all bright, age={age}"
        );
    }
}

/// With a spread the newest sits at the bright end and the oldest at the dim one. The
/// ramp always spends its whole range on whatever this list holds, so it is a ranking
/// inside the list and never a statement about calendar age.
#[test]
fn a_spread_runs_newest_bright_to_oldest_dim() {
    let data = CoinListRows {
        white: Vec::new(),
        black: vec![
            row("NEW", &["NEW"], "BB1", Some(NOW)),
            row("MID", &["MID"], "BB1", Some(NOW - 10 * DAY)),
            row("OLD", &["OLD"], "BB1", Some(NOW - 20 * DAY)),
        ],
    };
    let picked = set(&["NEW", "MID", "OLD"]);
    let f = build(&data, &picked, &picked, &jiff::tz::TimeZone::UTC);
    assert_eq!(texts(&f), vec!["NEW", "MID", "OLD"]);
    assert_eq!(f[0].alpha, 1.0);
    assert_eq!(f[2].alpha, super::OLDEST_ALPHA);
    assert!(
        f[1].alpha > super::OLDEST_ALPHA && f[1].alpha < 1.0,
        "the middle is between"
    );
}

/// A coin dated in the future (a core clock ahead of ours) must stay inside the ramp and
/// must not push the others out of it.
#[test]
fn a_future_date_stays_inside_the_ramp() {
    let data = CoinListRows {
        white: Vec::new(),
        black: vec![
            row("FUTURE", &["FUTURE"], "BB1", Some(NOW + 30 * DAY)),
            row("PAST", &["PAST"], "BB1", Some(NOW - 30 * DAY)),
        ],
    };
    let picked = set(&["FUTURE", "PAST"]);
    let f = build(&data, &picked, &picked, &jiff::tz::TimeZone::UTC);
    assert!(
        f.iter()
            .all(|c| (super::OLDEST_ALPHA..=1.0).contains(&c.alpha))
    );
    assert_eq!(f[0].alpha, 1.0);
    assert_eq!(f[1].alpha, super::OLDEST_ALPHA);
}

/// A saved coin the edit removed stays in the field, flagged, so it can be undone — and
/// never reaches the value Save and Make a copy write.
#[test]
fn a_removed_saved_coin_stays_flagged_and_is_never_written() {
    let _locale = crate::test_locale::force("en");
    let data = CoinListRows {
        white: vec![white_row("XWWW", &["XWWW"])],
        black: vec![
            row("XAAA", &["XAAA"], "BB1", Some(NOW)),
            row("XBBB", &["XBBB", "XBBB_0626"], "BB1", Some(NOW - DAY)),
        ],
    };
    let saved = lists(&["XAAA", "XBBB"], &["XWWW"]);
    let work = lists(&["XAAA"], &[]);

    let f = build(&data, &work.black, &saved.black, &jiff::tz::TimeZone::UTC);
    let gone: Vec<_> = f
        .iter()
        .filter(|c| c.kind == ChipKind::Removed)
        .map(|c| c.text.to_string())
        .collect();
    assert_eq!(
        gone,
        ["XBBB", "XBBB_0626"],
        "both written entries stay, struck through"
    );
    assert!(
        f.iter()
            .all(|c| (c.kind == ChipKind::Removed) != (c.token.as_ref() == "XAAA"))
    );

    let w = build_white(&data.white, &work.white, &saved.white);
    assert_eq!(w.len(), 1);
    assert!(w[0].kind == ChipKind::Removed && w[0].tip.contains("removed on save"));

    let changes = list_changes(Some(&data), &work, &saved, &jiff::tz::TimeZone::UTC, None)
        .expect("lists read");
    // The value read off the built field is the value folded afresh.
    let cached = list_changes(
        Some(&data),
        &work,
        &saved,
        &jiff::tz::TimeZone::UTC,
        Some(&f),
    );
    assert_eq!(cached.as_ref(), Some(&changes));
    assert_eq!(
        changes,
        vec![
            ("CoinsBlackList".to_string(), "XAAA".to_string()),
            ("CoinsWhiteList".to_string(), String::new()),
        ]
    );
}

/// No Save before the saved lists are read: without them the entries as written are unknown.
#[test]
fn nothing_is_written_before_the_saved_lists_are_read() {
    let saved = lists(&["XAAA"], &[]);
    let work = lists(&["XAAA", "XBBB"], &[]);
    assert_eq!(
        list_changes(None, &work, &saved, &jiff::tz::TimeZone::UTC, None),
        None
    );
}

/// The whitelist field is plain: sorted by token, no dates, additions flagged.
#[test]
fn the_whitelist_field_is_sorted_by_token_without_dates() {
    let _locale = crate::test_locale::force("en");
    let w = build_white(
        &[white_row("XCCC", &["XCCC"]), white_row("XAAA", &["XAAA"])],
        &set(&["XCCC", "XAAA", "XBBB"]),
        &set(&["XCCC", "XAAA"]),
    );
    assert_eq!(texts(&w), ["XAAA", "XBBB", "XCCC"]);
    assert!(w.iter().all(|c| c.at.is_none()));
    assert_eq!(w[1].kind, ChipKind::Added);
    assert_eq!(w[0].kind, ChipKind::Saved);
    assert_eq!(w[2].kind, ChipKind::Saved);
}

/// Replacing `picker::build`'s selected-zone formatter with `fmt_unix_date` would show
/// March 28 for a coin first seen at Warsaw 00:30 on March 29.
#[test]
fn hover_date_uses_the_selected_zone() {
    let seen_ms = 1_774_740_600_000; // 2026-03-28 23:30 UTC = March 29 in Warsaw.
    let data = CoinListRows {
        white: Vec::new(),
        black: vec![row("BTC", &["BTC"], "BB1", Some(seen_ms))],
    };

    let field = build(
        &data,
        &set(&["BTC"]),
        &set(&["BTC"]),
        &jiff::tz::TimeZone::get("Europe/Warsaw").unwrap(),
    );

    assert!(
        field[0].tip.contains("2026-03-29"),
        "Warsaw civil date must appear in the tooltip"
    );
}

/// The hover lines are kept across repaints, so a language switch with nothing else moving has to
/// drop them; the same language again must not rebuild them.
#[test]
fn the_kept_hover_lines_follow_the_language() {
    let _locale = crate::test_locale::force("en");
    let data = std::sync::Arc::new(CoinListRows {
        white: Vec::new(),
        black: vec![row("XALPHA", &["XALPHA"], "CORE_A", None)],
    });
    let (work, saved) = (lists(&["XALPHA", "XBETA"], &[]), lists(&["XALPHA"], &[]));
    let mut state = super::CoinListsState::default();
    let mut tips = || {
        let zone = jiff::tz::TimeZone::UTC;
        let black = &super::fields_for(&mut state, &data, &work, &saved, 1, &zone)
            .black
            .chips;
        let kept = black.as_ptr();
        let tips: Vec<String> = black.iter().map(|c| c.tip.to_string()).collect();
        (kept, tips)
    };
    let (first, english) = tips();
    assert_eq!(tips().0, first, "an unchanged field is not rebuilt");
    rust_i18n::set_locale("ru");
    let (_, russian) = tips();
    assert_eq!(russian.len(), english.len());
    for (ru, en) in russian.iter().zip(&english) {
        assert_ne!(ru, en);
    }
}
