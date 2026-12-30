//! Group-window dock panels and related tool views, ported from egui's `src/dock/*`. Docked views
//! implement `moon_ui::Panel`; `DockArea` supplies tabs, splits, detachment, and persisted layout
//! with MoonPalette dock and tab styling. Modules are organized by surface:
//! - [`chart`] renders the central chart and handles its input and axes;
//! - [`detects`] shows the detachable group detection ribbon;
//! - [`exchange_books`] aligns other venues' books with the group's Main chart;
//! - [`orders`] shows the group's open-order table, filters, sorting, and chart navigation;
//! - [`assets`] shows balances and positions and supports wallet transfers;
//! - [`alerts`] lists every chart figure of the group's cores, local and core-drawn, and is where a
//!   figure is armed as an alert;
//! - [`log`] provides virtualized live and file-backed log browsing;
//! - [`news`] shows the group's news feed, merged and deduplicated across cores by `meta.id`;
//! - [`report`] queries and filters closed trades from SQLite, plus the positions still open;
//! - [`core_status`] renders per-core connection and resource telemetry;
//! - [`order_edit`] opens the active-order editor;
//! - [`auto_figure_edit`] opens the auto-figure row editor;
//! - [`common`] contains shared panel controls and rendering helpers;
//! - [`registry`] is the single source of truth for building each detachable panel docked and
//!   detached, driving persistence registration, detachment, and the default home strip;
//! - [`tab_menu`] builds the right-click menu for the dock tabs that have one;
//! - [`stub`] is the fallback view for an unknown detached-panel name.

mod alerts;
mod arb_edit;
mod assets;
mod auto_figure_edit;
mod btc_mini;
pub(crate) mod chart;
mod coins;
/// Shared panel widgets — also reached from `controls`, which builds the same tooltips and chips.
pub(crate) mod common;
mod core_status;
mod detects;
mod exchange_books;
pub(crate) mod instance;
mod label_edit;
pub(crate) mod line_list;
mod log;
mod news;
mod order_edit;
mod orders;
pub(crate) mod own_button_block;
pub(crate) mod price_line;
pub(crate) mod registry;
mod report;
mod stub;
pub(crate) mod tab_menu;
pub(crate) mod tile;

pub(crate) use arb_edit::open_arb_edit;
pub(crate) use auto_figure_edit::{
    kind_key as auto_figure_kind_key, line_swatch, open_auto_figure_row_editor,
    open_new_auto_figure_row, row_title, tf_source_label, write_auto_figures,
};
pub(crate) use common::{
    COMPACT_CHECKBOX_DISABLED_ALPHA, COMPACT_CHECKBOX_WEIGHT, FooterWeight,
    POPUP_GROUP_CAPTION_FONT, POPUP_GROUP_GAP, POPUP_GROUP_INSET, RadioMark, RenderGate,
    data_table_host, detach_button, footer_caption, footer_row, footer_text_style, footer_value,
    micro_button, micro_icon_button, num, panel_band, pinned_scope_host, popup_apply_all_button,
    popup_close_button, popup_frame, popup_gear_trigger, popup_group, popup_group_inset_px,
    popup_title, radio_items, side_label, toggle_variant,
};
pub(crate) use label_edit::open_label_edit;
pub(crate) use order_edit::open_order_edit;
pub(crate) use order_edit::order_dialog_chrome;
/// The Report's own cell formatting, for surfaces that list report rows outside the Report: one
/// formatter, so a trade reads the same wherever it is shown.
pub(crate) use report::columns::{
    cell as report_cell, header_label as report_header_label, is_numeric_report_column,
    row_quote as report_row_quote, width_for as report_width_for,
};

pub use alerts::AlertsPanel;
pub use assets::{AssetsView, open as open_assets_window};
pub use btc_mini::BtcMiniPanel;
pub use chart::ChartPanel;
/// Copying the active chart to the clipboard, reached by the hotkey dispatchers in `shell` and
/// `chart_tabs` rather than from inside this module tree.
pub(crate) use chart::ChartRested;
pub(crate) use chart::shot;
pub use coins::CoinsPanel;
pub use core_status::CoreStatusView;
pub(crate) use core_status::open_updates;
pub(crate) use core_status::{
    confirm_core_restart, connection_status_text, problem_confirm_dialog, problem_diagnostic_text,
    startup_diagnostic_text,
};
/// Shared with the Auto rail's server headings, so a renamed machine reads the same in both.
pub(crate) use core_status::{reported_server_addresses, server_display_name};
pub use detects::DetectsPanel;
pub(crate) use detects::{
    feed_admits as detect_feed_admits, lite_gear_preview as detects_lite_gear_preview,
    newest_per_market as detect_newest_per_market,
};
pub use exchange_books::ExchangeBooksPanel;
pub(crate) use exchange_books::place_in_hovered_book;
pub use log::LogPanel;
pub use news::NewsView;
pub(crate) use news::{coin_news, coin_news_sig, news_row};
pub use orders::OrdersPanel;
pub use report::{ReportPanel, ReportScope, ReportScopeSubject, open_scoped as open_scoped_report};
pub use stub::StubPanel;
