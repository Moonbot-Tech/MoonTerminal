//! Settings previews preserve unrelated state and expose the same exact paths as ActiveLib.

use super::*;

/// An unrelated field may change between preview and dispatch; a touched field may not.
#[test]
fn preview_is_scoped_to_exact_touched_fields() {
    let mut config = SharedConfig::default();
    let changes = BTreeMap::from([("trading.log_level".into(), json!(3))]);
    let original = preview(&config, &changes).unwrap();
    config.trading.fixed_trade_balance = 123.456789;
    assert_eq!(preview(&config, &changes).unwrap(), original);
    config.trading.log_level = 2;
    assert_ne!(
        preview(&config, &changes).unwrap()["before"],
        original["before"]
    );
    config.trading.log_level = 3;
    assert!(matches(&config, &original["after"]).unwrap());
}

/// Returned schemas retain service read-only markers and fixed-array lengths.
#[test]
fn field_catalog_resolves_types_and_current_values() {
    let config = SharedConfig::default();
    let field = read(&config, Some("ui.markets_table_config.col_vis"), 0, false).unwrap();
    assert_eq!(field["fields"][0]["schema"]["minItems"], 41);
    assert_eq!(field["fields"][0]["value"].as_array().unwrap().len(), 41);
    let version = read(&config, Some("config_version"), 0, false).unwrap();
    assert_eq!(version["fields"][0]["schema"]["readOnly"], true);
    assert!(read(&config, Some("signals.unknown_tail"), 0, false).is_err());
    let unknown = read(&config, Some("trading.unknown_tail"), 0, false).unwrap_err();
    assert!(
        unknown
            .to_string()
            .contains("settings_read with compact=true")
    );
    assert!(unknown.to_string().contains("Catalogue examples: trading."));
    let offset = read(&config, Some("config_version"), 1, false).unwrap_err();
    assert!(offset.to_string().contains("omit offset"));
}

#[test]
fn issue54_compact_settings_keep_values_and_source_with_smaller_page() {
    let config = SharedConfig::default();
    let full = read(&config, None, 0, false).unwrap();
    let compact = read(&config, None, 0, true).unwrap();
    assert_eq!(compact["source"], full["source"]);
    assert_eq!(compact["contract"], full["contract"]);
    assert_eq!(compact["next_offset"], full["next_offset"]);
    for (row, old) in compact["fields"]
        .as_array()
        .unwrap()
        .iter()
        .zip(full["fields"].as_array().unwrap())
    {
        assert_eq!(row["value"], old["value"]);
        assert_eq!(row["path"], old["path"]);
        assert!(row.get("schema").is_none());
    }
    assert!(compact.to_string().len() < full.to_string().len());
    assert_eq!(compact["has_more"], true);
    let next = read(
        &config,
        None,
        compact["next_offset"].as_u64().unwrap() as usize,
        true,
    )
    .unwrap();
    assert_ne!(compact["fields"][39]["path"], next["fields"][0]["path"]);
}
