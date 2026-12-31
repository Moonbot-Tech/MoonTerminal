//! Lifecycle of the one non-modal report window and its retained draft.

use super::{
    model::Press,
    startup::Guard,
    state::{Draft, Outcome, State},
    view::Report,
};
use crate::diagnostics::watchdog;
use crate::window::windowing;
use gpui::*;
use moon_core::problem_report::input::Origin;
use moon_ui::{MoonBackgroundPolicy, Root};
use rust_i18n::t;
use std::{cell::RefCell, rc::Rc, time::Duration};

pub(super) type Session = Rc<RefCell<State>>;

/// Retiring a receipt and handing off a new file list must never interleave.
#[cfg(any(windows, target_os = "macos"))]
static WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A pending open occupies the same slot as a visible window.
#[derive(Default)]
struct Slot {
    session: Option<Session>,
    handle: Option<AnyWindowHandle>,
    opening: bool,
    guard: Option<Rc<Guard>>,
    deadline: Option<std::time::Instant>,
    owner: Option<AnyWindowHandle>,
    receipt: Option<(i64, u64)>,
    retiring: bool,
    issued: u64,
    published: u64,
    probing: Option<u64>,
}
impl Global for Slot {}

impl Slot {
    /// A valid handoff protects its folder even after closing the editor. Older notifications lose.
    fn accept(&mut self, serial: u64, token: i64, number: u64) -> bool {
        if serial <= self.published {
            return false;
        }
        self.published = serial;
        self.receipt = Some((token, number));
        self.retiring = false;
        if let Some(session) = &self.session {
            let state = session.borrow();
            state.draft.pin(Some(number));
            if let Some(old) = &state.previous {
                old.pin(Some(number));
            }
        }
        true
    }

    /// The clipboard may have been republished while the platform was answering.
    fn checked(&mut self, serial: u64, ours: bool) -> bool {
        if self.probing != Some(serial) {
            return false;
        }
        self.probing = None;
        !ours && self.release(serial)
    }

    /// A delayed retirement cannot unpin files published since the press.
    fn release(&mut self, serial: u64) -> bool {
        if self.published != serial {
            return false;
        }
        self.retiring = false;
        if self.receipt.take().is_none() {
            return false;
        }
        if let Some(session) = &self.session {
            let mut state = session.borrow_mut();
            state.draft.lost();
            if let Some(old) = &state.previous {
                old.pin(None);
            }
        }
        true
    }

    /// Drop copied drafts on close. A native close and Escape have identical semantics.
    fn closed(&mut self) {
        Guard::unmount(&mut self.guard);
        self.handle = None;
        self.opening = false;
        self.deadline = None;
        if let Some(session) = &self.session
            && !session.borrow_mut().close()
        {
            self.session = None;
        }
    }
}

/// Size the report at application zoom, leaving room for the initiating window's status bar.
fn place(
    work: Bounds<Pixels>,
    caller: Bounds<Pixels>,
    automatic: bool,
    caller_zoom: f32,
    zoom: f32,
    desired: f32,
) -> Bounds<Pixels> {
    let width = px(620. * zoom).min(work.size.width);
    let floor = if automatic {
        work.bottom()
    } else {
        (caller.bottom() - px(24. * caller_zoom + 8.)).min(work.bottom())
    };
    // The title, prompt, minimum input and fixed action must fit even above a short caller.
    let floor = if floor - work.top() < px(220. * zoom + 6.) {
        work.bottom()
    } else {
        floor
    };
    let height = px(desired.min(700.) * zoom).min((floor - work.top() - px(6.)).max(px(1.)));
    let x = (caller.right() - width - px(8.))
        .max(work.left())
        .min(work.right() - width);
    let origin = if automatic {
        work.center() - point(width / 2., height / 2.)
    } else {
        point(x, floor - height)
    };
    Bounds {
        origin,
        size: size(width, height),
    }
}

/// Keep small clients drawing while the report opens. Prefer the normal
/// anchor on ties and stay above the same status bar on a crowded display.
fn avoid_occlusion(
    work: Bounds<Pixels>,
    preferred: Bounds<Pixels>,
    clients: &[Bounds<Pixels>],
) -> Bounds<Pixels> {
    let mut best = preferred;
    let mut fewest = usize::MAX;
    for y in [preferred.top(), work.top() + px(6.)] {
        for x in [
            preferred.left(),
            work.left(),
            work.right() - preferred.size.width,
        ] {
            let candidate = Bounds {
                origin: point(x, y),
                ..preferred
            };
            let hidden = clients
                .iter()
                .filter(|client| candidate.intersect(client) == **client)
                .count();
            if hidden == 0 {
                return candidate;
            }
            if hidden < fewest {
                best = candidate;
                fewest = hidden;
            }
        }
    }
    best
}

/// Only registered clients are captured, independently of the editor's position.
pub(crate) fn open(press: Press, window: &mut Window, cx: &mut App) {
    open_local(press, None, window, cx);
}

/// Keep private fault details on the window side of the worker boundary.
fn open_local(
    mut press: Press,
    local_fault: Option<front::LocalFault>,
    window: &mut Window,
    cx: &mut App,
) {
    if !cx.has_global::<Slot>() {
        cx.set_global(Slot::default());
    }
    let slot = cx.global::<Slot>();
    let generic = matches!(press.origin, Origin::StatusBar | Origin::Hotkey { .. });
    if generic {
        if let Some(handle) = slot.handle {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
            return;
        }
        if slot.opening {
            return;
        }
    }
    if let Some(session) = &slot.session
        && slot.handle.is_none()
        && !slot.opening
    {
        let mut state = session.borrow_mut();
        while let Some(update) = state.draft.receive() {
            state.draft.update(update);
        }
    }
    let resume = generic
        && slot
            .session
            .as_ref()
            .is_some_and(|s| !s.borrow().draft.failed);
    if generic && !resume {
        front::attach_deal(&mut press, window, cx);
    }
    let automatic = matches!(
        press.origin,
        Origin::Crash { .. } | Origin::Frozen { .. } | Origin::AttachedCrash { .. }
    );
    let start = press.pressed;
    let session = slot.session.clone();
    if resume && let Some(current) = &session {
        current.borrow_mut().resume_words();
    }
    if !resume {
        let at = press.at;
        let frozen = matches!(press.origin, Origin::Frozen { .. });
        let mut draft = Draft::new(
            at,
            local_fault,
            automatic,
            super::work::begin(press.clone(), Some(window.window_handle()), cx),
        );
        draft.source = Some(press);
        draft.frozen = frozen;
        if let Some((_, number)) = cx.global::<Slot>().receipt {
            draft.pin(Some(number));
        }
        if let Some(current) = session {
            current.borrow_mut().replace(draft);
        } else {
            cx.global_mut::<Slot>().session = Some(Rc::new(RefCell::new(State::new(draft))));
        }
    }
    show(
        automatic,
        (!resume).then(|| start + Duration::from_millis(250)),
        window,
        cx,
        watchdog::send_report,
        open_native,
    );
}

/// A first validated capture can end the opening wait before the worker has
/// produced any selectable offers. Keep later updates queued for the editor.
fn ready_to_open(draft: &mut Draft) -> bool {
    while let Some(update) = draft.receive() {
        if matches!(update, super::model::Update::Captured) {
            return true;
        }
        draft.update(update);
    }
    draft.offered || draft.failed
}

/// Keep the same guard lifecycle for a reused editor and a new native window.
fn show(
    automatic: bool,
    deadline: Option<std::time::Instant>,
    window: &mut Window,
    cx: &mut App,
    send: impl Fn(watchdog::ReportAction) + 'static,
    create: impl FnOnce(
        Session,
        Bounds<Pixels>,
        AnyWindowHandle,
        Option<DisplayId>,
        &mut App,
    ) -> Option<AnyWindowHandle>
    + 'static,
) {
    let slot = cx.global_mut::<Slot>();
    // Cancel callbacks from a displaced automatic offer before either window reuse path.
    Guard::unmount(&mut slot.guard);
    if automatic {
        slot.guard = Some(Guard::new(send));
    }
    if let Some(handle) = slot.handle {
        let refreshed = handle.update(cx, |_, window, cx| {
            window.activate_window();
            window.refresh();
            if automatic && let Some(guard) = cx.global::<Slot>().guard.clone() {
                guard.opened(window, cx);
            }
        });
        if automatic && refreshed.is_err() {
            Guard::unmount(&mut cx.global_mut::<Slot>().guard);
        }
        return;
    }
    slot.deadline = deadline;
    slot.owner = Some(window.window_handle());
    if slot.opening {
        return;
    }
    slot.opening = true;
    let Some(session) = slot.session.clone() else {
        return;
    };
    cx.refresh_windows();
    let owner = window.window_handle();
    let caller = window.bounds();
    let display = windowing::window_display_id(window, cx);
    let area = display
        .and_then(|id| cx.find_display(id))
        .map_or(caller, |d| d.visible_bounds());
    let caller_zoom = window.content_zoom();
    cx.spawn(async move |cx| {
        while cx.update(|cx| {
            cx.global::<Slot>()
                .deadline
                .is_some_and(|end| std::time::Instant::now() < end)
        }) {
            if ready_to_open(&mut session.borrow_mut().draft) {
                break;
            }
            cx.background_executor()
                .timer(Duration::from_millis(10))
                .await;
        }
        cx.update(|cx| {
            let zoom = crate::design::window_look::common_zoom(cx);
            let width = (f32::from(area.size.width) / zoom).min(620.);
            let desired = super::view::opening_height(
                &session.borrow(),
                width,
                super::view::Platform::current(),
                cx,
            );
            let bounds = place(
                area,
                caller,
                session.borrow().draft.automatic,
                caller_zoom,
                zoom,
                desired,
            );
            let bounds = if !session.borrow().draft.automatic && !session.borrow().draft.offered {
                let clients = cx
                    .windows()
                    .into_iter()
                    .filter_map(|handle| {
                        handle
                            .update(cx, |_, w, cx| {
                                (windowing::window_display_id(w, cx) == display
                                    && windowing::minimized_state(w) != Some(true))
                                .then(|| w.bounds().intersect(&area))
                            })
                            .ok()
                            .flatten()
                    })
                    .filter(|b| !b.is_empty())
                    .collect::<Vec<_>>();
                avoid_occlusion(area, bounds, &clients)
            } else {
                bounds
            };
            let opened = create(session, bounds, owner, display, cx);
            let slot = cx.global_mut::<Slot>();
            slot.opening = false;
            slot.handle = opened;
            if let Some(handle) = opened {
                if let Some(guard) = slot.guard.clone()
                    && handle
                        .update(cx, |_, window, cx| guard.opened(window, cx))
                        .is_err()
                {
                    Guard::unmount(&mut cx.global_mut::<Slot>().guard);
                }
            } else {
                Guard::unmount(&mut slot.guard);
                log::warn!("problem_report window unavailable");
                cx.refresh_windows();
            }
        });
    })
    .detach();
}

/// Only the native editor needs shell styling and a localized title.
fn open_native(
    session: Session,
    bounds: Bounds<Pixels>,
    owner: AnyWindowHandle,
    display: Option<DisplayId>,
    cx: &mut App,
) -> Option<AnyWindowHandle> {
    let mut opts = windowing::tool_window_options(
        t!("problem_report.title").to_string(),
        WindowBounds::Windowed(bounds),
        None,
        Some(owner),
    );
    opts.display_id = display;
    opts.is_resizable = false;
    // Keep the native surface composited so AppKit need not suspend a covered
    // client's display link. The MoonUI root still paints the full opaque ground.
    #[cfg(target_os = "macos")]
    {
        opts.window_background = WindowBackgroundAppearance::Transparent;
    }
    cx.open_window(opts, move |window, cx| {
        #[cfg(windows)]
        windowing::configure_dwm_window(window);
        windowing::configure_shell_clear_color(window, cx);
        let view = cx.new(|cx| Report::new(session, window, cx));
        cx.new(|cx| {
            windowing::frame(
                Root::new(view, window, cx).background_policy(MoonBackgroundPolicy::Opaque),
            )
        })
    })
    .ok()
    .map(Into::into)
}

/// Coalesce slow ownership probes and only apply the answer to the receipt that was queried.
pub(super) fn check(cx: &mut App) {
    let Some(slot) = cx.try_global::<Slot>() else {
        return;
    };
    let Some((token, _)) = slot.receipt else {
        return;
    };
    let serial = slot.published;
    if slot.probing == Some(serial) {
        return;
    }
    cx.global_mut::<Slot>().probing = Some(serial);
    cx.spawn(async move |cx| {
        let ours = cx
            .background_executor()
            .spawn(async move {
                #[cfg(windows)]
                {
                    super::clipboard::still_ours(token as u32)
                }
                #[cfg(target_os = "macos")]
                {
                    super::clipboard::still_ours(token as isize)
                }
                #[cfg(not(any(windows, target_os = "macos")))]
                {
                    let _ = token;
                    false
                }
            })
            .await;
        cx.update(|cx| {
            let slot = cx.global_mut::<Slot>();
            if slot.checked(serial, ours)
                && let Some(handle) = slot.handle
            {
                let _ = handle.update(cx, |_, window, _| window.refresh());
            }
        });
    })
    .detach();
}

/// Keep the original incident clock and attachment on retry, resetting only collection time.
fn restart(
    previous: &Draft,
    retry: bool,
    from: Option<AnyWindowHandle>,
    begin: impl FnOnce(Press) -> super::model::Work,
) -> Draft {
    let at = moon_core::util::time::now_unix_ms_i64();
    let mut press = if retry { previous.source.clone() } else { None }.unwrap_or_else(|| Press {
        at,
        pressed: std::time::Instant::now(),
        origin: Origin::StatusBar,
        core: None,
        coin: None,
        from,
    });
    press.at = at;
    press.pressed = std::time::Instant::now();
    let local_fault = retry.then(|| previous.local_fault.clone()).flatten();
    let mut draft = Draft::new(
        at,
        local_fault,
        retry && previous.automatic,
        begin(press.clone()),
    );
    draft.frozen = retry && previous.frozen;
    draft.source = Some(press);
    draft
}

/// A draft may already have completed while waiting for the native window.
fn poll_draft(
    session: &Session,
    guard: Option<Rc<Guard>>,
    mut changed: impl FnMut(Option<super::state::Delivery>, &Draft),
) {
    let mut state = session.borrow_mut();
    let d = &mut state.draft;
    while let Some(update) = d.receive() {
        let delivery = d.update(update);
        changed(delivery, d);
    }
    if d.automatic
        && let Some(guard) = guard
        && d.ready()
    {
        guard.complete();
    }
}

/// Publish a whole saved revision off the UI thread, then attach the receipt to that revision.
impl Report {
    /// Retire the last paste while the new preview is checked, saved and handed off.
    pub(super) fn request_copy(&self, cx: &mut Context<Self>) {
        self.session.borrow_mut().draft.request();
        cx.notify();
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(slot) = cx.try_global::<Slot>()
            && !slot.retiring
        {
            // After a restart there is no receipt. Pin the sequence now, before the new
            // writer can run, and require every path to belong to this installation.
            let token = slot
                .receipt
                .map_or_else(super::clipboard::sequence, |(token, _)| token as _);
            let inspect = slot.receipt.is_none();
            let serial = slot.published;
            cx.global_mut::<Slot>().retiring = true;
            cx.spawn(async move |_, cx| {
                let mut pause = Duration::from_millis(50);
                loop {
                    let released = cx
                        .background_executor()
                        .spawn(async move {
                            let _writer = WRITER
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            let reports = inspect.then(moon_core::config::paths::reports_dir);
                            super::clipboard::clear_if_ours(token, reports.as_deref())
                        })
                        .await;
                    if released {
                        cx.update(|cx| {
                            cx.global_mut::<Slot>().release(serial);
                        });
                        break;
                    }
                    // A clipboard manager may outlast the save. Yield the writer lock
                    // between attempts, including after a failed save or window close.
                    cx.background_executor().timer(pause).await;
                    pause = (pause * 2).min(Duration::from_secs(1));
                    if !cx.update(|cx| {
                        let slot = cx.global::<Slot>();
                        slot.retiring && slot.published == serial
                    }) {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    /// A failed collector is never resumed. Retry through a surviving owner or another shell.
    pub(super) fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>, retry: bool) {
        let Some(slot) = cx.try_global::<Slot>() else {
            return;
        };
        let owner = slot.owner;
        let receipt = slot.receipt;
        let from = owner
            .filter(|h| cx.windows().contains(h))
            .or_else(|| front::fallback(cx));
        let fresh = restart(&self.session.borrow().draft, retry, from, |press| {
            super::work::begin(press, from, cx)
        });
        if let Some((_, number)) = receipt {
            fresh.pin(Some(number));
        }
        if retry {
            self.session.borrow_mut().replace(fresh);
            self.request_copy(cx);
        } else {
            Guard::unmount(&mut cx.global_mut::<Slot>().guard);
            *self.session.borrow_mut() = State::new(fresh);
            self.clear_words(window, cx);
        }
        cx.notify();
    }

    /// Poll only while this view is mounted. A retained draft keeps collecting in its channel.
    pub(super) fn watch(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.on_release(|this, cx| {
            this.close_enlargement(cx);
            this.release_images(cx);
            cx.global_mut::<Slot>().closed();
            cx.refresh_windows();
        })
        .detach();
        cx.observe_window_activation(window, |_, _, cx| check(cx))
            .detach();
        cx.spawn_in(window, async move |view, cx| {
            let mut last = std::time::Instant::now();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                if view
                    .update_in(cx, |this, window, cx| {
                        if last.elapsed() >= Duration::from_secs(1) {
                            last = std::time::Instant::now();
                            check(cx);
                        }
                        poll_draft(
                            &this.session,
                            cx.global::<Slot>().guard.clone(),
                            |delivery, d| {
                                if let Some(delivery) = delivery {
                                    Self::publish(delivery, d.work.commands.clone(), window, cx);
                                }
                                cx.notify();
                            },
                        );
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    /// The validity flag is revoked by edits, incident replacement and window closure.
    fn publish(
        delivery: super::state::Delivery,
        commands: std::sync::mpsc::Sender<super::model::Command>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let slot = cx.global_mut::<Slot>();
        slot.issued += 1;
        let serial = slot.issued;
        let super::state::Delivery {
            number,
            valid,
            paths,
        } = delivery;
        #[cfg(windows)]
        let hwnd = windowing::window_hwnd(window);
        #[cfg(not(windows))]
        let _ = window;
        cx.spawn(async move |view, cx| {
            let guard = valid.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    // A revoked writer must not race a newer one between clear and transfer.
                    #[cfg(any(windows, target_os = "macos"))]
                    let _writer = WRITER
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if !guard.load(std::sync::atomic::Ordering::Acquire) {
                        return None;
                    }
                    #[cfg(any(windows, target_os = "macos"))]
                    let refs = paths.iter().map(|p| p.as_path()).collect::<Vec<_>>();
                    #[cfg(windows)]
                    let token = hwnd
                        .ok_or(super::clipboard::CopyError::Failed)
                        .and_then(|h| super::clipboard::copy(h, &refs, &guard))
                        .map(i64::from);
                    #[cfg(target_os = "macos")]
                    let token = super::clipboard::copy(&refs, &guard).map(|n| n as i64);
                    #[cfg(any(windows, target_os = "macos"))]
                    {
                        Some(match token {
                            Ok(token) => (Outcome::Copied, Some(token)),
                            Err(super::clipboard::CopyError::Busy) => (Outcome::Busy, None),
                            Err(super::clipboard::CopyError::Failed) => (Outcome::Refused, None),
                        })
                    }
                    #[cfg(not(any(windows, target_os = "macos")))]
                    {
                        let shown = paths
                            .last()
                            .and_then(|p| p.parent())
                            .is_some_and(|p| super::clipboard::reveal(p).is_ok());
                        Some((
                            if shown {
                                Outcome::Shown
                            } else {
                                Outcome::NoFolder
                            },
                            None::<i64>,
                        ))
                    }
                })
                .await;
            if let Some((outcome, token)) = result {
                if let Some(token) = token {
                    let accepted =
                        cx.update(|cx| cx.global_mut::<Slot>().accept(serial, token, number));
                    if !accepted {
                        return;
                    }
                    let _ = commands.send(super::model::Command::Pinned(Some(number)));
                }
                let _ = view.update(cx, |this, cx| {
                    this.session.borrow_mut().draft.delivered(&valid, outcome);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Folder launch failures leave the report available for retry.
    pub(super) fn reveal(&self, cx: &mut Context<Self>) {
        let Some((number, text)) = self.session.borrow().draft.saved.clone() else {
            return;
        };
        cx.spawn(async move |view, cx| {
            let ok = cx
                .background_executor()
                .spawn(async move {
                    text.parent()
                        .is_some_and(|p| super::clipboard::reveal(p).is_ok())
                })
                .await;
            let _ = view.update(cx, |this, cx| {
                this.session.borrow_mut().draft.revealed(number, ok);
                cx.notify();
            });
        })
        .detach();
    }
}

pub(crate) mod front;
#[cfg(test)]
pub(super) mod tests;
