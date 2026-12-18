//! The key popup: «Key N · core» — who sets the key, who starts on it, is blacklisted by it or
//! clears it, and what is wrong with it, plus the arm / clear box. Opened from a matrix cell or a
//! key number on a scheme plaque; a name selects that strategy in the tree.

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::feed::trigger_keys::{CoreKeys, Issue, IssueKind, SetVia, is_news_key};
use moon_core::session::CoreId;
use moon_ui::{MoonPalette, MoonPopover, MoonPopoverPlacement, h_flex, v_flex};
use rust_i18n::t;

use super::Anchor;
use super::chips::{ChipRole, glyph, key_label, role_color};
use crate::design;
use crate::design::moon;
use crate::strategies::StrategiesView;

/// Room the popup keeps free around its body, at the UI reference scale. Its chrome — the 8 px
/// window margin the anchored popup snaps to on both sides, its padding, border and offset from the
/// trigger — takes about 36 px; the rest is slack, the same reserve the crowd settings popup keeps.
/// The body is capped at the window height minus this, so the arm / clear box below a long list of
/// strategies stays on screen and the list scrolls instead.
const POPUP_CHROME_H: f32 = 64.0;

/// A remark in words.
pub(crate) fn issue_text(kind: &IssueKind) -> String {
    match kind {
        IssueKind::WrongList(field) => {
            if field.blocks_entries() {
                t!("strat.trig_issue_wrong_list", field = field.field()).to_string()
            } else {
                t!("strat.trig_issue_wrong_clear", field = field.field()).to_string()
            }
        }
        IssueKind::KeyOutOfRange { field, key } => {
            t!("strat.trig_issue_out_of_range", field = field, key = key).to_string()
        }
        IssueKind::ActiveWithoutKey => t!("strat.trig_issue_active_without_key").to_string(),
        IssueKind::ManualKeyNeedsActive => t!("strat.trig_issue_manual_needs_active").to_string(),
        IssueKind::SellNotInBlacklist { key } => {
            t!("strat.trig_issue_sell_not_in_bl", key = key).to_string()
        }
        IssueKind::ZeroStartWindow { key } => {
            t!("strat.trig_issue_zero_start", key = key).to_string()
        }
        IssueKind::ZeroBlockWindow { key } => {
            t!("strat.trig_issue_zero_block", key = key).to_string()
        }
        IssueKind::NoSetter { key } => t!("strat.trig_issue_no_setter", key = key).to_string(),
        IssueKind::NoListener { key } => t!("strat.trig_issue_no_listener", key = key).to_string(),
    }
}

/// A remark with the strategy it is about, when it is about one.
pub(crate) fn issue_line(issue: &Issue, names: &dyn Fn(u64) -> String) -> String {
    let text = issue_text(&issue.kind);
    match issue.strategy {
        Some(id) => format!("{}: {text}", names(id)),
        None => text,
    }
}

/// One user of the key: how it uses it, its id and a note.
struct Use {
    role: ChipRole,
    id: u64,
    note: String,
}

/// Everyone using `key` on the core, setters first.
fn uses(map: &CoreKeys, key: u16) -> Vec<Use> {
    let Some(u) = map.keys.get(&key) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (id, via) in &u.setters {
        let mut note = t!(match via {
            SetVia::Signal => "strat.trig_via_signal",
            SetVia::Buy => "strat.trig_via_buy",
            SetVia::Profit => "strat.trig_via_profit",
            SetVia::Loss => "strat.trig_via_loss",
        })
        .to_string();
        if map.strategies.get(id).is_some_and(|s| s.all_markets) {
            note.push_str(" · ");
            note.push_str(&t!("strat.trig_all_markets"));
        }
        out.push(Use {
            role: ChipRole::Set(*via),
            id: *id,
            note,
        });
    }
    for (id, secs) in &u.starters {
        out.push(Use {
            role: ChipRole::Start,
            id: *id,
            note: t!("strat.trig_secs", n = secs).to_string(),
        });
    }
    for (id, secs, sell, cancel) in &u.blockers {
        let mut note = t!("strat.trig_bl_secs", n = secs).to_string();
        if *sell {
            note.push_str(" · ");
            note.push_str(&t!("strat.trig_sell"));
        }
        if *cancel {
            note.push_str(" · ");
            note.push_str(&t!("strat.trig_cancel_buy"));
        }
        out.push(Use {
            role: ChipRole::Block { sell: *sell },
            id: *id,
            note,
        });
    }
    for id in &u.clearers {
        out.push(Use {
            role: ChipRole::Clear,
            id: *id,
            note: t!("strat.trig_clears").to_string(),
        });
    }
    for id in &u.wipers {
        out.push(Use {
            role: ChipRole::Clear,
            id: *id,
            note: t!("strat.trig_wipes").to_string(),
        });
    }
    out
}

impl StrategiesView {
    /// A key's trigger — a matrix cell or a key number on a plaque — wrapped in its key popup,
    /// open when it is the open one.
    ///
    /// Args:
    ///     view: This view's entity, for the callbacks.
    ///     core: The cell's core.
    ///     core_name: The core's display name.
    ///     key: The cell's key number.
    ///     anchor: Which trigger opened it: the matrix cell, or a plaque's strategy.
    ///     trigger: What the cell draws.
    ///     window: The window the popup opens in; its height caps the popup's body.
    pub(super) fn key_popup(
        &self,
        view: &Entity<Self>,
        core: CoreId,
        core_name: &str,
        key: u16,
        anchor: Anchor,
        trigger: AnyElement,
        window: &Window,
        cx: &App,
    ) -> MoonPopover {
        let cell = (core, key, anchor);
        let open = self.triggers.open_cell == Some(cell);
        let anchor_id = match anchor {
            None => "cell".to_string(),
            Some((id, port)) => format!("{id}-{port}"),
        };
        let popover = MoonPopover::new(SharedString::from(format!(
            "trig-pop-{core}-{key}-{anchor_id}"
        )))
        .placement(MoonPopoverPlacement::BottomStart)
        .close_on_content_click(false)
        .open(open)
        .on_open_change({
            let view = view.clone();
            move |open, _window, app| {
                view.update(app, |this, cx| {
                    let next = open.then_some(cell);
                    // A close reported by a cell that is no longer the open one must not
                    // close the popup another cell just opened.
                    if this.triggers.open_cell != next
                        && (open || this.triggers.open_cell == Some(cell))
                    {
                        this.triggers.open_cell = next;
                        cx.notify();
                    }
                });
            }
        })
        .trigger(trigger);
        if !open {
            return popover;
        }
        let max_h =
            (window.viewport_size().height - design::ui_px(cx, POPUP_CHROME_H)).max(px(0.0));
        popover
            .content_width_ui(320.0)
            .content(self.key_popup_content(view, core, core_name, key, max_h, cx))
    }

    /// The popup's body, never taller than `max_h`. Only the list of strategies gives way and
    /// scrolls — with many strategies on a key the arm / clear box would otherwise fall below the
    /// window; the title, the box and the remarks keep their height. Should those alone outgrow
    /// `max_h` (a long confirmation in a short window), the list gives up all its room and the
    /// rest of the body scrolls, so the confirm button is still reachable; the list comes back
    /// once the confirmation is answered.
    fn key_popup_content(
        &self,
        view: &Entity<Self>,
        core: CoreId,
        core_name: &str,
        key: u16,
        max_h: Pixels,
        cx: &App,
    ) -> AnyElement {
        let p = MoonPalette::active(cx);
        let store = self.backend.read(cx).session.store();
        let rows = store
            .core(core)
            .map(|cd| cd.strategies.as_slice())
            .unwrap_or(&[]);
        let names = |id: u64| {
            rows.iter()
                .find(|r| r.id == id)
                .map_or_else(|| id.to_string(), |r| r.name.clone())
        };
        let map = self.triggers.map(core);
        let title = t!("strat.trig_key_title", key = key, core = core_name).to_string();
        let gap = design::ui_px(cx, 4.0);
        let mut body = v_flex()
            .id("trig-key-popup")
            .w_full()
            .max_h(max_h)
            .overflow_y_scroll()
            .gap(gap)
            .child(
                div()
                    .flex_none()
                    .text_color(moon(p.text_soft))
                    .font_family(design::mono())
                    .child(title),
            );
        let list = map.map(|m| uses(m, key)).unwrap_or_default();
        if list.is_empty() {
            let text = match is_news_key(key) {
                true => t!("strat.trig_news_key", key = key).to_string(),
                false => t!("strat.trig_key_free", key = key, core = core_name).to_string(),
            };
            body = body.child(div().text_color(moon(p.text_muted)).child(text));
        }
        // Shrinks below its content (`min_h_0`) and scrolls: the part that grows with the core.
        let mut uses_list = v_flex()
            .id("trig-key-uses")
            .w_full()
            .min_h_0()
            .overflow_y_scroll()
            .gap(gap);
        for (i, u) in list.iter().enumerate() {
            let s = map.and_then(|m| m.strategies.get(&u.id));
            let quiet = s.is_some_and(|s| !s.runs());
            let state = match s {
                Some(s) if !s.on => format!("{} · ", t!("strat.trig_off")),
                Some(s) if s.idle.is_some() => {
                    format!("⊘ {} · ", t!("strat.trig_will_not_start"))
                }
                _ => String::new(),
            };
            let id = u.id;
            let view = view.clone();
            uses_list = uses_list.child(
                h_flex()
                    .gap(design::ui_px(cx, 6.0))
                    .items_center()
                    .when(quiet, |r| r.opacity(0.55))
                    .child(key_label(
                        SharedString::from(format!("trig-pop-use-{i}")),
                        glyph(u.role).to_string(),
                        role_color(u.role, &p),
                        false,
                        false,
                        0.0,
                        cx,
                    ))
                    .child(
                        div()
                            .id(SharedString::from(format!("trig-pop-name-{core}-{id}-{i}")))
                            .flex_1()
                            .min_w(design::ui_px(cx, 96.0))
                            .truncate()
                            .cursor_pointer()
                            .font_family(design::mono())
                            .text_color(moon(if self.sel.contains(&(core, id)) {
                                p.accent
                            } else {
                                p.text
                            }))
                            .hover(move |s| s.text_color(moon(p.accent)))
                            .child(names(id))
                            .on_click(move |_, window, app| {
                                view.update(app, |this, cx| {
                                    this.triggers_reveal((core, id), window, cx)
                                });
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink(1.0)
                            .min_w_0()
                            .truncate()
                            .text_color(moon(p.text_muted))
                            .child(format!("{state}{}", u.note)),
                    ),
            );
        }
        if !list.is_empty() {
            body = body.child(uses_list);
        }
        body = body.child(
            div()
                .flex_none()
                .child(self.arm_box(view, core, core_name, key, cx)),
        );
        if let Some(m) = map {
            for issue in m.issues_of_key(key) {
                body = body.child(
                    div()
                        .flex_none()
                        .w_full()
                        .whitespace_normal()
                        .px(design::ui_px(cx, 6.0))
                        .py(design::ui_px(cx, 2.0))
                        .rounded(design::ui_px(cx, 3.0))
                        .border_1()
                        .border_color(design::moon_alpha(p.amber, 0.45))
                        .text_color(moon(p.amber))
                        .child(format!("⚠ {}", issue_line(issue, &names))),
                );
            }
        }
        body.into_any_element()
    }

    /// The popup's arm / clear box: coins or an explicit «every coin», the arm and clear buttons,
    /// the ✕ that clears the key on every coin, and the confirmation that names the core, the key,
    /// the coins and who may open orders.
    fn arm_box(
        &self,
        view: &Entity<Self>,
        core: CoreId,
        core_name: &str,
        key: u16,
        cx: &App,
    ) -> AnyElement {
        let p = MoonPalette::active(cx);
        let Some(arm) = self
            .triggers
            .arm
            .as_ref()
            .filter(|a| a.cell.0 == core && a.cell.1 == key)
        else {
            return div().into_any_element();
        };
        let typed = arm.input.read(cx).value().to_string();
        let ready = arm.all || !typed.trim().is_empty();
        let gap = design::ui_px(cx, 6.0);
        let mut col = v_flex()
            .w_full()
            .gap(gap)
            .pt(gap)
            .border_t_1()
            .border_color(moon(p.border))
            .child(
                div()
                    .text_color(moon(p.text_soft))
                    .child(t!("strat.trig_arm_title", key = key).to_string()),
            )
            .child(
                moon_ui::MoonInput::new(SharedString::from(format!("trig-coins-{core}-{key}")))
                    .state(&arm.input)
                    .placeholder(t!("strat.trig_coins_hint").to_string())
                    .size(design::INPUT_SIZE)
                    // Locked while a confirmation names the coins it resolved.
                    .disabled(arm.all || arm.confirm.is_some()),
            )
            .child({
                let view = view.clone();
                moon_ui::MoonCheckbox::new(SharedString::from(format!("trig-all-{core}-{key}")))
                    .checked(arm.all)
                    .label(t!("strat.trig_all_coins", core = core_name).to_string())
                    .on_change(move |on: &bool, _window, app| {
                        let on = *on;
                        view.update(app, |this, cx| {
                            if let Some(arm) = this.triggers.arm.as_mut() {
                                arm.all = on;
                                arm.confirm = None;
                                arm.error = None;
                            }
                            cx.notify();
                        });
                    })
            });
        let ask = |arm_it: bool| {
            let view = view.clone();
            move |_: &ClickEvent, _: &mut Window, app: &mut App| {
                view.update(app, |this, cx| this.triggers_ask(core, arm_it, cx));
            }
        };
        col = match arm.confirm.clone() {
            None => col.child(
                h_flex()
                    .gap(gap)
                    .child(
                        moon_ui::MoonButton::new(SharedString::from(format!(
                            "trig-arm-{core}-{key}"
                        )))
                        .warning()
                        .label(t!("strat.trig_arm", key = key).to_string())
                        .disabled(!ready)
                        .on_click(ask(true))
                        .render(),
                    )
                    .child(
                        moon_ui::MoonButton::new(SharedString::from(format!(
                            "trig-clear-{core}-{key}"
                        )))
                        .label(t!("strat.trig_clear", key = key).to_string())
                        .disabled(!ready)
                        .on_click(ask(false))
                        .render(),
                    )
                    .child(div().flex_1())
                    // Needs no coins: it clears the key on all of them.
                    .child(
                        moon_ui::MoonButton::new(SharedString::from(format!(
                            "trig-clear-all-{core}-{key}"
                        )))
                        .label(design::GLYPH_CLOSE)
                        .variant(moon_ui::MoonButtonVariant::Ghost)
                        .tooltip(
                            t!("strat.trig_clear_everywhere", key = key, core = core_name)
                                .to_string(),
                        )
                        .on_click({
                            let view = view.clone();
                            move |_, _, app| {
                                view.update(app, |this, cx| this.triggers_ask_clear_everywhere(cx));
                            }
                        })
                        .render(),
                    ),
            ),
            Some((arm_it, sent_coins)) => {
                // The coins as they will leave: the catalog's market names, not the typed text.
                let coins = self.coins_text(core, &sent_coins, cx);
                let store = self.backend.read(cx).session.store();
                let rows = store
                    .core(core)
                    .map(|cd| cd.strategies.as_slice())
                    .unwrap_or(&[]);
                let name = |id: &u64| rows.iter().find(|r| r.id == *id).map(|r| r.name.clone());
                let use_ = self
                    .triggers
                    .map(core)
                    .and_then(|m| m.keys.get(&key).cloned());
                let mut text = match arm_it {
                    true => {
                        let starters: Vec<String> = use_
                            .iter()
                            .flat_map(|u| u.starters.iter().filter_map(|(id, _)| name(id)))
                            .collect();
                        let who = match starters.is_empty() {
                            true => t!("strat.trig_arm_nobody").to_string(),
                            false => starters.join(", "),
                        };
                        let mut text = t!(
                            "strat.trig_arm_confirm",
                            key = key,
                            core = core_name,
                            coins = coins,
                            who = who
                        )
                        .to_string();
                        // Lighting a key also fires its blacklist: a sell listener sells its
                        // position, a cancel listener drops its buys — both are orders too.
                        let sells: Vec<String> = use_
                            .iter()
                            .flat_map(|u| u.blockers.iter())
                            .filter(|b| b.2 && b.1 > 0)
                            .filter_map(|b| name(&b.0))
                            .collect();
                        let cancels: Vec<String> = use_
                            .iter()
                            .flat_map(|u| u.blockers.iter())
                            .filter(|b| b.3 && b.1 > 0)
                            .filter_map(|b| name(&b.0))
                            .collect();
                        if !sells.is_empty() {
                            text.push(' ');
                            text.push_str(&t!("strat.trig_arm_sells", names = sells.join(", ")));
                        }
                        if !cancels.is_empty() {
                            text.push(' ');
                            text.push_str(&t!(
                                "strat.trig_arm_cancels",
                                names = cancels.join(", ")
                            ));
                        }
                        text
                    }
                    false => t!(
                        "strat.trig_clear_confirm",
                        key = key,
                        core = core_name,
                        coins = coins
                    )
                    .to_string(),
                };
                if is_news_key(key) {
                    text.push(' ');
                    text.push_str(&t!("strat.trig_news_too"));
                }
                let send = {
                    let view = view.clone();
                    move |_: &ClickEvent, window: &mut Window, app: &mut App| {
                        view.update(app, |this, cx| this.triggers_send(core, key, window, cx));
                    }
                };
                let cancel = {
                    let view = view.clone();
                    move |_: &ClickEvent, _: &mut Window, app: &mut App| {
                        view.update(app, |this, cx| {
                            if let Some(arm) = this.triggers.arm.as_mut() {
                                arm.confirm = None;
                            }
                            cx.notify();
                        });
                    }
                };
                col.child(
                    v_flex()
                        .gap(gap)
                        .p(gap)
                        .rounded(design::ui_px(cx, 3.0))
                        .border_1()
                        .border_color(design::moon_alpha(p.amber, 0.55))
                        .child(div().w_full().whitespace_normal().child(text))
                        .child(
                            h_flex()
                                .gap(gap)
                                .child(
                                    moon_ui::MoonButton::new(SharedString::from(format!(
                                        "trig-send-{core}-{key}"
                                    )))
                                    .danger()
                                    .label(match arm_it {
                                        true => t!("strat.trig_confirm_arm").to_string(),
                                        false => t!("strat.trig_confirm_clear").to_string(),
                                    })
                                    .on_click(send)
                                    .render(),
                                )
                                .child(
                                    moon_ui::MoonButton::new(SharedString::from(format!(
                                        "trig-cancel-{core}-{key}"
                                    )))
                                    .ghost()
                                    .label(t!("strat.trig_cancel").to_string())
                                    .on_click(cancel)
                                    .render(),
                                ),
                        ),
                )
            }
        };
        col.when_some(arm.error.clone(), |c, error| {
            c.child(
                div()
                    .w_full()
                    .whitespace_normal()
                    .text_color(moon(p.red))
                    .child(error),
            )
        })
        .child(
            div()
                .w_full()
                .whitespace_normal()
                .text_size(design::t_caption(cx))
                .text_color(moon(p.text_muted))
                .child(t!("strat.trig_arm_note").to_string()),
        )
        .into_any_element()
    }
}
