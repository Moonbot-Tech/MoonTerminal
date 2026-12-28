//! The "new core on a Linux server" branch: the server, the install, the exchange and its keys,
//! and the result — one screen per phase of the backend's install.

use gpui::*;
use moon_remote::core_cmds::RunningCore;
use moon_remote::core_move::{CoreVersion, ServerCheck};
use moon_remote::core_new::{ApiKeys, CoreState, CoreStatus};
use moon_ui::{
    MoonButton, MoonCheckbox, MoonPalette, MoonSelect, MoonSelectItem, MoonSpinner, MoonTextArea,
    h_flex, rgba_from, v_flex,
};
use rust_i18n::t;
use zeroize::Zeroizing;

use super::render::{Screen, link, note};
use super::server::{field, secret};
use super::{Branch, ConnectWizardView};
use crate::backend::core_new::{NewCommand, NewPhase, state_text};
use crate::design;

/// Memory one core takes on its server, the measure "fits N cores" counts with (170–230 MB were
/// measured on running cores).
const CORE_MB: u64 = 230;

impl ConnectWizardView {
    /// Present the active install, including its selected package while the download runs.
    pub(super) fn new_core_screen(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Screen {
        self.sync_exchanges(cx);
        let job = self.backend.read(cx).core_new.as_ref().map(|job| {
            (
                job.phase.clone(),
                job.status.clone(),
                job.public_ip.clone(),
                job.proto_port,
                job.uid,
                job.address(),
                job.dir.is_some(),
                job.dir.is_some() && !job.exchanges.is_empty(),
            )
        });
        let Some((phase, status, public_ip, port, uid, address, installed, can_pick)) = job else {
            return self.server_form_screen(cx);
        };
        // A core on this computer has no server, provider firewall or firewall rule to speak of.
        let local = self.job_local(cx);
        let _ = window;
        match phase {
            NewPhase::Probing => waiting(
                t!("connect_wizard.server.title"),
                t!("connect_wizard.server.probing"),
                cx,
            ),
            NewPhase::Review(key) => self.review_screen(key, cx),
            NewPhase::Checking => waiting(
                t!("connect_wizard.server.title"),
                t!("connect_wizard.server.checking"),
                cx,
            )
            .with_log(),
            NewPhase::Checked { check } => self.checked_screen(&check, port, cx),
            #[cfg(windows)]
            NewPhase::CheckingLocal => waiting(
                t!("connect_wizard.local.title"),
                t!("connect_wizard.local.checking"),
                cx,
            ),
            #[cfg(windows)]
            NewPhase::ExistingLocal { port } => self.existing_local(port, cx),
            NewPhase::Starting => waiting(
                t!("connect_wizard.local.step.start"),
                t!("connect_wizard.local.step.starting"),
                cx,
            )
            .with_log(),
            NewPhase::Installing => waiting(
                t!("connect_wizard.install.title"),
                match self.install_version(cx) {
                    CoreVersion::Stable => t!("connect_wizard.install.running"),
                    CoreVersion::Test => t!("connect_wizard.install.running_test"),
                },
                cx,
            )
            .sub(t!("connect_wizard.install.sub"))
            .with_log(),
            NewPhase::Keys => self.keys_screen(&public_ip, cx),
            NewPhase::LoggingIn => {
                let mut screen = waiting(
                    t!("connect_wizard.login.title"),
                    t!("connect_wizard.login.running"),
                    cx,
                );
                if let Some(status) = &status {
                    screen = screen.child(note(status_line(status), cx));
                }
                screen.with_log()
            }
            NewPhase::Stuck { status, error } => {
                self.stuck_screen(status.as_ref(), error, &public_ip, installed, can_pick, cx)
            }
            NewPhase::Connecting { .. } => waiting(
                t!("connect_wizard.connect.title"),
                t!("connect_wizard.connect.running"),
                cx,
            )
            .with_log(),
            NewPhase::Unreachable => Screen::new(t!("connect_wizard.unreachable.title"))
                .sub(if local {
                    t!("connect_wizard.local.unreachable")
                } else {
                    t!("connect_wizard.unreachable.sub", port = port)
                })
                .left(self.remove_button(cx))
                .right(
                    MoonButton::new("cw-reconnect")
                        .primary()
                        .size(design::CONTROL_TIER)
                        .label(t!("connect_wizard.check_again").to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.backend.update(cx, |b, bcx| b.core_new_reconnect(bcx));
                        }))
                        .render(),
                )
                .with_log(),
            NewPhase::Done => {
                let demo = self.job_demo(cx);
                let body = uid.map(|uid| {
                    self.done_body(
                        uid,
                        Some(address),
                        status.and_then(|s| s.emulator),
                        demo,
                        cx,
                    )
                    .into_any_element()
                });
                let mut screen = Screen::new(t!("connect_wizard.done.title"));
                if let Some(body) = body {
                    screen = screen.child(body);
                }
                screen = screen.maybe_child(self.ai_result(cx));
                screen
                    .left(self.again_button(cx))
                    .right(self.finish_button(cx))
            }
            NewPhase::Removing => waiting(
                t!("connect_wizard.remove.title"),
                if local {
                    t!("local_core.state.removing")
                } else {
                    t!("connect_wizard.remove.running")
                },
                cx,
            )
            .with_log(),
            NewPhase::Removed => Screen::new(t!("connect_wizard.remove.title"))
                .sub(if local {
                    t!("connect_wizard.local.removed")
                } else {
                    t!("connect_wizard.remove.done")
                })
                .right(self.again_button(cx)),
            NewPhase::Failed { reason } => Screen::new(t!("connect_wizard.failed.title"))
                .child(
                    div()
                        .text_color(rgba_from(MoonPalette::active(cx).red_text, 1.0))
                        .child(reason),
                )
                .left(self.back_button(cx))
                .with_log(),
        }
    }

    /// The server form, before anything is asked of the server.
    fn server_form_screen(&mut self, cx: &mut Context<Self>) -> Screen {
        let form = self.server.render(
            |this: &mut Self, on, _| this.server.by_key = on,
            |this: &mut Self, window, cx| this.browse_key(window, cx),
            cx,
        );
        Screen::new(t!("connect_wizard.server.title"))
            .sub(t!("connect_wizard.server.sub"))
            .child(note(t!("connect_wizard.server.needs"), cx))
            .child(form.child(self.version_choice(cx)))
            .child(
                note(t!("connect_wizard.server.probe_note"), cx)
                    .debug_selector(|| "cw-probe-note".into()),
            )
            .left(self.back_button(cx))
            .right(
                MoonButton::new("cw-probe")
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

    /// The server's host key, confirmed before the login goes to it.
    pub(super) fn review_screen(
        &mut self,
        key: moon_remote::setup::HostKey,
        cx: &mut Context<Self>,
    ) -> Screen {
        let moon_remote::setup::HostKey {
            target,
            fingerprint,
            changed,
        } = key;
        let ok = self.server.fingerprint_ok;
        let (t2, f2) = (target.clone(), fingerprint.clone());
        let close_password = self
            .server
            .close_password_choice(|this: &mut Self, on, _| this.server.close_password = on, cx);
        let mut screen = Screen::new(t!("connect_wizard.server.title"))
            .sub(t!(
                if changed {
                    "connect_wizard.review.changed"
                } else {
                    "connect_wizard.review.sub"
                },
                addr = target.addr()
            ))
            .child(div().font_family(design::mono()).child(fingerprint.clone()))
            .child(
                MoonCheckbox::new("cw-fingerprint")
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
            .child(note(t!("connect_wizard.review.secrets"), cx))
            .left(self.back_button(cx))
            .right(
                MoonButton::new("cw-login")
                    .primary()
                    .size(design::CONTROL_TIER)
                    .disabled(!ok)
                    .label(t!("connect_wizard.review.login").to_string())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.server.fingerprint_ok
                            && let Some(form) =
                                this.check_server(t2.clone(), f2.clone(), window, cx)
                        {
                            this.backend.update(cx, |b, cx| b.core_new_start(form, cx));
                        }
                    }))
                    .render(),
            )
    }

    /// What the server check found, and "Install". The agreement was accepted on the start screen;
    /// it is asked for here only where that screen was passed by.
    fn checked_screen(&mut self, check: &ServerCheck, port: u16, cx: &mut Context<Self>) -> Screen {
        let fits = check.mem_available_mb / CORE_MB;
        let mut facts = v_flex()
            .gap(design::ui_px(cx, 4.0))
            .child(fact(
                true,
                t!(
                    "connect_wizard.check.os",
                    os = &check.os,
                    glibc = &check.glibc
                )
                .to_string(),
                cx,
            ))
            .child(fact(
                fits > 0,
                if fits > 0 {
                    t!(
                        "connect_wizard.check.memory",
                        total = check.mem_total_mb,
                        free = check.mem_available_mb,
                        n = fits
                    )
                } else {
                    t!(
                        "connect_wizard.check.memory_low",
                        total = check.mem_total_mb,
                        free = check.mem_available_mb
                    )
                }
                .to_string(),
                cx,
            ))
            .child(fact(
                true,
                t!("connect_wizard.check.port", port = port).to_string(),
                cx,
            ))
            .child(fact(
                true,
                if check.ufw_active {
                    t!("connect_wizard.check.ufw_on", port = port)
                } else {
                    t!("connect_wizard.check.ufw_off")
                }
                .to_string(),
                cx,
            ));
        if let Some(running) = self.running_facts(cx) {
            facts = facts.child(running);
        }
        if let Some(egress) = self.egress_choice(check, cx) {
            facts = facts.child(egress);
        }
        if check.vultr {
            facts = facts.child(self.static_ipv4_choice(cx));
        }
        facts = facts.child(note(t!("connect_wizard.check.outside"), cx));
        facts = facts.pb(design::ui_px(cx, 6.0));
        let eula = self.eula.is_none().then(|| self.eula_block(true, cx));
        let can_install = self.eula.is_some() || self.eula_ticked;
        Screen::new(t!("connect_wizard.check.title"))
            .child(facts)
            .maybe_child(eula)
            .maybe_child(self.ai_tick(cx))
            .left(self.back_button(cx))
            .right(
                MoonButton::new("cw-install")
                    .primary()
                    .size(design::CONTROL_TIER)
                    .disabled(!can_install)
                    .label(t!("connect_wizard.check.install").to_string())
                    .on_click(cx.listener(|this, _, _, cx| this.install(cx)))
                    .render(),
            )
            .with_log()
    }

    /// The cores already running on the server and what one more beside them means; `None` on a
    /// server with none.
    fn running_facts(&self, cx: &App) -> Option<Div> {
        let job = self.backend.read(cx).core_new.as_ref()?;
        if job.running.is_empty() {
            return None;
        }
        // An archive carries its keys inside, readable only by the core that starts on it.
        let unread = job
            .archive
            .then(|| cores_line(&job.running, |core| core.uses_key(None).is_none()))
            .flatten();
        let cores = cores_line(&job.running, |_| true)?;
        Some(
            v_flex()
                .gap(design::ui_px(cx, 4.0))
                .child(fact(
                    false,
                    t!("connect_wizard.running.title", cores = cores).to_string(),
                    cx,
                ))
                .child(note(t!("connect_wizard.running.beside"), cx))
                .children(unread.map(|cores| {
                    note(t!("connect_wizard.running.keys_unread", cores = cores), cx)
                })),
        )
    }

    /// The cores on the server that already use the typed API key, `None` when there are none.
    fn same_key_cores(&self, cx: &App) -> Option<String> {
        let running = &self.backend.read(cx).core_new.as_ref()?.running;
        let key = (!self.rsa).then(|| secret(&self.api_key, cx)).flatten()?;
        cores_line(running, |core| core.uses_key(Some(&key)) == Some(true))
    }

    /// The choice to pin a Vultr server's address statically, with what it does to the network
    /// while it is set up ([`moon_remote::vultr_ipv4`]).
    fn static_ipv4_choice(&self, cx: &mut Context<Self>) -> Div {
        v_flex()
            .gap(design::ui_px(cx, 4.0))
            .child(
                MoonCheckbox::new("cw-static-ipv4")
                    .checked(self.static_ipv4)
                    .label(t!("connect_wizard.check.static_ipv4").to_string())
                    .on_change(cx.listener(|this, v: &bool, _, cx| {
                        this.static_ipv4 = *v;
                        cx.notify();
                    })),
            )
            .child(note(
                t!(
                    "connect_wizard.check.static_ipv4_note",
                    secs = moon_remote::vultr_ipv4::ROLLBACK.as_secs()
                ),
                cx,
            ))
    }

    /// Refresh both values and the translated primary label, preserving a still valid selection.
    fn sync_egress(
        &self,
        check: &ServerCheck,
        alternatives: &[std::net::Ipv4Addr],
        cx: &mut Context<Self>,
    ) {
        let offered: Vec<Option<std::net::Ipv4Addr>> = if check.egress.supported() {
            std::iter::once(None)
                .chain(alternatives.iter().copied().map(Some))
                .collect()
        } else {
            Vec::new()
        };
        let primary = match check.egress.primary {
            Some(address) => t!(
                "connect_wizard.check.egress_primary",
                address = address.to_string()
            ),
            None => t!("connect_wizard.check.egress_primary_unknown"),
        }
        .to_string();
        use moon_ui::MoonSearchableListItem as _;
        let current = self.egress.read(cx).items();
        if current.iter().map(|item| item.value()).ne(offered.iter())
            || current
                .first()
                .is_some_and(|item| item.title().as_ref() != primary)
        {
            self.egress.update(cx, |state, cx| {
                state.set_items(
                    offered.iter().map(|value| {
                        let label = value.map_or_else(|| primary.clone(), |a| a.to_string());
                        MoonSelectItem::new(*value, label)
                    }),
                    cx,
                );
                if state.selected_value().is_none() {
                    state.set_selected_value(&None);
                }
            });
        }
    }

    /// The outgoing-address choice: on a server with more than one address a select, or why the
    /// server cannot bind a core; on a single-address server how a bought address shows up (or
    /// nothing, with an old systemd). The select's items always follow this check, so a pick made
    /// for another server is never carried into this install.
    fn egress_choice(&mut self, check: &ServerCheck, cx: &mut Context<Self>) -> Option<AnyElement> {
        let alternatives = check.egress.alternatives();
        self.sync_egress(check, &alternatives, cx);
        // One address only: the core leaves from it, and a bought second address that is not set
        // up on the server yet is the usual reason the list is missing — say how it appears.
        if alternatives.is_empty() {
            if !check.egress.supported() {
                return None;
            }
            return Some(
                v_flex()
                    .gap(design::ui_px(cx, 4.0))
                    .child(note(t!("connect_wizard.check.egress_single"), cx))
                    .child(note(t!("connect_wizard.check.egress_more"), cx))
                    .into_any_element(),
            );
        }
        if !check.egress.supported() {
            return Some(
                fact(
                    false,
                    t!(
                        "connect_wizard.check.egress_old",
                        found = check.egress.systemd,
                        min = moon_remote::egress::MIN_SYSTEMD
                    )
                    .to_string(),
                    cx,
                )
                .into_any_element(),
            );
        }
        Some(
            v_flex()
                .gap(design::ui_px(cx, 4.0))
                .child(
                    h_flex()
                        .flex_wrap()
                        .items_center()
                        .gap(design::ui_px(cx, 10.0))
                        .child(
                            div()
                                .w(design::font_w_px(cx, 170.0))
                                .child(t!("connect_wizard.check.egress").to_string()),
                        )
                        .child(
                            div().w(design::font_w_px(cx, 260.0)).child(
                                MoonSelect::new(&self.egress)
                                    .id("cw-egress")
                                    .menu_width(design::font_w(cx, 260.0)),
                            ),
                        ),
                )
                .child(note(t!("connect_wizard.check.egress_note"), cx))
                .child(note(t!("connect_wizard.check.egress_more"), cx))
                .into_any_element(),
        )
    }

    /// The agreement: a checkbox until it is accepted, then the date it was. It keeps its height
    /// and place whatever is picked, and is only greyed where the choice needs none (`wanted`).
    pub(super) fn eula_block(&self, wanted: bool, cx: &mut Context<Self>) -> AnyElement {
        if let Some(accepted) = &self.eula {
            let date = jiff::Timestamp::from_millisecond(accepted.accepted_at_ms)
                .map(|d| d.strftime("%Y-%m-%d").to_string())
                .unwrap_or_default();
            return note(t!("connect_wizard.eula.accepted", date = date), cx).into_any_element();
        }
        h_flex()
            .flex_wrap()
            .items_center()
            .gap(design::ui_px(cx, 8.0))
            .child(
                MoonCheckbox::new("cw-eula")
                    .checked(self.eula_ticked)
                    .disabled(!wanted)
                    .label(t!("connect_wizard.eula.accept").to_string())
                    .on_change(cx.listener(|this, v: &bool, _, cx| {
                        this.eula_ticked = *v;
                        cx.notify();
                    })),
            )
            .child(
                link(
                    "cw-eula-read",
                    t!("connect_wizard.eula.read").to_string(),
                    cx,
                )
                .on_click(|_, _, app| app.open_url(moon_core::config::eula::READ_URL)),
            )
            .into_any_element()
    }

    /// The exchange and its keys.
    fn keys_screen(&mut self, public_ip: &str, cx: &mut Context<Self>) -> Screen {
        Screen::new(t!("connect_wizard.keys.title"))
            .sub(if self.job_local(cx) {
                t!("connect_wizard.local.keys_sub")
            } else {
                t!("connect_wizard.keys.sub")
            })
            .child(self.keys_form(public_ip, cx))
            .left(self.remove_button(cx))
            .right(self.send_keys_button(cx))
            .with_log()
    }

    /// The exchange select, its key fields and the hints that apply to it.
    fn keys_form(&mut self, public_ip: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let picked = self.picked_exchange(cx);
        let rsa_supported = picked.as_ref().is_some_and(|e| e.rsa_supported);
        if !rsa_supported {
            self.rsa = false;
        }
        let mut form = v_flex().gap(design::ui_px(cx, 8.0)).child(
            h_flex()
                .flex_wrap()
                .items_center()
                .gap(design::ui_px(cx, 10.0))
                .child(
                    div()
                        .w(design::font_w_px(cx, 170.0))
                        .child(t!("connect_wizard.keys.exchange").to_string()),
                )
                .child(
                    div().w(design::font_w_px(cx, 260.0)).child(
                        MoonSelect::new(&self.exchange)
                            .id("cw-keys-exchange")
                            .placeholder(t!("connect_wizard.keys.pick").to_string())
                            .menu_width(design::font_w(cx, 260.0)),
                    ),
                ),
        );
        if rsa_supported {
            form = form.child(
                MoonCheckbox::new("cw-rsa")
                    .checked(self.rsa)
                    .label(t!("connect_wizard.keys.rsa").to_string())
                    .on_change(cx.listener(|this, v: &bool, _, cx| {
                        this.rsa = *v;
                        cx.notify();
                    })),
            );
        }
        form = if self.rsa {
            form.child(note(t!("connect_wizard.keys.rsa_hint"), cx))
                .child(
                    MoonTextArea::new("cw-rsa-bundle")
                        .state(&self.rsa_bundle)
                        .rows(4)
                        .mono(true),
                )
        } else {
            form.child(field(
                "cw-api-key",
                t!("connect_wizard.keys.api_key"),
                &self.api_key,
                false,
                cx,
            ))
            .child(field(
                "cw-api-secret",
                t!("connect_wizard.keys.api_secret"),
                &self.api_secret,
                true,
                cx,
            ))
        };
        if let Some(cores) = self.same_key_cores(cx) {
            form = form
                .child(fact(
                    false,
                    t!("connect_wizard.running.same_key", cores = &cores).to_string(),
                    cx,
                ))
                .child(
                    MoonCheckbox::new("cw-same-key")
                        .checked(self.same_key_ok.as_ref() == Some(&cores))
                        .label(t!("connect_wizard.running.same_key_ok").to_string())
                        .on_change(cx.listener(move |this, v: &bool, _, cx| {
                            this.same_key_ok = v.then(|| cores.clone());
                            cx.notify();
                        })),
                );
        }
        // An RSA package hides its API key, and an older core does not tell its own.
        let typed = (!self.rsa).then_some("");
        let unread = self
            .backend
            .read(cx)
            .core_new
            .as_ref()
            .and_then(|job| cores_line(&job.running, |core| core.uses_key(typed).is_none()));
        if let Some(cores) = unread {
            form = form.child(note(
                t!("connect_wizard.running.keys_unread", cores = cores),
                cx,
            ));
        }
        let whitelist = if self.job_local(cx) {
            t!("connect_wizard.local.whitelist")
        } else {
            t!("connect_wizard.keys.whitelist", ip = public_ip)
        };
        let mut hints = v_flex()
            .gap(design::ui_px(cx, 4.0))
            .child(note(whitelist, cx))
            .child(note(t!("connect_wizard.keys.rights"), cx));
        if let Some(ex) = &picked {
            if !ex.required_passphrase.is_empty() {
                hints = hints.child(note(
                    t!(
                        "connect_wizard.keys.passphrase",
                        value = &ex.required_passphrase
                    ),
                    cx,
                ));
            }
            if ex.id.starts_with("hyperliquid") {
                hints = hints.child(note(t!("connect_wizard.keys.hyperliquid"), cx));
            }
        }
        form.child(hints)
            .child(note(t!("connect_wizard.keys.emulator"), cx))
    }

    /// The exchange picked in the select, among those the core offers.
    fn picked_exchange(&self, cx: &App) -> Option<moon_remote::core_new::Exchange> {
        let id = self.exchange.read(cx).selected_value().cloned()?;
        self.backend
            .read(cx)
            .core_new
            .as_ref()?
            .exchanges
            .iter()
            .find(|e| e.id == id)
            .cloned()
    }

    /// Give the select the exchanges the core offers, once it offered them.
    fn sync_exchanges(&mut self, cx: &mut Context<Self>) {
        let offered: Vec<(String, String)> = self
            .backend
            .read(cx)
            .core_new
            .as_ref()
            .map(|job| {
                job.exchanges
                    .iter()
                    .map(|e| (e.id.clone(), e.name.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let shown = self.exchange.read(cx).items().len();
        if offered.len() != shown {
            self.exchange.update(cx, |state, cx| {
                state.set_items(
                    offered
                        .into_iter()
                        .map(|(id, name)| MoonSelectItem::new(id, name)),
                    cx,
                )
            });
        }
    }

    /// "Connect the exchange": the picked exchange and the typed keys to the core.
    fn send_keys_button(&self, cx: &mut Context<Self>) -> AnyElement {
        MoonButton::new("cw-send-keys")
            .primary()
            .size(design::CONTROL_TIER)
            .label(t!("connect_wizard.keys.send").to_string())
            .on_click(cx.listener(|this, _, window, cx| this.send_keys(window, cx)))
            .render()
            .into_any_element()
    }

    /// Check the keys form and pass it to the install; the fields forget the secret.
    fn send_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(exchange) = self.exchange.read(cx).selected_value().cloned() else {
            self.error = Some(t!("connect_wizard.keys.need_exchange").to_string());
            cx.notify();
            return;
        };
        let keys = if self.rsa {
            let bundle = self.rsa_bundle.read(cx).value().trim().to_string();
            if bundle.is_empty() {
                self.error = Some(t!("connect_wizard.keys.need_keys").to_string());
                cx.notify();
                return;
            }
            ApiKeys::Rsa {
                bundle: Zeroizing::new(bundle),
            }
        } else {
            match (secret(&self.api_key, cx), secret(&self.api_secret, cx)) {
                (Some(api_key), Some(api_secret)) => ApiKeys::Pair {
                    api_key,
                    api_secret,
                },
                _ => {
                    self.error = Some(t!("connect_wizard.keys.need_keys").to_string());
                    cx.notify();
                    return;
                }
            }
        };
        let same_key = self.same_key_cores(cx);
        if same_key.is_some() && same_key != self.same_key_ok {
            self.error = Some(t!("connect_wizard.running.same_key_need").to_string());
            cx.notify();
            return;
        }
        self.error = None;
        self.fixing_keys = false;
        self.api_secret
            .update(cx, |st, c| st.set_value(String::new(), window, c));
        self.rsa_bundle
            .update(cx, |st, c| st.set_value(String::new(), window, c));
        self.command(NewCommand::SetKeys { exchange, keys }, cx);
    }

    /// The core stopped on its login, or a step failed with the core on the server.
    ///
    /// `installed`: the core is on the server, so a new login can be retried — the retry reads the
    /// exchange's key and the exchange list again, adding the row when it is still missing.
    /// `can_pick`: the core runs and listed its exchanges, so the exchange and keys can be given
    /// again — also before any row exists, since the row comes with the picked exchange's key.
    fn stuck_screen(
        &mut self,
        status: Option<&CoreStatus>,
        error: Option<String>,
        public_ip: &str,
        installed: bool,
        can_pick: bool,
        cx: &mut Context<Self>,
    ) -> Screen {
        let state = status.map(|s| &s.state);
        // On a demo install the keys are MoonBot's: the user has no whitelist or rights to fix,
        // only a later retry or keys of their own.
        let demo = self.job_demo(cx);
        let title = match state {
            Some(CoreState::LoginError) => t!("connect_wizard.stuck.login_title"),
            Some(CoreState::RegistrationError) => t!("connect_wizard.stuck.registration_title"),
            Some(CoreState::ActionRequired) => t!("connect_wizard.stuck.action_title"),
            _ if self.job_local(cx) => t!("connect_wizard.local.stuck_title"),
            _ => t!("connect_wizard.stuck.title"),
        };
        let p = MoonPalette::active(cx);
        let mut screen = Screen::new(title);
        if installed {
            screen = screen.sub(if demo {
                t!("connect_wizard.stuck.demo")
            } else {
                if self.job_local(cx) {
                    t!("connect_wizard.local.stuck_sub")
                } else {
                    t!("connect_wizard.stuck.sub")
                }
            });
        }
        if let Some(status) = status {
            if !status.login_error.is_empty() {
                screen = screen.child(
                    v_flex()
                        .gap(design::ui_px(cx, 4.0))
                        .child(note(
                            t!(
                                "connect_wizard.stuck.answer",
                                exchange = &status.exchange_name
                            ),
                            cx,
                        ))
                        .child(
                            div()
                                .font_family(design::mono())
                                .child(status.login_error.clone()),
                        ),
                );
            } else if !status.connectable() {
                screen = screen.child(note(status_line(status), cx));
            }
        }
        if let Some(error) = error {
            screen = screen.child(div().text_color(rgba_from(p.red_text, 1.0)).child(error));
        }
        if !demo && matches!(state, Some(CoreState::LoginError)) {
            screen = screen
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t!("connect_wizard.stuck.usually").to_string()),
                )
                .child(note(
                    if self.job_local(cx) {
                        t!("connect_wizard.local.reason_ip")
                    } else {
                        t!("connect_wizard.stuck.reason_ip", ip = public_ip)
                    },
                    cx,
                ))
                .child(note(t!("connect_wizard.stuck.reason_rights"), cx))
                .child(note(t!("connect_wizard.stuck.reason_copy"), cx));
        }
        if self.fixing_keys && can_pick {
            screen = screen.child(self.keys_form(public_ip, cx));
        }
        screen = screen.left(self.remove_button(cx));
        if self.fixing_keys && can_pick {
            screen = screen.right(self.send_keys_button(cx));
        } else {
            if installed {
                screen = screen.right(
                    MoonButton::new("cw-retry")
                        .size(design::CONTROL_TIER)
                        .label(t!("connect_wizard.check_again").to_string())
                        .on_click(cx.listener(|this, _, _, cx| this.command(NewCommand::Retry, cx)))
                        .render(),
                );
            }
            if can_pick {
                screen = screen.right(
                    MoonButton::new("cw-fix-keys")
                        .primary()
                        .size(design::CONTROL_TIER)
                        // The regular label is written first: whatever names this button by
                        // its call site reads the first key, and the regular install is the
                        // one a reader sees.
                        .label(if !demo {
                            t!("connect_wizard.stuck.fix_keys").to_string()
                        } else {
                            t!("connect_wizard.stuck.own_keys").to_string()
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.fixing_keys = true;
                            cx.notify();
                        }))
                        .render(),
                );
            }
        }
        screen.with_log()
    }

    /// Whether the install is of a core on this computer: its address is this computer's own, not
    /// a server's the user can name for the exchange's whitelist.
    fn job_local(&self, cx: &App) -> bool {
        let job = self.backend.read(cx).core_new.as_ref();
        job.is_some_and(|job| job.local)
    }

    /// "Remove the install": the core, its service and firewall rule leave the server; a core on
    /// this computer is deleted with its service and folder.
    fn remove_button(&self, cx: &mut Context<Self>) -> AnyElement {
        MoonButton::new("cw-remove")
            .size(design::CONTROL_TIER)
            .label(t!("connect_wizard.remove.button").to_string())
            .on_click(cx.listener(|this, _, _, cx| {
                this.fixing_keys = false;
                this.command(NewCommand::Remove, cx);
            }))
            .render()
            .into_any_element()
    }

    /// "Back": to the start screen, dropping an install that is over or not begun; from the attach
    /// branch to the question that led into it.
    pub(super) fn back_button(&self, cx: &mut Context<Self>) -> AnyElement {
        MoonButton::new("cw-back")
            .size(design::CONTROL_TIER)
            .label(t!("connect_wizard.back").to_string())
            .on_click(cx.listener(|this, _, _, cx| {
                if this.branch == Some(Branch::Attach) {
                    this.back_to_question(cx);
                } else {
                    this.back_to_start(cx);
                }
            }))
            .render()
            .into_any_element()
    }

    /// "Connect another one": back to the start with this core done.
    pub(super) fn again_button(&self, cx: &mut Context<Self>) -> AnyElement {
        MoonButton::new("cw-again")
            .size(design::CONTROL_TIER)
            .label(t!("connect_wizard.again").to_string())
            .on_click(cx.listener(|this, _, _, cx| {
                this.by_key.forget_attempt();
                this.back_to_start(cx);
            }))
            .render()
            .into_any_element()
    }

    /// "Done": closes the wizard.
    pub(super) fn finish_button(&self, cx: &mut Context<Self>) -> AnyElement {
        MoonButton::new("cw-finish")
            .primary()
            .size(design::CONTROL_TIER)
            .label(t!("connect_wizard.finish").to_string())
            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
            .render()
            .into_any_element()
    }
}

/// A step that runs: a spinner and what it does.
fn waiting(title: impl Into<String>, doing: impl Into<SharedString>, cx: &App) -> Screen {
    Screen::new(title).child(
        h_flex()
            .items_center()
            .gap(design::ui_px(cx, 8.0))
            .child(MoonSpinner::new())
            .child(doing.into()),
    )
}

/// The cores of `running` that `pick` takes, by folder and exchange in one line; `None` when it
/// takes none.
fn cores_line(running: &[RunningCore], pick: impl Fn(&RunningCore) -> bool) -> Option<String> {
    let names: Vec<_> = running
        .iter()
        .filter(|core| pick(core))
        .map(|core| match core.exchange.as_str() {
            "" => core.dir.clone(),
            exchange => format!("{} ({exchange})", core.dir),
        })
        .collect();
    (!names.is_empty()).then(|| names.join(", "))
}

/// One fact of the server check, marked fine or not.
fn fact(fine: bool, text: String, cx: &App) -> impl IntoElement {
    let p = MoonPalette::active(cx);
    h_flex()
        .items_start()
        .gap(design::ui_px(cx, 8.0))
        .child(
            div()
                .flex_none()
                .text_color(rgba_from(if fine { p.green_text } else { p.amber }, 1.0))
                .child(if fine { "✓" } else { "!" }),
        )
        .child(div().flex_1().min_w(px(0.0)).child(text))
}

/// The core's status in one line, for while it settles.
fn status_line(status: &CoreStatus) -> String {
    let state = state_text(&status.state);
    t!(
        "connect_wizard.login.status",
        state = &state,
        exchange = &status.exchange_name,
        listening = if status.moonproto_listening {
            "✓"
        } else {
            "—"
        }
    )
    .to_string()
}

#[cfg(test)]
mod tests;
