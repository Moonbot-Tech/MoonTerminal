//! The "core on this computer" branch: its card on the start screen, the steps of its install and
//! the result. The install itself is `backend::local_core`.
//!
//! On Windows the install goes on as one on a server does — the exchange, the keys, the login —
//! over the core's own pipe, so its screens are the server install's (`new_core`). On Linux a core
//! installed without the demo has no exchange: the terminal has no way to give it the user's keys,
//! so the card says so before the install and the result says what to do instead.

use gpui::*;
use moon_remote::core_move::CoreVersion;
use moon_ui::{MoonButton, MoonCheckbox, MoonPalette, h_flex, rgba_from, v_flex};
use rust_i18n::t;

use super::move_core::steps::{step_list, step_row};
use super::render::{Screen, note};
use super::start::demo_tick;
use super::{Branch, ConnectWizardView};
use crate::backend::connect_ai::After;
use crate::backend::core_move::StepState;
use crate::backend::core_new::NewPhase;
use crate::design;

impl ConnectWizardView {
    /// The card of a core on this computer. Its ticks show while it is picked: they say nothing for
    /// any other way to connect. On a computer that cannot run the core the card stays, cannot be
    /// picked and says why, so nobody is surprised by it after a download.
    pub(super) fn local_option(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(reason) = self.backend.read(cx).local_core_unfit() {
            let card = self.option(
                Branch::Local,
                t!("connect_wizard.local.title").to_string(),
                reason,
                None,
                cx,
            );
            return card.disabled(true).into_any_element();
        }
        self.available_local_option(cx)
    }

    /// The install card on a supported computer, with options only while selected.
    pub(super) fn available_local_option(&self, cx: &mut Context<Self>) -> AnyElement {
        let card = self.option(
            Branch::Local,
            t!("connect_wizard.local.title").to_string(),
            t!("connect_wizard.local.desc").to_string(),
            None,
            cx,
        );
        if self.choice != Branch::Local {
            return card.into_any_element();
        }
        let demo = demo_tick(
            MoonCheckbox::new("cw-local-demo")
                .checked(self.local_demo)
                .on_change(cx.listener(|this, on: &bool, _, cx| {
                    this.local_demo = *on;
                    cx.notify();
                })),
            if self.local_demo {
                t!("connect_wizard.start.demo_desc").to_string()
            } else if cfg!(windows) {
                t!("connect_wizard.local.keys_desc").to_string()
            } else {
                t!("connect_wizard.local.no_demo_desc").to_string()
            },
            cx,
        );
        // A core with no exchange answers no question worth asking.
        let ai = traded(self.local_demo).then(|| self.ai_tick(cx)).flatten();
        card.child(demo)
            .child(self.version_choice(cx).pt(design::ui_px(cx, 8.0)))
            .children(ai.map(|ai| div().pt(design::ui_px(cx, 8.0)).child(ai)))
            .into_any_element()
    }

    /// Install a core on this computer as the card is ticked.
    pub(super) fn install_here(
        &mut self,
        start: impl FnOnce(&mut crate::Backend, bool, CoreVersion, &mut Context<crate::Backend>),
        cx: &mut Context<Self>,
    ) {
        if !self.begin_install(cx) {
            return;
        }
        let demo = self.local_demo;
        self.backend
            .update(cx, |b, cx| start(b, demo, self.version, cx));
        // Another install still under way keeps its place: show that one.
        let local = self
            .backend
            .read(cx)
            .core_new
            .as_ref()
            .is_some_and(|job| job.local);
        if local {
            self.ai_go(traded(demo).then_some(After::Install), cx);
        }
        self.branch = Some(if local {
            Branch::Local
        } else {
            Branch::NewCore
        });
        cx.notify();
    }

    /// Recovery is a separate choice because the existing core cannot confirm its release channel.
    #[cfg(windows)]
    pub(super) fn existing_local(&self, port: u16, cx: &mut Context<Self>) -> Screen {
        use crate::backend::core_new::NewCommand;
        let answer = |id: &'static str, label: String, resume: bool| {
            div().debug_selector(move || id.into()).child(
                MoonButton::new(id)
                    .size(design::CONTROL_TIER)
                    .label(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.command(NewCommand::LocalChoice { resume }, cx);
                    }))
                    .render(),
            )
        };
        let install = match self.install_version(cx) {
            CoreVersion::Stable => t!("connect_wizard.local.add_stable"),
            CoreVersion::Test => t!("connect_wizard.local.add_test"),
        };
        Screen::new(t!("connect_wizard.local.found", port = port))
            .sub(t!("connect_wizard.local.existing"))
            .child(
                super::render::buttons(cx)
                    .child(answer(
                        "cw-resume-local",
                        t!("connect_wizard.local.resume").to_string(),
                        true,
                    ))
                    .child(answer("cw-separate-local", install.to_string(), false)),
            )
            .left(self.back_button(cx))
    }

    /// Where the install stands.
    pub(super) fn local_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Screen {
        // The Windows install runs the server install's steps, so it shows its screens.
        if cfg!(windows) && self.backend.read(cx).core_new.is_some() {
            return self.new_core_screen(window, cx);
        }
        let job = self.backend.read(cx).core_new.as_ref();
        let Some((phase, uid, demo, version)) =
            job.map(|job| (job.phase.clone(), job.uid, job.demo, job.version))
        else {
            // The core was deleted from its card meanwhile.
            self.version = CoreVersion::default();
            self.branch = None;
            return self.start_screen(cx);
        };
        let retry = |cx: &mut Context<Self>| {
            retry_button(cx, |this, cx| {
                this.backend.update(cx, |b, cx| b.local_install_retry(cx));
            })
        };
        let remove = |cx: &mut Context<Self>| {
            MoonButton::new("cw-local-remove")
                .size(design::CONTROL_TIER)
                .label(t!("connect_wizard.local.remove").to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.backend.update(cx, |b, cx| b.local_install_remove(cx));
                }))
                .render()
        };
        let ai = self.ai_waiting(cx);
        let running = Screen::new(t!("connect_wizard.install.title"))
            .sub(t!("connect_wizard.install.sub"))
            .child(steps(&phase, demo, version, ai.clone(), cx));
        let stopped =
            |title: String| Screen::new(title).child(steps(&phase, demo, version, ai.clone(), cx));
        match &phase {
            NewPhase::Done => {
                let mut screen = Screen::new(if demo {
                    t!("connect_wizard.done.title")
                } else {
                    t!("connect_wizard.local.done_no_exchange")
                });
                if let Some(uid) = uid {
                    screen = screen.child(self.local_result(uid, demo, cx));
                }
                screen = screen.maybe_child(self.ai_result(cx));
                screen
                    .left(self.again_button(cx))
                    .right(self.finish_button(cx))
            }
            NewPhase::Removed => {
                Screen::new(t!("connect_wizard.local.removed")).right(self.again_button(cx))
            }
            NewPhase::Removing => Screen::new(t!("local_core.state.removing")),
            NewPhase::Failed { .. } => {
                let failed = stopped(t!("connect_wizard.failed.title").to_string());
                // Nothing of it is left on this computer: the same install again.
                failed
                    .left(self.back_button(cx))
                    .right(retry_button(cx, move |this, cx| {
                        if this.accept_eula(cx) {
                            this.backend
                                .update(cx, |b, cx| b.local_install(demo, version, cx));
                        }
                    }))
            }
            NewPhase::Stuck { .. } => stopped(t!("connect_wizard.local.stuck").to_string())
                .left(remove(cx))
                .right(retry(cx)),
            NewPhase::Unreachable => stopped(t!("connect_wizard.unreachable.title").to_string())
                .left(remove(cx))
                .right(retry(cx)),
            _ => running,
        }
    }

    /// The installed core: its name and the mode it trades in, as the core itself reports it; or,
    /// without the demo, why it does not trade and what to do about that.
    fn local_result(&self, uid: u64, demo: bool, cx: &App) -> AnyElement {
        let b = self.backend.read(cx);
        let name = b
            .config
            .servers
            .iter()
            .find(|row| row.uid == uid)
            .map(|row| row.name.clone())
            .unwrap_or_default();
        let emulator = b
            .session
            .store()
            .core(uid)
            .and_then(|core| core.client_settings.as_ref())
            .map(|settings| settings.emu_mode);
        let p = MoonPalette::active(cx);
        let mode = match emulator {
            _ if !demo => (t!("connect_wizard.local.mode_none"), p.text),
            Some(true) => (t!("connect_wizard.local.mode_emulator"), p.green_text),
            Some(false) => (t!("connect_wizard.local.mode_real"), p.red_text),
            None => (t!("connect_wizard.local.mode_pending"), p.text_muted),
        };
        let row = |label: String, value: String, color: u32| {
            h_flex()
                .flex_wrap()
                .gap(design::ui_px(cx, 10.0))
                .child(
                    div()
                        .w(design::font_w_px(cx, super::done::LABEL_W))
                        .text_color(rgba_from(p.text_soft, 1.0))
                        .child(label),
                )
                .child(
                    div()
                        .min_w(px(0.0))
                        .text_color(rgba_from(color, 1.0))
                        .child(value),
                )
        };
        let mut result = v_flex()
            .gap(design::ui_px(cx, 6.0))
            .child(row(
                t!("connect_wizard.done.name").to_string(),
                format!("{name}, {}", t!("connect_wizard.local.here")),
                p.text,
            ))
            .child(row(
                t!("connect_wizard.done.mode").to_string(),
                mode.0.to_string(),
                mode.1,
            ));
        if !demo {
            result = result.child(
                div()
                    .pt(design::ui_px(cx, 8.0))
                    .child(t!("connect_wizard.local.no_exchange").to_string()),
            );
        }
        result
            .child(note(t!("connect_wizard.local.manage"), cx).pt(design::ui_px(cx, 8.0)))
            .into_any_element()
    }
}

/// Whether a core installed with the demo ticked as `demo` gets an exchange: the demo's, or on
/// Windows the one the user picks after the install.
fn traded(demo: bool) -> bool {
    demo || cfg!(windows)
}

/// "Try again", which does `again`.
fn retry_button(
    cx: &mut Context<ConnectWizardView>,
    again: impl Fn(&mut ConnectWizardView, &mut Context<ConnectWizardView>) + 'static,
) -> AnyElement {
    MoonButton::new("cw-local-retry")
        .primary()
        .size(design::CONTROL_TIER)
        .label(t!("connect_wizard.local.retry").to_string())
        .on_click(cx.listener(move |this, _, _, cx| {
            again(this, cx);
        }))
        .render()
        .into_any_element()
}

/// The install's steps at `phase`. A core without the demo has no exchange to log in to, so its
/// install ends with the start.
/// `ai` is the step of the application connected after the core.
fn steps(
    phase: &NewPhase,
    demo: bool,
    version: CoreVersion,
    ai: Option<String>,
    cx: &App,
) -> AnyElement {
    let (at, error) = match phase {
        NewPhase::Starting => (1, None),
        NewPhase::Connecting { .. } => (2, None),
        NewPhase::Stuck { error, .. } => (1, error.clone()),
        NewPhase::Unreachable => (2, Some(t!("connect_wizard.local.unreachable").to_string())),
        NewPhase::Failed { reason } => (0, Some(reason.clone())),
        _ => (0, None),
    };
    let rows = [
        (
            t!("connect_wizard.local.step.install"),
            match version {
                CoreVersion::Stable => t!("connect_wizard.local.step.installing"),
                CoreVersion::Test => t!("connect_wizard.local.step.installing_test"),
            },
        ),
        // Shown on Linux alone: the Windows install shows the server install's screens.
        (
            t!("connect_wizard.local.step.start"),
            t!("connect_wizard.local.step.starting"),
        ),
        (
            t!("connect_wizard.local.step.connect"),
            t!("connect_wizard.local.step.connecting"),
        ),
    ];
    let p = MoonPalette::active(cx);
    let shown = if demo { rows.len() } else { rows.len() - 1 };
    let mut list = step_list(p, cx);
    for (i, (title, doing)) in rows.into_iter().take(shown).enumerate() {
        let (state, detail) = match (i.cmp(&at), &error) {
            (std::cmp::Ordering::Less, _) => (StepState::Done, None),
            (std::cmp::Ordering::Equal, Some(error)) => (StepState::Failed, Some(error.clone())),
            (std::cmp::Ordering::Equal, None) => (StepState::Running, Some(doing.to_string())),
            (std::cmp::Ordering::Greater, _) => (StepState::Waiting, None),
        };
        list = list.child(step_row(i, title.to_string(), state, detail, None, p, cx));
    }
    if let Some(title) = ai {
        let later = t!("connect_wizard.ai.later").to_string();
        let waiting = StepState::Waiting;
        list = list.child(step_row(shown, title, waiting, Some(later), None, p, cx));
    }
    list.into_any_element()
}
