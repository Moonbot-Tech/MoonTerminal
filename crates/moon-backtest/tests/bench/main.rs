//! The crate against the real library and a bench of real trades.
//!
//! Neither is in the repository, so every test here is ignored and told where they are:
//!
//! - `MOON_BACKTEST_DIR`: an installed library, as [`moon_backtest::library::Installer`] keeps it;
//! - `MOON_BACKTEST_BENCH`: a directory with `requests/*.bin`, each a Start body without its
//!   18-byte head, and for [`deals`] `facts/*.json`, what the core really did;
//! - `MOON_BACKTEST_OUT`: where results are written for a comparison outside this crate.
//!
//! Run them in the release profile, one at a time: `cargo test -p moon-backtest --release --test
//! bench -- --ignored --nocapture --test-threads 1 <name>`.

mod body;
mod deals;
mod files;
mod runs;

use std::path::PathBuf;

/// A path named by the environment.
fn path(name: &str) -> PathBuf {
    std::env::var_os(name)
        .unwrap_or_else(|| panic!("{name} is not set"))
        .into()
}

/// The bodies of the bench whose names end with `suffix`, by name.
fn requests(suffix: &str) -> Vec<(String, Vec<u8>)> {
    let mut names: Vec<_> = std::fs::read_dir(path("MOON_BACKTEST_BENCH").join("requests"))
        .expect("the bench's requests")
        .map(|entry| entry.expect("a directory entry").path())
        .filter(|path| path.to_string_lossy().ends_with(suffix))
        .collect();
    names.sort();
    assert!(!names.is_empty(), "no requests ending with {suffix}");
    names
        .into_iter()
        .map(|path| {
            let name = path.file_stem().expect("a name").to_string_lossy().into();
            (name, std::fs::read(path).expect("a request"))
        })
        .collect()
}
