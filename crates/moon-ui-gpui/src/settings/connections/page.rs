//! The Cores page in the live window: gathers the draft into a [`CoresModel`] and a
//! [`CoreCard`], hands the list and card builders their live parts (status dot with the verdict
//! tooltip, group icon with its picker), and runs every [`CoreAction`] against the draft.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::*;
use moon_ui::{
    MoonButton, MoonButtonSize, MoonButtonVariant, MoonContextMenuWindowExt as _, MoonInput,
    MoonInputState, MoonMenuItem, MoonPalette, MoonPopover, MoonPopoverPlacement, MoonSelect,
    MoonTone, MoonWindowExt as _, h_flex, rgba_from, v_flex,
};
use rust_i18n::t;

use super::SettingsView;
use super::core_menu::{self, MenuCmd, MenuRow};
use super::cores::{
    CardInputs, CoreAct, CoreAction, CoreCard, ListParts, core_card, cores_empty, cores_list,
    cores_split, deletes,
};
use super::entries::{CoreDot, CoreListRow, cores_model, valid_selection};
use super::tab::{apply_group_transport, group_icon, icon_picker_grid, sorted_group_rows};
use super::table::{
    apply_pasted_key, feed_count, feed_get, feed_set, set_core_active, set_for_station, status_dot,
};
use crate::backend::core_cmds::{MenuForm, core_host_port, menu_form};
use crate::design;
use crate::settings::Tab;
use crate::settings::common::column_row;

/// Label column of the market-source and core-order card, unscaled.
const SELECT_LABEL_W: f32 = 250.0;
/// Widest the two selects beside it get, unscaled.
const SELECT_W: f32 = 320.0;
use crate::settings::frame::PageParts;
use moon_core::config::{AppConfig, ServerConfig, TransportVersion};

/// Move draft core `i` to group `name`, keeping the group rows in step.
///
/// An empty name is the unnamed group that cores stored before a name was required (#1061): the
/// group menu lists it as a blank row, and choosing it joins that window. It is accepted only
/// while some core already sits there, so this setter can never START a new unnamed group.
///
/// Returns:
///     Whether the core moved.
pub(crate) fn set_core_group(p: &mut AppConfig, i: usize, name: &str) -> bool {
    let name = name.trim();
    if name.is_empty() && !p.servers.iter().any(|s| s.group.is_empty()) {
        return false;
    }
    let Some(s) = p.servers.get_mut(i) else {
        return false;
    };
    if s.group == name {
        return false;
    }
    s.group = name.to_string();
    super::sync_groups_from_servers(&p.servers, &mut p.groups);
    true
}

impl SettingsView {
    /// Run `f` on the selected draft core; notifies when it reports a change.
    fn edit_selected(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut ServerConfig) -> bool) {
        let Some(i) = self.conn_selected_index() else {
            return;
        };
        self.backend.update(cx, |b, bcx| {
            if let Some(s) = b.preview.as_mut().and_then(|p| p.servers.get_mut(i))
                && f(s)
            {
                bcx.notify();
            }
        });
        cx.notify();
    }

    /// Run one action of the Cores page against the draft.
    ///
    /// Args:
    ///     action: What the user did.
    ///     window: Settings window, for dialogs, menus and editor rebuilds.
    ///     cx: Settings context.
    pub(in crate::settings) fn on_core_action(
        &mut self,
        action: CoreAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(i) = deletes(&action) {
            self.delete_server(i, window, cx);
            return;
        }
        match action {
            CoreAction::Select(key) => {
                self.conn_selected = Some(key);
                let uid = self
                    .conn
                    .iter()
                    .position(|row| row.row_key == key)
                    .and_then(|i| {
                        let b = self.backend.read(cx);
                        let uid = b.preview.as_ref().unwrap_or(&b.config).servers.get(i)?.uid;
                        let server = b.config.servers.iter().find(|server| server.uid == uid)?;
                        let (host, _) = core_host_port(server)?;
                        (core_menu::eligible(&host) && b.core_cmds_login_for(&host).is_some())
                            .then_some(uid)
                    });
                if let Some(uid) = uid {
                    self.backend
                        .update(cx, |b, _| b.core_cmds_request_status(uid));
                }
                cx.notify();
            }
            CoreAction::CoreMenu(uid) => self.open_core_menu(uid, window, cx),
            CoreAction::CoreCmd(uid, cmd) => crate::core_cmds::open_on(
                self.backend.clone(),
                Some(window.window_handle()),
                window.display(cx).map(|display| display.id()),
                uid,
                cmd,
                false,
                cx,
            ),
            CoreAction::BannerRetry(uid) => crate::core_cmds::open_on(
                self.backend.clone(),
                Some(window.window_handle()),
                window.display(cx).map(|display| display.id()),
                uid,
                moon_remote::core_cmds::Cmd::RetryLogin,
                true,
                cx,
            ),
            CoreAction::AddLogin(ip) => crate::connect_wizard::open_login(
                self.backend.clone(),
                Some(window.window_handle()),
                window.display(cx).map(|display| display.id()),
                ip,
                cx,
            ),
            CoreAction::GroupActive(name, on) => {
                self.backend.update(cx, |b, bcx| {
                    if let Some(g) = b
                        .preview
                        .as_mut()
                        .and_then(|p| p.groups.iter_mut().find(|g| g.name == name))
                    {
                        g.active = on;
                        bcx.notify();
                    }
                });
                cx.notify();
            }
            CoreAction::ShowGroup(name) => self.backend.update(cx, |b, bcx| {
                b.show_group_request.push(name);
                bcx.notify();
            }),
            CoreAction::GroupMenu(name) => self.open_group_menu(name, window, cx),
            CoreAction::PickIcon(name) => {
                self.picking = Some(name);
                cx.notify();
            }
            CoreAction::GroupMode(name, mode) => {
                self.backend.update(cx, |b, bcx| {
                    if let Some(p) = b.preview.as_mut()
                        && apply_group_transport(&mut p.servers, &name, mode)
                    {
                        bcx.notify();
                    }
                });
                cx.notify();
            }
            CoreAction::AddCore(group) => self.add_server(group, window, cx),
            CoreAction::Import => self.start_moonbot_import(cx),
            CoreAction::SetActive(on) => self.edit_selected(cx, |s| set_core_active(s, on)),
            CoreAction::ForStation(on) => self.edit_selected(cx, |s| set_for_station(s, on)),
            CoreAction::SetGroup(name) => self.move_selected_to_group(&name, window, cx),
            CoreAction::NewGroup => self.ask_new_group(window, cx),
            CoreAction::Feed(ix, on) => self.edit_selected(cx, |s| {
                let changed = feed_get(&s.feed, ix) != on;
                feed_set(&mut s.feed, ix, on);
                changed
            }),
            CoreAction::Proto(v) => self.edit_selected(cx, |s| {
                let changed = s.transport != v;
                s.transport = v;
                changed
            }),
            CoreAction::Preset(m) => self.edit_selected(cx, |s| {
                let changed = s.workspace_membership != m;
                s.workspace_membership = m;
                changed
            }),
            CoreAction::Total(m) => self.edit_selected(cx, |s| {
                let changed = s.total_mode != m;
                s.total_mode = m;
                changed
            }),
            CoreAction::Disclose(key) => {
                if !self.more_open.remove(key) {
                    self.more_open.insert(key);
                }
                cx.notify();
            }
            CoreAction::PasteKey => self.paste_selected_key(window, cx),
            CoreAction::ChangeKey(uid) => self.ask_change_key(uid, window, cx),
            CoreAction::KeyAskAgain(uid) => self.backend.update(cx, |b, bcx| {
                b.key_change_ask_again(uid);
                bcx.notify();
            }),
            CoreAction::KeyToStation(uid) => self.backend.update(cx, |b, bcx| {
                b.key_change_to_station(uid, bcx);
                bcx.notify();
            }),
            CoreAction::KeyDismiss(uid) => self.backend.update(cx, |b, bcx| {
                b.key_change_dismiss(uid);
                bcx.notify();
            }),
            CoreAction::Reconnect => {
                let Some(i) = self.conn_selected_index() else {
                    return;
                };
                let id = {
                    let b = self.backend.read(cx);
                    b.preview
                        .as_ref()
                        .unwrap_or(&b.config)
                        .servers
                        .get(i)
                        .map(|s| s.id)
                };
                if let Some(id) = id {
                    self.backend.update(cx, |b, bcx| {
                        b.reconnect_request.push(id);
                        bcx.notify();
                    });
                }
            }
            CoreAction::MoveToVps => {
                let Some(i) = self.conn_selected_index() else {
                    return;
                };
                // Only a saved core moves: the move reads its key from servers.enc and its
                // history by uid.
                let saved = {
                    let b = self.backend.read(cx);
                    // The index is the draft's; the saved row is found by its uid.
                    let uid = b
                        .preview
                        .as_ref()
                        .unwrap_or(&b.config)
                        .servers
                        .get(i)
                        .map(|s| s.uid)
                        .filter(|uid| *uid != 0);
                    uid.and_then(|uid| b.config.servers.iter().find(|s| s.uid == uid))
                        .map(|s| s.uid)
                };
                match saved {
                    Some(uid) => crate::connect_wizard::open_move(
                        self.backend.clone(),
                        Some(window.window_handle()),
                        window.display(cx).map(|display| display.id()),
                        uid,
                        cx,
                    ),
                    None => {
                        window.push_notification(
                            moon_ui::MoonNotification::warning(
                                t!("core_move.save_first").to_string(),
                            ),
                            cx,
                        );
                    }
                }
            }
            CoreAction::CompactMode(on) => self.ask_compact_mode(on, window, cx),
            CoreAction::AskDelete => self.ask_delete_core(window, cx),
            CoreAction::DeleteConfirmed(_) => {}
        }
    }

    /// Open the core's command menu from a click handler, preserving draft selection and inputs.
    fn open_core_menu(&mut self, uid: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some((name, ip, form, active)) = ({
            let b = self.backend.read(cx);
            b.config
                .servers
                .iter()
                .find(|server| server.uid == uid)
                .and_then(|server| {
                    let (ip, _) = core_host_port(server)?;
                    if !core_menu::eligible(&ip) {
                        return None;
                    }
                    let facts = b.core_cmds_facts(uid);
                    let located = facts.and_then(|facts| facts.located.as_ref());
                    let form = menu_form(b.core_cmds_login_for(&ip).is_some(), located);
                    let active = facts
                        .and_then(|f| f.info.as_ref())
                        .and_then(|i| i.located.active)
                        .or_else(|| located.and_then(|l| l.active));
                    Some((server.name.clone(), ip, form, active))
                })
        }) else {
            return;
        };
        if form == MenuForm::Checking {
            self.backend
                .update(cx, |b, _| b.core_cmds_request_status(uid));
        }
        self.core_menu_open = Some((uid, form));
        let mut rows = vec![MenuRow::Caption(
            t!("core_cmds.menu.caption", core = name, ip = ip).to_string(),
        )];
        rows.extend(core_menu::core_menu_rows(form, active));
        let weak = cx.entity().downgrade();
        let mut items = Vec::new();
        for row in rows {
            match row {
                MenuRow::Caption(caption) => items.push(MoonMenuItem::label(caption)),
                MenuRow::Separator => items.push(MoonMenuItem::separator()),
                MenuRow::Note(key) => {
                    items.push(MoonMenuItem::label(t!(key).to_string()));
                }
                MenuRow::Item {
                    id,
                    label_key,
                    action,
                    enabled,
                    hint_key,
                    accent,
                } => {
                    let action = match action {
                        MenuCmd::Run(cmd) => CoreAction::CoreCmd(uid, cmd),
                        MenuCmd::AddLogin => CoreAction::AddLogin(ip.clone()),
                    };
                    let weak = weak.clone();
                    let mut item = MoonMenuItem::with_key(id, t!(label_key).to_string())
                        .disabled(!enabled)
                        .tone(if accent {
                            MoonTone::Accent
                        } else {
                            MoonTone::Default
                        })
                        .on_click(move |_, window, app| {
                            window.close_context_menu(app);
                            let _ = weak.update(app, |this, cx| {
                                this.core_menu_open = None;
                                this.on_core_action(action.clone(), window, cx)
                            });
                        });
                    if let Some(key) = hint_key {
                        item = item.right_label(t!(key).to_string());
                    }
                    items.push(item);
                }
            }
        }
        let at = window.mouse_position();
        let dismiss = weak.clone();
        window.open_fitted_moon_context_menu_with_dismiss(
            cx,
            "cores-core-menu",
            at,
            items,
            240.0..=560.0,
            move |window, app| {
                window.close_context_menu(app);
                let _ = dismiss.update(app, |this, _| this.core_menu_open = None);
            },
        );
    }

    /// Reopen a checking menu once its asynchronous ownership answer arrives.
    pub(in crate::settings) fn sync_core_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((uid, previous)) = self.core_menu_open else {
            return;
        };
        let current = self
            .backend
            .read(cx)
            .config
            .servers
            .iter()
            .find_map(|server| {
                if server.uid != uid {
                    return None;
                }
                let (ip, _) = core_host_port(server)?;
                let located = self
                    .backend
                    .read(cx)
                    .core_cmds_facts(uid)
                    .and_then(|facts| facts.located.as_ref());
                Some(menu_form(
                    self.backend.read(cx).core_cmds_login_for(&ip).is_some(),
                    located,
                ))
            });
        let Some(current) = current else {
            self.core_menu_open = None;
            return;
        };
        if !core_menu::needs_reopen(previous, current) {
            return;
        }
        self.core_menu_open = Some((uid, current));
        reopen_core_menu(uid, window, cx);
    }

    /// The "⋯" menu of a group: its icon, one transport mode for every core, a new core.
    fn open_group_menu(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let weak = cx.entity().downgrade();
        let item = |key: String, label: String, action: CoreAction| {
            let weak = weak.clone();
            MoonMenuItem::with_key(key, label).on_click(move |_, window, app| {
                window.close_context_menu(app);
                let _ = weak.update(app, |this, cx| {
                    this.on_core_action(action.clone(), window, cx)
                });
            })
        };
        let mut items = vec![item(
            format!("cores-menu-icon-{name}"),
            t!("conn.list.menu_icon").to_string(),
            CoreAction::PickIcon(name.clone()),
        )];
        items.push(MoonMenuItem::separator());
        items.push(MoonMenuItem::label(t!("conn.list.menu_mode")));
        for v in TransportVersion::ALL {
            items.push(item(
                format!("cores-menu-mode-{name}-{}", v.label()),
                v.label().to_string(),
                CoreAction::GroupMode(name.clone(), v),
            ));
        }
        items.push(MoonMenuItem::separator());
        items.push(item(
            format!("cores-menu-add-{name}"),
            t!("conn.list.add_core").to_string(),
            CoreAction::AddCore(name),
        ));
        let at = window.mouse_position();
        window.open_fitted_moon_context_menu(cx, "cores-group-menu", at, items, 220.0, 560.0);
    }

    /// Move the selected core to `name` in the draft and in its group field.
    fn move_selected_to_group(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.conn_selected_index() else {
            return;
        };
        let moved = self.backend.update(cx, |b, bcx| {
            let moved = b
                .preview
                .as_mut()
                .is_some_and(|p| set_core_group(p, i, name));
            if moved {
                bcx.notify();
            }
            moved
        });
        if moved && let Some(row) = self.conn.get(i) {
            let name = name.trim().to_string();
            row.group.update(cx, |st, c| st.set_value(name, window, c));
        }
        cx.notify();
    }

    /// Ask for a new group's name; the selected core moves there on confirm.
    fn ask_new_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| MoonInputState::new(window, cx));
        let weak = cx.entity().downgrade();
        window.open_unique_moon_dialog("cores-new-group", cx, move |dialog, _window, cx| {
            let p = MoonPalette::active(cx);
            let create = {
                let input = input.clone();
                let weak = weak.clone();
                MoonButton::new("cores-new-group-ok")
                    .variant(MoonButtonVariant::Blue)
                    .label(t!("conn.card.new_group_ok").to_string())
                    .on_click(move |_, window, app| {
                        let name = input.read(app).value().trim().to_string();
                        if name.is_empty() {
                            return;
                        }
                        window.close_dialog(app);
                        let _ = weak.update(app, |this, cx| {
                            this.move_selected_to_group(&name, window, cx)
                        });
                    })
                    .render()
            };
            let cancel = MoonButton::new("cores-new-group-cancel")
                .ghost()
                .label(t!("conn.card.cancel").to_string())
                .on_click(|_, window, app| window.close_dialog(app))
                .render();
            let field = input.clone();
            dialog
                .w(design::ui_px(cx, 380.0))
                .close_button(true)
                .overlay(true)
                .overlay_closable(true)
                // Facet skin: no override, so MoonUI's popup surface shows.
                .when(!design::is_facet(cx), |dialog| {
                    dialog
                        .bg(rgba_from(p.shell_high, 1.0))
                        .border_color(rgba_from(p.border, 1.0))
                })
                .rounded(design::r_container(cx))
                .text_color(rgba_from(p.text, 1.0))
                .header(
                    div()
                        .w_full()
                        .py_2()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t!("conn.card.new_group_title").to_string()),
                )
                .content(move |content, _window, _cx| {
                    content.child(
                        MoonInput::new("cores-new-group-name")
                            .state(&field)
                            .placeholder(t!("conn.card.new_group_ph").to_string()),
                    )
                })
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(cancel)
                        .child(create)
                        .into_any_element(),
                )
        });
    }

    /// Put the clipboard's key into the selected core, as the table's paste glyph does.
    fn paste_selected_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.conn_selected_index() else {
            return;
        };
        let Some(text) = cx
            .read_from_clipboard()
            .and_then(|it| it.text())
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
        else {
            return;
        };
        if let Some(row) = self.conn.get(i) {
            let key = row.key.clone();
            key.update(cx, |st, c| st.set_value(text.clone(), window, c));
        }
        self.edit_selected(cx, |s| {
            apply_pasted_key(s, &text);
            true
        });
    }

    /// Replace the connection key of saved core `uid`: on its server when this terminal installed
    /// it there, otherwise with a key the user pastes into this dialog, which is also the one
    /// confirmation. A refused key stays in the field, with the reason under it.
    fn ask_change_key(&mut self, uid: u64, window: &mut Window, cx: &mut Context<Self>) {
        let on_server = {
            let b = self.backend.read(cx);
            b.config
                .servers
                .iter()
                .find(|s| s.uid == uid)
                .and_then(core_host_port)
                .is_some_and(|(host, _)| {
                    let located = b
                        .core_cmds_facts(uid)
                        .and_then(|facts| facts.located.as_ref());
                    menu_form(b.core_cmds_login_for(&host).is_some(), located) == MenuForm::Ours
                })
        };
        if on_server {
            self.on_core_action(
                CoreAction::CoreCmd(uid, moon_remote::core_cmds::Cmd::ConnectionKey),
                window,
                cx,
            );
            return;
        }
        let input = cx.new(|cx| MoonInputState::new(window, cx).masked(true));
        let refusal = Rc::new(std::cell::RefCell::new(None::<String>));
        let backend = self.backend.clone();
        window.open_unique_moon_dialog("core-key-change", cx, move |dialog, _window, cx| {
            let p = MoonPalette::active(cx);
            let change = {
                let input = input.clone();
                let refusal = refusal.clone();
                let backend = backend.clone();
                MoonButton::new("core-key-change-do")
                    .variant(MoonButtonVariant::Red)
                    .label(t!("key_change.do").to_string())
                    .on_click(move |_, window, app| {
                        let text = zeroize::Zeroizing::new(input.read(app).value().to_string());
                        let started = backend.update(app, |b, cx| {
                            cx.notify();
                            b.key_change_paste(uid, &text)
                        });
                        match started {
                            Ok(()) => window.close_dialog(app),
                            Err(error) => {
                                *refusal.borrow_mut() =
                                    Some(crate::backend::key_change::start_error(&error));
                                window.refresh();
                            }
                        }
                    })
                    .render()
            };
            let cancel = MoonButton::new("core-key-change-cancel")
                .ghost()
                .label(t!("conn.card.cancel").to_string())
                .on_click(|_, window, app| window.close_dialog(app))
                .render();
            let field = input.clone();
            let refused = refusal.borrow().clone();
            dialog
                .w(design::ui_px(cx, 460.0))
                .close_button(true)
                .overlay(true)
                .overlay_closable(true)
                // Facet skin: no override, so MoonUI's popup surface shows.
                .when(!design::is_facet(cx), |dialog| {
                    dialog
                        .bg(rgba_from(p.shell_high, 1.0))
                        .border_color(rgba_from(p.border, 1.0))
                })
                .rounded(design::r_container(cx))
                .text_color(rgba_from(p.text, 1.0))
                .header(
                    div()
                        .w_full()
                        .py_2()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t!("key_change.confirm").to_string()),
                )
                .content(move |content, _window, cx| {
                    content.child(
                        v_flex()
                            .w_full()
                            .gap(design::ui_px(cx, 10.0))
                            .child(div().w_full().child(t!("key_change.paste_how").to_string()))
                            .child(
                                MoonInput::new("core-key-change-key")
                                    .state(&field)
                                    .mono(true)
                                    .mask_toggle()
                                    .cleanable(true)
                                    .placeholder(t!("key_change.paste_ph").to_string()),
                            )
                            .children(refused.clone().map(|reason| {
                                div()
                                    .debug_selector(|| "core-key-change-refusal".into())
                                    .w_full()
                                    .text_color(rgba_from(p.red_text, 1.0))
                                    .child(reason)
                            }))
                            .child(
                                div()
                                    .w_full()
                                    .text_color(rgba_from(p.text_muted, 1.0))
                                    .child(t!("key_change.confirm_why").to_string()),
                            ),
                    )
                })
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(cancel)
                        .child(change)
                        .into_any_element(),
                )
        });
    }

    /// Ask before deleting the selected core; only the dialog's confirm deletes.
    fn ask_delete_core(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::settings::common::{Confirm, ConfirmBtn, ConfirmKind, confirm};
        let Some(i) = self.conn_selected_index() else {
            return;
        };
        let name = {
            let b = self.backend.read(cx);
            b.preview
                .as_ref()
                .unwrap_or(&b.config)
                .servers
                .get(i)
                .map(|s| s.name.clone())
                .unwrap_or_default()
        };
        let weak = cx.entity().downgrade();
        confirm(
            window,
            cx,
            Confirm {
                title: t!("conn.card.delete_title").to_string(),
                body: t!("conn.card.delete_body", name = name).to_string(),
                buttons: vec![
                    ConfirmBtn {
                        label: t!("conn.card.cancel").to_string(),
                        kind: ConfirmKind::Cancel,
                        on: Rc::new(|_, _| {}),
                    },
                    ConfirmBtn {
                        label: t!("conn.card.delete_confirm").to_string(),
                        kind: ConfirmKind::DangerSolid,
                        on: Rc::new(move |window, app| {
                            let _ = weak.update(app, |this, cx| {
                                this.on_core_action(CoreAction::DeleteConfirmed(i), window, cx)
                            });
                        }),
                    },
                ],
            },
        );
    }

    /// Confirm switching the selected core's Compact (extreme RAM savings) mode, then send it.
    ///
    /// The switch restarts the core, so it is never sent without this dialog, and "No" is its
    /// first button. Turning Compact ON also says what the core would load: only the markets its
    /// checked strategies' whitelists name, so the body warns when they name none (the core keeps
    /// only its reference BTC) or more than the 400 it loads.
    ///
    /// Args:
    ///     on: The mode to switch to.
    ///     window: Window the dialog opens over.
    ///     cx: View context.
    fn ask_compact_mode(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        use crate::settings::common::{Confirm, ConfirmBtn, ConfirmKind, confirm};
        let Some(i) = self.conn_selected_index() else {
            return;
        };
        let (core, name, summary) = {
            let b = self.backend.read(cx);
            let Some(server) = b.preview.as_ref().unwrap_or(&b.config).servers.get(i) else {
                return;
            };
            // `None` while the core has sent no strategy: an empty list cannot tell "no
            // whitelists" from "not here yet" (or the strategies feed switched off).
            let summary = b
                .session
                .store()
                .core(server.id)
                .filter(|data| !data.strategies.is_empty())
                .map(|data| moon_core::feed::compact_whitelist(&data.strategies));
            (server.id, server.name.clone(), summary)
        };
        let body = if on {
            let mut body = t!("conn.compact.on_body").to_string();
            let warning = match summary {
                None => t!("conn.compact.warn_unknown").to_string(),
                Some(summary) if summary.loads_nothing() => {
                    t!("conn.compact.warn_empty").to_string()
                }
                Some(summary) if summary.over_limit() => t!(
                    "conn.compact.warn_over",
                    n = summary.coins,
                    limit = moon_core::feed::COMPACT_MARKET_LIMIT
                )
                .to_string(),
                Some(summary) => {
                    let mut loads = t!(
                        "conn.compact.loads",
                        n = summary.coins,
                        strategies = summary.with_list
                    )
                    .to_string();
                    if summary.masks > 0 {
                        loads.push(' ');
                        loads.push_str(&t!("conn.compact.loads_masks", masks = summary.masks));
                    }
                    loads
                }
            };
            body.push_str("\n\n");
            body.push_str(&warning);
            body.push_str("\n\n");
            body.push_str(&t!("conn.compact.restart_note"));
            body
        } else {
            format!(
                "{}\n\n{}",
                t!("conn.compact.off_body"),
                t!("conn.compact.restart_note")
            )
        };
        let title = if on {
            t!("conn.compact.on_title", name = name)
        } else {
            t!("conn.compact.off_title", name = name)
        };
        let weak = cx.entity().downgrade();
        confirm(
            window,
            cx,
            Confirm {
                title: title.to_string(),
                body,
                buttons: vec![
                    ConfirmBtn {
                        label: t!("conn.compact.no").to_string(),
                        kind: ConfirmKind::Cancel,
                        on: Rc::new(|_, _| {}),
                    },
                    ConfirmBtn {
                        label: t!("conn.compact.yes").to_string(),
                        kind: ConfirmKind::Primary,
                        on: Rc::new(move |window, app| {
                            let _ = weak.update(app, |this, cx| {
                                let sent = this
                                    .backend
                                    .read(cx)
                                    .session
                                    .set_core_compact_mode(core, on);
                                if let Err(error) = sent {
                                    window.push_notification(
                                        moon_ui::MoonNotification::warning(
                                            t!("conn.compact.not_sent", error = error.to_string())
                                                .to_string(),
                                        ),
                                        cx,
                                    );
                                }
                            });
                        }),
                    },
                ],
            },
        );
    }

    /// The "+ Добавить ядро" button: an empty row in the draft, for a key pasted by hand.
    fn add_core_button(&self, id: &'static str, cx: &mut Context<Self>) -> AnyElement {
        MoonButton::new(id)
            .label(format!("+ {}", t!("conn.add_core_btn")))
            .on_click(
                cx.listener(|this, _, window, cx| this.add_server("default".into(), window, cx)),
            )
            .render()
            .into_any_element()
    }

    /// "Connect a core…": the connect wizard — a new core on a server, a MoonBot core by its key.
    fn connect_core_button(&self, id: &'static str, cx: &mut Context<Self>) -> AnyElement {
        MoonButton::new(id)
            .variant(MoonButtonVariant::Blue)
            .label(t!("conn.connect_core_btn").to_string())
            .on_click(cx.listener(|this, _, window, cx| {
                crate::connect_wizard::open(
                    this.backend.clone(),
                    Some(window.window_handle()),
                    window.display(cx).map(|display| display.id()),
                    cx,
                );
            }))
            .render()
            .into_any_element()
    }

    /// The Cores page: market source and core order on top, then the list beside (or above) the
    /// card of the selected core, or the empty state.
    ///
    /// Args:
    ///     narrow: The window is below the navigation breakpoint: the list sits above the card
    ///         and the page scrolls as a whole.
    ///     cx: Settings context.
    ///
    /// Returns:
    ///     The page parts.
    pub(in crate::settings) fn cores_page(
        &mut self,
        narrow: bool,
        body_width: f32,
        cx: &mut Context<Self>,
    ) -> PageParts {
        let p = MoonPalette::active(cx);
        let status = self.backend.read(cx).session.status_map();
        let (servers, groups, order, venues, endpoints, compact) = {
            let b = self.backend.read(cx);
            let d = b.preview.as_ref().unwrap_or(&b.config);
            let venue_map = b.session.core_venues();
            // Per server, in `d.servers` order: whether its core reported Compact. Hashed into
            // `settings_sig`, so a mode the core reports later repaints the row.
            let compact: Vec<bool> = d
                .servers
                .iter()
                .map(|s| b.session.store().core(s.id).is_some_and(|c| c.is_compact()))
                .collect();
            let venues: Vec<_> = d
                .servers
                .iter()
                .map(|s| venue_map.get(&s.id).cloned())
                .collect();
            let meta: Vec<_> = d
                .servers
                .iter()
                .zip(&venues)
                .map(|(s, v)| (s.id, s.uid, s.active, s.group.clone(), v.clone()))
                .collect();
            (
                d.servers.clone(),
                sorted_group_rows(&meta, &d.groups),
                moon_core::session::core_order::CoreOrder::new(d),
                venues,
                super::endpoints::endpoint_cells(&d.servers),
                compact,
            )
        };
        let keys: Vec<u64> = self.conn.iter().map(|r| r.row_key).collect();
        self.conn_selected = valid_selection(self.conn_selected, &keys);

        let add = self.add_core_button("cores-add", cx);
        let connect = self.connect_core_button("cores-connect", cx);
        let weak = cx.entity().downgrade();
        let act: CoreAct = Rc::new(move |action, window, app| {
            let _ = weak.update(app, |this, cx| this.on_core_action(action, window, cx));
        });

        if servers.is_empty() {
            let empty_connect = self.connect_core_button("cores-empty-connect", cx);
            let body = cores_empty(&act, empty_connect, cx);
            return self.page_parts(Tab::Cores, body, vec![connect, add], cx);
        }

        let rows: Vec<CoreListRow> = servers
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                let row = self.conn.get(i)?;
                let key_readable = moon_core::config::key_is_readable(s.key.expose());
                let addr = endpoints.get(i).map(|e| e.text.clone()).unwrap_or_default();
                Some(CoreListRow {
                    row_key: row.row_key,
                    uid: s.uid,
                    draft_index: i,
                    core_id: s.id,
                    name: s.name.clone(),
                    addr,
                    group: s.group.clone(),
                    link: s.chart_bundle.clone(),
                    feeds_on: feed_count(&s.feed),
                    active: s.active,
                    dot: CoreDot::of(s.active, key_readable, status.get(&s.id)),
                    compact: compact.get(i).copied().unwrap_or(false),
                })
            })
            .collect();
        let group_of: Vec<String> = servers.iter().map(|s| s.group.clone()).collect();
        let model = cores_model(
            rows,
            &venues,
            &groups,
            &group_of,
            &order,
            &|venue| crate::controls::venue_section_label(venue),
            self.conn_selected,
        );

        // Icons: the group's own, and every pickable one while a picker is open.
        if self
            .picking
            .as_ref()
            .is_some_and(|name| !groups.iter().any(|g| g.0 == *name))
        {
            self.picking = None;
        }
        let mut icon_tex: HashMap<u32, Option<Arc<RenderImage>>> = HashMap::new();
        for (_, _, icon) in &groups {
            icon_tex
                .entry(*icon)
                .or_insert_with(|| self.icons.texture(*icon));
        }
        let pick_ids: Vec<u32> = if self.picking.is_some() {
            self.icons.ids.clone()
        } else {
            Vec::new()
        };
        for id in &pick_ids {
            icon_tex
                .entry(*id)
                .or_insert_with(|| self.icons.texture(*id));
        }

        let weak = cx.entity().downgrade();
        let picking = self.picking.clone();
        let icon = |g: &super::entries::GroupBlock, app: &App| -> AnyElement {
            let open = picking.as_deref() == Some(g.name.as_str());
            let mut popover =
                MoonPopover::new(SharedString::from(format!("cores-pick-{}", g.name)))
                    .placement(MoonPopoverPlacement::BottomStart)
                    .content_width_ui(240.0)
                    .close_on_content_click(false)
                    .overlay_closable(true)
                    .open(open)
                    .on_open_change({
                        let weak = weak.clone();
                        let name = g.name.clone();
                        move |open, _window, app| {
                            let _ = weak.update(app, |this, cx| {
                                this.picking = open.then(|| name.clone());
                                cx.notify();
                            });
                        }
                    })
                    .trigger(
                        div()
                            .id(SharedString::from(format!("cores-icon-{}", g.name)))
                            .cursor_pointer()
                            .child(group_icon(icon_tex.get(&g.icon).cloned().flatten(), app)),
                    );
            if open {
                popover = popover.content(icon_picker_grid(
                    &weak,
                    &g.name,
                    &pick_ids,
                    &icon_tex,
                    MoonPalette::active(app),
                    app,
                ));
            }
            popover.into_any_element()
        };
        let dot_weak = cx.entity().downgrade();
        let dot = |row: &CoreListRow, _: &App| -> AnyElement {
            status_dot(
                row.row_key,
                row.core_id,
                row.active,
                status.get(&row.core_id),
                dot_weak.clone(),
                p,
            )
            .into_any_element()
        };
        let parts = ListParts {
            dot: &dot,
            icon: &icon,
        };
        let list = cores_list(&model, &parts, &act, cx);

        let card = model.selected_row().cloned().and_then(|sel| {
            let i = sel.draft_index;
            let s = servers.get(i)?;
            let row = self.conn.get(i)?;
            let endpoint = endpoints.get(i);
            let mut names: Vec<String> = group_of.clone();
            names.sort();
            names.dedup();
            let (log_ignored, compact) = {
                let b = self.backend.read(cx);
                let core = b.session.store().core(s.id);
                let log_ignored =
                    !s.feed.log_delivery && core.as_ref().is_some_and(|c| c.log_delivery_ignored);
                // Offered only for a connected core that has reported its mode: the switch is
                // labelled by the mode it moves to, and an unknown mode has no such label.
                let compact = core.as_ref().and_then(|c| {
                    let ready = matches!(c.status, moon_core::feed::ConnStatus::Ready);
                    let on = c.sys.extreme_memory_mode.filter(|_| ready && s.active)?;
                    Some(super::cores::CompactSwitch {
                        on,
                        supported: moon_core::feed::core_extreme_memory_supported(
                            c.server_version,
                            c.server_version_suffix.as_deref(),
                        ),
                    })
                });
                (log_ignored, compact)
            };
            let addr_note = endpoint.and_then(|e| {
                if e.invalid {
                    Some(t!("conn.endpoint_invalid").to_string())
                } else if e.localhost_fallback {
                    Some(t!("conn.endpoint_no_address").to_string())
                } else {
                    e.duplicate_name
                        .as_ref()
                        .map(|name| t!("conn.endpoint_duplicate", name = name).to_string())
                }
            });
            let card = CoreCard {
                draft_index: i,
                uid: s.uid,
                name: s.name.clone(),
                active: s.active,
                // A synthetic core has no key at all, so nothing was rejected.
                key_bad: !s.synthetic && !moon_core::config::key_is_readable(s.key.expose()),
                key_notice: self.backend.read(cx).key_change_notice(s.uid),
                addr_note,
                addr_invalid: endpoint.is_some_and(|e| e.invalid),
                has_override: !s.endpoint_override.trim().is_empty(),
                for_station: s.endpoint_to_station,
                group: s.group.clone(),
                groups: names,
                feeds: std::array::from_fn(|ix| feed_get(&s.feed, ix)),
                log_ignored,
                proto: s.transport,
                preset: s.workspace_membership,
                total: s.total_mode,
                compact,
            };
            let inputs = CardInputs {
                name: &row.name,
                key: &row.key,
                address: &row.address,
                bundle: &row.bundle,
                color: &row.color,
            };
            let dot = dot(&sel, cx);
            let open = |key: &'static str| self.more_open.contains(key);
            let backend = self.backend.read(cx);
            Some(core_card(
                &card,
                &inputs,
                dot,
                backend.core_cmds_facts(s.uid),
                &open,
                &act,
                cx,
            ))
        });

        let selects = self.cores_selects(&act, cx);
        let content_w = body_width - 2.0 * design::ui_value(cx, super::super::render::BODY_PAD);
        let layout = super::cores::cores_layout(
            narrow,
            content_w,
            super::cores::card_min_w(cx),
            design::ui_value(cx, 1.0),
        );
        let stacked = layout == super::cores::CoresLayout::Stacked;
        let split = cores_split(list, card, layout, cx);
        let body = if stacked {
            div()
                .id("cores-page-scroll")
                .size_full()
                .overflow_y_scroll()
                .child(
                    v_flex()
                        .w_full()
                        .flex_none()
                        .gap(design::ui_px(cx, 10.0))
                        .child(selects)
                        .child(split),
                )
                .into_any_element()
        } else {
            v_flex()
                .size_full()
                .min_h(px(0.0))
                .gap(design::ui_px(cx, 10.0))
                .child(selects)
                .child(split)
                .into_any_element()
        };
        self.page_parts(Tab::Cores, body, vec![connect, add], cx)
    }

    /// Market source and core order, as two rows above the list.
    fn cores_selects(&self, act: &CoreAct, cx: &App) -> AnyElement {
        let width = design::ui_px(cx, SELECT_W);
        let menu_w = design::font_w(cx, SELECT_W);
        // `<row id>:field` names a row's control after the row it fills; without an id of its own
        // a select keeps MoonSelect's default, which every other select on the page shares.
        let market = div()
            .w_full()
            .max_w(width)
            .child(
                MoonSelect::new(&self.mode)
                    .id("conn-market-src:field")
                    .trigger_size(MoonButtonSize::density(cx))
                    .menu_width(menu_w),
            )
            .into_any_element();
        let sort = div()
            .w_full()
            .max_w(width)
            .child(
                MoonSelect::new(&self.core_sort)
                    .id("conn-core-sort:field")
                    .trigger_size(MoonButtonSize::density(cx))
                    .menu_width(menu_w),
            )
            .into_any_element();
        let toggle = |key: &'static str| -> crate::settings::common::Action {
            let act = act.clone();
            Rc::new(move |window, cx| act(CoreAction::Disclose(key), window, cx))
        };
        let p = moon_ui::MoonPalette::active(cx);
        // The mockup's form card: a bordered box, a label column and each select beside it.
        v_flex()
            .w_full()
            .flex_none()
            .px(design::ui_px(cx, 14.0))
            .border_1()
            .border_color(moon_ui::rgba_from(p.border, 1.0))
            .rounded(design::r_container(cx))
            .child(column_row(
                "conn-market-src",
                t!("conn.market_src").to_string(),
                Some(t!("conn.market_src.hint").to_string()),
                Some(t!("conn.market_src.more").to_string()),
                market,
                self.more_open.contains("conn-market-src"),
                toggle("conn-market-src"),
                SELECT_LABEL_W,
                cx,
            ))
            .child(column_row(
                "conn-core-sort",
                t!("conn.core_sort").to_string(),
                Some(t!("conn.core_sort.hint").to_string()),
                None,
                sort,
                false,
                toggle("conn-core-sort"),
                SELECT_LABEL_W,
                cx,
            ))
            .into_any_element()
    }
}

/// A view that can rebuild its core-command context menu after ownership discovery.
pub(super) trait CoreMenuReopen: 'static + Sized {
    /// Close the current menu model and open rows for `uid` with newly discovered facts.
    fn reopen_core_menu(&mut self, uid: u64, window: &mut Window, cx: &mut Context<Self>);
}

impl CoreMenuReopen for SettingsView {
    /// Rebuild the production Settings menu after its asynchronous ownership answer.
    fn reopen_core_menu(&mut self, uid: u64, window: &mut Window, cx: &mut Context<Self>) {
        SettingsView::open_core_menu(self, uid, window, cx);
    }
}

/// Replace an open menu after the current frame, when MoonUI can safely rebuild its Root overlay.
pub(super) fn reopen_core_menu<T: CoreMenuReopen>(
    uid: u64,
    window: &mut Window,
    cx: &mut Context<T>,
) {
    let weak = cx.entity().downgrade();
    let handle = window.window_handle();
    cx.defer(move |app| {
        let _ = handle.update(app, |_, window, cx| {
            let _ = weak.update(cx, |this, cx| {
                window.close_context_menu(cx);
                this.reopen_core_menu(uid, window, cx);
            });
        });
    });
}
