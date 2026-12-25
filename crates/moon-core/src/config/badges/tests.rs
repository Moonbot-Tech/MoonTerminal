//! Regression coverage for the badges sharing boundary.

use super::*;

/// Regression target: deleting `parsed.custom_colors = current.custom_colors.clone();` in
/// `BadgesConfig::parse_share` imports a colleague's palette and replaces the local reuse history.
#[test]
fn parse_share_keeps_local_palette_when_pasted_text_carries_a_different_palette() {
    let local_palette = vec![[21, 22, 23], [24, 25, 26]];
    let current = BadgesConfig {
        custom_colors: local_palette.clone(),
        ..BadgesConfig::default()
    };
    let pasted = r#"{"entries": [], "custom_colors": [[201, 202, 203]]}"#;

    let parsed = BadgesConfig::parse_share(pasted, &current).expect("entries array is badges JSON");

    assert_eq!(
        parsed.custom_colors, local_palette,
        "pasting another user's badges file must not replace this user's reusable colours"
    );
}

/// Regression target: deleting `parsed.custom_colors = current.custom_colors.clone();` in
/// `BadgesConfig::parse_share` makes an older badges file silently clear the local reuse palette.
#[test]
fn parse_share_keeps_local_palette_when_pasted_text_has_no_palette_field() {
    let local_palette = vec![[31, 32, 33], [34, 35, 36]];
    let current = BadgesConfig {
        custom_colors: local_palette.clone(),
        ..BadgesConfig::default()
    };
    let pasted = r#"{"entries": []}"#;

    let parsed = BadgesConfig::parse_share(pasted, &current).expect("entries array is badges JSON");

    assert_eq!(
        parsed.custom_colors, local_palette,
        "pasting an older badges file must not erase this user's reusable colours"
    );
}

/// Regression target: removing the `entries` array validation in `BadgesConfig::parse_share`
/// accepts unrelated JSON as a badge configuration and resets Settings to serde defaults.
#[test]
fn parse_share_requires_an_entries_array_before_deserializing_badges() {
    let current = BadgesConfig::default();

    for text in ["{}", r#"{"entries": {}}"#, r#"{"other": []}"#, "not json"] {
        assert!(
            BadgesConfig::parse_share(text, &current).is_none(),
            "{text:?} is not a badges configuration because it has no entries array"
        );
    }
}

/// Removing the load/paste cleanup would resurrect ChartWall and CHW from an existing badges file;
/// retaining the whole file instead would discard unrelated custom names, codes, and colours.
#[test]
fn hidden_badge_is_dropped_on_load_and_paste_without_touching_public_edits() {
    let hidden = BadgeEntry {
        ordinal: 19,
        name: "Chart Wall".into(),
        code: "CHW".into(),
        color_dark: [1, 2, 3],
        ..BadgeEntry::default()
    };
    let public = BadgeEntry {
        ordinal: 2,
        name: "Edited Drops".into(),
        code: "DRX".into(),
        active: false,
        color_dark: [21, 22, 23],
        ..BadgeEntry::default()
    };
    let current = BadgesConfig {
        entries: vec![hidden.clone(), public.clone()],
        custom_colors: vec![[31, 32, 33]],
        ..BadgesConfig::default()
    };

    let loaded = current.clone().without_hidden_kinds();
    assert_eq!(loaded.entries, vec![public.clone()]);
    assert!(BadgesConfig::default().entry(19).is_none());

    let shared = serde_json::to_string(&current).expect("badge fixture serializes");
    let parsed = BadgesConfig::parse_share(&shared, &current).expect("badge file parses");
    assert_eq!(parsed.entries, vec![public]);
    assert_eq!(parsed.custom_colors, current.custom_colors);
}

/// A `badges.json` as a build before MiniSpread wrote it: kinds up to 23, no `kinds_seen`.
fn older_file() -> serde_json::Value {
    let mut file = serde_json::to_value(BadgesConfig::default()).expect("badges serialize");
    let fields = file.as_object_mut().expect("badges are an object");
    fields.remove("kinds_seen");
    fields["entries"]
        .as_array_mut()
        .expect("entries are an array")
        .retain(|row| row["ordinal"] != 24);
    file
}

/// Without the upgrade a saved file shows every MiniSpread detect as `UNK`, on the settings page
/// there is no row to edit, and a naive "add what is missing" rewrites rows or revives deleted
/// ones.
#[test]
fn older_file_gains_the_new_kind_and_keeps_every_choice() {
    let mut file = older_file();
    let rows = file["entries"].as_array_mut().unwrap();
    rows.retain(|row| row["ordinal"] != 3); // the user deleted Walls
    let spread = rows.iter_mut().find(|row| row["ordinal"] == 18).unwrap();
    spread["code"] = "SPX".into();
    spread["active"] = false.into();
    let saved: Vec<BadgeEntry> = serde_json::from_value(file["entries"].clone()).unwrap();

    let loaded = BadgesConfig::from_stored(&file.to_string()).unwrap();

    let (last, before) = loaded.entries.split_last().unwrap();
    assert_eq!(before, saved);
    assert_eq!((last.ordinal, last.name.as_str()), (24, "MiniSpread"));
    assert_eq!(loaded.code(24, false), "MSP");
    assert_eq!(loaded.code(3, false), "UNK");
}

/// The expert "add type" button hands out 24 first on an older file, so a user may already have
/// set MiniSpread up by hand; a second row for it would never be read.
#[test]
fn a_row_the_user_made_for_the_new_kind_is_kept() {
    let mut file = older_file();
    let own = BadgeEntry {
        ordinal: 24,
        name: "mine".into(),
        code: "MNS".into(),
        ..BadgeEntry::default()
    };
    let rows = file["entries"].as_array_mut().unwrap();
    rows.push(serde_json::to_value(&own).unwrap());

    let loaded = BadgesConfig::from_stored(&file.to_string()).unwrap();

    let of_kind: Vec<_> = loaded.entries.iter().filter(|e| e.ordinal == 24).collect();
    assert_eq!(of_kind, [&own]);
}

/// Dropping the mark on save, or not reading it back, would return a deleted row on every launch.
#[test]
fn a_deleted_new_kind_stays_deleted_after_save_and_load() {
    let mut cfg = BadgesConfig::from_stored(&older_file().to_string()).unwrap();
    cfg.entries.retain(|e| e.ordinal != 24);

    let saved = cfg.to_share_string().unwrap();

    assert_eq!(BadgesConfig::from_stored(&saved).unwrap(), cfg);
}

/// Two kinds under one code are indistinguishable on a detect card.
#[test]
fn default_codes_are_unique() {
    let codes: std::collections::HashSet<_> = DEFAULTS.iter().map(|row| row.2).collect();
    assert_eq!(codes.len(), DEFAULTS.len());
}
