//! Terminal adapters and the tape replay model used by the tuner.

pub use moon_tape_model::ticks::*;

pub mod deals;
pub mod deltas;
pub mod known_fields;
pub mod quotes;
pub mod replay;
pub mod tapes;

pub use deals::{DealsRead, read_deals, read_traded, zone_minutes_at};

#[cfg(test)]
mod tests;
