//! "Connect AI" in the wizard: the tick on the screen where the user decides, and what is left for
//! him to do once the core is connected. The connecting itself is `backend::connect_ai`, the
//! applications and their words `backend::ai_apps`.
//!
//! With a station set up in this terminal the wizard says nothing of AI: AI clients go through one
//! thing only, and leaving the station is confirmed on the AI access page.

use std::time::Duration;

use gpui::*;
use moon_ai::mcp::local::ClientSeen;
use moon_core::ai_clients::AiApp;
use moon_core::util::display_time::zone_or_utc;
use moon_core::util::time::now_unix_ms_i64;
use moon_ui::{
    MoonButton, MoonCheckbox, MoonGroupBox, MoonSelect, MoonSelectItem, MoonSelectState, h_flex,
    v_flex,
};
use rust_i18n::t;

use super::ConnectWizardView;
use super::render::note;
use crate::Backend;
use crate::backend::ai_access::{AiAccessState, server_command};
use crate::backend::ai_apps::{AiApps, AppState, words};
use crate::backend::connect_ai::{After, ConnectAi};
use crate::backend::station::known_cached as through_station;
use crate::design;
use crate::settings::Tab;
use crate::settings::ai_access::blocks::{AppLine, Tone, other_line, question_box, tone};

/// How often the result looks who has called. Nothing announces a call.
const SEEN_EVERY: Duration = Duration::from_secs(2);
/// Width of the list of applications, unscaled and font-scaled.
const LIST_W: f32 = 210.0;

/// The wizard's side of it.
pub(super) struct AiPart {
    apps: Entity<AiApps>,
    /// "Connect AI" is ticked.
    on: bool,
    /// The application picked, among those found here and "another one".
    pick: Entity<MoonSelectState<AiApp>>,
    /// What `pick` was last filled with, each under the name it was given.
    listed: Vec<(AiApp, String)>,
    /// Who had called when last looked.
    seen: Vec<ClientSeen>,
    /// Looks again while a result is on screen.
    watch: Option<Task<()>>,
}

impl AiPart {
    /// Look what is installed here, unless a station already answers AI clients. A wizard opened
    /// again over an application being connected goes on with that one's list.
    pub(super) fn new(
        backend: &Entity<Backend>,
        window: &mut Window,
        cx: &mut Context<ConnectWizardView>,
    ) -> Self {
        let going = backend.read(cx).connect_ai.as_ref();
        let going = going.map(|goal| goal.read(cx).apps().clone());
        let apps = going.unwrap_or_else(|| cx.new(|_| AiApps::new(server_command())));
        if !through_station() {
            apps.update(cx, |apps, cx| apps.scan(cx));
        }
        cx.observe(&apps, |_, _, cx| cx.notify()).detach();
        // The user comes back from the window where he was asked to confirm.
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active()
                && let Some(goal) = this.backend.read(cx).connect_ai.clone()
            {
                let apps = goal.read(cx).apps().clone();
                apps.update(cx, |apps, cx| apps.recheck(cx));
            }
        })
        .detach();
        Self {
            apps,
            on: true,
            pick: cx.new(|cx| MoonSelectState::new(Vec::new(), None, window, cx)),
            listed: Vec::new(),
            seen: Vec::new(),
            watch: None,
        }
    }
}

/// The name of `app` as the wizard lists it.
fn name(app: AiApp) -> String {
    match app {
        AiApp::Other => t!("ai_access.other.title").to_string(),
        app => app.name().to_owned(),
    }
}

/// What the select offers for the applications `found`, "another one" last, named in the language now
/// on screen.
fn offered(found: impl IntoIterator<Item = AiApp>) -> Vec<(AiApp, String)> {
    let all = found.into_iter().chain([AiApp::Other]);
    all.map(|app| (app, name(app))).collect()
}

impl ConnectWizardView {
    /// Give the select what the look has found, the first of it picked. Called before every draw: the
    /// select keeps the names it was given, and the language may change on any step.
    pub(super) fn ai_list(&mut self, cx: &mut Context<Self>) {
        let apps = self.ai.apps.read(cx);
        if !apps.looked() {
            return;
        }
        let offered = offered(apps.rows(&[]).iter().map(|row| row.app));
        if offered == self.ai.listed {
            return;
        }
        let first = offered[0].0;
        self.ai.pick.update(cx, |pick, cx| {
            let items = offered.iter();
            let items = items.map(|(app, name)| MoonSelectItem::new(*app, name.clone()));
            pick.set_items(items.collect::<Vec<_>>(), cx);
            if pick.selected_value().is_none() {
                pick.set_selected_value(&first);
            }
        });
        self.ai.listed = offered;
    }

    /// The applications already connected to this terminal while it answers them.
    fn ai_connected(&self, cx: &App) -> Vec<String> {
        let b = self.backend.read(cx);
        if b.ai_access_state() != AiAccessState::On {
            return Vec::new();
        }
        let rows = self.ai.apps.read(cx).rows(&b.ai_clients_seen());
        let connected = rows.into_iter().filter(|row| row.state.is_connected());
        connected.map(|row| name(row.app)).collect()
    }

    /// The tick with the application beside it, or one line when an application is connected
    /// already; `None` where AI goes through a station.
    pub(super) fn ai_tick(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if through_station() {
            return None;
        }
        // Nothing can be connected to this copy of the terminal, whatever is picked.
        if let Err(error) = self.ai.apps.read(cx).server() {
            let line = words::no_command(error);
            return Some(note(line, cx).into_any_element());
        }
        let connected = self.ai_connected(cx);
        if !connected.is_empty() {
            let line = t!("connect_wizard.ai.already", apps = connected.join(", "));
            return Some(note(line, cx).into_any_element());
        }
        let tick = MoonCheckbox::new("cw-ai")
            .checked(self.ai.on)
            .label(t!("connect_wizard.ai.connect").to_string())
            .on_change(cx.listener(|this, on: &bool, _, cx| {
                this.ai.on = *on;
                cx.notify();
            }));
        let select = div().w(design::font_w_px(cx, LIST_W)).child(
            MoonSelect::new(&self.ai.pick)
                .id("cw-ai-app")
                .placeholder(t!("ai_access.looking").to_string())
                .disabled(!self.ai.on || self.ai.listed.is_empty())
                .menu_width(design::font_w(cx, LIST_W)),
        );
        let row = h_flex()
            .flex_wrap()
            .items_center()
            .gap(design::ui_px(cx, 10.0))
            .child(tick)
            .child(select);
        Some(
            v_flex()
                .debug_selector(|| "cw-ai-tick".into())
                .gap(design::ui_px(cx, 2.0))
                .child(row)
                .child(note(t!("connect_wizard.ai.note"), cx))
                .into_any_element(),
        )
    }

    /// The user goes ahead with a core: take the wish with it, or none. `after` is `None` for a core
    /// the tick is not offered for. Whatever an earlier run still wished for is settled by this one.
    pub(super) fn ai_go(&mut self, after: Option<After>, cx: &mut Context<Self>) {
        let wanted = self.ai.on
            && !through_station()
            && self.ai.apps.read(cx).server().is_ok()
            && self.ai_connected(cx).is_empty();
        let app = self.ai.pick.read(cx).selected_value().copied();
        let goal = after.filter(|_| wanted).map(|after| {
            let (backend, apps) = (self.backend.clone(), self.ai.apps.clone());
            cx.new(|cx| ConnectAi::new(&backend, apps, app, after, cx))
        });
        self.ai.watch = None;
        self.backend.update(cx, |b, cx| {
            b.connect_ai = goal;
            // A core that was connected before is there at once, and nothing else would say so.
            cx.notify();
        });
    }

    /// The user gave up the core the wish was for.
    pub(super) fn ai_cancel(&mut self, cx: &mut Context<Self>) {
        self.backend.update(cx, |b, _| b.connect_ai = None);
    }

    /// Put the finished wish away: the user is done with its core. One still under way ends by
    /// itself.
    pub(super) fn ai_forget(&mut self, cx: &mut Context<Self>) {
        self.ai.watch = None;
        self.backend.update(cx, |b, cx| {
            let done = |goal: &Entity<ConnectAi>| goal.read(cx).settled(cx);
            if b.connect_ai.as_ref().is_some_and(done) {
                b.connect_ai = None;
            }
        });
    }

    /// The step of the application waiting for the core, for the list of the install's steps.
    pub(super) fn ai_waiting(&self, cx: &App) -> Option<String> {
        let goal = self.backend.read(cx).connect_ai.as_ref()?.read(cx);
        if goal.demo().is_some() {
            return None;
        }
        let step = match goal.app() {
            Some(app) => t!("connect_wizard.ai.step", app = name(app)),
            None => t!("connect_wizard.ai.connect"),
        };
        Some(step.to_string())
    }

    /// Look who has called for as long as a result is shown; a connected application may call many
    /// times a minute, and only a line that changes is drawn again.
    fn ai_watch(&mut self, cx: &mut Context<Self>) {
        if self.ai.watch.is_some() {
            return;
        }
        self.ai.seen = self.backend.read(cx).ai_clients_seen();
        self.ai.watch = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(SEEN_EVERY).await;
                let shown = this.update(cx, |this, cx| {
                    let b = this.backend.read(cx);
                    let shown = b.connect_ai.as_ref().filter(|_| this.branch.is_some());
                    let Some(goal) = shown else {
                        this.ai.watch = None;
                        return false;
                    };
                    let seen = b.ai_clients_seen();
                    let apps = goal.read(cx).apps().read(cx);
                    let before = &this.ai.seen;
                    let changed = apps.rows(&seen) != apps.rows(before)
                        || apps.others(&seen) != apps.others(before);
                    this.ai.seen = seen;
                    if changed {
                        cx.notify();
                    }
                    true
                });
                if !matches!(shown, Ok(true)) {
                    return;
                }
            }
        }));
    }

    /// What the user still has to do for the AI application, under the connected core; `None` when
    /// the tick was off.
    pub(super) fn ai_result(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let goal = self.backend.read(cx).connect_ai.clone()?;
        let demo = goal.read(cx).demo()?;
        self.ai_watch(cx);
        let app = goal.read(cx).app()?;
        // Whether there is somebody to ask, now or after the user's own step.
        let (lines, ask) = match self.backend.read(cx).ai_access_state() {
            AiAccessState::Failed => {
                let line = AppLine {
                    id: "cw-access".into(),
                    name: name(app),
                    note: None,
                    state: t!("ai_access.not_started").to_string(),
                    tone: Tone::Bad,
                };
                (
                    vec![line.draw(vec![self.ai_again(&goal, false, cx)], cx)],
                    false,
                )
            }
            // The user switched it off since, on the AI access page: nobody reads anything now.
            AiAccessState::Off => {
                let line = AppLine {
                    id: "cw-access".into(),
                    name: name(app),
                    note: None,
                    state: t!("ai_access.state.off").to_string(),
                    tone: Tone::Quiet,
                };
                (vec![line.draw(Vec::new(), cx)], false)
            }
            AiAccessState::On if app == AiApp::Other => {
                (self.ai_other(goal.read(cx).apps(), cx), true)
            }
            AiAccessState::On => self.ai_app(&goal, app, cx),
        };
        let mut result = v_flex()
            .w_full()
            .min_w(px(0.0))
            .pt(design::ui_px(cx, 8.0))
            .gap(design::ui_px(cx, 10.0))
            .child(
                MoonGroupBox::new("cw-ai-result")
                    .padding(14.0)
                    .gap(10.0)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t!("ai_access.title").to_string()),
                    )
                    .child(v_flex().w_full().min_w(px(0.0)).children(lines)),
            );
        if ask {
            let question = if demo {
                t!("connect_wizard.ai.question_demo")
            } else {
                t!("ai_access.question")
            }
            .to_string();
            let label = t!("ai_access.copy_question").to_string();
            let copy = copy_button("question", label, question.clone());
            result = result.child(question_box(question, copy, cx));
        }
        let settings = MoonButton::new("cw-ai-settings")
            .label(t!("connect_wizard.ai.settings").to_string())
            .on_click(cx.listener(|this, _, window, cx| {
                // Not the wizard: a window closes with its owner, and Settings may hold a draft.
                let main = this.backend.read(cx).group_windows.values().next();
                let main = main.map(|main| AnyWindowHandle::from(*main));
                crate::settings::open_on_tab(
                    this.backend.clone(),
                    main,
                    window.display(cx).map(|display| display.id()),
                    Tab::AiAccess,
                    cx,
                );
            }))
            .render();
        Some(result.child(h_flex().child(settings)).into_any_element())
    }

    /// How `app` stands, as a line, and whether it can be asked something now or after the user's
    /// own step.
    fn ai_app(&self, goal: &Entity<ConnectAi>, app: AiApp, cx: &App) -> (Vec<AnyElement>, bool) {
        let zone = zone_or_utc(self.backend.read(cx).header_clock_zone());
        let now = now_unix_ms_i64() / 1000;
        let apps = goal.read(cx).apps().read(cx);
        let state = match apps.server() {
            Err(error) => AppState::Failed(words::no_command(error)),
            Ok(_) => {
                let mut rows = apps.rows(&self.ai.seen).into_iter();
                let row = rows.find(|row| row.app == app);
                row.map_or(AppState::Absent, |row| row.state)
            }
        };
        let buttons = match &state {
            AppState::Failed(_) | AppState::Absent => vec![self.ai_again(goal, false, cx)],
            AppState::Confirm => vec![self.ai_again(goal, true, cx)],
            _ => Vec::new(),
        };
        let line = AppLine {
            id: app.id().to_owned(),
            name: name(app),
            note: words::note(app, &state),
            tone: tone(&state),
            state: words::state(app, &state, &zone, now),
        };
        let ask = state.is_connected() || state == AppState::Unknown;
        (vec![line.draw(buttons, cx)], ask)
    }

    /// "Try again", or "Open again" where the application waits for an answer in its window.
    fn ai_again(&self, goal: &Entity<ConnectAi>, open: bool, cx: &App) -> AnyElement {
        let label = if open {
            t!("connect_wizard.ai.open_again")
        } else {
            t!("connect_wizard.local.retry")
        };
        let working = goal.read(cx).apps().read(cx).working();
        let goal = goal.clone();
        MoonButton::new("cw-ai-again")
            .label(label.to_string())
            .disabled(working)
            .on_click(move |_, _, cx| goal.update(cx, |goal, cx| goal.again(cx)))
            .render()
            .into_any_element()
    }

    /// What an application set up by hand is given, and whoever has called since.
    fn ai_other(&self, apps: &Entity<AiApps>, cx: &App) -> Vec<AnyElement> {
        let apps = apps.read(cx);
        let server = match apps.server() {
            Ok(server) => server,
            Err(error) => {
                return vec![note(words::no_command(error), cx).into_any_element()];
            }
        };
        let json = server.mcp_servers_json();
        let ask = t!("ai_access.other.ask_text", json = json).to_string();
        let program = server.program().to_owned();
        let args = server.args().join(" ");
        let copied = [
            ("ask", t!("ai_access.other.ask"), false, ask),
            ("program", t!("ai_access.other.program"), true, program),
            ("args", t!("ai_access.other.args"), true, args),
        ];
        let mut lines: Vec<AnyElement> = copied
            .into_iter()
            .map(|(id, label, shown, text)| {
                let value = shown.then(|| text.clone());
                let copy = copy_button(id, t!("settings.copy").to_string(), text);
                other_line(id, label.to_string(), value, copy, cx)
            })
            .collect();
        let zone = zone_or_utc(self.backend.read(cx).header_clock_zone());
        let now = now_unix_ms_i64() / 1000;
        for (index, caller) in apps.others(&self.ai.seen).into_iter().enumerate() {
            let state = match caller.read {
                Some(secs) => words::read(secs, &zone, now),
                None => t!("ai_access.state.connected").to_string(),
            };
            let line = AppLine {
                id: format!("cw-caller-{index}"),
                name: caller.name,
                note: None,
                state,
                tone: if caller.connected {
                    Tone::Good
                } else {
                    Tone::Quiet
                },
            };
            lines.push(line.draw(Vec::new(), cx));
        }
        lines
    }
}

/// A button that puts `text` on the clipboard.
fn copy_button(id: &'static str, label: String, text: String) -> AnyElement {
    MoonButton::new(SharedString::from(format!("cw-ai-copy-{id}")))
        .label(label)
        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))
        .render()
        .into_any_element()
}

#[cfg(test)]
mod tests;
