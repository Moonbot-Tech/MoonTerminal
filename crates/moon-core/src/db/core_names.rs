//! Display names of report cores, resolved from the live configuration by `core_uid`.
//!
//! The report replica stores `core_name` as a copy taken when each trade was downloaded, so a core
//! renamed later would show its old name on old trades and its new one on new trades. The uid is
//! permanent and never reused, so the configured name keyed by it is the one name a core has now.
//! The stored copy stays the fallback for a core that is no longer configured.

pub use moon_report_model::report::CoreNames;

/// Report name projections that require configuration or SQLite.
pub trait CoreNamesExt: Sized {
    /// Current name of every configured core, which report reads show in place of the name each
    /// trade stored when it was downloaded.
    ///
    /// Args:
    ///     servers: Configured cores.
    ///
    /// Returns:
    ///     The uid-to-name map; a core no longer configured keeps its stored name.
    fn from_servers(servers: &[crate::config::ServerConfig]) -> Self;

    /// SQL for the displayed core name of a row of the aliased source.
    ///
    /// One expression serves every projection and `ORDER BY` of the name, so a sort can never key on
    /// a different name than the one printed.
    ///
    /// Args:
    ///     alias: Table alias of the report source.
    ///
    /// Returns:
    ///     A `CASE` over `core_uid` falling back to the stored column, or the plain column when the
    ///     map is empty.
    fn sql(&self, alias: &str) -> String;
}

impl CoreNamesExt for CoreNames {
    fn from_servers(servers: &[crate::config::ServerConfig]) -> Self {
        Self::from_pairs(
            servers
                .iter()
                .map(|server| (server.id, server.name.as_str())),
        )
    }

    fn sql(&self, alias: &str) -> String {
        let stored = format!("{alias}.\"core_name\"");
        let names = self.iter();
        if names.len() == 0 {
            return stored;
        }
        let mut sql = format!("CASE {alias}.\"core_uid\"");
        for (uid, name) in names {
            // Names are user text: a quote is doubled, the only escape an SQL string literal has.
            sql.push_str(&format!(" WHEN {uid} THEN '{}'", name.replace('\'', "''")));
        }
        sql.push_str(&format!(" ELSE {stored} END"));
        sql
    }
}

#[cfg(test)]
mod tests;
