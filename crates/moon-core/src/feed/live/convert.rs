//! Pure moonproto-to-terminal snapshot projections (license/client-settings/lev/runtime),
//! targeted edits to retained settings snapshots, and order-row (`OrderRow`) construction.

use std::collections::HashMap;
use std::sync::Arc;

use moonproto::state::{
    Order, OrderTraceChartPoint, OrderTraceLine, TelegramActiveProxy, TelegramAuthDetails,
    TelegramCodeType, TelegramError, TelegramServiceState, TelegramState,
};
use moonproto::{Event, MoonClient};

use crate::config::TakeProfitMode;
use crate::feed::{
    ApiKeyExpiry, ClientSettings, ClientSettingsEdit, ConnFault, ConnFaultKind, CoreFeatures,
    CoreIdentityFacts, CoreInitStep, CoreProblem, CoreProblemCategory, CoreProblems,
    CoreStartupState, CoreStartupStatus, CoreSysStatus, CoreTelegramActiveProxy,
    CoreTelegramAuthDetails, CoreTelegramCodeType, CoreTelegramError, CoreTelegramService,
    CoreTelegramState, EngineActionKind, EngineActionResult, LicenseState, MoonStreamerAction,
    NewsSnapshot, OrderRow, OrderTrace, OrderTracePoint, RuntimeState, WalletKind,
};
use moon_core_settings::ProfitState;
use moon_strategy_ops::fields::strat_kind_name;

mod client_edit;
mod identity;
mod moon_streamer;
mod news_trace;
mod orders;
mod settings;
mod wallet;

pub(super) use client_edit::apply_client_settings_edit;
pub(super) use identity::{
    api_key_expiry_from_proto, bind_fault, conn_fault_from_proto, endpoint_fault, key_fault,
    stall_fault,
};
pub(super) use moon_streamer::{moon_streamer_from_proto, moon_streamer_source_to_proto};
pub(super) use news_trace::{
    license_state_from_proto, news_snapshot_from_proto, problems_from_proto, telegram_from_proto,
};
pub(in crate::feed) use orders::order_market_display;
pub(super) use orders::{
    build_captured_rows, build_snapshot_rows, order_finals, overlay_captured_rows,
    round_trip_fee_pct,
};
pub use orders::{percentage_stop_price, percentage_take_price};
pub(super) use settings::{
    client_settings_from_proto, core_features_from_proto, core_test_build_from_proto,
    core_update_progress_from_proto, profit_state_from_proto, runtime_state_from_proto,
    settings_event_snapshot, snapshot_when, startup_status_from_proto, sys_status_from_proto,
};
pub(super) use wallet::{engine_action_result, folders_from_proto, strategies_publish_sig};

use moon_streamer::moon_streamer_source_from_proto;

#[cfg(test)]
use identity::{api_days_and_unlimited, kept_at_unix};
#[cfg(test)]
use news_trace::{problems_supported, wire_text};
#[cfg(test)]
use orders::{
    armed_unfixed_stop_price, contract_qty_in_coins, exit_leg_conversion_price, stop_distance_pct,
    stop_loss_line_price,
};
#[cfg(test)]
use wallet::display_folder_paths;

#[cfg(test)]
mod tests;
