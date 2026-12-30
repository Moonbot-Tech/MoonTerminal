//! Read archived versions and their current report figures on a background executor.
//! A late close can change an earlier version long after its last edit.

use moon_strategy_ops::fields::{UNNAMED_KIND, strat_kind_name};
use rusqlite::{Connection, OptionalExtension, params};

use crate::db::{self, QuoteCurrency, QuoteTotal, ReportAxis, ReportAxisLoad};

/// Strategy version and its statistics for the version list in the Strategies window.
#[derive(Clone, Debug)]
pub struct VersionInfo {
    /// Start of the effective period in Unix milliseconds (the version key).
    pub valid_from: i64,
    /// End of the effective period in Unix milliseconds; `None` means the current version.
    pub valid_to: Option<i64>,
    pub change_kind: String,
    pub origin: Option<String>,
    pub n_changed: i64,
    /// Absent when the replica or its clock history could not be read.
    pub stats: Option<VersionStats>,
}

/// All entries opened under this version, including hidden trades.
#[derive(Clone, Copy, Debug, Default)]
pub struct VersionStats {
    pub trades: i64,
    pub open_left: i64,
    /// Closed trades only. Mixed or unknown currencies have no single native total.
    pub profit: Option<QuoteTotal>,
}

/// Load the version list even when its report figures are temporarily unavailable.
pub fn versions_with_stats(core_uid: u64, strategy_id: i64) -> Vec<VersionInfo> {
    let Some(conn) = super::open_reader() else {
        return Vec::new();
    };
    let Ok(mut query) = conn.prepare(
        "SELECT valid_from, valid_to, change_kind, origin, n_changed FROM strategy_versions
         WHERE core_uid=?1 AND strategy_id=?2 ORDER BY valid_from DESC",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = query.query_map(params![core_uid as i64, strategy_id], |row| {
        Ok(VersionInfo {
            valid_from: row.get(0)?,
            valid_to: row.get(1)?,
            change_kind: row.get(2)?,
            origin: row.get(3)?,
            n_changed: row.get(4)?,
            stats: None,
        })
    }) else {
        return Vec::new();
    };
    let mut versions = rows
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap_or_default();
    if versions.is_empty() {
        return versions;
    }
    if let Err(error) = load_stats(core_uid, strategy_id, &mut versions) {
        log::warn!("strategies: version figures unavailable: {error}");
    }
    versions
}

/// Each interval is a bounded seek on idx_rep_strat. All see the same report snapshot.
fn load_stats(core: u64, id: i64, versions: &mut [VersionInfo]) -> db::ReadResult<()> {
    let reader = db::open_reader_with(db::AttachSet::STRATEGIES_ONLY)?;
    let conn = db::read_snapshot(&reader)?;
    let axis = ReportAxis::load(&conn, &jiff::tz::TimeZone::UTC)?;
    let (currency, profit) = db::replica_money_columns(&conn)?;
    let fail = |e| db::read_fail::read_fail_on(&conn, "strategy version totals", e);
    // A change of clock can straddle a version boundary. Seek each segment within its
    // raw bounds and group currencies across all segments of the same version.
    let segments = axis
        .row_groups(&[core])
        .iter()
        .map(|s| {
            format!(
                "({},{},{})",
                s.offset_secs,
                s.local_from.unwrap_or(i64::MIN),
                s.local_to.unwrap_or(i64::MAX)
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let mut query = conn
        .prepare(&format!(
            "WITH segments(delta,lo,hi) AS (VALUES {segments})
         SELECT COUNT(*), SUM(closedate IS NULL OR closedate<=0),
                CASE WHEN closedate>0 THEN {currency} END,
                SUM({profit}) FILTER (WHERE closedate>0)
         FROM segments CROSS JOIN orders_rep r
         WHERE core_uid=?1 AND strategyid=?2
           AND buydate>=max(lo,?3+delta) AND buydate<min(hi,?4+delta)
         GROUP BY 3"
        ))
        .map_err(fail)?;
    for version in versions {
        let from = version.valid_from / 1000;
        let to = version.valid_to.unwrap_or(i64::MAX) / 1000;
        let mut rows = query
            .query(params![core as i64, id, from, to])
            .map_err(fail)?;
        let mut stats = VersionStats::default();
        while let Some(row) = rows.next().map_err(fail)? {
            let trades: i64 = row.get(0).map_err(fail)?;
            let open: i64 = row.get(1).map_err(fail)?;
            if trades > open {
                // A second closed currency makes the aggregate incomparable.
                let quote = row
                    .get::<_, Option<i64>>(2)
                    .map_err(fail)?
                    .and_then(QuoteCurrency::from_report_ordinal);
                let amount = row.get::<_, Option<f64>>(3).map_err(fail)?;
                stats.profit = quote
                    .zip(amount)
                    .filter(|(_, value)| stats.trades == stats.open_left && value.is_finite())
                    .map(|(currency, profit)| QuoteTotal {
                        currency,
                        profit,
                        orders: trades - open,
                    });
            }
            stats.trades += trades;
            stats.open_left += open;
        }
        version.stats = Some(stats);
    }
    Ok(())
}

/// Version contents for panels in the Strategies window: displayable fields and the diff from
/// the previous version.
pub struct VersionView {
    /// Core revision timestamp saved with this particular historical version.
    pub last_edit_ms: i64,
    /// Fields from the version's `raw_json`, excluding `__` metadata, as display strings formatted
    /// like live strategies' `fmt_field` values (Yes/No and compact numbers).
    pub fields: Vec<(String, String)>,
    /// Fields changed in this version, mapping each name to its old display value. An empty value
    /// can mean the old field was missing, null, or an empty string. Empty for creation events or
    /// versions without a diff.
    pub changed: Vec<(String, String)>,
}

/// Returns a version's fields and diff, or `None` if it is absent, unavailable, unreadable, or invalid.
pub fn version_view(core_uid: u64, strategy_id: i64, valid_from: i64) -> Option<VersionView> {
    let conn = super::open_reader()?;
    let (raw, changed_raw, last_edit_ms): (String, Option<String>, i64) = conn
        .query_row(
            "SELECT raw_json, changed_json, COALESCE(server_ms, 0) FROM strategy_versions
             WHERE core_uid=?1 AND strategy_id=?2 AND valid_from=?3",
            rusqlite::params![core_uid as i64, strategy_id, valid_from],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .ok()??;
    let map: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&raw).ok()?;
    let fields = map
        .into_iter()
        .filter(|(k, _)| !k.starts_with("__"))
        .map(|(k, v)| (k, json_display(&v)))
        .collect();
    // Convert {"Field":{"old":…,"new":…}} diffs into (name, old display value) pairs.
    let mut changed = Vec::new();
    if let Some(cj) = changed_raw {
        if let Ok(serde_json::Value::Object(m)) = serde_json::from_str(&cj) {
            for (name, pair) in m {
                let old = pair
                    .get("old")
                    .filter(|v| !v.is_null())
                    .map(json_display)
                    .unwrap_or_default();
                changed.push((name, old));
            }
        }
    }
    Some(VersionView {
        fields,
        changed,
        last_edit_ms,
    })
}

/// Converts a field's JSON value to a display string, mirroring `feed::strategies::fmt_field`.
fn json_display(v: &serde_json::Value) -> String {
    use serde_json::Value as J;
    match v {
        J::Bool(b) => if *b { "Yes" } else { "No" }.to_string(),
        J::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else {
                crate::util::fmt::compact(n.as_f64().unwrap_or(0.0), 6)
            }
        }
        J::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Strategy head row from strategies.sqlite, used to display deleted strategies that are no
/// longer present in the core's live store.
#[derive(Clone, Debug, PartialEq)]
pub struct HeadRow {
    pub core_uid: u64,
    pub strategy_id: i64,
    pub name: String,
    pub kind: String,
    pub kind_ordinal: u8,
    pub folder_path: String,
    pub is_short: bool,
}

/// Decode a [`HEAD_COLS`] row.
///
/// A head written by a build that did not know its kind stores [`UNNAMED_KIND`], and the writer
/// does not touch it until the strategy itself changes — never, for a deleted one. Such a row is
/// named from its ordinal here.
fn head_from_row(r: &rusqlite::Row) -> rusqlite::Result<HeadRow> {
    let kind_ordinal = r.get::<_, i64>(4)? as u8;
    let mut kind: String = r.get(3)?;
    if kind == UNNAMED_KIND {
        kind = strat_kind_name(kind_ordinal).to_string();
    }
    Ok(HeadRow {
        core_uid: r.get::<_, i64>(0)? as u64,
        strategy_id: r.get(1)?,
        name: r.get(2)?,
        kind,
        kind_ordinal,
        folder_path: r.get(5)?,
        is_short: r.get::<_, i64>(6)? != 0,
    })
}

const HEAD_COLS: &str = "core_uid, strategy_id, name, kind, kind_ordinal, folder_path, is_short";

/// Returns all strategies deleted on their servers (`head.deleted=1`) for the Deleted folder in
/// the Strategies window tree. Their version history remains available.
pub fn deleted_heads() -> Vec<HeadRow> {
    let Some(conn) = super::open_reader() else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn.prepare(&format!(
        "SELECT {HEAD_COLS} FROM strategies WHERE deleted=1 ORDER BY core_uid, name"
    )) else {
        return Vec::new();
    };
    stmt.query_map([], head_from_row)
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

/// Returns one core's live strategies with their checkbox state, for a synthetic core reporting
/// what the record holds. Ordered by name, so a run lists them the same way twice.
pub fn live_heads(core_uid: u64) -> Vec<(HeadRow, bool)> {
    let Some(conn) = super::open_reader() else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn.prepare(&format!(
        "SELECT {HEAD_COLS}, checked FROM strategies
         WHERE core_uid=?1 AND deleted=0 ORDER BY name"
    )) else {
        return Vec::new();
    };
    stmt.query_map([core_uid as i64], |r| {
        Ok((head_from_row(r)?, r.get::<_, i64>(7)? != 0))
    })
    .map(|rows| rows.flatten().collect())
    .unwrap_or_default()
}

/// One strategy a core holds now, with what a list of strategies says of it besides its name.
#[derive(Clone, Debug, PartialEq)]
pub struct LiveStrategy {
    /// `kind` is the current version's `SignalType`, as in the report's own groups, and the head's
    /// where that version does not name one.
    pub head: HeadRow,
    pub checked: bool,
    /// `LastEditDate` of the current version, as the core wrote it.
    pub last_edit: String,
    /// Distinct coins its blacklist and its whitelist name.
    pub blacklist: i64,
    pub whitelist: i64,
}

/// The strategies the given cores hold now, whether they have ever traded or not. A store that does
/// not exist yet holds none.
///
/// Args:
///     cores: The cores asked for, each once.
///
/// Errors:
///     The store could not be opened or read.
pub fn live_strategies(cores: &[u64]) -> db::ReadResult<Vec<LiveStrategy>> {
    let path = crate::config::paths::strategies_db_path();
    if !path.exists() {
        return Ok(Vec::new());
    }
    super::open_ro(&path)
        .and_then(|conn| live_strategies_on(&conn, cores))
        .map_err(|e| db::read_fail::read_fail_at("strategies: live strategies", &path, e))
}

/// [`live_strategies`] over an already-open connection.
fn live_strategies_on(conn: &Connection, cores: &[u64]) -> rusqlite::Result<Vec<LiveStrategy>> {
    // Materialized: flattened, the subquery would fetch the whole version once per field.
    let mut query = conn.prepare(&format!(
        "WITH live AS MATERIALIZED (
             SELECT {HEAD_COLS}, checked,
                    (SELECT v.raw_json FROM strategy_versions v
                     WHERE v.core_uid=s.core_uid AND v.strategy_id=s.strategy_id
                       AND v.valid_to IS NULL
                     LIMIT 1) AS raw
             FROM strategies s WHERE core_uid=?1 AND deleted=0)
         SELECT {HEAD_COLS}, checked,
                CAST(json_extract(raw, '$.SignalType') AS TEXT),
                CAST(json_extract(raw, '$.LastEditDate') AS TEXT),
                CAST(json_extract(raw, '$.CoinsBlackList') AS TEXT),
                CAST(json_extract(raw, '$.CoinsWhiteList') AS TEXT)
         FROM live"
    ))?;
    let coins = |list: Option<String>| {
        list.map_or(0, |list| crate::symbol::parse_coin_list(&list).len() as i64)
    };
    let mut out = Vec::new();
    for &core in cores {
        let rows = query.query_map([core as i64], |r| {
            let mut head = head_from_row(r)?;
            if let Some(kind) = (r.get::<_, Option<String>>(8)?).filter(|kind| !kind.is_empty()) {
                head.kind = kind;
            }
            Ok(LiveStrategy {
                head,
                checked: r.get::<_, i64>(7)? != 0,
                last_edit: r.get::<_, Option<String>>(9)?.unwrap_or_default(),
                blacklist: coins(r.get(10)?),
                whitelist: coins(r.get(11)?),
            })
        })?;
        for row in rows {
            out.push(row?);
        }
    }
    Ok(out)
}

/// Returns display strings for the latest strategy version's fields, used to restore a deleted
/// strategy with `RestoreStrategy`, or `None` if no version exists or its data is unavailable,
/// unreadable, or invalid.
pub fn latest_version_fields(core_uid: u64, strategy_id: i64) -> Option<Vec<(String, String)>> {
    let conn = super::open_reader()?;
    let vf: i64 = conn
        .query_row(
            "SELECT MAX(valid_from) FROM strategy_versions
             WHERE core_uid=?1 AND strategy_id=?2",
            rusqlite::params![core_uid as i64, strategy_id],
            |r| r.get::<_, Option<i64>>(0),
        )
        .ok()
        .flatten()?;
    version_view(core_uid, strategy_id, vf).map(|v| v.fields)
}

/// Returns the head of one live or deleted strategy as the basis for a synthetic row when the
/// strategy is absent from the live store.
pub fn head_row(core_uid: u64, strategy_id: i64) -> Option<HeadRow> {
    head_status(core_uid, strategy_id).map(|status| status.head)
}

/// Where one instant falls in a strategy's saved version history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VersionAt {
    /// The version whose validity window holds the instant, identified by its `valid_from` key —
    /// the same stamp the Versions pane prints and selects by. `current` is true when that version
    /// has no `valid_to`, i.e. it is the one in effect right now.
    Known { valid_from: i64, current: bool },
    /// The instant predates the first snapshot the terminal ever saved for this strategy: history
    /// only starts when the terminal begins observing the core, so nothing is known about earlier.
    BeforeHistory,
    /// No version was ever saved for this strategy.
    NoHistory,
}

/// Resolve which saved version was in effect at `at_ms` for one strategy.
///
/// The latest `valid_from` at or before the instant wins, whether or not its `valid_to` has been
/// closed since: a version closed by the strategy's deletion still IS the version that was in
/// effect for a trade that entered before that deletion. Boundaries are observation times, this
/// terminal's or its station's whichever came first (see the `write` module header), so the
/// answer is "by the record", not proof of what the core was running.
///
/// Args:
///     core_uid: Core that owns the strategy.
///     strategy_id: Delphi-signed strategy id.
///     at_ms: Unix UTC milliseconds of the instant, on the same clock as `valid_from`.
///
/// Returns:
///     The version placement, or `NoHistory` when the database is absent or unreadable.
pub fn version_at(core_uid: u64, strategy_id: i64, at_ms: i64) -> VersionAt {
    let Some(conn) = super::open_reader() else {
        return VersionAt::NoHistory;
    };
    version_at_on(&conn, core_uid, strategy_id, at_ms)
}

/// [`version_at`] over an already-open connection, so the placement rule is testable in memory.
pub(super) fn version_at_on(
    conn: &Connection,
    core_uid: u64,
    strategy_id: i64,
    at_ms: i64,
) -> VersionAt {
    let uid = core_uid as i64;
    let hit: Option<(i64, Option<i64>)> = conn
        .query_row(
            "SELECT valid_from, valid_to FROM strategy_versions
             WHERE core_uid=?1 AND strategy_id=?2 AND valid_from<=?3
             ORDER BY valid_from DESC LIMIT 1",
            rusqlite::params![uid, strategy_id, at_ms],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .unwrap_or(None);
    if let Some((valid_from, valid_to)) = hit {
        return VersionAt::Known {
            valid_from,
            current: valid_to.is_none(),
        };
    }
    let any: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM strategy_versions WHERE core_uid=?1 AND strategy_id=?2",
            rusqlite::params![uid, strategy_id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    match any {
        0 => VersionAt::NoHistory,
        _ => VersionAt::BeforeHistory,
    }
}

/// One strategy's head row together with whether its core has deleted it.
///
/// [`head_row`] answers "what was this strategy called"; this answers the question a caller
/// holding a strategy that the live store no longer lists actually has: is it gone from the core
/// but kept here, or is the core merely not connected right now.
#[derive(Clone, Debug, PartialEq)]
pub struct HeadStatus {
    pub head: HeadRow,
    /// `strategies.deleted`: the core's set no longer holds this strategy.
    pub deleted: bool,
}

/// Returns the head and deletion flag of one strategy, or `None` when the terminal never saved it.
pub fn head_status(core_uid: u64, strategy_id: i64) -> Option<HeadStatus> {
    let conn = super::open_reader()?;
    head_status_on(&conn, core_uid, strategy_id)
}

/// [`head_status`] over an already-open connection.
pub(super) fn head_status_on(
    conn: &Connection,
    core_uid: u64,
    strategy_id: i64,
) -> Option<HeadStatus> {
    conn.query_row(
        &format!(
            "SELECT {HEAD_COLS}, deleted FROM strategies WHERE core_uid=?1 AND strategy_id=?2"
        ),
        rusqlite::params![core_uid as i64, strategy_id],
        |r| {
            Ok(HeadStatus {
                head: head_from_row(r)?,
                deleted: r.get::<_, i64>(7)? != 0,
            })
        },
    )
    .optional()
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests;
