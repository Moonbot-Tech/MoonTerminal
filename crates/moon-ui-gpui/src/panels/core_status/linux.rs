//! The VPS Linux update on a Servers card: the status line, its one button, the journal, the
//! server menu's items and the Problems row.
//!
//! The update is HOST-WIDE: every core on the VPS stops new entries and cancels its entry orders
//! while it runs, and installation can restart the cores and reboot the machine. So it is drawn
//! once per server card, never per core, and a Start always passes a confirmation that says so.
//!
//! What may be offered follows the core's own rule (`LinuxUpdateState::offered_action`), and only
//! against a state the CURRENT session reported: after a lost link the line stays, muted, and the
//! button waits for the reconnect's own answer. Every request carries the state revision that was
//! on screen when it was chosen.

use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::feed::{
    CoreProblem, CoreProblemCategory, LINUX_UPDATE_PROBLEM_KIND, LinuxUpdateAction,
    LinuxUpdatePhase, LinuxUpdateSeverity, LinuxUpdateState,
};
use moon_core::session::CoreId;
use moon_core::session::store::CoreData;
use moon_ui::{
    MoonButton, MoonButtonVariant, MoonMenuItem, MoonPalette, MoonWindowExt as _, h_flex, v_flex,
};
use rust_i18n::t;

use crate::design;

use super::CoreStatusView;
use super::model::ServerStatusGroup;

/// The Linux update of one server, as its cores report it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ServerLinux {
    /// The newest state any core on this server reported.
    pub(super) state: Arc<LinuxUpdateState>,
    /// A connected core whose CURRENT session reported this very revision — the one a request
    /// goes through. `None` while every core is offline or holds a stale or older state.
    pub(super) via: Option<CoreId>,
    /// Whether a request this terminal sent through one of these cores is still unanswered.
    pub(super) pending: bool,
    /// The last refusal or send failure on one of these cores.
    pub(super) error: Option<String>,
}

impl ServerLinux {
    /// The action the button offers now: the core's rule, gated on a fresh state and on no
    /// request in flight.
    pub(super) fn offered(&self) -> Option<LinuxUpdateAction> {
        if self.via.is_none() || self.pending {
            return None;
        }
        self.state.offered_action()
    }
}

/// Fold one server's cores into its Linux update, or `None` when no core reported one.
///
/// Args:
///     cores: The server's core ids.
///     core: Store lookup for one core.
///
/// Returns:
///     The newest state with the core to send through.
pub(super) fn server_linux<'a>(
    cores: impl Iterator<Item = CoreId> + Clone,
    core: impl Fn(CoreId) -> Option<&'a CoreData>,
) -> Option<ServerLinux> {
    let newest = cores
        .clone()
        .filter_map(|id| core(id)?.linux_update.clone())
        .max_by_key(|state| state.revision)?;
    let mut via = None;
    let mut pending = false;
    let mut error = None;
    for id in cores {
        let Some(data) = core(id) else { continue };
        let Some(state) = data.linux_update.as_ref() else {
            continue;
        };
        if state.host_id != newest.host_id {
            continue;
        }
        pending |= data.linux_update_pending.is_some();
        // Only a core holding the newest revision speaks for the refusal: one that refused and
        // then went offline never hears the revision that supersedes it, and must not keep its
        // refusal over another core's live progress.
        if error.is_none() && state.revision == newest.revision {
            error.clone_from(&data.linux_update_error);
        }
        let online = moon_core::session::CoreRunState::from_core(data).online;
        if via.is_none() && online && data.linux_update_fresh && state.revision == newest.revision {
            via = Some(id);
        }
    }
    Some(ServerLinux {
        state: newest,
        via,
        pending,
        error,
    })
}

/// The status caption, the way the core words it for its own Telegram notice and label.
pub(super) fn caption(state: &LinuxUpdateState) -> String {
    let key = match &state.phase {
        LinuxUpdatePhase::Preparing => "core_status.linux.phase_preparing",
        LinuxUpdatePhase::Cancelling => "core_status.linux.phase_cancelling",
        LinuxUpdatePhase::Installing => "core_status.linux.phase_installing",
        LinuxUpdatePhase::Rebooting => "core_status.linux.phase_rebooting",
        LinuxUpdatePhase::Restoring => "core_status.linux.phase_restoring",
        LinuxUpdatePhase::Failed => "core_status.linux.phase_failed",
        LinuxUpdatePhase::SetupFailed => "core_status.linux.phase_setup_failed",
        LinuxUpdatePhase::Other(phase) => {
            return t!("core_status.linux.phase_other", phase = phase).to_string();
        }
        LinuxUpdatePhase::Idle | LinuxUpdatePhase::Done => match state.available {
            Some(n) if n > 0 && state.severity == LinuxUpdateSeverity::Critical => {
                "core_status.linux.critical"
            }
            _ if !state.check_error.is_empty() => "core_status.linux.check_incomplete",
            Some(n) if n > 0 && state.severity == LinuxUpdateSeverity::Noncritical => {
                "core_status.linux.noncritical"
            }
            Some(n) if n > 0 => "core_status.linux.severity_unknown",
            Some(_) => "core_status.linux.up_to_date",
            None => "core_status.linux.awaiting",
        },
    };
    let mut text = t!(key).to_string();
    if let Some(n) = state.available.filter(|n| *n > 0) {
        text.push_str(" · ");
        text.push_str(&t!("core_status.linux.available", count = n));
    }
    text
}

/// The helper's English step text in the reader's language, for the steps the core names.
///
/// The core sends these in English; MoonBot translates the same prefixes for its own Russian
/// label, in the step, the journal events and the severity error alike. An unknown text is shown
/// as it came. Since core 7.74 F1 the helper serves Debian and Arch as well and says "Linux" where
/// it said "Ubuntu"; older cores still send the Ubuntu wording, so both map to one label.
pub(super) fn detail_text(raw: &str) -> String {
    const PREFIXES: &[(&str, &str)] = &[
        (
            "Core will restart: ",
            "core_status.linux.detail_core_will_restart",
        ),
        (
            "Core restarted: ",
            "core_status.linux.detail_core_restarted",
        ),
        (
            "Waiting for entry cancellations: ",
            "core_status.linux.detail_waiting_entries",
        ),
        ("Core offline: ", "core_status.linux.detail_core_offline"),
        (
            "Core is not ready: ",
            "core_status.linux.detail_core_not_ready",
        ),
        (
            "Waiting for core: ",
            "core_status.linux.detail_waiting_core",
        ),
        (
            "Cores scheduled to restart: ",
            "core_status.linux.detail_cores_scheduled",
        ),
        (
            "Core login needs attention: ",
            "core_status.linux.detail_core_login",
        ),
    ];
    const WHOLE: &[(&str, &str)] = &[
        (
            "Installing Ubuntu packages",
            "core_status.linux.detail_installing",
        ),
        (
            "Installing Linux packages",
            "core_status.linux.detail_installing",
        ),
        ("Checking severity", "core_status.linux.severity_checking"),
        (
            "Preparation cancelled",
            "core_status.linux.detail_cancelled",
        ),
        ("VPS will reboot", "core_status.linux.detail_will_reboot"),
        (
            "VPS rebooted; checking cores",
            "core_status.linux.detail_rebooted",
        ),
        (
            "Linux updated; cores ready",
            "core_status.linux.detail_updated",
        ),
    ];
    for (prefix, key) in PREFIXES {
        if let Some(rest) = raw.strip_prefix(prefix) {
            return t!(*key, rest = rest).to_string();
        }
    }
    for (text, key) in WHOLE {
        if raw.starts_with(text) {
            return t!(*key).to_string();
        }
    }
    raw.to_string()
}

/// The second line under the caption: what blocks the button, else the step in progress.
fn sub_line(linux: &ServerLinux) -> Option<String> {
    if let Some(error) = &linux.error {
        return Some(t!("core_status.linux.refused", reason = error).to_string());
    }
    if linux.pending {
        return Some(t!("core_status.linux.pending").to_string());
    }
    if linux.via.is_none() {
        return Some(t!("core_status.linux.stale").to_string());
    }
    let s = &linux.state;
    if !s.progress_percent.is_empty() || !s.progress_message.is_empty() {
        let percent = if s.progress_percent.is_empty() {
            String::new()
        } else {
            format!("{}%  ", s.progress_percent)
        };
        return Some(format!("{percent}{}", s.progress_message));
    }
    if !s.detail.is_empty() {
        return Some(detail_text(&s.detail));
    }
    (!s.check_error.is_empty()).then(|| s.check_error.clone())
}

/// The caption's colour: red for a fault, amber for critical packages or running maintenance.
fn caption_color(state: &LinuxUpdateState, p: MoonPalette) -> u32 {
    if state.is_problem() {
        p.red
    } else if state.phase.is_running()
        || (state.severity == LinuxUpdateSeverity::Critical
            && state.available.is_some_and(|n| n > 0))
    {
        p.amber
    } else {
        p.text_muted
    }
}

/// The button's label for an action.
fn action_label(action: LinuxUpdateAction) -> String {
    match action {
        LinuxUpdateAction::Start => t!("core_status.linux.update").to_string(),
        LinuxUpdateAction::Cancel => t!("core_status.linux.cancel").to_string(),
    }
}

/// The Linux line of a server card, or `None` for a server no core reported a state for.
///
/// Clicking the text opens the journal; the button starts (after confirming) or cancels. Both stop
/// the click from reaching the card, whose own click selects the chart server.
pub(super) fn card_row(
    group: &ServerStatusGroup,
    weak_view: &WeakEntity<CoreStatusView>,
    p: MoonPalette,
    cx: &App,
) -> Option<AnyElement> {
    let linux = group.linux.clone()?;
    let key = group.key;
    let caption_text = caption(&linux.state);
    let sub = sub_line(&linux);
    let color = caption_color(&linux.state, p);
    let journal_view = weak_view.clone();
    let journal_linux = linux.clone();
    let text = v_flex()
        .id(SharedString::from(format!("cs-linux-{}", key.tree_id())))
        .flex_1()
        .min_w_0()
        .cursor_pointer()
        .tooltip(crate::panels::common::text_tooltip(
            t!("core_status.linux.journal_tip").to_string(),
        ))
        .on_mouse_down(MouseButton::Left, |_, _, app| app.stop_propagation())
        .on_click(move |_, window, app| {
            app.stop_propagation();
            let Some(view) = journal_view.upgrade() else {
                return;
            };
            let linux = journal_linux.clone();
            view.update(app, |this, cx| this.open_linux_journal(&linux, window, cx));
        })
        .child(
            div()
                .truncate()
                .font_family(design::mono())
                .text_size(design::t_body(cx))
                .text_color(rgb(color))
                .child(caption_text),
        )
        .when_some(sub, |col, sub| {
            col.child(
                div()
                    .truncate()
                    .text_size(design::t_caption(cx))
                    .text_color(rgb(p.text_muted))
                    .child(sub),
            )
        });
    let button = linux.offered().map(|action| {
        let press_view = weak_view.clone();
        let press_linux = linux.clone();
        let tip = match action {
            LinuxUpdateAction::Start => t!("core_status.linux.update_tip").to_string(),
            LinuxUpdateAction::Cancel => t!("core_status.linux.cancel_tip").to_string(),
        };
        div()
            .flex_none()
            .on_mouse_down(MouseButton::Left, |_, _, app| app.stop_propagation())
            .child(
                MoonButton::new(SharedString::from(format!(
                    "cs-linux-act-{}",
                    key.tree_id()
                )))
                .label(action_label(action))
                .variant(MoonButtonVariant::Panel)
                .tooltip(tip)
                .on_click(move |_, window, app| {
                    app.stop_propagation();
                    let Some(view) = press_view.upgrade() else {
                        return;
                    };
                    let linux = press_linux.clone();
                    view.update(app, |this, cx| {
                        this.press_linux_update(&linux, action, window, cx);
                    });
                })
                .render(),
            )
    });
    Some(
        h_flex()
            .w_full()
            .min_w(px(0.0))
            .items_center()
            .gap(design::ui_px(cx, 8.0))
            .child(text)
            .children(button)
            .into_any_element(),
    )
}

/// The server menu's Linux items: the offered action (disabled when none is; the card's line under
/// the status says why) and
/// the journal.
pub(super) fn menu_items(
    linux: &ServerLinux,
    weak_view: &WeakEntity<CoreStatusView>,
) -> Vec<MoonMenuItem> {
    let offered = linux.offered();
    let label = match offered.or_else(|| linux.state.offered_action()) {
        Some(action) => action_label(action),
        None => t!("core_status.linux.update").to_string(),
    };
    let mut action_item =
        MoonMenuItem::with_key("cs-linux-menu-action", label).disabled(offered.is_none());
    if let Some(action) = offered {
        let view = weak_view.clone();
        let linux = linux.clone();
        action_item = action_item.on_click(move |_, window, app| {
            window.close_context_menu(app);
            let Some(view) = view.upgrade() else { return };
            let linux = linux.clone();
            view.update(app, |this, cx| {
                this.press_linux_update(&linux, action, window, cx);
            });
        });
    }
    let view = weak_view.clone();
    let journal_linux = linux.clone();
    let journal = MoonMenuItem::with_key(
        "cs-linux-menu-journal",
        t!("core_status.linux.journal").to_string(),
    )
    .on_click(move |_, window, app| {
        window.close_context_menu(app);
        let Some(view) = view.upgrade() else { return };
        let linux = journal_linux.clone();
        view.update(app, |this, cx| this.open_linux_journal(&linux, window, cx));
    });
    vec![action_item, journal]
}

/// The journal's lines: host, status, check time, step, errors, then the events.
fn journal_lines(state: &LinuxUpdateState, zone: &jiff::tz::TimeZone) -> Vec<String> {
    use moon_core::util::display_time;
    let mut lines = vec![state.host.clone(), caption(state)];
    if let Some(checked) = state.checked_utc {
        lines.push(
            t!(
                "core_status.linux.checked",
                time = display_time::format_second(checked, zone)
            )
            .to_string(),
        );
    }
    if !state.detail.is_empty() {
        lines.push(detail_text(&state.detail));
    }
    if !state.progress_message.is_empty() || !state.progress_percent.is_empty() {
        let percent = if state.progress_percent.is_empty() {
            String::new()
        } else {
            format!("{}%  ", state.progress_percent)
        };
        lines.push(format!("{percent}{}", state.progress_message));
    }
    for error in [
        state.check_error.clone(),
        detail_text(&state.severity_error),
    ] {
        if !error.is_empty() {
            lines.push(error);
        }
    }
    if !state.cores.is_empty() {
        lines.push(t!("core_status.linux.cores", cores = state.cores.join(", ")).to_string());
    }
    lines.push(String::new());
    if state.events.is_empty() {
        lines.push(t!("core_status.linux.journal_empty").to_string());
    }
    for event in &state.events {
        lines.push(format!(
            "{}  {}",
            display_time::format_second(event.utc, zone),
            detail_text(&event.text)
        ));
    }
    lines
}

impl CoreStatusView {
    /// Start after a confirmation that names the host and its cores, or cancel at once — the
    /// core's own client confirms only the start.
    pub(super) fn press_linux_update(
        &mut self,
        linux: &ServerLinux,
        action: LinuxUpdateAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = linux.via else { return };
        // `linux` is the render-time copy, refreshed about once a second; the store learns of a
        // request as soon as the feed thread has sent it (milliseconds), so a second click in
        // that second sends nothing. Two clicks inside those milliseconds can still both go; the
        // core refuses the second against the same revision.
        if self
            .backend
            .read(cx)
            .session
            .store()
            .core(core)
            .is_some_and(|data| data.linux_update_pending.is_some())
        {
            return;
        }
        let revision = linux.state.revision;
        let backend = self.backend.clone();
        let send = move |app: &mut App| {
            if let Err(error) = backend
                .read(app)
                .session
                .linux_update(core, action, revision)
            {
                log::warn!("linux update {action:?} not sent to core {core}: {error:#}");
            }
        };
        match action {
            LinuxUpdateAction::Cancel => send(cx),
            LinuxUpdateAction::Start => {
                let host = linux.state.host.clone();
                let names: Rc<[String]> = linux.state.cores.clone().into();
                window.open_unique_moon_dialog(
                    "core-status-linux-update-confirm",
                    cx,
                    move |dialog, _window, cx| {
                        let send = send.clone();
                        super::interactions::problem_confirm_dialog(
                            dialog,
                            t!("core_status.linux.confirm_title").to_string(),
                            t!("core_status.linux.confirm_question", host = host).to_string(),
                            names.clone(),
                            "core-status-linux-update",
                            MoonButtonVariant::Danger,
                            cx,
                            move |_window, app| send(app),
                        )
                    },
                );
            }
        }
    }

    /// Show the maintenance journal of one server in a dialog.
    pub(super) fn open_linux_journal(
        &mut self,
        linux: &ServerLinux,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let zone =
            moon_core::util::display_time::zone_or_utc(self.backend.read(cx).header_clock_zone());
        let lines = journal_lines(&linux.state, &zone);
        let title = t!("core_status.linux.journal_title", host = linux.state.host).to_string();
        window.open_unique_moon_dialog(
            "core-status-linux-journal",
            cx,
            move |dialog, _window, cx| {
                let p = MoonPalette::active(cx);
                let lines = lines.clone();
                dialog
                    .w(design::ui_px(cx, 460.0))
                    .close_button(true)
                    .overlay(true)
                    .overlay_closable(true)
                    .when(!design::is_facet(cx), |dialog| {
                        dialog.bg(rgb(p.shell_high)).border_color(rgb(p.border))
                    })
                    .rounded(design::r_container(cx))
                    .text_color(rgb(p.text))
                    .header(
                        div()
                            .w_full()
                            .py_2()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title.clone()),
                    )
                    .content(move |content, _window, cx| {
                        let p = MoonPalette::active(cx);
                        content.child(
                            v_flex()
                                .id("core-status-linux-journal-body")
                                .w_full()
                                .max_h(design::ui_px(cx, 360.0))
                                .overflow_y_scroll()
                                .gap_1()
                                .font_family(design::mono())
                                .text_size(design::t_body(cx))
                                .text_color(rgb(p.text))
                                .children(lines.iter().map(|line| div().child(line.clone()))),
                        )
                    })
            },
        );
    }
}

/// The Problems rows for the servers in scope: one per VPS whose state is a fault, attributed to
/// the lowest core id that reported it, in the reader's language.
///
/// Args:
///     scope: Core ids in the panel's scope.
///     core: Store lookup for one core.
///
/// Returns:
///     Owned rows the caller borrows next to the cores' own findings.
pub(super) fn problem_rows<'a>(
    scope: &[CoreId],
    core: impl Fn(CoreId) -> Option<&'a CoreData>,
) -> Vec<(CoreId, CoreProblem)> {
    let mut sorted: Vec<CoreId> = scope.to_vec();
    sorted.sort_unstable();
    // Per host: the newest state, and the core the row is attributed to — the lowest id among the
    // cores that have answered with a problem list, else the lowest id at all. Only an answering
    // core's rows can be marked seen (`mark_problems_seen`), so the badge counts only those.
    struct Host {
        id: String,
        core: CoreId,
        listed: bool,
        state: Arc<LinuxUpdateState>,
    }
    let mut hosts: Vec<Host> = Vec::new();
    for id in sorted {
        let Some(data) = core(id) else { continue };
        let Some(state) = data.linux_update.clone() else {
            continue;
        };
        let listed = data.problems.supported;
        match hosts.iter_mut().find(|host| host.id == state.host_id) {
            Some(host) => {
                if !host.listed && listed {
                    host.core = id;
                    host.listed = true;
                }
                if host.state.revision < state.revision {
                    host.state = state;
                }
            }
            None => hosts.push(Host {
                id: state.host_id.clone(),
                core: id,
                listed,
                state,
            }),
        }
    }
    hosts
        .into_iter()
        .filter(|host| host.state.is_problem())
        .map(
            |Host {
                 core: id, state, ..
             }| {
                let at = state
                    .events
                    .last()
                    .map(|e| e.utc)
                    .or(state.checked_utc)
                    .map(|secs| secs * 1000);
                let mut message = caption(&state);
                for error in [
                    state.check_error.clone(),
                    detail_text(&state.severity_error),
                ] {
                    if !error.is_empty() {
                        message.push_str(" — ");
                        message.push_str(&error);
                    }
                }
                (
                    id,
                    CoreProblem {
                        kind: LINUX_UPDATE_PROBLEM_KIND,
                        kind_name: "linux-update".to_string(),
                        category: CoreProblemCategory::Machine,
                        title: t!("core_status.linux.problem_title", host = state.host).to_string(),
                        message,
                        technical_details: detail_text(&state.detail),
                        first_seen_ms: at,
                        confirmed_ms: at,
                        confirmations: 1,
                    },
                )
            },
        )
        .collect()
}

#[cfg(test)]
mod tests;
