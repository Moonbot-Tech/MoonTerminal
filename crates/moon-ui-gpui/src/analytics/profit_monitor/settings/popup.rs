//! Profit Monitor settings. Only the sections scroll, leaving the title and close button in reach.

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    MOON_SCROLLBAR_TRACK, MoonButton, MoonButtonSegment, MoonButtonSize, MoonButtonVariant,
    MoonPalette, MoonPopover, MoonPopoverPlacement, MoonScrollAxis, MoonScrollbarVisibility,
    MoonToggle, MoonToggleSize, h_flex, moon_scrollbar_overlay_with_palette, v_flex,
};
use rust_i18n::t;

use super::super::run_slots;
use super::{Kind, MonitorPrefs, PREF_ROWS, PrefRow, ProfitMonitorView};
use crate::design;
use crate::panels::{common::text_tooltip, popup_close_button, popup_title};

/// MoonPopover adds six pixels of padding and a one-pixel border on each side.
/// Its anchor reserves eight window pixels on each edge.
const INSET: f32 = 6.0;
const MARGIN: f32 = 8.0;
const TITLE_HEIGHT: f32 = 26.0;
const TITLE_GAP: f32 = 8.0;
const TRACK_WIDTH: f32 = 30.0;
const LABEL_GAP: f32 = 10.0;

impl ProfitMonitorView {
    /// Fit the open popup to the monitor's viewport and leave focus and dismissal to MoonUI.
    pub(in crate::analytics::profit_monitor) fn settings_popover(
        &self,
        trigger: impl IntoElement,
        palette: MoonPalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> MoonPopover {
        let view = cx.entity();
        let popover = MoonPopover::new("profit-monitor-settings-popover")
            .placement(MoonPopoverPlacement::BottomEnd)
            .close_on_content_click(false)
            .open(self.settings_open)
            .on_open_change({
                let view = view.clone();
                move |open, _, app| {
                    view.update(app, |this, cx| {
                        if this.settings_open != open {
                            this.settings_open = open;
                            cx.notify();
                        }
                    });
                }
            })
            .trigger(
                div()
                    .debug_selector(|| "profit-monitor-gear".into())
                    .child(trigger),
            );
        if !self.settings_open {
            return popover;
        }

        // Keep the preferred reading width, but let a longer translation grow it if possible.
        let preferred = PREF_ROWS
            .iter()
            .filter(|row| matches!(row.kind, Kind::Switch))
            .map(|row| design::ui_body_text_width(cx, &t!(row.label), 400.0).ceil())
            .fold(0.0, f32::max)
            + design::ui_value(cx, LABEL_GAP + TRACK_WIDTH);
        let content =
            preferred.max(design::ui_value(cx, 320.0)) + design::ui_value(cx, 2.0 * INSET);
        // Match the anchor's clearance on all four sides, including window decorations.
        let viewport = window.viewport_size();
        let edge =
            window.client_inset().unwrap_or(px(0.0)) + px(MARGIN + 1.0) + design::ui_px(cx, INSET);
        let room = f32::from(viewport.width - edge * 2.0);
        let sections = Sections {
            prefs: self.prefs,
            view: view.clone(),
            palette,
            max_height: viewport.height - edge * 2.0 - design::ui_px(cx, TITLE_HEIGHT + TITLE_GAP),
        };
        popover.content_width(content.min(room.max(0.0))).content(
            v_flex()
                .id("profit-monitor-settings-popup")
                .w_full()
                .font_family(design::ui_font())
                .text_size(design::t_body(cx))
                .text_color(rgb(palette.text))
                .line_height(design::ui_px(cx, 20.0))
                .gap(design::ui_px(cx, TITLE_GAP))
                .child(
                    h_flex()
                        .flex_none()
                        .h(design::ui_px(cx, TITLE_HEIGHT))
                        .pl(design::ui_px(cx, INSET))
                        .mr(design::ui_px(cx, -2.0))
                        .child(
                            popup_title(t!("profit_monitor.settings.title"), palette, cx)
                                .debug_selector(|| "profit-monitor-settings-title".into())
                                .font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(
                            div()
                                .debug_selector(|| "profit-monitor-settings-close".into())
                                .child(popup_close_button(
                                    "profit-monitor-settings-close",
                                    move |_, _, app| {
                                        view.update(app, |this, cx| {
                                            this.settings_open = false;
                                            cx.notify();
                                        });
                                    },
                                )),
                        ),
                )
                .child(sections),
        )
    }
}

/// A snapshot of the preferences for this frame. Only the view writes a changed value.
#[derive(IntoElement)]
struct Sections {
    prefs: MonitorPrefs,
    view: Entity<ProfitMonitorView>,
    palette: MoonPalette,
    max_height: Pixels,
}

impl RenderOnce for Sections {
    /// Place the overlay beside the scroll viewport so the thumb stays fixed while rows move.
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state("profit-monitor-pref-scroll", cx, |window, _| {
            // The overlay reads the previous frame's scroll extent.
            window.request_animation_frame();
            ScrollHandle::new()
        });
        let scroll = state.read(cx).clone();
        let sections = PREF_ROWS
            .chunk_by(|a, b| a.section == b.section)
            .enumerate()
            .map(|(index, rows)| self.section(rows, index == 0, cx));
        div()
            .relative()
            .mr(design::ui_px(cx, -INSET))
            .child(
                v_flex()
                    .id("profit-monitor-settings-groups")
                    .debug_selector(|| "profit-monitor-settings-groups".into())
                    .w_full()
                    .max_h(self.max_height.max(px(0.0)))
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .pl(design::ui_px(cx, INSET))
                    .pr(design::ui_px(cx, MOON_SCROLLBAR_TRACK + 4.0))
                    .pb(design::ui_px(cx, 4.0))
                    .children(sections),
            )
            .children(moon_scrollbar_overlay_with_palette(
                "profit-monitor-settings-bar",
                &scroll,
                MoonScrollAxis::Vertical,
                MoonScrollbarVisibility::Always,
                self.palette,
                window,
                cx,
            ))
    }
}

impl Kind {
    /// A shared caption joins neighbouring chips. Each switch has its own label.
    fn caption(self) -> Option<&'static str> {
        match self {
            Self::Switch => None,
            Self::Column => Some("profit_monitor.settings.columns"),
            Self::Button => Some("profit_monitor.settings.buttons"),
            Self::GroupPlacement | Self::HeaderPlacement => Some("profit_monitor.settings.also"),
        }
    }

    /// Status alone can fill a group caption. The heading needs a trading or AutoDetect
    /// control before it can also show the status dot, and never offers restart.
    fn muted(self, prefs: MonitorPrefs) -> bool {
        let slots = run_slots(prefs);
        match self {
            Self::GroupPlacement => !prefs.group_sections || !slots.any(),
            Self::HeaderPlacement => !slots.has_heading_controls(),
            _ => false,
        }
    }
}

impl Sections {
    /// Keep a section at its full height, even if the viewport can only show part of it.
    fn section(&self, rows: &'static [PrefRow], first: bool, cx: &App) -> Div {
        let lines = rows
            .chunk_by(|a, b| a.kind.caption().is_some() && a.kind.caption() == b.kind.caption());
        v_flex()
            .w_full()
            .flex_none()
            .when(!first, |section| {
                section
                    .mt(design::ui_px(cx, 7.0))
                    .border_t_1()
                    .border_color(rgb(self.palette.border))
                    .pt(design::ui_px(cx, 10.0))
            })
            .child(
                div()
                    .debug_selector(|| rows[0].section.into())
                    .text_size(design::t_caption(cx))
                    .line_height(design::ui_px(cx, 16.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(self.palette.text_muted))
                    .mb(design::ui_px(cx, 3.0))
                    .child(t!(rows[0].section).to_string()),
            )
            .children(lines.map(|line| match line[0].kind.caption() {
                Some(caption) => self.chips(caption, line, cx).into_any_element(),
                None => self.switch(&line[0], cx).into_any_element(),
            }))
    }

    /// MoonToggle handles its own mouse-down. Both paths propose the inverse of the same
    /// rendered value, so even a repeated delivery is a no-op in `write_pref`.
    fn switch(&self, row: &'static PrefRow, cx: &App) -> Stateful<Div> {
        let id = row.id;
        let checked = (row.read)(&self.prefs);
        let label_view = self.view.clone();
        let toggle_view = self.view.clone();
        h_flex()
            .id(id)
            .w_full()
            .min_h(design::ui_px(cx, 28.0))
            .py(design::ui_px(cx, 4.0))
            .gap(design::ui_px(cx, LABEL_GAP))
            .rounded(design::ui_px(cx, 4.0))
            .cursor_pointer()
            .hover(|style| style.bg(rgb(self.palette.table_hover)))
            .tooltip(text_tooltip(t!(row.tooltip).to_string()))
            .on_click(move |_, _, app| {
                label_view.update(app, |view, cx| view.write_pref(row, !checked, cx));
            })
            .child(
                div()
                    .debug_selector(|| format!("profit-monitor-pref-{id}:label"))
                    .flex_1()
                    .min_w_0()
                    .child(t!(row.label).to_string()),
            )
            .child(
                MoonToggle::new(format!("profit-monitor-pref-{id}"))
                    .size(MoonToggleSize::Custom {
                        track_width: TRACK_WIDTH,
                        track_height: 16.0,
                        thumb_size: 12.0,
                        font_size: design::body_font_base(cx, 0.0),
                        line_height: design::body_font_base(cx, 6.0),
                        gap: 0.0,
                    })
                    .checked(checked)
                    .on_change(move |value, _, app| {
                        toggle_view.update(app, |view, cx| view.write_pref(row, *value, cx));
                    }),
            )
    }

    /// Columns and placements share a line with their caption when space allows.
    fn chips(&self, caption: &'static str, rows: &'static [PrefRow], cx: &App) -> Div {
        let buttons = matches!(rows[0].kind, Kind::Button);
        let muted = rows.iter().all(|row| row.kind.muted(self.prefs));
        h_flex()
            .w_full()
            .min_h(design::ui_px(cx, 28.0))
            .flex_wrap()
            .gap_x(design::ui_px(cx, LABEL_GAP))
            .gap_y(design::ui_px(cx, 4.0))
            .when(buttons, |line| {
                line.pt(design::ui_px(cx, 4.0)).pb(design::ui_px(cx, 8.0))
            })
            .child(
                div()
                    .debug_selector(|| {
                        if muted {
                            format!("{caption}:muted")
                        } else {
                            caption.into()
                        }
                    })
                    .flex_none()
                    .when(muted, |label| {
                        label.text_color(rgb(self.palette.text_muted))
                    })
                    .child(t!(caption).to_string()),
            )
            .child(
                h_flex()
                    .ml_auto()
                    .max_w_full()
                    .flex_wrap()
                    .justify_end()
                    .gap(design::ui_px(cx, 6.0))
                    .when(buttons, |chips| chips.w_full())
                    .children(rows.iter().map(|row| self.chip(row, cx))),
            )
    }

    /// Run buttons share the remaining space on each line. Other chips stay at their natural
    /// width, and even muted placements retain their selection and click target.
    fn chip(&self, row: &'static PrefRow, cx: &App) -> Div {
        let fill = matches!(row.kind, Kind::Button);
        let selected = (row.read)(&self.prefs);
        let muted = row.kind.muted(self.prefs);
        let variant = if selected {
            MoonButtonVariant::Neutral
        } else {
            MoonButtonVariant::Panel
        };
        let mut label = MoonButtonSegment::new(t!(row.label).to_string())
            .mono(false)
            .weight(500.0);
        if muted {
            label = label.color(if selected {
                self.palette.text_soft
            } else {
                self.palette.text_muted
            });
        }
        let view = self.view.clone();
        div()
            .debug_selector(|| {
                let state = if muted { "muted" } else { "label" };
                format!("profit-monitor-pref-{}:{state}", row.id)
            })
            .when_else(fill, Div::flex_auto, Div::flex_none)
            .whitespace_nowrap()
            .child(
                MoonButton::new(row.id)
                    .when(fill, MoonButton::full_width)
                    .variant(variant)
                    .selected(selected)
                    .size(MoonButtonSize::Custom {
                        // Custom buttons add the font delta to their height as well as their text.
                        height: design::body_font_base(cx, 8.0),
                        radius: 4.0,
                        font_size: design::body_font_base(cx, -2.0),
                        line_height: design::body_font_base(cx, 2.0),
                        gap: 0.0,
                    })
                    .padding_x(8.0)
                    .segment(label)
                    .tooltip(t!(row.tooltip).to_string())
                    .on_click(move |_, _, app| {
                        view.update(app, |this, cx| this.write_pref(row, !selected, cx));
                    }),
            )
    }
}
