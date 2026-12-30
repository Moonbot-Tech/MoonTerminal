//! Manual trading: order sizing and terms, exits, per-order stops, Panic Sell, and the per-core
//! manual-strategy selection.
//!
//! The logic runs on [`ManualView`] / [`ManualEdit`], which borrow the [`ManualTrading`] state
//! together with the core sessions and the config it reads, so any host holding a
//! `SessionManager` and an `AppConfig` prices and routes a manual order with this one copy. The
//! two inputs that belong to a host's own UI come in from the host: a window group's active
//! trading core, and the words a refusal or an edit's outcome is reported in.

#[cfg(test)]
mod tests;

mod exits;
mod ownership;
mod panic;
mod selectors;
mod sizing;
mod slots;
mod state;
mod stops;
mod strategy_state;
mod terms;
mod types;

pub use panic::{BuyCancelReport, PanicPress};
pub use state::{ManualEdit, ManualTrading, ManualView};
pub use stops::StopDesk;
pub use terms::{
    ManualOrderRefusal, ManualOrderTerms, apply_group_exit_edit, hook_of, manual_strategy_id,
    planned_sell_price, strat_field_value,
};
pub use types::{
    FIELD_USE_HOOK_STRATEGY, IGNORE_SELL_LOCAL_TTL, MANUAL_STRATEGY_KIND, ManualExit, ManualSource,
    ManualStop, MsExitOverlay,
};
