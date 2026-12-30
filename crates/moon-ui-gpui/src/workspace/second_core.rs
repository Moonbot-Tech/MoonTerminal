//! Offer AUTO when a second core joins a group. The mode picker is always available,
//! so the invitation must leave the group's preset and Lite preferences untouched.
//!
//! The moment is read from the saved rows, never from a draft, by the two writers that add one:
//!
//! - Settings → Connections: its save (`settings::apply`) offers at once, with the rows before.
//! - The connect wizard saves its row BEFORE the core is reached (`Backend::wizard_add_row`) and
//!   drops it again when it never is. Asking then would offer AUTO for a core that may never
//!   connect, and again on every retry, so the row waits in `Backend::second_core_waiting` until
//!   its core is Ready ([`Backend::tick_second_core`]); a dropped row leaves the list unasked.
//!
//! Only an ADDED core counts, so a move that keeps the row, a group re-assignment and a
//! re-activation never ask.

use std::collections::HashSet;

use gpui::{AnyWindowHandle, App, Context, Entity, ParentElement as _, Styled as _, Window, div};
use moon_core::config::{ServerConfig, WorkspaceMode};
use moon_core::feed::ConnStatus;
use moon_ui::{MoonButton, MoonButtonVariant, MoonWindowExt as _, h_flex};
use rust_i18n::t;

use crate::{Backend, design};

/// Element id of the question, so a second save while it is still open does not stack another.
const DIALOG_ID: &str = "second-core-auto";

/// The groups a save turned from at most one core into several by ADDING a core.
///
/// Only active rows count, in an active group: an inactive core does not connect and an inactive
/// group has no window, so neither puts a second core in any left panel. A group counts once, in
/// the order its first added core appears.
///
/// Args:
///     before: The saved rows before the change.
///     after: The saved rows after it.
///     group_active: Whether a group, by name, is active in the saved configuration.
///
/// Returns:
///     The group names whose active cores went from `<= 1` to `>= 2` with at least one of them new.
pub(crate) fn groups_reaching_second_core(
    before: &[ServerConfig],
    after: &[ServerConfig],
    group_active: impl Fn(&str) -> bool,
) -> Vec<String> {
    let before_uids: HashSet<u64> = before.iter().map(|s| s.uid).collect();
    let active_in = |rows: &[ServerConfig], group: &str| {
        rows.iter().filter(|s| s.active && s.group == group).count()
    };
    let mut out: Vec<String> = Vec::new();
    for added in after
        .iter()
        .filter(|s| s.active && !before_uids.contains(&s.uid))
    {
        let group = added.group.as_str();
        if out.iter().any(|seen| seen == group) || !group_active(group) {
            continue;
        }
        if active_in(before, group) <= 1 && active_in(after, group) >= 2 {
            out.push(group.to_owned());
        }
    }
    out
}

impl Backend {
    /// Ask each MANUAL group that gained a second core whether to switch to AUTO.
    ///
    /// The question opens after the current update, in the group's window as it stands then: a
    /// Settings save rebuilds or reconciles its windows in the same pass, and those open
    /// synchronously (`window::group_window`), so a group that has only now appeared is asked too.
    /// Groups without a window receive no prompt.
    ///
    /// Args:
    ///     before: The saved rows before the change; `self.config` holds the rows after it.
    ///     cx: Backend context for the deferred question.
    pub(crate) fn offer_auto_for_second_core(
        &mut self,
        before: &[ServerConfig],
        cx: &mut Context<Self>,
    ) {
        // A wizard row still waiting for its core is not a core yet on either side: it is counted
        // when it connects (`tick_second_core`), so a Settings save beside it neither asks for it
        // early nor counts it towards the two.
        let waiting = &self.second_core_waiting;
        let settled = |rows: &[ServerConfig]| -> Vec<ServerConfig> {
            rows.iter()
                .filter(|s| !waiting.contains(&s.uid))
                .cloned()
                .collect()
        };
        let groups = groups_reaching_second_core(
            &settled(before),
            &settled(&self.config.servers),
            |group| self.config.group_active(group),
        );
        if groups.is_empty() {
            return;
        }
        let backend = cx.entity();
        for group in groups {
            let backend = backend.clone();
            cx.defer(move |app| ask_in_group_window(backend, group, app));
        }
    }

    /// Offer AUTO for each waiting wizard row whose core has just reached Ready.
    ///
    /// Runs on the 100 ms coordination tick and returns at once while nothing waits — the usual
    /// state; the status map is read only while a wizard row is connecting. A row the wizard
    /// dropped leaves the list without a question. The rows that connected on this tick are the
    /// ones added, all at once, so two connecting together ask once; rows still waiting count on
    /// neither side ([`Self::offer_auto_for_second_core`]). A row whose core never becomes Ready (a
    /// local core with no exchange set lets nobody in) waits until it is dropped or the terminal
    /// closes, and is not asked about.
    ///
    /// Args:
    ///     cx: Backend context, passed on to [`Self::offer_auto_for_second_core`].
    pub(crate) fn tick_second_core(&mut self, cx: &mut Context<Self>) {
        if self.second_core_waiting.is_empty() {
            return;
        }
        let statuses = self.session.status_map();
        let servers = &self.config.servers;
        let mut connected = Vec::new();
        self.second_core_waiting.retain(|&uid| {
            if !servers.iter().any(|s| s.uid == uid) {
                return false;
            }
            if matches!(statuses.get(&uid), Some(ConnStatus::Ready)) {
                connected.push(uid);
                return false;
            }
            true
        });
        if connected.is_empty() {
            return;
        }
        let before: Vec<ServerConfig> = self
            .config
            .servers
            .iter()
            .filter(|s| !connected.contains(&s.uid))
            .cloned()
            .collect();
        self.offer_auto_for_second_core(&before, cx);
    }
}

/// Recheck the roster and mode after deferral, including time spent editing a MANUAL preset.
pub(crate) fn ask_in_group_window(backend: Entity<Backend>, group: String, app: &mut App) {
    use crate::shell::editor::gate;
    let b = backend.read(app);
    if b.workspace_mode(&group) != WorkspaceMode::Classic
        || !b.config.group_active(&group)
        || b.config
            .servers
            .iter()
            .filter(|s| s.active && s.group == group && !b.second_core_waiting.contains(&s.uid))
            .nth(1)
            .is_none()
    {
        return;
    }
    let Some(window) = b.group_windows.get(&group).copied() else {
        log::info!(
            "second core in {}: no window to ask in",
            moon_core::feed::group_label(&group)
        );
        return;
    };
    if gate::is_edited(b, window.into()) {
        backend.update(app, |b, _| gate::defer_auto_offer(b, window.into(), group));
        return;
    }
    // Through the untyped handle: `WindowHandle<Root>::update` leases the Root view, and the
    // dialog is stored on that very Root, so opening it there panics ("already being updated").
    let _ = AnyWindowHandle::from(window)
        .update(app, |_, window, app| ask(backend, group, window, app));
}

/// The question itself: «Switch to AUTO» or «Stay in MANUAL».
///
/// Not a danger: AUTO only changes the layout and can be switched back from the pill, so the
/// accepting button is the blue confirm the other non-destructive dialogs use
/// (`controls::core_group_dialogs`).
fn ask(backend: Entity<Backend>, group: String, window: &mut Window, app: &mut App) {
    window.open_unique_moon_dialog(DIALOG_ID, app, move |dialog, _, cx| {
        let body = t!("workspace.second_core.body").to_string();
        let backend = backend.clone();
        let group = group.clone();
        crate::panels::order_dialog_chrome(
            dialog,
            380.0,
            t!("workspace.second_core.title").to_string(),
            cx,
        )
        // Scaled with the UI zoom, like the text inside it.
        .w(design::ui_px(cx, 380.0))
        .content(move |content, _, _| content.child(div().w_full().child(body.clone())))
        .footer(
            h_flex()
                .w_full()
                .gap(design::ui_px(cx, 8.0))
                .justify_end()
                .child(
                    MoonButton::new("second-core-stay-manual")
                        .outline()
                        .label(t!("workspace.second_core.stay_manual").to_string())
                        .on_click(|_, window, cx| window.close_dialog(cx))
                        .render(),
                )
                .child(
                    MoonButton::new("second-core-to-auto")
                        .variant(MoonButtonVariant::Blue)
                        .label(t!("workspace.second_core.to_auto").to_string())
                        .on_click(move |_, window, app| {
                            window.close_dialog(app);
                            backend.update(app, |b, cx| {
                                b.set_workspace_mode(&group, WorkspaceMode::AutoTrading, cx);
                            });
                        })
                        .render(),
                ),
        )
    });
}

#[cfg(test)]
mod tests;
