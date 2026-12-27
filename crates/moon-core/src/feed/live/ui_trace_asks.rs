//! Keep window requests separate from background work on the same paced queue.

use std::collections::HashSet;

use super::trace_backfill::TracePacer;
use crate::feed::{FeedMsg, FeedTx, ReportTracesOutcome};

pub(super) struct UiTraceAsks<'a> {
    pub(super) pacer: TracePacer,
    pending: HashSet<i64>,
    tx: &'a FeedTx,
}

impl<'a> UiTraceAsks<'a> {
    pub(super) fn new(tx: &'a FeedTx) -> Self {
        Self {
            pacer: TracePacer::default(),
            pending: HashSet::new(),
            tx,
        }
    }

    pub(super) fn ask(&mut self, uid: i64) {
        self.pending.insert(uid);
        if let Some(dropped) = self.pacer.push_front(uid) {
            self.reject(dropped);
        }
    }

    pub(super) fn answered(&mut self, uid: i64, outcome: ReportTracesOutcome) {
        let ok = matches!(outcome, ReportTracesOutcome::Ready(_));
        for dropped in self.pacer.answered(uid, ok) {
            self.reject(dropped);
        }
        if self.pending.remove(&uid) {
            let _ = self.tx.send(FeedMsg::ReportTraces {
                report_uid: uid,
                outcome,
            });
        }
    }

    fn reject(&mut self, uid: i64) {
        if self.pending.remove(&uid) {
            self.failed(uid);
        }
    }

    fn failed(&self, report_uid: i64) {
        let _ = self.tx.send(FeedMsg::ReportTraces {
            report_uid,
            outcome: ReportTracesOutcome::Failed("trace request interrupted".into()),
        });
    }
}

impl Drop for UiTraceAsks<'_> {
    fn drop(&mut self) {
        for uid in std::mem::take(&mut self.pending) {
            self.failed(uid);
        }
    }
}

#[cfg(test)]
mod tests;
