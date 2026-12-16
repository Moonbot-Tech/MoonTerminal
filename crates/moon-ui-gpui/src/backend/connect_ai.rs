//! The AI application the connect wizard connects once its core is connected.
//!
//! It is the Backend's, like the install it follows: the user may close the wizard and find both
//! done. The core never waits for it and never fails by it. Nothing is touched before the core is
//! connected: an install that fails leaves AI access as it was.

use gpui::{App, Context, Entity, WeakEntity};
use moon_core::ai_clients::AiApp;
use moon_core::feed::ConnStatus;

use super::ai_access::AiAccessState;
use super::ai_apps::{Act, AiApps};
use super::core_new::NewPhase;
use crate::Backend;

/// The core that is waited for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum After {
    /// The wizard's install (`Backend::core_new`).
    Install,
    /// The row a key was added as.
    Row(u64),
}

/// How the awaited core stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Core {
    Coming,
    /// Connected; `demo`: on Moonbot's demo account.
    Here {
        demo: bool,
    },
    /// It will not come: its install ended without one, or the user gave it up.
    Gone,
}

/// See the module docs.
pub(crate) struct ConnectAi {
    backend: WeakEntity<Backend>,
    apps: Entity<AiApps>,
    /// `None` while the user went ahead before the first look at what is installed had ended: the
    /// first application it finds, as the wizard's list would have shown.
    app: Option<AiApp>,
    after: After,
    /// The core came, on Moonbot's demo account or not.
    demo: Option<bool>,
    /// The application was asked, or has nothing to be asked.
    asked: bool,
}

impl ConnectAi {
    /// Connect `app`, one of those `apps` has found or [`AiApp::Other`], after the core.
    pub(crate) fn new(
        backend: &Entity<Backend>,
        apps: Entity<AiApps>,
        app: Option<AiApp>,
        after: After,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(backend, |this, _, cx| this.advance(cx)).detach();
        cx.observe(&apps, |this, _, cx| {
            this.advance(cx);
            cx.notify();
        })
        .detach();
        Self {
            backend: backend.downgrade(),
            apps,
            app,
            after,
            demo: None,
            asked: false,
        }
    }

    /// The application, once it is known which.
    pub(crate) fn app(&self) -> Option<AiApp> {
        self.app
    }

    /// The applications found on this computer.
    pub(crate) fn apps(&self) -> &Entity<AiApps> {
        &self.apps
    }

    /// Whether the core has come, on Moonbot's demo account or not; `None` while it has not.
    pub(crate) fn demo(&self) -> Option<bool> {
        self.demo
    }

    /// Whether all that could be done without the user is done: the application was asked and has
    /// answered.
    pub(crate) fn settled(&self, cx: &App) -> bool {
        self.asked && !self.apps.read(cx).working()
    }

    /// Try once more after a failure, or open the application's window again.
    pub(crate) fn again(&mut self, cx: &mut Context<Self>) {
        if self.apps.read(cx).working() {
            return;
        }
        self.asked = false;
        self.advance(cx);
        cx.notify();
    }

    /// Take the next step that can be taken now.
    fn advance(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.upgrade() else {
            return;
        };
        if self.demo.is_none() {
            match core(backend.read(cx), self.after) {
                Core::Coming => return,
                Core::Gone => {
                    backend.update(cx, |b, _| b.connect_ai = None);
                    return;
                }
                Core::Here { demo } => {
                    self.demo = Some(demo);
                    cx.notify();
                }
            }
        }
        if self.asked {
            return;
        }
        let apps = self.apps.read(cx);
        if self.app != Some(AiApp::Other) && (!apps.looked() || apps.working()) {
            return;
        }
        let app = self.app.unwrap_or_else(|| {
            let first = apps.rows(&[]).first().map(|row| row.app);
            first.unwrap_or(AiApp::Other)
        });
        self.app = Some(app);
        // A station set up since the user decided: AI clients go through one thing only, and only
        // the AI access page leaves the station for this computer.
        if super::station::known_cached() {
            backend.update(cx, |b, cx| {
                b.connect_ai = None;
                cx.notify();
            });
            return;
        }
        self.asked = true;
        let on = backend.update(cx, |b, cx| {
            if let Err(e) = b.change_ai_access(|ai| ai.enabled = true) {
                log::warn!("connect wizard: {e:#}");
            }
            // Switched on before, and did not start then.
            if b.ai_access_state() != AiAccessState::On {
                b.reconcile_ai_access();
            }
            cx.notify();
            b.ai_access_state() == AiAccessState::On
        });
        if on && app != AiApp::Other {
            self.apps
                .update(cx, |apps, cx| apps.act(app, Act::Connect, cx));
        }
    }
}

/// How the core awaited as `after` stands.
fn core(b: &Backend, after: After) -> Core {
    match after {
        After::Install => match &b.core_new {
            Some(job) => install(&job.phase, job.local, job.demo),
            None => Core::Gone,
        },
        After::Row(uid) if !b.config.servers.iter().any(|row| row.uid == uid) => Core::Gone,
        After::Row(uid) => match b.session.store().core(uid).map(|core| &core.status) {
            Some(ConnStatus::Ready) => Core::Here { demo: false },
            _ => Core::Coming,
        },
    }
}

/// How the core of an install at `phase`, on this computer when `local`, stands.
fn install(phase: &NewPhase, local: bool, demo: bool) -> Core {
    match phase {
        NewPhase::Done => Core::Here { demo },
        // On this computer it is tried again from where it failed; a server's starts anew.
        NewPhase::Failed { .. } if !local => Core::Gone,
        NewPhase::Removed => Core::Gone,
        _ => Core::Coming,
    }
}

#[cfg(test)]
mod tests;
