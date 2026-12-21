//! Screener window: tabs over every market on the connected exchanges.
//!
//! [`window`] is a separate singleton OS window, following the Strategies-window pattern: the frame,
//! the tab strip and the entry point the toolbar opens. [`tabs`] lists the tabs and keeps their
//! pages, [`settings`] is the popup of the gear beside them, and `open` opens a clicked coin as
//! those settings say. [`level`] is the Levels tab; the rest of this folder is the Coins tab, whose
//! scan source ([`auto_figures`]) the Levels tab reads through as well.
//!
//! The Coin tab hosts a Moonbot-style `MoonDataTable` of every market. Headers control sorting, while Market and Vol. filters
//! sit in the footer. Multi-core data is grouped by the market-data provider returned by
//! `MarketDataSource::provider_of`: cores on one exchange share a provider in deduplicated mode,
//! while per-core mode keeps separate providers. Market columns are read once per provider group;
//! each member supplies its own Orders, PnL, Session, Pos and active leverage. The single-core
//! scope displays those rows directly. [`grouped`] folds them by venue and market for multi-core
//! scopes, unless the column menu's "One row per core" (`layout.screener_rows_per_core`) keeps
//! every core's line. The gear's "Remember selection" (`layout.screener_remember_selection`) keeps
//! the bottom bar in `layout.toml` as it changes, so it comes back in the next window and after a
//! restart. Rows come from moon-core's `MarketDataSource::screener_rows`.
//!
//! [`view`] owns the table's state and rendering; [`table`] owns the column schema, formatting,
//! sorting, and row rendering. [`prepared`] holds coherent market publications and applies the
//! current controls through compact row indices without rebuilding market data on the UI thread.
//! [`auto_figures`] is the auto-figures column: the all-markets scan its Calculate button runs over
//! the local 5-minute kline cache, the answers, and the column's order and filter. [`coin_copy`] is
//! the row menu's "copy the coins" entries. [`keys`] scrolls the table from the keyboard without
//! selecting a row.

mod auto_figures;
mod coin_copy;
mod grouped;
mod keys;
mod level;
mod open;
mod prepared;
mod settings;
mod table;
mod tabs;
mod view;
mod window;

pub(crate) use view::{KeptAnswers, ScreenerView};
pub use window::open;
