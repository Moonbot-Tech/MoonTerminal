//! The gear is a separate view so the dock toolbar and detached host share the same popup.

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    MoonButton, MoonButtonIconSlot, MoonCheckbox, MoonPalette, MoonPopover, MoonPopoverPlacement,
    h_flex, v_flex,
};
use rust_i18n::t;

use super::venues::{Availability, Chooser, Edit, VenueRow, after_midpoint};
use super::{VenueKey, view};
use crate::design;
use crate::panels::common::{
    popup_close_button, popup_gear_trigger_dense, popup_title, text_tooltip,
};

/// The grip is pointer-only. The adjacent buttons offer the same moves to the keyboard.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Stop {
    Tick(VenueKey),
    Move(VenueKey, isize),
    Reset,
    Close,
}

/// Presentation state stays in the hosting window. Only Edit events touch the preference.
pub(super) struct Menu {
    pub list: Chooser,
    pub failed: bool,
    pub pair: String,
    pub size: Option<f64>,
    gear: FocusHandle,
    focus: FocusHandle,
    scroll: ScrollHandle,
    active: Stop,
    keyboard: bool,
    keys: Option<Subscription>,
}

impl EventEmitter<Edit> for Menu {}

#[cfg(test)]
mod tests;

/// A drag is local to the list it started in, even with multiple groups open.
#[derive(Clone)]
struct Drag {
    owner: EntityId,
    key: VenueKey,
    label: String,
    detail: String,
    checked: bool,
}

impl Render for Drag {
    /// Keep the tick and both parts of the identification on the floating copy.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        h_flex()
            .w(px(250.))
            .p(px(4.))
            .gap(px(6.))
            .bg(rgb(p.panel))
            .child(MoonCheckbox::new("book-drag-check").checked(self.checked))
            .child(labels(
                &self.label,
                &self.detail,
                Availability::Available,
                200.,
                cx,
            ))
    }
}

/// Short captions share a baseline. Long explanations can wrap below the venue name.
fn labels(label: &str, detail: &str, state: Availability, room: f32, cx: &App) -> Div {
    let p = MoonPalette::active(cx);
    let muted = !matches!(
        state,
        Availability::Available | Availability::Offline | Availability::Unknown
    );
    let names = !muted && state != Availability::Offline;
    let needed = design::ui_text_width_zoomed(cx, label, design::BODY_TEXT - 3., 400., false)
        + design::ui_text_width_zoomed(cx, detail, design::BODY_TEXT - 4., 400., names);
    let stack = needed + 8. > room;
    let line = if stack { v_flex() } else { h_flex() };
    line.flex_1()
        .min_w_0()
        .overflow_hidden()
        .text_size(design::t_body_step_px(cx, -3.))
        .line_height(px(15.))
        .child(
            div()
                .max_w_full()
                .pr(px(6.))
                .text_color(rgb(if muted { p.text_muted } else { p.text }))
                .child(label.to_owned()),
        )
        .child(
            div()
                .min_w_0()
                .text_right()
                .when(stack, |hint| hint.w_full())
                .when(!stack, |hint| hint.flex_1())
                .debug_selector(|| "book-venue-hint".into())
                .text_size(design::t_body_step_px(cx, -4.))
                .when(names, |hint| hint.font_family(design::mono()).truncate())
                .text_color(rgb(if state == Availability::Offline {
                    design::danger_color(p)
                } else {
                    p.text_muted
                }))
                .child(detail.to_owned()),
        )
}

/// Resolve reasons at paint time, including disconnected cores in the original slot.
fn captions(row: &VenueRow) -> (String, String) {
    let label = moon_core::venue::caption::venue_label(&row.venue, &view::market_kind);
    let names = row
        .names
        .iter()
        .map(|n| crate::display_text::flatten_lines(n))
        .collect::<Vec<_>>()
        .join(", ");
    let hint = match row.availability {
        Availability::Available | Availability::Unknown => names,
        Availability::Offline => format!("{names} · {}", t!("exchange_books.offline")),
        Availability::Chart => t!("books.venues.chart").to_string(),
        Availability::Gone => t!("books.venues.gone").to_string(),
        Availability::Hidden => t!("books.venues.hidden").to_string(),
        Availability::Unlisted => t!("exchange_books.unlisted").to_string(),
        Availability::Excluded(reason) => view::reason_text(reason).to_string(),
    };
    (label, hint)
}

impl Menu {
    /// A closed chooser costs only its gear and holds no global keyboard subscription.
    pub fn new(cx: &App) -> Self {
        Self {
            list: Chooser::default(),
            failed: false,
            pair: String::new(),
            size: None,
            gear: cx.focus_handle().tab_stop(true),
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            active: Stop::Reset,
            keyboard: false,
            keys: None,
        }
    }

    /// The order is also the keyboard traversal order. Skip disabled endpoints.
    fn stops(&self) -> Vec<Stop> {
        let mut stops = vec![];
        for (i, row) in self.list.rows.iter().enumerate() {
            stops.push(Stop::Tick(row.key.clone()));
            if i > 0 {
                stops.push(Stop::Move(row.key.clone(), -1));
            }
            if i + 1 < self.list.rows.len() {
                stops.push(Stop::Move(row.key.clone(), 1));
            }
        }
        stops.extend([Stop::Reset, Stop::Close]);
        stops
    }

    /// Programmatic opens and pointer opens both focus the first tick after MoonUI takes focus.
    pub fn open(&mut self, keyboard: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.keys.is_some() {
            return;
        }
        self.keyboard = keyboard;
        self.active = self.stops().remove(0);
        self.scroll.set_offset(point(px(0.), px(0.)));
        let owner = window.window_handle();
        let weak = cx.weak_entity();
        self.keys = Some(cx.intercept_keystrokes(move |ev, window, cx| {
            if window.window_handle() == owner {
                let _ = weak.update(cx, |this, cx| this.key(&ev.keystroke, window, cx));
            }
        }));
        let weak = cx.weak_entity();
        window.on_next_frame(move |window, cx| {
            let _ = weak.update(cx, |this, cx| {
                if this.keys.is_some() {
                    this.focus.focus(window, cx);
                }
            });
        });
        cx.notify();
    }

    /// Outside clicks keep their destination. Escape and explicit close return to the gear.
    pub fn close(&mut self, restore: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.keys.is_none() {
            return;
        }
        self.keys = None;
        if restore {
            self.gear.focus(window, cx);
        }
        cx.notify();
    }

    /// Consume Tab before the application's root navigation moves into the underlying panel.
    fn key(&mut self, key: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        self.keyboard = true;
        match key.key.as_str() {
            "escape" => self.close(true, window, cx),
            "tab" => {
                let stops = self.stops();
                let i = stops
                    .iter()
                    .position(|s| s == &self.active)
                    .unwrap_or_default();
                let step = if key.modifiers.shift {
                    stops.len() - 1
                } else {
                    1
                };
                self.active = stops[(i + step) % stops.len()].clone();
                self.focus.focus(window, cx);
                self.reveal();
                cx.notify();
            }
            "space" | "enter" => match self.active.clone() {
                Stop::Tick(key) => cx.emit(Edit::Toggle(key)),
                Stop::Move(key, d) => cx.emit(Edit::Step(key, d)),
                Stop::Reset => cx.emit(Edit::Reset),
                Stop::Close => self.close(true, window, cx),
            },
            _ => return,
        }
        cx.stop_propagation();
        window.prevent_default();
    }

    /// Follow the moved row, falling back to its tick when its arrow is now disabled.
    pub fn reveal(&mut self) {
        if let Stop::Tick(key) | Stop::Move(key, _) = &self.active
            && let Some(i) = self.list.rows.iter().position(|r| r.key == *key)
        {
            self.scroll.scroll_to_item(i);
            if !self.stops().contains(&self.active) {
                self.active = Stop::Tick(key.clone());
            }
        }
    }

    /// Move the single physical focus handle with the active control.
    fn stop(&self, stop: Stop, element: impl IntoElement, cx: &App) -> Stateful<Div> {
        let active = self.active == stop;
        let p = MoonPalette::active(cx);
        div()
            .id(SharedString::from(format!("book-stop-{stop:?}")))
            .border_1()
            .border_color(if active && self.keyboard {
                Hsla::from(rgb(p.accent))
            } else {
                transparent_black()
            })
            .when(active, |d| d.track_focus(&self.focus))
            .child(element)
    }

    /// Bind drag and button edits by key, never by a stale index into another group's list.
    fn row(&self, row: &VenueRow, index: usize, room: f32, cx: &Context<Self>) -> Stateful<Div> {
        let p = MoonPalette::active(cx);
        let id = cx.entity_id();
        let key = row.key.clone();
        let checked = !self.list.prefs.off.contains(&key);
        let (label, detail) = captions(row);
        let grip = div()
            .id(("book-grip", index))
            .cursor_grab()
            .text_color(rgb(p.text_muted))
            .tooltip(text_tooltip(t!("books.venues.drag").to_string()))
            .child("⋮⋮")
            .on_drag(
                Drag {
                    owner: id,
                    key: key.clone(),
                    label: label.clone(),
                    detail: detail.clone(),
                    checked,
                },
                |drag, _, _, app| app.new(|_| drag.clone()),
            );
        let tick = MoonCheckbox::new(format!("book-check-{index}"))
            .checked(checked)
            .on_change(cx.listener({
                let key = key.clone();
                move |this, _, _, cx| {
                    this.active = Stop::Tick(key.clone());
                    this.keyboard = false;
                    cx.emit(Edit::Toggle(key.clone()));
                }
            }));
        let target = key.clone();
        let mut line = h_flex()
            .id(("book-venue", index))
            .debug_selector(move || format!("book-venue-{index}"))
            .w_full()
            .min_h(px(26.))
            .py(px(2.))
            .flex_none()
            .items_center()
            .gap(px(4.))
            .hover(move |s| s.bg(rgb(p.head_row)))
            .drag_over::<Drag>(move |s, _, _, _| s.bg(rgb(p.panel_high)))
            .on_drop(cx.listener(move |this, drag: &Drag, window, cx| {
                if drag.owner != id || drag.key == target {
                    return;
                }
                let Some(bounds) = this.scroll.bounds_for_item(index) else {
                    return;
                };
                let after = after_midpoint(
                    f32::from(bounds.top() + this.scroll.offset().y),
                    f32::from(bounds.size.height),
                    f32::from(window.mouse_position().y),
                );
                this.active = Stop::Tick(drag.key.clone());
                this.keyboard = false;
                cx.emit(Edit::Drop(drag.key.clone(), target.clone(), after));
                cx.stop_propagation();
            }))
            .child(grip)
            .child(self.stop(Stop::Tick(key.clone()), tick, cx))
            .child(
                h_flex()
                    .id(("book-caption", index))
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .tooltip(text_tooltip(format!("{label}\n{detail}")))
                    .child(labels(&label, &detail, row.availability, room, cx))
                    .on_click(cx.listener({
                        let key = key.clone();
                        move |this, _, _, cx| {
                            this.active = Stop::Tick(key.clone());
                            this.keyboard = false;
                            cx.emit(Edit::Toggle(key.clone()));
                        }
                    })),
            );
        for (delta, icon, tip, disabled) in [
            (
                -1,
                "icons/chevron-up.svg",
                t!("books.venues.up"),
                index == 0,
            ),
            (
                1,
                "icons/chevron-down.svg",
                t!("books.venues.down"),
                index + 1 == self.list.rows.len(),
            ),
        ] {
            let stop = Stop::Move(key.clone(), delta);
            let k = key.clone();
            let button = MoonButton::new(SharedString::from(format!("book-step-{index}-{delta}")))
                .xsmall()
                .ghost()
                .tab_stop(false)
                .disabled(disabled)
                .tooltip(tip.to_string())
                .leading_icon(MoonButtonIconSlot::new(icon))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.active = Stop::Move(k.clone(), delta);
                    this.keyboard = false;
                    cx.emit(Edit::Step(k.clone(), delta));
                }))
                .render();
            line = line.child(self.stop(stop, button, cx));
        }
        line
    }
}

impl Render for Menu {
    /// Measure translated captions, clamp to the window and keep the footer outside the scroll.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.keys.is_some();
        let p = MoonPalette::active(cx);
        let mut tip = t!("books.venues.gear").to_string();
        if !self.pair.is_empty() {
            let amount = t!("exchange_books.order", size = view::order_size(self.size));
            tip.push_str(&format!(" · {} · {amount}", self.pair));
        }
        let trigger = div()
            .id("book-gear-focus")
            .debug_selector(|| "book-gear".into())
            .track_focus(&self.gear)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.open(true, window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(popup_gear_trigger_dense("book-gear", tip, open));
        let menu = cx.weak_entity();
        let popover = MoonPopover::new("book-venues")
            .placement(MoonPopoverPlacement::BottomEnd)
            .open(open)
            .close_on_content_click(false)
            .trigger(trigger)
            .on_open_change(move |open, window, cx| {
                let _ = menu.update(cx, |this, cx| {
                    if open {
                        this.open(false, window, cx)
                    } else {
                        this.close(false, window, cx)
                    }
                });
            });
        if !open {
            return popover;
        }
        let count = self
            .list
            .count()
            .map(|(n, m)| t!("books.venues.shown", n = n, m = m).to_string());
        let viewport = window.viewport_size();
        let measure = |s: &str| {
            design::ui_text_width_zoomed(cx, s, design::BODY_TEXT - 2., 400., false).ceil()
        };
        let width = self
            .list
            .rows
            .iter()
            .map(|row| {
                let (label, hint) = captions(row);
                measure(&label) + measure(&hint) + 148.
            })
            .fold(
                measure(&t!("books.venues.reset")) + count.as_deref().map_or(0., measure) + 64.,
                f32::max,
            )
            .clamp(200., 360.)
            .min(f32::from(viewport.width) - 12.);
        let height = (f32::from(viewport.height) - 154.).clamp(42., 420.);
        let list = v_flex()
            .id("book-venue-list")
            .w_full()
            .border_1()
            .border_color(rgb(p.border))
            .rounded(px(4.))
            .py(px(3.))
            .max_h(px(height))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children(
                self.list
                    .rows
                    .iter()
                    .enumerate()
                    .map(|(i, r)| self.row(r, i, width - 126., cx)),
            );
        let close = popup_close_button(
            "book-venues-close",
            cx.listener(|this, _, window, cx| this.close(true, window, cx)),
        );
        let reset = MoonButton::new("book-venues-reset")
            .xsmall()
            .ghost()
            .label(t!("books.venues.reset").to_string())
            .on_click(cx.listener(|this, _, _, cx| {
                this.active = Stop::Reset;
                this.keyboard = false;
                cx.emit(Edit::Reset);
            }))
            .render();
        popover.width(width).content(
            v_flex()
                .id("book-chooser")
                .debug_selector(|| "book-chooser".into())
                .w_full()
                .gap(px(6.))
                .font_family(design::ui_font())
                .text_size(design::t_caption(cx))
                .text_color(rgb(p.text))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .child(popup_title(t!("books.venues.title").to_string(), p, cx))
                        .child(self.stop(Stop::Close, close, cx)),
                )
                .child(list)
                .when(self.failed, |menu| {
                    menu.child(
                        div()
                            .text_color(rgb(design::danger_color(p)))
                            .child(t!("books.venues.save_failed").to_string()),
                    )
                })
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(self.stop(Stop::Reset, reset, cx))
                        .when_some(count, |footer, text| {
                            footer.child(div().text_color(rgb(p.text_muted)).child(text))
                        }),
                ),
        )
    }
}
