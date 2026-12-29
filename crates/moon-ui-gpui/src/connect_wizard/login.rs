//! Session-only provider login: the shared server form and host-key review, without installing
//! or moving a core.

use gpui::*;
use moon_remote::setup::FirstAccess;
use moon_remote::ssh::Target;
use moon_ui::{MoonButton, MoonSpinner, h_flex};
use rust_i18n::t;

use super::render::{Screen, note};
use super::{Branch, ConnectWizardView};
use crate::backend::core_cmds::SessionLogin;
use crate::design;

#[cfg(test)]
mod tests;

/// Injectable provider-login call, returning no connection or credentials to the UI executor.
pub(super) type ProviderLogin = fn(&Target, &FirstAccess, &str) -> anyhow::Result<()>;

/// State of the login-only branch.
pub(super) struct LoginState {
    /// Dropping this handle prevents a late result from reaching a reused wizard.
    pub(super) task: Option<Task<()>>,
    review: Option<moon_remote::setup::HostKey>,
    /// Network seam; tests replace it with a success or refusal stub.
    pub(super) call: ProviderLogin,
}

impl Default for LoginState {
    /// Build the production login state using the real provider-login call.
    fn default() -> Self {
        Self {
            task: None,
            review: None,
            call: provider_login,
        }
    }
}

impl LoginState {
    /// Invalidate any running login before another branch or host reuses the wizard.
    pub(super) fn restart_flow(&mut self) {
        self.task = None;
        self.review = None;
    }
}

/// Log in through moon-remote and drop the resulting connection before returning to the UI.
fn provider_login(target: &Target, first: &FirstAccess, pin: &str) -> anyhow::Result<()> {
    moon_remote::setup::provider_login(target, first, pin).map(drop)
}

impl ConnectWizardView {
    /// Login and attach belong to this window. A separate installation can still be waiting for keys.
    pub(super) fn run_login<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> T + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.error = None;
        self.login.task = Some(cx.spawn(async move |view, cx| {
            let result = cx.background_spawn(async move { work() }).await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.login.task = None;
                done(this, result, window, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Show the server form, the existing host-key probe/review, or the running login state.
    pub(super) fn login_screen(&mut self, cx: &mut Context<Self>) -> Screen {
        if self.login.task.is_some() {
            return Screen::new(t!("connect_wizard.server.title")).child(
                h_flex()
                    .items_center()
                    .gap(design::ui_px(cx, 8.0))
                    .child(MoonSpinner::new())
                    .child(t!("connect_wizard.server.checking").to_string()),
            );
        }
        if let Some(key) = self.login.review.clone() {
            self.review_screen(key, cx)
        } else {
            self.login_form(cx)
        }
    }

    pub(super) fn probe_login(&mut self, target: Target, cx: &mut Context<Self>) {
        self.login.restart_flow();
        self.run_login(
            cx,
            move || moon_remote::setup::probe_host_key(target),
            |this, result, _, _| match result {
                Ok(key) => this.login.review = Some(key),
                Err(error) => {
                    this.error = Some(
                        t!("connect_wizard.probe_failed", reason = format!("{error:#}"))
                            .to_string(),
                    )
                }
            },
        );
    }

    fn login_form(&mut self, cx: &mut Context<Self>) -> Screen {
        let form = self.server.render(
            |this: &mut Self, on, _| this.server.by_key = on,
            |this: &mut Self, window, cx| this.browse_key(window, cx),
            cx,
        );
        Screen::new(t!("connect_wizard.server.title"))
            .sub(t!("connect_wizard.server.login_from"))
            .child(form)
            .child(note(t!("connect_wizard.server.probe_note"), cx))
            .left(self.back_button(cx))
            .right(
                MoonButton::new("cw-login-probe")
                    .primary()
                    .size(design::CONTROL_TIER)
                    .label(t!("connect_wizard.server.check").to_string())
                    .on_click(
                        cx.listener(|this, _, _, cx| {
                            this.probe(crate::Backend::core_new_probe, cx)
                        }),
                    )
                    .render(),
            )
    }

    /// Run a confirmed provider login off-thread, then store it or show the existing refusal text.
    pub(super) fn login_server(
        &mut self,
        target: Target,
        first: FirstAccess,
        pin: String,
        cx: &mut Context<Self>,
    ) {
        let call = self.login.call;
        self.run_login(
            cx,
            move || {
                let result = call(&target, &first, &pin);
                (target, first, pin, result)
            },
            |this, (target, first, pin, result), window, cx| match finish_login(
                target,
                first,
                pin,
                result,
                |ip, login| {
                    this.backend.update(cx, |backend, cx| {
                        crate::problem_report::work::remember_settings(backend, cx);
                        backend.core_cmds_add_login(ip, login);
                        crate::problem_report::work::remember_settings(backend, cx);
                        cx.notify();
                    });
                },
            ) {
                Ok(()) => {
                    this.server.forget_secrets(window, cx);
                    this.close(window, cx);
                }
                Err(error) => this.error = Some(error),
            },
        );
    }

    /// Leave the login-only branch before another wizard flow uses the shared server fields.
    pub(super) fn leave_login(&mut self) {
        if self.branch == Some(Branch::Login) {
            return;
        }
        self.attach = None;
        self.server.login_only = false;
        self.login.restart_flow();
    }
}

/// Store a successful login under its authenticated host and return any localized refusal.
fn finish_login(
    target: Target,
    first: FirstAccess,
    pin: String,
    result: anyhow::Result<()>,
    store: impl FnOnce(String, SessionLogin),
) -> Result<(), String> {
    if let Err(error) = result {
        return Err(login_failure(&error, &first));
    }
    store(
        target.host.clone(),
        SessionLogin {
            target: target.addr(),
            first,
            pin,
        },
    );
    Ok(())
}

/// Reuse the install wizard's credential-refusal explanation without exposing the underlying error.
pub(super) fn login_failure(error: &anyhow::Error, first: &FirstAccess) -> String {
    crate::backend::core_new::login_failure_text(error, first)
}
