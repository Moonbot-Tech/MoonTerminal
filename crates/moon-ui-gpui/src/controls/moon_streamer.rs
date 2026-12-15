//! The Moon Streamer block: one core's stream reception and distribution, drawn in the right
//! column of the General page by both faces of the core-settings gear — the compact popup under
//! Actions, the expert window under the risk limits — and the badge Core Status puts beside a core
//! that uses the streamer.
//!
//! Unlike everything around it on that page, this block stages nothing. Each control is a request
//! the core acts on at once, the way Moonbot's own Moon Streamer window behaves, so the block says
//! so under itself and OK has nothing of it to send. That is also why it is its own entity rather
//! than a function of either host: it owns the address field and the refresh timer, and both hosts
//! only tell it which core to show.
//!
//! Refresh. The core pushes its Moon Streamer state only when a switch changes; the link counters
//! arrive only in answer to a refresh. While the block is drawn it asks its core every
//! `MOON_STREAMER_REFRESH_MS` — the timer re-arms from `render`, so a block that stops being
//! drawn stops asking by itself, with nothing for either host to tear down.

pub(crate) mod badge;
pub(crate) mod text;

mod render;

use std::net::Ipv4Addr;
use std::time::Duration;

use gpui::*;
use moon_ui::{MoonInputEvent, MoonInputState};

use moon_core::feed::{ConnStatus, MoonStreamerCmd, MoonStreamerSource};
use moon_core::session::{CoreId, MOON_STREAMER_REFRESH_MS};
use moon_remote::core_cmds::Cmd;

use crate::Backend;
use crate::backend::core_cmds::{CmdArgs, CmdRequest, StreamPortState, core_host_port};

/// What the block draws from the Backend, compared on every notification to decide a repaint.
#[derive(Clone, PartialEq)]
struct Seen {
    /// The store's revision of the core's streamer state.
    rev: u64,
    ready: bool,
    /// `CoreData::is_linux`.
    linux: bool,
    port: StreamPortState,
}

/// The stream port in the firewall of the core's server, as the block offers it.
struct PortFace {
    /// Whether the terminal holds a login for that server, without which it can open nothing.
    access: bool,
    state: StreamPortState,
}

/// The block's state for the core it shows.
pub(crate) struct MoonStreamerBlock {
    backend: Entity<Backend>,
    /// The core the block addresses; `None` draws a placeholder.
    core: Option<CoreId>,
    /// A line the host wants above the block — the expert window's "this block addresses one core".
    note: Option<SharedString>,
    /// The custom-server address field, created on the first render that has a window.
    ip: Option<Entity<MoonInputState>>,
    /// The core and address the field was last seeded with. A new core, or a new address reported
    /// by the core, reseeds it; the trader's own typing does not move this.
    ip_seed: Option<(CoreId, Option<Ipv4Addr>)>,
    /// Whether the last Apply was refused for an address that does not parse.
    ip_invalid: bool,
    /// Whether the subscriber report is unfolded under the distribution group.
    show_subscribers: bool,
    /// What was last drawn from the Backend — the repaint gate on its notifications.
    seen: Option<Seen>,
    /// The armed refresh timer. Replaced, never cleared from inside its own body: dropping a task
    /// from inside it would cancel the body.
    poll: Option<Task<()>>,
    /// Set by the timer when it fires, so the next render asks again and re-arms it.
    poll_fired: bool,
    /// Whether the last request could not be queued; the block says so under the controls.
    refused: bool,
}

/// Whether a core gets the Moon Streamer block at all.
///
/// Only a connected core that reports the streamer: a 7.73 N2+ core its full state, an N1 core
/// its reception switch. An older core, or one that has not sent its runtime report yet, gets no
/// block — a block that could only say "not supported" would cost the General page its room.
///
/// Args:
///     backend: The backend that owns the session store.
///     core: The core the host addresses.
///
/// Returns:
///     Whether the host should draw the block.
pub(crate) fn shows(backend: &Backend, core: Option<CoreId>) -> bool {
    core.and_then(|core| backend.session.store().core(core))
        .is_some_and(|data| {
            matches!(data.status, ConnStatus::Ready)
                && data.moon_streamer != moon_core::feed::MoonStreamerReport::Unknown
        })
}

impl MoonStreamerBlock {
    /// Create the block with no core; the host names one with [`Self::set_core`].
    pub(crate) fn new(backend: Entity<Backend>, cx: &mut Context<Self>) -> Self {
        // The Backend notifies far more often than a core's streamer state changes, so the repaint
        // is gated on the core's own revision and readiness.
        cx.observe(&backend, |this, _, cx| {
            let seen = this.observed(cx);
            if seen != this.seen {
                // A lost or regained link ends what the block held for the old session: the store
                // dropped the subscriber report, which moonproto wants asked for again, and a
                // refusal from before the outage no longer describes anything on screen.
                // Only a flip between two observations of the same core counts: `None` is the
                // first look after `new` or `set_core`, not a link that just came back.
                if let (Some(was), Some(now)) = (&this.seen, &seen)
                    && was.ready != now.ready
                {
                    this.show_subscribers = false;
                    this.refused = false;
                }
                this.seen = seen;
                cx.notify();
            }
        })
        .detach();
        Self {
            backend,
            core: None,
            note: None,
            ip: None,
            ip_seed: None,
            ip_invalid: false,
            show_subscribers: false,
            seen: None,
            poll: None,
            poll_fired: false,
            refused: false,
        }
    }

    /// Point the block at a core, and give it the line to print above itself.
    ///
    /// Called by the host on every render; only a change does anything. A new core drops what the
    /// block held for the previous one — the folded report, a refusal — and is refreshed at once.
    pub(crate) fn set_core(
        &mut self,
        core: Option<CoreId>,
        note: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        if self.note != note {
            self.note = note;
            cx.notify();
        }
        if self.core == core {
            return;
        }
        self.core = core;
        self.show_subscribers = false;
        self.ip_invalid = false;
        self.refused = false;
        self.seen = None;
        self.poll_fired = true;
        cx.notify();
    }

    /// What the repaint gate compares. The firewall command's progress belongs here because no
    /// core revision moves with it; the server login does not, since adding one takes another
    /// window and the next refresh of this block picks it up.
    fn observed(&self, cx: &App) -> Option<Seen> {
        let core = self.core?;
        let b = self.backend.read(cx);
        let data = b.session.store().core(core)?;
        let port = data
            .moon_streamer
            .full()
            .filter(|state| state.distribution_enabled)
            .zip(b.config.servers.iter().find(|s| s.id == core))
            .map_or(StreamPortState::Idle, |(state, server)| {
                b.core_cmds_stream_port(server.uid, state.udp_port)
            });
        Some(Seen {
            rev: data.moon_streamer_rev,
            ready: matches!(data.status, ConnStatus::Ready),
            linux: data.is_linux(),
            port,
        })
    }

    /// The stream port `port` of the block's core in its server's firewall.
    fn port_face(&self, port: u16, cx: &App) -> Option<PortFace> {
        let core = self.core?;
        let b = self.backend.read(cx);
        let server = b.config.servers.iter().find(|s| s.id == core)?;
        Some(PortFace {
            access: core_host_port(server)
                .is_some_and(|(host, _)| b.core_cmds_login_for(&host).is_some()),
            state: b.core_cmds_stream_port(server.uid, port),
        })
    }

    /// Ask the core's server to let its stream port through the firewall, on the user's press.
    fn open_port(&mut self, port: u16, cx: &mut Context<Self>) {
        let Some(core) = self.core else {
            return;
        };
        self.backend.update(cx, |b, bcx| {
            let Some(uid) = b
                .config
                .servers
                .iter()
                .find(|s| s.id == core)
                .map(|s| s.uid)
            else {
                return;
            };
            b.core_cmds_send(
                uid,
                CmdRequest::Run {
                    cmd: Cmd::OpenStreamPort,
                    args: CmdArgs::StreamPort(port),
                },
            );
            bcx.notify();
        });
        cx.notify();
    }

    /// Ask the core for fresh counters and arm the next ask, unless a timer is already pending.
    ///
    /// The session's per-core stamp keeps this and the background tick from both asking within one
    /// interval.
    fn keep_fresh(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core else {
            return;
        };
        if self.poll.is_some() && !self.poll_fired {
            return;
        }
        self.poll_fired = false;
        let now_ms = moon_core::util::now_unix_ms_i64();
        self.backend.update(cx, |b, _| {
            b.session
                .refresh_moon_streamer(core, now_ms, MOON_STREAMER_REFRESH_MS);
        });
        self.poll = Some(cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            executor
                .timer(Duration::from_millis(MOON_STREAMER_REFRESH_MS as u64))
                .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.poll_fired = true;
                    cx.notify();
                });
            });
        }));
    }

    /// Queue one request for the block's core, remembering why it was refused if it was.
    fn send(&mut self, cmd: MoonStreamerCmd, cx: &mut Context<Self>) {
        let Some(core) = self.core else {
            return;
        };
        let result = self.backend.read(cx).session.moon_streamer(core, cmd);
        // The reason is the session's English wording, for the log; the block says it in the
        // reader's language and points there.
        self.refused = match result {
            Ok(()) => false,
            Err(error) => {
                log::warn!("moon streamer request to core {core} refused: {error:#}");
                true
            }
        };
        cx.notify();
    }

    /// Apply the address typed into the custom-server field as the core's source.
    fn apply_custom_ip(&mut self, cx: &mut Context<Self>) {
        let Some(field) = self.ip.as_ref() else {
            return;
        };
        let typed = field.read(cx).value().to_string();
        match text::parse_server_ip(&typed) {
            Some(ip) => {
                self.ip_invalid = false;
                self.send(
                    MoonStreamerCmd::SetSource(MoonStreamerSource::Custom(ip)),
                    cx,
                );
            }
            None => {
                self.ip_invalid = true;
                cx.notify();
            }
        }
    }

    /// Create the address field once, and reseed it whenever the core or the address it reports
    /// changes.
    ///
    /// Args:
    ///     seed: The address to show — the selected custom server, else the last one the core
    ///         stored — or `None` for an empty field.
    fn sync_ip_field(
        &mut self,
        seed: Option<Ipv4Addr>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core else {
            return;
        };
        let text = seed.map(|ip| ip.to_string()).unwrap_or_default();
        match self.ip.as_ref() {
            None => {
                let field = cx.new(|c| MoonInputState::new(window, c).default_value(text));
                // Enter applies, as the button beside it does; typing only clears a stale refusal.
                cx.subscribe(
                    &field,
                    |this: &mut Self, _, ev: &MoonInputEvent, cx| match ev {
                        MoonInputEvent::PressEnter { .. } => this.apply_custom_ip(cx),
                        MoonInputEvent::Change if this.ip_invalid => {
                            this.ip_invalid = false;
                            cx.notify();
                        }
                        _ => {}
                    },
                )
                .detach();
                self.ip = Some(field);
            }
            Some(field) if self.ip_seed != Some((core, seed)) => {
                field.update(cx, |s, c| s.sync_value(text, c));
            }
            Some(_) => {}
        }
        self.ip_seed = Some((core, seed));
    }
}

impl Render for MoonStreamerBlock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.keep_fresh(cx);
        render::block(self, window, cx)
    }
}
