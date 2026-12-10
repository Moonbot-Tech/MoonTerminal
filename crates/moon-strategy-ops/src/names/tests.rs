//! Copy-name allocation checks.

use super::*;

/// The copy ordinal leads the name: `(2) S`, not `S (2)`.
///
/// Plausible edit this catches: `format!("({n}) {base}")` is changed to
/// `format!("{base} ({n})")`, making the ordinal the first part lost to right-side truncation.
#[test]
fn copy_ordinal_is_a_prefix() {
    let mut taken = HashSet::new();
    assert_eq!(unique_name(&taken, "S"), "S", "a free name is untouched");
    taken.insert("S".to_string());
    assert_eq!(unique_name(&taken, "S"), "(2) S");
    taken.insert("(2) S".to_string());
    assert_eq!(unique_name(&taken, "S"), "(3) S");
}

/// Exact or ASCII-only comparisons would miss a Unicode collision in the requested name.
#[test]
fn a_unicode_case_collision_allocates_a_copy() {
    let taken = HashSet::from(["ÜBER".to_string()]);
    assert_eq!(unique_name(&taken, "Über"), "(2) Über");
}

/// The ordinal search must also skip names whose spelling differs only in case.
#[test]
fn an_ordinal_taken_in_a_different_case_is_skipped() {
    let taken = HashSet::from(["Grid".to_string(), "(2) GRID".to_string()]);
    assert_eq!(unique_name(&taken, "Grid"), "(3) Grid");
}

/// Copying a copy re-numbers it instead of stacking markers.
#[test]
fn re_copying_a_prefixed_copy_does_not_nest() {
    let taken: HashSet<String> = ["S", "(2) S"].iter().map(|s| s.to_string()).collect();
    assert_eq!(unique_name(&taken, "(2) S"), "(3) S");
}

/// A name carrying the supported trailing form still reduces to its base.
///
/// Plausible edit this catches: `strip_trailing_affix` is deleted as dead code because
/// generated names use a leading marker, causing imported or persisted trailing-form names to
/// collect a marker at each end, `(2) S (copy)`.
#[test]
fn a_legacy_trailing_suffix_still_reduces_to_its_base() {
    let taken: HashSet<String> = ["S", "S (2)", "S (copy)", "S (copy) (copy)"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(unique_name(&taken, "S (copy)"), "(2) S");
    assert_eq!(unique_name(&taken, "S (copy) (copy)"), "(2) S");
    assert_eq!(unique_name(&taken, "S (2)"), "(2) S");
}

/// Brackets that are part of the name survive, at either end.
#[test]
fn a_parenthesised_version_tag_is_not_a_copy_marker() {
    let taken: HashSet<String> = ["Grid (v2 beta)", "(v2) Grid", "((2)) S"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(unique_name(&taken, "Grid (v2 beta)"), "(2) Grid (v2 beta)");
    assert_eq!(unique_name(&taken, "(v2) Grid"), "(2) (v2) Grid");
    // The first `)` closes `(2`, which is not a marker — the name keeps its own brackets.
    assert_eq!(unique_name(&taken, "((2)) S"), "(2) ((2)) S");
}

/// A name made entirely of markers has no base to fall back to, so it is left alone.
#[test]
fn an_all_affix_name_is_left_alone() {
    let taken: HashSet<String> = ["(2)", "(copy)"].iter().map(|s| s.to_string()).collect();
    assert_eq!(unique_name(&taken, "(2)"), "(2) (2)");
    assert_eq!(unique_name(&taken, "(copy)"), "(2) (copy)");
}
