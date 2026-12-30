//! Restarting a core's process (MoonBot 7.73 N10+): which rows may be offered it, and the one
//! confirmation every entry point opens before anything is sent.
//!
//! Two places offer a restart — the Core Status row menu and the toast that follows a Compact
//! core's whitelist narrowing — and both end here, so the question a trader answers and the
//! command it sends cannot drift apart. The restart itself is moonproto
//! `settings().request_core_restart()` behind `SessionManager::restart_core_process`; the row
//! then shows the core as restarting until it is back (`CoreData::restart`). A core the terminal
//! installed on this computer restarts through `backend::local_core` instead when that module says
//! so: on Linux always (a stop and a start of its service), on Windows while it is not connected
//! (its pipe).

use std::rc::Rc;

use gpui::*;
use moon_ui::{MoonButtonVariant, MoonNotification, MoonWindowExt as _};
use rust_i18n::t;

use moon_core::feed::{ConnStatus, core_restart_supported};
use moon_core::session::CoreId;

use super::interactions::problem_confirm_dialog;
use super::model::CoreStatusRow;
use crate::Backend;
use crate::backend::local_core::LocalAct;
use crate::display_text::plural_key;

/// Whether a row may be offered a restart now: connected, on a build that takes the request, and
/// not already restarting at this terminal's request.
///
/// The same three conditions `SessionManager::restart_core_process` enforces, read from the row
/// the menu was built from, so an entry is never enabled for a core the session would refuse. A
/// core still shutting down stays Ready for a while; a second press then would only send the same
/// request to a process that is already leaving.
pub(super) fn restartable(row: &CoreStatusRow) -> bool {
    matches!(row.status, ConnStatus::Ready)
        && !row.restarting
        && core_restart_supported(row.server_version, row.server_version_suffix.as_deref())
}

/// Ask once, then restart every listed core.
///
/// Args:
///     backend: Shared terminal state; the restart goes through its session.
///     cores: Cores to restart, in display order.
///     names: Display names parallel to `cores`, shown verbatim.
///     window: Window that hosts the dialog.
///     app: Application context.
pub(crate) fn confirm_core_restart(
    backend: Entity<Backend>,
    cores: Rc<[CoreId]>,
    names: Rc<[String]>,
    window: &mut Window,
    app: &mut App,
) {
    if crate::shell::editor::gate::is_edited(backend.read(app), window.window_handle()) {
        return;
    }
    let Some(first) = names.first() else {
        return;
    };
    let question = if cores.len() == 1 {
        t!("core_status.restart.question_one", core = first).to_string()
    } else {
        t!(
            plural_key("core_status.restart.question_n", cores.len() as u64),
            n = cores.len()
        )
        .to_string()
    };
    // A single core is named inside the question; several are listed under it.
    let listed: Rc<[String]> = if cores.len() == 1 {
        Rc::from([])
    } else {
        names.clone()
    };
    window.open_unique_moon_dialog("core-restart-confirm", app, move |dialog, _window, cx| {
        let backend = backend.clone();
        let cores = cores.clone();
        let names = names.clone();
        problem_confirm_dialog(
            dialog,
            t!("core_status.restart.title").to_string(),
            format!("{question} {}", t!("core_status.restart.note")),
            listed.clone(),
            "core-restart",
            // Not destructive, but it stops the core's strategies and can cancel its entries.
            MoonButtonVariant::Danger,
            cx,
            move |window, app| send_restarts(&backend, &cores, &names, window, app),
        )
    });
}

/// Queue a restart for every core and say which could not be queued.
///
/// A refusal here is the session's own (not connected, already restarting, a build without the
/// request, a closed command channel); the core's later answer arrives as a toast of its own.
fn send_restarts(
    backend: &Entity<Backend>,
    cores: &[CoreId],
    names: &[String],
    window: &mut Window,
    app: &mut App,
) {
    if crate::shell::editor::gate::is_edited(backend.read(app), window.window_handle()) {
        return;
    }
    let asked_from = window.window_handle();
    let (local, remote): (Vec<_>, Vec<_>) = cores
        .iter()
        .zip(names)
        .partition(|(core, _)| backend.read(app).local_core_restart_here(**core));
    backend.update(app, |b, cx| {
        for (core, _) in local {
            b.local_core_act(*core, LocalAct::Restart, asked_from, cx);
        }
    });
    let failures: Vec<_> = {
        let session = &backend.read(app).session;
        remote
            .into_iter()
            .filter_map(|(core, name)| {
                session
                    .restart_core_process(*core)
                    .err()
                    .map(|error| (*core, name.clone(), error.to_string()))
            })
            .collect()
    };
    for (core, name, error) in failures {
        // The session's reason is a technical English token, so it goes to the log; the toast
        // names the core and the likely cause in the reader's language.
        log::warn!(
            "core restart not sent to {}: {error}",
            moon_core::feed::core_label(core)
        );
        window.push_notification(
            MoonNotification::error(t!("core_status.restart.send_failed", core = name).to_string())
                .autohide(false),
            app,
        );
    }
}
