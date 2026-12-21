//! Screener window: a Moonbot-style coin table.
//!
//! A separate singleton OS window, following the Strategies-window pattern, hosts a `MoonDataTable`
//! for every market on connected exchanges. Headers control sorting, while Market and Vol. filters
//! sit in the footer. Multi-core data is grouped by the market-data provider returned by
//! `MarketDataSource::provider_of`: cores on one exchange share a provider in deduplicated mode,
//! while per-core mode keeps separate providers. Market columns are read once per provider group;
//! each member supplies its own Orders, PnL, Session, Pos and active leverage. The single-core
//! scope displays those rows directly. [`grouped`] folds them by venue and market for multi-core
//! scopes, unless the column menu's "One row per core" (`layout.screener_rows_per_core`) keeps
//! every core's line. The same menu's "Remember selection"
//! (`layout.screener_remember_selection`) hands the bottom bar's selection to the next window of
//! the run through [`ScreenerSelection`], kept in memory on `Backend`. Rows come from moon-core's
//! `MarketDataSource::screener_rows`.
//!
//! [`view`] owns state, window rendering, and [`open`]; [`table`] owns the column schema, formatting,
//! sorting, and row rendering. [`prepared`] holds coherent market publications and applies the
//! current controls through compact row indices without rebuilding market data on the UI thread.
//! [`auto_figures`] is the auto-figures column: the all-markets scan its Calculate button runs over
//! the local 5-minute kline cache, the answers, and the column's order and filter. [`coin_copy`] is
//! the row menu's "copy the coins" entries. [`keys`] scrolls the table from the keyboard without
//! selecting a row.

mod auto_figures;
mod coin_copy;
mod columns;
mod grouped;
mod keys;
mod prepared;
pub(crate) mod table;
mod view;

pub(crate) use columns::{ColumnChoice, columns_menu};
pub use view::open;
pub(crate) use view::{OrderCountMemo, entry_venue};
pub(crate) use view::{ScreenerSelection, ScreenerView};
