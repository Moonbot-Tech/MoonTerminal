//! Snapshot trust accessors for retained core state.

use super::*;
use crate::feed::AccountWallet;
use crate::session::balances::{AccountReading, BalanceFigures, ReportedWallet};

const LOSS_DELAY: std::time::Duration = std::time::Duration::from_secs(5);

impl CoreData {
    pub(in crate::session) fn expect_market_switch(&mut self) {
        // A second venue switch can wait for the existing respawn throttle.
        self.reconnect_grace = Some((
            std::time::Instant::now()
                + crate::session::identity_respawn::MIN_RESPAWN_GAP
                + LOSS_DELAY,
            None,
        ));
    }

    pub(super) fn expect_engine_switch(&mut self, kind: EngineActionKind) {
        if self.status == ConnStatus::Ready {
            self.reconnect_grace = Some((
                std::time::Instant::now() + restart::RESTART_WAIT,
                Some(kind),
            ));
        }
    }

    pub(in crate::session) fn service_restart(
        &mut self,
        started: std::time::Instant,
        refused: bool,
    ) {
        let until = started + restart::RESTART_WAIT;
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

    pub(in crate::session) fn lost_connection(&self, now: std::time::Instant) -> bool {
        if self.status == ConnStatus::Ready
            || self
                .reconnect_grace
                .as_ref()
                .is_some_and(|(until, _)| now < *until)
        {
            return false;
        }
        if let Some(since) = self.lost_at {
            let elapsed = now.saturating_duration_since(since);
            return elapsed
                >= if self.restart.is_some() {
                    restart::RESTART_WAIT
                } else {
                    LOSS_DELAY
                };
        }
        // A locally replaced feed does not start the timer. A failed replacement of a
        // previously working connection must still be reported.
        self.conn_epoch > 0
            && self.restart.is_none()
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
