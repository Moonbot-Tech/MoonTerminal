//! Data and calculations for modelling trades from recorded market tape.
//!
//! See the [crate README](#moon-tape-model) for the public inputs, outputs, and feature flags.

#![doc = include_str!("../README.md")]

pub mod build_name;
pub mod coin_key;
pub mod coin_pick;
pub mod coverage;
pub mod fields;
pub mod metrics;
pub mod observe;
pub mod prices;
pub mod range_pick;
pub mod rounding;
pub mod schema;
pub mod strategy_deps;
pub mod tape;
pub mod threshold_search;
pub mod ticks;
pub mod window;
