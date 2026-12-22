//! The Screener's settings: the popup of the gear beside the tabs.
//!
//! The popup is a list of sections, one framed group each; a new setting of the window is a section
//! here. What only one tab reads is set on that tab, except what is set once and left alone, like the
//! blink of the Levels grid: its row has no room for that. Every value has one home, `layout.toml`: the popup reads it as it draws, and what the
//! setting governs reads it when it acts, or is told that it changed ([`super::tabs::ScreenerPage`]).

use std::collections::BTreeMap;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::config::WindowLayout;
use moon_core::config::trade_sounds::exchange_key;
use moon_core::feed::ExchangeId;
use moon_ui::{
    MoonCheckbox, MoonPalette, MoonPopover, MoonPopoverPlacement, MoonRadio, h_flex, v_flex,
};
use rust_i18n::t;

use super::level::blinks;
use super::open::{OpenMode, name_by_double, set_name_by_double};
use super::tabs::ScreenerTab;
use super::view::{remembers, set_remembers};
use super::window::ScreenerWindow;
use crate::controls::venue_label;
use crate::design;
use crate::panels::common::{popup_gear_trigger_dense, text_tooltip};
use crate::panels::{
    popup_close_button, popup_frame, popup_group, popup_group_inset_px, popup_title,
};

mod preview;

/// Design-unit width of the popup's content, the group's own inset aside.
const CONTENT_WIDTH: f32 = 340.0;
/// Design-unit height of what is over and under the sections: the title row, the popup's edges and its
/// distance from the window's.
const AROUND_SECTIONS_H: f32 = 64.0;

/// The sections one under another, scrolled together where the window is too low for all of them.
///
/// An element of its own because only a draw knows how high the window is.
#[derive(IntoElement)]
struct Sections(Vec<AnyElement>);

impl RenderOnce for Sections {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let room = window.viewport_size().height - design::ui_px(cx, AROUND_SECTIONS_H);
        v_flex()
            .id("screener-settings-sections")
            .w_full()
            .max_h(room.max(px(0.0)))
            .overflow_y_scroll()
            .gap(design::ui_px(cx, 8.0))
            .children(self.0)
    }
}

impl ScreenerWindow {
    /// Put the popup up or take it down.
    pub(super) fn show_settings(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.settings_open != show {
            self.settings_open = show;
            if show {
                (self.deck.page().close_popup)(cx);
            }
            cx.notify();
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
            self.settings_open,
        );
        let view = cx.entity();
        let popover = MoonPopover::new("screener-settings-popover")
            .placement(MoonPopoverPlacement::BottomEnd)
            .content_width(f32::from(design::ui_px(cx, CONTENT_WIDTH)) + popup_group_inset_px(cx))
            .close_on_content_click(false)
            .open(self.settings_open)
            .on_open_change(move |open, _window, app| {
                view.update(app, |this, cx| this.show_settings(open, cx));
            })
            .trigger(trigger);
        // The content is built only while open: a popover takes it eagerly, and it reads `Backend`,
        // which a closed one must not make the window follow.
        if !self.settings_open {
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
                        cx.listener(|this, _, _, cx| this.show_settings(false, cx)),
                    )),
            )
            .child(Sections(vec![
                self.open_section(p, cx).into_any_element(),
                self.remember_section(cx).into_any_element(),
                self.preview_section(p, cx).into_any_element(),
                self.arrival_section(cx).into_any_element(),
            ]))
            .into_any_element()
    }

    /// "Remember selection": whether the Coin tab's filters come back when the window opens again.
    ///
    /// Switching it off removes what is stored, so a later "on" starts from what the window shows
    /// then. Nothing on screen changes either way.
    fn remember_section(&self, cx: &Context<Self>) -> impl IntoElement {
        let tab = ScreenerTab::Coin.caption();
        self.switch(
            ("remember", "screener-remember-selection"),
            t!("screener.remember_selection").to_string(),
            t!("screener.remember_selection_tip", tab = tab).to_string(),
            remembers(&self.backend.read(cx).layout),
            set_remembers,
            cx,
        )
    }

    /// "Blink the frame of a new coin": whether a cell of the Levels grid shows that a ranking has put
    /// another coin into it. Read when that happens, so a change is heard with the next one.
    fn arrival_section(&self, cx: &Context<Self>) -> impl IntoElement {
        let tab = ScreenerTab::Level.caption();
        self.switch(
            ("arrival", "screener-arrival-flash"),
            t!("screener.level.arrival_flash", tab = tab).to_string(),
            t!("screener.level.arrival_flash_tip").to_string(),
            blinks(&self.backend.read(cx).layout),
            |layout, on| {
                layout.screener_levels.get_or_insert_default().arrival_flash = Some(on);
            },
            cx,
        )
    }

    /// A section of one tick, named `section`, its checkbox `id`: `on` now, and stored by `store`.
    fn switch(
        &self,
        (section, id): (&'static str, &'static str),
        label: String,
        tip: String,
        on: bool,
        store: fn(&mut WindowLayout, bool),
        cx: &Context<Self>,
    ) -> impl IntoElement {
        popup_frame(format!("screener-settings-{section}")).child(self.tick(
            (section, id),
            label,
            tip,
            on,
            store,
            cx,
        ))
    }

    /// The tick of [`Self::switch`] without the frame, for a section that has more in it.
    fn tick(
        &self,
        (section, id): (&'static str, &'static str),
        label: String,
        tip: String,
        on: bool,
        store: fn(&mut WindowLayout, bool),
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let view = cx.entity();
        div()
            .id(SharedString::from(format!("screener-{section}-tip")))
            .tooltip(text_tooltip(tip))
            .child(MoonCheckbox::new(id).label(label).checked(on).on_change(
                move |on: &bool, _window, app| {
                    let on = *on;
                    view.update(app, |this, cx| {
                        this.edit_settings(|layout| store(layout, on), cx);
                    });
                },
            ))
    }

    /// What a click on a coin opens, the exchange list one of the answers needs, and which click on a
    /// name of the coin table it takes.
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
        .child(
            self.tick(
                ("name", "screener-name-by-double"),
                t!("screener.open.by_double").to_string(),
                t!(
                    "screener.open.by_double_tip",
                    tab = ScreenerTab::Coin.caption()
                )
                .to_string(),
                name_by_double(&self.backend.read(cx).layout),
                set_name_by_double,
                cx,
            ),
        )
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
            .w_full()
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
