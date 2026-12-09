//! Core settings projections and masked writes to MoonProto shared snapshots.

mod coin_list;
mod model;
mod wire;

pub use coin_list::split_coin_list;
pub use model::*;
pub use wire::{FieldMask, apply_core_config, core_config_from_proto, rejection_within_mask};
