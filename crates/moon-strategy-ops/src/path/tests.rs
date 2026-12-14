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

/// A path the library rejects is ONE folder named by its raw text, the way MoonProto's folder tree
/// keys it: splitting it on its slashes would guess names the library refused to decode, and a row
/// under such a folder would match a prefix (`a`) taken from that guess.
#[test]
fn a_rejected_path_is_one_folder_under_its_raw_text() {
    for raw in ["/a//b/", "a//b", r#""A/B"/C"D"#, r#"say "no"/sub"#] {
        assert!(moonproto::split_strategy_path(raw).is_err(), "{raw:?}");
        assert_eq!(split_path(raw), vec![raw], "{raw:?}");
        assert!(path_starts_with(raw, &[raw.to_string()]), "{raw:?}");
        let first = raw.trim_start_matches('/').split('/').next().unwrap();
        assert!(!path_starts_with(raw, &[first.to_string()]), "{raw:?}");
        // Its key is the library's spelling of that one name, and the key decodes to the same
        // folder, so every caller comparing keys through the round trip agrees on it.
        let key = join_path(&split_path(raw));
        assert_eq!(path_prefixes(raw), vec![key.clone()], "{raw:?}");
        assert_eq!(split_path(&key), vec![raw], "{raw:?}");
    }
}

/// A rejected path the library cannot even encode as one name (here: over 255 bytes) joins back to
/// exactly its raw text, so its key is stable rather than a different folder on every round trip.
#[test]
fn an_unencodable_rejected_path_keeps_its_raw_key() {
    let raw = format!(r#""A/B"/{}"#, "X".repeat(250));
    assert_eq!(split_path(&raw), vec![raw.clone()]);
    assert_eq!(join_path(&split_path(&raw)), raw);
    assert_eq!(path_prefixes(&raw), vec![raw]);
}
