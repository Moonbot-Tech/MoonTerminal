//! Shared filesystem reserve and packed-tape growth accounting.

#[cfg(test)]
pub(crate) use moon_market_record::disk::vacuum_has_room_with;
pub use moon_market_record::disk::{
    MIN_FREE_BYTES, MIN_FREE_SHARE, disk_space, reserve, spendable, tape_ceiling, vacuum_has_room,
};

#[cfg(test)]
mod tests;
