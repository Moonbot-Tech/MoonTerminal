//! SQLite snapshots pin schemas, storage settings and serialized payloads.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use anyhow::{Context, ensure};
use moon_core::market::golden::write_fixture;
use rusqlite::{Connection, OpenFlags, types::ValueRef};
use sha2::{Digest, Sha256};

const CLOCK_MS: i64 = 1_798_000_000_000;
const GOLDEN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../moon-market-record/tests/data/market_store_golden.txt"
);

/// Pin the paths, schema, versions, rows and raw codec bytes written by the real stores.
#[test]
fn market_store_matches_the_unmoved_base() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    write_fixture(dir.path(), CLOCK_MS)?;
    let mut dump = String::new();
    dump_dir(&mut dump, dir.path(), "")?;
    let digest = format!("{:x}", Sha256::digest(dump.as_bytes()));
    let snapshot = format!("{digest}\n{dump}");
    if std::env::var("MOON_GOLDEN_BLESS").as_deref() == Ok("1") {
        fs::write(GOLDEN, snapshot)?;
        anyhow::bail!("Golden snapshot written. Re-run without MOON_GOLDEN_BLESS.");
    }
    let expected = fs::read_to_string(GOLDEN)?;
    assert_eq!(expected.lines().next(), Some(digest.as_str()), "{dump}");
    assert_eq!(
        expected, snapshot,
        "checked-in dump disagrees with its digest"
    );
    Ok(())
}

/// Visit files in lexical name order, using stable slash separators even on Windows.
fn dump_dir(dump: &mut String, dir: &Path, prefix: &str) -> anyhow::Result<()> {
    // Enumerate writer output before any read-only connections create SQLite sidecars.
    let mut entries = fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name();
        let name = name.to_str().context("non-UTF-8 fixture path")?;
        let relative = format!("{prefix}{name}");
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            dump_dir(dump, &path, &format!("{relative}/"))?;
        } else {
            ensure!(kind.is_file(), "unexpected fixture entry {relative}");
            let bytes = fs::read(&path)?;
            if bytes.starts_with(b"SQLite format 3\0") {
                writeln!(dump, "sqlite {relative:?}")?;
                dump_sqlite(dump, &path)?;
            } else {
                writeln!(dump, "file {relative:?} {}", hex(&bytes))?;
            }
        }
    }
    Ok(())
}

/// Read a closed database in read-only mode so SQLite reports its persisted journal mode.
fn dump_sqlite(dump: &mut String, path: &Path) -> anyhow::Result<()> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    writeln!(dump, "user_version {version}")?;
    let auto_vacuum: i64 = conn.query_row("PRAGMA auto_vacuum", [], |row| row.get(0))?;
    writeln!(dump, "auto_vacuum {auto_vacuum}")?;
    let journal_mode: String = conn.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
    writeln!(dump, "journal_mode {journal_mode}")?;
    let page_size: i64 = conn.query_row("PRAGMA page_size", [], |row| row.get(0))?;
    writeln!(dump, "page_size {page_size}")?;

    let mut schema =
        conn.prepare("SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY name")?;
    let mut rows = schema.query([])?;
    let mut tables = Vec::new();
    while let Some(row) = rows.next()? {
        let kind: String = row.get(0)?;
        let name: String = row.get(1)?;
        let table: String = row.get(2)?;
        let sql: Option<String> = row.get(3)?;
        writeln!(dump, "schema {kind} {name:?} {table:?} {sql:?}")?;
        if kind == "table" {
            tables.push(name);
        }
    }
    for table in tables {
        dump_table(dump, &conn, &table)?;
    }
    Ok(())
}

/// Dump rowid tables in insertion order and WITHOUT ROWID tables in primary-key order.
fn dump_table(dump: &mut String, conn: &Connection, table: &str) -> anyhow::Result<()> {
    let without_rowid: bool = conn.query_row(
        "SELECT wr FROM pragma_table_list WHERE schema = 'main' AND name = ?1",
        [table],
        |row| row.get(0),
    )?;
    let order = if without_rowid {
        conn.prepare("SELECT name FROM pragma_table_info(?1) WHERE pk > 0 ORDER BY pk")?
            .query_map([table], |row| row.get::<_, String>(0))?
            .map(|column| column.map(|name| ident(&name)))
            .collect::<rusqlite::Result<Vec<_>>>()?
            .join(", ")
    } else {
        "rowid".into()
    };
    writeln!(dump, "table {table:?}")?;
    // Schema-provided identifiers are quoted individually. All predicate values are bound.
    let mut stmt = conn.prepare(&format!("SELECT * FROM {} ORDER BY {order}", ident(table)))?;
    let columns = stmt.column_count();
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        for column in 0..columns {
            match row.get_ref(column)? {
                ValueRef::Null => write!(dump, " null")?,
                ValueRef::Integer(n) => write!(dump, " int:{n}")?,
                ValueRef::Real(n) => write!(dump, " real:{:016x}", n.to_bits())?,
                ValueRef::Text(s) => write!(dump, " text:{:?}", std::str::from_utf8(s)?)?,
                ValueRef::Blob(b) => write!(dump, " blob:{}", hex(b))?,
            }
        }
        writeln!(dump)?;
    }
    Ok(())
}

/// Quote identifiers returned by SQLite, including embedded double quotes.
fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Render bytes without decoding or modifying any codec fields.
fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(&mut out, "{byte:02x}").expect("write to String");
    }
    out
}
