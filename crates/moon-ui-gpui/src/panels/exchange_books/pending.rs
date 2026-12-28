//! A placement is feedback for every reader of that account and market, never a click lock.

use gpui::{App, Context, Global, WeakEntity};
use moon_core::session::{CoreId, CoreStore};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use super::{ExchangeBooksPanel, adapter::OrderTarget};
use crate::Backend;

/// Each entry carries the same timestamp as its columns, including a repeated order.
#[derive(Default)]
pub(super) struct Pending(HashMap<(CoreId, String), (u64, Instant)>);
impl Global for Pending {}

impl Pending {
    /// Update open readers together, after the initiating panel releases its entity lease.
    fn publish(backend: &WeakEntity<Backend>, cx: &mut App) {
        let Some(backend) = backend.upgrade() else {
            return;
        };
        for view in backend.read(cx).book_panels.clone() {
            let _ = view.update(cx, |panel, cx| {
                if panel.sync_pending(backend.read(cx).session.store(), cx) {
                    cx.notify();
                }
            });
        }
    }

    /// Keep a newer mark when the preceding order's timer completes.
    pub(super) fn record(
        backend: WeakEntity<Backend>,
        target: &OrderTarget,
        cx: &mut Context<ExchangeBooksPanel>,
    ) {
        let key = (target.core, target.market.clone());
        let Some(owner) = backend.upgrade() else {
            return;
        };
        let Some(core) = owner.read(cx).session.store().core(target.core) else {
            return;
        };
        let mark = (core.operation_incarnation(), Instant::now());
        cx.default_global::<Self>().0.insert(key.clone(), mark);
        let owner = backend.clone();
        cx.defer(move |app| Self::publish(&owner, app));
        let executor = cx.background_executor().clone();
        cx.spawn(async move |_, cx| {
            executor.timer(Duration::from_secs(2)).await;
            cx.update(|app| {
                let pending = app.default_global::<Self>();
                if pending.0.get(&key) == Some(&mark) {
                    pending.0.remove(&key);
                    Self::publish(&backend, app);
                }
            });
        })
        .detach();
    }
}

impl ExchangeBooksPanel {
    /// A replacement session must never inherit a preceding connection's feedback.
    pub(super) fn sync_pending(&mut self, store: &CoreStore, cx: &App) -> bool {
        let mut changed = false;
        let pending = cx.try_global::<Pending>();
        for column in &mut self.model.columns {
            let core = column.selected.core;
            let queued = pending.and_then(|p| {
                if p.0.is_empty() {
                    return None;
                }
                let mark = p.0.get(&(core, column.market()?.to_owned()))?;
                (store.core(core)?.operation_incarnation() == mark.0).then_some(*mark)
            });
            changed |= column.queued != queued;
            column.queued = queued;
        }
        changed
    }
}
