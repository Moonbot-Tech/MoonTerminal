//! The tours: one popup per step beside a real control of the window, «N of M» and Back / Next /
//! Close. The newcomer's tour walks the main window; the Screener window has a short one of its own
//! ([`Tour`]).
//!
//! # Where it starts
//!
//! What is remembered of the tours is `WindowLayout::tour` (`moon_core::config::tour`).
//!
//! The Screener's starts by itself once, the first time its window opens ([`screener_due`]), and is
//! never shown unasked again, however it ended: so it offers no «Don't show again». By hand it starts
//! from the «?» beside the window's settings gear ([`start_screener`]).
//!
//! The newcomer's starts by itself when the connect wizard that opened by itself at startup for a
//! profile that never had a core (`connect_wizard::WizardOrigin::at_startup`) closes, whatever it
//! ended with ([`auto_start`], called from `connect_wizard`), unless the operator ticked «Don't show
//! again». The wizard an established trader opens to add or move a core never starts it, nor does the
//! startup wizard of a profile that removed all its cores. By hand from the «Tour» button of the
//! preset popup (`shell::lite_popup`), from the first step and whatever that flag says ([`start`]).
//!
//! # What a step does
//!
//! The open step HOLDS its control: [`hold_in`] tells `chrome::lite::LiteView` which control the
//! step points at in this window. Hidden controls are skipped before acquiring a hold
//! ([`frame`]): the Lite flash ring blinks for the flash, then stays lit until the step moves on.
//! The frame also records where the control was painted, and the popup — a [`moon_ui::MoonPopover`]
//! in MoonUI Root's overlay slot, anchored to those bounds — stands beside it. A full-window layer
//! under the popup takes every click outside it: Esc, a click outside and «Close» all end the tour.
//!
//! A step whose control did not paint in the first frame after the step opened — a chart strip
//! that is not on screen (the AUTO workspace with its Charts tab behind another), a control with
//! nothing to draw right now — is skipped in the direction the operator was going, never shown
//! pointing at nothing. Presence is read from the paint itself, so no second copy of any
//! renderer's visibility rules lives here. A launcher the window's width folded away is not
//! absent: the step points at the toolbar's overflow button that holds it.
//!
//! # Runtime
//!
//! A step change publishes on `chrome::lite::LiteBus`, so exactly the views that draw Lite controls
//! repaint, and notifies MoonUI's Root, which rebuilds the popup. The flash's 10 Hz repaint is the
//! Lite flash's own chain and stops with it. While a step sits open nothing runs: the popup is
//! rebuilt only when Root renders anyway, and the frame asks for one more frame only when the
//! control's painted bounds changed (a step change, a resize).
//!
//! # Adding a step
//!
//! 1. One entry in the tour's list (`steps`), at the place in the order where it belongs: the target and
//!    two locale keys, `tour.<id>.title` and `tour.<id>.text`.
//! 2. Those two keys in `locales/<lang>/tour.<lang>.yml`, all eight languages (`locales/README.md`).
//! 3. The target: a registry control (`TourTarget::Lite`) needs nothing more, its renderer already
//!    wraps it in `LiteView::mark`. A control outside the registry gets a [`TourTarget`] variant
//!    and its renderer wraps it in `LiteView::mark_target` with that variant, or in [`mark`] where
//!    no `LiteView` is resolved.

mod paint;
mod steps;
mod view;

use std::cell::Cell;
use std::rc::{Rc, Weak};
use std::time::Instant;

use gpui::*;
use moon_core::config::tour::TourCfg;
use moon_ui::Root;

use paint::Painted;
use steps::{Tour, TourStep};

use crate::Backend;
use crate::chrome::lite::{self, LiteControl, LiteKind};
use crate::connect_wizard::WizardOrigin;

/// A control the tour can point at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TourTarget {
    /// A control of the Lite registry, framed through `LiteView::mark`.
    Lite(LiteControl),
    /// The preset selector is pinned beside the workspace mode selector.
    Presets,
    /// The toolbar's stop loss: its switch and its value. Not in the registry: Lite never hides it.
    StopLoss,
    /// A control of the Screener window, framed through [`mark`].
    Screener(ScreenerStop),
}

/// A control of the Screener window its tour points at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScreenerStop {
    /// The tab strip.
    Tabs,
    /// The core selector, first of the coin table's filters.
    Cores,
    /// The Preview and News switches.
    Preview,
    /// The column menu.
    Columns,
    /// The settings gear.
    Settings,
}

impl TourTarget {
    /// The target's bit for the Lite reveal a step starts.
    ///
    /// The reveal is there to drive the flash's repaint, not to blink: the tour's frame blinks on
    /// its own. A toggle's bit arms the repaint of the view that draws it (the chart strip has its
    /// own); a counted strip gets none, because a flashing strip is drawn at its full six buttons
    /// and would widen the toolbar under the popup — it is the Shell's, whose repaint any reveal
    /// arms. A control outside the registry is the Shell's too.
    fn reveal_mask(self) -> u64 {
        match self {
            TourTarget::Lite(control) => match control.kind() {
                LiteKind::Toggle => control.bit(),
                LiteKind::Count { .. } => 0,
            },
            TourTarget::Presets | TourTarget::StopLoss | TourTarget::Screener(_) => 0,
        }
    }
}

/// What a frame needs to know about the open step in its window: read by `LiteView::resolve`.
#[derive(Clone, Debug)]
pub(crate) struct TourHold {
    /// The control the step points at.
    pub target: TourTarget,
    /// When the step opened, for the flash's blink; `None` for a ring that is lit from the start.
    /// The Screener's is: a blink would redraw its whole table ten times a second.
    since: Option<Instant>,
    /// The controls published together by the owning window's last paint.
    painted: Rc<Painted>,
}

/// Which way the operator is walking, for skipping a step that has nothing to point at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dir {
    Forward,
    Back,
}

/// The running tour.
struct Active {
    /// Which tour it is.
    tour: Tour,
    /// Owner of the persisted layout, for «Don't show again».
    backend: Entity<Backend>,
    /// The window the tour runs in.
    window: AnyWindowHandle,
    /// Index into the tour's steps.
    step: usize,
    /// The direction that led to this step.
    dir: Dir,
    /// When this step opened.
    since: Instant,
    /// Where this step's control was painted; a fresh cell per step, so a frame drawn for the
    /// previous step can never answer for this one.
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Recorded only while this tour is running, across the host's actual mounted controls.
    painted: Rc<Painted>,
    /// Whether the presence check of this step is queued already.
    probed: Rc<Cell<bool>>,
    /// Watch on the window's MoonUI Root: a dialog or a sheet empties Root's overlay slot, and the
    /// popup with it, without asking the tour — the watch then drops the hold (see [`open_step`]).
    _root_watch: Option<Subscription>,
}

/// The tour's state: a GPUI global nobody observes — a change is published on `LiteBus`.
#[derive(Default)]
struct TourState {
    /// The running tour, if any.
    active: Option<Active>,
}

impl Global for TourState {}

/// The step the tour holds in `window`, if a tour runs there.
pub(crate) fn hold_in(window: AnyWindowHandle, cx: &App) -> Option<TourHold> {
    let active = cx
        .try_global::<TourState>()?
        .active
        .as_ref()
        .filter(|active| active.window == window)?;
    Some(TourHold {
        target: active.tour.steps().get(active.step)?.target,
        since: (active.tour == Tour::Newcomer).then_some(active.since),
        painted: active.painted.clone(),
    })
}

/// Measure every mounted face for navigation, and frame only the active target.
/// The absolute ring never changes the space the control can occupy.
pub(crate) fn frame(
    hold: &TourHold,
    target: TourTarget,
    el: impl IntoElement,
    cx: &App,
) -> AnyElement {
    let child = if hold.target == target {
        let lit = hold.since.is_none_or(|since| {
            let elapsed = since.elapsed();
            elapsed >= crate::pulse::FLASH || lite::blink_lit(elapsed)
        });
        div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .child(el)
            .child(lite::ring(lit, cx))
            .into_any_element()
    } else {
        el.into_any_element()
    };
    hold.observe(target, child)
}

/// `el` framed when the open step of this window points at `target`, untouched otherwise: what
/// `LiteView::mark_target` is to a renderer that resolves no `LiteView`.
pub(crate) fn mark(
    target: TourTarget,
    el: impl IntoElement,
    window: &Window,
    cx: &App,
) -> AnyElement {
    match hold_in(window.window_handle(), cx) {
        Some(hold) => frame(&hold, target, el, cx),
        None => el.into_any_element(),
    }
}

/// Start the newcomer's tour from its first step in `window`, whatever «Don't show again» says.
pub(crate) fn start(backend: &Entity<Backend>, window: &mut Window, cx: &mut App) {
    open_step(Tour::Newcomer, backend.clone(), 0, Dir::Forward, window, cx);
}

/// Start the Screener's tour from its first step in `window`, the Screener's own, and remember that
/// it has been shown.
pub(crate) fn start_screener(backend: &Entity<Backend>, window: &mut Window, cx: &mut App) {
    remember(backend, cx, |cfg| cfg.screener_seen = true);
    open_step(Tour::Screener, backend.clone(), 0, Dir::Forward, window, cx);
}

/// Whether the Screener's window, just opened, is to start its tour by itself: it has not been shown
/// yet, and no tour is running that it would end.
pub(crate) fn screener_due(backend: &Entity<Backend>, cx: &App) -> bool {
    let running = cx
        .try_global::<TourState>()
        .is_some_and(|state| state.active.is_some());
    let stored = backend.read(cx).layout.tour;
    !running && !stored.is_some_and(|cfg| cfg.screener_seen)
}

/// Change what is remembered of the tours: in the layout at once, written by its next autosave like
/// every other layout setting.
fn remember(backend: &Entity<Backend>, cx: &mut App, change: impl FnOnce(&mut TourCfg)) {
    backend.update(cx, |b, _| {
        let mut cfg = b.layout.tour.unwrap_or_default();
        change(&mut cfg);
        if b.layout.tour != Some(cfg) {
            b.layout.tour = Some(cfg);
            b.layout_dirty = true;
        }
    });
}

/// Start the tour after the connect wizard closed, when [`starts_after_wizard`] says so.
///
/// It runs in the group window the wizard was opened from, else the active group window, else any
/// group window; a terminal with no group window open has nothing to show it in.
///
/// Args:
///     backend: Owner of the persisted layout and the group windows.
///     owner: The window the wizard was opened from, if any.
///     origin: Why the closed wizard had opened.
///     cx: Application context.
pub(crate) fn auto_start(
    backend: Entity<Backend>,
    owner: Option<AnyWindowHandle>,
    origin: WizardOrigin,
    cx: &mut App,
) {
    let (enabled, windows) = {
        let b = backend.read(cx);
        let windows: Vec<AnyWindowHandle> = b
            .group_windows
            .values()
            .map(|handle| (*handle).into())
            .collect();
        (starts_after_wizard(origin, b.layout.tour.as_ref()), windows)
    };
    if !enabled {
        return;
    }
    let Some(handle) = [owner, cx.active_window()]
        .into_iter()
        .flatten()
        .find(|window| windows.contains(window))
        .or_else(|| windows.first().copied())
    else {
        return;
    };
    let _ = handle.update(cx, |_, window, cx| start(&backend, window, cx));
}

/// Whether closing a wizard of `origin` starts the tour: only the wizard that opened by itself at
/// startup, and only while «Don't show again» is not ticked.
fn starts_after_wizard(origin: WizardOrigin, stored: Option<&TourCfg>) -> bool {
    origin == WizardOrigin::Startup && moon_core::config::tour::auto_start(stored)
}

/// Count and navigation use the same placements even while a reveal highlights another control.
fn visible(
    target: TourTarget,
    stored: Option<&crate::backend::bars::BarLayout>,
    painted: Option<&Painted>,
) -> bool {
    if painted.is_some_and(|faces| !faces.contains(target)) {
        return false;
    }
    match target {
        TourTarget::Lite(control) => stored.is_none_or(|rows| rows.shows(control)),
        _ => true,
    }
}

/// One-based progress excludes hidden steps on both sides of the current target.
fn progress(
    steps: &[TourStep],
    step: usize,
    stored: Option<&crate::backend::bars::BarLayout>,
    painted: Option<&Painted>,
) -> (usize, usize) {
    let mut ordinal = 0;
    let mut total = 0;
    for (i, item) in steps.iter().enumerate() {
        if i == step || visible(item.target, stored, painted) {
            total += 1;
            if i <= step {
                ordinal += 1;
            }
        }
    }
    (ordinal, total)
}

/// Resolve the destination before the hold itself can temporarily reveal a hidden control.
fn visible_step(
    steps: &[TourStep],
    mut step: usize,
    mut dir: Dir,
    stored: Option<&crate::backend::bars::BarLayout>,
    painted: Option<&Painted>,
) -> Option<(usize, Dir)> {
    loop {
        if visible(steps.get(step)?.target, stored, painted) {
            return Some((step, dir));
        }
        (step, dir) = skip(step, dir, steps.len())?;
    }
}

/// Open step `step` of `tour`, reached going `dir`: hold its control and show its popup.
fn open_step(
    tour: Tour,
    backend: Entity<Backend>,
    step: usize,
    dir: Dir,
    window: &mut Window,
    cx: &mut App,
) {
    let steps = tour.steps();
    let b = backend.read(cx);
    let stored = b
        .group_windows
        .iter()
        .find(|(_, h)| h.window_id() == window.window_handle().window_id())
        .map(|(group, _)| b.bars(group));
    let painted = cx
        .try_global::<TourState>()
        .and_then(|state| state.active.as_ref())
        .filter(|active| active.tour == tour && active.window == window.window_handle())
        .map(|active| active.painted.as_ref());
    let Some((step, dir)) = visible_step(steps, step, dir, stored.as_deref(), painted) else {
        close(window, cx);
        return;
    };
    let Some(entry) = steps.get(step) else {
        close(window, cx);
        return;
    };
    let handle = window.window_handle();
    let root = window.root::<Root>().flatten();
    // Root notifies on every change of its layers. One that leaves the overlay slot empty while
    // the tour still runs — a dialog opened over it (the quit question), a sheet — took the popup
    // away, so the hold goes too rather than leave a lit ring and a forced-on control behind.
    // Re-checked after the defer: a step opened meanwhile has put a popup back.
    let root_watch = root.as_ref().map(|root| {
        cx.observe(root, |root, cx| {
            if !root.read(cx).has_active_context_menu() {
                cx.defer(move |cx| {
                    if !root.read(cx).has_active_context_menu() {
                        drop_hold(cx);
                    }
                });
            }
        })
    });
    let previous = cx.default_global::<TourState>().active.replace(Active {
        tour,
        backend,
        window: handle,
        step,
        dir,
        since: Instant::now(),
        bounds: Rc::default(),
        painted: Rc::default(),
        probed: Rc::default(),
        _root_watch: root_watch,
    });
    // A tour restarted from another window leaves nothing behind in the first one.
    // Its popup held that window's focus, so the focus is handed back there too (see [`close`]).
    if let Some(previous) = previous.filter(|previous| previous.window != handle) {
        let _ = previous.window.update(cx, |_, window, cx| {
            close_overlay(window, cx);
            window.blur();
        });
    }
    // Publishes the hold on the Lite channel, and drives the blink of the flash.
    lite::start_reveal_mask(entry.target.reveal_mask(), handle, cx);
    if let Some(root) = root {
        root.update(cx, |root, cx| {
            root.open_context_menu(view::overlay, window, cx)
        });
    }
}

/// End the tour: drop the hold, close the popup and let the framed control repaint without it.
pub(crate) fn close(window: &mut Window, cx: &mut App) {
    let was_running = drop_hold(cx);
    close_overlay(window, cx);
    // The popup took the focus when it opened, and removing it from Root's slot skips its own
    // focus hand-back: focus would sit on a handle nothing draws and every hotkey would be dead
    // until a click (the case `shell/render.rs` blurs for). Blurring hands focus to the window.
    if was_running {
        window.blur();
    }
}

/// Forget the running tour and let every view that drew its hold repaint without it.
///
/// Returns:
///     Whether a tour was running.
fn drop_hold(cx: &mut App) -> bool {
    let running = cx
        .try_global::<TourState>()
        .is_some_and(|state| state.active.is_some());
    if running {
        cx.default_global::<TourState>().active = None;
        lite::publish_change(cx);
    }
    running
}

/// Close MoonUI Root's overlay slot in `window`, where the popup lives.
fn close_overlay(window: &mut Window, cx: &mut App) {
    if let Some(root) = window.root::<Root>().flatten() {
        root.update(cx, |root, cx| root.close_context_menu(window, cx));
    }
}

/// «Next» (or «Done» on the last step) and «Back».
fn go(dir: Dir, window: &mut Window, cx: &mut App) {
    let Some((tour, backend, step)) = cx
        .try_global::<TourState>()
        .and_then(|state| state.active.as_ref())
        .map(|active| (active.tour, active.backend.clone(), active.step))
    else {
        return;
    };
    let next = match dir {
        Dir::Forward => step + 1,
        // «Back» is not offered on the first step.
        Dir::Back => match step.checked_sub(1) {
            Some(prev) => prev,
            None => return,
        },
    };
    if next < tour.steps().len() {
        open_step(tour, backend, next, dir, window, cx);
    } else {
        close(window, cx);
    }
}

/// Where the open step's control was painted, and whether to queue its presence check.
struct Shown {
    progress: (usize, usize),
    /// The step itself.
    step: &'static TourStep,
    /// The control's painted bounds; `None` before its first paint.
    bounds: Option<Bounds<Pixels>>,
    /// The step's presence-check flag.
    probed: Rc<Cell<bool>>,
    /// The step's bounds cell, weakly: identifies the step to a check that runs a frame later.
    token: Weak<Cell<Option<Bounds<Pixels>>>>,
    /// Whether «Don't show again» is ticked; `None` for a tour that starts by itself only once.
    disabled: Option<bool>,
}

/// The open step as the popup needs it, or `None` when no tour runs in `window`.
fn shown(window: &Window, cx: &App) -> Option<Shown> {
    let active = cx
        .try_global::<TourState>()?
        .active
        .as_ref()
        .filter(|active| active.window == window.window_handle())?;
    let b = active.backend.read(cx);
    let stored = b
        .group_windows
        .iter()
        .find(|(_, handle)| handle.window_id() == active.window.window_id())
        .map(|(group, _)| b.bars(group));
    Some(Shown {
        progress: progress(
            active.tour.steps(),
            active.step,
            stored.as_deref(),
            Some(&active.painted),
        ),
        step: active.tour.steps().get(active.step)?,
        bounds: active.bounds.get(),
        probed: active.probed.clone(),
        token: Rc::downgrade(&active.bounds),
        disabled: (active.tour == Tour::Newcomer)
            .then(|| !moon_core::config::tour::auto_start(b.layout.tour.as_ref())),
    })
}

/// The presence check, run one frame after the step opened: a control that has not painted by then
/// is not on screen, and its step is skipped in the direction the operator was going.
fn probe(token: Weak<Cell<Option<Bounds<Pixels>>>>, window: &mut Window, cx: &mut App) {
    let Some((tour, backend, step, dir)) = cx
        .try_global::<TourState>()
        .and_then(|state| state.active.as_ref())
        // A step changed or a tour closed since the check was queued: nothing to judge.
        .filter(|active| {
            token
                .upgrade()
                .is_some_and(|t| Rc::ptr_eq(&t, &active.bounds))
        })
        .filter(|active| active.bounds.get().is_none())
        .map(|active| (active.tour, active.backend.clone(), active.step, active.dir))
    else {
        return;
    };
    match skip(step, dir, tour.steps().len()) {
        Some((next, dir)) => open_step(tour, backend, next, dir, window, cx),
        None => close(window, cx),
    }
}

/// The step to show instead of `step`, whose control is absent, walking `dir`.
///
/// Going back past an absent first step turns forward: the operator came from a later step, so
/// walking forward reaches a present one again instead of ending the tour.
///
/// Returns:
///     The next step and the direction it is reached in, or `None` when none is left.
fn skip(step: usize, dir: Dir, len: usize) -> Option<(usize, Dir)> {
    match dir {
        Dir::Forward => (step + 1 < len).then_some((step + 1, Dir::Forward)),
        Dir::Back if step > 0 => Some((step - 1, Dir::Back)),
        Dir::Back => skip(step, Dir::Forward, len),
    }
}

/// «Don't show again» of the newcomer's tour.
fn set_disabled(disabled: bool, window: &mut Window, cx: &mut App) {
    let Some(backend) = cx
        .try_global::<TourState>()
        .and_then(|state| state.active.as_ref())
        .map(|active| active.backend.clone())
    else {
        return;
    };
    remember(&backend, cx, |cfg| cfg.disabled = disabled);
    // The popup reads the flag back; Root rebuilds it, and nothing under it repaints.
    if let Some(root) = window.root::<Root>().flatten() {
        root.update(cx, |_, cx| cx.notify());
    }
}

#[cfg(test)]
pub(crate) mod tests;
