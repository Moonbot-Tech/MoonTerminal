//! Mapping and comparison of the parts of a shared snapshot that a settings edit can name.

mod field_mask;
mod from_proto;
mod wire_writers;

pub use field_mask::{FieldMask, rejection_within_mask};
pub use from_proto::core_config_from_proto;
pub use wire_writers::apply_core_config;

#[cfg(test)]
mod tests;
