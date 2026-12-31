//! A tour counts the same painted faces it can point at. No measurement view or unmounted
//! More entry can report a target, and duplicate placements add just one step.

use super::{TourHold, TourState, TourTarget};
use crate::chrome::controls::ObserveBounds;
use gpui::*;
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

/// GPUI retains element state on replay and releases it on removal or clipping.
#[derive(Clone, Copy, Debug)]
struct Mount {
    target: TourTarget,
    view: EntityId,
    bounds: Bounds<Pixels>,
}

impl Mount {
    /// A replayed face and a fresh one have equal standing. Keep the current host
    /// through a reflow and break ties in reading order, independent of paint order.
    fn priority(&self, held: Option<EntityId>) -> (bool, Pixels, Pixels) {
        (
            held != Some(self.view),
            self.bounds.top(),
            self.bounds.left(),
        )
    }
}

/// The index owns only weak references. A cached dock keeps its own targets alive
/// without forcing an extra window refresh to rediscover them on each clock pulse.
#[derive(Default, Debug)]
pub(super) struct Painted {
    mounts: RefCell<Vec<Weak<Mount>>>,
    pending: Cell<bool>,
    held: Cell<Option<EntityId>>,
    visible: RefCell<Vec<TourTarget>>,
}

impl Painted {
    /// A step can start before its first draw. Until then only the stored layout is known.
    pub(super) fn contains(&self, target: TourTarget) -> bool {
        self.visible.borrow().contains(&target)
    }

    /// Reflow can retire a placement or the entire step. Wake the overlay only
    /// when its anchor geometry or available steps have actually changed.
    fn publish(&self, window: AnyWindowHandle, cx: &mut App) {
        let Some(active) = cx
            .try_global::<TourState>()
            .and_then(|state| state.active.as_ref())
            .filter(|active| {
                active.window == window && std::ptr::eq(active.painted.as_ref(), self)
            })
        else {
            return;
        };
        let Some(step) = active.tour.steps().get(active.step) else {
            return;
        };
        self.pending.set(false);
        let mut mounts = self.mounts.borrow_mut();
        let mut next = Vec::new();
        let held = self.held.get();
        let mut anchor: Option<Mount> = None;
        mounts.retain(|entry| {
            let Some(face) = entry.upgrade() else {
                return false;
            };
            if !next.contains(&face.target) {
                next.push(face.target);
            }
            if face.target == step.target
                && anchor.is_none_or(|current| face.priority(held) < current.priority(held))
            {
                anchor = Some(*face);
            }
            true
        });
        drop(mounts);
        let mut visible = self.visible.borrow_mut();
        let changed =
            visible.len() != next.len() || next.iter().any(|target| !visible.contains(target));
        if changed {
            *visible = next;
        }
        drop(visible);
        self.held.set(anchor.map(|face| face.view));
        let bounds = anchor.map(|face| face.bounds);
        if bounds.is_some() {
            active.probed.set(false);
        }
        if active.bounds.replace(bounds) != bounds || changed {
            let _ = window.update(cx, |_, window, _| window.refresh());
        }
    }
}

/// A mounted face can be fully clipped by a button panel's single-line viewport.
struct Face(Rc<Painted>, TourTarget);

impl ObserveBounds for Face {
    /// Target bounds are in the same window and content zoom as the overlay.
    fn record(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let clip = bounds.intersect(&window.content_mask().bounds);
        if clip.size.width <= px(0.)
            || clip.size.height <= px(0.)
            || cx
                .try_global::<TourState>()
                .and_then(|state| state.active.as_ref())
                .is_none_or(|active| active.window != window.window_handle())
        {
            return;
        }
        // Scope by view as well as target: the same control can occur in two dock panes.
        let view = window.current_view();
        let key = SharedString::from(format!("tour:{:?}:{}", self.1, view.as_u64()));
        let face = Rc::new(Mount {
            target: self.1,
            view,
            bounds: clip,
        });
        self.0.mounts.borrow_mut().push(Rc::downgrade(&face));
        window.with_global_id(key.into(), |id, window| {
            window.with_element_state(id, |_, _| ((), face));
        });
        if !self.0.pending.replace(true) {
            let painted = self.0.clone();
            let handle = window.window_handle();
            cx.defer(move |cx| painted.publish(handle, cx));
        }
    }
}

impl TourHold {
    /// Preserve the underlying layout even on hosts that have several possible forms.
    pub(super) fn observe(&self, target: TourTarget, body: AnyElement) -> AnyElement {
        Face(self.painted.clone(), target).track(body)
    }
}
