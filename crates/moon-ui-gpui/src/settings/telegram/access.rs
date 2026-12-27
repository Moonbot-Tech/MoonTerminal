//! Chats box with pairing, role and core assignment, for the terminal's bot (edits the Settings
//! draft, saved by the shared Save transaction) or the station's (edits a draft of its own, sent
//! to the server by "Apply on the server").
use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::config::TelegramConfig;
use moon_core::config::telegram_access::{TelegramChatAccess, TelegramReportAccess};
use moon_ui::{
    MoonButton, MoonButtonVariant, MoonCheckbox, MoonGroupBox, MoonInput, MoonInputEvent,
    MoonInputState, MoonPalette, h_flex, rgba_from, v_flex,
};
use rust_i18n::t;

use super::super::common;
use super::SettingsView;
use crate::design;
use moon_core::session::core_order::CoreOrder;

/// Station grants use its own identities, even when a local uid names another address.
/// Only a confirmed old station uses the local catalog; an unread station exposes no choices.
pub(super) fn station_catalog(
    local: Vec<(u64, String)>,
    listing: Option<Option<&[moon_core::station_api::ListedCore]>>,
) -> Vec<(u64, String)> {
    match listing {
        Some(Some(listing)) => listing
            .iter()
            .map(|core| (core.uid, core.name.clone()))
            .collect(),
        Some(None) => local,
        None => Vec::new(),
    }
}

/// Retain grants to cores removed from the latest listing as editable archived choices.
pub(super) fn retain_granted(
    cores: &mut Vec<(u64, String)>,
    grants: impl IntoIterator<Item = u64>,
    archived: &str,
) {
    for id in grants {
        if id != 0
            && id != moon_core::config::NO_MATCH_CORE_UID
            && !cores.iter().any(|(known, _)| *known == id)
        {
            cores.push((id, archived.to_owned()));
        }
    }
}

/// Whose chats an editor shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::settings) enum ChatsOf {
    /// The terminal's own bot: the Settings draft, saved by Save.
    Terminal,
    /// The bot on the station: a draft of the server's chats, applied by a button.
    Station,
}

#[cfg(test)]
mod tests;

impl ChatsOf {
    /// An element id unique to this editor and its retained input entities.
    fn id(self, what: impl std::fmt::Display) -> SharedString {
        match self {
            Self::Terminal => format!("tg-{what}").into(),
            Self::Station => format!("tgs-{what}").into(),
        }
    }
}

/// One chat editor's own state: the chat opened, an ownership transfer awaiting its second click,
/// the opened chat's name and the core search.
pub(in crate::settings) struct ChatEd {
    pub(super) active_chat: Option<i64>,
    /// Ownership transfer requires a second explicit click within the selected chat.
    pub(super) pending_owner: Option<i64>,
    name: Entity<MoonInputState>,
    search: Entity<MoonInputState>,
    /// The notifications of the chat picked in the bot box's Notifications column; independent of
    /// the chat opened here.
    pub(super) notify: super::chat_notify::NotifyEd,
}

impl ChatEd {
    /// A closed editor; [`Self::wire`] binds its name field to a side's draft.
    pub(in crate::settings) fn new<T: 'static>(window: &mut Window, cx: &mut Context<T>) -> Self {
        let name = cx.new(|cx| MoonInputState::new(window, cx));
        let search = cx.new(|cx| MoonInputState::new(window, cx));
        cx.subscribe(&search, |_, _, ev: &MoonInputEvent, cx| {
            if matches!(ev, MoonInputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            active_chat: None,
            pending_owner: None,
            name,
            search,
            notify: super::chat_notify::NotifyEd::new(window, cx),
        }
    }

    /// Write the opened chat's caption into `side`'s draft as it is typed.
    pub(in crate::settings) fn wire(&self, side: ChatsOf, cx: &mut Context<SettingsView>) {
        SettingsView::wire_notify(side, &self.notify, cx);
        cx.subscribe(&self.name, move |this, emitter, ev: &MoonInputEvent, cx| {
            if matches!(ev, MoonInputEvent::Change) {
                let Some(chat) = this.chat_ed(side).active_chat else {
                    return;
                };
                let value = emitter.read(cx).value().to_string();
                this.chats_edit(side, cx, |telegram| {
                    // Opening a chat fills this field too: an unchanged name must not create
                    // an empty profile, which would read as an edit.
                    let current = telegram
                        .chat_access
                        .iter()
                        .find(|a| a.chat_id == chat)
                        .map_or("", |a| a.name.as_str());
                    if !telegram.authorized_chat_ids.contains(&chat) || current == value {
                        return false;
                    }
                    telegram.chat_profile_mut(chat).name = value;
                    true
                });
            }
        })
        .detach();
    }

    /// Close the opened chat: its chats were replaced from elsewhere.
    pub(in crate::settings) fn close(&mut self) {
        self.active_chat = None;
        self.pending_owner = None;
    }
}

/// What the pairing bar under a chats table shows.
pub(in crate::settings) struct PairingState {
    /// The live pairing code, while one is issued.
    pub(in crate::settings) code: Option<String>,
    /// A code cannot be issued now (no running bot, an unsaved token, a station job).
    pub(in crate::settings) pair_disabled: bool,
    /// There are no chats to unpair.
    pub(in crate::settings) unpair_disabled: bool,
}

/// A chat's role and what it may see, as its table row names it; `true` when a viewer chat has
/// no cores and so sees nothing.
pub(super) fn access_words(telegram: &TelegramConfig, chat: i64) -> (String, bool) {
    if telegram.owner() == Some(chat) {
        return (t!("telegram.access_owner_summary").to_string(), false);
    }
    match telegram.report_access(chat) {
        Some(TelegramReportAccess::Viewer(ids)) if !ids.is_empty() => (
            t!("telegram.access_viewer_summary", count = ids.len()).to_string(),
            false,
        ),
        _ => (t!("telegram.access_waiting").to_string(), true),
    }
}

/// A chat's caption: its name in the terminal, or `Chat <id>` without one.
pub(super) fn chat_title(telegram: &TelegramConfig, chat: i64) -> String {
    telegram
        .chat_access
        .iter()
        .find(|a| a.chat_id == chat)
        .map(|a| a.name.trim())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| t!("telegram.access_chat", id = chat).to_string())
}

impl SettingsView {
    pub(super) fn chat_ed(&self, side: ChatsOf) -> &ChatEd {
        match side {
            ChatsOf::Terminal => &self.telegram.chats,
            ChatsOf::Station => &self.telegram.server.chats,
        }
    }

    pub(super) fn chat_ed_mut(&mut self, side: ChatsOf) -> &mut ChatEd {
        match side {
            ChatsOf::Terminal => &mut self.telegram.chats,
            ChatsOf::Station => &mut self.telegram.server.chats,
        }
    }

    /// `side`'s chats as edited; `None` while the station's are not read yet.
    pub(super) fn chats<'a>(&'a self, side: ChatsOf, cx: &'a App) -> Option<&'a TelegramConfig> {
        match side {
            ChatsOf::Terminal => {
                let b = self.backend.read(cx);
                Some(&b.preview.as_ref().unwrap_or(&b.config).telegram)
            }
            ChatsOf::Station => self.telegram.server.access_draft.as_ref(),
        }
    }

    /// `side`'s grants as saved: they stay offered after being unchecked in the draft.
    fn chats_saved<'a>(&'a self, side: ChatsOf, cx: &'a App) -> &'a [TelegramChatAccess] {
        match side {
            ChatsOf::Terminal => &self.backend.read(cx).config.telegram.chat_access,
            ChatsOf::Station => self
                .telegram
                .server
                .access_base
                .as_ref()
                .map_or(&[], |a| a.chat_access.as_slice()),
        }
    }

    /// Change `side`'s draft; `edit` says whether it changed anything.
    pub(super) fn chats_edit(
        &mut self,
        side: ChatsOf,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut TelegramConfig) -> bool,
    ) {
        match side {
            ChatsOf::Terminal => self.backend.update(cx, |b, bcx| {
                if let Some(draft) = b.preview.as_mut()
                    && edit(&mut draft.telegram)
                {
                    bcx.notify();
                }
            }),
            ChatsOf::Station => {
                if self.telegram.server.access_draft.as_mut().is_some_and(edit) {
                    self.close_after_station = None;
                }
            }
        }
        cx.notify();
    }

    /// Load archived candidates off GPUI without deriving the catalog from mutable checkbox state.
    fn load_telegram_history(&mut self, cx: &mut Context<Self>) {
        if self.telegram.history_loaded || self.telegram.history_loading {
            return;
        }
        self.telegram.history_loading = true;
        self.telegram.history_failed = false;
        let task = cx.background_executor().spawn(async {
            let conn = moon_core::db::open_reader()?;
            moon_core::db::distinct_cores(&conn)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.telegram.history_loading = false;
                    match result {
                        Ok(cores) => {
                            this.telegram.history_cores = cores;
                            this.telegram.history_loaded = true;
                        }
                        Err(_) => this.telegram.history_failed = true,
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    /// Open one chat without carrying another client's name, search, or transfer confirmation.
    fn edit_telegram_chat(
        &mut self,
        side: ChatsOf,
        chat: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.load_telegram_history(cx);
        let name = self
            .chats(side, cx)
            .and_then(|telegram| telegram.chat_access.iter().find(|a| a.chat_id == chat))
            .map(|a| a.name.clone())
            .unwrap_or_default();
        let ed = self.chat_ed_mut(side);
        ed.active_chat = Some(chat);
        ed.pending_owner = None;
        let (name_state, search_state) = (ed.name.clone(), ed.search.clone());
        name_state.update(cx, |state, cx| state.set_value(name, window, cx));
        search_state.update(cx, |state, cx| state.set_value("", window, cx));
        cx.notify();
    }

    /// The chats as a table — chat, role and access, Настроить — with one chat's editor opened
    /// under its row, and the pairing bar below.
    ///
    /// Args:
    ///     side: Whose chats.
    ///     pairing: The pairing bar ([`Self::chat_pairing`]), shown even when there are no chats.
    ///     card_w: The chats card's outer width on the page, for the table's cell widths.
    pub(in crate::settings) fn telegram_chat_access(
        &self,
        side: ChatsOf,
        pairing: AnyElement,
        card_w: f32,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let palette = MoonPalette::active(cx);
        let muted = rgba_from(palette.text_muted, 1.0);
        let section = MoonGroupBox::new(side.id("chat-access"))
            .child(crate::settings::common::group_title(
                self.bot_section_title(side, "telegram.access_title"),
                cx,
            ))
            .padding(14.0)
            .gap(10.0)
            .child(
                div().text_color(muted).child(
                    t!(match side {
                        ChatsOf::Terminal => "telegram.chats_hint",
                        ChatsOf::Station => "telegram.server.chats_hint",
                    })
                    .to_string(),
                ),
            );
        let Some(telegram) = self.chats(side, cx) else {
            return section.child(pairing);
        };
        let ed = self.chat_ed(side);
        let mut table = chat_table(side, !telegram.authorized_chat_ids.is_empty(), cx);
        for &chat in &telegram.authorized_chat_ids {
            let owner = telegram.owner() == Some(chat);
            let (summary, sees_nothing) = access_words(telegram, chat);
            let active = ed.active_chat == Some(chat);
            let toggle = MoonButton::new(side.id(format_args!("edit-{chat}")))
                .ghost()
                .label(
                    if active {
                        t!("telegram.access_collapse")
                    } else {
                        t!("telegram.chats.configure")
                    }
                    .to_string(),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.chat_ed(side).active_chat == Some(chat) {
                        let ed = this.chat_ed_mut(side);
                        ed.active_chat = None;
                        ed.pending_owner = None;
                        cx.notify();
                    } else {
                        this.edit_telegram_chat(side, chat, window, cx);
                    }
                }))
                .render()
                .into_any_element();
            let mut row = chat_row(
                chat,
                chat_title(telegram, chat),
                (summary, sees_nothing),
                toggle,
                card_w,
                cx,
            );
            if active {
                row = row
                    .child(div().child(t!("telegram.access_name").to_string()))
                    .child(
                        MoonInput::new(side.id("chat-name"))
                            .state(&ed.name)
                            .placeholder(t!("telegram.access_name_placeholder").to_string())
                            .size(design::INPUT_SIZE),
                    );
                if !owner {
                    row = row.child(self.telegram_core_access(side, chat, cx));
                    let confirm = ed.pending_owner == Some(chat);
                    // What the transfer does is said UNDER the buttons (issue #1342): above them,
                    // the first click on "Make owner" pushed the button down by the hint's height,
                    // and the confirming second click had to chase it.
                    row = row
                        .child(
                            h_flex()
                                .flex_wrap()
                                .gap(design::ui_px(cx, 8.0))
                                .child(
                                    MoonButton::new(side.id(format_args!("owner-{chat}")))
                                        .ghost()
                                        .label(
                                            if confirm {
                                                t!("telegram.access_transfer_confirm")
                                            } else {
                                                t!("telegram.access_make_owner")
                                            }
                                            .to_string(),
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this.chat_ed(side).pending_owner == Some(chat) {
                                                this.chats_edit(side, cx, |telegram| {
                                                    telegram.set_owner(chat);
                                                    true
                                                });
                                                this.chat_ed_mut(side).pending_owner = None;
                                            } else {
                                                this.chat_ed_mut(side).pending_owner = Some(chat);
                                            }
                                            cx.notify();
                                        }))
                                        .render(),
                                )
                                .child(
                                    MoonButton::new(side.id(format_args!("revoke-{chat}")))
                                        .ghost()
                                        .label(t!("telegram.access_remove").to_string())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.chats_edit(side, cx, |telegram| {
                                                if telegram.owner() == Some(chat) {
                                                    return false;
                                                }
                                                telegram
                                                    .authorized_chat_ids
                                                    .retain(|id| *id != chat);
                                                telegram.chat_access.retain(|a| a.chat_id != chat);
                                                true
                                            });
                                            let ed = this.chat_ed_mut(side);
                                            ed.active_chat = None;
                                            ed.pending_owner = None;
                                            cx.notify();
                                        }))
                                        .render(),
                                ),
                        )
                        .when(confirm, |row| {
                            row.child(
                                div()
                                    .text_color(muted)
                                    .child(t!("telegram.access_transfer_hint").to_string()),
                            )
                        });
                }
            }
            table = table.child(row);
        }
        let empty = telegram.authorized_chat_ids.is_empty();
        section
            .when(!empty, |section| section.child(table))
            .child(pairing)
    }

    /// The bar under the chats: issue a pairing code (shown with Скопировать and how to use it),
    /// and unpair every chat — only from a confirmation dialog.
    pub(in crate::settings) fn chat_pairing(
        &self,
        side: ChatsOf,
        state: PairingState,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = MoonPalette::active(cx);
        let muted = rgba_from(p.text_muted, 1.0);
        let buttons = h_flex()
            .w_full()
            .flex_wrap()
            .gap(design::ui_px(cx, 8.0))
            .items_center()
            .child(
                MoonButton::new(side.id("pair"))
                    .primary()
                    .padding_x(12.0)
                    .label(t!("telegram.chats.pair").to_string())
                    .disabled(state.pair_disabled)
                    .on_click(cx.listener(move |this, _, _, cx| this.chat_pair(side, cx)))
                    .render(),
            )
            .child(div().flex_1())
            .child(
                MoonButton::new(side.id("unpair-all"))
                    .variant(MoonButtonVariant::OutlineRed)
                    .padding_x(12.0)
                    .label(t!("telegram.chats.unpair_all").to_string())
                    .disabled(state.unpair_disabled)
                    .on_click(cx.listener(move |_, _, window, cx| {
                        let weak = cx.entity().downgrade();
                        common::confirm(
                            window,
                            cx,
                            common::Confirm {
                                title: t!("telegram.chats.unpair_title").to_string(),
                                body: t!("telegram.chats.unpair_body").to_string(),
                                buttons: vec![
                                    common::ConfirmBtn {
                                        label: t!("dialogs.cancel").to_string(),
                                        kind: common::ConfirmKind::Cancel,
                                        on: std::rc::Rc::new(|_, _| {}),
                                    },
                                    common::ConfirmBtn {
                                        label: t!("telegram.pair_reset").to_string(),
                                        kind: common::ConfirmKind::DangerSolid,
                                        on: std::rc::Rc::new(move |_, cx| {
                                            let _ = weak.update(cx, |this, cx| {
                                                this.chat_unpair_all(side, cx)
                                            });
                                        }),
                                    },
                                ],
                            },
                        );
                    }))
                    .render(),
            );
        v_flex()
            .w_full()
            .gap(design::ui_px(cx, 8.0))
            .child(buttons)
            .when_some(state.code, |bar, code| {
                bar.child(
                    h_flex()
                        .flex_wrap()
                        .gap(design::ui_px(cx, 10.0))
                        .items_center()
                        .child(
                            div()
                                .debug_selector(|| "tg-pair-code".into())
                                .font_family(design::mono())
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("/pair {code}")),
                        )
                        .child(
                            MoonButton::new(side.id("copy-pair"))
                                .label(t!("telegram.pair_copy").to_string())
                                .padding_x(12.0)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.chat_pair_copy(side, cx);
                                }))
                                .render(),
                        ),
                )
                .child(
                    div()
                        .text_color(muted)
                        .child(t!("telegram.pair.hint").to_string()),
                )
            })
            .into_any_element()
    }

    /// Issue a pairing code on `side`'s bot.
    fn chat_pair(&mut self, side: ChatsOf, cx: &mut Context<Self>) {
        match side {
            ChatsOf::Terminal => self.backend.update(cx, |b, bcx| {
                b.issue_telegram_pairing();
                bcx.notify();
            }),
            ChatsOf::Station => {
                if let Some(target) = self.station_target(cx) {
                    self.server_bot_run(
                        Ok(crate::backend::station::job::Job::PairIssue { target }),
                        cx,
                    );
                }
            }
        }
        cx.notify();
    }

    /// Copy the live pairing command; judged at the click, since nothing repaints when the code
    /// expires.
    fn chat_pair_copy(&mut self, side: ChatsOf, cx: &mut Context<Self>) {
        let code = {
            let b = self.backend.read(cx);
            match side {
                ChatsOf::Terminal => b
                    .telegram
                    .pairing
                    .as_ref()
                    .filter(|(_, expiry)| std::time::Instant::now() < *expiry)
                    .map(|(code, _)| code.clone()),
                ChatsOf::Station => b
                    .station
                    .bot
                    .as_ref()
                    .and_then(|s| s.pairing_code().map(str::to_owned)),
            }
        };
        if let Some(code) = code {
            cx.write_to_clipboard(ClipboardItem::new_string(format!("/pair {code}")));
            self.status = Some((super::super::StatusMsg::Key("settings.copied"), false));
        }
        cx.notify();
    }

    /// Unpair every chat of `side`'s bot: the terminal's at once, the station's as last read —
    /// nothing is kept from a draft.
    fn chat_unpair_all(&mut self, side: ChatsOf, cx: &mut Context<Self>) {
        match side {
            ChatsOf::Terminal => self.backend.update(cx, |b, bcx| {
                b.reset_telegram_pairing(bcx);
                bcx.notify();
            }),
            ChatsOf::Station => {
                let base = self.backend.read(cx).station.access().cloned();
                if let (Some(target), Some(base)) = (self.station_target(cx), base) {
                    self.server_bot_run(
                        Ok(crate::backend::station::job::Job::Access {
                            target,
                            base,
                            access: moon_core::station_api::Access::default(),
                            edits: false,
                        }),
                        cx,
                    );
                }
            }
        }
        cx.notify();
    }

    /// Viewer assignments use stable saved core IDs; selecting today's list never grants future cores.
    fn telegram_core_access(
        &self,
        side: ChatsOf,
        chat: i64,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let backend = self.backend.read(cx);
        let cfg = backend.preview.as_ref().unwrap_or(&backend.config);
        let telegram = self.chats(side, cx);
        let selected = match telegram.and_then(|t| t.report_access(chat)) {
            Some(TelegramReportAccess::Viewer(ids)) => ids,
            _ => Vec::new(),
        };
        let unread = side == ChatsOf::Station && backend.station.cores_seen.is_none();
        let seen = backend
            .station
            .cores_seen
            .as_ref()
            .map(|seen| seen.as_deref());
        let listing = seen.flatten();
        let mut cores: Vec<_> = cfg
            .servers
            .iter()
            .filter(|s| s.uid != 0)
            .map(|s| (s.uid, s.name.clone()))
            .collect();
        CoreOrder::new(cfg).sort_by(&mut cores, |(id, _)| *id);
        let mut cores = station_catalog(
            cores,
            if side == ChatsOf::Station {
                seen
            } else {
                Some(None)
            },
        );
        let current_ids: Vec<_> = cores.iter().map(|(id, _)| *id).collect();
        for (id, name) in &self.telegram.history_cores {
            if !unread
                && listing.is_none()
                && *id != 0
                && !cores.iter().any(|(known, _)| known == id)
            {
                cores.push((
                    *id,
                    format!("{} ({})", name, t!("telegram.access_archived")),
                ));
            }
        }
        // Saved grants stay available during a failed or pending history read, even after unchecking.
        let drafted = telegram.map_or(&[][..], |t| t.chat_access.as_slice());
        retain_granted(
            &mut cores,
            self.chats_saved(side, cx)
                .iter()
                .chain(drafted)
                .filter(|_| !unread)
                .flat_map(|profile| profile.core_uids.iter().copied()),
            &t!("telegram.access_archived"),
        );
        if listing.is_none() {
            CoreOrder::new(cfg).sort_by(&mut cores, |(id, _)| *id);
        }
        let ed = self.chat_ed(side);
        let query = ed.search.read(cx).value().trim().to_lowercase();
        let mut content = v_flex()
            .w_full()
            .min_w_0()
            .gap(design::ui_px(cx, 8.0))
            .child(div().child(t!("telegram.access_cores").to_string()))
            .child(
                MoonInput::new(side.id("core-search"))
                    .state(&ed.search)
                    .size(design::INPUT_SIZE)
                    .placeholder(t!("telegram.access_search").to_string()),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(design::ui_px(cx, 8.0))
                    .child(
                        MoonButton::new(side.id("select-current"))
                            .ghost()
                            .label(t!("telegram.access_select_current").to_string())
                            .disabled(current_ids.is_empty())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.chats_edit(side, cx, |telegram| {
                                    let ids = &mut telegram.chat_profile_mut(chat).core_uids;
                                    for id in &current_ids {
                                        if !ids.contains(id) {
                                            ids.push(*id);
                                        }
                                    }
                                    true
                                });
                            }))
                            .render(),
                    )
                    .child(
                        MoonButton::new(side.id("clear-cores"))
                            .ghost()
                            .label(t!("telegram.access_clear").to_string())
                            .disabled(unread || selected.is_empty())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.chats_edit(side, cx, |telegram| {
                                    telegram.chat_profile_mut(chat).core_uids.clear();
                                    true
                                });
                            }))
                            .render(),
                    ),
            );
        if self.telegram.history_loading {
            content = content.child(div().child(t!("telegram.access_history_loading").to_string()));
        }
        if self.telegram.history_failed {
            content = content
                .child(div().child(t!("telegram.access_history_failed").to_string()))
                .child(
                    MoonButton::new(side.id("history-retry"))
                        .ghost()
                        .label(t!("telegram.access_retry").to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.load_telegram_history(cx);
                            cx.notify();
                        }))
                        .render(),
                );
        }
        let mut count = 0;
        for (id, name) in cores {
            let label = format!("#{id} {name}");
            if !label.to_lowercase().contains(&query) {
                continue;
            }
            count += 1;
            content = content.child(
                MoonCheckbox::new(side.id(format_args!("core-{chat}-{id}")))
                    .checked(selected.contains(&id))
                    .label(label)
                    .on_change(cx.listener(move |this, checked: &bool, _, cx| {
                        let checked = *checked;
                        this.chats_edit(side, cx, |telegram| {
                            let ids = &mut telegram.chat_profile_mut(chat).core_uids;
                            if checked {
                                if !ids.contains(&id) {
                                    ids.push(id);
                                }
                            } else {
                                ids.retain(|value| *value != id);
                            }
                            true
                        });
                    })),
            );
        }
        content.when(count == 0, |content| {
            content.child(
                div()
                    .text_color(rgba_from(MoonPalette::active(cx).text_muted, 1.0))
                    .child(t!("telegram.access_no_matches").to_string()),
            )
        })
    }
}

/// The chats table with its column heads when there are chats.
pub(super) fn chat_table(side: ChatsOf, has_chats: bool, cx: &App) -> gpui::Stateful<gpui::Div> {
    let palette = MoonPalette::active(cx);
    let muted = rgba_from(palette.text_muted, 1.0);
    let line = rgba_from(palette.border, 1.0);
    let head = |text: String| {
        div()
            .min_w_0()
            .text_color(muted)
            .font_weight(FontWeight::SEMIBOLD)
            .child(text)
    };
    v_flex()
        .id(side.id("chat-table"))
        .debug_selector(|| "tg-chat-table".into())
        .w_full()
        .min_w_0()
        .border_1()
        .border_color(line)
        .rounded(design::ui_px(cx, 6.0))
        .when(has_chats, |table| {
            table.child(
                h_flex()
                    .w_full()
                    .gap(design::ui_px(cx, 10.0))
                    .px(design::ui_px(cx, 10.0))
                    .py(design::ui_px(cx, 6.0))
                    .border_b_1()
                    .border_color(line)
                    .child(head(t!("telegram.chats.col_chat").to_string()).flex_1())
                    .child(head(t!("telegram.chats.col_role").to_string()).flex_1()),
            )
        })
}

/// One chat's table row: title and id, what it may see (red when nothing), and its toggle.
///
/// `card_w` is the chats card's outer width on the page: the label and the access words take
/// widths computed from it and from their measured text, never from flex content sizing, which
/// collapsed the label to one glyph per line in the real window.
pub(super) fn chat_row(
    chat: i64,
    title: String,
    (summary, sees_nothing): (String, bool),
    toggle: AnyElement,
    card_w: f32,
    cx: &App,
) -> gpui::Div {
    let palette = MoonPalette::active(cx);
    let muted = rgba_from(palette.text_muted, 1.0);
    let widths = chat_row_widths(card_w, chat, &title, &summary, cx);
    v_flex()
        .w_full()
        .min_w_0()
        .gap(design::ui_px(cx, 8.0))
        .px(design::ui_px(cx, 10.0))
        .py(design::ui_px(cx, 6.0))
        .border_b_1()
        .border_color(rgba_from(palette.border, 1.0))
        .child(
            h_flex()
                .w_full()
                .flex_wrap()
                .gap(design::ui_px(cx, 10.0))
                .items_center()
                .child(
                    h_flex()
                        .flex_none()
                        .gap(design::ui_px(cx, TITLE_ID_GAP))
                        .items_center()
                        .child(
                            div()
                                .debug_selector(move || format!("tg-chat-title-{chat}"))
                                .w(px(widths.title))
                                .flex_none()
                                .truncate()
                                .text_color(rgba_from(palette.text, 1.0))
                                .child(title),
                        )
                        .child(
                            div()
                                .debug_selector(move || format!("tg-chat-id-{chat}"))
                                .w(px(widths.id))
                                .flex_none()
                                .font_family(design::mono())
                                .text_color(muted)
                                .child(format!("#{chat}")),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(widths.role))
                        .debug_selector(move || format!("tg-chat-role-{chat}"))
                        .text_color(if sees_nothing {
                            rgba_from(palette.red_text, 1.0)
                        } else {
                            muted
                        })
                        .child(summary),
                )
                .child(
                    div()
                        .flex_none()
                        .debug_selector(move || format!("tg-chat-act-{chat}"))
                        .child(toggle),
                ),
        )
}

/// Inset of a chat row's content from the chats card's outer edge on each side, unscaled: the
/// group box's 1 px border and 14 px padding, the table's 1 px border and the row's 10 px padding.
const ROW_INSET: f32 = 26.0;

/// Gap between a chat's label and its id, unscaled.
const TITLE_ID_GAP: f32 = 6.0;

/// Explicit widths of one chat row's cells, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ChatRowWidths {
    /// The chat label: its measured text, capped to the row less the id; it truncates past that.
    pub(super) title: f32,
    /// The `#id`: its measured mono text.
    pub(super) id: f32,
    /// The access words' floor: their measured text, capped to the row, so they wrap onto a line
    /// of their own instead of shrinking beside the label.
    pub(super) role: f32,
}

/// The widths one chat row's cells take in a chats card `card_w` wide.
///
/// Args:
///     card_w: The chats card's outer width.
///     chat: The chat id, drawn as `#id`.
///     title: The chat label.
///     summary: The access words.
///     cx: Application context for scale and the text system.
pub(super) fn chat_row_widths(
    card_w: f32,
    chat: i64,
    title: &str,
    summary: &str,
    cx: &App,
) -> ChatRowWidths {
    let row = (card_w - 2.0 * design::ui_value(cx, ROW_INSET)).max(0.0);
    // One spare pixel: a width equal to the measured text can round onto a second line.
    let id = design::mono_body_text_width(cx, &format!("#{chat}"), 400.0).ceil() + 1.0;
    let room = (row - id - design::ui_value(cx, TITLE_ID_GAP)).max(0.0);
    let title = (design::ui_body_text_width(cx, title, 400.0).ceil() + 1.0).min(room);
    let role = (design::ui_body_text_width(cx, summary, 400.0).ceil() + 1.0).min(row);
    ChatRowWidths { title, id, role }
}
