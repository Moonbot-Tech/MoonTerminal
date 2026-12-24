//! The saved sets on screen: a column left of the list, or one drop-down in the list's own bar where
//! there is no room for it or the user folded it. Conditions and collections stand in groups of
//! their own, each under its icon; one that holds nothing of the page's period stands pale at the
//! end of its group and can still be chosen.

use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::db::backtest_sets::{Added, SetHead, SetRule};
use moon_ui::{
    MoonButton, MoonButtonIconSlot, MoonButtonSize, MoonButtonVariant,
    MoonContextMenuWindowExt as _, MoonDropdown, MoonInput, MoonInputEvent, MoonInputState,
    MoonMenuItem, MoonPalette, MoonWindowExt as _, h_flex, v_flex,
};
use rust_i18n::t;

use super::super::axis::TicksAxis;
use super::card::{exchange_label, moment, span_long};
use super::sets::{Chosen, SetsState};
use crate::analytics::AnalyticsView;
use crate::analytics::tuner::shared::collapse_caret;
use crate::design::{self, moon, moon_alpha};

/// Width of the column, font-scaled px.
const PANEL_W: f32 = 168.0;

/// The narrowest list card that has room for the column beside it, font-scaled px.
const PANEL_FROM_W: f32 = 820.0;

/// The icon of a condition, and of a collection.
const RULE_ICON: &str = "icons/settings-2.svg";
const COLLECTION_ICON: &str = "icons/menu.svg";

/// A name being typed in place of a set's own.
pub(super) struct Naming {
    id: i64,
    /// Made by the first paint, which has the window it needs.
    input: Option<Entity<MoonInputState>>,
}

impl Naming {
    pub(super) fn of(id: i64) -> Self {
        Self { id, input: None }
    }
}

/// The name a new collection gets: the user is asked for another at once.
pub(super) fn collection_name() -> String {
    let now = moment(moon_core::util::now_unix_ms_i64()).replacen(' ', ", ", 1);
    t!("analytics.backtest.sets.new_collection", time = now).to_string()
}

/// Why the sets' file did not do what it was asked.
pub(super) fn failed(cause: &anyhow::Error) -> String {
    // The whole chain: SQLite's own words are not at its root.
    let error = format!("{cause:#}");
    t!("analytics.backtest.sets.failed", error = error).to_string()
}

/// What adding to a collection changed.
pub(super) fn added(added: Added) -> String {
    if added.stretches == 0 {
        return t!("analytics.backtest.sets.added_none").to_string();
    }
    t!(
        "analytics.backtest.sets.added",
        n = added.stretches,
        coins = added.coins
    )
    .to_string()
}

/// Ask whether stretches go into a collection or into a new one. Closing the question does neither.
///
/// Args:
///     name: The collection.
///     answered: Takes whether they go into it.
pub(super) fn ask_into(
    name: String,
    answered: impl FnOnce(bool, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let title = t!("analytics.backtest.sets.into_title", name = name).to_string();
    let answered = Rc::new(std::cell::RefCell::new(Some(answered)));
    let answer = move |into: bool| {
        let answered = Rc::clone(&answered);
        move |window: &mut Window, app: &mut App| {
            if let Some(answered) = answered.borrow_mut().take() {
                answered(into, window, app);
            }
        }
    };
    ask(
        title,
        t!("analytics.backtest.sets.into_body").to_string(),
        true,
        (
            t!("analytics.backtest.sets.into_new").to_string(),
            Rc::new(answer(false)),
        ),
        (
            t!("analytics.backtest.sets.into_yes").to_string(),
            Rc::new(answer(true)),
        ),
        window,
        cx,
    );
}

/// An answer to a question: what its button says, and what it does.
type Choice = (String, Rc<dyn Fn(&mut Window, &mut App)>);

/// A question with two answers, the usual one last.
///
/// Args:
///     cancel: Whether there is a way out that is neither.
fn ask(
    title: String,
    body: String,
    cancel: bool,
    other: Choice,
    usual: Choice,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_unique_moon_dialog("an-tapes-set-dialog", cx, move |dialog, _window, cx| {
        let p = MoonPalette::active(cx);
        let facet = design::is_facet(cx);
        let body = body.clone();
        let button = |id: &'static str, variant, (label, act): &Choice| {
            let act = Rc::clone(act);
            MoonButton::new(id)
                .variant(variant)
                .label(label.clone())
                .on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    act(window, cx);
                })
                .render()
        };
        dialog
            .w(design::font_w_px(cx, 420.0))
            .close_button(false)
            .overlay(true)
            .overlay_closable(true)
            .when(!facet, |dialog| {
                dialog.bg(moon(p.shell_high)).border_color(moon(p.border))
            })
            .rounded(design::r_container(cx))
            .text_color(moon(p.text))
            .header(
                div()
                    .w_full()
                    .py_2()
                    .border_b_1()
                    .border_color(moon(p.border))
                    .when(facet, |header| {
                        design::facet_bottom_rule(
                            header,
                            design::facet_ink(p, design::FACET_PANEL_RULE),
                        )
                    })
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.clone()),
            )
            .content(move |content, _window, cx| {
                content.child(
                    div()
                        .w_full()
                        .font_family(design::ui_font())
                        .text_size(design::t_body(cx))
                        .child(body.clone()),
                )
            })
            .footer(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap(design::ui_px(cx, 8.0))
                    .font_family(design::ui_font())
                    .children(cancel.then(|| {
                        MoonButton::new("an-tapes-set-cancel")
                            .variant(MoonButtonVariant::Ghost)
                            .label(t!("dialogs.cancel").to_string())
                            .on_click(|_, window, cx| window.close_dialog(cx))
                            .render()
                    }))
                    .child(button(
                        "an-tapes-set-other",
                        MoonButtonVariant::Soft,
                        &other,
                    ))
                    .child(button(
                        "an-tapes-set-usual",
                        MoonButtonVariant::Blue,
                        &usual,
                    )),
            )
    });
}

impl SetsState {
    /// The sets of one group as they stand, those that hold nothing of the period last.
    fn group(&self, rules: bool) -> Vec<&SetHead> {
        let mut group: Vec<&SetHead> = (self.heads.iter())
            .filter(|head| head.rule.is_some() == rules)
            .collect();
        group.sort_by_key(|head| self.is_empty(Chosen::Set(head.id)));
        group
    }

    /// Whether a set is known to hold nothing of the period.
    fn is_empty(&self, of: Chosen) -> bool {
        self.sizes.get(&of).is_some_and(|size| size.coins == 0)
    }

    /// How many coins a set holds of the period; a dash until it is known.
    fn count(&self, of: Chosen) -> String {
        (self.sizes.get(&of)).map_or_else(|| "…".to_string(), |size| size.coins.to_string())
    }
}

impl AnalyticsView {
    /// Whether the sets stand in a column of their own.
    pub(super) fn sets_in_column(&self, cx: &App) -> bool {
        !self.backend.read(cx).layout.analytics_backtest_sets_folded && self.sets_have_room(cx)
    }

    fn sets_have_room(&self, cx: &App) -> bool {
        !self.has_big_chart() && self.tapes_width(cx) >= design::font_w_px(cx, PANEL_FROM_W)
    }

    /// The width the column takes, its gap with it.
    pub(super) fn sets_width(&self, cx: &App) -> Pixels {
        design::font_w_px(cx, PANEL_W) + design::ui_px(cx, 8.0)
    }

    fn fold_sets(&mut self, folded: bool, cx: &mut Context<Self>) {
        self.backend.update(cx, |backend, _| {
            backend.layout.analytics_backtest_sets_folded = folded;
            backend.layout_dirty = true;
        });
        cx.notify();
    }

    /// The name of a set, or of one of the two that are always there.
    fn set_label(&self, of: Chosen) -> String {
        match of {
            Chosen::All => t!("analytics.backtest.sets.all").to_string(),
            Chosen::Whole => t!("analytics.backtest.sets.whole").to_string(),
            Chosen::Set(id) => (self.ticks[TicksAxis::Backtest].tapes.sets.heads.iter())
                .find(|head| head.id == id)
                .map(|head| head.name.clone())
                .unwrap_or_default(),
        }
    }

    /// What a condition is called until the user names it: what it asks for.
    pub(super) fn rule_name(&self, rule: &SetRule, cx: &App) -> String {
        let badges = &self.backend.read(cx).config.badges;
        let kinds: Vec<String> = (rule.kinds.iter())
            .map(|&kind| badges.code(kind, false).to_string())
            .collect();
        let exchanges: Vec<String> = rule.exchanges.iter().map(|of| exchange_label(of)).collect();
        let exchanges = match exchanges.as_slice() {
            [] => String::new(),
            [one] => one.clone(),
            many => t!("analytics.backtest.exchange_many", n = many.len()).to_string(),
        };
        let whole = rule
            .whole
            .then(|| t!("analytics.backtest.sets.whole").to_string());
        let parts = [
            kinds.join(" "),
            rule.coin.to_uppercase(),
            exchanges,
            whole.unwrap_or_default(),
        ];
        let parts: Vec<String> = parts.into_iter().filter(|part| !part.is_empty()).collect();
        parts.join(" · ")
    }

    /// The column.
    pub(super) fn sets_column(
        &mut self,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let naming = self.naming_input(window, cx);
        let sets = &self.ticks[TicksAxis::Backtest].tapes.sets;
        let row = |of: Chosen| self.set_row(of, naming.as_ref(), p, cx);
        let mut list = v_flex()
            .id("an-tapes-sets-list")
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&sets.scroll)
            .child(row(Chosen::All))
            .child(row(Chosen::Whole));
        let groups = [
            (
                true,
                "analytics.backtest.sets.rules",
                "analytics.backtest.sets.rules_tip",
            ),
            (
                false,
                "analytics.backtest.sets.collections",
                "analytics.backtest.sets.collections_tip",
            ),
        ];
        for (rules, heading, tip) in groups {
            let group = sets.group(rules);
            if group.is_empty() {
                continue;
            }
            let tip = t!(tip).to_string();
            list = list
                .child(
                    div()
                        .id(heading)
                        .w_full()
                        .mt(design::ui_px(cx, 6.0))
                        .pt(design::ui_px(cx, 6.0))
                        .px(design::ui_px(cx, 10.0))
                        .border_t_1()
                        .border_color(moon_alpha(p.border, 0.7))
                        .text_size(design::t_caption(cx))
                        .text_color(moon(p.text_muted))
                        .tooltip(crate::panels::common::text_tooltip(tip))
                        .child(t!(heading).to_string()),
                )
                .children(group.into_iter().map(|head| row(Chosen::Set(head.id))));
        }
        v_flex()
            .debug_selector(|| "an-tapes-sets".to_string())
            .flex_none()
            .w(design::font_w_px(cx, PANEL_W))
            .h_full()
            .min_h_0()
            .rounded(design::ui_px(cx, 8.0))
            .bg(moon(p.panel))
            .border_1()
            .border_color(moon(p.border))
            .when(design::is_facet(cx), |el| {
                design::facet_surface(el, moon_ui::MoonFacetKind::Card, cx)
            })
            .overflow_hidden()
            .font_family(design::ui_font())
            .text_size(design::t_body(cx))
            .child(
                h_flex()
                    .w_full()
                    .flex_none()
                    .min_h(design::fit_h_px(cx, 34.0, 14.0, 8.0))
                    .pl(design::ui_px(cx, 10.0))
                    .pr(design::ui_px(cx, 6.0))
                    .gap(design::ui_px(cx, 6.0))
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(design::t_title(cx))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t!("analytics.backtest.sets.title").to_string()),
                    )
                    .child(
                        MoonButton::new("an-tapes-insert-pick")
                            .variant(MoonButtonVariant::Soft)
                            .size(MoonButtonSize::density(cx))
                            .leading_icon(
                                MoonButtonIconSlot::new("icons/folder-open.svg").color(p.text_soft),
                            )
                            .tooltip(self.insert_tip())
                            .disabled(self.has_files_job())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.pick_files(window, cx);
                            }))
                            .render(),
                    )
                    .child(self.save_menu(cx))
                    .child(collapse_caret(
                        "an-tapes-sets-fold",
                        false,
                        t!("analytics.backtest.sets.fold").to_string(),
                        String::new(),
                        p,
                        cx.listener(|this, _, _, cx| this.fold_sets(true, cx)),
                    )),
            )
            .child(list)
            .children(self.sets_said(p, cx))
            .into_any_element()
    }

    /// One set.
    fn set_row(
        &self,
        of: Chosen,
        naming: Option<&(i64, Entity<MoonInputState>)>,
        p: MoonPalette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let sets = &tapes.sets;
        let chosen = sets.chosen == of;
        let id = SharedString::from(format!("an-tapes-set-{of:?}"));
        if let Some((_, input)) = naming.filter(|(id, _)| of == Chosen::Set(*id)) {
            return div()
                .w_full()
                .px(design::ui_px(cx, 6.0))
                .child(MoonInput::new(id).state(input).size(design::INPUT_SIZE))
                .into_any_element();
        }
        let head = match of {
            Chosen::Set(id) => sets.heads.iter().find(|head| head.id == id),
            _ => None,
        };
        let icon = head.map(|head| match head.rule {
            Some(_) => (RULE_ICON, p.blue),
            None => (COLLECTION_ICON, p.amber),
        });
        let changed = chosen && tapes.is_changed();
        let tip = match of {
            Chosen::All => t!("analytics.backtest.sets.all_tip").to_string(),
            Chosen::Whole => t!("analytics.backtest.sets.whole_tip").to_string(),
            Chosen::Set(_) => {
                let size = sets.sizes.get(&of).copied().unwrap_or_default();
                let held = t!(
                    "analytics.backtest.sets.held_tip",
                    coins = size.coins,
                    n = size.stretches
                );
                let mut tip = format!("{}\n{held}", self.set_label(of));
                if changed {
                    let changed = t!("analytics.backtest.sets.changed_tip");
                    tip.push_str(&format!("\n{changed}"));
                }
                tip
            }
        };
        let menu = head.map(|head| head.id);
        h_flex()
            .id(id)
            .w_full()
            .flex_none()
            .h(px(super::super::deal_row_h(cx)))
            .pl(design::ui_px(cx, 10.0))
            .pr(design::ui_px(cx, 10.0))
            .gap(design::ui_px(cx, 6.0))
            .items_center()
            .cursor_pointer()
            .when(chosen, |el| {
                el.bg(moon_alpha(p.amber, 0.12))
                    .border_l_2()
                    .border_color(moon(p.amber))
                    .pl(design::ui_px(cx, 8.0))
            })
            .when(!chosen, |el| {
                el.hover(move |style| style.bg(moon_alpha(p.panel_high, 0.9)))
            })
            .when(sets.is_empty(of), |el| el.opacity(0.45))
            .tooltip(crate::panels::common::text_tooltip(tip))
            .children(icon.map(|(path, color)| {
                svg()
                    .path(path)
                    .flex_none()
                    .size(design::font_w_px(cx, 12.0))
                    .text_color(moon(color))
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(self.set_label(of))
                    .when(changed, |el| {
                        el.child(div().ml_1().text_color(moon(p.amber)).child("•"))
                            .flex()
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .font_family(design::mono())
                    .text_color(moon(p.text_muted))
                    .child(sets.count(of)),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.choose_set(of, cx)))
            .when_some(menu, |el, id| {
                el.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                        let items = this.set_actions(id, cx);
                        window.open_fitted_moon_context_menu(
                            cx,
                            "an-tapes-set-menu",
                            ev.position,
                            items,
                            150.0,
                            560.0,
                        );
                    }),
                )
            })
            .into_any_element()
    }

    /// What can be done with a set.
    fn set_actions(&self, id: i64, cx: &Context<Self>) -> Vec<MoonMenuItem> {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let view = cx.entity();
        type Act = fn(&mut AnalyticsView, i64, &mut Window, &mut Context<AnalyticsView>);
        let item = |key: &'static str, label: String, act: Act| {
            let view = view.clone();
            MoonMenuItem::with_key(key, label).on_click(move |_, window, app| {
                window.close_context_menu(app);
                view.update(app, |this, cx| act(this, id, window, cx));
            })
        };
        let changed = tapes.sets.chosen == Chosen::Set(id) && tapes.is_changed();
        let update = changed.then(|| {
            let label = t!("analytics.backtest.sets.update").to_string();
            // With nothing on the list there is no exchange to name.
            item("update", label, |this, _, _, cx| this.update_rule(cx))
                .disabled(tapes.shown().order.is_empty())
        });
        let label = t!("analytics.backtest.sets.rename").to_string();
        let rename = item("rename", label, |this, id, _, cx| {
            this.ticks[TicksAxis::Backtest].tapes.sets.naming = Some(Naming::of(id));
            cx.notify();
        });
        let label = t!("analytics.backtest.sets.delete").to_string();
        let delete = item("delete", label, |this, id, window, cx| {
            this.ask_delete(id, window, cx)
        });
        let label = t!("backtest_files.save").to_string();
        let save = item("save-file", label, |this, id, _, cx| {
            this.save_set_file(id, cx)
        })
        .disabled(self.has_files_job());
        update.into_iter().chain([rename, save, delete]).collect()
    }

    /// Delete a condition at once; ask about a collection, which protects what it holds.
    fn ask_delete(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let sets = &self.ticks[TicksAxis::Backtest].tapes.sets;
        let Some(head) = sets.heads.iter().find(|head| head.id == id) else {
            return;
        };
        if head.rule.is_some() {
            self.delete_set(id, cx);
            return;
        }
        let title = t!("analytics.backtest.sets.delete_title", name = head.name).to_string();
        let held = sets.totals.get(&id).copied().unwrap_or_default();
        let body = t!(
            "analytics.backtest.sets.delete_body",
            coins = held.coins,
            n = held.stretches
        );
        let view = cx.entity();
        ask(
            title,
            body.to_string(),
            false,
            (
                t!("analytics.backtest.sets.delete").to_string(),
                Rc::new(move |_, app| view.update(app, |this, cx| this.delete_set(id, cx))),
            ),
            (
                t!("analytics.backtest.sets.keep").to_string(),
                Rc::new(|_, _| {}),
            ),
            window,
            cx,
        );
    }

    /// "+": what can be saved, and how much of it there is.
    fn save_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        MoonDropdown::new("an-tapes-sets-save")
            .label("+")
            .trigger_variant(MoonButtonVariant::Soft)
            .trigger_size(MoonButtonSize::density(cx))
            .fit_menu_width(180.0, 560.0)
            .items(self.save_actions(cx))
    }

    fn save_actions(&self, cx: &Context<Self>) -> Vec<MoonMenuItem> {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let (n, view) = (tapes.meant_places().count(), cx.entity());
        let picked = tapes.tree.selection.rows.len() > 1;
        let of = if picked {
            t!("analytics.backtest.sets.save_picked", n = n)
        } else {
            t!("analytics.backtest.sets.save_checked", n = n)
        };
        let rule = view.clone();
        let into = view.clone();
        let mut items = vec![
            MoonMenuItem::with_key(
                "save-rule",
                t!("analytics.backtest.sets.save_rule").to_string(),
            )
            // With nothing on the list there is no exchange to name.
            .disabled(tapes.shown().order.is_empty())
            .on_click(move |_, _, app| rule.update(app, |this, cx| this.save_rule(cx))),
            MoonMenuItem::with_key("save-collection", of.to_string())
                .disabled(n == 0)
                .on_click(move |_, window, app| {
                    view.update(app, |this, cx| this.save_collection(window, cx))
                }),
        ];
        // The collections the tapes could go into, the chosen one aside: its rows are its own.
        let others: Vec<MoonMenuItem> = (tapes.sets.group(false).into_iter())
            .filter(|head| tapes.sets.chosen != Chosen::Set(head.id))
            .map(|head| {
                let (id, view) = (head.id, into.clone());
                let key = format!("into-{id}");
                MoonMenuItem::with_key(key, head.name.clone()).on_click(move |_, _, app| {
                    view.update(app, |this, cx| {
                        let of = this.ticks[TicksAxis::Backtest].tapes.meant_stretches();
                        this.add_to_collection(id, of, cx);
                    });
                })
            })
            .collect();
        if !others.is_empty() && n > 0 {
            let label = t!("analytics.backtest.sets.add_here", n = n).to_string();
            items.push(MoonMenuItem::separator());
            items.push(MoonMenuItem::label(label));
            items.extend(others);
        }
        let (view, insert) = (cx.entity(), t!("backtest_files.insert").to_string());
        items.push(MoonMenuItem::separator());
        let insert = MoonMenuItem::with_key("insert-files", insert)
            .disabled(self.has_files_job())
            .on_click(move |_, window, app| {
                view.update(app, |this, cx| this.pick_files(window, cx));
            });
        items.push(insert);
        items
    }

    /// The drop-down that stands for the column.
    pub(super) fn sets_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some((id, input)) = self.naming_input(window, cx) {
            return div()
                .flex_none()
                .w(design::font_w_px(cx, PANEL_W))
                .child(
                    MoonInput::new(format!("an-tapes-set-name-{id}"))
                        .state(&input)
                        .size(design::INPUT_SIZE),
                )
                .into_any_element();
        }
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let sets = &tapes.sets;
        let view = cx.entity();
        let item = |of: Chosen| {
            let view = view.clone();
            let text = format!("{} · {}", self.set_label(of), sets.count(of));
            MoonMenuItem::with_key(format!("{of:?}"), text)
                .checked(sets.chosen == of)
                .on_click(move |_, _, app| view.update(app, |this, cx| this.choose_set(of, cx)))
        };
        let changed = if tapes.is_changed() { " •" } else { "" };
        let mut menu = MoonDropdown::new("an-tapes-sets-menu")
            .label(format!("{}{changed}", self.set_label(sets.chosen)))
            .trigger_caret(true)
            .trigger_variant(MoonButtonVariant::Soft)
            .trigger_size(MoonButtonSize::density(cx))
            .fit_menu_width(180.0, 560.0)
            .item(item(Chosen::All))
            .item(item(Chosen::Whole));
        let groups = [
            (true, "analytics.backtest.sets.rules"),
            (false, "analytics.backtest.sets.collections"),
        ];
        for (rules, heading) in groups {
            let group = sets.group(rules);
            if !group.is_empty() {
                let heading = MoonMenuItem::label(t!(heading).to_string());
                menu = (menu.item(MoonMenuItem::separator()).item(heading))
                    .items(group.into_iter().map(|head| item(Chosen::Set(head.id))));
            }
        }
        menu = (menu.item(MoonMenuItem::separator())).items(self.save_actions(cx));
        if let Chosen::Set(id) = sets.chosen {
            menu = (menu.item(MoonMenuItem::separator())).items(self.set_actions(id, cx));
        }
        if self.sets_have_room(cx) {
            let column = t!("analytics.backtest.sets.unfold").to_string();
            let unfold = MoonMenuItem::with_key("unfold", column).on_click(move |_, _, app| {
                view.update(app, |this, cx| this.fold_sets(false, cx));
            });
            menu = menu.item(MoonMenuItem::separator()).item(unfold);
        }
        menu.into_any_element()
    }

    /// The box a set's name is typed in, made and focused once.
    fn naming_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(i64, Entity<MoonInputState>)> {
        let sets = &self.ticks[TicksAxis::Backtest].tapes.sets;
        let naming = sets.naming.as_ref()?;
        let id = naming.id;
        if let Some(input) = &naming.input {
            return Some((id, input.clone()));
        }
        let name = self.set_label(Chosen::Set(id));
        let input = cx.new(|cx| MoonInputState::new(window, cx).default_value(name));
        cx.subscribe(&input, move |this, input, ev: &MoonInputEvent, cx| {
            if !matches!(ev, MoonInputEvent::Blur | MoonInputEvent::PressEnter { .. }) {
                return;
            }
            let sets = &mut this.ticks[TicksAxis::Backtest].tapes.sets;
            // Enter takes the focus away too: one of the two is the end of it.
            if sets.naming.take_if(|naming| naming.id == id).is_some() {
                let name = input.read(cx).value().trim().to_string();
                this.name_set(id, name, cx);
                cx.notify();
            }
        })
        .detach();
        let focused = input.clone();
        window.defer(cx, move |window, app| {
            focused.update(app, |input, cx| input.focus(window, cx));
            // What is typed takes the place of the name that is there.
            crate::shell::select_input_after_render(&focused, window, app);
        });
        let sets = &mut self.ticks[TicksAxis::Backtest].tapes.sets;
        sets.naming = Some(Naming {
            id,
            input: Some(input.clone()),
        });
        Some((id, input))
    }

    /// What the last action came to, and the way back from a deleting.
    pub(super) fn sets_said(&self, p: MoonPalette, cx: &Context<Self>) -> Option<AnyElement> {
        let sets = &self.ticks[TicksAxis::Backtest].tapes.sets;
        let gone = (sets.deleted.as_ref()).map(|(head, _)| {
            h_flex()
                .w_full()
                .flex_wrap()
                .items_center()
                .gap(design::ui_px(cx, 6.0))
                .child(t!("analytics.backtest.sets.deleted", name = head.name).to_string())
                .child(
                    MoonButton::new("an-tapes-set-back")
                        .variant(MoonButtonVariant::Soft)
                        .size(MoonButtonSize::density(cx))
                        .mono(false)
                        .label(t!("analytics.coins.tip_restore").to_string())
                        .on_click(cx.listener(|this, _, _, cx| this.restore_set(cx)))
                        .render(),
                )
        });
        let said = sets.line().map(|(text, bad)| {
            div()
                .w_full()
                .when(bad, |el| el.text_color(moon(p.amber)))
                .child(text.to_string())
        });
        (gone.is_some() || said.is_some()).then(|| {
            v_flex()
                .w_full()
                .flex_none()
                .px(design::ui_px(cx, 10.0))
                .py(design::ui_px(cx, 5.0))
                .gap(design::ui_px(cx, 4.0))
                .border_t_1()
                .border_color(moon(p.border))
                .text_size(design::t_caption(cx))
                .text_color(moon(p.text_muted))
                .children(said)
                .children(gone)
                .into_any_element()
        })
    }

    /// What stands in for the rows of a set that holds nothing of the page's period: how much it
    /// holds at all, and the way to its days.
    pub(super) fn empty_set(&self, p: MoonPalette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        tapes.set()?;
        let beyond = tapes.sets.beyond?;
        let (from, to) = beyond.reach;
        let text = t!(
            "analytics.backtest.sets.beyond",
            n = beyond.coins,
            from = span_long(from),
            to = span_long(to)
        );
        Some(
            v_flex()
                .child(crate::load_state::muted(text.to_string(), 10.0, p, cx))
                .child(
                    h_flex().px(design::ui_px(cx, 10.0)).child(
                        MoonButton::new("an-tapes-set-dates")
                            .variant(MoonButtonVariant::Soft)
                            .size(MoonButtonSize::density(cx))
                            .mono(false)
                            .label(t!("analytics.backtest.sets.show_dates").to_string())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.show_set_dates(window, cx)),
                            )
                            .render(),
                    ),
                )
                .into_any_element(),
        )
    }
}
