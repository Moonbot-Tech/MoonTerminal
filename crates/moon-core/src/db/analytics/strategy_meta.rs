//! Batched strategy-head and version metadata for Analytics labels.
//!
//! Loaded in BATCHES keyed on `(strategy_id, core_uid)` — two statements per 400 pairs — and
//! never per group. The per-group form this replaced ran six correlated scalar subqueries for
//! every row of the strategy list, four of them parsing a whole `raw_json` blob, and measured
//! 550 ms of a 709 ms Strategies read at 2 400 groups. Both the Summary stream and
//! `groups::groups` use this loader when both metadata queries succeed, so ordinary labels stay
//! aligned without repeating JSON parsing per group.
//!
//! They DO still differ on what to do when the strategy database half-answers, and that is a
//! PRE-EXISTING split this module neither introduced nor resolves. [`SummaryMetadata`] separates
//! `heads` from `groups` because the Summary was built to fall back differently for top-trade
//! rows than for group rows: when the head query succeeds and the VERSION query fails, `groups`
//! is `None`, so `summary_stream`'s group labels drop to bare ids while its top-trade rows keep
//! their names. `groups::enrich` takes the other reading — `groups` when it has it, `heads`
//! otherwise — and so keeps names and status while emptying only the version-derived fields.
//! Aligning the two is a change to the Summary's FAILURE path rather than a performance
//! question, and is deliberately left to whoever picks it up next.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rusqlite::{Connection, types::Value};

use crate::db::ReadResult;
use crate::db::read_fail::read_fail_on;
use crate::db::strategy_trade_names::unarchived_strategy_names;

/// Metadata for one numeric strategy/core identity.
#[derive(Clone, Debug, Default)]
pub(in crate::db) struct StrategyMetadata {
    pub(super) name: Option<String>,
    pub(super) alive: i64,
    pub(super) has_head: bool,
    pub(super) deleted: bool,
    pub(super) kind: String,
    pub(super) lastedit: String,
    pub(super) blacklist: Option<String>,
    pub(super) whitelist: Option<String>,
}

impl StrategyMetadata {
    /// The strategy's name when it is one a human can read, and `None` when it is not.
    ///
    /// THE ONE PLACE for the blank rule, for the same reason [`Self::list_count`] owns the
    /// live-head gate. `strategies.name` is `NOT NULL DEFAULT ''`, so a head that exists with no
    /// name resolves to `Some("")`. Every caller wants that treated exactly like NO name at all —
    /// the label falls back to the bare id — and before this method each caller reached for
    /// `name.clone()` directly and got an empty string it then rendered as an empty cell.
    ///
    /// Returns:
    ///     The name EXACTLY as stored when it is not all whitespace, or `None` when it is. The
    ///     blank test trims; the returned value never does — a strategy name is what the user
    ///     typed. `moon_strategy_ops::fields::strat_display_name` uses the same blank check.
    pub(super) fn display_name(&self) -> Option<String> {
        self.name
            .as_deref()
            .filter(|name| !name.trim().is_empty())
            .map(str::to_owned)
    }

    /// Distinct coins this strategy's blacklist names, or zero when no live head can show one.
    ///
    /// Returns:
    ///     Normalized token count, or zero for a deleted or headless strategy.
    pub(super) fn blacklist_count(&self) -> i64 {
        self.list_count(self.blacklist.as_deref())
    }

    /// Distinct coins this strategy's whitelist names, or zero when no live head can show one.
    ///
    /// Returns:
    ///     Normalized token count, or zero for a deleted or headless strategy.
    pub(super) fn whitelist_count(&self) -> i64 {
        self.list_count(self.whitelist.as_deref())
    }

    /// The strategy's blacklist and whitelist as folded coin tokens, behind the same live-head
    /// gate as the two counts, so a batch auto-pick starts from exactly the lists the strategy
    /// table counts.
    ///
    /// Returns:
    ///     `(black, white)` token sets; both empty for a deleted or headless strategy.
    pub(in crate::db) fn coin_lists(
        &self,
    ) -> (
        std::collections::HashSet<String>,
        std::collections::HashSet<String>,
    ) {
        if !self.has_head || self.deleted {
            return Default::default();
        }
        let parse =
            |list: Option<&str>| list.map(crate::symbol::parse_coin_list).unwrap_or_default();
        (
            parse(self.blacklist.as_deref()),
            parse(self.whitelist.as_deref()),
        )
    }

    /// Apply the live-head gate both coin-list counts sit behind.
    ///
    /// THE ONE PLACE. Both the Strategies grouping and the Summary stream ask for these counts,
    /// and before this method each carried its own copy of `has_head && !deleted` — with a
    /// comment on each worrying about drifting from a THIRD copy in
    /// `db::tuner::strategy_current_values`, which is what the coin table reads the same lists
    /// through. The gate is a property of the metadata, not of either caller: without it a
    /// DELETED strategy reports a list count its own coin table cannot reproduce.
    ///
    /// Args:
    ///     list: Raw `CoinsBlackList` / `CoinsWhiteList` field text, when the version supplied one.
    ///
    /// Returns:
    ///     Distinct normalized coin tokens, or zero when the gate rejects this identity.
    fn list_count(&self, list: Option<&str>) -> i64 {
        if !self.has_head || self.deleted {
            return 0;
        }
        // Counting stays in `groups::count_list`, which is the rule the analytics coin table
        // matches by; this method owns only the GATE. That function's owned-`String` signature
        // costs one small allocation per gated group and is a leftover of the reference decoder
        // in `groups/tests.rs`, which still calls it that way.
        super::groups::count_list(list.map(str::to_owned))
    }
}

/// `alive` of a head whose strategy is enabled: present, not deleted, checkbox on.
///
/// The value Analytics' "Enabled only" keeps (`alive == Some(2)` in the strategy tuning list).
pub(in crate::db) const ALIVE_ENABLED: i64 = 2;

/// Classify one strategies-replica head: 0 deleted, 1 present but unchecked, 2 enabled.
///
/// THE ONE classification behind both "Enabled only" checkboxes — Analytics' strategy tuning
/// reads it through [`read_metadata`], the Report through [`enabled_strategies`] — so the two
/// windows cannot disagree about which strategy is in use.
///
/// Args:
///     deleted: The head's `deleted` column.
///     checked: The head's `checked` column, NULL read as 0.
///
/// Returns:
///     The `alive` code.
pub(in crate::db) fn head_alive(deleted: i64, checked: i64) -> i64 {
    if deleted != 0 {
        0
    } else if checked != 0 {
        ALIVE_ENABLED
    } else {
        1
    }
}

/// What the strategies replica says about "in use", for the Report's "Enabled only" filter.
#[derive(Clone, Debug, Default)]
pub(in crate::db) struct EnabledStrategies {
    /// Cores with at least one head in the replica, keyed by the stored (`i64`) core uid. A core
    /// absent here has not delivered its strategies yet, so none of its trades can be judged.
    pub(in crate::db) known_cores: BTreeSet<i64>,
    /// Enabled strategy ids per known core; a known core with none enabled is absent.
    pub(in crate::db) enabled: BTreeMap<i64, BTreeSet<i64>>,
}

/// Read every head of the strategies replica and keep the enabled ones.
///
/// The whole table rather than the pairs of one period: the Report's filter runs inside SQL over
/// every source, and the replica holds one head per strategy, so it stays small.
///
/// Args:
///     conn: Report reader with the strategies database attached as `strat`.
///
/// Returns:
///     The cores the replica covers and their enabled strategy ids.
///
/// Errors:
///     Returns the SQLite error of the head scan.
pub(in crate::db) fn enabled_strategies(conn: &Connection) -> rusqlite::Result<EnabledStrategies> {
    let mut out = EnabledStrategies::default();
    let mut stmt =
        conn.prepare("SELECT core_uid, strategy_id, deleted, checked FROM strat.strategies")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let core_uid: i64 = row.get(0)?;
        let strategy_id: i64 = row.get(1)?;
        let deleted: i64 = row.get(2)?;
        let checked = row.get::<_, Option<i64>>(3)?.unwrap_or(0);
        out.known_cores.insert(core_uid);
        if head_alive(deleted, checked) == ALIVE_ENABLED {
            out.enabled.entry(core_uid).or_default().insert(strategy_id);
        }
    }
    Ok(out)
}

/// Metadata split at the historical fallback boundary between Summary top rows and groups.
#[derive(Clone, Debug, Default)]
pub(in crate::db) struct SummaryMetadata {
    pub(in crate::db) heads: HashMap<(i64, i64), StrategyMetadata>,
    pub(in crate::db) groups: Option<HashMap<(i64, i64), StrategyMetadata>>,
}

/// Load strategy heads and current versions in bounded batches for requested Analytics pairs.
///
/// A pair without a head is named by its own trades ([`unarchived_strategy_names`]) and stays what an absent head means
/// everywhere else: `has_head` false, `alive` 0.
///
/// Args:
///     conn: Pinned report snapshot with the strategy database attached.
///     pairs: Numeric strategy/core identities eligible for enrichment.
///
/// Returns:
///     Head metadata plus all-or-nothing version-enriched group metadata.
pub(in crate::db) fn read_metadata(
    conn: &Connection,
    pairs: &HashSet<(i64, i64)>,
) -> ReadResult<SummaryMetadata> {
    const CTX: &str = "analytics: summary strategy metadata";
    if pairs.is_empty() {
        return Ok(SummaryMetadata::default());
    }
    let mut metadata = HashMap::<(i64, i64), StrategyMetadata>::new();
    let pairs = pairs.iter().copied().collect::<Vec<_>>();
    for chunk in pairs.chunks(400) {
        let (filter, params) = metadata_filter(chunk);
        let heads_sql = format!(
            "SELECT core_uid, strategy_id, name, deleted, checked
             FROM strat.strategies
             WHERE (core_uid, strategy_id) IN ({filter})"
        );
        let mut heads = conn
            .prepare(&heads_sql)
            .map_err(|error| read_fail_on(conn, CTX, error))?;
        let rows = heads
            .query_map(rusqlite::params_from_iter(params.iter()), |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, Option<i64>>(4)?.unwrap_or(0),
                ))
            })
            .map_err(|error| read_fail_on(conn, CTX, error))?;
        for row in rows {
            let (core_uid, strategy_id, name, deleted, checked) =
                row.map_err(|error| read_fail_on(conn, CTX, error))?;
            let pair = (strategy_id, core_uid);
            metadata.entry(pair).or_insert_with(|| StrategyMetadata {
                name,
                alive: head_alive(deleted, checked),
                has_head: true,
                deleted: deleted != 0,
                ..StrategyMetadata::default()
            });
        }
        drop(heads);
    }
    if pairs
        .iter()
        .any(|pair| pair.0 != 0 && !metadata.contains_key(pair))
    {
        let names = unarchived_strategy_names(conn).map_err(|e| read_fail_on(conn, CTX, e))?;
        for pair in &pairs {
            if let Some(name) = names.get(&(pair.1, pair.0)) {
                metadata.entry(*pair).or_default().name = Some(name.clone());
            }
        }
    }

    let heads = metadata.clone();
    if let Err(error) = read_version_metadata(conn, &pairs, &mut metadata) {
        log::warn!(
            "analytics: strategy versions unavailable, keeping head names for top rows: {error}"
        );
        return Ok(SummaryMetadata {
            heads,
            groups: None,
        });
    }
    Ok(SummaryMetadata {
        heads,
        groups: Some(metadata),
    })
}

/// Add the version-derived fields: from the current version, or from a deleted strategy's last.
///
/// A deletion closes the version that was in effect, so a deleted strategy has no current one,
/// and its type is what its last version says. `strategies.kind` is no substitute: it spells some
/// kinds differently (`Drops` for `DropsDetection`) and keeps `?` for a kind unknown when written.
///
/// Args:
///     conn: Pinned report snapshot with the strategy database attached.
///     pairs: Numeric strategy/core identities to query in bounded chunks.
///     metadata: Head map updated from each pair's version.
///
/// Returns:
///     Success when every version row was decoded and applied.
fn read_version_metadata(
    conn: &Connection,
    pairs: &[(i64, i64)],
    metadata: &mut HashMap<(i64, i64), StrategyMetadata>,
) -> ReadResult<()> {
    let mut seen = HashSet::new();
    apply_versions(conn, pairs, "v.valid_to IS NULL", metadata, &mut seen)?;
    let closed = pairs
        .iter()
        .copied()
        .filter(|pair| !seen.contains(pair) && metadata.get(pair).is_some_and(|item| item.deleted))
        .collect::<Vec<_>>();
    apply_versions(
        conn,
        &closed,
        "v.valid_from = (SELECT MAX(l.valid_from) FROM strat.strategy_versions l
                         WHERE l.core_uid = v.core_uid AND l.strategy_id = v.strategy_id)",
        metadata,
        &mut seen,
    )
}

/// Apply the first version row SQLite emits for each pair among those `which` selects.
///
/// Args:
///     conn: Pinned report snapshot with the strategy database attached.
///     pairs: Numeric strategy/core identities to query in bounded chunks.
///     which: SQL predicate over the version row `v`.
///     metadata: Head map updated from each pair's version.
///     seen: Pairs that already have their version; the ones applied here join it.
///
/// Returns:
///     Success when every version row was decoded and applied.
fn apply_versions(
    conn: &Connection,
    pairs: &[(i64, i64)],
    which: &str,
    metadata: &mut HashMap<(i64, i64), StrategyMetadata>,
    seen: &mut HashSet<(i64, i64)>,
) -> ReadResult<()> {
    const CTX: &str = "analytics: summary strategy versions";
    for chunk in pairs.chunks(400) {
        let (filter, params) = metadata_filter(chunk);
        let versions_sql = format!(
            "SELECT core_uid, strategy_id,
                    json_extract(raw_json, '$.SignalType'),
                    json_extract(raw_json, '$.LastEditDate'),
                    CAST(json_extract(raw_json, '$.CoinsBlackList') AS TEXT),
                    CAST(json_extract(raw_json, '$.CoinsWhiteList') AS TEXT)
             FROM strat.strategy_versions v
             WHERE {which}
               AND (core_uid, strategy_id) IN ({filter})"
        );
        let mut versions = conn
            .prepare(&versions_sql)
            .map_err(|error| read_fail_on(conn, CTX, error))?;
        let rows = versions
            .query_map(rusqlite::params_from_iter(params.iter()), |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                ))
            })
            .map_err(|error| read_fail_on(conn, CTX, error))?;
        for row in rows {
            let (core_uid, strategy_id, kind, lastedit, blacklist, whitelist) =
                row.map_err(|error| read_fail_on(conn, CTX, error))?;
            let pair = (strategy_id, core_uid);
            if !seen.insert(pair) {
                continue;
            }
            let item = metadata.entry(pair).or_default();
            item.kind = kind;
            item.lastedit = lastedit;
            item.blacklist = blacklist;
            item.whitelist = whitelist;
        }
    }
    Ok(())
}

/// Build one bounded row-value filter and its `(core_uid, strategy_id)` parameters.
///
/// Args:
///     pairs: Strategy/core identities in strategy-first Rust tuple order.
///
/// Returns:
///     SQL row placeholders and core-first parameter values matching them.
fn metadata_filter(pairs: &[(i64, i64)]) -> (String, Vec<Value>) {
    let mut filter = Vec::with_capacity(pairs.len());
    let mut params = Vec::with_capacity(pairs.len() * 2);
    for (strategy_id, core_uid) in pairs {
        filter.push("(?, ?)");
        params.push(Value::Integer(*core_uid));
        params.push(Value::Integer(*strategy_id));
    }
    (filter.join(", "), params)
}
