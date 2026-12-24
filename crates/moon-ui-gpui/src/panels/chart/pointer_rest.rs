//! Tells the owner of a chart tab that the pointer has come to rest on this chart.
//!
//! The Exchange books panel follows the chart the trader stopped on. A hand travelling to that
//! panel crosses other charts without stopping, so only a pause counts. Nothing here repaints.

use gpui::{Context, EntityId, EventEmitter, Task};

use super::ChartPanel;
use crate::Backend;
use crate::controls::HOVER_DWELL;

/// The pointer has rested on this chart panel.
pub(crate) struct ChartRested(pub(crate) EntityId);

impl EventEmitter<ChartRested> for Backend {}

/// Watches for one pause of the pointer over one chart.
#[derive(Default)]
pub(super) struct PointerRest {
    /// The pointer moved since the running wait began.
    moved: bool,
    /// The running wait; dropping it cancels the rest.
    wait: Option<Task<()>>,
}

impl PointerRest {
    /// The pointer left the chart.
    pub(super) fn cancel(&mut self) {
        *self = Self::default();
    }
}

impl ChartPanel {
    /// Count one pointer move over the chart. It runs at the mouse-move rate, so a wait already
    /// running is only told to start over.
    pub(super) fn note_pointer_move(&mut self, cx: &mut Context<Self>) {
        self.pointer_rest.moved = true;
        if self.pointer_rest.wait.is_some() {
            return;
        }
        let executor = cx.background_executor().clone();
        self.pointer_rest.wait = Some(cx.spawn(async move |this, cx| {
            loop {
                executor.timer(HOVER_DWELL).await;
                let waiting = this.update(cx, |this, cx| {
                    if std::mem::take(&mut this.pointer_rest.moved) {
                        return true;
                    }
                    this.pointer_rest.wait = None;
                    let chart = cx.entity_id();
                    this.backend
                        .update(cx, |_, bcx| bcx.emit(ChartRested(chart)));
                    false
                });
                if !matches!(waiting, Ok(true)) {
                    return;
                }
            }
        }));
    }
}
