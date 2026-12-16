//! Which way AI clients reach the cores: through the station or through this computer, never both.
//!
//! The two number the same cores differently, so a client connected to both could address the wrong
//! one. The choice is not stored: access switched on in this terminal IS the choice of this
//! computer, anything else is the station's.
//!
//! A switch closes one way before the other counts as chosen. The station answers over the network,
//! so nothing here changes until it has: a switch it did not confirm leaves the choice as it was, and
//! the station is read again, for it may have made the change and lost the answer.
//! The whole of it runs in the Backend, because a Settings window closed half-way must not leave
//! the station closed and this terminal not open.

use std::time::Duration;

use gpui::Context;
use moon_core::station_api::mcp::{AdminRequest, AdminState};
use rust_i18n::t;

use super::station::{job::Job, usable_target};
use crate::Backend;

/// How often a running switch looks whether the station's job has ended.
const POLL: Duration = Duration::from_millis(150);

/// One of the two ways.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AiWay {
    Station,
    Computer,
}

/// The switch under way, or why the last one did not happen.
#[derive(Debug, Default)]
pub(crate) struct AiSwitch {
    running: bool,
    /// Worded for the user.
    problem: Option<String>,
    /// The station's state from before the running request, out of the way so that whatever is found
    /// in its place has come since. Put back when nothing has.
    held: Option<AdminState>,
}

/// What a switch does after an answer of the station.
#[derive(Debug, PartialEq)]
enum Step {
    /// The station stands as the switch needs: change the terminal's side.
    Finish,
    Ask(AdminRequest),
    /// It answered, and still does not.
    GiveUp,
}

/// Whether the station stands as a switch to `to` needs it: no AI client can reach it, or it lets
/// them ask. One whose AI access was never set up meets both.
fn station_ready(to: AiWay, station: &AdminState) -> bool {
    match to {
        AiWay::Computer => !station.enabled && station.grants.is_empty(),
        AiWay::Station => station.enabled || !station.configured,
    }
}

/// The request that brings the station there. Switching its access off revokes every client at
/// once; switching it on lets nobody in until the owner approves them.
fn change(to: AiWay) -> AdminRequest {
    AdminRequest::SetEnabled {
        enabled: to == AiWay::Station,
    }
}

/// The first request of a switch. A state read earlier may be out of date, so even a station that
/// seems ready is asked; one never read is only read, since an unconfigured one refuses a change.
fn first(to: AiWay, last_read: Option<&AdminState>) -> AdminRequest {
    match last_read {
        Some(station) if !station_ready(to, station) => change(to),
        _ => AdminRequest::Status,
    }
}

/// What follows the station's answer to `asked`.
fn next(to: AiWay, asked: &AdminRequest, station: &AdminState) -> Step {
    if station_ready(to, station) {
        Step::Finish
    } else if *asked == AdminRequest::Status {
        Step::Ask(change(to))
    } else {
        Step::GiveUp
    }
}

/// That the switch did not happen, with the station's own reason where it gave one.
fn failed(reason: &str) -> String {
    t!("ai_access.switch.failed", reason = reason)
        .trim_end()
        .to_string()
}

impl Backend {
    /// The way AI clients reach the cores now. Without a station there is only one, whatever this
    /// says.
    pub(crate) fn ai_way(&self) -> AiWay {
        if self.config.ai_access.enabled {
            AiWay::Computer
        } else {
            AiWay::Station
        }
    }

    /// Whether AI clients are connected both ways, as far as the station was last read. Only
    /// something done past this terminal leads there.
    pub(crate) fn ai_both_ways(&self) -> bool {
        self.config.ai_access.enabled
            && self
                .station
                .mcp
                .as_ref()
                .is_some_and(|station| station.enabled && !station.grants.is_empty())
    }

    /// How many cores AI clients see through the station, as it was last read: also while a switch
    /// waits for its answer.
    pub(crate) fn ai_station_cores(&self) -> Option<usize> {
        let station = self.station.mcp.as_ref().or(self.ai.switch.held.as_ref());
        station.map(|station| station.cores.len())
    }

    /// Whether a switch runs.
    pub(crate) fn ai_switching(&self) -> bool {
        self.ai.switch.running
    }

    /// Why the last switch did not happen, for the user.
    pub(crate) fn ai_switch_problem(&self) -> Option<&str> {
        self.ai.switch.problem.as_deref()
    }

    /// Forget why the last switch did not happen: the user leaves the page that said so.
    pub(crate) fn ai_switch_seen(&mut self) {
        self.ai.switch.problem = None;
    }

    /// Send AI clients the other way: the station first, this terminal once it has confirmed.
    /// [`Self::ai_switching`] tells while it runs, [`Self::ai_switch_problem`] how it failed.
    pub(crate) fn ai_switch(&mut self, to: AiWay, cx: &mut Context<Self>) {
        if self.ai.switch.running {
            return;
        }
        let request = first(to, self.station.mcp.as_ref());
        self.ai_switch_ask(to, request, cx);
    }

    /// Send one request of the switch and follow its job to the end.
    fn ai_switch_ask(&mut self, to: AiWay, request: AdminRequest, cx: &mut Context<Self>) {
        // A job pressed while another one runs is not started at all.
        if self.station.busy() {
            return self.ai_switch_end(Some(t!("station_mcp.hint_busy").to_string()), cx);
        }
        let Some(target) = usable_target() else {
            return self.ai_switch_end(Some(failed("")), cx);
        };
        self.ai.switch = AiSwitch {
            running: true,
            problem: None,
            held: self.station.mcp.take(),
        };
        let before = self.station.finished;
        let asked = request.clone();
        self.station_start(Job::Mcp { target, request }, false, cx);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let ended = this.update(cx, |b, cx| {
                    // Not running and not counted: the job was refused before it began.
                    let ended = b.station.finished != before || !b.station.running;
                    if ended {
                        b.ai_switch_answered(to, &asked, cx);
                    }
                    ended
                });
                if ended.unwrap_or(true) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// Act on the end of the station's job. What counts is the state the station has reported since,
    /// not that some job ended well: another page may have put its own job in place of this one.
    fn ai_switch_answered(&mut self, to: AiWay, asked: &AdminRequest, cx: &mut Context<Self>) {
        let held = self.ai.switch.held.take();
        let problem = match (&self.station.outcome, &self.station.mcp) {
            (Some(Ok(_)), Some(station)) => match next(to, asked, station) {
                Step::Ask(request) => return self.ai_switch_ask(to, request, cx),
                Step::GiveUp => Some(failed("")),
                Step::Finish => self
                    .change_ai_access(|ai| ai.enabled = to == AiWay::Computer)
                    .err()
                    .map(|_| t!("ai_access.not_saved").to_string()),
            },
            (Some(Err(reason)), _) => Some(failed(reason)),
            _ => Some(failed("")),
        };
        let target = usable_target();
        // A station forgotten meanwhile leaves nothing to put back.
        if self.station.mcp.is_none() && target.is_some() {
            self.station.mcp = held;
        }
        let lost = matches!(self.station.outcome, Some(Err(_)));
        self.ai_switch_end(problem, cx);
        // The station may have made the change before its answer was lost: show what it holds now.
        if let Some(target) = target.filter(|_| lost && *asked != AdminRequest::Status) {
            let request = AdminRequest::Status;
            self.station_start(Job::Mcp { target, request }, false, cx);
        }
    }

    fn ai_switch_end(&mut self, problem: Option<String>, cx: &mut Context<Self>) {
        self.ai.switch = AiSwitch {
            problem,
            ..AiSwitch::default()
        };
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
