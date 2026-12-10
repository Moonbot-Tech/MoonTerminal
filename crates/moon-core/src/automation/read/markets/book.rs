//! An agent lease requests one exact market from the existing Station feed.

use std::fmt;
use std::sync::{Arc, Weak, mpsc};
use std::time::Instant;

use anyhow::{Context, Result, ensure};
use moonproto::state::OrderBookKind;
use serde_json::Value;

use super::{MAX_BOOK_DEPTH, ProbeConnection, require_market_snapshot};
use crate::automation::ConnectionOrigin;
use crate::session::SessionManager;

#[derive(Clone, Debug)]
pub enum BookNotice {
    Queued,
    AwaitingSample,
    Sample { cursor: u64, value: Value },
    Ended { status: &'static str, gap: bool },
}

/// Feed command. Only the Station agent's lease holds the strong token.
///
/// It carries no authorization check: revocation reaches the feed as the dropped [`BookLease`],
/// which the Station owner ends when the caller's grant no longer covers the core. A check here
/// would run on the core's feed thread every pass and take the Station's authorization lock,
/// which the owner holds across the grant store's disk writes.
#[derive(Clone)]
pub struct BookRequest {
    pub(crate) market: String,
    pub(crate) kind: OrderBookKind,
    pub(crate) depth: usize,
    pub(crate) deadline: Instant,
    pub(crate) active: Weak<()>,
    pub(crate) notify: Arc<dyn Fn(BookNotice) + Send + Sync>,
    pub(crate) origin: ConnectionOrigin,
}

impl fmt::Debug for BookRequest {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("BookRequest")
            .field("market", &self.market)
            .field("kind", &self.kind)
            .field("deadline", &self.deadline)
            .finish_non_exhaustive()
    }
}

impl BookRequest {
    pub(crate) fn end(&self, status: &'static str, gap: bool) {
        (self.notify)(BookNotice::Ended { status, gap });
    }
}

/// Dropping the owner token makes the request inapplicable and wakes the feed for cleanup.
pub struct BookLease {
    scope: super::MarketProbeScope,
    active: Option<Arc<()>>,
    wake: mpsc::Sender<()>,
}

impl Drop for BookLease {
    fn drop(&mut self) {
        // Clear the token before waking, so a ready feed cannot race the drop.
        self.active.take();
        let _ = self.wake.send(());
    }
}

impl SessionManager {
    pub fn automation_observe_book(
        &self,
        core: u64,
        market: &str,
        spot: bool,
        depth: usize,
        deadline: Instant,
        notify: Arc<dyn Fn(BookNotice) + Send + Sync>,
    ) -> Result<BookLease> {
        ensure!(
            crate::feed::station::enabled(),
            "book observations require the Station feed"
        );
        ensure!((1..=MAX_BOOK_DEPTH).contains(&depth), "invalid book depth");
        let client = self.automation_client(core)?;
        let snapshot = client.snapshot().context("market snapshot unavailable")?;
        let origin = self
            .automation_origin(core, &client)
            .context("current market identity unavailable")?;
        require_market_snapshot(&snapshot, Some(&origin))?;
        let market = snapshot
            .markets()
            .get(market)
            .context("market unavailable; select an exact native market from market_catalogue")?;
        let data = self.store().core(core).context("core unavailable")?;
        let status = client.startup_status();
        let scope = super::MarketProbeScope {
            incarnation: data.incarnation,
            epoch: data.conn_epoch,
            connection: ProbeConnection {
                client: Arc::downgrade(&client),
                identity: snapshot,
                reconnects: status.reconnect_count,
                port_changes: status.local_port_change_count,
            },
        };
        let active = Arc::new(());
        let request = BookRequest {
            market: market.name().to_owned(),
            kind: if spot {
                OrderBookKind::Spot
            } else {
                OrderBookKind::Futures
            },
            depth,
            deadline,
            active: Arc::downgrade(&active),
            notify,
            origin,
        };
        let wake = self
            .core_command_wake(core)
            .context("core feed unavailable")?;
        self.send_core_cmd(
            core,
            crate::feed::CoreCmd::ObserveBook(Box::new(request)),
            "selected market book observation",
        )?;
        Ok(BookLease {
            scope,
            active: Some(active),
            wake,
        })
    }

    pub fn automation_book_current(&self, core: u64, lease: &BookLease) -> bool {
        self.automation_market_probe_current(core, &lease.scope)
    }
}
