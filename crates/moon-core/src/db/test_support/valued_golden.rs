//! Shared valued replica rows and snapshot assertions for the report goldens.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use rusqlite::{Connection, params};
use serde_json::Value;

/// Seed the healthy trades with both an identity quote and a quote that requires a rate.
pub fn seed_report(conn: &Connection, trades: &[(i64, f64, &str)]) {
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, core_name TEXT NOT NULL, newrecid INTEGER NOT NULL,
             closedate INTEGER, buydate INTEGER, profitbtc REAL, spentbtc REAL,
             coin TEXT, strategyid INTEGER, isshort INTEGER, emulator INTEGER, deleted INTEGER,
             basecurrency INTEGER, PRIMARY KEY (core_uid, newrecid)
         );",
    )
    .expect("create healthy replica fixture");
    for (i, &(close, profit, coin)) in trades.iter().enumerate() {
        let (coin, quote) = if coin == "ETHUSDT" {
            ("ETHUSDC", 8)
        } else {
            (coin, 1)
        };
        conn.execute(
            "INSERT INTO orders_rep VALUES (1, 'CORE-A', ?1, ?2, ?2 - 300, ?3, 100.0,
                                            ?4, 7, 0, 0, 0, ?5)",
            params![i as i64 + 1, close, profit, coin, quote],
        )
        .expect("insert healthy replica trade");
    }
}

/// Record or compare a golden, sorting JSON keys independently of Cargo features.
pub fn check_golden(name: &str, actual: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/report_golden/golden")
        .join(name);
    let is_json = path.extension().is_some_and(|ext| ext == "json");
    let actual = if is_json {
        Cow::Owned(canonical_json(name, actual))
    } else {
        Cow::Borrowed(actual)
    };
    if std::env::var("MOON_REPORT_WRITE_GOLDENS").as_deref() == Ok("1") {
        fs::create_dir_all(path.parent().unwrap()).expect("create golden directory");
        fs::write(path, actual.as_bytes()).expect("write baseline golden file");
    } else {
        let expected = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        let expected = if is_json {
            canonical_json(name, &expected)
        } else {
            expected.replace("\r\n", "\n")
        };
        assert_eq!(actual, expected, "{name}");
    }
}

/// Render JSON with sorted object keys and the golden files' trailing newline.
fn canonical_json(name: &str, input: &str) -> String {
    let value = serde_json::from_str(input)
        .unwrap_or_else(|error| panic!("parse JSON golden {name}: {error}"));
    let rendered = serde_json::to_string_pretty(&sort_json_keys(value))
        .expect("serialize canonical JSON golden");
    format!("{rendered}\n")
}

/// Sort before inserting into the JSON map, which may preserve insertion order.
fn sort_json_keys(value: Value) -> Value {
    match value {
        Value::Object(object) => {
            let sorted: BTreeMap<_, _> = object
                .into_iter()
                .map(|(key, value)| (key, sort_json_keys(value)))
                .collect();
            Value::Object(sorted.into_iter().collect())
        }
        Value::Array(values) => Value::Array(values.into_iter().map(sort_json_keys).collect()),
        other => other,
    }
}

/// Force each write-mode test to report failure after its last file has been written.
pub fn finish_goldens() {
    if std::env::var("MOON_REPORT_WRITE_GOLDENS").as_deref() == Ok("1") {
        panic!("goldens written, re-run without the flag");
    }
}
