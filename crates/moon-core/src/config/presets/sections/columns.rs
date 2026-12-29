//! Per-window table visibility and ordering.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{decode, default_value};
use crate::config::presets::{PresetMode, SectionCodec};

/// Stable Orders keys, checked against the live column registry by the UI contract.
pub const ORDER_KEYS: &[&str] = &[
    "core",
    "side",
    "token",
    "size",
    "sl",
    "ts",
    "vstop",
    "buy",
    "cur.p",
    "tp.p",
    "fill",
    "pnl",
    "pnl.pct",
    "pnl.tp",
    "strat",
    "strat_name",
];

/// Public keys of the balance table.
pub const ASSET_KEYS: &[&str] = &["core", "coin", "qty", "free", "value", "pnl", "actions"];

/// Flat status table columns, independent of temporary width drops.
pub const STATUS_KEYS: &[&str] = &[
    "core",
    "server",
    "version",
    "ping",
    "ping_exch",
    "cpu_proc",
    "cpu_sys",
    "cpus",
    "mem_used",
    "free_phys",
    "api_key",
    "api_quota",
    "startup",
    "tz_off",
];

/// All Screener fields available to the Coins panel.
pub const COIN_KEYS: &[&str] = &[
    "coin",
    "d3h",
    "d24h",
    "vol24",
    "market",
    "exchange",
    "core",
    "type",
    "listed",
    "hvol",
    "vol1m",
    "vol3m",
    "vol5m",
    "ask",
    "high1h",
    "maxord",
    "move24h",
    "d1h",
    "d15m",
    "d1m",
    "d72h",
    "funding",
    "markd",
    "lev",
    "step",
    "orders",
    "pnl",
    "session_profit",
    "pos",
];

/// Alert and figure columns.
pub const ALERT_KEYS: &[&str] = &[
    "alert", "core", "coin", "figure", "kind", "price", "time", "strategy", "actions",
];

/// News cards and log lines have no selectable table columns.
pub const NEWS_KEYS: &[&str] = &[];
/// Log entries are rendered as lines.
pub const LOG_KEYS: &[&str] = &[];

/// Only known fields from the matching table may cross the profile boundary.
pub(super) fn table_keys(
    kind: Option<crate::config::presets::ids::BlockKind>,
) -> &'static [&'static str] {
    use crate::config::presets::ids::BlockKind as K;
    match kind {
        Some(K::Orders) => ORDER_KEYS,
        Some(K::Assets) => ASSET_KEYS,
        Some(K::CoreStatus) => STATUS_KEYS,
        Some(K::Coins) => COIN_KEYS,
        Some(K::Figures) => ALERT_KEYS,
        Some(K::News) => NEWS_KEYS,
        Some(K::Log) => LOG_KEYS,
        _ => &[],
    }
}

/// Empty lists leave the corresponding table preference unchanged.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableColumns {
    pub visible: Vec<String>,
    pub order: Vec<String>,
}

/// Portable table preferences exclude widths even in a hand-edited file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColumnsSection {
    pub report: TableColumns,
    pub orders: TableColumns,
}

impl TableColumns {
    /// Visibility is a set. An empty preference leaves it unresolved. The report
    /// omits columns missing from the current database, so compare the order
    /// only where both snapshots can express it.
    fn equivalent(&self, current: &Self) -> bool {
        let visible = self.visible.is_empty()
            || current.visible.is_empty()
            || (self.visible.len() == current.visible.len()
                && self.visible.iter().all(|key| current.visible.contains(key)));
        visible
            && self
                .order
                .iter()
                .filter(|key| current.order.contains(key))
                .eq(current.order.iter().filter(|key| self.order.contains(key)))
    }
}

/// Per-window table visibility and ordering.
pub struct ColumnsCodec;

pub static COLUMNS: ColumnsCodec = ColumnsCodec;

impl SectionCodec for ColumnsCodec {
    /// Identify the payload in a preset file.
    fn key(&self) -> &'static str {
        "columns"
    }

    /// Require a compatible workspace and a valid ColumnsSection payload.
    fn validate(&self, v: &Value, mode: PresetMode) -> Result<(), String> {
        decode::<ColumnsSection>(self, v, mode).map(|_| ())
    }

    /// Schema availability and asynchronous visibility seeding are not user edits.
    fn equivalent(&self, base: &Value, captured: &Value) -> bool {
        base == captured
            || ColumnsSection::deserialize(base)
                .ok()
                .zip(ColumnsSection::deserialize(captured).ok())
                .is_some_and(|(saved, live)| {
                    saved.report.equivalent(&live.report)
                        && saved.orders.order == live.orders.order
                        && saved.orders.equivalent(&live.orders)
                })
    }

    /// Arbitrary strings in older local preferences must not appear in a shared file.
    fn sanitize(&self, value: &mut Value) {
        if let Ok(mut columns) = ColumnsSection::deserialize(&*value) {
            for (table, keys) in [
                (&mut columns.orders, ORDER_KEYS),
                (&mut columns.report, crate::db::DISPLAY_COLUMNS),
            ] {
                table.order.retain(|key| keys.contains(&key.as_str()));
                table.visible.retain(|key| keys.contains(&key.as_str()));
            }
            *value = serde_json::json!(columns);
        }
    }

    /// Visibility follows the profile while order belongs to each window.
    fn split_shared(&self, local: &mut Value) -> Option<Value> {
        let mut columns = ColumnsSection::deserialize(&*local).ok()?;
        let mut shared = ColumnsSection::default();
        shared.orders.visible = std::mem::take(&mut columns.orders.visible);
        shared.report.visible = std::mem::take(&mut columns.report.visible);
        *local = serde_json::to_value(columns).ok()?;
        serde_json::to_value(shared).ok()
    }

    /// The receiving window keeps its own order, including on the first visit.
    fn merge_shared(&self, local: &mut Value, shared: &Value) {
        if let (Ok(mut columns), Ok(shared)) = (
            ColumnsSection::deserialize(&*local),
            ColumnsSection::deserialize(shared),
        ) {
            columns.orders.visible = shared.orders.visible;
            columns.report.visible = shared.report.visible;
            *local = serde_json::json!(columns);
        }
    }

    /// Preserve current column choices until a preset specifies them.
    fn factory(&self, _mode: PresetMode) -> Value {
        default_value::<ColumnsSection>()
    }
}
