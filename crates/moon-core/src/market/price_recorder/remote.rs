//! Configured database entry points for the station price pull.

use moon_market_record::price::remote;

use crate::config::paths::market_prices_db_path;
use crate::station_api::{PriceHeld, PriceIndex, PriceKey, Prices, TapeWant};

pub use remote::{PULL_EDGE_MS, encode_piece};

/// List price stretches from the station database, preserving host path initialization.
pub fn index(
    since_ms: i64,
    after: Option<&PriceKey>,
    budget: usize,
) -> rusqlite::Result<PriceIndex> {
    remote::index_at(&market_prices_db_path(), since_ms, after, budget)
}

/// Fetch requested pieces from the station database.
pub fn fetch(items: &[TapeWant], budget: usize) -> rusqlite::Result<Prices> {
    remote::fetch_at(&market_prices_db_path(), items, budget)
}

/// Compare the station listing with the configured local database.
pub fn lacking(held: Vec<PriceHeld>, now_ms: i64) -> rusqlite::Result<Vec<TapeWant>> {
    remote::lacking_for_host_at(&super::WRITER, &market_prices_db_path(), held, now_ms)
}

/// The station-price importer bound to the host's configured database.
pub struct Importer(remote::Importer);

impl Importer {
    /// Open or create the local price database after host directory initialization.
    pub fn open() -> rusqlite::Result<Self> {
        remote::Importer::open_at(&market_prices_db_path()).map(Self)
    }
}

impl std::ops::Deref for Importer {
    type Target = remote::Importer;

    /// Expose the underlying import operations and counters.
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for Importer {
    /// Delegate mutable import operations to the same writer.
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
