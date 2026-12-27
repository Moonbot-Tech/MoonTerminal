//! Identity and freshness of native evidence admitted by this feed.
use std::sync::{Arc, Weak};

use moonproto::{
    BaseCurrency, ExchangeCode, ExchangeTypeMask, MoonClient, MoonStateSnapshot, ServerInfo,
    StartupState, StartupStatus,
};

use crate::account::AccountIdentity;

/// Only identity fields from BaseCheck; ServerInfo itself can contain an exchange key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct MarketIdentity {
    bot: Option<i64>,
    exchange: ExchangeCode,
    currency: Option<BaseCurrency>,
    dex: String,
    predict: bool,
}

impl MarketIdentity {
    /// The identity fields of a BaseCheck answer; `None` without a reported exchange code.
    pub(crate) fn from_info(info: &ServerInfo) -> Option<Self> {
        Some(Self {
            bot: info.bot_id,
            exchange: info.exchange_code?,
            currency: info.base_currency_code,
            dex: info.dex_name.clone().unwrap_or_default(),
            predict: info.supports(ExchangeTypeMask::PREDICT),
        })
    }

    /// Whether `info` names the same bot, venue, quote currency, DEX and prediction book.
    pub(crate) fn matches(&self, info: &ServerInfo) -> bool {
        self.bot == info.bot_id
            && Some(self.exchange) == info.exchange_code
            && self.currency == info.base_currency_code
            && self.dex == info.dex_name.as_deref().unwrap_or("")
            && self.predict == info.supports(ExchangeTypeMask::PREDICT)
    }
}

/// Opaque preview/producer evidence scoped to one client, transport, market and account.
#[derive(Clone)]
pub struct ConnectionOrigin {
    client: Weak<MoonClient>,
    // The SDK exposes ServerInfo by reference. Holding one snapshot pins its allocation so an
    // in-place refresh with identical fields still changes identity, without address reuse.
    identity_pin: Option<Arc<MoonStateSnapshot>>,
    market: Option<MarketIdentity>,
    account: Option<AccountIdentity>,
    reconnects: u32,
    port_changes: u32,
}

impl std::fmt::Debug for ConnectionOrigin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectionOrigin")
            .field("reconnects", &self.reconnects)
            .field("port_changes", &self.port_changes)
            .finish_non_exhaustive()
    }
}

impl ConnectionOrigin {
    /// Mint a proof from the feed's current transport and identity allocation.
    /// A reported venue also requires the SDK's confirmed identity.
    pub(crate) fn capture(
        client: &Arc<MoonClient>,
        feed_identity: &Arc<MoonStateSnapshot>,
    ) -> Option<Self> {
        let status = client.startup_status();
        let market = MarketIdentity::from_info(feed_identity.server_info());
        let origin = Self {
            client: Arc::downgrade(client),
            market,
            account: account_identity(feed_identity),
            identity_pin: Some(feed_identity.clone()),
            reconnects: status.reconnect_count,
            port_changes: status.local_port_change_count,
        };
        (status.state == StartupState::Ready && origin.current(client)).then_some(origin)
    }

    /// Legacy feeds can qualify saved observations without a reported exchange.
    /// Only a proof with a market identity may authorize a venue-scoped operation.
    pub(crate) fn has_market_identity(&self) -> bool {
        self.market.is_some()
    }

    /// Same confirmed identity, venue, transport generation and account as at capture.
    fn same_source(
        &self,
        info: &ServerInfo,
        status: StartupStatus,
        identity_current: bool,
        account: Option<AccountIdentity>,
    ) -> bool {
        let identity_matches = self.market.as_ref().map_or_else(
            || info.exchange_code.is_none(),
            |market| identity_current && market.matches(info),
        );
        identity_matches && self.same_transport(status) && self.account == account
    }

    /// Still Ready on the transport generation (reconnect and local-port counters) of the capture.
    fn same_transport(&self, status: StartupStatus) -> bool {
        status.state == StartupState::Ready
            && self.reconnects == status.reconnect_count
            && self.port_changes == status.local_port_change_count
    }

    /// Whether `snapshot` of `client` still belongs to the connection this proof was minted on:
    /// the same client, the same pinned identity allocation, venue, transport and account.
    pub(crate) fn matches(&self, client: &MoonClient, snapshot: &MoonStateSnapshot) -> bool {
        std::ptr::eq(self.client.as_ptr(), client)
            && self.identity_pin.as_ref().is_some_and(|previous| {
                same_identity_allocation(previous.server_info(), snapshot.server_info())
            })
            && self.same_source(
                snapshot.server_info(),
                client.startup_status(),
                snapshot.identity_is_current(),
                account_identity(snapshot),
            )
    }

    /// [`Self::matches`] against the client's latest snapshot.
    pub(crate) fn current(&self, client: &MoonClient) -> bool {
        client.snapshot().is_some_and(|s| self.matches(client, &s))
    }
}

/// Pointer identity of two `ServerInfo`s: a refreshed identity is a new allocation even when
/// its fields compare equal.
fn same_identity_allocation(previous: &ServerInfo, current: &ServerInfo) -> bool {
    std::ptr::eq(previous, current)
}

/// The snapshot's account identity, `None` before AuthCheck.
fn account_identity(snapshot: &MoonStateSnapshot) -> Option<AccountIdentity> {
    let info = snapshot.auth_info()?;
    AccountIdentity::from_auth(&info.account_id, &info.btc_address, info.binance_account_id)
}

#[cfg(test)]
mod tests;
