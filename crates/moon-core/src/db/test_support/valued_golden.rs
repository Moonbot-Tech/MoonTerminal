//! Shared valued replica rows and snapshot assertions for the report goldens.

use std::fs;
use std::path::Path;

use rusqlite::{Connection, params};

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

/// Record output in baseline-generation mode or compare it as text.
pub fn check_golden(name: &str, actual: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/report_golden/golden")
        .join(name);
    if std::env::var("MOON_REPORT_WRITE_GOLDENS").as_deref() == Ok("1") {
        fs::create_dir_all(path.parent().unwrap()).expect("create golden directory");
        fs::write(path, actual).expect("write baseline golden file");
    } else {
        let expected = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        assert_eq!(actual, expected.replace("\r\n", "\n"), "{name}");
    }
}

/// Force each write-mode test to report failure after its last file has been written.
pub fn finish_goldens() {
    if std::env::var("MOON_REPORT_WRITE_GOLDENS").as_deref() == Ok("1") {
        panic!("goldens written, re-run without the flag");
    }
}
