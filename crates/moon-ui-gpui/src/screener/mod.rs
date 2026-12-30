//! Screener window: tabs over every market on the connected exchanges.
//!
//! [`window`] is a separate singleton OS window, following the Strategies-window pattern: the frame,
//! the tab strip and the entry point the toolbar opens. [`tabs`] lists the tabs and keeps their
//! pages, [`settings`] is the popup of the gear beside them, and `open` opens a clicked coin as
//! those settings say. [`level`] is the Levels tab; the rest of this folder is the Coins tab.
//!
//! Each tab has its controls in one row under the tab strip, of the same height and margins ([`view::control_row`]).
//!
//! The Coin tab hosts a Moonbot-style `MoonDataTable` of every market. Headers control sorting, while the Market box and the least volume
//! ([`volumes`], one set by exchange for both tabs) sit in the control bar over it. Multi-core data is grouped by the market-data provider returned by
//! `MarketDataSource::provider_of`: cores on one exchange share a provider in deduplicated mode,
//! while per-core mode keeps separate providers. Market columns are read once per provider group;
//! each member supplies its own Orders, PnL, Session, Pos and active leverage. The single-core
//! scope displays those rows directly. [`grouped`] folds them by venue and market for multi-core
//! scopes, unless the column menu's "One row per core" (`layout.screener_rows_per_core`) keeps
//! every core's line. The gear's "Remember selection" (`layout.screener_remember_selection`) keeps
//! the control bar in `layout.toml` as it changes, so it comes back in the next window and after a
//! restart. Rows come from moon-core's `MarketDataSource::screener_rows`.
//!
//! [`view`] owns the table's state and rendering; [`table`] owns the column schema, formatting,
//! sorting, and row rendering. [`prepared`] holds coherent market publications and applies the
//! current controls through compact row indices without rebuilding market data on the UI thread.
//! [`columns`] is the column chooser, which the Coins panel of the dock shares with the table.
//! [`coin_copy`] is the row menu's "copy the coins" entries. [`keys`] is what the keyboard does to the
//! rows. Beside the table stands the chart of the coin chosen in it (`level::preview`, the Levels
//! tab's own cell) and under it that coin's [`news`]; `view::companion` keeps the three together.

mod coin_copy;
mod columns;
mod grouped;
mod keys;
mod level;
mod news;
mod open;
mod prepared;
mod settings;
pub(crate) mod table;
mod tabs;
mod view;
mod volumes;
mod window;

#[cfg(test)]
pub(crate) mod leak_fixture;

pub(crate) use columns::{ColumnChoice, columns_menu};
pub(crate) use view::{OrderCountMemo, ScreenerView, entry_venue};
pub use window::open;
