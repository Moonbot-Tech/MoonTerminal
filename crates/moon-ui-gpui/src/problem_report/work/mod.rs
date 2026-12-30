//! One worker owns a draft, its cleaner, covered bodies and retained log records.
mod adapter;
mod draft;
mod history;
mod shots;
#[cfg(test)]
pub(crate) mod tests;
mod ui;

pub(crate) use history::remember_settings;

use super::{
    facts::{self, Snapshot},
    known,
    model::*,
};
use draft::Draft;
use gpui::App;
use moon_core::problem_report::{
    clean::{Cleaner, KnownValues},
    logs::{self, CoverageState, LogBlock, Reason, Source},
};
use std::sync::mpsc;

/// Independent sources may be missing without losing the rest of the draft.
pub(super) fn attempt<T>(read: impl FnOnce() -> T) -> Option<T> {
    moon_core::problem_report::runs::catch_unwind(std::panic::AssertUnwindSafe(read)).ok()
}

/// No object or title may become part of this diagnostic.
fn entry(origin: &moon_core::problem_report::input::Origin) -> &'static str {
    use moon_core::problem_report::input::Origin::*;
    match origin {
        StatusBar => "status bar",
        Ticker => "ticker",
        Hotkey { .. } => "hotkey",
        OrderRow { .. } => "order",
        TradeRow(_) => "trade",
        Deal { .. } => "deal",
        CoreFault { .. } => "core",
        Crash { .. } | AttachedCrash { .. } => "crash",
        Frozen { .. } => "frozen",
    }
}

/// Bind the visible surfaces to the exact menu source before handing work to the worker.
fn collect_press(
    press: Press,
    backend: &gpui::Entity<crate::Backend>,
    fps: Option<u32>,
    cx: &mut App,
) -> (Vec<ui::Candidate>, Snapshot) {
    let (windows, mut visible) = ui::inventory_at(backend, press.from, Some(&press.origin), cx);
    visible.system.fps = fps;
    (
        windows,
        facts::snapshot(press, backend.read(cx), visible, cx),
    )
}

impl Snapshot {
    /// Keep a shared catalogue until both worker-side consumers have received the press.
    fn history_seed(&self) -> history::Capture {
        (self.known.clone(), self.keys.clone())
    }
}

/// Defer until the initiating root is readable. A status click can report a
/// previously active trade, but its physical caller still gets the first turn.
pub fn begin(press: Press, caller: Option<gpui::AnyWindowHandle>, cx: &mut App) -> Work {
    let (commands, recv) = mpsc::channel();
    let (send, updates) = updates();
    cx.defer(move |cx| {
        let Some((backend, fps)) = ui::host(cx) else {
            let _ = send.send(Update::Failed);
            return;
        };
        let front = press.from;
        let pressed = press.pressed;
        let (mut windows, snapshot) = collect_press(press, &backend, fps, cx);
        windows.sort_by_key(|w| Some(w.handle) != caller);
        let ui = ui::Ui::new(backend, snapshot.history_seed(), cx);
        let failed = send.clone();
        let launch = std::thread::Builder::new()
            .name("problem-report".into())
            .stack_size(8 << 20)
            .spawn(move || {
                log::info!(
                    target: "moonterminal::problem_report",
                    "opened from {}",
                    entry(&snapshot.input.origin)
                );
                let ready = send.clone();
                serve(
                    snapshot,
                    &ui,
                    recv,
                    send,
                    || {
                        ui.read(|local, cx| history::capture(local.backend.read(cx), cx))?;
                        ui.history.current()
                    },
                    |at| {
                        let mut shots = shots::capture_all(&ui, windows, pressed, at, || {
                            let _ = ready.send(Update::Captured);
                        });
                        // Keep the original incident's default attachment.
                        let subject = front.map(|w| Shot(w.window_id().as_u64()));
                        shots.sort_by_key(|s| Some(s.offer.shot) != subject);
                        shots
                    },
                    |known, shot| shots::retake(&ui, front, known, shot),
                );
            });
        if launch.is_err() {
            let _ = failed.send(Update::Failed);
        }
    });
    Work { commands, updates }
}

/// Shared by the collection callbacks and the idle command loop.
type Camera<'a> = dyn FnMut(&[shots::ShotBody], Option<Shot>) -> Option<(Option<Shot>, Vec<shots::ShotBody>)>
    + 'a;

/// An earlier incident has no current picture until an explicit retake.
fn serve(
    snapshot: Snapshot,
    ui: &ui::Ui,
    recv: mpsc::Receiver<Command>,
    send: Publisher,
    current: impl Fn() -> Option<Option<KnownValues>>,
    first: impl FnOnce(i64) -> Vec<shots::ShotBody>,
    mut retake: impl FnMut(
        &[shots::ShotBody],
        Option<Shot>,
    ) -> Option<(Option<Shot>, Vec<shots::ShotBody>)>,
) {
    use moon_core::problem_report::input::Origin;
    let result = attempt(|| {
        let shots = match snapshot.input.origin {
            Origin::Crash { .. } | Origin::AttachedCrash { .. } | Origin::Frozen { .. } => {
                Vec::new()
            }
            _ => first(snapshot.input.pressed_at),
        };
        let mut draft = Draft::new(recv, send.clone(), shots);
        draft.current = Some(&current);
        let mut cleaner = prepare(snapshot, &mut draft, ui, &mut retake)?;
        draft.run(&mut cleaner, retake)
    });
    if result.flatten().is_none() {
        let _ = send.send(Update::Failed);
    }
}

/// Complete the press once, after releasing every capture guard.
fn prepare(
    mut snapshot: Snapshot,
    draft: &mut Draft<'_>,
    ui: &ui::Ui,
    retake: &mut Camera<'_>,
) -> Option<Cleaner> {
    let names = snapshot
        .input
        .cores
        .iter()
        .filter_map(|core| {
            snapshot
                .known
                .cores
                .iter()
                .find(|(uid, _)| *uid == core.uid)
                .map(|(uid, name)| CoreName {
                    exchange: core.exchange.clone().unwrap_or_default(),
                    uid: *uid,
                    name: name.clone(),
                })
        })
        .collect();
    draft.send.send(Update::Cores(names)).ok()?;
    draft.initial_offers()?;
    snapshot.complete();
    let ids: Vec<_> = snapshot
        .input
        .logs
        .cores
        .iter()
        .filter(|s| s.stream_on)
        .map(|s| s.uid)
        .collect();
    if !ids.is_empty()
        && snapshot.input.logs.until_utc_ms == snapshot.input.pressed_at
        && let Some(tails) = ui.read(move |local, cx| facts::tails(local.backend.read(cx), &ids))
    {
        for (src, tail) in snapshot
            .input
            .logs
            .cores
            .iter_mut()
            .filter(|s| s.stream_on)
            .zip(tails)
        {
            src.memory = tail;
        }
    }
    let values = std::sync::Arc::make_mut(&mut snapshot.known);
    known::include_keys(values, std::mem::take(&mut snapshot.keys))?;
    let _ = attempt(|| known::complete(values, &snapshot.markets));
    if let Some(current) = draft.current
        && let Some(changed) = current()?
    {
        history::include(values, changed);
    }
    let mut cleaner = Cleaner::with_history(values.clone(), ui.history.masks.clone()).ok()?;
    draft.collect(snapshot, &mut cleaner, retake)?;
    Some(cleaner)
}

/// Return a diagnostic block per requested source if the run index itself is unreadable.
fn unavailable(sources: &[Source]) -> Vec<LogBlock> {
    sources
        .iter()
        .map(|&source| LogBlock {
            source,
            state: CoverageState::NotTaken(Reason::ReadError),
            notes: Default::default(),
            records: Vec::new(),
        })
        .collect()
}
