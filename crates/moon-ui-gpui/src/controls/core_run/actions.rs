//! What a run button does once it is pressed: send the intent, remember that we are waiting, and
//! arrange for the waiting state to expire on its own.
//!
//! All three actions are deliberately unconfirmed: a confirmation step on a control that lives in
//! a table row would be a modal per row, and each action can be asked for again in the opposite
//! direction. What a second press does NOT restore is a mixed scope — a group whose cores disagreed
//! is uniform once either direction was pressed, exactly as Moonbot's own group Start/Stop behaves.
//!
//! Only REACHABLE cores are commanded. The per-core command channel outlives a disconnect — a feed
//! thread retries in place — so a command queued for a core that is down is not dropped but
//! replayed whenever it comes back, which for a trading action can be an hour later and nothing
//! like what the press meant. The trading and AutoDetect gate is `SessionManager::dispatch_run`,
//! shared with the Telegram Mini App; restart keeps its own one-core check below.

use std::rc::Rc;
use std::time::Instant;

use gpui::{App, Entity};
use moon_core::session::{CoreId, RunSwitch};

use super::RunKey;
use super::pending::{PENDING_TIMEOUT, RunAsk};
use crate::Backend;

/// Start or restart ONE core's market runtime.
///
/// Args:
///     backend: Shared terminal state.
///     core: Core to restart.
///     app: Application context used to send and to arm the waiting state.
pub(crate) fn restart(backend: &Entity<Backend>, core: CoreId, app: &mut App) {
    backend.update(app, |backend, cx| {
        // Reachable only, like the trading action below: a core can drop between the frame that
        // drew the button and the click on it, and the command channel outlives the disconnect.
        if !backend.session.core_run_state(core).online {
            log::warn!("core {core}: restart skipped, the core is not connected");
            return;
        }
        match backend.session.restart_now(core) {
            Ok(()) => {
                // Restart is only ever offered by a single-core control, which is that core's own.
                let state = backend.session.core_run_state(core);
                backend.run_pending.arm(
                    core,
                    RunAsk::Restart,
                    RunKey::Core(core),
                    state,
                    Instant::now(),
                );
                log::info!("core {core}: restart requested from a run control");
                expire_later(backend, cx);
            }
            // Not silent, and not a toast either: the one case that produces this is a core whose
            // session is gone, which the same row already shows as offline. Nothing was armed, so
            // no expiry timer is owed — claiming one would block the next real press for 5 s.
            Err(error) => log::warn!("core {core}: restart failed: {error:#}"),
        }
        cx.notify();
    });
}

/// Start or stop the global strategy engine across a whole scope.
///
/// Args:
///     backend: Shared terminal state.
///     cores: Every core the pressed control stands for.
///     from: Identity of the pressed control, so only it shows the waiting face.
///     on: Whether to start (`true`) or stop (`false`) trading.
///     app: Application context used to send and to arm the waiting state.
pub(crate) fn set_trading(
    backend: &Entity<Backend>,
    cores: &Rc<[CoreId]>,
    from: RunKey,
    on: bool,
    app: &mut App,
) {
    let cores = cores.clone();
    backend.update(app, |backend, cx| {
        // `dispatch_run` commands reachable cores only — see the module note on queued commands
        // outliving a disconnect — and only cores that are NOT already in the asked-for state. A
        // core told to start what it is already running answers nothing (the store suppresses an
        // unchanged repeat), so the control would sit in the waiting face for the whole timeout.
        let outcome = backend.session.dispatch_run(&cores, RunSwitch::Trading, on);
        if outcome.needed == 0 {
            log::info!(
                "trading {} skipped: none of the {} core(s) in scope needs it ({} offline, {} already)",
                if on { "start" } else { "stop" },
                cores.len(),
                outcome.offline,
                outcome.already
            );
            return;
        }
        let now = Instant::now();
        // Armed for the cores that ACCEPTED the command. Arming the rest would leave a control
        // waiting on an answer to something nobody sent. Which control pressed this, so the
        // waiting face appears on that control and not on its neighbour commanding the same cores.
        for core in &outcome.sent {
            let state = backend.session.core_run_state(*core);
            backend
                .run_pending
                .arm(*core, RunAsk::Trading(on), from, state, now);
        }
        log::info!(
            "trading {} requested for {}/{} core(s) that needed it, {} in scope",
            if on { "start" } else { "stop" },
            outcome.sent.len(),
            outcome.needed,
            cores.len()
        );
        // Only when something was actually armed: an expiry timer owed to nothing would block the
        // next real press from getting one.
        if !outcome.sent.is_empty() {
            expire_later(backend, cx);
        }
        cx.notify();
    });
}

/// Turn AutoDetect on or off across a whole scope.
///
/// The same shape as [`set_trading`] — reachable cores only, skip the ones already in the asked-for
/// state, arm only what was accepted — because the failure modes are the same. The rule, including
/// the `started_confirmed` it reads for AutoDetect, is `moon_core::session::RunSwitch::target`.
///
/// Args:
///     backend: Shared terminal state.
///     cores: Every core the pressed control stands for.
///     from: Identity of the pressed control, so only it shows the waiting face.
///     on: Whether detection should be active (`true`) or the cores should go passive.
///     app: Application context used to send and to arm the waiting state.
pub(crate) fn set_auto_detect(
    backend: &Entity<Backend>,
    cores: &Rc<[CoreId]>,
    from: RunKey,
    on: bool,
    app: &mut App,
) {
    let cores = cores.clone();
    backend.update(app, |backend, cx| {
        let outcome = backend
            .session
            .dispatch_run(&cores, RunSwitch::AutoDetect, on);
        if outcome.needed == 0 {
            log::info!(
                "auto detect {} skipped: none of the {} core(s) in scope needs it ({} offline, {} already)",
                if on { "on" } else { "off" },
                cores.len(),
                outcome.offline,
                outcome.already
            );
            return;
        }
        let now = Instant::now();
        for core in &outcome.sent {
            let state = backend.session.core_run_state(*core);
            backend
                .run_pending
                .arm(*core, RunAsk::AutoDetect(on), from, state, now);
        }
        log::info!(
            "auto detect {} requested for {}/{} core(s) that needed it, {} in scope",
            if on { "on" } else { "off" },
            outcome.sent.len(),
            outcome.needed,
            cores.len()
        );
        if !outcome.sent.is_empty() {
            expire_later(backend, cx);
        }
        cx.notify();
    });
}

/// Wake the app once the waiting state can have expired, unless a sweep is already scheduled.
///
/// The register is read-only during render, so an intent the core never answers would keep its
/// button in the waiting face until some unrelated notification happened to repaint it. The wake
/// goes through the backend's own 250 ms notify gate — the rule for every background-originated
/// wake in this app — and only fires when the sweep actually dropped something.
///
/// Args:
///     backend: Shared terminal state holding the register.
///     cx: Backend context owning the timer.
fn expire_later(backend: &mut Backend, cx: &mut gpui::Context<Backend>) {
    // One timer at a time: without the claim, repeated presses each leave a detached task behind
    // and every one of them ends in a backend wake.
    if !backend.run_pending.claim_sweep() {
        return;
    }
    cx.spawn(async move |backend, cx| {
        let executor = cx.update(|cx| cx.background_executor().clone());
        executor.timer(PENDING_TIMEOUT).await;
        cx.update(|cx| {
            let _ = backend.update(cx, |backend: &mut Backend, cx| {
                if backend.run_pending.sweep(Instant::now()) {
                    backend.mark_backend_dirty(cx);
                }
                // A press made while this timer was running has not reached its own timeout yet,
                // and the sweep just released the claim — so it needs the next timer scheduled
                // here, or its control would wait forever on a core that never answers.
                if !backend.run_pending.is_empty() {
                    expire_later(backend, cx);
                }
            });
        });
    })
    .detach();
}
