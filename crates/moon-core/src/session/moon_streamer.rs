//! Moon Streamer requests from the terminal to one core, and the refresh that keeps their
//! diagnostics current.
//!
//! The core pushes its Moon Streamer state only when a switch changes; the link counters — online,
//! trades per second, loss, subscribers — arrive only in answer to a refresh, and moonproto adds no
//! polling of its own. Two readers need them: the Moon Streamer block of the core settings, while it
//! is on screen, and Core Status, which flags a core that receives nothing. The block asks often
//! ([`VIEW_REFRESH_MS`]); a slow background tick ([`BACKGROUND_REFRESH_MS`]) keeps every core that
//! actually uses the streamer current for Core Status. A core with both switches off has no link to
//! report and is never asked: a switch change reaches the terminal by itself.

use anyhow::{Result, anyhow};

use crate::feed::{ConnStatus, CoreCmd, MoonStreamerCmd, MoonStreamerReport, MoonStreamerSource};

use super::{CoreId, SessionManager};

/// How often the Moon Streamer block asks its core for fresh counters while it is drawn.
pub const VIEW_REFRESH_MS: i64 = 3_000;

/// How often every core with reception or distribution on is asked, whatever is on screen. Slow on
/// purpose: it exists so Core Status can tell a silent stream from a live one, and a quarter of a
/// minute is soon enough for a state the core never recovers from by itself.
pub const BACKGROUND_REFRESH_MS: i64 = 15_000;

impl SessionManager {
    /// Queue one Moon Streamer request for a core, refusing what the core could not act on.
    ///
    /// The build gates the request the way moonproto asks — by what the core advertised, not by
    /// probing it: a full-state core (7.73 N2+) takes every request, but only a refresh unless it
    /// reports `can_configure`; a switch-only core (N1) takes the reception switch alone; an older
    /// core takes nothing. A core that is not connected now is refused too, since the feed would
    /// drop a switch that waited out the outage anyway.
    ///
    /// Args:
    ///     core: The core to address.
    ///     cmd: The request.
    ///
    /// Returns:
    ///     `Ok` once queued; `Err` naming why it was not.
    pub fn moon_streamer(&self, core: CoreId, cmd: MoonStreamerCmd) -> Result<()> {
        let data = self
            .store
            .core(core)
            .ok_or_else(|| anyhow!("no such core"))?;
        if !matches!(data.status, ConnStatus::Ready) {
            return Err(anyhow!("core is not connected"));
        }
        match (&data.moon_streamer, cmd) {
            (MoonStreamerReport::Full(_), MoonStreamerCmd::Refresh) => {}
            (MoonStreamerReport::Full(state), _) if !state.can_configure => {
                return Err(anyhow!(
                    "the core does not allow changing Moon Streamer settings"
                ));
            }
            (MoonStreamerReport::Full(_), _)
            | (MoonStreamerReport::Switch(_), MoonStreamerCmd::SetReceive(_)) => {}
            (MoonStreamerReport::Switch(_), _) | (MoonStreamerReport::Unknown, _) => {
                return Err(anyhow!(
                    "core build does not report Moon Streamer settings (needs Moonbot core 7.73 N2)"
                ));
            }
        }
        if let MoonStreamerCmd::SetSource(MoonStreamerSource::Custom(ip)) = cmd {
            if ip.is_unspecified() || ip.is_broadcast() {
                return Err(anyhow!("{ip} is not a stream server address"));
            }
        }
        self.send_core_cmd(core, CoreCmd::MoonStreamer(cmd), "moon streamer")
    }

    /// Ask a core for fresh Moon Streamer counters unless it was asked within `min_interval_ms`.
    ///
    /// Both callers share one stamp per core, so the block's fast refresh and the background tick
    /// never stack two requests in one interval. Only a connected full-state core is asked: the
    /// older builds have no counters to refresh.
    ///
    /// Args:
    ///     core: The core to ask.
    ///     now_ms: Current Unix milliseconds.
    ///     min_interval_ms: The shortest gap since the previous refresh of this core.
    ///
    /// Returns:
    ///     Whether a refresh was queued.
    pub fn refresh_moon_streamer(
        &mut self,
        core: CoreId,
        now_ms: i64,
        min_interval_ms: i64,
    ) -> bool {
        let Some(data) = self.store.core_mut(core) else {
            return false;
        };
        if !matches!(data.status, ConnStatus::Ready)
            || data.moon_streamer.full().is_none()
            || now_ms.saturating_sub(data.moon_streamer_polled_ms) < min_interval_ms
        {
            return false;
        }
        data.moon_streamer_polled_ms = now_ms;
        match self.send_core_cmd(
            core,
            CoreCmd::MoonStreamer(MoonStreamerCmd::Refresh),
            "moon streamer refresh",
        ) {
            Ok(()) => true,
            Err(error) => {
                log::debug!("moon streamer refresh of core {core} not queued: {error}");
                false
            }
        }
    }

    /// The background refresh: every connected core with reception or distribution on, once per
    /// [`BACKGROUND_REFRESH_MS`]. Called from the UI coordinator's regular tick.
    ///
    /// Args:
    ///     now_ms: Current Unix milliseconds, the same reading the rest of the tick uses.
    pub fn tick_moon_streamer(&mut self, now_ms: i64) {
        let due: Vec<CoreId> = self
            .store
            .cores()
            .filter(|(_, data)| {
                matches!(data.status, ConnStatus::Ready)
                    && data.moon_streamer.in_use()
                    && now_ms.saturating_sub(data.moon_streamer_polled_ms) >= BACKGROUND_REFRESH_MS
            })
            .map(|(id, _)| id)
            .collect();
        for core in due {
            self.refresh_moon_streamer(core, now_ms, BACKGROUND_REFRESH_MS);
        }
    }
}

#[cfg(test)]
mod tests;
