//! The "move a core to a Linux server" branch: which core, the server (the same step a new core
//! has), the move, and the result. The move itself is the backend's (`backend::core_move`): the
//! settings snapshot, the report database from the replica, the install without a start, the old
//! core's stop, the new core's start, the strategies, and the switch of this terminal and the
//! station. These screens show its phases and pass the user's answers to it.

use gpui::*;
use moon_remote::core_move::CoreVersion;
use moon_remote::ssh::Target;
use moon_ui::{
    MoonAlert, MoonButton, MoonCheckbox, MoonPalette, MoonSelectableCard, MoonSpinner, h_flex,
    rgba_from, v_flex,
};
use rust_i18n::t;

use super::ConnectWizardView;
use super::render::{Screen, note};
use crate::backend::core_move::{
    Command, FailOutcome, MoveForm, MovePhase, Review, StaleStream, StepId, StepState,
};
use crate::design;

pub(super) mod steps;

impl ConnectWizardView {
    pub(super) fn move_screen(&mut self, cx: &mut Context<Self>) -> Screen {
        let Some(uid) = self.move_uid else {
            return self.move_pick_screen(cx);
        };
        let phase = self
            .backend
            .read(cx)
            .core_moves
            .get(uid)
            .map(|job| job.phase.clone());
        match phase {
            None if !self.move_at_server => self.move_pick_screen(cx),
            None => self.move_server_screen(uid, cx),
            Some(phase) => {
                let mut screen = self.move_phase_screen(uid, phase, cx);
                if let Some(job) = self.backend.read(cx).core_moves.get(uid) {
                    if job.phase.busy()
                        && let Some(orders) = &job.orders
                    {
                        screen = screen.child(MoonAlert::warning("move-orders", orders.clone()));
                    }
                    if let Some(startup) = &job.auto_start {
                        screen =
                            screen.child(MoonAlert::warning("move-autostart", startup.clone()));
                    }
                    if let Some(cleanup) = &job.cleanup_warning {
                        screen =
                            screen.child(MoonAlert::warning("cw-move-cleanup", cleanup.clone()));
                    }
                    if matches!(job.phase, MovePhase::Done { .. }) {
                        let status = job
                            .station
                            .clone()
                            .unwrap_or_else(|| t!("core_move.station.wait").to_string());
                        screen = screen.child(note(status, cx));
                    }
                }
                screen
            }
        }
    }

    /// Which core moves, and what moves with it.
    fn move_pick_screen(&mut self, cx: &mut Context<Self>) -> Screen {
        let cores = {
            let b = self.backend.read(cx);
            let venues = b.session.core_venues();
            let cores: Vec<(u64, String, Option<String>)> = b
                .config
                .servers
                .iter()
                .filter(|s| s.uid != 0)
                .map(|s| {
                    (
                        s.uid,
                        s.name.clone(),
                        venues.get(&s.id).map(crate::controls::venue_label),
                    )
                })
                .collect();
            cores
        };
        let mut list = v_flex().gap(design::ui_px(cx, 6.0));
        for (uid, name, venue) in cores {
            list = list.child(
                MoonSelectableCard::new(SharedString::from(format!("cw-move-core-{uid}")))
                    .selected(self.move_uid == Some(uid))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.pick_move_core(uid, window, cx);
                    }))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap(design::ui_px(cx, 8.0))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
                            .children(venue.map(|v| note(v, cx))),
                    ),
            );
        }
        let picked = self.move_uid.is_some();
        Screen::new(t!("connect_wizard.move.pick_title"))
            .sub(t!("connect_wizard.move.pick_sub"))
            .child(list)
            .child(
                div()
                    .pt(design::ui_px(cx, 6.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t!("connect_wizard.move.all_title").to_string()),
            )
            .child(what_moves(cx))
            .left(self.back_button(cx))
            .right(
                MoonButton::new("cw-move-next")
                    .primary()
                    .size(design::CONTROL_TIER)
                    .disabled(!picked)
                    .label(t!("connect_wizard.move.next").to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.move_uid.is_some() {
                            this.move_at_server = true;
                            this.error = None;
                            cx.notify();
                        }
                    }))
                    .render(),
            )
    }

    /// Prefer the pending move after a detour to another form. Only the same draft keeps its pick.
    pub(super) fn move_version(&self, uid: u64, cx: &App) -> CoreVersion {
        self.backend
            .read(cx)
            .core_moves
            .get(uid)
            .map(|job| job.version)
            .or_else(|| (self.move_uid == Some(uid)).then_some(self.version))
            .unwrap_or_default()
    }

    /// Pick the core to move; the server step offers a folder named after it.
    fn pick_move_core(&mut self, uid: u64, window: &mut Window, cx: &mut Context<Self>) {
        let name = self
            .backend
            .read(cx)
            .config
            .servers
            .iter()
            .find(|s| s.uid == uid)
            .map(|s| s.name.clone())
            .unwrap_or_default();
        if self.move_uid != Some(uid) {
            self.version = self.move_version(uid, cx);
            self.server.fingerprint_ok = false;
        }
        self.move_uid = Some(uid);
        self.server.set_dir(&default_dir(&name), window, cx);
        cx.notify();
    }

    /// The server form, before anything is asked of the server.
    fn move_server_screen(&mut self, uid: u64, cx: &mut Context<Self>) -> Screen {
        let form = self.server.render(
            |this: &mut Self, on, _| this.server.by_key = on,
            |this: &mut Self, window, cx| this.browse_key(window, cx),
            cx,
        );
        let form = form.child(self.version_choice(cx));
        let egress = super::server::field(
            "cw-move-egress",
            t!("connect_wizard.move.egress"),
            &self.move_egress,
            false,
            cx,
        );
        Screen::new(t!("connect_wizard.server.title"))
            .sub(t!("connect_wizard.move.server_sub"))
            .child(form.child(egress))
            .child(note(t!("connect_wizard.move.egress_note"), cx))
            .child(note(t!("connect_wizard.server.probe_note"), cx))
            .left(
                MoonButton::new("cw-move-back")
                    .size(design::CONTROL_TIER)
                    .label(t!("connect_wizard.back").to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.move_at_server = false;
                        cx.notify();
                    }))
                    .render(),
            )
            .right(
                MoonButton::new("cw-move-probe")
                    .primary()
                    .size(design::CONTROL_TIER)
                    .label(t!("connect_wizard.server.check").to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some((target, version)) = this.move_probe(cx) {
                            this.backend
                                .update(cx, |b, cx| b.core_move_probe(uid, target, version, cx));
                        }
                    }))
                    .render(),
            )
    }

    /// Pair the destination with its version before the host-key review.
    pub(super) fn move_probe(&mut self, cx: &mut Context<Self>) -> Option<(Target, CoreVersion)> {
        let probe = match self.server.target(cx) {
            Ok(target) => {
                self.error = None;
                self.server.fingerprint_ok = false;
                Some((target, self.version))
            }
            Err(error) => {
                self.error = Some(error);
                None
            }
        };
        cx.notify();
        probe
    }

    /// Build the move request against the host key the user confirmed.
    pub(super) fn move_start(
        &mut self,
        uid: u64,
        target: Target,
        pin: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<MoveForm> {
        if !cfg!(target_os = "macos") && self.backend.read(cx).updater.read(cx).state().busy() {
            self.error = Some(t!("core_move.updating").to_string());
            cx.notify();
            return None;
        }
        let access = match self.server.access(target, cx) {
            Ok(access) => access,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return None;
            }
        };
        let egress = match parse_egress(&self.move_egress.read(cx).value()) {
            Ok(egress) => egress,
            Err(()) => {
                self.error = Some(t!("connect_wizard.move.need_egress").to_string());
                cx.notify();
                return None;
            }
        };
        self.error = None;
        // The login is in the move's hands now; the fields forget it.
        self.server.forget_secrets(window, cx);
        Some(MoveForm {
            version: self.move_version(uid, cx),
            local: self.backend.read(cx).local_core(uid).cloned(),
            target: access.target,
            pin,
            first: access.first,
            public_ip: access.public_ip,
            dir: access.dir,
            proto_port: access.proto_port,
            close_password: access.close_password,
            egress,
        })
    }

    /// Pass an answer to the move that waits on its old core.
    fn move_answer(&mut self, uid: u64, command: Command, cx: &mut Context<Self>) {
        self.backend
            .update(cx, |b, bcx| b.core_move_command(uid, command, bcx));
    }

    /// Back and Retry both keep the failed or cancelled move's pick for the same core.
    pub(super) fn leave_move(&mut self, uid: u64, retry: bool, cx: &mut Context<Self>) {
        let unfinished = self
            .backend
            .read(cx)
            .core_moves
            .get(uid)
            .is_some_and(|job| {
                matches!(
                    job.phase,
                    MovePhase::Failed { .. } | MovePhase::Cancelled(_)
                )
            });
        self.version = if retry || unfinished {
            self.move_version(uid, cx)
        } else {
            self.move_uid = None;
            Default::default()
        };
        self.backend
            .update(cx, |b, bcx| b.core_move_forget(uid, bcx));
        self.move_at_server = retry;
        self.move_log_open = false;
        cx.notify();
    }

    /// Where the move of `uid` stands, with the answers it takes there.
    fn move_phase_screen(&mut self, uid: u64, phase: MovePhase, cx: &mut Context<Self>) -> Screen {
        let answering = self
            .backend
            .read(cx)
            .core_moves
            .get(uid)
            .is_some_and(|job| job.answering);
        let rows = self
            .backend
            .read(cx)
            .core_moves
            .get(uid)
            .map(|job| job.steps.clone())
            .unwrap_or_default();
        let rows = rows.rows();
        let spinner = |text: String, cx: &App| {
            h_flex()
                .items_center()
                .gap(design::ui_px(cx, 8.0))
                .child(MoonSpinner::new())
                .child(text)
        };
        match phase {
            MovePhase::Probing => Screen::new(t!("connect_wizard.server.title"))
                .child(spinner(t!("connect_wizard.server.probing").to_string(), cx)),
            MovePhase::Review(moon_remote::setup::HostKey {
                target,
                fingerprint,
                changed,
            }) => {
                let ok = self.server.fingerprint_ok;
                let (t2, f2) = (target.clone(), fingerprint.clone());
                let close_password = self.server.close_password_choice(
                    |this: &mut Self, on, _| this.server.close_password = on,
                    cx,
                );
                let mut screen = Screen::new(t!("connect_wizard.server.title"))
                    .sub(t!(
                        if changed {
                            "connect_wizard.review.changed"
                        } else {
                            "connect_wizard.review.sub"
                        },
                        addr = target.addr()
                    ))
                    .child(div().font_family(design::mono()).child(fingerprint))
                    .child(
                        MoonCheckbox::new("cw-move-fingerprint")
                            .checked(ok)
                            .label(t!("connect_wizard.review.matches").to_string())
                            .on_change(cx.listener(|this, v: &bool, _, cx| {
                                this.server.fingerprint_ok = *v;
                                cx.notify();
                            })),
                    );
                if let Some(choice) = close_password {
                    screen = screen.child(choice);
                }
                screen
                    .child(
                        div()
                            .text_color(rgba_from(MoonPalette::active(cx).red_text, 1.0))
                            .child(t!("connect_wizard.move.secrets").to_string()),
                    )
                    .child(note(t!("connect_wizard.move.order"), cx))
                    .child(note(t!("connect_wizard.move.pause"), cx))
                    .child(MoonAlert::warning(
                        "move-open-orders",
                        self.backend.read(cx).move_order_note(uid),
                    ))
                    .left(
                        MoonButton::new("cw-move-review-back")
                            .size(design::CONTROL_TIER)
                            .label(t!("connect_wizard.back").to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.leave_move(uid, true, cx);
                            }))
                            .render(),
                    )
                    .right(
                        MoonButton::new("cw-move-start")
                            .primary()
                            .size(design::CONTROL_TIER)
                            .disabled(!ok)
                            .label(t!("connect_wizard.move.start").to_string())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.server.fingerprint_ok
                                    && let Some(form) =
                                        this.move_start(uid, t2.clone(), f2.clone(), window, cx)
                                {
                                    this.backend
                                        .update(cx, |b, cx| b.core_move_start(uid, form, cx));
                                }
                            }))
                            .render(),
                    )
            }
            MovePhase::Running => Screen::new(t!("connect_wizard.move.running_title"))
                .sub(t!("connect_wizard.move.running_sub"))
                .child(steps::checklist(rows, cx))
                .left(self.answer_button(uid, Answer::Cancel, cx))
                .with_log(),
            MovePhase::Check { reason, review } => {
                let mut screen = Screen::new(t!("connect_wizard.move.running_title"))
                    .child(MoonAlert::warning("cw-move-check", reason))
                    .child(steps::checklist(rows, cx))
                    .left(self.answer_button(uid, Answer::Cancel, cx))
                    .with_log();
                if !answering && review != Review::Confirm {
                    screen = screen.right(self.answer_button(uid, Answer::CheckNow, cx));
                }
                if !answering && review != Review::Retry {
                    screen = screen.right(self.answer_button(uid, Answer::Confirm, cx));
                }
                screen
            }
            MovePhase::Refused => {
                let mut screen = Screen::new(t!("connect_wizard.move.refused_title"))
                    .sub(t!("connect_wizard.move.refused_sub"))
                    .child(steps::checklist(rows, cx))
                    .child(answer_help())
                    .with_log();
                if !answering {
                    screen = screen
                        .left(self.answer_button(uid, Answer::Cancel, cx))
                        .right(self.answer_button(uid, Answer::CheckNow, cx))
                        .right(self.answer_button(uid, Answer::Wait, cx));
                }
                screen
            }
            MovePhase::Waiting => {
                let mut screen = Screen::new(t!("connect_wizard.move.waiting_title"))
                    .sub(t!("connect_wizard.move.waiting_sub"))
                    .child(steps::checklist(rows, cx))
                    .with_log();
                if !answering {
                    screen = screen
                        .left(self.answer_button(uid, Answer::Cancel, cx))
                        .right(self.answer_button(uid, Answer::CheckNowPrimary, cx));
                }
                screen
            }
            MovePhase::Done { address } => {
                let stale = self.backend.read(cx).core_move_stale_stream(uid);
                let mut screen = Screen::new(t!("connect_wizard.move.done_title")).child(
                    MoonAlert::success(
                        "cw-move-done",
                        t!("connect_wizard.move.done_body").to_string(),
                    )
                    .title(t!("connect_wizard.move.done_head", address = &address).to_string()),
                );
                if let Some(body) = stale_stream_text(&stale, &address) {
                    screen = screen.child(
                        MoonAlert::warning("cw-move-stream", body)
                            .title(t!("connect_wizard.move.stream_head").to_string()),
                    );
                }
                screen
                    .child(steps::checklist(rows, cx))
                    .left(
                        MoonButton::new("cw-move-again")
                            .size(design::CONTROL_TIER)
                            .label(t!("connect_wizard.again").to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.leave_move(uid, false, cx);
                                this.back_to_start(cx);
                            }))
                            .render(),
                    )
                    .right(
                        MoonButton::new("cw-move-finish")
                            .primary()
                            .size(design::CONTROL_TIER)
                            .label(t!("connect_wizard.finish").to_string())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.leave_move(uid, false, cx);
                                this.close(window, cx);
                            }))
                            .render(),
                    )
                    .with_log()
            }
            MovePhase::Failed { reason, outcome } => {
                // A stop that broke off may have reached the old core: no claim it still trades.
                let stop_broke = rows
                    .iter()
                    .any(|row| row.id == StepId::StopOld && row.state == StepState::Failed);
                let (head, body) = failure_text(&outcome, stop_broke);
                let mut screen = Screen::new(t!("connect_wizard.move.failed_title"))
                    .child(MoonAlert::error("cw-move-failed", body).title(head));
                // A move that never began has no steps to show; its reason stands alone.
                screen = if outcome == FailOutcome::Probe {
                    screen.child(
                        div()
                            .text_color(rgba_from(MoonPalette::active(cx).red_text, 1.0))
                            .child(reason),
                    )
                } else {
                    screen.child(steps::checklist(rows, cx))
                };
                screen
                    .left(self.move_start_over_button(uid, cx))
                    .right(
                        MoonButton::new("cw-move-try-again")
                            .primary()
                            .size(design::CONTROL_TIER)
                            .label(t!("connect_wizard.move.try_again").to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if matches!(outcome, FailOutcome::NotSwitched { .. }) {
                                    this.backend
                                        .update(cx, |b, bcx| b.retry_move_switch(uid, bcx));
                                } else {
                                    this.leave_move(uid, true, cx);
                                }
                            }))
                            .render(),
                    )
                    .with_log()
            }
            MovePhase::Cancelled(detail) => Screen::new(t!("connect_wizard.move.cancelled_title"))
                .child(MoonAlert::warning("cw-move-cancelled", detail))
                .child(steps::checklist(rows, cx))
                .left(self.move_start_over_button(uid, cx))
                .with_log(),
        }
    }

    /// One answer to a move that waits on its old core.
    fn answer_button(&self, uid: u64, answer: Answer, cx: &mut Context<Self>) -> AnyElement {
        let command = answer.command();
        answer_button_look(answer)
            .on_click(cx.listener(move |this, _, _, cx| this.move_answer(uid, command, cx)))
            .render()
            .into_any_element()
    }

    /// "Back": drops the finished move and shows the cores again.
    fn move_start_over_button(&self, uid: u64, cx: &mut Context<Self>) -> AnyElement {
        MoonButton::new("cw-move-over")
            .size(design::CONTROL_TIER)
            .label(t!("connect_wizard.back").to_string())
            .on_click(cx.listener(move |this, _, _, cx| this.leave_move(uid, false, cx)))
            .render()
            .into_any_element()
    }
}

/// Which stored stream addresses still name the old machine, and where to change them; `None` when
/// none does.
///
/// Args:
///     stale: The addresses, see `Backend::core_move_stale_stream`.
///     address: Where the moved core runs now, `ip:port`.
fn stale_stream_text(stale: &StaleStream, address: &str) -> Option<String> {
    let own = stale
        .own
        .map(|ip| t!("connect_wizard.move.stream_own", ip = ip.to_string()).to_string());
    let others = (!stale.others.is_empty()).then(|| {
        let ip = address.rsplit_once(':').map_or(address, |(ip, _)| ip);
        t!(
            "connect_wizard.move.stream_others",
            cores = stale.others.join(", "),
            ip = ip
        )
        .to_string()
    });
    let mut lines: Vec<String> = [own, others].into_iter().flatten().collect();
    if lines.is_empty() {
        return None;
    }
    lines.push(
        t!(
            "connect_wizard.move.stream_where",
            tab = t!("core_settings.tab_general")
        )
        .to_string(),
    );
    Some(lines.join("\n"))
}

/// What a move carries over, and what it means for trading meanwhile.
fn what_moves(cx: &App) -> impl IntoElement {
    let item = |title: String, text: String| {
        v_flex()
            .gap(design::ui_px(cx, 2.0))
            .child(div().child(title))
            .child(note(text, cx))
    };
    v_flex()
        .gap(design::ui_px(cx, 6.0))
        .child(item(
            t!("connect_wizard.move.all_settings").to_string(),
            t!("connect_wizard.move.all_settings_desc").to_string(),
        ))
        .child(item(
            t!("connect_wizard.move.all_strategies").to_string(),
            t!("connect_wizard.move.all_strategies_desc").to_string(),
        ))
        .child(item(
            t!("connect_wizard.move.all_history").to_string(),
            t!("connect_wizard.move.all_history_desc").to_string(),
        ))
        .child(item(
            t!("connect_wizard.move.all_stop").to_string(),
            t!("connect_wizard.move.all_stop_desc").to_string(),
        ))
        .child(note(t!("connect_wizard.move.pause"), cx))
        .child(note(t!("connect_wizard.move.old_kept"), cx))
}

/// The answers to an old core that refuses to stop, as the footer offers them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Answer {
    Confirm,
    /// Give the move up; drawn as a danger button.
    Cancel,
    /// Ask the old core again.
    CheckNow,
    /// Ask the old core again, as the screen's main button (while waiting in the background).
    CheckNowPrimary,
    /// Go on by itself once the old core is down; the refused screen's main button.
    Wait,
}

impl Answer {
    /// The move's command this answer sends.
    fn command(self) -> Command {
        match self {
            Answer::Confirm => Command::Confirm,
            Answer::Cancel => Command::Cancel,
            Answer::CheckNow | Answer::CheckNowPrimary => Command::Retry,
            Answer::Wait => Command::WaitForStop,
        }
    }
}

/// An answer's button without its click: its id, label and look.
pub(super) fn answer_button_look(answer: Answer) -> MoonButton {
    let (id, label) = match answer {
        Answer::Confirm => ("cw-move-confirm", t!("core_move.confirm")),
        Answer::Cancel => ("cw-move-cancel", t!("connect_wizard.move.cancel")),
        Answer::CheckNow | Answer::CheckNowPrimary => {
            ("cw-move-retry", t!("connect_wizard.move.check_now"))
        }
        Answer::Wait => ("cw-move-wait", t!("connect_wizard.move.wait")),
    };
    let button = MoonButton::new(id)
        .size(design::CONTROL_TIER)
        .label(label.to_string());
    match answer {
        Answer::Cancel => button.danger(),
        Answer::CheckNowPrimary | Answer::Wait => button.primary(),
        Answer::Confirm | Answer::CheckNow => button,
    }
}

/// What a failed move did to trading, in plain words: the headline and the sentence under it.
pub(super) fn failure_text(outcome: &FailOutcome, stop_broke: bool) -> (String, String) {
    let old_runs = || {
        if stop_broke {
            t!("core_move.outcome.old_unsure").to_string()
        } else {
            t!("core_move.outcome.old_runs").to_string()
        }
    };
    match outcome {
        FailOutcome::Probe => (
            t!("core_move.outcome.probe_head").to_string(),
            t!("core_move.outcome.probe_body").to_string(),
        ),
        FailOutcome::OldRuns => (old_runs(), t!("core_move.outcome.not_started").to_string()),
        FailOutcome::NewLeft { dir } => (
            old_runs(),
            t!("core_move.outcome.new_left", dir = dir).to_string(),
        ),
        FailOutcome::Lost => (
            t!("core_move.outcome.lost_head").to_string(),
            t!("core_move.outcome.lost_body").to_string(),
        ),
        FailOutcome::NotSwitched { address } => (
            t!("core_move.outcome.not_switched_head", address = address).to_string(),
            t!("core_move.outcome.not_switched_body", address = address).to_string(),
        ),
    }
}

/// What each answer to a refusing old core does, in an amber block.
pub(super) fn answer_help() -> impl IntoElement {
    let lines = [
        t!("connect_wizard.move.wait_help").to_string(),
        t!("connect_wizard.move.retry_help").to_string(),
        t!("connect_wizard.move.cancel_help").to_string(),
    ]
    .join("\n");
    div()
        .debug_selector(|| "cw-move-choices".into())
        .w_full()
        .child(
            MoonAlert::warning("cw-move-choices", lines)
                .title(t!("connect_wizard.move.choices_title").to_string()),
        )
}

/// The instance folder offered for a core named `name`: `mb` and its letters and digits.
pub(super) fn default_dir(name: &str) -> String {
    let tail: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    format!("mb{tail}")
}

/// The typed outgoing address: empty is the primary one (`None`), anything else must be IPv4.
fn parse_egress(text: &str) -> Result<Option<std::net::Ipv4Addr>, ()> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    text.parse().map(Some).map_err(|_| ())
}

#[cfg(test)]
mod tests;
