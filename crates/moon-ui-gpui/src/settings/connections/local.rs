//! The part of a core's card that a core on this computer adds (`backend::local_core`): whether it
//! runs, start and stop. Deleting such a core deletes its files too.

use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::*;
use moon_core::local_core::State;
use moon_ui::{MoonButton, MoonButtonSize, MoonButtonVariant, MoonPalette, h_flex, rgba_from};
use rust_i18n::t;

use super::SettingsView;
use super::cores::{CoreAct, CoreAction};
use crate::Backend;
use crate::backend::local_core::{Exposure, LocalAct, exposure, look};
use crate::design;
use crate::settings::Tab;
use crate::settings::common::{Confirm, ConfirmBtn, ConfirmKind, confirm};

/// How often the shown core is looked at: it may end by itself.
const LOOK: Duration = Duration::from_secs(2);
/// Coins of open positions a question names; the count says how many there are.
const NAMED_COINS: usize = 5;

/// Looks at the core on this computer whose card is shown, for as long as it is shown.
pub(in crate::settings) struct LocalWatch {
    uid: u64,
    /// The backend's count of changes this watch started at: a later one is looked at at once.
    revision: u64,
    seen: Option<Result<State, String>>,
    _task: Task<()>,
}

/// What the card shows of a core on this computer.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LocalCard {
    /// What the system says of it, or why it cannot; `None` until the first look.
    pub(crate) seen: Option<Result<State, String>>,
    /// What is being done with it now.
    pub(crate) busy: Option<LocalAct>,
    /// It stops with the terminal, rather than start with the computer and live without it.
    pub(crate) stops: bool,
}

impl LocalCard {
    /// What the core does, in the user's language, and whether that needs attention.
    pub(crate) fn status(&self) -> (String, bool) {
        match (self.busy, &self.seen) {
            (Some(LocalAct::Start), _) => (t!("local_core.state.starting").to_string(), false),
            (Some(LocalAct::Stop), _) => (t!("local_core.state.stopping").to_string(), false),
            (Some(LocalAct::Restart), _) => (t!("local_core.state.restarting").to_string(), false),
            (Some(LocalAct::Remove), _) => (t!("local_core.state.removing").to_string(), false),
            (None, None) => (t!("common.loading").to_string(), false),
            (None, Some(seen)) => match seen {
                Ok(State::Listening) => (t!("local_core.state.running").to_string(), false),
                Ok(State::NotListening) => (t!("local_core.state.silent").to_string(), true),
                Ok(State::Stopped) => (t!("local_core.state.stopped").to_string(), true),
                Err(reason) => (reason.clone(), true),
            },
        }
    }

    /// The one thing the user can do about it now: start a stopped core, stop a running one.
    pub(crate) fn offers(&self) -> Option<LocalAct> {
        match (self.busy, self.seen.as_ref()?) {
            (Some(_), _) | (_, Err(_)) => None,
            (None, Ok(State::Stopped)) => Some(LocalAct::Start),
            (None, Ok(_)) => Some(LocalAct::Stop),
        }
    }

    /// The card's row: the state with its button.
    pub(super) fn render(&self, act: &CoreAct, cx: &App) -> AnyElement {
        let p = MoonPalette::active(cx);
        let (text, attention) = self.status();
        let button = |id: &'static str, label: String, action: CoreAction| {
            let act = act.clone();
            MoonButton::new(id)
                .variant(MoonButtonVariant::Neutral)
                .size(MoonButtonSize::density(cx))
                .label(label)
                .on_click(move |_, window, cx| act(action.clone(), window, cx))
                .render()
        };
        let button = match self.offers() {
            Some(LocalAct::Start) => Some(button(
                "core-card-local-start",
                t!("local_core.start").to_string(),
                CoreAction::LocalStart,
            )),
            Some(_) => Some(button(
                "core-card-local-stop",
                t!("local_core.stop").to_string(),
                CoreAction::LocalStop,
            )),
            None => None,
        };
        h_flex()
            .debug_selector(|| "core-card-local".into())
            .w_full()
            .min_w_0()
            .flex_wrap()
            .items_center()
            .gap(design::ui_px(cx, 8.0))
            .child(
                // Beside a button the state is a word or two and keeps its width: shrinking in a
                // wrapping row, it would break at every letter. A long reason stands alone.
                div()
                    .debug_selector(|| "core-card-local-state".into())
                    .map(|el| match &button {
                        Some(_) => el.flex_none(),
                        None => el.w_full().min_w_0(),
                    })
                    .when(attention, |el| el.text_color(rgba_from(p.amber, 1.0)))
                    .child(text),
            )
            .children(button)
            .into_any_element()
    }
}

/// Name a few `coins`; a count beside them says how many there are.
pub(crate) fn coins_text(coins: &[String]) -> String {
    let mut text = coins[..coins.len().min(NAMED_COINS)].join(", ");
    if coins.len() > NAMED_COINS {
        text.push('…');
    }
    text
}

/// What stopping a core would leave behind, as sentences for a question.
fn held_text(held: Option<Exposure>) -> Vec<String> {
    let Some(held) = held else {
        return vec![t!("local_core.holds.unknown").to_string()];
    };
    let mut lines = Vec::new();
    if !held.positions.is_empty() {
        lines.push(
            t!(
                "local_core.holds.positions",
                n = held.positions.len(),
                coins = coins_text(&held.positions)
            )
            .to_string(),
        );
    }
    if held.orders > 0 {
        lines.push(t!("local_core.holds.orders", n = held.orders).to_string());
    }
    lines
}

impl SettingsView {
    /// What the card of row `uid` shows of a core on this computer, `None` for any other core.
    /// Keeps the watch over it going.
    pub(super) fn local_card(&mut self, uid: u64, cx: &mut Context<Self>) -> Option<LocalCard> {
        let b = self.backend.read(cx);
        let Some(core) = b.local_core(uid).cloned() else {
            self.local_watch = None;
            return None;
        };
        let (revision, busy) = (b.local_cores.revision, b.local_cores.busy(&core));
        let stops = b.local_core_stops(uid).unwrap_or(false);
        if !self
            .local_watch
            .as_ref()
            .is_some_and(|watch| watch.uid == uid && watch.revision == revision)
        {
            let seen = self
                .local_watch
                .take()
                .filter(|watch| watch.uid == uid)
                .and_then(|watch| watch.seen);
            let task = cx.spawn(async move |this, cx| {
                loop {
                    let core = core.clone();
                    let seen = cx.background_spawn(async move { look(&core) }).await;
                    let shown = this.update(cx, |this, cx| {
                        if this.active != Tab::Cores {
                            this.local_watch = None;
                            return false;
                        }
                        if let Some(watch) = this.local_watch.as_mut()
                            && watch.seen.as_ref() != Some(&seen)
                        {
                            watch.seen = Some(seen);
                            cx.notify();
                        }
                        true
                    });
                    if !matches!(shown, Ok(true)) {
                        return;
                    }
                    cx.background_executor().timer(LOOK).await;
                }
            });
            self.local_watch = Some(LocalWatch {
                uid,
                revision,
                seen,
                _task: task,
            });
        }
        let seen = self
            .local_watch
            .as_ref()
            .and_then(|watch| watch.seen.clone());
        Some(LocalCard { seen, busy, stops })
    }

    /// The row of the selected core, when that core stands on this computer.
    pub(super) fn selected_local(&self, cx: &App) -> Option<u64> {
        let b = self.backend.read(cx);
        let rows = &b.preview.as_ref().unwrap_or(&b.config).servers;
        let uid = rows.get(self.conn_selected_index()?)?.uid;
        b.local_core(uid).map(|_| uid)
    }

    /// Do `act` with the selected core on this computer.
    pub(super) fn act_on_local(&self, act: LocalAct, window: &mut Window, cx: &mut Context<Self>) {
        let Some(uid) = self.selected_local(cx) else {
            return;
        };
        let asked_from = window.window_handle();
        self.backend
            .update(cx, |b, cx| b.local_core_act(uid, act, asked_from, cx));
    }

    /// Let the selected core on this computer stop with the terminal, or live without it. The
    /// system asks for an administrator first.
    pub(super) fn set_local_stops(&self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(uid) = self.selected_local(cx) else {
            return;
        };
        let asked_from = window.window_handle();
        self.backend
            .update(cx, |b, cx| b.local_core_set_stops(uid, on, asked_from, cx));
    }

    /// Ask before stopping the selected core, naming what it holds.
    pub(super) fn ask_stop_local(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((uid, stopped)) = self.selected_local_seen(cx) {
            ask_stop(self.backend.clone(), uid, stopped, window, cx);
        }
    }

    /// Ask before deleting the selected core with its files.
    pub(super) fn ask_remove_local(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((uid, stopped)) = self.selected_local_seen(cx) else {
            return;
        };
        ask(
            self.backend.clone(),
            uid,
            stopped,
            LocalAct::Remove,
            |_| t!("conn.card.delete_title").to_string(),
            |name| t!("local_core.ask_remove.body", name = name).to_string(),
            t!("conn.card.delete_confirm").to_string(),
            window,
            cx,
        );
    }

    /// The selected core on this computer, and whether its card saw it stopped.
    fn selected_local_seen(&self, cx: &App) -> Option<(u64, bool)> {
        let uid = self.selected_local(cx)?;
        let stopped = self
            .local_watch
            .as_ref()
            .and_then(|watch| watch.seen.as_ref())
            .is_some_and(|seen| *seen == Ok(State::Stopped));
        Some((uid, stopped))
    }
}

/// Ask in `window` before stopping the core on this computer of row `uid`, naming what it holds
/// unless it is `stopped` already. Its card asks this, and so does the tray (`window::tray`).
pub(crate) fn ask_stop(
    backend: Entity<Backend>,
    uid: u64,
    stopped: bool,
    window: &mut Window,
    cx: &mut App,
) {
    ask(
        backend,
        uid,
        stopped,
        LocalAct::Stop,
        |name| t!("local_core.ask_stop.title", name = name).to_string(),
        |_| t!("local_core.ask_stop.body").to_string(),
        t!("local_core.ask_stop.confirm").to_string(),
        window,
        cx,
    );
}

/// Ask in `window` before `act`, which stops the core of row `uid`; `title` and `body` are given its
/// name, and what it holds follows unless it is `stopped` already. Yes does `act`, and a failure is
/// told in `window`.
fn ask(
    backend: Entity<Backend>,
    uid: u64,
    stopped: bool,
    act: LocalAct,
    title: impl Fn(&str) -> String,
    body: impl Fn(&str) -> String,
    yes: String,
    window: &mut Window,
    cx: &mut App,
) {
    let b: &Backend = backend.read(cx);
    let name = b
        .config
        .servers
        .iter()
        .find(|row| row.uid == uid)
        .map(|row| row.name.clone())
        .unwrap_or_default();
    let mut text = vec![body(&name)];
    if !stopped {
        text.extend(held_text(b.session.store().core(uid).and_then(exposure)));
    }
    confirm(
        window,
        cx,
        Confirm {
            title: title(&name),
            body: text.join("\n\n"),
            buttons: vec![
                ConfirmBtn {
                    label: t!("conn.card.cancel").to_string(),
                    kind: ConfirmKind::Cancel,
                    on: Rc::new(|_, _| {}),
                },
                ConfirmBtn {
                    label: yes,
                    kind: ConfirmKind::DangerSolid,
                    on: Rc::new(move |window, app| {
                        let asked_from = window.window_handle();
                        backend.update(app, |b, cx| b.local_core_act(uid, act, asked_from, cx));
                    }),
                },
            ],
        },
    );
}

#[cfg(test)]
mod tests;
