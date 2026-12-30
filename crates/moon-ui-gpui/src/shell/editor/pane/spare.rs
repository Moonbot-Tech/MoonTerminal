//! The sidebar separates missing controls from existing placements hidden by the current view.

mod inspect;
pub(super) use inspect::inspect;

use std::collections::BTreeMap;

use gpui::{prelude::FluentBuilder, *};
use moon_core::config::presets::{
    edit::{
        bars::Source,
        spare::{self, Reason, RowState, Spare},
    },
    sections::bars::{BarId, Item, controls},
};
use moon_ui::{MoonButton, MoonButtonVariant, MoonPalette, h_flex, v_flex};
use rust_i18n::t;

use super::super::{Screen, buttons::label};
use crate::{
    chrome::{
        controls::window_facts,
        lite::{LiteSection, LiteView},
    },
    design,
    problem_report::covers,
};

/// Avoid translating the same classification separately for the heading and inspector.
fn reason(why: Reason) -> String {
    match why {
        Reason::OneCore => t!("editor.buttons.one_core"),
        Reason::OverviewOnly => t!("editor.buttons.overview"),
        Reason::NoDetachedCharts => t!("editor.buttons.detached"),
        Reason::NoSizeCore => t!("editor.buttons.no_core"),
        Reason::CoreData => t!("editor.buttons.core_data"),
        Reason::ChartBehindTab => t!("editor.buttons.chart_behind"),
        Reason::DetectsBehindTab => t!("editor.buttons.detects_behind"),
        Reason::PanelBehindTab => t!("editor.buttons.panel_behind"),
    }
    .to_string()
}

/// Show placement-specific context on any inspector, including a member reached from a panel.
fn inventory<'a>(state: &Screen, lite: &'a LiteView, cx: &App) -> spare::Inventory<'a> {
    let editor = state.editor.read(cx);
    let facts = window_facts(None, &editor.group, &editor.backend, cx);
    spare::list(lite.placements(), facts, &|row| {
        editor.record.draft.view().row_state(row)
    })
}

/// Bare chips are keyed by placement, never by caption or position after filtering.
struct Chip {
    id: String,
    title: String,
    source: Source,
    private: bool,
    spare: bool,
}

impl Chip {
    /// An unavailable control still has a placement and opens that exact inspector.
    fn existing(item: &Item, spare: bool, screen: &Entity<Screen>, cx: &App) -> Self {
        Self {
            id: item.place().as_str().into(),
            title: screen.read(cx).editor.read(cx).button_title(item, cx),
            private: item.library_id().is_some(),
            source: Source::Move(item.place().clone()),
            spare,
        }
    }

    /// The chip keeps the full name in its tooltip when its single line has to be elided.
    fn draw(self, screen: &Entity<Screen>, width: f32, p: MoonPalette, cx: &App) -> AnyElement {
        let state = screen.read(cx);
        let id = SharedString::from(format!("editor-spare-{}", self.id));
        let (short, _) = design::fit_text(&self.title, width - design::ui_value(cx, 30.), |s| {
            design::ui_body_text_width(cx, s, 600.)
        });
        let disabled = state.editor.read(cx).saving;
        let button = MoonButton::new(id.clone())
            .small()
            .variant(MoonButtonVariant::Soft)
            .label(short)
            .tooltip(self.title)
            .disabled(disabled);
        let ui = screen.clone();
        let spare = self.spare;
        let source = self.source;
        div()
            .id(id.clone())
            .max_w_full()
            .when(
                matches!(&source,Source::Move(id) if state.moving_button()==Some(id)),
                |d| d.opacity(0.30),
            )
            .flex_none()
            .relative()
            .debug_selector(|| id.to_string())
            .child(covers::covered_if(self.private, button))
            .when(!disabled, |d| {
                let anchor = ScrollAnchor::for_handle(state.pane.library.clone());
                let selected = state.pane.cards.button(&source, spare, anchor.clone());
                d.anchor_scroll(Some(anchor))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .cursor_grab()
                            .rounded(px(5.))
                            .border_1()
                            .border_color(transparent_black())
                            .when(selected, |d| {
                                d.track_focus(&state.pane.cards.focus)
                                    .focus_visible(move |s| {
                                        s.border_2().border_color(rgb(p.accent))
                                    })
                            })
                            .hover(move |d| d.border_color(rgb(p.accent))),
                    )
                    .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                        window.prevent_default();
                        ui.update(cx, |state, cx| {
                            state.carry_button(source.clone(), spare, event.position, window, cx);
                        });
                        cx.stop_propagation();
                    })
            })
            .into_any_element()
    }
}

/// Keep each chip intact. A translated long group wraps onto as many lines as needed.
fn group(
    screen: &Entity<Screen>,
    title: String,
    chips: Vec<Chip>,
    width: f32,
    p: MoonPalette,
    cx: &App,
) -> Div {
    v_flex()
        .flex_none()
        .w_full()
        .gap(design::ui_px(cx, 5.))
        .mb(design::ui_px(cx, 10.))
        .child(
            div()
                .text_size(design::t_caption(cx))
                .text_color(rgb(p.text_muted))
                .child(title),
        )
        .child(
            h_flex()
                .w_full()
                .flex_wrap()
                .gap(design::ui_px(cx, 5.))
                .children(
                    chips
                        .into_iter()
                        .map(|chip| chip.draw(screen, width, p, cx)),
                ),
        )
}

/// Pinned title controls are never draggable. A disabled strip returns its actual items.
pub(super) fn list(
    screen: &Entity<Screen>,
    query: &str,
    width: f32,
    p: MoonPalette,
    cx: &App,
) -> Option<Div> {
    let state = screen.read(cx);
    let lite = state.preferences.lite()?;
    let choices = inventory(state, &lite, cx);
    let matches = |chip: &Chip| !chip.title.is_empty() && chip.title.to_lowercase().contains(query);
    let mut groups = BTreeMap::<BarId, Vec<Chip>>::new();
    for button in choices.outside {
        let (key, chip) = match button {
            Spare::RowOff(item) => (item.key(), Chip::existing(item, true, screen, cx)),
            Spare::Missing(key) => (
                key,
                Chip {
                    id: key.into(),
                    title: label(key),
                    private: false,
                    source: Source::Add(key),
                    spare: true,
                },
            ),
        };
        let home = if chip.private {
            Some(state.private_home(&lite, &chip.source, cx))
        } else {
            controls::home(key)
        };
        if let Some(home) = home
            && !controls::PINNED.contains(&key)
            && matches(&chip)
        {
            groups.entry(home).or_default().push(chip);
        }
    }
    let heading = |text: String| {
        div()
            .font_weight(FontWeight::SEMIBOLD)
            .mb(design::ui_px(cx, 8.))
            .child(text)
    };
    let mut body = v_flex().w_full().flex_none();
    let mut any = !groups.is_empty();
    if any {
        body = body.child(heading(t!("editor.buttons.outside").to_string()));
        for section in LiteSection::ALL {
            let row = match section {
                LiteSection::Header => BarId::Header,
                LiteSection::Toolbar => BarId::Trading,
                LiteSection::ChartStrip => BarId::Chart,
                LiteSection::Panels => BarId::Detects,
            };
            let Some(chips) = groups.remove(&row) else {
                continue;
            };
            if row == BarId::Chart
                && state.editor.read(cx).record.draft.view().row_state(&row) == RowState::Off
                && !lite.row(&row).is_empty()
            {
                body = body.child(
                    div()
                        .debug_selector(|| "editor-chart-row-off".into())
                        .mb(design::ui_px(cx, 8.))
                        .text_color(rgb(p.text_muted))
                        .child(t!("editor.buttons.no_chart_row").to_string()),
                );
            }
            body = body.child(group(
                screen,
                t!(section.title_key()).to_string(),
                chips,
                width,
                p,
                cx,
            ));
        }
    }
    let mut unseen = false;
    for (why, items) in choices.unseen {
        let chips: Vec<_> = items
            .iter()
            .map(|item| Chip::existing(item, false, screen, cx))
            .filter(matches)
            .collect();
        if chips.is_empty() {
            continue;
        }
        if !unseen {
            body = body.child(heading(t!("editor.buttons.unseen").to_string()));
            unseen = true;
            any = true;
        }
        body = body.child(group(screen, reason(why), chips, width, p, cx));
    }
    any.then_some(body)
}

/// A panel inspector lists every member, including those below its scroll viewport.
pub(super) fn members(
    screen: &Entity<Screen>,
    name: &str,
    width: f32,
    p: MoonPalette,
    cx: &App,
) -> Option<Div> {
    let rows = screen.read(cx).preferences.lite()?;
    let items = rows.row(&BarId::Panel(name.into()));
    let chips: Vec<_> = items
        .iter()
        .map(|item| Chip::existing(item, false, screen, cx))
        .filter(|chip| !chip.title.is_empty())
        .collect();
    (!chips.is_empty()).then(|| {
        group(
            screen,
            t!("dock.tab.buttons").to_string(),
            chips,
            width,
            p,
            cx,
        )
    })
}
