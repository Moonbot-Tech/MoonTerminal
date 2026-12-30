//! Methods for the application's shared backend state ([`Backend`]). The struct is declared in
//! `main.rs`, the crate root, so its private fields are visible to descendant modules. Methods in
//! this sibling module use `pub(crate)` because private items here would not be crate-wide.

pub(crate) mod ai_access;
pub(crate) mod ai_apps;
pub(crate) mod ai_switch;
mod alert_sound;
pub(crate) mod bars;
mod blocks;
pub(crate) mod connect_ai;
pub(crate) mod core_cmds;
pub(crate) mod core_move;
pub(crate) mod core_new;
pub(crate) mod core_warn;
mod detect_sound;
mod favorites;
mod figures;
pub(crate) mod key_change;
mod lite;
pub(crate) mod local_core;
mod manual_trading;
mod market_switch;
mod open_request;
mod persistence;
mod problem_sound;
mod quiet;
pub(crate) mod server_chart;
pub(crate) mod station;
pub(crate) mod tape_download;
pub(crate) mod telegram;
#[cfg(test)]
mod tests;
pub(crate) mod traces;
pub(crate) mod trade_sound;

pub(crate) use alert_sound::AlertLeg;
pub(crate) use favorites::FavLocal;
pub(crate) use manual_trading::{
    FIELD_USE_HOOK_STRATEGY, MANUAL_STRATEGY_KIND, ManualSource, ManualStop, ManualTrading,
    hook_of, manual_strategy_id, strat_field_value,
};
// Named only by the private UI-scene overlay, which keeps the trader's stop edits.
#[cfg(uidoc)]
pub(crate) use moon_app::manual_trading::MsExitOverlay;
pub(crate) use open_request::{
    ChartHistoryScope, CompareWith, OpenCompareRequest, OpenMainRequest,
};
pub(crate) use problem_sound::ProblemSoundState;

mod chart_books;
mod chart_consumers;
pub(crate) mod chart_follow;
mod chart_refs;
mod header_coins;
mod main_targets;
#[cfg(test)]
pub(crate) use main_targets::PRIMARY_SCANS;
pub(crate) use main_targets::TabCharts;
mod notify;
mod report_adapters;
pub(crate) use report_adapters::apply_core_names;
mod request_routing;
mod strategy_watch;
mod warn_slices;
mod warnings;
mod workspace_entities;
mod workspace_scope;
pub(crate) use chart_books::ChartBooks;
pub(crate) use workspace_scope::WorkspaceLiveIndex;

pub(crate) use strategy_watch::{PendingStrategyEditWatch, StrategyEditToast};
pub(crate) use warn_slices::PendingWarnSlice;

use crate::Backend;
