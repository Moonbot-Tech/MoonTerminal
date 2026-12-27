//! Snapshot trust accessors for retained core state.

use super::*;
use crate::feed::AccountWallet;
use crate::session::balances::{AccountReading, BalanceFigures, ReportedWallet};
use std::time::Duration;

const LOSS_DELAY: Duration = Duration::from_secs(5);
// A venue switch can be held by the existing identity respawn throttle.
const MARKET_GRACE: Duration =
    crate::session::identity_respawn::MIN_RESPAWN_GAP.saturating_add(LOSS_DELAY);
// Same budget as core_new::SETTLE_TIMEOUT for restoring the listener after a service change.
const SERVICE_GRACE: Duration = Duration::from_secs(180);

impl CoreData {
    pub(in crate::session) fn expect_market_switch(&mut self) {
        self.reconnect_grace = Some((Instant::now() + MARKET_GRACE, None));
    }

    pub(super) fn expect_engine_switch(&mut self, kind: EngineActionKind) {
        // Only a change of mode restarts the service.
        if self.status == ConnStatus::Ready
            && !matches!(kind, EngineActionKind::ExtremeMemoryMode { on } if self.sys.extreme_memory_mode == Some(on))
        {
            self.reconnect_grace = Some((Instant::now() + Duration::from_secs(30), Some(kind)));
        }
    }

    pub(super) fn settle_engine_switch(&mut self, results: &[EngineActionResult]) {
        let Some((_, Some(kind))) = &self.reconnect_grace else {
            return;
        };
        let Some(result) = results.iter().find(|result| &result.kind == kind) else {
            return;
        };
        // Changing currency closes the session. A success reply means it stayed put.
        // A missing reply is ambiguous only if the link actually went down.
        let changing = if result.success {
            matches!(kind, EngineActionKind::ExtremeMemoryMode { .. })
        } else {
            result.switch_reply_missing() && self.status != ConnStatus::Ready
        };
        if !changing {
            self.reconnect_grace = None;
        }
    }

    pub(super) fn record_link_loss(&mut self) {
        let now = Instant::now();
        self.lost_at = Some(now);
        if self.dex_switch.is_some() {
            self.expect_market_switch();
        } else if let Some((until, Some(kind))) = &mut self.reconnect_grace {
            // A queued command gets the longer recovery budget only on a timely drop.
            if now < *until {
                *until = now
                    + match kind {
                        EngineActionKind::ExtremeMemoryMode { .. } => SERVICE_GRACE,
                        _ => MARKET_GRACE,
                    };
            }
        }
    }

    pub(in crate::session) fn service_restart(&mut self, started: Instant, refused: bool) {
        let until = started + SERVICE_GRACE;
        if refused {
            if self.reconnect_grace == Some((until, None)) {
                self.reconnect_grace = None;
            }
        } else if self.status == ConnStatus::Ready
            || self.lost_at.is_some_and(|lost| lost >= started)
        {
            self.reconnect_grace = Some((until, None));
        }
    }

    pub(in crate::session) fn lost_connection(&self, now: Instant) -> bool {
        if self.status == ConnStatus::Ready
            || self.restart.is_some()
            || self
                .reconnect_grace
                .as_ref()
                .is_some_and(|(until, _)| now < *until)
        {
            return false;
        }
        if let Some(since) = self.lost_at {
            return now.saturating_duration_since(since) >= LOSS_DELAY;
        }
        // A locally replaced feed does not start the timer. A failed replacement of a
        // previously working connection must still be reported.
        self.conn_epoch > 0
            && (self.link_lost
                || matches!(
                    self.status,
                    ConnStatus::Disconnected | ConnStatus::Failed(_)
                ))
    }

    /// Health counters are observations of this connection. Compact mode is
    /// configuration and remains meaningful while the link is reconnecting.
    pub fn live_sys(&self) -> crate::feed::CoreSysStatus {
        if self.status == ConnStatus::Ready && !self.sys_stale {
            self.sys
        } else {
            crate::feed::CoreSysStatus {
                extreme_memory_mode: self.sys.extreme_memory_mode,
                ..Default::default()
            }
        }
    }

    /// Best available trust classification for this core's `assets.global` USD figures.
    ///
    /// `Unpriced` outranks `Stale`: an unpriced figure has no number to show at all, so its
    /// freshness is moot. Staleness needs BOTH inputs — `assets_stale` covers the reconnect
    /// window (status returns to `Ready` before the new snapshot lands), while the `status`
    /// check covers a snapshot that arrived before the link ever reached `Ready`. The generation
    /// ambiguity documented on [`Self::assets_stale`] prevents this from proving freshness.
    pub fn balance_state(&self) -> BalanceState {
        self.reading_state(self.assets.global.usd_rate_known)
    }

    /// The balance an account total counts for this core, with the wallet the core says it is.
    ///
    /// The same as the core's own balance unless the core reported its wallet: then the figures
    /// are that wallet's, and only THEIR pricing decides the trust state. A Multi-Assets core
    /// supplies USD, so it stays countable when its trading currency has no rate.
    pub fn account_reading(&self) -> AccountReading {
        let global = &self.assets.global;
        let (wallet, free, total) = match global.wallet {
            AccountWallet::Unknown => {
                (ReportedWallet::Unknown, global.free_usdt, global.total_usdt)
            }
            AccountWallet::Currency {
                free_usdt,
                total_usdt,
            } => (ReportedWallet::Currency, free_usdt, total_usdt),
            AccountWallet::SharedUsd {
                free_usdt,
                total_usdt,
            } => (ReportedWallet::SharedUsd, free_usdt, total_usdt),
        };
        AccountReading {
            figures: BalanceFigures {
                state: self.account_state(),
                free,
                total,
            },
            wallet,
            currency: self.assets.base_currency.to_ascii_uppercase(),
        }
    }

    /// Trust classification of [`Self::account_reading`], for a consumer that hashes it.
    ///
    /// It can move while [`Self::balance_state`] stands still: a Multi-Assets core whose trading
    /// currency has no rate is `Unpriced` there whatever its connection does.
    pub fn account_state(&self) -> BalanceState {
        let global = &self.assets.global;
        self.reading_state(match global.wallet {
            AccountWallet::Unknown => global.usd_rate_known,
            AccountWallet::Currency {
                free_usdt,
                total_usdt,
            }
            | AccountWallet::SharedUsd {
                free_usdt,
                total_usdt,
            } => free_usdt.is_finite() && total_usdt.is_finite(),
        })
    }

    /// Classify a figure of the retained assets snapshot; `priced` says whether it has a USD value.
    fn reading_state(&self, priced: bool) -> BalanceState {
        if self.assets_rev == 0 {
            BalanceState::Awaiting
        } else if !priced {
            BalanceState::Unpriced
        } else if self.assets_stale || !matches!(self.status, ConnStatus::Ready) {
            BalanceState::Stale
        } else {
            BalanceState::Live
        }
    }

    /// Best available trust classification for this core's full safe-share configuration
    /// projection (`core_config`), mirroring [`Self::balance_state`]'s shape.
    pub fn core_config_state(&self) -> CoreConfigState {
        if self.core_config.is_none() {
            CoreConfigState::Awaiting
        } else if self.core_config_stale || !matches!(self.status, ConnStatus::Ready) {
            CoreConfigState::Stale
        } else {
            CoreConfigState::Live
        }
    }

    /// The projected page while — and only while — [`Self::core_config_state`] rates it `Live`:
    /// the one reading a surface may seed from, compare, or send.
    ///
    /// `Live` implies the page is present, so this is the classification and its consumer in one
    /// place rather than a `Live` check followed by a second `is_none` test at every call site.
    pub fn live_core_config(&self) -> Option<&CoreConfig> {
        match self.core_config_state() {
            CoreConfigState::Live => self.core_config.as_ref(),
            CoreConfigState::Awaiting | CoreConfigState::Stale => None,
        }
    }

    /// Best available trust classification for this core's compact client-settings snapshot
    /// (`client_settings`), mirroring [`Self::balance_state`]'s shape.
    pub fn client_settings_state(&self) -> CoreConfigState {
        if self.client_settings.is_none() {
            CoreConfigState::Awaiting
        } else if self.client_settings_stale || !matches!(self.status, ConnStatus::Ready) {
            CoreConfigState::Stale
        } else {
            CoreConfigState::Live
        }
    }
}
