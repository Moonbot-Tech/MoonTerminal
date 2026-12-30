//! Automatic report handoff. No run-file work belongs on the UI thread.

use super::model::Press;
use crate::{
    Backend,
    diagnostics::watchdog::{self, Report, ReportAction},
    window::windowing,
};
use gpui::{AnyWindowHandle, App, Entity, Window};
use std::{
    cell::Cell,
    rc::Rc,
    sync::mpsc::{Receiver, TryRecvError},
    time::{Duration, Instant},
};

/// A pending suggestion can wait indefinitely. A synced guard cannot wait in the tray.
pub(crate) struct Offers {
    receiver: Option<Receiver<Report>>,
    pending: bool,
}

impl Offers {
    /// Only the instance owner can claim the startup review.
    pub(crate) fn new(primary: bool) -> Self {
        Self {
            receiver: watchdog::reports(primary),
            pending: false,
        }
    }

    /// Group handles are published after GPUI draws their root, including on tray restore.
    pub(crate) fn tick(&mut self, backend: &Entity<Backend>, cx: &mut App) {
        self.poll(
            cx,
            |cx| {
                backend
                    .read(cx)
                    .group_windows
                    .values()
                    .copied()
                    .map(Into::into)
                    .collect()
            },
            windowing::minimized_state,
            watchdog::send_report,
            super::open,
        );
    }

    /// Recheck visibility after the disk round trip. A deferred offer is reissued
    /// by the watchdog only after the release, never by polling an unseen group.
    fn poll(
        &mut self,
        cx: &mut App,
        groups: impl FnOnce(&App) -> Vec<AnyWindowHandle>,
        minimized: impl Fn(&Window) -> Option<bool>,
        send: impl Fn(ReportAction),
        open: impl FnOnce(Press, &mut Window, &mut App),
    ) {
        let Some(receiver) = &self.receiver else {
            return;
        };
        let ready = if self.pending {
            None
        } else {
            match receiver.try_recv() {
                Ok(Report::Pending) => None,
                Ok(Report::Ready(origin)) => Some(origin),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.receiver = None;
                    return;
                }
            }
        };
        let mut handles = groups(cx);
        handles.sort_by_key(|h| h.window_id().as_u64());
        let host = handles.into_iter().find(|h| {
            h.update(cx, |_, window, _| minimized(window) != Some(true))
                .unwrap_or(false)
        });
        self.pending = false;
        match (host, ready) {
            (None, None) => self.pending = true,
            (Some(_), None) => send(ReportAction::Prepare),
            (None, Some(_)) => send(ReportAction::Defer),
            (Some(handle), Some(origin)) => {
                if handle
                    .update(cx, |_, window, cx| {
                        open(
                            Press {
                                at: moon_core::util::now_unix_ms_i64(),
                                pressed: Instant::now(),
                                origin: *origin,
                                core: None,
                                coin: None,
                                from: Some(handle),
                            },
                            window,
                            cx,
                        );
                    })
                    .is_ok()
                {
                    self.receiver = None;
                } else {
                    send(ReportAction::Defer);
                }
            }
        }
    }
}

/// A single automatic window may finish collecting before or after its first paint.
pub(super) struct Guard {
    send: Box<dyn Fn(ReportAction)>,
    painted: Cell<bool>,
    complete: Cell<bool>,
    released: Cell<bool>,
}

impl Guard {
    /// Keep a private sender per opening so tests can observe the real frame callbacks.
    pub(super) fn new(send: impl Fn(ReportAction) + 'static) -> Rc<Self> {
        Rc::new(Self {
            send: Box::new(send),
            painted: Cell::new(false),
            complete: Cell::new(false),
            released: Cell::new(false),
        })
    }

    /// An occluded window can lose all frame callbacks. The app timer is independent
    /// of its display link and never acknowledges an unseen report.
    pub(super) fn opened(self: &Rc<Self>, window: &mut Window, cx: &mut App) {
        let timeout = self.clone();
        cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(Duration::from_secs(30))
                .await;
            if timeout.painted.get() {
                timeout.release();
            } else if !timeout.released.get() {
                // Clear the disk guard but leave the frame callbacks armed.
                (timeout.send)(ReportAction::Timeout);
            }
        })
        .detach();
        let guard = self.clone();
        // GPUI calls these before presenting, so only the second callback proves a draw.
        window.on_next_frame(move |window, _| {
            window.refresh();
            window.on_next_frame(move |_, _| {
                if !guard.released.get() && !guard.painted.replace(true) {
                    (guard.send)(ReportAction::Painted);
                    if guard.complete.get() {
                        guard.release();
                    }
                }
            });
        });
    }

    /// A fast collector cannot clear the guard before the native presentation.
    pub(super) fn complete(&self) {
        self.complete.set(true);
        if self.painted.get() {
            self.release();
        }
    }

    /// A failed platform open has no view, so both failure and close use this path.
    pub(super) fn unmount(slot: &mut Option<Rc<Self>>) {
        if let Some(guard) = slot.take() {
            guard.release();
        }
    }

    /// End the offer and cancel any callbacks queued before a close.
    fn release(&self) {
        if !self.released.replace(true) {
            (self.send)(ReportAction::Release);
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
