//! Keeping the order an `order_place` created current until the core ends it: in this host's
//! memory after dispatch, and again from the journal after the host restarted.

use std::sync::{Arc, Mutex};

use anyhow::Result;
use moon_core::feed::ConnStatus;
use moon_core::session::SessionManager;
use moon_core::station_api::mcp::{AuditEntry, TracedOrder};

use super::super::auth::Auth;
use super::ActionAccess;

/// What a journal did with an order handed to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    /// On disk with the operation's entry.
    Saved,
    /// This access may only read, so it writes no journal.
    ReadOnly,
    /// The bounded journal no longer holds the operation.
    Gone,
}

/// Where past operations are recorded: the store every MCP grant shares, or one local caller's own.
pub(in crate::mcp) enum Journal {
    Grants(Arc<Mutex<Auth>>),
    Caller(Arc<dyn ActionAccess>),
}

impl Journal {
    /// The placements recorded without their order's end.
    pub(super) fn open_orders(&self) -> Vec<AuditEntry> {
        match self {
            Self::Grants(auth) => auth
                .lock()
                .map(|auth| auth.open_orders())
                .unwrap_or_default(),
            Self::Caller(access) => access.open_orders(),
        }
    }

    /// Store the order on its operation's entry.
    pub(super) fn audit_order(&self, operation: &str, order: &TracedOrder) -> Result<Kept> {
        match self {
            Self::Grants(auth) => auth
                .lock()
                .map_err(|_| anyhow::anyhow!("authorization unavailable"))?
                .audit_order(operation, order),
            Self::Caller(access) => access.audit_order(operation, order),
        }
    }
}

/// One created order, followed until its end is known and recorded.
pub(super) struct Follow {
    pub(super) order: TracedOrder,
    /// Retained core, order-table revision and connection the last search ran at: a search repeats
    /// only when one of them moved.
    searched: Option<(u64, u64, bool)>,
    /// The last search found the order in the core's live list.
    pub(super) listed: bool,
    /// Why the journal does not hold `order` as it now stands.
    pub(super) unsaved: Option<String>,
    /// The journal dropped the operation: nothing can ask about it any more.
    gone: bool,
}

impl Follow {
    pub(super) fn new(order: TracedOrder) -> Self {
        Self {
            order,
            searched: None,
            listed: false,
            unsaved: None,
            gone: false,
        }
    }

    /// Nothing is left to learn or to record.
    pub(super) fn settled(&self) -> bool {
        self.gone || (self.order.end.is_some() && self.unsaved.is_none())
    }

    /// Look at the core again if its orders moved, and record what changed.
    pub(super) fn advance(
        &mut self,
        session: &SessionManager,
        core: u64,
        record: impl FnOnce(&TracedOrder) -> Result<Kept>,
    ) {
        if self.settled() {
            return;
        }
        let Some(data) = session.store().core(core) else {
            return;
        };
        let now = (
            data.incarnation(),
            data.orders_table_rev,
            data.status == ConnStatus::Ready,
        );
        if self.searched == Some(now) {
            return;
        }
        self.searched = Some(now);
        let mut changed = self.unsaved.is_some();
        if self.order.end.is_none() {
            // An unreadable core keeps the last state; the search repeats once it moves.
            let found = session.automation_order_follow(core, &self.order);
            self.listed = matches!(&found, Ok(Some(found)) if found.end.is_none());
            if let Ok(Some(found)) = found {
                changed |= found != self.order;
                self.order = found;
            }
        }
        if changed {
            self.save(record);
        }
    }

    /// Hand the order to the journal and remember when it could not take it.
    pub(super) fn save(&mut self, record: impl FnOnce(&TracedOrder) -> Result<Kept>) {
        let unsaved = match record(&self.order) {
            Ok(Kept::Saved) => None,
            Ok(Kept::Gone) => {
                self.gone = true;
                None
            }
            Ok(Kept::ReadOnly) => Some(
                "This access may only read, so the Station did not write it to the journal: it is known until the Station restarts.".to_owned(),
            ),
            Err(error) => Some(format!(
                "The Station could not write it to the journal, so it is known until the Station restarts: {error:#}"
            )),
        };
        if let Some(reason) = unsaved.as_ref().filter(|_| self.unsaved != unsaved) {
            log::warn!("traced order not saved: {reason}");
        }
        self.unsaved = unsaved;
    }
}

/// The order of an operation this host no longer holds in memory.
pub(super) struct Past {
    pub(super) core: u64,
    pub(super) journal: Arc<Journal>,
    pub(super) follow: Follow,
}

#[cfg(test)]
mod tests;
