//! The Screener's settings: the popup of the gear beside the tabs.
//!
//! The popup is a list of sections, one framed group each; a new setting of the window is a section
//! here. Every value has one home, `layout.toml`: the popup reads it as it draws, and what the
//! setting governs reads it when it acts, or is told that it changed ([`super::tabs::ScreenerPage`]).

use std::collections::BTreeMap;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::config::WindowLayout;
use moon_core::config::auto_figures::AutoFigureSet;
use moon_core::config::trade_sounds::exchange_key;
use moon_core::feed::ExchangeId;
use moon_ui::{
    MoonCheckbox, MoonPalette, MoonPopover, MoonPopoverPlacement, MoonRadio, h_flex, v_flex,
};
use rust_i18n::t;

use super::open::OpenMode;
use super::tabs::ScreenerTab;
use super::view::{remembers, set_remembers};
use super::window::{ScreenerWindow, WindowPopup};
use crate::Backend;
use crate::chart_tabs::auto_figures_popup::{FigureSetHost, auto_figures_popup_host};
use crate::controls::venue_label;
use crate::design;
use crate::panels::common::{popup_gear_trigger_dense, text_tooltip};
use crate::panels::{
    popup_close_button, popup_frame, popup_group, popup_group_inset_px, popup_title,
};

/// Design-unit width of the popup's content, the group's own inset aside.
const CONTENT_WIDTH: f32 = 340.0;
/// Design-unit height past which the exchange list scrolls, so the popup fits the smallest window.
const EXCHANGES_MAX_H: f32 = 200.0;

impl ScreenerWindow {
    /// Put a popup of the gear up, or take down the one there.
    pub(super) fn show_popup(&mut self, popup: Option<WindowPopup>, cx: &mut Context<Self>) {
        if self.popup != popup {
            self.popup = popup;
            cx.notify();
        }
    }

    /// `popup` was opened or closed by itself. A close reported after another took its place
    /// closes nothing.
    fn report_popup(&mut self, popup: WindowPopup, open: bool, cx: &mut Context<Self>) {
        match open {
            true => self.show_popup(Some(popup), cx),
            false if self.popup == Some(popup) => self.show_popup(None, cx),
            false => {}
        }
    }

    /// Change the saved settings, tell the window's pages, and redraw the popup.
    pub(super) fn edit_settings(
        &mut self,
        edit: impl FnOnce(&mut WindowLayout),
        cx: &mut Context<Self>,
    ) {
        self.backend.update(cx, |b, _| {
            edit(&mut b.layout);
            b.layout_dirty = true;
        });
        self.deck.settings_changed(cx);
        cx.notify();
    }

    /// The gear with the popup that hangs under it.
    pub(super) fn gear(&self, p: MoonPalette, cx: &mut Context<Self>) -> MoonPopover {
        let trigger = popup_gear_trigger_dense(
            "screener-settings",
            t!("screener.settings.title").to_string(),
            self.popup.is_some(),
        );
        // The popups are built only while open: a popover takes its content eagerly, and both read
        // `Backend`, which a closed one must not make the window follow.
        if self.popup == Some(WindowPopup::Figures) {
            return auto_figures_popup_host(self, "screener-level-af", trigger, cx);
        }
        let open = self.popup == Some(WindowPopup::Settings);
        let view = cx.entity();
        let popover = MoonPopover::new("screener-settings-popover")
            .placement(MoonPopoverPlacement::BottomEnd)
            .content_width(f32::from(design::ui_px(cx, CONTENT_WIDTH)) + popup_group_inset_px(cx))
            .close_on_content_click(false)
            .open(open)
            .on_open_change(move |open, _window, app| {
                view.update(app, |this, cx| {
                    this.report_popup(WindowPopup::Settings, open, cx);
                });
            })
            .trigger(trigger);
        if !open {
            return popover;
        }
        popover.content(self.settings_content(p, cx))
    }

    /// The popup's body: its title row, then the sections.
    fn settings_content(&self, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        v_flex()
            .id("screener-settings-popup")
            .w_full()
            .font_family(design::ui_font())
            .gap(design::ui_px(cx, 8.0))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .child(popup_title(t!("screener.settings.title"), p, cx))
                    .child(popup_close_button(
                        "screener-settings-close",
                        cx.listener(|this, _, _, cx| this.show_popup(None, cx)),
                    )),
            )
            .child(self.open_section(p, cx))
            .child(self.level_section(CONTENT_WIDTH, p, cx))
            .child(self.remember_section(cx))
            .into_any_element()
    }

    /// "Remember selection": whether the Coin tab's filters come back when the window opens again.
    ///
    /// Switching it off removes what is stored, so a later "on" starts from what the window shows
    /// then. Nothing on screen changes either way.
    fn remember_section(&self, cx: &Context<Self>) -> impl IntoElement {
        let on = remembers(&self.backend.read(cx).layout);
        let view = cx.entity();
        popup_frame("screener-settings-remember").child(
            div()
                .id("screener-remember-tip")
                .tooltip(text_tooltip(
                    t!(
                        "screener.remember_selection_tip",
                        tab = ScreenerTab::Coin.caption()
                    )
                    .to_string(),
                ))
                .child(
                    MoonCheckbox::new("screener-remember-selection")
                        .label(t!("screener.remember_selection").to_string())
                        .checked(on)
                        .on_change(move |on: &bool, _window, app| {
                            let on = *on;
                            view.update(app, |this, cx| {
                                this.edit_settings(|layout| set_remembers(layout, on), cx);
                                if !on {
                                    this.backend.update(cx, |b, _| b.screener_answers = None);
                                }
                            });
                        }),
                ),
        )
    }

    /// What a click on a coin opens, and the exchange list one of the answers needs.
    fn open_section(&self, p: MoonPalette, cx: &Context<Self>) -> impl IntoElement {
        let picked = OpenMode::saved(&self.backend.read(cx).layout);
        popup_group(
            "screener-settings-open",
            t!("screener.open.title").to_string(),
        )
        .children(OpenMode::ALL.into_iter().map(|mode| {
            let view = cx.entity();
            MoonRadio::new(SharedString::from(format!("screener-open-{}", mode.key())))
                .label(t!(mode.label_key()).to_string())
                .checked(mode == picked)
                .on_change(move |_, _window, app| {
                    if mode == picked {
                        return;
                    }
                    view.update(app, |this, cx| {
                        this.edit_settings(
                            |layout| layout.screener_open_mode = Some(mode.key().to_string()),
                            cx,
                        );
                    });
                })
                .into_any_element()
        }))
        .when(picked == OpenMode::Ticked, |group| {
            group.child(self.exchange_list(p, cx))
        })
    }

    /// A tick per connected exchange, under the answer that reads them.
    fn exchange_list(&self, p: MoonPalette, cx: &Context<Self>) -> impl IntoElement {
        let b = self.backend.read(cx);
        let ticked = b.layout.screener_open_exchanges.as_deref().unwrap_or(&[]);
        let exchanges = listed_exchanges(
            b.session
                .core_venues()
                .values()
                .filter(|venue| venue.is_nameable())
                .map(|venue| (venue.id, venue_label(venue))),
        );
        v_flex()
            .id("screener-open-exchanges")
            .w_full()
            .max_h(design::ui_px(cx, EXCHANGES_MAX_H))
            .overflow_y_scroll()
            .pl(design::ui_px(cx, 20.0))
            .gap(design::ui_px(cx, 4.0))
            .when(exchanges.is_empty(), |list| {
                list.text_size(design::t_body(cx))
                    .text_color(rgb(p.text_muted))
                    .child(t!("screener.open.no_exchanges").to_string())
            })
            .children(exchanges.into_iter().map(|(id, label)| {
                let key = exchange_key(id);
                let view = cx.entity();
                MoonCheckbox::new(SharedString::from(format!("screener-open-on-{key}")))
                    .label(label)
                    .checked(ticked.contains(&key))
                    .on_change(move |on: &bool, _window, app| {
                        let on = *on;
                        view.update(app, |this, cx| {
                            this.edit_settings(|layout| tick_exchange(layout, &key, on), cx);
                        });
                    })
                    .into_any_element()
            }))
    }
}

impl FigureSetHost for ScreenerWindow {
    fn figure_backend(&self) -> &Entity<Backend> {
        &self.backend
    }

    fn figure_set(&self, _cx: &App) -> AutoFigureSet {
        AutoFigureSet::LevelGrid
    }

    fn figure_popup_open(&self) -> bool {
        self.popup == Some(WindowPopup::Figures)
    }

    fn report_figure_popup(&mut self, open: bool, cx: &mut Context<Self>) {
        self.report_popup(WindowPopup::Figures, open, cx);
    }

    fn show_figure_popup(&mut self, show: bool, cx: &mut Context<Self>) {
        self.show_popup(show.then_some(WindowPopup::Figures), cx);
    }

    /// The grid draws from the set itself.
    fn figure_set_written(&mut self, cx: &mut Context<Self>) {
        self.deck.settings_changed(cx);
    }
}

/// Tick or untick one exchange, leaving every other tick alone, those of exchanges that are not
/// connected now included.
fn tick_exchange(layout: &mut WindowLayout, key: &str, on: bool) {
    let list = layout.screener_open_exchanges.get_or_insert_default();
    list.retain(|held| held != key);
    if on {
        list.push(key.to_string());
    }
}

/// The connected exchanges by caption, one line each however many cores are on it.
fn listed_exchanges(
    of_cores: impl Iterator<Item = (ExchangeId, String)>,
) -> Vec<(ExchangeId, String)> {
    let distinct: BTreeMap<(String, u8, u32), ExchangeId> = of_cores
        .map(|(id, label)| ((label, id.code, id.dex), id))
        .collect();
    distinct
        .into_iter()
        .map(|((label, ..), id)| (id, label))
        .collect()
}

#[cfg(test)]
mod tests;
