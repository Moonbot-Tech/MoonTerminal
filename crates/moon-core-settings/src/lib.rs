#![doc = include_str!("../README.md")]

mod model;
mod sequence;
mod wire;

pub use model::*;
pub use moon_tape_model::coin_key::split_coin_list;
pub use moonproto::{MoonClientError, shared_config::SharedConfig};
pub use sequence::{ECHO_TIMEOUT, MAX_ATTEMPTS, SharedConfigSequence, SharedConfigTransport};
pub use wire::{FieldMask, apply_core_config, core_config_from_proto, rejection_within_mask};
