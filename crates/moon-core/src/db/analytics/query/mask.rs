//! The Analytics strategy-NAME mask: one resolved value, and the SQL term it produces.

use rusqlite::Connection;

use crate::strategy_query::StrategyQuery;

use super::super::super::strategy_name_match::install_strategy_name_match;
use super::super::super::strategy_trade_names::unarchived_strategy_names;
use super::Query;

/// One Analytics strategy-name mask, resolved against a connection before any SQL is built.
///
/// A RESOLVED value rather than the raw text on [`Query`], because building the predicate needs
/// two things the SQL builder cannot do: register the name-match function on the connection, and
/// ask whether the strategy metadata is readable at all. Making the term unobtainable without that
/// value is what stops a future caller of [`Query::where_branches`] from emitting a predicate that
/// names a function nobody installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::db) enum StrategyMask {
    /// Text that parses to an empty query: no predicate, no probe, no registration, no cost.
    Off,
    /// A mask was asked for, but the strategy metadata cannot answer it. Fails CLOSED.
    Unavailable,
    /// Ready predicate for a query with a positive term: only rows of a matching named strategy
    /// pass.
    Match(MaskSql),
    /// Ready predicate for an exclusion-only query ("everything except"): only rows of a named
    /// strategy that fails it drop, so rows of a strategy nothing names survive.
    Exclude(MaskSql),
}

/// The two pieces of SQL a resolved mask is made of: one per place a strategy's name lives.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::db) struct MaskSql {
    /// The trimmed raw mask as an already-escaped SQL string literal, quotes included;
    /// `mt_strategy_name_match` parses it against the archived names.
    pub(in crate::db::analytics) literal: String,
    /// ` UNION ALL VALUES (core, id), …` listing the strategies the archive never held whose
    /// trades' name the mask selects, or empty when there is none. Matched in Rust already: their
    /// names are parsed out of the trades and exist in no table.
    pub(in crate::db::analytics) unarchived: String,
}

impl StrategyMask {
    /// Resolve one query's mask text against the connection its read will run on.
    ///
    /// An empty mask returns before touching the connection at all, so an unmasked Analytics read
    /// keeps exactly the cost it had: no probe, no scalar function, no predicate.
    ///
    /// A non-empty mask needs `strat.strategies`. When that database is absent or unreadable the
    /// mask resolves to [`Self::Unavailable`] rather than to an error: it is the same policy
    /// [`super::strategies_attached`] already applies for liquidation attribution, and the same one
    /// `report_read::append_strategy_name_mask` applies for the Report's own mask. Failing the
    /// whole read instead would sink the window over optional metadata, which this codebase has
    /// already been bitten by once.
    ///
    /// Args:
    ///     conn: Open report reader or pinned snapshot the masked read will use.
    ///     q: Analytics query carrying the raw user text.
    ///
    /// Returns:
    ///     The resolved mask.
    ///
    /// Errors:
    ///     Returns SQLite's error when the match function cannot be installed or the names of the
    ///     strategies the archive never held cannot be read.
    pub(in crate::db::analytics) fn resolve(
        conn: &Connection,
        q: &Query,
    ) -> rusqlite::Result<Self> {
        let mask = q.strategy_name_mask.trim();
        let query = StrategyQuery::parse(mask);
        if query.is_empty() {
            return Ok(Self::Off);
        }
        if !mask_columns_readable(conn) {
            log::debug!("analytics: strategy-name mask set but strategies.sqlite is unreadable");
            return Ok(Self::Unavailable);
        }
        install_strategy_name_match(conn)?;
        // NUL becomes a space BEFORE escaping. The mask reaches SQL as literal text rather than as a
        // bound value (a bind here would have to travel through `unified_from_mode`'s returned
        // string, which eleven call sites already number `?1`/`?2` themselves), and SQLite's
        // parser stops reading a statement at the first NUL byte whatever length it was handed —
        // so one pasted NUL would truncate the whole UNION ALL mid-literal instead of failing.
        // `sql_str_list` doubles apostrophes and nothing else, which is the complete escape for
        // every other byte. A space rather than nothing: `StrategyQuery::parse` reads NUL as a word
        // separator, so the Rust shape and the SQL-side parse of this literal agree.
        let text = mask.replace('\0', " ");
        let literal = crate::db::tuner::sql_str_list(&[text]);
        let positive = query.has_positive();
        let mut pairs = unarchived_strategy_names(conn)?
            .into_iter()
            .filter(|(_, name)| query.matches(name) == positive)
            .map(|((core_uid, strategy_id), _)| format!("({core_uid}, {strategy_id})"))
            .collect::<Vec<_>>();
        // One mask gives one statement text, whatever order the map came out in.
        pairs.sort_unstable();
        let unarchived = if pairs.is_empty() {
            String::new()
        } else {
            format!(" UNION ALL VALUES {}", pairs.join(", "))
        };
        let sql = MaskSql {
            literal,
            unarchived,
        };
        Ok(if positive {
            Self::Match(sql)
        } else {
            Self::Exclude(sql)
        })
    }

    /// The SQL this mask adds to one already-built branch predicate.
    ///
    /// A NON-CORRELATED row-value subquery, deliberately not the correlated `EXISTS` the Report
    /// uses (`report_read::append_strategy_name_mask`): SQLite materializes this one into an
    /// ephemeral index, so the Rust match callback runs once per STRATEGY instead of once per
    /// report ROW. The Report pages a table; Analytics scans whole periods and `groups()` embeds
    /// the source twice, so the per-row form is the wrong shape here even though the semantics are
    /// identical.
    ///
    /// [`Self::Match`] wraps its `UNION ALL` in a plain `SELECT`: SQLite seeks the trade index by a
    /// row-value `IN` only when the subquery is not itself a compound one (a single `VALUES` row is
    /// let through), and without the seek a masked month cost ten times as much.
    ///
    /// `mt_strategy_name_match` rather than `LIKE` keeps `%`, `_` and `\` literal and applies the
    /// shared `moon_core::strategy_query` syntax, matching the Report and the tree exactly. The
    /// pair is `(core_uid, strategy_id)` because a strategy name repeats across cores; dropping
    /// `core_uid` would pass every string test and silently mix two cores' trades.
    ///
    /// [`Self::Exclude`] inverts the set instead: the subquery lists named strategies that FAIL the
    /// query and the row passes unless it is one of them. The subquery drops NULL keys (a NULL row
    /// there would turn `NOT IN` into NULL for every row) and NULL names (an absent name contains
    /// no excluded word; the `IS NOT NULL` is load-bearing because `mt_strategy_name_match` returns
    /// 0 for a NULL name, which `= 0` would otherwise read as excluded), and the `IS NOT 0`
    /// wrapper lets a row whose own key is NULL pass.
    ///
    /// Args:
    ///     value_expr: SQL yielding the row's strategy id, already `COALESCE`d where the caller
    ///         wants liquidation attribution applied.
    ///     core_uid_col: The row's core column, qualified by the caller's alias.
    ///
    /// Returns:
    ///     The predicate to append, or `None` when this mask constrains nothing.
    pub(super) fn term(&self, value_expr: &str, core_uid_col: &str) -> Option<String> {
        match self {
            Self::Off => None,
            // Never reached from `where_branches`, which short-circuits the whole source. Kept so
            // that the ONE thing a caller can do with an unavailable mask is match no rows.
            Self::Unavailable => Some(" AND 1=0".to_string()),
            Self::Match(MaskSql {
                literal,
                unarchived,
            }) => Some(format!(
                " AND ({core_uid_col}, {value_expr}) IN \
                 (SELECT core_uid, strategy_id FROM (\
                 SELECT core_uid, strategy_id FROM strat.strategies \
                 WHERE mt_strategy_name_match(name, {literal}) = 1{unarchived}))"
            )),
            Self::Exclude(MaskSql {
                literal,
                unarchived,
            }) => Some(format!(
                " AND (({core_uid_col}, {value_expr}) NOT IN \
                 (SELECT core_uid, strategy_id FROM strat.strategies \
                 WHERE core_uid IS NOT NULL AND strategy_id IS NOT NULL AND name IS NOT NULL \
                 AND mt_strategy_name_match(name, {literal}) = 0{unarchived})) IS NOT 0"
            )),
        }
    }
}

/// Can the attached strategy table answer a NAME mask?
///
/// Deliberately NOT [`super::strategies_attached`], which asks `SELECT 1` and therefore approves a
/// table that exists but carries none of the three columns this predicate names. That is harmless
/// for the liquidation attribution it was written for, whose expression degrades on its own; here
/// it would let the mask's subquery fail to PREPARE, and a metadata problem the whole design calls
/// optional would surface as a failed Analytics read instead of the fail-closed empty result.
///
/// It still probes only ONE row: corruption further into the table cannot be ruled out without
/// reading all of it, and paying a full scan on every masked read to catch that is the wrong trade.
///
/// Args:
///     conn: Open report reader or pinned snapshot carrying the `strat` attachment.
///
/// Returns:
///     Whether `core_uid`, `strategy_id` and `name` can all be read.
fn mask_columns_readable(conn: &Connection) -> bool {
    match conn.query_row(
        "SELECT core_uid, strategy_id, name FROM strat.strategies LIMIT 1",
        [],
        |_| Ok(()),
    ) {
        Ok(()) => true,
        // An EMPTY table is usable: the mask simply matches nothing, which is a real answer.
        Err(rusqlite::Error::QueryReturnedNoRows) => true,
        Err(error) => {
            log::debug!(
                "analytics: strategy name columns unreadable, mask matches nothing: {error}"
            );
            false
        }
    }
}
