//! Folder-path helpers follow MoonProto's quoting, never whitespace.

use super::*;

#[test]
fn split_and_join_roundtrip() {
    assert_eq!(split_path(""), Vec::<String>::new());
    assert_eq!(split_path("a/b"), vec!["a", "b"]);
    assert_eq!(join_path(&split_path("a/b")), "a/b");
}

/// A quoted `EMA/USDT` is ONE folder; unquoted it is two. Splitting on every slash, or on the old
/// whitespace rule, would turn the quoted folder into two nested ones.
#[test]
fn a_quoted_slash_stays_inside_one_folder() {
    let one = r#""EMA/USDT""#;
    assert_eq!(split_path(one), vec!["EMA/USDT"]);
    assert_eq!(join_path(&["EMA/USDT".to_string()]), one);
    assert_eq!(split_path("EMA/USDT"), vec!["EMA", "USDT"]);
    assert_eq!(
        split_path(r#""EMA/USDT"/UNIT_01"#),
        vec!["EMA/USDT", "UNIT_01"]
    );
    assert!(path_starts_with(
        r#""EMA/USDT"/UNIT_01"#,
        &["EMA/USDT".to_string()]
    ));
    assert!(!path_starts_with(
        r#""EMA/USDT"/UNIT_01"#,
        &["EMA".to_string()]
    ));
}

/// A quote inside a name is doubled on the wire and decoded for display; the round trip keeps the
/// encoded spelling exactly, so a path written back to the core is the one it sent.
#[test]
fn quotes_and_whitespace_round_trip_exactly() {
    for path in [
        r#""XALPHA ""B"""/C"#,
        r#""EMA / ORGANIC"/A"#,
        "A/ B",
        r"Research\Deep/Archive",
    ] {
        assert_eq!(join_path(&split_path(path)), path, "{path}");
    }
    assert_eq!(split_path(r#""XALPHA ""B""""#), vec![r#"XALPHA "B""#]);
    // Whitespace no longer decides anything: an unquoted spaced slash separates.
    assert_eq!(split_path("A/ B"), vec!["A", " B"]);
}

/// A path too long for the library still quotes a slashed name, so it can never be sent as a
/// different, nested folder; the validator refuses it instead.
#[test]
fn an_overlong_join_still_quotes_a_slashed_name() {
    let parts = vec!["X".repeat(246), "EMA/USDT".to_string()];
    let joined = join_path(&parts);
    assert!(joined.ends_with(r#"/"EMA/USDT""#), "{joined}");
    assert!(moonproto::validate_strategy_folder_paths([joined.as_str()]).is_err());
}

/// Eagerly accepting a matching quoted segment would miss a malformed tail that changes the
/// meaning of the whole path. Compare each depth against the same decoded keys the tree shows.
#[test]
fn borrowed_prefix_matches_the_tree_even_on_malformed_paths() {
    let overlong = format!(r#""A/B"/{}"#, "X".repeat(250));
    for path in [
        "",
        "A/B/C",
        "/A//B/",
        r#""A/B"/"C""D"/"E""#,
        r#""A/B"/C//D"#,
        r#""A/B"/C"D"#,
        r#""A/B"/"C"D""#,
        r#""A/B"/"""#,
        "\"A/B\"/\0",
        "\"A/B\"/\n",
        &overlong,
    ] {
        let decoded = split_path(path);
        for depth in 0..=decoded.len() {
            assert!(path_starts_with(path, &decoded[..depth]), "{path:?}");
        }
        let mut too_deep = decoded.clone();
        too_deep.push("extra".into());
        assert!(!path_starts_with(path, &too_deep), "{path:?}");
        for name in ["A", "A/B", "a/b", "\"A"] {
            let prefix = [name.to_string()];
            assert_eq!(
                path_starts_with(path, &prefix),
                starts_with(&decoded, &prefix),
                "{path:?} under {name:?}"
            );
        }
    }
}

/// Text the library refuses is still shown, split on every slash without empty segments.
#[test]
fn a_malformed_path_falls_back_to_plain_segments() {
    assert_eq!(split_path("/a//b/"), vec!["a", "b"]);
}
