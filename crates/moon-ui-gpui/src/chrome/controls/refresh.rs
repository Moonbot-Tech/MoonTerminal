//! Trade selections wake a cached host immediately. Quotes share a four-per-second gate
//! with a final retry when a burst stops between samples.

use super::{ControlHost, Facts, RowControls};
use crate::{
    Backend,
    chart_tabs::active::ActiveChartChanged,
    chrome::lite::LiteView,
    panels::{RenderGate, instance::PanelSubscription as _},
};
use gpui::{App, Context, Entity};
use moon_core::config::presets::sections::bars::Item;

/// Keep placement identity as well as facts, since two identical controls may swap positions.
#[derive(Default)]
pub(crate) struct Inputs {
    empty: bool,
    faces: Vec<(Item, Facts)>,
    incomplete: bool,
    /// A preview owns its row links. A live row always consults the current installation.
    draft: Option<LiteView>,
}

impl Inputs {
    /// An empty row paints a placeholder. Hidden controls still occupy a non-empty row.
    pub(crate) fn new(empty: bool) -> Self {
        Self {
            empty,
            ..Default::default()
        }
    }

    /// Keep a draft link source across ticks, without retaining live placements through a move.
    pub(crate) fn for_chart(rows: &LiteView) -> Self {
        Self {
            draft: rows.editor.is_some().then(|| rows.clone()),
            ..Self::default()
        }
    }

    /// Omit hidden controls and placeholders. A visible face without facts declines replay.
    pub(crate) fn record(&mut self, item: &Item, facts: Option<Facts>, visible: bool) {
        match facts {
            Some(Facts::Hidden(_)) => {}
            Some(facts) => self.faces.push((item.clone(), facts)),
            None => self.incomplete |= visible,
        }
    }

    /// Compare in place on the hot path. The row can hold controls hidden in this window or
    /// not yet supported by a painter. A painted face without a snapshot cannot be replayed.
    pub(crate) fn unchanged<'a>(
        &self,
        empty: bool,
        placements: impl Iterator<Item = (&'a Item, ControlHost<'a>)>,
        backend: &Entity<Backend>,
        cx: &App,
    ) -> bool {
        if self.incomplete || self.empty != empty {
            return false;
        }
        let mut previous = self.faces.iter();
        let visitors = self
            .draft
            .as_ref()
            .map(RowControls::for_rows)
            .unwrap_or_default();
        for (item, host) in placements {
            let Some(facts) = visitors.facts(item.key(), &host, backend, cx) else {
                continue;
            };
            if matches!(facts, Facts::Hidden(_)) {
                continue;
            }
            if !previous
                .next()
                .is_some_and(|(old, saved)| old == item && saved == &facts)
            {
                return false;
            }
        }
        previous.next().is_none()
    }
}

/// One timer per mounted row. Hiding or repainting cancels any obsolete retry.
#[derive(Default)]
pub(crate) struct Refresh {
    pub(crate) gate: RenderGate,
    pub(crate) painted: Option<Inputs>,
    /// Only rows with trading faces or command buttons can show a changed selection.
    order_size_rev: Option<u64>,
    retry: Option<gpui::Task<()>>,
}

impl Refresh {
    /// A pointer rest in a different window can change a command without a backend
    /// notification. Compare only mounted buttons of that group, through the same gate.
    pub(crate) fn observe<T: 'static>(
        backend: &Entity<Backend>,
        cx: &mut Context<T>,
        mounted: fn(&T) -> (&str, &Self),
        tick: fn(&mut T, &mut Context<T>),
    ) {
        cx.observe(backend, move |this, _, cx| tick(this, cx))
            .until_release(cx);
        cx.subscribe(backend, move |this, _, event: &ActiveChartChanged, cx| {
            let (group, refresh) = mounted(this);
            if event.0 == group
                && refresh.painted.as_ref().is_some_and(|inputs| {
                    inputs
                        .faces
                        .iter()
                        .any(|(_, facts)| matches!(facts, Facts::Button(_) | Facts::Chart(_)))
                })
            {
                tick(this, cx);
            }
        })
        .until_release(cx);
    }

    /// Capture the revision alongside the paint so an unrelated redraw cannot turn
    /// the next ordinary quote into an immediate selection refresh.
    pub(crate) fn record_paint(&mut self, inputs: Option<Inputs>, revision: u64) {
        self.retry = None;
        self.order_size_rev = inputs.as_ref().and_then(|row| {
            row.faces
                .iter()
                .any(|(_, face)| matches!(face, Facts::Trading(_) | Facts::Button(_)))
                .then_some(revision)
        });
        self.painted = inputs;
    }

    /// Drop any pending update when the host is hidden or loses its owner.
    pub(crate) fn clear(&mut self) {
        self.painted = None;
        self.retry = None;
    }

    /// Test only the revision and the clock before looking up chart, order or command state.
    /// Consume each change once even if the new selection belongs to a different group.
    pub(crate) fn ready<T: 'static>(
        &mut self,
        revision: u64,
        tick: fn(&mut T, &mut Context<T>),
        cx: &mut Context<T>,
    ) -> bool {
        if self.painted.is_none() || !self.gate.is_active() {
            self.retry = None;
            return false;
        }
        let changed = self
            .order_size_rev
            .as_mut()
            .is_some_and(|last| std::mem::replace(last, revision) != revision);
        let Some(wait) = self
            .gate
            .wait_for_change(cx.background_executor().now())
            .filter(|_| !changed)
        else {
            self.retry = None;
            return true;
        };
        if self.retry.is_none() {
            let timer = cx.background_executor().timer(wait);
            self.retry = Some(cx.spawn(async move |host, cx| {
                timer.await;
                let _ = host.update(cx, tick);
            }));
        }
        false
    }
}
