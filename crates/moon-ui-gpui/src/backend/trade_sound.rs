//! Delayed trade playback with connection identity and current quiet/mute authorization.

use std::sync::Arc;

use crate::Backend;
use crate::media::sound::TradeTurn;
use crate::workspace::{EffectiveCoreScope, RetainedCoreScope};
use gpui::{AnyWindowHandle, Context};
use moon_core::config::WorkspaceMode;
use moon_core::config::trade_sounds::{TradeSounds, exchange_key};
use moon_core::feed::ConnStatus;
use moon_core::feed::ExchangeId;
use moon_core::feed::trade_sound::{TradeEdge, TradeSound};
use moon_core::session::CoreId;

/// A captured edge remains tied to the same connection even after a same-venue reconnect.
pub(crate) struct PendingTradeSound {
    core: CoreId,
    exchange: ExchangeId,
    epoch: Arc<()>,
    event: TradeSound,
}

impl PendingTradeSound {
    /// A delayed sound needs current authorization, not merely the permission it had at arrival.
    fn authorized_name(
        &self,
        epoch: Option<&Arc<()>>,
        venue: Option<ExchangeId>,
        ready: bool,
        quiet: bool,
        cfg: &TradeSounds,
    ) -> Option<String> {
        if quiet
            || !ready
            || !Arc::ptr_eq(epoch?, &self.epoch)
            || venue? != self.exchange
            || self.exchange.code != self.event.platform
        {
            return None;
        }
        let name = match self.event.edge {
            TradeEdge::Open => &cfg.open,
            TradeEdge::Close => &cfg.close,
        };
        // An empty stem is the persisted mute. A name no file answers to is NOT filtered here:
        // the player plays its default for it and reports the name, which is how a deleted
        // sound file gets noticed at all.
        (!name.trim().is_empty()).then(|| name.clone())
    }

    /// Keep a played edge only when the active Auto scope does not contain its core.
    fn into_unseen_trade(self, scope: &EffectiveCoreScope) -> Option<(CoreId, TradeSound)> {
        (scope.is_workspace_owned() && !scope.contains(self.core))
            .then_some((self.core, self.event))
    }
}

/// One unseen trade and the window that was active when the player started it.
pub(crate) struct TradeSoundToast {
    pub(crate) window: AnyWindowHandle,
    pub(crate) owner: AnyWindowHandle,
    pub(crate) core: CoreId,
    pub(crate) core_name: String,
    pub(crate) core_group: String,
    pub(crate) event: TradeSound,
}

impl TradeSoundToast {
    /// A disappearing child has a durable recipient. Ordinary changes of focus still
    /// discard the notification, even when another terminal is now active.
    pub(crate) fn destination(
        &self,
        b: &Backend,
        active: Option<AnyWindowHandle>,
    ) -> Option<AnyWindowHandle> {
        if self.owner != self.window
            && b.preset_windows
                .live
                .get(&self.window.window_id())
                .is_none_or(|h| !h.current(b))
        {
            return Some(self.owner);
        }
        active.filter(|window| *window == self.window)
    }
}

/// The newest trade edge waiting behind the clip on the device, in a slot of its own so that
/// ordinary sound traffic — a newer detect above all — can never displace it.
///
/// One slot, latest-wins, not a FIFO: the trades are on screen, and replaying every open and close
/// of a burst kept the terminal signalling events that were over (issue #1447). A newer edge
/// replaces a waiting one; the clip already playing is never cut.
#[derive(Default)]
pub(crate) struct TradePlayback {
    pending: Option<PendingTradeSound>,
}

impl TradePlayback {
    /// Reauthorize before offering the edge. Return it only when audio started, while spending
    /// both revoked and selected-but-silent edges to preserve the existing playback lane.
    fn pump(
        &mut self,
        authorize: impl Fn(&PendingTradeSound) -> Option<String>,
        play: impl FnOnce(Option<&str>) -> TradeTurn,
    ) -> Option<PendingTradeSound> {
        let name = self.pending.as_ref().and_then(&authorize);
        if name.is_none() {
            self.pending = None;
        }
        match play(name.as_deref()) {
            TradeTurn::Waiting => None,
            TradeTurn::Silent => {
                self.pending = None;
                None
            }
            TradeTurn::Started => self.pending.take(),
        }
    }

    /// Make `pending` the waiting edge, replacing one that has not played yet.
    fn push(&mut self, pending: PendingTradeSound) {
        self.pending = Some(pending);
    }
}

impl Backend {
    /// Capture every authorized feed edge; detectors and price alerts cannot spend this slot.
    pub(crate) fn collect_trade_sounds(&mut self) {
        for (core, exchange, event) in self.session.take_trade_sounds() {
            let Some(epoch) = self.session.trade_sound_epoch(core).cloned() else {
                continue;
            };
            let pending = PendingTradeSound {
                core,
                exchange,
                epoch,
                event,
            };
            if self.trade_sound_name(&pending).is_some() {
                self.trade_playback.push(pending);
            }
        }
    }

    /// Revalidate the waiting edge, then publish a single window-owned toast if it started
    /// and its core lies outside the active Auto view.
    pub(crate) fn pump_sounds(&mut self, cx: &mut Context<Self>) {
        let mut playback = std::mem::take(&mut self.trade_playback);
        let started = playback.pump(
            |edge| self.trade_sound_name(edge),
            |trade| crate::media::sound::pump(trade, self.layout.trade_sound_volume_percent()),
        );
        self.trade_playback = playback;
        if let Some(toast) = started.and_then(|edge| self.trade_sound_toast(edge, cx)) {
            self.trade_sound_toast = Some(toast);
            cx.notify();
        }
    }

    /// Capture scope and window identity at playback time so focus changes cannot replay a toast.
    fn trade_sound_toast(
        &self,
        edge: PendingTradeSound,
        cx: &Context<Self>,
    ) -> Option<TradeSoundToast> {
        let window = cx.active_window()?;
        let (group, owner) = if let Some(binding) = self.preset_windows.binding(window) {
            (binding.group.as_str(), binding.owner.into())
        } else {
            (self.terminal_group(window.window_id())?, window)
        };
        if self.workspace_mode(group) != WorkspaceMode::AutoTrading {
            // Classic Orders and Report have independent panel-local filters.
            return None;
        }
        let scope = self.effective_workspace_scope(group, RetainedCoreScope::All);
        let (core, event) = edge.into_unseen_trade(&scope)?;
        let session = self.session.sessions().iter().find(|s| s.id == core)?;
        Some(TradeSoundToast {
            window,
            owner,
            core,
            core_name: session.name.clone(),
            core_group: session.group.clone(),
            event,
        })
    }

    /// Only the shell captured at playback time can spend this slot.
    pub(crate) fn take_trade_sound_toast(
        &mut self,
        window: AnyWindowHandle,
        active: Option<AnyWindowHandle>,
    ) -> Option<TradeSoundToast> {
        if self.trade_sound_toast.as_ref()?.owner != window {
            return None;
        }
        self.trade_sound_toast
            .take()
            .filter(|toast| toast.destination(self, active).is_some())
    }

    /// Check that the captured core still has a selectable row in a live Auto destination.
    pub(crate) fn trade_sound_target_available(&self, group: &str, core: CoreId) -> bool {
        self.group_windows.contains_key(group)
            && self.workspace_core_availability(group, core).is_available()
            && self.core_displayed(Some(WorkspaceMode::AutoTrading), core)
    }

    /// Select the toast's core before requesting its market through the Detects Main-chart path.
    pub(crate) fn open_trade_sound_target(
        &mut self,
        source_group: &str,
        group: &str,
        core: CoreId,
        market: String,
        cx: &mut Context<Self>,
    ) {
        if self.workspace_mode(source_group) != WorkspaceMode::AutoTrading
            || !self.trade_sound_target_available(group, core)
        {
            return;
        }
        let activate = group != source_group;
        if activate {
            if !self.activate_auto_workspace_core(group, core, cx) {
                return;
            }
        } else {
            self.select_auto_workspace_core(group, Some(core), cx);
        }
        if self.open_on_main_if_authorized(Some(group), (core, market), activate) {
            cx.notify();
        }
    }

    /// Resolve current settings only for the exact live connection and captured venue/platform.
    fn trade_sound_name(&self, pending: &PendingTradeSound) -> Option<String> {
        let cfg = self
            .layout
            .trade_sounds
            .get(&exchange_key(pending.exchange))
            .cloned()
            .unwrap_or_else(TradeSounds::default);
        pending.authorized_name(
            self.session.trade_sound_epoch(pending.core),
            self.session
                .core_venues()
                .get(&pending.core)
                .map(|venue| venue.id),
            self.session
                .store()
                .core(pending.core)
                .is_some_and(|data| matches!(data.status, ConnStatus::Ready)),
            self.quiet_sleeping,
            &cfg,
        )
    }
}

#[cfg(test)]
mod tests;
