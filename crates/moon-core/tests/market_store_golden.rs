//! SQLite snapshots pin schemas, storage settings and serialized payloads.

use std::fs;

use moon_core::market::golden::write_fixture;
use sha2::{Digest, Sha256};

#[path = "../../moon-market-record/tests/support/store_dump.rs"]
mod store_dump;
use store_dump::dump_dir;

const CLOCK_MS: i64 = 1_798_000_000_000;
const GOLDEN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../moon-market-record/tests/data/market_store_golden.txt"
);

/// Pin the paths, schema, versions, rows and uncompressed store payloads.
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
