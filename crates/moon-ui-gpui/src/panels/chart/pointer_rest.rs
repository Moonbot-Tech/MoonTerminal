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
    /// Executor time also follows the deterministic test clock.
    deadline: Option<std::time::Instant>,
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
    /// A retained offscreen pane and a painted draft pane are both outside pointer routing.
    pub(crate) fn accepts_pointer_rest(&self) -> bool {
        self.scene_visible && !self.preview
    }

    /// Count one pointer move over the chart. It runs at the mouse-move rate, so a wait already
    /// running is only told to start over.
    pub(super) fn note_pointer_move(&mut self, cx: &mut Context<Self>) {
        let executor = cx.background_executor().clone();
        let mut deadline = executor.now() + HOVER_DWELL;
        self.pointer_rest.deadline = Some(deadline);
        if self.pointer_rest.wait.is_some() {
            return;
        }
        self.pointer_rest.wait = Some(cx.spawn(async move |this, cx| {
            loop {
                executor
                    .timer(deadline.saturating_duration_since(executor.now()))
                    .await;
                let waiting = this.update(cx, |this, cx| {
                    if let Some(next) = this.pointer_rest.deadline
                        && next > executor.now()
                    {
                        deadline = next;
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
