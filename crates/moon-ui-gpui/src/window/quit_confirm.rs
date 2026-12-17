//! The close that quits the whole terminal: the question asked before it (#1170), and the stop of
//! the cores on this computer that stop with the terminal (`backend::local_core`).
//!
//! The main window's cross sits in the same corner as a chart window's, and the taskbar cannot
//! tell the two apart, so the click that quits the terminal is the one aimed at a chart. With
//! `AppConfig::confirm_quit` on, that close asks first; with it off — the default — a
//! terminal with no core on this computer closes at once.
//!
//! Only the cores that stop with the terminal are stopped; one that starts with the computer, the
//! default, is left running, and the question, when there is one, says so in a line. An open
//! position on a core that stops is asked about whatever the setting says, in the same one
//! question, and so is a running core the terminal is not connected to: what that one holds is not
//! known. While they stop, the window stays and says so: the terminal still holds its folder, so a
//! second launch brings this window up instead of starting beside it. A core that does not stop is
//! told to the user and goes on running.
//!
//! When a core that lives without the terminal is up and the tray icon is shown, the close quits
//! nothing: the terminal goes into the tray (`window::tray`), and none of the above happens until
//! the tray's "Quit", which comes back to [`quit`].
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
use moon_ui::{MoonButton, MoonButtonVariant, MoonSpinner, MoonWindowExt as _, h_flex};
use rust_i18n::t;

use crate::backend::local_core::{AtStake, stop_all};
use crate::settings::connections::coins_text;
use crate::{Backend, design};

/// The one dialog id, so a second close request while the question is up replaces it.
const DIALOG_ID: &str = "quit-confirm";

/// How the terminal goes once nothing holds it: the last main window is removed, or the application
/// quits.
type Leave = fn(&mut Window, &mut App);

/// Remove the main window being closed; the `on_window_closed` handler in `startup/boot.rs` quits.
fn remove_window(window: &mut Window, _: &mut App) {
    window.remove_window();
}

/// Close the terminal for a button that says so: into the tray when a core on this computer runs on
/// there (`window::tray`), or else quit it as [`quit`] does.
#[cfg(windows)]
pub(crate) fn close(backend: Entity<Backend>, app: &mut App) {
    if crate::window::tray::takes_over(&backend, app) {
        crate::window::tray::hide(&backend, app);
    } else {
        quit(backend, app);
    }
}

/// Quit for a button that closes the terminal by what it says, the tray's "Quit" among them. Only
/// what the cores on this computer hold is asked about. It is done in a main window: the one the
/// button is in may go before the cores have stopped. With no main window open nothing can be
/// asked, and the terminal quits at once.
pub(crate) fn quit(backend: Entity<Backend>, app: &mut App) {
    // The terminal is being closed already, or asks about a core that did not stop.
    if backend.read(app).local_cores.leaving() {
        return;
    }
    let leave: Leave = |_, app| app.quit();
    let main = backend.read(app).group_windows.values().next().copied();
    let shown = main.map(|main| {
        // Through the window, not its root view: the question opens a dialog on that root, which
        // must not be leased already.
        AnyWindowHandle::from(main).update(app, |_, window, app| {
            let at_stake = backend.read(app).local_cores_at_stake();
            if at_stake.is_empty() {
                stop_then(window, backend.clone(), leave, app);
            } else {
                ask(window, backend.clone(), at_stake, leave, app);
            }
        })
    });
    if !matches!(shown, Some(Ok(()))) {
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
///     ask: The saved `confirm_quit` setting is on, or a core on this computer holds a position or
///         may hold one.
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
    window.on_window_should_close(cx, move |window, app| {
        let closing = window.window_handle().window_id();
        let b = backend.read(app);
        if b.local_cores.leaving() && !b.quitting {
            return false;
        }
        let last =
            closes_last_main_window(b.group_windows.values().map(|h| h.window_id()), closing);
        // A core here runs on: the terminal goes into the tray instead, and nothing is asked or
        // stopped, since it does not quit. This window closes by itself; the rest go with it.
        if last && !b.quitting && crate::window::tray::takes_over(&backend, app) {
            crate::window::tray::hide(&backend, app);
            return true;
        }
        let b = backend.read(app);
        let at_stake = if last && !b.quitting {
            b.local_cores_at_stake()
        } else {
            AtStake::default()
        };
        let about = b.config.confirm_quit || !at_stake.is_empty();
        match decide(about, b.quitting, last) {
            CloseRequest::Close if last && !b.quitting && b.local_cores_any() => {
                stop_then(window, backend.clone(), remove_window, app);
                false
            }
            CloseRequest::Close => true,
            CloseRequest::Ask => {
                ask(window, backend.clone(), at_stake, remove_window, app);
                false
            }
        }
    });
}

/// Stop the cores on this computer, then `leave`. The window stays meanwhile and says what it waits
/// for; a core that does not stop is told there, and the user decides.
fn stop_then(window: &mut Window, backend: Entity<Backend>, leave: Leave, app: &mut App) {
    if !backend.read(app).local_cores_any() {
        leave(window, app);
        return;
    }
    window.activate_window();
    show_stopping(window, app);
    let handle = window.window_handle();
    app.spawn(async move |cx| {
        let running = stop_all(&backend, cx).await;
        let shown = handle.update(cx, |_, window, app| {
            window.close_dialog(app);
            if running.is_empty() {
                leave(window, app);
            } else {
                tell_running(window, backend, running, leave, app);
            }
        });
        // The window went away with its owner; nobody is left to ask.
        if shown.is_err() {
            cx.update(|app| app.quit());
        }
    })
    .detach();
}

/// Say that the cores on this computer are being stopped.
fn show_stopping(window: &mut Window, app: &mut App) {
    window.open_unique_moon_dialog(DIALOG_ID, app, |dialog, _, cx| {
        crate::panels::order_dialog_chrome(
            dialog,
            420.0,
            t!("local_core.quit.stopping").to_string(),
            cx,
        )
        .w(design::ui_px(cx, 420.0))
        // Nothing to answer: it goes away by itself. Enter closes a dialog whatever it is asked, and
        // the window would then wait for no visible reason.
        .close_button(false)
        .overlay_closable(false)
        .on_cancel(|_, _, _| false)
        .on_close(|_, window, app| show_stopping(window, app))
        .content(|content, _, cx| {
            content.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(design::ui_px(cx, 8.0))
                    .child(MoonSpinner::new())
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(t!("local_core.quit.stopping_note").to_string()),
                    ),
            )
        })
    });
}

/// Say which cores did not stop and why, and let the user stay or close the terminal over them.
fn tell_running(
    window: &mut Window,
    backend: Entity<Backend>,
    running: Vec<String>,
    leave: Leave,
    app: &mut App,
) {
    let body = format!(
        "{}\n\n{}",
        running.join("\n"),
        t!("local_core.quit.goes_on")
    );
    question(
        window,
        t!("local_core.failed.stop").to_string(),
        body,
        {
            let backend = backend.clone();
            move |_, app| backend.update(app, |b, cx| b.local_cores_stay(cx))
        },
        leave,
        app,
    );
}

/// Ask whether to quit the terminal. Stay — or closing the dialog any other way — leaves
/// everything as it was; Close removes the window, and its removal reaches the same
/// `on_window_closed` handler an unasked close does, so the quit and the layout written on the way
/// out are exactly as before.
///
/// What it says follows what there is to lose: positions on the cores of this computer, known or
/// not, such a core alone, or neither.
///
/// The window is activated first: a close from the taskbar can arrive while it is minimized or
/// behind other windows, and a question nobody can see reads as a cross that does nothing.
///
/// Args:
///     window: The main window whose close is on hold, or the one the user quits from.
///     backend: Shared state holding the cores.
///     at_stake: What those cores hold.
///     leave: How the terminal goes after Close.
///     app: Application context.
fn ask(
    window: &mut Window,
    backend: Entity<Backend>,
    at_stake: AtStake,
    leave: Leave,
    app: &mut App,
) {
    let mut body = Vec::new();
    if !at_stake.coins.is_empty() {
        let (n, coins) = (at_stake.coins.len(), coins_text(&at_stake.coins));
        body.push(t!("local_core.quit.positions", n = n, coins = coins));
    }
    if !at_stake.unseen.is_empty() {
        let names = at_stake.unseen.join(", ");
        body.push(t!("local_core.quit.unseen", names = names));
    }
    if body.is_empty() {
        body.push(if backend.read(app).local_cores_any() {
            t!("local_core.quit.body")
        } else {
            t!("shell.quit_confirm.body")
        });
    }
    // The cores that start with the computer are left running, and the question says so.
    let living = backend.read(app).local_cores_living_on();
    if !living.is_empty() {
        body.push(t!("local_core.quit.lives_on", names = living.join(", ")));
    }
    question(
        window,
        t!("shell.quit_confirm.title").to_string(),
        body.join("\n\n"),
        |_, _| {},
        move |window, app| stop_then(window, backend.clone(), leave, app),
        app,
    );
}

/// A question with the two answers of this close: `stay`, or `close` the terminal. Dismissed any
/// other way it counts as stay.
fn question(
    window: &mut Window,
    title: String,
    body: String,
    stay: impl Fn(&mut Window, &mut App) + 'static,
    close: impl Fn(&mut Window, &mut App) + 'static,
    app: &mut App,
) {
    window.activate_window();
    let (stay, close) = (std::rc::Rc::new(stay), std::rc::Rc::new(close));
    window.open_unique_moon_dialog(DIALOG_ID, app, move |dialog, _, cx| {
        let (body, close) = (body.clone(), close.clone());
        let (stay, dismissed) = (stay.clone(), stay.clone());
        crate::panels::order_dialog_chrome(dialog, 420.0, title.clone(), cx)
            // Every way out but the two buttons comes through here, Enter among them.
            .on_close(move |_, window, app| dismissed(window, app))
            // Scaled with the UI zoom, like the text inside it.
            .w(design::ui_px(cx, 420.0))
            .content(move |content, _, _| content.child(div().w_full().child(body.clone())))
            .footer(
                h_flex()
                    .w_full()
                    .gap(design::ui_px(cx, 8.0))
                    .justify_end()
                    .child(
                        MoonButton::new("quit-confirm-stay")
                            .outline()
                            .label(t!("shell.quit_confirm.stay").to_string())
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                stay(window, cx);
                            })
                            .render(),
                    )
                    .child(
                        MoonButton::new("quit-confirm-quit")
                            .variant(MoonButtonVariant::Danger)
                            .label(t!("shell.quit_confirm.quit").to_string())
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                close(window, cx);
                            })
                            .render(),
                    ),
            )
    });
}

#[cfg(test)]
mod tests;
