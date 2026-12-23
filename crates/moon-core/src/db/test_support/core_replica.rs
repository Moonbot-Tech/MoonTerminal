//! A replica with the columns a current core announces, built through the production schema and
//! upsert statements, so a test cannot read a column no real replica has.

use rusqlite::Connection;
use rusqlite::types::Value;

use crate::db::rep;

/// Every field of the current core's report schema, in the core's order and spelling.
const COLUMNS: &[(&str, &str)] = &[
    ("exOrderID", "TEXT"),
    ("Coin", "TEXT"),
    ("BuyDate", "INT"),
    ("SellSetDate", "INT"),
    ("CloseDate", "INT"),
    ("Quantity", "REAL"),
    ("BuyPrice", "REAL"),
    ("SellPrice", "REAL"),
    ("SpentBTC", "REAL"),
    ("GainedBTC", "REAL"),
    ("ProfitBTC", "REAL"),
    ("Source", "INT"),
    ("Channel", "INT"),
    ("ChannelName", "TEXT"),
    ("Status", "INT"),
    ("Comment", "TEXT"),
    ("BaseCurrency", "INT default 0"),
    ("BoughtQ", "REAL"),
    ("BTC1hDelta", "REAL"),
    ("Exchange1hDelta", "REAL"),
    ("SignalType", "TEXT"),
    ("SellReason", "TEXT"),
    ("StrategyID", "sqlite3_uint64 default 0"),
    ("FName", "TEXT"),
    ("deleted", "INT default 0"),
    ("Emulator", "INT default 0"),
    ("Imp", "INT default 0"),
    ("BTC24hDelta", "REAL default 0"),
    ("Exchange24hDelta", "REAL default 0"),
    ("bvsvRatio", "REAL default 0"),
    ("BTC5mDelta", "REAL default 0"),
    ("IsShort", "INT default 0"),
    ("Pump1H", "REAL default 0"),
    ("Dump1H", "REAL default 0"),
    ("d24h", "REAL default 0"),
    ("d3h", "REAL default 0"),
    ("d1h", "REAL default 0"),
    ("d15m", "REAL default 0"),
    ("d5m", "REAL default 0"),
    ("d1m", "REAL default 0"),
    ("dBTC1m", "REAL default 0"),
    ("PriceBug", "REAL default 0"),
    ("Vd1m", "REAL default 0"),
    ("Lev", "INT default 1"),
    ("hVol", "REAL default 0"),
    ("hVolF", "REAL default 0"),
    ("dVol", "REAL default 0"),
    ("TaskID", "INT default 0"),
    ("TakeProfitLag", "INT default 0"),
    ("da1m", "REAL default 0"),
    ("d5s", "REAL default 0"),
    ("dmark", "REAL default 0"),
    ("newRecID", "sqlite3_int64 default 0"),
    ("ReportUID", "sqlite3_int64 default 0"),
    ("BuyDateMs", "sqlite3_int64"),
    ("SellSetDateMs", "sqlite3_int64"),
    ("CloseDateMs", "sqlite3_int64"),
    ("BuySetDateMs", "sqlite3_int64 default 0"),
    ("BuyCorridorDown", "REAL default 0"),
    ("BuyCorridorUp", "REAL default 0"),
];

/// Initialize `conn` as the writer does on start and apply the announced columns.
pub(crate) fn build(conn: &Connection) {
    crate::db::init_db(conn).expect("report metadata");
    let mut state = super::rep_init(conn);
    rep::add_columns(conn, &mut state, 0, COLUMNS.iter().copied()).expect("announced columns");
}

/// Upsert one row under the replication key, naming only the fields given.
///
/// Args:
///     fields: `(column, value)` in the replica's lowercase spelling.
pub(crate) fn put(conn: &Connection, core_uid: u64, rec_id: i64, fields: &[(&str, Value)]) {
    let names: Vec<String> = fields.iter().map(|(name, _)| name.to_string()).collect();
    let mut params = vec![
        Value::Integer(core_uid as i64),
        Value::Text("core".into()),
        Value::Integer(rec_id),
    ];
    params.extend(fields.iter().map(|(_, value)| value.clone()));
    conn.execute(
        &rep::upsert_sql(&names),
        rusqlite::params_from_iter(params.iter()),
    )
    .expect("row");
}

/// Record that `core_uid`'s clock runs `offset_secs` east of UTC, for all of its rows.
pub(crate) fn measure_offset(conn: &Connection, core_uid: u64, offset_secs: i32) {
    rep::core_offset::ensure_table(conn).expect("offset table");
    rep::core_offset::store_segment(conn, core_uid, 0, offset_secs, 0, "test").expect("offset");
}
