//! Attach a running Linux service using its existing key and the ordinary by-key handshake.

use gpui::*;
use moon_remote::{
    script::Privilege,
    ssh::{Conn, Target},
};
use moon_ui::MoonButton;
use rust_i18n::t;

use super::{
    ConnectWizardView,
    render::{Screen, note},
};

/// Keep the verified session until the user picks the instance whose key may be read.
pub(super) struct Instances {
    conn: Conn,
    privilege: Privilege,
    host: String,
    dirs: Vec<String>,
}

impl ConnectWizardView {
    /// Use the existing SSH form and host-key check, then offer only running services.
    pub(super) fn attach_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Screen {
        if self.by_key.uid.is_some() {
            return self.by_key_screen(cx);
        }
        if self.login.running {
            return self.login_screen(window, cx);
        }
        let Some(instances) = &self.attach else {
            return self.login_screen(window, cx);
        };
        let mut screen = Screen::new(t!("connect_wizard.attach.pick")).left(self.back_button(cx));
        let dirs = instances.dirs.clone();
        if dirs.is_empty() {
            return screen.child(note(t!("connect_wizard.attach.empty"), cx));
        }
        // Picking a core is the last step here, so the tick stands before them.
        screen = screen.maybe_child(self.ai_tick(cx));
        for (index, dir) in dirs.iter().enumerate() {
            screen = screen.child(
                MoonButton::new(("cw-attach-instance", index))
                    .label(dir.clone())
                    .size(crate::design::CONTROL_TIER)
                    .on_click(cx.listener(move |this, _, _, cx| this.read_instance_key(index, cx)))
                    .render(),
            );
        }
        screen
    }

    /// Authenticate only after fingerprint approval and discover instances off the UI thread.
    pub(super) fn discover_instances(
        &mut self,
        target: Target,
        pin: String,
        cx: &mut Context<Self>,
    ) {
        if self.login.running {
            return;
        }
        let (target, first) = match self.server.login_credentials(target, cx) {
            Ok(login) => login,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        self.login.running = true;
        self.error = None;
        let generation = self.login.generation;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_spawn(async move {
                    let (conn, privilege) =
                        moon_remote::setup::provider_login(&target, &first, &pin)
                            .map_err(|err| super::login::login_failure(&err, &first))?;
                    let dirs = moon_remote::core_cmds::running_instances(&conn, &privilege)
                        .map_err(|err| err.to_string())?;
                    Ok::<_, String>(Instances {
                        conn,
                        privilege,
                        host: target.host,
                        dirs,
                    })
                })
                .await;
            let _ = view.update_in(cx, |this, window, cx| {
                if !this.login.completion_current(generation) {
                    return;
                }
                this.login.running = false;
                match result {
                    Ok(instances) => {
                        this.server.forget_secrets(window, cx);
                        this.attach = Some(instances);
                        this.backend
                            .update(cx, |b, cx| b.core_new_prepare_login(cx));
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Read only the chosen core's connection package; never change its port, key or settings.
    fn read_instance_key(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(server) = self.attach.take() else {
            return;
        };
        let generation = self.login.generation;
        self.login.running = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let (server, result) = cx
                .background_spawn(async move {
                    let result = moon_remote::core_cmds::moonproto_key(
                        &server.conn,
                        &server.privilege,
                        &server.dirs[index],
                    );
                    (server, result)
                })
                .await;
            let _ = view.update_in(cx, |this, window, cx| {
                if !this.login.completion_current(generation) {
                    return;
                }
                this.login.running = false;
                match result {
                    Ok(key) => {
                        let name = server.dirs[index].rsplit('/').next().unwrap_or_default();
                        this.connect_key(&key, name, &server.host, window, cx);
                        if this.by_key.uid.is_some() {
                            this.attach = None;
                        } else {
                            this.attach = Some(server);
                        }
                    }
                    Err(error) => {
                        this.error = Some(error.to_string());
                        this.attach = Some(server);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
