//! The AI access page: AI applications reading the cores through this terminal or, where a station
//! is set up, through the station instead.
//!
//! This file is the page's state, what it does and which parts it shows; [`blocks`] draws this
//! computer's parts, and `station_mcp` the station's. With no station the page never mentions one.

use std::rc::Rc;
use std::time::Duration;

use gpui::*;
use moon_ai::mcp::local::ClientSeen;
use moon_core::ai_clients::{ServerCommand, manual_command, write_bundle};
use moon_core::config::AiAccessConfig;
use moon_core::station_api::mcp::{AdminState, Scope};
use moon_core::util::display_time::zone_or_utc;
use moon_core::util::time::now_unix_ms_i64;
use moon_ui::{MoonAlert, MoonButton, MoonButtonVariant, MoonCheckbox, v_flex};
use rust_i18n::t;

use super::common::{self, Confirm, ConfirmBtn, ConfirmKind};
use super::frame::{PageParts, SaveBar};
use super::render::BODY_PAD;
use super::{SaveMode, SettingsView, StatusMsg, Tab};
use crate::backend::ai_access::{AiAccessState, server_command};
use crate::backend::ai_apps::{Act, AiApps, AppRow, words};
use crate::backend::ai_switch::AiWay;
use crate::design;

// The connect wizard shows what is left to do with the same lines.
pub(crate) mod blocks;

/// How often the page looks who has called. Nothing announces a call.
const SEEN_EVERY: Duration = Duration::from_secs(2);

/// The page's own state.
pub(super) struct AiPage {
    apps: Entity<AiApps>,
    /// Who had called when last looked.
    seen: Vec<ClientSeen>,
    /// Looks again while this computer's part is on screen; `None` while it is not.
    watch: Option<Task<()>>,
    cores_open: bool,
    other_open: bool,
}

impl AiPage {
    pub(super) fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let apps = cx.new(|_| AiApps::new(server_command()));
        cx.observe(&apps, |this, _, cx| {
            if this.ai.watch.is_some() {
                cx.notify();
            }
        })
        .detach();
        // The user comes back from the window where he was asked to confirm.
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() && this.ai.watch.is_some() {
                this.ai.apps.update(cx, |apps, cx| apps.recheck(cx));
            }
        })
        .detach();
        Self {
            apps,
            seen: Vec::new(),
            watch: None,
            cores_open: false,
            other_open: false,
        }
    }
}

/// The question a switch asks: who loses access now, and what the user does after.
///
/// Args:
///     to: The way AI clients are sent.
///     station: The station as last read, if it was.
///     apps: The applications connected through this computer.
fn switch_text(to: AiWay, station: Option<&AdminState>, apps: &[String]) -> String {
    let (now, then) = match to {
        AiWay::Computer => {
            let clients: Vec<&str> = station
                .iter()
                .flat_map(|station| &station.grants)
                .map(|grant| grant.client_name.as_str())
                .collect();
            let now = match station {
                None => Some(t!("ai_access.switch.station_unread")),
                Some(_) if clients.is_empty() => None,
                Some(_) => Some(t!(
                    "ai_access.switch.station_clients",
                    clients = clients.join(", ")
                )),
            };
            (now, t!("ai_access.switch.then_computer"))
        }
        AiWay::Station => {
            let now = (!apps.is_empty()).then(|| {
                t!(
                    "ai_access.switch.computer_clients",
                    clients = apps.join(", ")
                )
            });
            (now, t!("ai_access.switch.then_station"))
        }
    };
    match now {
        Some(now) => format!("{now}\n\n{then}"),
        None => then.to_string(),
    }
}

impl SettingsView {
    /// Whether the page shows this computer's part: always without a station.
    fn ai_local(&self, cx: &App) -> bool {
        !self.mcp_station(cx) || self.backend.read(cx).ai_way() == AiWay::Computer
    }

    /// Start or stop what the page does only while this computer's part is on screen: reading the
    /// applications once on opening, then looking who has called. Called when the page changes and
    /// when the backend does.
    pub(super) fn ai_page_sync(&mut self, cx: &mut Context<Self>) {
        if self.active != Tab::AiAccess || !self.ai_local(cx) {
            self.ai.watch = None;
            return;
        }
        if self.ai.watch.is_some() {
            return;
        }
        self.ai.apps.update(cx, |apps, cx| apps.scan(cx));
        self.ai.seen = self.backend.read(cx).ai_clients_seen();
        self.ai.watch = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(SEEN_EVERY).await;
                if this.update(cx, |this, cx| this.ai_seen_sync(cx)).is_err() {
                    break;
                }
            }
        }));
    }

    /// Take who has called, and redraw only when a line on the page changes by it: a connected
    /// application may call many times a minute.
    fn ai_seen_sync(&mut self, cx: &mut Context<Self>) {
        let seen = self.backend.read(cx).ai_clients_seen();
        let apps = self.ai.apps.read(cx);
        let before = &self.ai.seen;
        let changed =
            apps.rows(&seen) != apps.rows(before) || apps.others(&seen) != apps.others(before);
        self.ai.seen = seen;
        if changed {
            cx.notify();
        }
    }

    /// Change the saved setting, which is in force at once and is never part of the draft.
    fn ai_change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut AiAccessConfig)) {
        let saved = self.backend.update(cx, |b, _| b.change_ai_access(change));
        self.status = saved
            .err()
            .map(|_| (StatusMsg::Key("ai_access.not_saved"), true));
        self.ai_seen_sync(cx);
        cx.notify();
    }

    /// Put `text` on the clipboard and say so in the page's bar.
    fn ai_copy(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.status = Some((StatusMsg::Key("settings.copied"), false));
        cx.notify();
    }

    /// Ask before sending AI clients the other way, naming who is connected now.
    fn ai_ask_switch(&mut self, to: AiWay, window: &mut Window, cx: &mut Context<Self>) {
        let apps: Vec<String> = {
            let list = self.ai.apps.read(cx);
            let others = list.others(&self.ai.seen).into_iter();
            list.rows(&self.ai.seen)
                .into_iter()
                .filter(|row| row.state.is_connected())
                .map(|row| row.app.name().to_owned())
                .chain(
                    others
                        .filter(|other| other.connected)
                        .map(|other| other.name),
                )
                .collect()
        };
        let body = switch_text(to, self.backend.read(cx).station.mcp.as_ref(), &apps);
        let title = match to {
            AiWay::Computer => t!("ai_access.switch.ask_computer"),
            AiWay::Station => t!("ai_access.switch.ask_station"),
        };
        let backend = self.backend.clone();
        let ask = Confirm {
            title: title.to_string(),
            body,
            buttons: vec![
                ConfirmBtn {
                    label: t!("dialogs.cancel").to_string(),
                    kind: ConfirmKind::Cancel,
                    on: Rc::new(|_, _| {}),
                },
                ConfirmBtn {
                    label: t!("ai_access.switch.confirm").to_string(),
                    kind: ConfirmKind::Primary,
                    on: Rc::new(move |_, cx| {
                        backend.update(cx, |b, cx| b.ai_switch(to, cx));
                    }),
                },
            ],
        };
        common::confirm(window, cx, ask);
    }

    /// Show the file Claude Desktop installs from, for a user who picks it there himself.
    fn ai_show_bundle(&mut self, server: ServerCommand, cx: &mut Context<Self>) {
        let write = cx
            .background_executor()
            .spawn(async move { write_bundle(&server) });
        cx.spawn(async move |this, cx| {
            let written = write.await;
            let _ = this.update(cx, |this, cx| match written {
                Ok(file) => {
                    if let Some(folder) = file.parent() {
                        common::open_folder(folder);
                    }
                }
                Err(error) => {
                    log::warn!("AI application file not written: {error}");
                    this.status = Some((StatusMsg::Text(words::no_file()), true));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The page: the choice where there is one, then what belongs to the chosen way.
    pub(super) fn ai_access_page(&self, width: f32, cx: &Context<Self>) -> PageParts {
        let local = self.ai_local(cx);
        let mut body = v_flex()
            .w(px((width - 2.0 * design::ui_value(cx, BODY_PAD)).max(0.0)))
            .gap(design::ui_px(cx, 12.0))
            .text_size(design::t_body(cx));
        if self.mcp_station(cx) {
            body = body.child(self.ai_way_box(cx));
        }
        let (body, actions) = if local {
            let on = self.backend.read(cx).ai_access_state() == AiAccessState::On;
            let look = MoonButton::new("ai-look")
                .label(t!("ai_access.look_again").to_string())
                .disabled(self.ai.apps.read(cx).working())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ai.apps.update(cx, |apps, cx| apps.scan(cx));
                }));
            // While access is off only what can still be disconnected is listed, read on opening.
            let actions = on.then(|| look.into_any_element()).into_iter().collect();
            (self.ai_local_parts(body, cx), actions)
        } else if self.backend.read(cx).ai_switching() {
            // The station's buttons would put their job in place of the switch's.
            (body, Vec::new())
        } else {
            let body = body.child(self.st_mcp_body(cx));
            (body, vec![self.st_mcp_refresh(cx)])
        };
        let mut parts = self.page_parts(Tab::AiAccess, body.into_any_element(), actions, cx);
        if !local {
            parts.header.mode = SaveMode::Remote;
            parts.header.desc_override = Some(t!("station_mcp.description").to_string());
            parts.bar = SaveBar::None;
        }
        parts
    }

    /// The choice between the station and this computer, with what went wrong under it.
    fn ai_way_box(&self, cx: &Context<Self>) -> AnyElement {
        let b = self.backend.read(cx);
        let way = b.ai_way();
        let ways = [AiWay::Station, AiWay::Computer];
        let cards = ways.map(|to| {
            let cores = match to {
                AiWay::Station => b.ai_station_cores(),
                AiWay::Computer => Some(b.config.servers.len()),
            };
            let on_click = cx.listener(move |this, _: &ClickEvent, window, cx| {
                if this.backend.read(cx).ai_way() != to {
                    this.ai_ask_switch(to, window, cx);
                }
            });
            // The chosen card does nothing anyway, and MoonUI draws a disabled chosen one as a solid
            // block of the accent: its ring shows through the faded fill.
            let disabled = b.ai_switching() && way != to;
            blocks::way_card(to, way == to, disabled, cores, on_click, cx)
        });
        let mut under: Vec<AnyElement> = Vec::new();
        if b.ai_switching() {
            let text = t!("ai_access.switch.running").to_string();
            under.push(blocks::muted(text, cx));
        } else if b.ai_both_ways() {
            let warning = MoonAlert::warning("ai-both", t!("ai_access.both").to_string());
            under.push(warning.into_any_element());
            let keep = ways.map(|to| {
                let (id, label) = match to {
                    AiWay::Station => ("ai-keep-station", t!("ai_access.keep_station")),
                    AiWay::Computer => ("ai-keep-computer", t!("ai_access.keep_computer")),
                };
                MoonButton::new(id)
                    .label(label.to_string())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ai_ask_switch(to, window, cx);
                    }))
                    .into_any_element()
            });
            under.push(blocks::buttons(keep, cx));
        } else {
            under.push(blocks::muted(t!("ai_access.one_way").to_string(), cx));
        }
        if let Some(problem) = b.ai_switch_problem() {
            under.push(MoonAlert::error("ai-switch", problem.to_owned()).into_any_element());
        }
        blocks::way_box(cards, under, cx)
    }

    /// Everything about this computer, under `body`.
    fn ai_local_parts(&self, mut body: Div, cx: &Context<Self>) -> Div {
        let b = self.backend.read(cx);
        // With a station the choice above is this switch.
        if !self.mcp_station(cx) {
            let label = t!("ai_access.enabled").to_string();
            let checkbox = MoonCheckbox::new("ai-enabled")
                .checked(b.config.ai_access.enabled)
                .label(label.clone())
                .on_change(cx.listener(|this, on: &bool, _, cx| {
                    let on = *on;
                    this.ai_change(cx, move |ai| ai.enabled = on);
                }));
            body = body.child(common::floored_checkbox("ai-enabled", &label, checkbox, cx));
        }
        let state = b.ai_access_state();
        if state == AiAccessState::Failed {
            let text = t!("ai_access.not_started").to_string();
            let retry = MoonButton::new("ai-retry")
                .label(t!("ai_access.retry").to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.backend.update(cx, |b, _| b.reconcile_ai_access());
                    cx.notify();
                }))
                .into_any_element();
            body = body
                .child(MoonAlert::error("ai-failed", text))
                .child(blocks::buttons([retry], cx));
        }
        let on = state == AiAccessState::On;
        let body = body.children(self.ai_apps_box(on, cx));
        if !on {
            return body;
        }
        let question = t!("ai_access.question").to_string();
        let copied = question.clone();
        let copy = MoonButton::new("ai-copy-question")
            .label(t!("ai_access.copy_question").to_string())
            .on_click(cx.listener(move |this, _, _, cx| this.ai_copy(copied.clone(), cx)))
            .into_any_element();
        body.child(blocks::question_box(question, copy, cx))
            .children(self.ai_cores_fold(cx))
            .child(self.ai_other_fold(cx))
    }

    /// The applications found here. While access is off only those still registered are listed, to
    /// be disconnected; with none, there is no box.
    fn ai_apps_box(&self, on: bool, cx: &Context<Self>) -> Option<AnyElement> {
        let apps = self.ai.apps.read(cx);
        let zone = zone_or_utc(self.backend.read(cx).header_clock_zone());
        let now = now_unix_ms_i64() / 1000;
        let mut lines: Vec<AnyElement> = Vec::new();
        for row in apps.rows(&self.ai.seen) {
            if !on && !row.disconnect {
                continue;
            }
            let (state, tone) = if on {
                let text = words::state(row.app, &row.state, &zone, now);
                (text, blocks::tone(&row.state))
            } else {
                (t!("ai_access.state.off").to_string(), blocks::Tone::Quiet)
            };
            let line = blocks::AppLine {
                id: row.app.id().to_owned(),
                name: row.app.name().to_owned(),
                note: words::note(row.app, &row.state),
                state,
                tone,
            };
            lines.push(line.draw(self.ai_app_buttons(&row, on, apps.working(), cx), cx));
        }
        if on {
            for (index, caller) in apps.others(&self.ai.seen).into_iter().enumerate() {
                let state = match caller.read {
                    Some(secs) => words::read(secs, &zone, now),
                    None => t!("ai_access.state.connected").to_string(),
                };
                let line = blocks::AppLine {
                    id: format!("caller-{index}"),
                    name: caller.name,
                    note: None,
                    state,
                    tone: if caller.connected {
                        blocks::Tone::Good
                    } else {
                        blocks::Tone::Quiet
                    },
                };
                lines.push(line.draw(Vec::new(), cx));
            }
            if lines.is_empty() {
                let text = match apps.server() {
                    Err(error) => words::no_command(error),
                    Ok(_) if apps.looked() => t!("ai_access.none_found").to_string(),
                    Ok(_) => t!("ai_access.looking").to_string(),
                };
                lines.push(blocks::muted(text, cx));
            }
        }
        (!lines.is_empty()).then(|| blocks::apps_box(lines, cx))
    }

    /// What can be done with one application: connecting first, where it can be.
    fn ai_app_buttons(
        &self,
        row: &AppRow,
        on: bool,
        working: bool,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let app = row.app;
        let button = |act: Act, label: String, main: bool| {
            let verb = if act == Act::Connect { "on" } else { "off" };
            let variant = if main {
                MoonButtonVariant::Blue
            } else {
                MoonButtonVariant::Neutral
            };
            MoonButton::new(SharedString::from(format!("ai-{verb}-{}", app.id())))
                .variant(variant)
                .label(label)
                .disabled(working)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.ai.apps.update(cx, |apps, cx| apps.act(app, act, cx));
                }))
                .into_any_element()
        };
        let mut buttons = Vec::new();
        if on && row.connect {
            let (label, main) = blocks::connect_label(&row.state);
            buttons.push(button(Act::Connect, label, main));
        }
        if row.disconnect {
            let label = t!("ai_access.disconnect").to_string();
            buttons.push(button(Act::Disconnect, label, false));
        }
        buttons
    }

    /// Which cores AI clients read, folded to the count; nothing without cores.
    fn ai_cores_fold(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let config = &self.backend.read(cx).config;
        let allowed = |id: u64| config.ai_access.allows(id, Scope::Read);
        let total = config.servers.len();
        if total == 0 {
            return None;
        }
        let open = config.servers.iter().filter(|s| allowed(s.id)).count();
        let title = if open == total {
            t!("ai_access.cores.all")
        } else {
            t!("ai_access.cores.some")
        };
        let count = t!("ai_access.cores.count", n = open, total = total).to_string();
        let content = self.ai.cores_open.then(|| {
            let ids: Vec<u64> = config.servers.iter().map(|s| s.id).collect();
            // From the drawn state, not the callback's value: see "Select all" in `station_mcp`.
            let all = blocks::core_tick(
                "ai-core-all",
                t!("station_mcp.select_all").to_string(),
                open == total,
                open > 0 && open < total,
                cx.listener(move |this, _: &bool, _, cx| {
                    this.ai_set_cores(ids.clone(), open != total, cx);
                }),
                cx,
            );
            let each = config.servers.iter().map(|server| {
                let id = server.id;
                blocks::core_tick(
                    &format!("ai-core-{id}"),
                    server.name.clone(),
                    allowed(id),
                    false,
                    cx.listener(move |this, on: &bool, _, cx| {
                        this.ai_set_cores(vec![id], *on, cx);
                    }),
                    cx,
                )
            });
            blocks::core_ticks(all, each.collect(), cx)
        });
        let toggle = cx.listener(|this, _: &(), _, cx| {
            this.ai.cores_open = !this.ai.cores_open;
            cx.notify();
        });
        let title = title.to_string();
        Some(blocks::fold("ai-cores", title, count, content, toggle, cx))
    }

    /// Let AI clients read these cores, or keep them from it.
    fn ai_set_cores(&mut self, cores: Vec<u64>, on: bool, cx: &mut Context<Self>) {
        self.ai_change(cx, move |ai| {
            for core in cores {
                ai.set_scopes(core, if on { vec![Scope::Read] } else { Vec::new() });
            }
        });
    }

    /// What an application not listed has to be given, folded.
    fn ai_other_fold(&self, cx: &Context<Self>) -> AnyElement {
        let content = self.ai.other_open.then(|| self.ai_other_lines(cx));
        let toggle = cx.listener(|this, _: &(), _, cx| {
            this.ai.other_open = !this.ai.other_open;
            cx.notify();
        });
        let title = t!("ai_access.other.title").to_string();
        let hint = t!("ai_access.other.hint").to_string();
        blocks::fold("ai-other", title, hint, content, toggle, cx)
    }

    /// The content of [`Self::ai_other_fold`].
    fn ai_other_lines(&self, cx: &Context<Self>) -> AnyElement {
        let server = match self.ai.apps.read(cx).server() {
            Ok(server) => server,
            Err(error) => return blocks::muted(words::no_command(error), cx),
        };
        let json = server.mcp_servers_json();
        let ask = t!("ai_access.other.ask_text", json = json).to_string();
        let program = server.program().to_owned();
        let args = server.args().join(" ");
        let command = manual_command(server);
        let copied = [
            ("ask", t!("ai_access.other.ask"), false, ask),
            ("program", t!("ai_access.other.program"), true, program),
            ("args", t!("ai_access.other.args"), true, args),
            ("json", t!("ai_access.other.json"), false, json),
            ("command", t!("ai_access.other.command"), false, command),
        ];
        let mut lines: Vec<AnyElement> = Vec::new();
        for (id, label, shown, text) in copied {
            let value = shown.then(|| text.clone());
            let copy = MoonButton::new(SharedString::from(format!("ai-copy-{id}")))
                .label(t!("settings.copy").to_string())
                .on_click(cx.listener(move |this, _, _, cx| this.ai_copy(text.clone(), cx)))
                .into_any_element();
            lines.push(blocks::other_line(id, label.to_string(), value, copy, cx));
        }
        let server = server.clone();
        let show = MoonButton::new("ai-show-bundle")
            .label(t!("ai_access.other.show").to_string())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.ai_show_bundle(server.clone(), cx);
            }))
            .into_any_element();
        let label = t!("ai_access.other.bundle").to_string();
        lines.push(blocks::other_line("bundle", label, None, show, cx));
        v_flex().w_full().children(lines).into_any_element()
    }
}

#[cfg(test)]
mod tests;
