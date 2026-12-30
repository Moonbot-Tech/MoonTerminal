//! The close that quits the whole terminal, and the question asked before it (#1170).
//!
//! The main window's cross sits in the same corner as a chart window's, and the taskbar cannot
//! tell the two apart, so the click that quits the terminal is the one aimed at a chart. With
//! `AppConfig::confirm_quit` on, that close asks first; with it off — the default — it closes at
//! once. A core on this computer is a service that lives on without the terminal
//! (`backend::local_core`): the close neither stops it nor asks about what it holds.
//!
//! When such a core is up and the tray icon is shown, the close quits nothing: the terminal goes
//! into the tray (`window::tray`) until the tray's "Quit", which comes back to [`quit`].
//!
//! The hook is the window's `on_window_should_close`, which every user close of a main window
//! already passes through: on Windows the frame's cross (a `window_control_area` hit-test the
//! platform turns into `WM_CLOSE`), Alt+F4, the system menu and the taskbar; on Linux MoonUI's
//! client-drawn cross (`Window::request_close`) and the native close message; on macOS the red
//! traffic light (`windowShouldClose:`). A programmatic `remove_window` — group windows closed by
//! a Settings rebuild, detached charts dying with their owner, the quit itself — never reaches it.
//!
//! Not asked, deliberately: a main window that is not the last one (closing it does not quit),
//! a chart window's cross (it returns the tab), the minimize dash, and an application quit that
//! closes no main window — macOS Dock "Quit" or logout reach AppKit's `terminate:`, which the
//! MoonUI fork gives the application no veto over. The core's own «Спрашивать при выходе» expert
//! checkbox is MoonBot's and is not read here.

use gpui::*;
use moon_ui::{MoonButton, MoonButtonVariant, MoonWindowExt as _, h_flex};
use rust_i18n::t;

use crate::{Backend, design};

/// Give the simulated pointer the rendered hit area regardless of language or zoom.
fn answer(id: &'static str, configure: impl FnOnce(MoonButton) -> MoonButton) -> impl IntoElement {
    let button = configure(MoonButton::new(id));
    #[cfg(test)]
    let button = h_flex().debug_selector(|| id.into()).child(button);
    button.into_any_element()
}

/// The one dialog id, so a second close request while the question is up replaces it.
const DIALOG_ID: &str = "quit-confirm";

/// Close the terminal for a button that says so: into the tray when a core on this computer runs on
/// there (`window::tray`), or else quit it as [`quit`] does.
#[cfg(windows)]
pub(crate) fn close(backend: Entity<Backend>, app: &mut App) {
    if !defer_terminal_close(&backend, app) {
        finish_terminal_close(&backend, app);
    }
}

/// Transfer a pending close to Settings if it has a draft to settle.
fn defer_terminal_close(backend: &Entity<Backend>, app: &mut App) -> bool {
    let current = backend.clone();
    crate::settings::defer_exit(backend, app, None, move |app| {
        finish_terminal_close(&current, app)
    })
}

/// Save can replace every group window and change the tray policy. Complete
/// the requested terminal action against the current backend, not a retired handle.
fn finish_terminal_close(backend: &Entity<Backend>, app: &mut App) {
    if crate::window::tray::takes_over(backend, app) {
        crate::window::tray::hide(backend, app);
    } else {
        app.quit();
    }
}

/// An explicit Quit skips the general confirmation but still protects a Settings draft.
pub(crate) fn quit(backend: &Entity<Backend>, app: &mut App) {
    if !crate::settings::defer_exit(backend, app, None, |app| app.quit()) {
        app.quit();
    }
}

/// What a main window's close request does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloseRequest {
    /// Let the window close now; whatever followed that close before still follows it.
    Close,
    /// Keep the window and ask whether to quit the terminal.
    Ask,
}

/// Decide a main window's close request.
///
/// Asks only when every condition holds: there is something to ask about, the application is not
/// already quitting (its own teardown must never stop on a dialog), and the close would quit the
/// terminal because no other main window is left. The dialog's Close answers with
/// `remove_window`, which does not consult this policy again, so no "already confirmed" state is
/// needed.
///
/// Args:
///     ask: The saved `confirm_quit` setting is on.
///     quitting: Whether `on_app_quit` already runs.
///     quits_terminal: Whether closing this window removes the last main window.
///
/// Returns:
///     `Ask` when the close must wait for the user's answer, `Close` otherwise.
pub(crate) fn decide(ask: bool, quitting: bool, quits_terminal: bool) -> CloseRequest {
    if ask && !quitting && quits_terminal {
        CloseRequest::Ask
    } else {
        CloseRequest::Close
    }
}

/// Whether closing `closing` would leave no main window, the condition under which the
/// `on_window_closed` handler in `startup/boot.rs` quits the terminal.
///
/// Mirrors `Backend::close_group_window`: the closed window must be a registered main window, and
/// the registry must be empty once it is gone. An unregistered window does not quit on close, so it
/// is not asked about either.
///
/// Generic over the id so the rule is testable without a live window registry.
///
/// Args:
///     registered: Ids of every registered main window.
///     closing: Id of the window whose close is requested.
///
/// Returns:
///     `true` when `closing` is registered and no other main window is.
fn closes_last_main_window<T: PartialEq>(
    registered: impl IntoIterator<Item = T>,
    closing: T,
) -> bool {
    let mut found = false;
    for id in registered {
        if id == closing {
            found = true;
        } else {
            return false;
        }
    }
    found
}

/// Install the quit question on a newly opened main window.
///
/// The setting is read from the SAVED config at the moment of the close, so ticking the box in
/// Settings takes effect on Save, and an unsaved tick changes nothing.
///
/// Args:
///     window: The main window being created.
///     backend: Shared state holding the saved config and the main-window registry.
///     cx: Application context the policy is registered with.
pub(crate) fn install(window: &mut Window, backend: Entity<Backend>, cx: &App) {
    let approved = std::rc::Rc::new(std::cell::Cell::new(false));
    window.on_window_should_close(cx, move |window, app| {
        let closing = window.window_handle().window_id();
        let b = backend.read(app);
        // A core may stop while a close confirmation is open. The tray
        // decision only holds when the original close resumes.
        if !approved.replace(false)
            && !b.quitting
            && b.core_moves.in_progress()
            && closes_last_main_window(b.group_windows.values().map(|h| h.window_id()), closing)
        {
            let approved = approved.clone();
            warn_move(window, app, move |window, cx| {
                approved.set(true);
                window.request_close(cx);
            });
            return false;
        }
        let last =
            closes_last_main_window(b.group_windows.values().map(|h| h.window_id()), closing);
        let tray = last && !b.quitting && crate::window::tray::takes_over(&backend, app);
        match decide(b.config.confirm_quit && !tray, b.quitting, last) {
            CloseRequest::Ask => {
                ask(window, app, backend.clone());
                false
            }
            CloseRequest::Close if b.quitting => true,
            CloseRequest::Close if last => {
                if defer_terminal_close(&backend, app) {
                    return false;
                }
                if tray {
                    crate::window::tray::hide(&backend, app);
                }
                true
            }
            CloseRequest::Close => {
                let handle = window.window_handle();
                !crate::settings::defer_exit(&backend, app, Some(closing), move |app| {
                    let _ = handle.update(app, |_, window, _| window.remove_window());
                })
            }
        }
    });
}

/// Ask whether to quit the terminal. Stay — or closing the dialog any other way — leaves
/// everything as it was; Close removes the window, and its removal reaches the same
/// `on_window_closed` handler in `startup/boot.rs` an unasked close does, so the quit and the layout
/// written on the way out are exactly as before.
///
/// The window is activated first: a close from the taskbar can arrive while it is minimized or
/// behind other windows, and a question nobody can see reads as a cross that does nothing.
fn ask(window: &mut Window, app: &mut App, backend: Entity<Backend>) {
    window.activate_window();
    let title = t!("shell.quit_confirm.title").to_string();
    let body = t!("shell.quit_confirm.body").to_string();
    window.open_unique_moon_dialog(DIALOG_ID, app, move |dialog, _, cx| {
        let body = body.clone();
        let backend = backend.clone();
        crate::panels::order_dialog_chrome(dialog, 420.0, title.clone(), cx)
            // Scaled with the UI zoom, like the text inside it.
            .w(design::ui_px(cx, 420.0))
            .content(move |content, _, _| content.child(div().w_full().child(body.clone())))
            .footer(
                h_flex()
                    .w_full()
                    .gap(design::ui_px(cx, 8.0))
                    .justify_end()
                    .child(answer("quit-confirm-stay", |button| {
                        button
                            .outline()
                            .label(t!("shell.quit_confirm.stay").to_string())
                            .on_click(|_, window, cx| window.close_dialog(cx))
                    }))
                    .child(answer("quit-confirm-quit", |button| {
                        button
                            .variant(MoonButtonVariant::Danger)
                            .label(t!("shell.quit_confirm.quit").to_string())
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                if !defer_terminal_close(&backend, cx) {
                                    window.remove_window();
                                }
                            })
                    })),
            )
    });
}

/// Closing the wizard alone is harmless. Exiting the process abandons its worker.
pub(crate) fn warn_move(
    window: &mut Window,
    app: &mut App,
    after: impl Fn(&mut Window, &mut App) + 'static,
) {
    window.activate_window();
    crate::settings::confirm_danger(
        window,
        app,
        t!("connect_wizard.move.running_title").to_string(),
        t!("core_move.interrupt").to_string(),
        t!("core_move.confirm").to_string(),
        std::rc::Rc::new(after),
    );
}

/// A tray action may come from a terminal with no visible group.
pub(crate) fn warn_from_tray(
    backend: &Entity<Backend>,
    app: &mut App,
    after: impl Fn(&Entity<Backend>, &mut App) + 'static,
) {
    crate::window::tray::show(backend, app);
    let Some(main) = backend.read(app).group_windows.values().next().copied() else {
        return;
    };
    let backend = backend.clone();
    let _ = AnyWindowHandle::from(main).update(app, move |_, window, app| {
        warn_move(window, app, move |_, app| after(&backend, app))
    });
}

#[cfg(test)]
mod tests;
