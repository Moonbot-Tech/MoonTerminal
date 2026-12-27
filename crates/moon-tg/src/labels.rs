//! Navigation, labels and service status in the user's language.
//!
//! The transport never invents prose: every button, page label and status line it shows comes from
//! here, through this crate's dictionary.

use std::borrow::Cow;
use std::sync::mpsc::SyncSender;

use crate::t;
use moon_core::config::telegram_menu::MenuItem;
use moon_core::config::{Language, TelegramConfig};
use moon_core::telegram::TelegramStatus;
use moon_core::telegram::api::{KeyboardButton, ReplyKeyboardMarkup, ReplyMarkup};
use moon_core::telegram::runtime::Response;
use moon_core::venue::{CoreVenue, caption};

/// Translate one caption key through this crate's dictionary.
fn tr(key: &str) -> Cow<'_, str> {
    t!(key)
}

/// Exchange section caption in the user's language, as every terminal core list spells it.
pub(crate) fn section_label(venue: Option<&CoreVenue>) -> String {
    caption::venue_section_label(venue, &tr)
}

/// Nonblocking localized response; a disconnected requester cannot stall the owner thread.
pub(crate) fn answer(reply: &SyncSender<Response>, text: String) {
    let _ = reply.try_send(Response::Text {
        text,
        keyboard: None,
    });
}
/// The period and command help a chat gets for a request it cannot run; what the bot depends on
/// is `host`'s.
pub(crate) fn report_help(host: crate::HostKind) -> String {
    match host {
        crate::HostKind::Terminal => t!("telegram.report_help"),
        crate::HostKind::Station => t!("telegram.report_help_station"),
    }
    .to_string()
}

/// Render service health through the Telegram locale domain.
pub fn status_text(status: &TelegramStatus) -> String {
    match status {
        TelegramStatus::Stopping => t!("telegram.stopping"),
        TelegramStatus::Disabled => t!("telegram.state.disabled"),
        TelegramStatus::Starting => t!("telegram.state.starting"),
        TelegramStatus::Unpaired | TelegramStatus::Paired { .. } => t!("telegram.state.connected"),
        TelegramStatus::RateLimited { retry_after_secs } => {
            t!("telegram.rate_limited", seconds = retry_after_secs)
        }
        TelegramStatus::Unavailable => t!("telegram.state.unavailable"),
        TelegramStatus::Conflict => t!("telegram.state.conflict"),
        TelegramStatus::Stopped => t!("telegram.stopped"),
    }
    .to_string()
}

/// The reply keyboard under the chat: the bot's configured menu (`TelegramConfig::bot`) limited to
/// what this chat may use. Status is a station owner's only; a menu with nothing left to show
/// keeps the Report section, so a chat is never left without a way in.
pub(crate) fn navigation_keyboard(
    host: crate::HostKind,
    owner: bool,
    telegram: &TelegramConfig,
) -> ReplyMarkup {
    let locale = rust_i18n::locale();
    let mut rows = telegram
        .bot
        .menu
        .visible(|item| keyboard_admits(item, host, owner));
    if rows.is_empty() {
        rows = vec![vec![MenuItem::Report]];
    }
    let keyboard = rows
        .into_iter()
        .map(|row| {
            row.into_iter()
                .map(|item| KeyboardButton {
                    text: button_text(item, locale.as_ref()),
                    style: None,
                })
                .collect()
        })
        .collect();
    // Not persistent: a chat can fold the keyboard away and open it with the keyboard icon, and
    // Android's Back closes it and then leaves the chat instead of being swallowed by it.
    ReplyMarkup::Reply(ReplyKeyboardMarkup {
        keyboard,
        resize_keyboard: true,
        is_persistent: false,
    })
}

/// The keyboard of a station's owner, whom the station's status answers: built on the station's
/// loop, where its configuration is, for the reply sent from a thread
/// ([`crate::station_status_reply`]).
pub fn station_owner_navigation(telegram: &TelegramConfig) -> ReplyMarkup {
    navigation_keyboard(crate::HostKind::Station, true, telegram)
}

/// Whether a chat's reply keyboard may carry `item`: Status only for a station's owner,
/// Settings and Control only for the owner.
pub(crate) fn keyboard_admits(item: MenuItem, host: crate::HostKind, owner: bool) -> bool {
    match item {
        MenuItem::Status => host == crate::HostKind::Station && owner,
        MenuItem::Settings | MenuItem::Control => owner,
        _ => true,
    }
}

/// A menu item's caption with its glyph, as a button shows it in `locale`.
pub(crate) fn button_text(item: MenuItem, locale: &str) -> String {
    let key = format!("telegram.button_{}", item.id());
    format!("{} {}", item_icon(item), t!(&key, locale = locale))
}

/// Stable glyphs are kept outside localization dictionaries and shared by rendering and aliases.
fn item_icon(item: MenuItem) -> &'static str {
    match item {
        MenuItem::Today => "\u{1f4c5}",
        MenuItem::Yesterday => "\u{23ee}",
        MenuItem::Month => "\u{1f5d3}",
        MenuItem::LastMonth => "\u{1f4c6}",
        MenuItem::Daily => "\u{1f5d2}",
        MenuItem::Custom => "\u{1f50e}",
        MenuItem::Help => "\u{2139}\u{fe0f}",
        MenuItem::Status => "\u{1f4e1}",
        MenuItem::Report => "\u{1f4ca}",
        MenuItem::Settings => "\u{2699}\u{fe0f}",
        MenuItem::Control => "\u{1f39b}\u{fe0f}",
    }
}

/// Page and transport keys whose text names what the bot depends on: a station has its own
/// wording, under the same key with `_station` appended.
const STATION_WORDED: &[&str] = &[
    "mini_shell_denied",
    "mini_shell_unreachable",
    "mini_error_busy",
    "mini_shell_check_failed_note",
    "mini_error_noreply_note",
    "mini_error_timeout",
    "mini_error_busy_title",
    "mini_error_pair",
    "report_delivery_failed",
];

/// The report-delivery failure a chat is shown; what the bot depends on is `host`'s.
pub(crate) fn report_delivery_failed(host: crate::HostKind) -> String {
    match host {
        crate::HostKind::Terminal => t!("telegram.report_delivery_failed"),
        crate::HostKind::Station => t!("telegram.report_delivery_failed_station"),
    }
    .to_string()
}

/// Compose Mini App page and shell labels, plus reply-button aliases in the UI locale domain.
///
/// Args:
///     host: Which process runs the bot; a station swaps in its own wording ([`STATION_WORDED`]).
///
/// Returns:
///     Page and shell labels in the current locale, plus reply-button aliases for every
///     `Language::ALL` code so an earlier keyboard still works after a locale change.
pub(crate) fn telegram_labels(host: crate::HostKind) -> std::collections::BTreeMap<String, String> {
    let mut labels: std::collections::BTreeMap<String, String> = [
        ("menu_miniapp".to_string(), t!("telegram.open").to_string()),
        (
            "mini_shell_checking".to_string(),
            t!("telegram.mini_shell_checking").to_string(),
        ),
        (
            "mini_shell_denied".to_string(),
            t!("telegram.mini_shell_denied").to_string(),
        ),
        (
            "mini_shell_unreachable".to_string(),
            t!("telegram.mini_shell_unreachable").to_string(),
        ),
        ("refusal".to_string(), t!("telegram.refusal").to_string()),
        ("locale".to_string(), rust_i18n::locale().to_string()),
    ]
    .into_iter()
    .collect();
    labels.insert(
        "report_delivery_failed".into(),
        t!("telegram.report_delivery_failed").to_string(),
    );
    // Keep old keyboard labels usable after the desktop locale changes.
    for locale in Language::ALL.map(Language::code) {
        // The keyboard's Mini App button is gone; one still installed opens the app.
        for (name, icon) in [
            ("home", "\u{1f4ca}"),
            ("help", "\u{2753}"),
            ("miniapp", "\u{1f4f1}"),
        ] {
            let key = format!("telegram.button_{name}");
            labels.insert(
                format!("button_{name}_legacy_emoji_{locale}"),
                format!("{icon} {}", t!(&key, locale = locale)),
            );
        }
        // Status is a station's own: only its labels carry it (below).
        for item in MenuItem::ALL.into_iter().filter(|&i| i != MenuItem::Status) {
            labels.insert(
                format!("button_{}_emoji_{locale}", item.id()),
                button_text(item, locale),
            );
        }
        for name in ["today", "yesterday", "month", "lastmonth", "daily", "home"] {
            let key = format!("telegram.button_{name}");
            labels.insert(
                format!("button_{name}_{locale}"),
                t!(&key, locale = locale).to_string(),
            );
        }
        labels.insert(
            format!("button_miniapp_{locale}"),
            t!("telegram.mini_open", locale = locale).to_string(),
        );
        labels.insert(
            format!("button_help_{locale}"),
            t!("telegram.button_help", locale = locale).to_string(),
        );
    }
    // The command list the chat's menu button shows (`setMyCommands`): what every chat may use.
    for (command, key) in [
        ("today", "telegram.button_today"),
        ("yesterday", "telegram.button_yesterday"),
        ("month", "telegram.button_month"),
        ("lastmonth", "telegram.button_lastmonth"),
        ("daily", "telegram.help_daily"),
        ("hour", "telegram.help_hour"),
        ("help", "telegram.button_help"),
    ] {
        labels.insert(format!("command_{command}"), t!(key).to_string());
    }
    for key in MINI_LABEL_KEYS {
        let path = format!("telegram.{key}");
        labels.insert((*key).to_string(), t!(&path).to_string());
    }
    for (kind, panel_key) in moon_core::feed::fault_keys::FAULT_KIND_SHORT_KEYS {
        let path = (*panel_key).to_string();
        labels.insert(format!("mini_fault_{kind}"), t!(&path).to_string());
    }
    if host == crate::HostKind::Station {
        for key in STATION_WORDED {
            let path = format!("telegram.{key}_station");
            labels.insert((*key).to_string(), t!(&path).to_string());
        }
        // Only a station's bot knows its status button: a terminal's never parses it.
        for locale in Language::ALL.map(Language::code) {
            labels.insert(
                format!("button_status_emoji_{locale}"),
                button_text(MenuItem::Status, locale),
            );
            labels.insert(
                format!("button_status_{locale}"),
                t!("telegram.button_status", locale = locale).to_string(),
            );
        }
    }
    labels
}

/// Mini App page keys. Values live in the locale files; this list only wires the lookup.
const MINI_LABEL_KEYS: &[&str] = &[
    "mini_title",
    "mini_tab_report",
    "mini_age_updated",
    "mini_age_now",
    "mini_age_loading",
    "mini_age_refreshing",
    "mini_age_none",
    "mini_age_failed",
    "mini_age_read",
    "mini_age_secs",
    "mini_age_mins",
    "mini_more_clock",
    "mini_more_no_read",
    "mini_shell_check_failed",
    "mini_shell_check_failed_note",
    "mini_error_noreply",
    "mini_error_noreply_note",
    "mini_error_auto_note",
    "mini_error_timeout",
    "mini_error_later",
    "mini_error_busy_title",
    "mini_error_expired",
    "mini_error_reopen",
    "mini_error_denied",
    "mini_error_pair",
    "mini_error_unreadable",
    "mini_error_unreadable_note",
    "mini_stale_short",
    "mini_stale_auto",
    "mini_stale_hold",
    "mini_cmd_split",
    "mini_cmd_partial_split",
    "mini_cmd_sent_count",
    "mini_cmd_mixed",
    "mini_check_buys",
    "mini_cmd_late",
    "mini_cmd_sending",
    "mini_cmd_sending_cancel",
    "mini_view_only",
    "mini_cmd_wait_orders",
    "mini_cmd_wait_cores",
    "mini_core_read",
    "mini_core_still",
    "mini_core_timeout",
    "mini_core_enable",
    "mini_core_disable",
    "mini_core_trading",
    "mini_cmd_wait_core",
    "mini_cmd_unknown_core",
    "mini_cmd_vanished",
    "mini_cmd_vanished_many",
    "mini_cancel_partial",
    "mini_order_gone",
    "mini_no_rights",
    "mini_panic_changed",
    "mini_orders_old",
    "mini_cmd_cancel_order",
    "mini_cmd_move_order",
    "mini_cmd_below_minimum",
    "mini_tab_cores",
    "mini_tab_settings",
    "mini_strategy_toggle",
    "mini_strategy_missing",
    "mini_strategy_unknown",
    "mini_strategy_check",
    "mini_strategy_trading",
    "mini_strategy_start",
    "mini_strategy_stop",
    "mini_strategy_select",
    "mini_strategy_local",
    "mini_editor_found",
    "mini_editor_clear_all",
    "mini_editor_applied",
    "mini_editor_unconfirmed",
    "mini_editor_partial",
    "mini_editor_delivered",
    "mini_editor_mismatch",
    "mini_search_clear",
    "mini_no_changes",
    "mini_settings_only",
    "mini_settings_hidden",
    "mini_settings_no_access",
    "mini_settings_none",
    "mini_settings_amount_error",
    "mini_settings_minutes_error",
    "mini_settings_reverted",
    "mini_settings_missing",
    "mini_settings_gone",
    "mini_settings_narrowed",
    "mini_settings_unconfirmed",
    "mini_settings_check",
    "mini_settings_checking",
    "mini_settings_verified",
    "mini_settings_not_saved",
    "mini_settings_other",
    "mini_settings_check_failed",
    "mini_settings_changed",
    "mini_settings_after",
    "mini_settings_chart_compact_note",
    "mini_settings_failed",
    "mini_settings_chart_detects_note",
    "mini_settings_err_cores",
    "mini_settings_err_invalid",
    "mini_settings_err_save",
    "mini_settings_trades",
    "mini_settings_down",
    "mini_settings_all_cores",
    "mini_settings_volume_from",
    "mini_settings_profit_from",
    "mini_settings_loss_from",
    "mini_settings_any",
    "mini_settings_conditions",
    "mini_settings_preview",
    "mini_settings_filter_rule",
    "mini_settings_filter_all",
    "mini_settings_no_usd",
    "mini_settings_currency_rules",
    "mini_settings_filter_volume",
    "mini_settings_filter_profit",
    "mini_settings_filter_loss",
    "mini_settings_filter_both",
    "mini_settings_filter_combined",
    "mini_settings_silence",
    "mini_settings_minutes",
    "mini_settings_save",
    "mini_settings_saved",
    "mini_settings_notifications",
    "mini_settings_chat_note",
    "mini_settings_summary_trades",
    "mini_settings_summary_cores",
    "mini_settings_summary_off",
    "mini_settings_search_cores",
    "mini_settings_selected",
    "mini_settings_no_cores",
    "mini_period_today",
    "mini_period_yesterday",
    "mini_period_month",
    "mini_period_lastmonth",
    "mini_report_total",
    "mini_report_by_exchange",
    "mini_report_by_core",
    "report_days",
    "report_date",
    "report_trades",
    "mini_unvalued",
    "mini_core_ready",
    "mini_core_connecting",
    "mini_core_stage",
    "mini_core_failed",
    "mini_core_disconnected",
    "mini_cores_online",
    "mini_ping",
    "mini_exch_ping",
    "report_exchange_menu",
    "mini_cpu",
    "mini_unit_ms",
    "mini_unit_pct",
    "mini_fault",
    "mini_balance_stale",
    "mini_balance_awaiting",
    "mini_balance_unpriced",
    "mini_coin_unpriced",
    "mini_cores_total",
    "mini_cores_today",
    "mini_list_width",
    "mini_attention",
    "mini_coins",
    "mini_all_scope",
    "mini_core_trade_label",
    "mini_command_start",
    "mini_command_stop",
    "mini_read_missing",
    "mini_core_removed",
    "mini_choose_core",
    "mini_no_grants",
    "mini_counting",
    "mini_today_failed",
    "mini_today_unpriced",
    "mini_state_unknown",
    "mini_switch_live",
    "mini_cancel_offline",
    "mini_check_open",
    "mini_panic_disabled",
    "mini_choose_order",
    "mini_pnl_scope",
    "mini_details",
    "mini_at_price",
    "mini_cancel_scope",
    "mini_panic_scope",
    "mini_panic_orders",
    "mini_panic_other_cores",
    "mini_open_closed",
    "mini_no_response",
    "mini_old_chart",
    "mini_last_price",
    "mini_from_list",
    "mini_no_ticks",
    "mini_last_tick",
    "mini_no_tick_time",
    "mini_last_estimate",
    "mini_detect_more",
    "mini_detect_less",
    "mini_detect_expired",
    "mini_detect_count_one",
    "mini_detect_count_few",
    "mini_detect_count_many",
    "mini_partial",
    "mini_orders_volume",
    "mini_orders_entry",
    "mini_orders_to_entry",
    "mini_empty_report",
    "mini_empty_cores",
    "mini_empty_cores_note",
    "mini_empty_orders",
    "mini_empty_orders_note",
    "mini_error_read",
    "mini_error_busy",
    "mini_error_stale_session",
    "mini_error_network",
    "mini_retry",
    "mini_loading",
    "mini_updated",
    "mini_updated_now",
    "mini_updated_secs",
    "mini_updated_mins",
    "mini_refresh",
    "mini_fullscreen_enter",
    "mini_fullscreen_exit",
    "mini_fullscreen_failed",
    "mini_stale_data",
    "mini_report_col_exchange",
    "mini_report_col_core",
    "mini_report_col_trades",
    "mini_trades_no_close",
    "mini_trades_pick",
    "mini_trades_pick_note",
    "mini_chart_pending",
    "mini_chart_pending_note",
    "mini_chart_no_buckets",
    "mini_trades_width",
    "mini_chart_tip",
    "mini_report_unvalued_n",
    "mini_show_all",
    "mini_cores_problems",
    "mini_online",
    "mini_orders_summary",
    "mini_cancel",
    "mini_cancel_confirm",
    "mini_panic_sell",
    "mini_panic_off",
    "mini_panic_armed",
    "mini_panic_confirm",
    "mini_panic_off_confirm",
    "mini_cmd_failed",
    "mini_cmd_sent",
    "mini_cmd_not_found",
    "mini_cmd_unknown",
    "mini_trading",
    "mini_autodetect",
    "mini_cancel_all",
    "mini_all_cores",
    "mini_cores_trading_on_confirm",
    "mini_cores_trading_off_confirm",
    "mini_cores_auto_on_confirm",
    "mini_cores_auto_off_confirm",
    "mini_cmd_partial",
    "mini_cmd_partial_offline",
    "mini_cmd_offline",
    "mini_cancel_all_confirm",
    "mini_cmd_core_not_found",
    "mini_tab_trades",
    "mini_deals_open",
    "mini_deals_closed",
    "mini_tab_strategies",
    "mini_empty_trades",
    "mini_trades_shown_one",
    "mini_trades_shown_few",
    "mini_trades_shown_many",
    "mini_empty_strategies",
    "mini_trade_entry",
    "mini_trade_exit",
    "mini_trade_qty",
    "mini_trade_volume",
    "mini_trade_duration",
    "mini_trade_strategy",
    "mini_trade_manual",
    "mini_trade_closed",
    "mini_duration_dh",
    "mini_duration_hm",
    "mini_duration_ms",
    "mini_strategy_root",
    "mini_strategy_pending",
    "mini_strategy_timed_out",
    "mini_strategy_running",
    "mini_version",
    "mini_memory",
    "mini_free_memory",
    "mini_unit_mb",
    "mini_reconnect",
    "mini_back",
    "mini_close",
    "mini_balances_show",
    "mini_balances_hide",
    "mini_start_all",
    "mini_stop_all",
    "mini_on_of",
    "mini_strategies_running",
    "mini_strategies_unconfirmed",
    "mini_strategies_start_confirm",
    "mini_strategies_stop_confirm",
    "mini_select",
    "mini_select_done",
    "mini_select_all",
    "mini_select_none",
    "mini_edit_selected",
    "mini_editor_too_many",
    "mini_editor_group_one",
    "mini_editor_group_few",
    "mini_editor_group_many",
    "mini_editor_on",
    "mini_editor_off",
    "mini_editor_search",
    "mini_editor_pick",
    "mini_editor_params",
    "mini_editor_mixed",
    "mini_editor_empty",
    "mini_editor_default",
    "mini_editor_no_schema",
    "mini_editor_no_match",
    "mini_editor_no_common",
    "mini_editor_changed_one",
    "mini_editor_changed_few",
    "mini_editor_changed_many",
    "mini_editor_read_only",
    "mini_editor_reset",
    "mini_editor_reload",
    "mini_editor_discard_confirm",
    "mini_editor_save",
    "mini_editor_save_n",
    "mini_editor_saving",
    "mini_editor_sent",
    "mini_editor_stale",
    "mini_editor_invalid",
    "mini_editor_gone",
    "mini_editor_unknown",
    "mini_orders_n_one",
    "mini_orders_n_few",
    "mini_orders_n_many",
    "mini_chart_range_deal",
    "mini_chart_range_30",
    "mini_chart_range_300",
    "mini_chart_span_2",
    "mini_chart_span_5",
    "mini_chart_span_15",
    "mini_chart_follow",
    "mini_chart_live",
    "mini_chart_stale_one",
    "mini_chart_stale_few",
    "mini_chart_stale_many",
    "mini_chart_offline",
    "mini_chart_loading",
    "mini_chart_no_tape",
    "mini_chart_no_tape_note",
    "mini_chart_live_no_tape",
    "mini_chart_live_no_tape_note",
    "mini_chart_archive",
    "mini_chart_archive_note",
    "mini_chart_error",
    "mini_chart_error_note",
    "mini_chart_tick_buy",
    "mini_chart_tick_sell",
    "mini_chart_deal_marks",
    "mini_chart_buy_order",
    "mini_limit_placed",
    "mini_order_no_market",
    "mini_trade_if_closed",
    "mini_chart_sell_order",
    "mini_chart_take",
    "mini_chart_stop",
    "mini_chart_entry",
    "mini_chart_price_now",
    "mini_chart_level_buy",
    "mini_chart_level_take",
    "mini_chart_level_stop",
    "mini_chart_level_entry",
    "mini_chart_source_recorder",
    "mini_chart_source_terminal",
    "mini_chart_source_exchange",
    "mini_chart_source_archive",
    "mini_chart_in_frame_one",
    "mini_chart_in_frame_few",
    "mini_chart_in_frame_many",
    "mini_chart_dot_size",
    "mini_chart_thinned",
    "mini_chart_stale_note",
    "mini_chart_frozen",
    "mini_chart_closing",
    "mini_chart_closing_late",
    "mini_chart_closed",
    "mini_chart_buy",
    "mini_chart_sell",
    "mini_chart_qty",
    "mini_chart_exit_reason",
    "mini_chart_now",
    "mini_chart_to_take",
    "mini_chart_to_stop",
    "mini_coin_open",
    "mini_coin_in_work",
    "mini_coin_market_all",
    "mini_coin_since_open",
    "mini_coin_order_price",
    "mini_coin_connecting",
    "mini_coin_mode_ticks",
    "mini_coin_mode_1m",
    "mini_coin_mode_5m",
    "mini_coin_mode_15m",
    "mini_coin_watch_title",
    "mini_coin_watch_note",
    "mini_coin_loading",
    "mini_coin_live_note",
    "mini_coin_watch_scale",
    "mini_coin_candle_up",
    "mini_coin_candle_down",
    "mini_coin_long_entry",
    "mini_coin_short_entry",
    "mini_coin_deals_hint",
    "mini_coin_here",
    "mini_coin_cores_n",
    "mini_coin_here_hint",
    "mini_coin_empty",
    "mini_coin_empty_note",
    "mini_coin_price",
    "mini_coin_to_price",
    "mini_coin_pnl",
    "mini_coin_entry_exit",
    "mini_tab_detects",
    "mini_empty_detects",
    "mini_empty_detects_note",
    "mini_detect_expired_note",
    "mini_detects_unavailable",
    "mini_detects_alert",
    "mini_detects_missing",
    "mini_settings_detects_atc",
    "mini_settings_detects_atc_note",
    "mini_settings_detects_shown",
    "mini_settings_detects_hidden",
    "mini_tab_chart",
    "mini_chart_market_pick",
    "mini_chart_tab_empty",
    "mini_chart_tab_close",
    "mini_picker_title",
    "mini_picker_core",
    "mini_picker_search",
    "mini_picker_hint",
    "mini_picker_empty",
    "mini_picker_no_cores",
    "mini_trade_size",
    "mini_trade_size_hint",
    "mini_trade_lev",
    "mini_trade_take",
    "mini_trade_take_btn",
    "mini_trade_stop",
    "mini_trade_stop_use",
    "mini_trade_stop_core",
    "mini_trade_take_fine",
    "mini_trade_take_fine_note",
    "mini_trade_hold_note",
    "mini_trade_gesture_hint",
    "mini_trade_missing",
    "mini_trade_market_error",
    "mini_trade_position",
    "mini_trade_min",
    "mini_trade_edit_size",
    "mini_trade_edit_take",
    "mini_trade_edit_bad",
    "mini_trade_save",
    "mini_trade_not_sent",
    "mini_trade_checking",
    "mini_trade_unknown_check",
    "mini_trade_market_unavailable",
    "mini_trade_sent",
    "mini_refusal_below_minimum",
    "mini_refusal_short_on_spot",
    "mini_refusal_quote_mismatch",
    "mini_refusal_compact_missing",
    "mini_refusal_market_unknown",
    "mini_refusal_no_rate",
    "mini_refusal_not_ready",
    "mini_refusal_exit_out_of_range",
    "mini_refusal_not_futures",
    "mini_refusal_leverage_out_of_range",
    "mini_refusal_no_such_line",
    "mini_chart_cursor_rows",
    "mini_chart_trail_take",
    "mini_chart_book_end",
    "mini_chart_core_balance",
    "mini_chart_detect_left",
    "mini_trade_tap_book",
    "mini_trade_price_moved",
    "mini_trade_no_short_spot",
    "mini_trade_at_market",
    "mini_trade_above",
    "mini_trade_below",
    "mini_chart_scale",
    "mini_chart_scale_note",
    "mini_chart_scale_auto",
    "mini_chart_mode",
    "mini_chart_mode_sensor",
    "mini_chart_mode_sensor_note",
    "mini_chart_mode_cursor",
    "mini_chart_mode_cursor_note",
    "mini_chart_spot_taps",
    "mini_chart_spot_single",
    "mini_chart_spot_double",
    "mini_trade_sending",
    "mini_trade_refused",
    "mini_chart_more",
    "mini_trade_presets",
    "mini_chart_layers",
    "mini_fullscreen_pending",
    "mini_trade_hold_short",
    "mini_chart_positions",
    "mini_chart_positions_empty",
    "mini_chart_market_short",
    "mini_chart_detects_empty",
    "mini_coin_session",
    "mini_coin_ping",
    "mini_trade_preset_pick",
    "mini_picker_exchange",
    "mini_picker_exchange_all",
    "mini_settings_chart",
    "mini_settings_on",
    "mini_settings_off",
    "mini_settings_chart_detects_compact_short",
    "mini_settings_chart_detects_full_short",
    "mini_settings_chart_mark_title",
    "mini_settings_chart_mark_note",
    "mini_settings_chart_liq_title",
    "mini_settings_chart_liq_note",
    "mini_settings_chart_detects",
    "mini_settings_chart_detects_full",
    "mini_settings_chart_detects_compact",
    "mini_settings_chart_session",
    "mini_settings_chart_session_day",
    "mini_settings_chart_session_month",
    "mini_settings_chart_session_never",
    "mini_settings_chart_join_split",
    "mini_settings_chart_grid",
    "mini_settings_chart_grid_dynamic",
    "mini_settings_chart_grid_static",
    "mini_settings_scale",
    "mini_settings_scale_note",
    "mini_settings_scale_auto",
    "mini_settings_scale_small",
    "mini_settings_scale_medium",
    "mini_settings_scale_large",
    "mini_settings_chart_grid_level",
    "mini_settings_chart_grid_dim",
    "mini_settings_chart_grid_normal",
    "mini_settings_chart_grid_bright",
    "mini_settings_chart_grid_contrast",
    "mini_settings_chart_background",
    "mini_settings_chart_bg_theme",
    "mini_settings_chart_bg_dark",
    "mini_settings_chart_bg_light",
    "mini_settings_chart_span",
    "mini_settings_chart_span_2",
    "mini_settings_chart_span_5",
    "mini_settings_chart_span_10",
    "mini_settings_chart_span_15",
];

#[cfg(test)]
mod tests;
