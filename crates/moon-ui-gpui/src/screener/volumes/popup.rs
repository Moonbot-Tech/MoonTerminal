//! The button of the volume floors and the popup under it: a slider and a field per connected
//! exchange, and the lock that makes one number everybody's.
//!
//! Each tab has a view of its own, over the same numbers. The view is drawn from what it holds, never
//! from `Backend`, which the tab around it must not follow ([`VolumePopup::refresh`]).
//!
//! An edit goes: a tick passed by the slider, or a field left or left alone for a moment → the layout
//! in memory, whose dirty flag has the file written once in a while → [`VolumesChanged`]. The coin
//! table filters the rows it has on that. The Levels tab does not listen: its ranking is worth
//! seconds of work, and it looks at its settings once a second anyway, so a drag over the whole
//! slider asks for no more of them than there are seconds in it. The other tab is behind this one and
//! reads the numbers when it is back.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::config::layout::ScreenerVolumes;
use moon_core::venue::{Brand, CoreVenue};
use moon_ui::{
    MoonButton, MoonButtonIconSlot, MoonButtonSize, MoonButtonVariant, MoonDropdown, MoonInput,
    MoonInputEvent, MoonInputState, MoonPalette, MoonPopover, MoonSize, MoonSlider,
    MoonSliderEvent, MoonSliderState, h_flex, v_flex,
};
use rust_i18n::t;

use super::super::table::column_title;
use super::super::view::bar_is_captioned;
use super::{
    Spread, TICKS, Volumes, edit, exchange_of, floor_at, floor_text, parse_floor, place_of,
    tick_reached,
};
use crate::controls::{trigger_fit, venue_label, venue_section_label};
use crate::media::exchange_logos::exchange_logo;
use crate::panels::common::text_tooltip;
use crate::panels::{popup_close_button, popup_title};
use crate::{Backend, design};

/// Design-unit widths of the slider, of the field and of the name, all three as the font grows: the
/// numbers over the slider and the text beside it do.
const SLIDER_W: f32 = 280.0;
const FIELD_W: f32 = 74.0;
const NAME_W: f32 = 140.0;
/// Design-unit gap between the three.
const ROW_GAP: f32 = 12.0;
/// Design-unit height of a slider and of a mark on it.
const SLIDER_H: f32 = 18.0;
const MARK_H: f32 = 9.0;
/// How visible a mark is: enough to aim at, less than the thumb.
const MARK_OPACITY: f32 = 0.5;
/// Design-unit side of an exchange's logo.
const LOGO: f32 = 14.0;
/// Design-unit height of everything of the popup but its rows, and of its distance from the window's
/// edges and the button.
const AROUND_ROWS_H: f32 = 110.0;
/// The numbers that take the most room on the button: with a point, and rounded up to the next unit.
const WIDEST_FLOORS: [f64; 3] = [88.8e6, 888.0e6, 999_999_999.0];
/// Design-unit width of the popup's own edges and of its distance from the window's.
const AROUND_ROWS_W: f32 = 28.0;
/// Design-unit width the button is never narrower than.
const TRIGGER_MIN_W: f32 = 64.0;
/// From the last keystroke in a field to its number taking effect.
const TYPING_PAUSE: Duration = Duration::from_millis(700);
/// The longest text a field takes.
const FIELD_CHARS: usize = 16;

/// The numbers were edited in this view.
pub(in crate::screener) struct VolumesChanged;

/// The tab a view stands on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::screener) enum Home {
    Coins,
    Levels,
}

impl Home {
    /// The start of the view's element ids.
    fn id(self) -> &'static str {
        match self {
            Self::Coins => "screener-volumes",
            Self::Levels => "screener-level-volumes",
        }
    }

    /// What the button is called: the coin table's bar has room for the column's name only.
    fn title(self) -> String {
        match self {
            Self::Coins => column_title("vol24").to_string(),
            Self::Levels => format!("{}:", t!("screener.level.min_volume")),
        }
    }
}

/// What the button reads: its name, where there is room for it, and what the floors come to.
fn face(home: Home, titled: bool, spread: Spread) -> String {
    match titled {
        true => format!("{} {}", home.title(), spread.caption()),
        false => spread.caption(),
    }
}

/// The width of the button, in design units of its text: one for whatever it reads, or the popup
/// hanging from it and all that stands right of it would move with every number.
fn trigger_w(home: Home, titled: bool, cx: &App) -> f32 {
    let faces = WIDEST_FLOORS.map(|floor| face(home, titled, Spread::Differ(floor)));
    let size = MoonButtonSize::density(cx);
    trigger_fit::widest_design(cx, faces.iter().map(String::as_str), size, TRIGGER_MIN_W)
}

/// The width of the button, in pixels; `titled` for one with its name.
pub(in crate::screener) fn trigger_px(home: Home, titled: bool, cx: &App) -> f32 {
    trigger_w(home, titled, cx) * trigger_fit::design_scale(cx, MoonButtonSize::density(cx))
}

/// A line of the popup.
#[derive(Clone, Debug, PartialEq)]
struct Row {
    /// The exchange ([`exchange_of`]).
    exchange: String,
    label: SharedString,
    brand: Option<Brand>,
}

/// What an exchange's number is edited with.
struct Editor {
    slider: Entity<MoonSliderState>,
    field: Entity<MoonInputState>,
    /// The number the field was last written with, or that was last taken from it.
    written: f64,
    _heard: [Subscription; 2],
}

/// The button and its popup on one tab.
pub(in crate::screener) struct VolumePopup {
    backend: Entity<Backend>,
    home: Home,
    volumes: Volumes,
    /// The connected exchanges, by caption.
    rows: Vec<Row>,
    /// Whether the logos are rasterized: until then a row has its caption alone.
    logos_ready: bool,
    open: bool,
    /// By exchange; none while the popup is closed.
    editors: HashMap<String, Editor>,
    /// The field being typed in, and its pause.
    typed: Option<(String, Task<()>)>,
}

impl EventEmitter<VolumesChanged> for VolumePopup {}

impl VolumePopup {
    /// The view of the tab `home`, whose own number, while none was edited, is `untouched`.
    pub(in crate::screener) fn new(
        backend: Entity<Backend>,
        home: Home,
        untouched: f64,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Self {
        crate::shell::editor::gate::on_window_begin(
            &backend,
            window.window_handle(),
            cx,
            |this, _| {
                // show(false) saves a draft. Cancel the debounce and its source together.
                this.open = false;
                this.typed = None;
                this.editors.clear();
            },
        );
        let b = backend.read(cx);
        Self {
            volumes: Volumes::saved(&b.layout, untouched),
            rows: rows_of(b.session.core_venues().values()),
            backend,
            home,
            logos_ready: false,
            open: false,
            editors: HashMap::new(),
            typed: None,
        }
    }

    /// Read the numbers and the connected exchanges again. The tab calls it while it is on screen, in
    /// its turn, and when it comes back to it.
    pub(in crate::screener) fn refresh(&mut self, cx: &mut Context<Self>) {
        let b = self.backend.read(cx);
        let volumes = Volumes::saved(&b.layout, self.volumes.untouched);
        let rows = rows_of(b.session.core_venues().values());
        if volumes != self.volumes || rows != self.rows {
            self.volumes = volumes;
            self.rows = rows;
            cx.notify();
        }
    }

    /// Take another number as the tab's own.
    pub(in crate::screener) fn set_untouched(&mut self, untouched: f64, cx: &mut Context<Self>) {
        self.volumes.untouched = untouched;
        cx.notify();
    }

    /// The exchange logos are rasterized.
    pub(in crate::screener) fn logos_ready(&mut self, cx: &mut Context<Self>) {
        self.logos_ready = true;
        cx.notify();
    }

    /// Put the popup up or take it down. A number typed the moment before is taken with it.
    pub(in crate::screener) fn show(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.open == open {
            return;
        }
        self.open = open;
        if open {
            self.refresh(cx);
        } else {
            self.finish_typing(cx);
            self.editors.clear();
        }
        cx.notify();
    }

    /// Change the stored numbers and tell the tab.
    fn edit(&mut self, change: impl FnOnce(&mut ScreenerVolumes), cx: &mut Context<Self>) {
        let untouched = self.volumes.untouched;
        self.volumes = self.backend.update(cx, |b, _| {
            edit(&mut b.layout, untouched, change);
            b.layout_dirty = true;
            Volumes::saved(&b.layout, untouched)
        });
        cx.emit(VolumesChanged);
        cx.notify();
    }

    /// Give `exchange` the number `floor`, which the lock may make everybody's. The number it has is
    /// no edit.
    fn set_floor(&mut self, exchange: &str, floor: f64, cx: &mut Context<Self>) {
        if floor != self.volumes.floor(exchange) {
            self.edit(|v| v.set_floor(exchange, floor), cx);
        }
    }

    /// Take the number in the field of `exchange`, if there is one.
    fn take_typed(&mut self, exchange: &str, cx: &mut Context<Self>) {
        self.typed = None;
        let Some(editor) = self.editors.get_mut(exchange) else {
            return;
        };
        if let Some(floor) = parse_floor(&editor.field.read(cx).value()) {
            // The text stays as it is being typed.
            editor.written = floor;
            self.set_floor(exchange, floor, cx);
        }
    }

    /// Take the number being typed now, before anything done after it.
    fn finish_typing(&mut self, cx: &mut Context<Self>) {
        if let Some((exchange, _)) = self.typed.take() {
            self.take_typed(&exchange, cx);
        }
    }

    /// A field was typed in, or is done with.
    fn on_field(
        &mut self,
        exchange: &str,
        event: &MoonInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            MoonInputEvent::Change => {
                let of = exchange.to_string();
                let pause = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(TYPING_PAUSE).await;
                    let _ = this.update(cx, |this, cx| this.take_typed(&of, cx));
                });
                self.typed = Some((exchange.to_string(), pause));
            }
            MoonInputEvent::Blur | MoonInputEvent::PressEnter { .. } => {
                // Only a number still pending: the click that ends the typing may have moved a slider
                // by now, and the text here is older than that.
                self.finish_typing(cx);
                // In its one spelling, and instead of a text that is no number.
                let floor = self.volumes.floor(exchange);
                if let Some(editor) = self.editors.get_mut(exchange) {
                    editor.write(floor, window, cx);
                }
            }
            MoonInputEvent::Focus => {}
        }
    }

    /// The slider of `exchange` reports that it was moved to `place`. One at its last tick for a number
    /// past it reports a notch further too, as it does a click there: neither is an edit of that number.
    fn on_slider(
        &mut self,
        exchange: &str,
        place: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The number being typed is the older of the two edits.
        self.finish_typing(cx);
        let was = place_of(self.volumes.floor(exchange));
        let reached = tick_reached(was, place);
        // The component leaves the thumb under the pointer.
        if let Some(editor) = self.editors.get(exchange) {
            let place = reached.unwrap_or(was);
            editor
                .slider
                .update(cx, |slider, cx| slider.set_value(place, window, cx));
        }
        if let Some(tick) = reached {
            self.set_floor(exchange, floor_at(tick), cx);
        }
    }

    /// Bring what the numbers are edited with to the exchanges and the numbers there are now.
    fn fit_editors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for row in &self.rows {
            let floor = self.volumes.floor(&row.exchange);
            let editor = self
                .editors
                .entry(row.exchange.clone())
                .or_insert_with(|| Editor::new(row.exchange.clone(), floor, window, cx));
            if editor.written != floor {
                editor.write(floor, window, cx);
            }
            let place = place_of(floor);
            // The slider keeps a number of its own precision.
            if (editor.slider.read(cx).value().end() - place).abs() > 1e-3 {
                editor
                    .slider
                    .update(cx, |slider, cx| slider.set_value(place, window, cx));
            }
        }
    }

    /// The button: the number all the connected exchanges have, or the least of theirs and that they
    /// differ; the tooltip has them by name.
    fn trigger(&self, titled: bool, cx: &App) -> impl IntoElement + use<> {
        let spread = spread_of(&self.rows, &self.volumes);
        let title = t!("screener.volumes.title");
        let tip = match spread {
            Spread::Same(floor) => format!("{title}: {}", floor_text(floor)),
            Spread::Differ(_) => std::iter::once(title.to_string())
                .chain(self.rows.iter().map(|row| {
                    let floor = self.volumes.floor(&row.exchange);
                    format!("{}: {}", row.label, floor_text(floor))
                }))
                .collect::<Vec<_>>()
                .join("\n"),
        };
        // Measured and lettered as the menus beside it are.
        let (text, size) = (face(self.home, titled, spread), MoonButtonSize::density(cx));
        let width = trigger_w(self.home, titled, cx);
        let (label, width) = MoonDropdown::fitted_trigger_label(cx, &text, size, width, width);
        div()
            .id(SharedString::from(format!("{}-tip", self.home.id())))
            .flex_none()
            .tooltip(text_tooltip(tip))
            .child(
                MoonButton::new(SharedString::from(format!("{}-button", self.home.id())))
                    .label(label)
                    .variant(MoonButtonVariant::Soft)
                    .size(size)
                    .mono(true)
                    .width(width)
                    .selected(self.open)
                    .render(),
            )
    }

    /// The popup's body: its title row, the numbers of the slider's ticks, then the exchanges.
    fn content(&self, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        let id = self.home.id();
        let body = v_flex()
            .id(SharedString::from(format!("{id}-popup")))
            .w_full()
            .font_family(design::ui_font())
            .text_size(design::t_body(cx))
            .gap(design::ui_px(cx, 6.0))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(design::ui_px(cx, 4.0))
                    .child(popup_title(t!("screener.volumes.title"), p, cx))
                    .children(self.lock(cx))
                    .child(popup_close_button(
                        SharedString::from(format!("{id}-close")),
                        cx.listener(|this, _, _, cx| this.show(false, cx)),
                    )),
            );
        if self.rows.is_empty() {
            return body
                .child(
                    div()
                        .text_color(rgb(p.text_muted))
                        .child(t!("screener.open.no_exchanges").to_string()),
                )
                .into_any_element();
        }
        body.child(line(div(), scale(p, cx), div(), cx))
            .child(Rows {
                id: SharedString::from(format!("{id}-rows")),
                rows: self
                    .rows
                    .iter()
                    .filter_map(|row| Some(self.row(row, p, cx)?.into_any_element()))
                    .collect(),
            })
            .into_any_element()
    }

    /// The lock; none over a single exchange, where it would do nothing, unless it was left open.
    fn lock(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let unlocked = self.volumes.unlocked();
        if self.rows.len() < 2 && !unlocked {
            return None;
        }
        let shared = self.volumes.shared.as_ref();
        let (icon, tip) = match shared.filter(|_| unlocked) {
            Some(shared) => {
                let floor = floor_text(shared.floor_when_locked());
                (
                    "icons/lock-open.svg",
                    t!("screener.volumes.unlocked_tip", vol = floor),
                )
            }
            None => ("icons/lock.svg", t!("screener.volumes.locked_tip")),
        };
        let button = MoonButton::new(SharedString::from(format!("{}-lock", self.home.id())))
            .leading_icon(MoonButtonIconSlot::new(icon))
            .tooltip(tip.to_string())
            .size(MoonSize::Xs)
            .variant(match unlocked {
                true => MoonButtonVariant::Ghost,
                false => MoonButtonVariant::Blue,
            })
            .selected(!unlocked)
            .on_click(cx.listener(move |this, _, _, cx| {
                // The number being typed is the last one set.
                this.finish_typing(cx);
                this.edit(|v| v.set_unlocked(!unlocked), cx);
            }))
            .render();
        Some(button)
    }

    /// An exchange: its logo and name, the slider over its marks, the field.
    fn row(&self, row: &Row, p: MoonPalette, cx: &App) -> Option<impl IntoElement + use<>> {
        let editor = self.editors.get(&row.exchange)?;
        let id = format!("{}-{}", self.home.id(), row.exchange);
        let logo = self
            .logos_ready
            .then_some(row.brand)
            .flatten()
            .and_then(exchange_logo);
        let name = h_flex()
            .items_center()
            .gap(design::ui_px(cx, 6.0))
            .child(
                div()
                    .flex_none()
                    .size(design::ui_px(cx, LOGO))
                    .when_some(logo, |cell, logo| cell.child(img(logo).size_full())),
            )
            .child(
                div()
                    .id(SharedString::from(format!("{id}-name")))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .tooltip(text_tooltip(row.label.clone()))
                    .child(row.label.clone()),
            );
        let mark_h = design::ui_px(cx, MARK_H);
        let slider_h = design::ui_value(cx, SLIDER_H);
        let slider = div()
            .relative()
            .h(px(slider_h))
            .children((0..TICKS.len()).map(|tick| {
                div()
                    .absolute()
                    .left(tick_share(tick))
                    .top((px(slider_h) - mark_h) / 2.0)
                    .w(px(1.0))
                    .h(mark_h)
                    .bg(rgb(p.text_muted))
                    .opacity(MARK_OPACITY)
            }))
            .child(
                div().absolute().inset_0().child(
                    MoonSlider::new(&editor.slider)
                        .id(format!("{id}-slider"))
                        .height(slider_h),
                ),
            );
        let field = MoonInput::new(SharedString::from(format!("{id}-field")))
            .state(&editor.field)
            .size(design::INPUT_SIZE);
        Some(line(name, slider, field, cx))
    }
}

impl Editor {
    /// Editors standing at `floor`, heard by the popup.
    fn new(
        exchange: String,
        floor: f64,
        window: &mut Window,
        cx: &mut Context<VolumePopup>,
    ) -> Self {
        let slider = cx.new(|_| {
            MoonSliderState::new()
                .max((TICKS.len() - 1) as f32)
                .default_value(place_of(floor))
        });
        let field = cx.new(|cx| {
            let mut state = MoonInputState::new(window, cx)
                .placeholder("0")
                .validate(|text, _| may_be_floor(text));
            state.set_value(floor_text(floor), window, cx);
            state
        });
        let of = exchange.clone();
        let moved = cx.subscribe_in(&slider, window, move |this, _, event, window, cx| {
            // A drag and a notch of the wheel report every step they make.
            if let MoonSliderEvent::Change(place) = event {
                this.on_slider(&of, place.end(), window, cx);
            }
        });
        let typed = cx.subscribe_in(&field, window, move |this, _, event, window, cx| {
            this.on_field(&exchange, event, window, cx);
        });
        Self {
            slider,
            field,
            written: floor,
            _heard: [moved, typed],
        }
    }

    /// Put `floor` into the field.
    fn write(&mut self, floor: f64, window: &mut Window, cx: &mut App) {
        self.written = floor;
        self.field.update(cx, |field, cx| {
            field.set_value(floor_text(floor), window, cx);
        });
    }
}

impl Render for VolumePopup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let view = cx.entity();
        // The row of the Levels tab wraps; the bar of the coin table drops its captions instead.
        let titled = self.home == Home::Levels || bar_is_captioned(window, cx);
        // In a window too narrow for it the names yield, whole in their tooltips.
        let room = f32::from(window.viewport_size().width) - design::ui_value(cx, AROUND_ROWS_W);
        let width =
            design::font_w(cx, NAME_W + SLIDER_W + FIELD_W) + 2.0 * design::ui_value(cx, ROW_GAP);
        let popover = MoonPopover::new(SharedString::from(format!("{}-popover", self.home.id())))
            .content_width(width.min(room))
            .close_on_content_click(false)
            .open(self.open)
            .on_open_change(move |open, _window, app| {
                view.update(app, |this, cx| this.show(open, cx));
            })
            .trigger(self.trigger(titled, cx));
        if !self.open {
            return popover;
        }
        self.fit_editors(window, cx);
        popover.content(self.content(p, cx))
    }
}

/// The exchanges scrolled together where the window is too low for all of them: an element of its own
/// because only a draw knows how high the window is.
#[derive(IntoElement)]
struct Rows {
    id: SharedString,
    rows: Vec<AnyElement>,
}

impl RenderOnce for Rows {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let room = window.viewport_size().height - design::ui_px(cx, AROUND_ROWS_H);
        v_flex()
            .id(self.id)
            .w_full()
            .max_h(room.max(design::ui_px(cx, SLIDER_H)))
            .overflow_y_scroll()
            .gap(design::ui_px(cx, 4.0))
            .children(self.rows)
    }
}

/// A line of the popup in its three columns.
fn line(
    name: impl IntoElement,
    slider: impl IntoElement,
    field: impl IntoElement,
    cx: &App,
) -> Div {
    h_flex()
        .flex_none()
        .w_full()
        .items_center()
        .gap(design::ui_px(cx, ROW_GAP))
        .child(div().flex_1().min_w_0().child(name))
        .child(
            div()
                .flex_none()
                .w(design::font_w_px(cx, SLIDER_W))
                .child(slider),
        )
        .child(
            div()
                .flex_none()
                .w(design::font_w_px(cx, FIELD_W))
                .child(field),
        )
}

/// How far a tick is along the slider.
fn tick_share(tick: usize) -> DefiniteLength {
    relative(tick as f32 / (TICKS.len() - 1) as f32)
}

/// The numbers of the ticks, each over the middle of its mark.
fn scale(p: MoonPalette, cx: &App) -> impl IntoElement + use<> {
    let half = design::font_w_px(cx, SLIDER_W / (TICKS.len() - 1) as f32 / 2.0);
    div()
        .relative()
        .h(design::t_caption(cx) * 1.3)
        .text_size(design::t_caption(cx))
        .text_color(rgb(p.text_muted))
        .children(TICKS.into_iter().enumerate().map(|(tick, floor)| {
            div()
                .absolute()
                .left(tick_share(tick))
                .ml(-half)
                .w(half * 2.0)
                .flex()
                .justify_center()
                .whitespace_nowrap()
                .child(floor_text(floor))
        }))
}

/// Whether the characters of `text` are those of a number: the field takes no others.
fn may_be_floor(text: &str) -> bool {
    text.chars().count() <= FIELD_CHARS
        && text.to_lowercase().chars().all(|c| {
            c.is_ascii_digit() || matches!(c, '.' | ',' | ' ' | 'k' | 'm' | 'b' | 'к' | 'м' | 'б')
        })
}

/// The floors of the connected exchanges, `rows`.
fn spread_of(rows: &[Row], volumes: &Volumes) -> Spread {
    let floors = rows.iter().map(|row| volumes.floor(&row.exchange));
    Spread::of(floors, volumes.common())
}

/// The lines of the popup for the exchanges of the connected cores: one each however many cores are
/// on it, by caption, and one at the end for all those this build and their cores have no name for.
fn rows_of<'a>(venues: impl Iterator<Item = &'a CoreVenue>) -> Vec<Row> {
    let mut nameless = false;
    let mut named: BTreeMap<(String, String), Row> = BTreeMap::new();
    for venue in venues {
        if !venue.is_nameable() {
            nameless = true;
            continue;
        }
        let (label, key) = (venue_label(venue), exchange_of(Some(venue)));
        named
            .entry((label.clone(), key.clone()))
            .or_insert_with(|| Row {
                exchange: key,
                label: label.into(),
                brand: venue.brand(),
            });
    }
    let other = nameless.then(|| Row {
        exchange: exchange_of(None),
        label: venue_section_label(None).into(),
        brand: None,
    });
    named.into_values().chain(other).collect()
}

#[cfg(test)]
mod tests;
