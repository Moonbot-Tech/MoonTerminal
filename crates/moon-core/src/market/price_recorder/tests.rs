use super::{read, read_bounded, remote::Importer};
use crate::config::paths::{db_dir_path, market_prices_db_path_no_create, set_data_dir_override};

/// Exercise both legacy readers and the importer in a fresh process with its own data root.
#[test]
fn host_adapters_keep_database_initialization() {
    const DATA_ROOT: &str = "MOON_PRICE_ADAPTER_TEST_ROOT";
    if let Some(root) = std::env::var_os(DATA_ROOT) {
        assert!(set_data_dir_override(root.into()));
        let db_dir = db_dir_path();
        let path = market_prices_db_path_no_create();
        assert!(!db_dir.exists());
        assert!(read_bounded("XALPHA", "UNIT_01", 0, 1).unwrap().is_empty());
        assert!(!db_dir.exists());
        assert!(read("XALPHA", "UNIT_01", 0, 1).unwrap().is_empty());
        assert!(db_dir.is_dir());
        assert!(!path.exists());

        let mut importer = Importer::open().unwrap();
        assert!(path.is_file());
        let inner: &mut moon_market_record::price::remote::Importer = &mut importer;
        inner.finish().unwrap();
        return;
    }

    // The host resolver initializes migrations once per process. Isolate that state from peers.
    let temp = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "market::price_recorder::tests::host_adapters_keep_database_initialization",
        ])
        .env(DATA_ROOT, temp.path().join("uncreated"))
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
