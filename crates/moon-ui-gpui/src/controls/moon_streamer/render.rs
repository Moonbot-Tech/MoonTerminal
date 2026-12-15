//! The Moon Streamer block's body: one titled group in the right column of the General page —
//! reception with its source and status, distribution with its status — drawn from what the core
//! last reported.
//!
//! Compact on purpose: it shares a half-width column with the risk limits, so every explanation
//! that is not needed right now stays out — the receive hint shows only while reception is off,
//! the common-streamer warning only while Common is selected, the subscriber report only on
//! request. The firewall line keeps room for three lines, which its own answers fit, so a press
//! that swaps its text moves neither its button nor the host's OK below the block.

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    MoonButton, MoonButtonVariant, MoonCheckbox, MoonGroupBox, MoonInput, MoonPalette, MoonRadio,
    MoonText, MoonTextMetrics, MoonTone, h_flex, v_flex,
};
use rust_i18n::t;

use moon_core::feed::{
    ConnStatus, CoreMoonStreamer, MoonStreamerCmd, MoonStreamerReport, MoonStreamerSource,
};

use crate::backend::core_cmds::StreamPortState;
use crate::design;
use crate::panels::popup_group;

use super::MoonStreamerBlock;
use super::text;

/// Build the block for the core it addresses; empty for a core the host should not have shown it
/// for (see `super::shows`), so a race between the host's check and this render draws nothing.
pub(super) fn block(
    this: &mut MoonStreamerBlock,
    window: &mut Window,
    cx: &mut Context<MoonStreamerBlock>,
) -> AnyElement {
    let p = MoonPalette::active(cx);
    let Some((report, subscribers, linux)) = this.core.and_then(|core| {
        let data = this.backend.read(cx).session.store().core(core)?;
        matches!(data.status, ConnStatus::Ready).then(|| {
            (
                data.moon_streamer,
                data.moon_streamer_subscribers.clone(),
                data.is_linux(),
            )
        })
    }) else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let group = popup_group("moon-streamer", t!("moon_streamer.title"))
        .when_some(this.note.clone(), |g, note| {
            g.child(line(note, p.amber, cx))
        });
    let group = match report {
        MoonStreamerReport::Unknown => return div().into_any_element(),
        MoonStreamerReport::Switch(on) => group
            .child(receive_box(on, true, &view))
            .child(paragraph(t!("moon_streamer.switch_only"), p.text_soft, cx)),
        MoonStreamerReport::Full(state) => {
            let seed = match state.source {
                MoonStreamerSource::Custom(ip) => Some(ip),
                MoonStreamerSource::Common => state.last_custom_server,
            };
            this.sync_ip_field(seed, window, cx);
            full_rows(
                this,
                group,
                &state,
                linux,
                subscribers.as_deref(),
                p,
                &view,
                cx,
            )
        }
    };
    group
        .when(this.refused, |g| {
            g.child(line(t!("moon_streamer.refused"), p.red_text, cx))
        })
        .child(line(t!("moon_streamer.immediate"), p.text_muted, cx))
        .into_any_element()
}

/// The rows for a 7.73 N2+ core.
fn full_rows(
    this: &MoonStreamerBlock,
    group: MoonGroupBox,
    state: &CoreMoonStreamer,
    linux: bool,
    subscribers: Option<&str>,
    p: MoonPalette,
    view: &Entity<MoonStreamerBlock>,
    cx: &App,
) -> MoonGroupBox {
    let can = state.can_configure;
    let common = matches!(state.source, MoonStreamerSource::Common);
    let linux_common = text::warns_linux_common(state, linux);
    let (rx_tone, rx_text) = text::reception_line(state);
    let (tx_tone, tx_text) = text::distribution_line(state);
    group
        .when(!can, |g| {
            g.child(paragraph(t!("moon_streamer.locked"), p.amber, cx))
        })
        // Reception: the switch, then what it is doing, with Reconnect beside the status.
        .child(receive_box(state.receive_enabled, can, view))
        // On a Linux core about to receive from Common the line under the switch says what that
        // costs, before the press.
        .when(!state.receive_enabled, |g| {
            g.child(if linux_common {
                paragraph(t!("moon_streamer.common_linux"), p.red_text, cx)
            } else {
                paragraph(t!("moon_streamer.receive_hint"), p.text_soft, cx)
            })
        })
        .child(
            h_flex()
                .w_full()
                .items_center()
                .gap(design::ui_px(cx, 6.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(paragraph(rx_text, rx_tone.color(p), cx)),
                )
                .when(state.receive_enabled, |row| {
                    row.child(button(
                        "moon-streamer-reconnect",
                        t!("moon_streamer.reconnect").to_string(),
                        can,
                        view,
                        |this, cx| this.send(MoonStreamerCmd::Reconnect, cx),
                    ))
                }),
        )
        .when(state.receive_enabled && state.receiver.online, |g| {
            g.child(line(
                t!(
                    "moon_streamer.rx.source_users",
                    n = state.receiver.source_users
                ),
                p.text_soft,
                cx,
            ))
        })
        // The source.
        .child(source_rows(this, state, can, view, cx))
        .when(common, |g| {
            g.child(if linux_common && state.receive_enabled {
                paragraph(t!("moon_streamer.common_linux"), p.red_text, cx)
            } else {
                paragraph(t!("moon_streamer.common_hint"), p.amber, cx)
            })
        })
        .when(this.ip_invalid, |g| {
            g.child(line(t!("moon_streamer.ip_invalid"), p.red_text, cx))
        })
        // Distribution: the switch, its status, and the subscriber report on request.
        .child(
            MoonCheckbox::new("moon-streamer-distribute")
                .label(t!("moon_streamer.distribute").to_string())
                .checked(state.distribution_enabled)
                .disabled(!can)
                .on_change({
                    let view = view.clone();
                    move |on: &bool, _w, app| {
                        let on = *on;
                        view.update(app, |this, cx| {
                            this.send(MoonStreamerCmd::SetDistribution(on), cx)
                        });
                    }
                }),
        )
        .when(state.distribution_enabled, |g| {
            g.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(design::ui_px(cx, 6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(paragraph(tx_text, tx_tone.color(p), cx)),
                    )
                    .child(button(
                        "moon-streamer-subscribers",
                        t!("moon_streamer.subscribers").to_string(),
                        can,
                        view,
                        |this, cx| {
                            this.show_subscribers = !this.show_subscribers;
                            if this.show_subscribers {
                                this.send(MoonStreamerCmd::RequestSubscribers, cx);
                            } else {
                                cx.notify();
                            }
                        },
                    )),
            )
            .child(line(
                if state.distribution.port_ping_seen {
                    t!("moon_streamer.tx.ping_seen")
                } else {
                    t!("moon_streamer.tx.ping_never")
                },
                p.text_soft,
                cx,
            ))
            .children(port_row(this, state, p, view, cx))
        })
        .when(this.show_subscribers && state.distribution_enabled, |g| {
            let (text, color) = match subscribers {
                None => (
                    t!("moon_streamer.subscribers_waiting").to_string(),
                    p.text_muted,
                ),
                Some(text) if text.trim().is_empty() => (
                    t!("moon_streamer.subscribers_empty").to_string(),
                    p.text_muted,
                ),
                Some(text) => (text.to_string(), p.text),
            };
            g.child(subscriber_report(text, color, cx))
        })
}

/// Text lines the firewall row keeps room for beside its button: what its longest own answer takes
/// there. A reason the server gave in its own words may still run longer.
const PORT_LINES: f32 = 3.0;

/// The stream port in the server's firewall: what is known of it, and the button that opens it on
/// a server the terminal can enter. `None` when there is nothing to say (see `text::port_line`).
fn port_row(
    this: &MoonStreamerBlock,
    state: &CoreMoonStreamer,
    p: MoonPalette,
    view: &Entity<MoonStreamerBlock>,
    cx: &App,
) -> Option<AnyElement> {
    let port = state.udp_port;
    let face = this.port_face(port, cx)?;
    let (tone, text) = text::port_line(
        face.access,
        &face.state,
        port,
        state.distribution.port_ping_seen,
    )?;
    Some(
        h_flex()
            .w_full()
            .items_start()
            .when(face.access, |row| {
                row.min_h(px(paragraph_metrics(cx).line_height * PORT_LINES))
            })
            .gap(design::ui_px(cx, 6.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(paragraph(text, tone.color(p), cx)),
            )
            .when(face.access, |row| {
                row.child(button(
                    "moon-streamer-open-port",
                    t!("moon_streamer.port.open").to_string(),
                    face.state != StreamPortState::Running,
                    view,
                    move |this, cx| this.open_port(port, cx),
                ))
            })
            .into_any_element(),
    )
}

/// The source: Moonbot's common server, or the user's own by address on its own row so the field
/// keeps a usable width in a half-width column, with the last custom server one click away.
fn source_rows(
    this: &MoonStreamerBlock,
    state: &CoreMoonStreamer,
    can: bool,
    view: &Entity<MoonStreamerBlock>,
    cx: &App,
) -> impl IntoElement {
    let common = matches!(state.source, MoonStreamerSource::Common);
    let last = state
        .last_custom_server
        .filter(|ip| common || state.source != MoonStreamerSource::Custom(*ip));
    v_flex()
        .w_full()
        .gap(design::ui_px(cx, 4.0))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .gap(design::ui_px(cx, 12.0))
                .child(
                    MoonRadio::new("moon-streamer-src-common")
                        .label(t!("moon_streamer.source_common").to_string())
                        .checked(common)
                        .disabled(!can)
                        .on_change({
                            let view = view.clone();
                            move |_, _w, app| {
                                if common {
                                    return;
                                }
                                view.update(app, |this, cx| {
                                    this.send(
                                        MoonStreamerCmd::SetSource(MoonStreamerSource::Common),
                                        cx,
                                    )
                                });
                            }
                        }),
                )
                .child(
                    MoonRadio::new("moon-streamer-src-custom")
                        .label(t!("moon_streamer.source_custom").to_string())
                        .checked(!common)
                        .disabled(!can)
                        .on_change({
                            let view = view.clone();
                            // Picking "own server" applies what the field holds: the radio alone
                            // has no address to send.
                            move |_, _w, app| view.update(app, |this, cx| this.apply_custom_ip(cx))
                        }),
                ),
        )
        .child(
            h_flex()
                .w_full()
                .items_center()
                .gap(design::ui_px(cx, 6.0))
                .when_some(this.ip.clone(), |row, field| {
                    row.child(
                        div().flex_1().min_w_0().child(
                            MoonInput::new("moon-streamer-ip")
                                .state(&field)
                                .size(design::INPUT_SIZE)
                                .disabled(!can)
                                .placeholder(t!("moon_streamer.ip_placeholder").to_string())
                                .when(this.ip_invalid, |i| i.tone(MoonTone::Danger).selected(true)),
                        ),
                    )
                })
                .child(button(
                    "moon-streamer-ip-apply",
                    t!("moon_streamer.ip_apply").to_string(),
                    can,
                    view,
                    |this, cx| this.apply_custom_ip(cx),
                )),
        )
        .when_some(last, |c, ip| {
            c.child(h_flex().child(button(
                "moon-streamer-last-custom",
                t!("moon_streamer.last_custom", ip = ip.to_string()).to_string(),
                can,
                view,
                move |this, cx| {
                    this.send(
                        MoonStreamerCmd::SetSource(MoonStreamerSource::Custom(ip)),
                        cx,
                    )
                },
            )))
        })
}

/// The reception switch, shared by the N1 and N2 blocks.
fn receive_box(checked: bool, enabled: bool, view: &Entity<MoonStreamerBlock>) -> impl IntoElement {
    let view = view.clone();
    MoonCheckbox::new("moon-streamer-receive")
        .label(t!("moon_streamer.receive").to_string())
        .checked(checked)
        .disabled(!enabled)
        .on_change(move |on: &bool, _w, app| {
            let on = *on;
            view.update(app, |this, cx| {
                this.send(MoonStreamerCmd::SetReceive(on), cx)
            });
        })
}

/// A soft action button that runs `act` on the block.
fn button(
    id: &'static str,
    label: String,
    enabled: bool,
    view: &Entity<MoonStreamerBlock>,
    act: impl Fn(&mut MoonStreamerBlock, &mut Context<MoonStreamerBlock>) + 'static,
) -> impl IntoElement {
    let view = view.clone();
    MoonButton::new(id)
        .label(label)
        .variant(MoonButtonVariant::Soft)
        .disabled(!enabled)
        .padding_x(10.0)
        .on_click(move |_, _w, app| view.update(app, |this, cx| act(this, cx)))
        .render()
}

/// One line of caption text in a colour.
fn line(text: impl Into<SharedString>, color: u32, cx: &App) -> impl IntoElement {
    div()
        .w_full()
        .min_w_0()
        .text_size(design::t_caption(cx))
        .text_color(rgb(color))
        .child(text.into())
}

/// Size and line height of [`paragraph`]'s text, as rendered.
fn paragraph_metrics(cx: &App) -> MoonTextMetrics {
    design::text_metrics(cx, -2.0, 13.0)
}

/// A wrapping paragraph in a colour, for the lines that may run longer than the column.
fn paragraph(text: impl Into<SharedString>, color: u32, cx: &App) -> impl IntoElement {
    div().w_full().min_w_0().child(
        MoonText::new(text)
            .color(color)
            .rendered_metrics(paragraph_metrics(cx))
            .uppercase(false)
            .wrap()
            .render(),
    )
}

/// The subscriber report as the core formats it, in the mono face so its columns line up.
fn subscriber_report(text: String, color: u32, cx: &App) -> impl IntoElement {
    div()
        .w_full()
        .min_w_0()
        .font_family(design::mono())
        .text_size(design::t_caption(cx))
        .text_color(rgb(color))
        .whitespace_normal()
        .child(text)
}
