//! Shared SQLite snapshot formatting for the host and standalone store proofs.

use std::fmt::Write as _;
use std::fs;
use std::io::Read as _;
use std::path::Path;

use anyhow::{Context, ensure};
use flate2::read::DeflateDecoder;
use rusqlite::{Connection, OpenFlags, types::ValueRef};

/// Visit files in lexical name order, using stable slash separators even on Windows.
pub(super) fn dump_dir(dump: &mut String, dir: &Path, prefix: &str) -> anyhow::Result<()> {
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
    let packed_ticks = (table == "packs")
        .then(|| stmt.column_index("ticks"))
        .transpose()?;
    let columns = stmt.column_count();
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        for column in 0..columns {
            match row.get_ref(column)? {
                ValueRef::Null => write!(dump, " null")?,
                ValueRef::Integer(n) => write!(dump, " int:{n}")?,
                ValueRef::Real(n) => write!(dump, " real:{:016x}", n.to_bits())?,
                ValueRef::Text(s) => write!(dump, " text:{:?}", std::str::from_utf8(s)?)?,
                ValueRef::Blob(b) if packed_ticks == Some(column) => {
                    let bytes = inflate_packed_ticks(b)?;
                    write!(dump, " blob:{}", hex(&bytes))?;
                }
                ValueRef::Blob(b) => write!(dump, " blob:{}", hex(b))?,
            }
        }
        writeln!(dump)?;
    }
    Ok(())
}

/// Preserve the count varint and packed columns while ignoring the compressor's block choices.
fn inflate_packed_ticks(blob: &[u8]) -> anyhow::Result<Vec<u8>> {
    let count_end = blob
        .iter()
        .take(10)
        .position(|byte| byte & 0x80 == 0)
        .context("missing packed tick count")?
        + 1;
    let (count, compressed) = blob.split_at(count_end);
    let mut bytes = count.to_vec();
    if count != [0] {
        ensure!(!compressed.is_empty(), "missing packed tick columns");
        DeflateDecoder::new(compressed)
            .read_to_end(&mut bytes)
            .context("inflate packed tick columns")?;
    } else {
        ensure!(compressed.is_empty(), "empty tick pack contains a payload");
    }
    Ok(bytes)
}

/// Quote identifiers returned by SQLite, including embedded double quotes.
fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Render the supplied bytes as lowercase hexadecimal.
fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(&mut out, "{byte:02x}").expect("write to String");
    }
    out
}
