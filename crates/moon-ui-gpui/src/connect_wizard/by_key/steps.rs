//! Instruction screen bodies, ready to receive the wizard's action callbacks.

use std::rc::Rc;

use gpui::*;
use moon_ui::{MoonInput, MoonInputState, MoonSelectableCard, MoonSpinner, h_flex, v_flex};
use rust_i18n::t;

use super::logic::Host;
use super::parts::{self, Callout};
use crate::connect_wizard::render::{Screen, link, note};
use crate::connect_wizard::start::option_body;
use crate::controls::marks::System;
use crate::design;

/// Narrowest card of a place where the core can run, unscaled; narrower ones go to the next row.
const HOST_MIN_W: f32 = 150.0;

/// Display facts for the port instructions, independent of the input's pending text.
pub(super) struct PortOptions {
    pub(super) host: Host,
    pub(super) command_port: u16,
    pub(super) copied: bool,
}

/// Where the core runs, and what that answer needs before a key: a port opened on a Windows server,
/// nothing on this computer, an SSH login on a Linux one. A key already copied skips all of it.
pub(super) fn port_screen(
    options: PortOptions,
    port: &Entity<MoonInputState>,
    on_host: impl Fn(Host, &ClickEvent, &mut Window, &mut App) + 'static,
    on_key_at_hand: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_copy: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Screen {
    let PortOptions {
        host,
        command_port,
        copied,
    } = options;
    let on_host = Rc::new(on_host);
    let hosts = h_flex()
        .id("cw-key-hosts")
        .debug_selector(|| "cw-key-hosts".into())
        .w_full()
        .min_w(px(0.0))
        .flex_wrap()
        .items_stretch()
        .gap(design::ui_px(cx, 10.0))
        .children(
            [
                (
                    Host::WindowsServer,
                    System::Windows,
                    "cw-key-server",
                    t!("connect_wizard.by_key.where_server"),
                    t!("connect_wizard.by_key.next_server"),
                ),
                (
                    Host::LinuxServer,
                    System::Linux,
                    "cw-key-linux",
                    t!("connect_wizard.by_key.where_linux"),
                    t!("connect_wizard.by_key.next_linux"),
                ),
                (
                    Host::ThisComputer,
                    System::here(),
                    "cw-key-local",
                    t!("connect_wizard.by_key.where_local"),
                    t!("connect_wizard.by_key.next_local"),
                ),
            ]
            .into_iter()
            .map(|(value, system, id, title, next)| {
                let on_host = on_host.clone();
                let body = option_body(Some(system), title.into(), next.into(), None, cx);
                let card = MoonSelectableCard::new(id)
                    .selected(host == value)
                    .on_click(move |event, window, cx| on_host(value, event, window, cx))
                    .child(body);
                // A one-cell grid stretches the card to the tallest of its row and lets its text wrap.
                div()
                    .grid()
                    .grid_cols(1)
                    .flex_1()
                    .min_w(design::font_w_px(cx, HOST_MIN_W))
                    .child(card)
            }),
        );
    let key_at_hand = h_flex()
        .debug_selector(|| "cw-key-at-hand".into())
        .w_full()
        .min_w(px(0.0))
        .flex_wrap()
        .gap(design::ui_px(cx, 6.0))
        .child(note(t!("connect_wizard.by_key.at_hand"), cx))
        .child(
            link(
                "cw-key-at-hand",
                t!("connect_wizard.by_key.at_hand_go").to_string(),
                cx,
            )
            .on_click(on_key_at_hand),
        );
    let screen = Screen::new(t!("connect_wizard.by_key.where"))
        .child(hosts)
        .child(key_at_hand);
    if host == Host::LinuxServer {
        return screen;
    }
    let port_row = v_flex()
        .w_full()
        .min_w(px(0.0))
        .gap(design::ui_px(cx, 4.0))
        .child(note(t!("connect_wizard.server.port"), cx))
        .child(
            h_flex()
                .w_full()
                .flex_wrap()
                .items_center()
                .gap(design::ui_px(cx, 10.0))
                .child(
                    div()
                        .debug_selector(|| "cw-key-port".into())
                        .w(design::ui_px(cx, 90.0))
                        .flex_none()
                        .child(
                            MoonInput::new("cw-key-port")
                                .state(port)
                                .size(design::INPUT_SIZE),
                        ),
                )
                .child(
                    note(t!("connect_wizard.by_key.port_hint"), cx)
                        .debug_selector(|| "cw-key-port-hint".into())
                        .flex_1()
                        .min_w(px(0.0)),
                ),
        );
    if host == Host::ThisComputer {
        return screen.child(port_row).child(parts::callout(
            Callout::Ok,
            t!("connect_wizard.by_key.local_title").to_string(),
            t!("connect_wizard.by_key.local_body").to_string(),
            cx,
        ));
    }
    screen
        .child(
            v_flex()
                .w_full()
                .min_w(px(0.0))
                .gap(design::ui_px(cx, 4.0))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t!("connect_wizard.by_key.port_title").to_string()),
                )
                .child(note(t!("connect_wizard.by_key.port_sub"), cx)),
        )
        .child(port_row)
        .child(note(t!("connect_wizard.by_key.command"), cx))
        .child(parts::code_box(command_port, copied, on_copy, cx))
        .child(note(t!("connect_wizard.by_key.command_where"), cx))
        .child(parts::callout(
            Callout::Info,
            t!("connect_wizard.by_key.hoster_title").to_string(),
            t!("connect_wizard.by_key.hoster_body", port = command_port).to_string(),
            cx,
        ))
}

/// Ordered Moonbot actions avoid repeating the navigation path in the checklist.
///
/// The key comes first: Moonbot's "New Key" reloads its window from the saved settings, so a
/// mode tick or a port typed before it and not yet applied is silently dropped.
pub(super) fn moonbot_screen(port: u16, cx: &App) -> Screen {
    let items = vec![
        parts::item(
            1,
            "connect_wizard.by_key.step1",
            Some("connect_wizard.by_key.step1_note"),
            cx,
        ),
        parts::numbered_item(
            2,
            t!("connect_wizard.by_key.step2", port = port),
            vec![],
            cx,
        ),
        parts::numbered_item(
            3,
            t!("connect_wizard.by_key.step3"),
            vec![
                note(t!("connect_wizard.by_key.step3_note"), cx).into_any_element(),
                parts::status_line(
                    t!("connect_wizard.by_key.step3_ok", port = port).to_string(),
                    cx,
                )
                .into_any_element(),
            ],
            cx,
        ),
        parts::numbered_item(
            4,
            t!("connect_wizard.by_key.step4"),
            vec![
                note(t!("connect_wizard.by_key.step4_need"), cx).into_any_element(),
                parts::status_line(
                    t!("connect_wizard.by_key.step4_ok", port = port).to_string(),
                    cx,
                )
                .into_any_element(),
                note(t!("connect_wizard.by_key.step4_warn"), cx).into_any_element(),
            ],
            cx,
        ),
        parts::item(
            5,
            "connect_wizard.by_key.step5",
            Some("connect_wizard.by_key.step5_note"),
            cx,
        ),
    ];
    Screen::new(t!("connect_wizard.by_key.moonbot_title"))
        .sub(t!("connect_wizard.by_key.moonbot_sub"))
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .child(t!("connect_wizard.by_key.path").to_string()),
        )
        .child(parts::numbered_list(items, cx))
}

/// A new row accepts its name alongside the exported key.
pub(super) fn key_form(
    name: &Entity<MoonInputState>,
    key: &Entity<MoonInputState>,
    on_paste: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    v_flex()
        .w_full()
        .min_w(px(0.0))
        .gap(design::ui_px(cx, 12.0))
        .child(parts::input_field(
            "cw-key-name",
            t!("connect_wizard.by_key.name").to_string(),
            name,
            String::new(),
            cx,
        ))
        .child(parts::key_row(key, on_paste, cx))
}

/// Warn about an old key port before the caller offers its explicit override action.
pub(super) fn key_screen(
    name: &Entity<MoonInputState>,
    key: &Entity<MoonInputState>,
    mismatch: Option<u16>,
    chosen: u16,
    on_paste: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Screen {
    let mut screen = Screen::new(t!("connect_wizard.by_key.key_title"))
        .sub(t!("connect_wizard.by_key.key_sub"))
        .child(key_form(name, key, on_paste, cx));
    if let Some(key) = mismatch {
        screen = screen.child(parts::mismatch_callout(key, chosen, cx));
    }
    screen
}

/// Waiting names the actual target without claiming a failure before it is observed.
pub(super) fn connecting_screen(address: &str, cx: &App) -> Screen {
    Screen::new(t!("connect_wizard.by_key.connecting_title"))
        .child(
            h_flex()
                .w_full()
                .min_w(px(0.0))
                .items_center()
                .gap(design::ui_px(cx, 8.0))
                .child(MoonSpinner::new())
                .child(
                    div().flex_1().min_w(px(0.0)).child(
                        t!("connect_wizard.by_key.connecting_at", addr = address).to_string(),
                    ),
                ),
        )
        .child(note(t!("connect_wizard.by_key.connecting_note"), cx))
}
