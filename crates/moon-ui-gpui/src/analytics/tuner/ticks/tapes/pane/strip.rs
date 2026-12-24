//! The strip under a ticker's chart: the whole period at once, as the timeline of a video editor
//! shows a film. A quiet line of the price, the stretches whose prints are held (nothing was played
//! anywhere else), a notch for every trade, and a frame over what the chart shows, which is dragged,
//! drawn wider and narrower by its edges, and follows the chart whoever moves it.
//!
//! The frame is the chart's own interval and nothing else: it is asked of the view and never kept
//! here. An interval picked for some purpose would be another
//! field beside it.
//!
//! What stands still is built once per size, theme, language and content ([`Picture`]); a repaint of the page
//! only paints it, and the pointer over the strip repaints nothing until it enters or leaves a
//! notch.

pub(in super::super) mod geom;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::*;
use moon_core::market::trade_replay::Coverage;
use moon_ui::MoonPalette;

use super::super::inks::{MARK_W, Side};
use crate::design::{self, moon, moon_alpha};
use crate::trade_window::TradeWindowView;
use crate::trade_window::ticker::{Span, TickerEvent, readable_tf, span_ms};
pub(super) use geom::Mark;
use geom::{Axis, DateStep, Grip, NOTCH_W, Notch, date_step, grip_at, notch_at, price_line};

/// Heights at scale one: a lane of the strategies' trades, that of the real ones, the dates, and
/// the margin over and under the lanes.
const LANE_H: f32 = 16.0;
const QUIET_LANE_H: f32 = 11.0;
const DATES_H: f32 = 13.0;
const MARGIN_H: f32 = 3.0;

/// The column of the lanes' names, font-scaled px.
pub(in super::super) const NAMES_W: f32 = 64.0;

/// The width a date takes, font-scaled px.
const DATE_W: f32 = 44.0;

/// How pale the name of a lane whose trades are hidden is.
const HIDDEN_ALPHA: f32 = 0.4;

/// A press that moved less than this is a click, pixels.
const CLICK_SLOP: f32 = 3.0;

/// How many candles the price line is drawn from.
const LINE_BARS: i64 = 1000;

/// One lane of notches.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Lane {
    pub(super) side: Side,
    /// Its trades are off the chart and off the strip; the lane stays, pale.
    pub(super) is_hidden: bool,
}

impl Lane {
    /// The trades that were stand lower, under those that are tried.
    fn is_quiet(&self) -> bool {
        self.side == Side::Real
    }
}

/// What the strip shows.
#[derive(Clone)]
pub(super) struct Model {
    pub(super) period: Span,
    pub(super) held: Coverage,
    pub(super) lanes: Vec<Lane>,
    /// The trades by time.
    pub(super) marks: Vec<Mark>,
    /// The trade in focus ([`Mark::trade`]).
    pub(super) focus: Option<usize>,
    /// The words of some trades, for a tooltip.
    pub(super) words: Rc<dyn Fn(&[usize]) -> String>,
}

/// What the strip asks of its owner.
#[derive(Clone, Copy, Debug)]
pub(super) enum StripEvent {
    /// A trade was clicked ([`Mark::trade`]).
    Pick(usize),
    /// A piece of the period was dragged over while pieces are being marked.
    Mark(Span),
}

/// A press on the strip.
struct Press {
    /// How the frame was taken; `None` beside it.
    grip: Option<Grip>,
    at: Point<Pixels>,
    /// The interval it was taken at.
    from: Span,
    moved: bool,
    /// The moment a piece is being marked from, when the press marks one.
    mark: Option<i64>,
}

pub(super) struct Strip {
    chart: Entity<TradeWindowView>,
    model: Rc<Model>,
    /// The closes the price line is drawn through, and their timeframe.
    closes: Rc<(Vec<(i64, f32)>, i64)>,
    press: Option<Press>,
    /// The notch under the pointer.
    hovered: Option<usize>,
    look: Rc<Look>,
    /// Whether pieces are being marked, and the one that is.
    cut: (bool, Option<Span>),
    _follow: Subscription,
}

impl EventEmitter<StripEvent> for Strip {}

/// What the last paint left: where the strip is, and its picture.
#[derive(Default)]
struct Look {
    bounds: Cell<Bounds<Pixels>>,
    picture: RefCell<Option<(PictureKey, Rc<Picture>)>>,
}

/// Everything a picture depends on.
#[derive(Clone)]
struct PictureKey {
    bounds: Bounds<Pixels>,
    palette: MoonPalette,
    text: Pixels,
    /// The language of the lanes' names, which are shaped into the picture.
    locale: String,
    model: Rc<Model>,
    closes: Rc<(Vec<(i64, f32)>, i64)>,
}

impl PictureKey {
    fn is(&self, other: &Self) -> bool {
        self.bounds == other.bounds
            && self.palette == other.palette
            && self.text == other.text
            && self.locale == other.locale
            && Rc::ptr_eq(&self.model, &other.model)
            && Rc::ptr_eq(&self.closes, &other.closes)
    }
}

/// The still part of the strip, in window pixels.
struct Picture {
    axis: Axis,
    /// Where the lanes stand: the left edge of the period, and each lane's top and height.
    left: f32,
    lanes: Vec<(f32, f32)>,
    /// The lanes from top to bottom, which the frame spans.
    track: Bounds<Pixels>,
    notches: Vec<Notch>,
    quads: Vec<PaintQuad>,
    /// Over the price line.
    marks: Vec<PaintQuad>,
    line: Vec<Path<Pixels>>,
    line_color: Hsla,
    texts: Vec<(ShapedLine, Point<Pixels>, Pixels)>,
}

/// The heights of the lanes and what stands around them, scaled.
fn height(lanes: &[Lane], cx: &App) -> Pixels {
    let lanes: f32 = lanes.iter().map(lane_h).sum();
    design::ui_px(cx, lanes + MARGIN_H * 2.0 + DATES_H)
}

fn lane_h(lane: &Lane) -> f32 {
    if lane.is_quiet() {
        QUIET_LANE_H
    } else {
        LANE_H
    }
}

impl Picture {
    fn build(key: &PictureKey, window: &Window, cx: &App) -> Self {
        let (bounds, model, p) = (key.bounds, &*key.model, key.palette);
        let scale = f32::from(design::ui_px(cx, 1.0));
        let (top, right) = (f32::from(bounds.top()), f32::from(bounds.right()));
        let names_w = f32::from(design::font_w_px(cx, NAMES_W));
        let left = f32::from(bounds.left()) + names_w;
        let axis = Axis {
            period: model.period,
            width: (right - left).max(1.0),
        };
        let mut lanes = Vec::new();
        let mut y = top + MARGIN_H * scale;
        for lane in &model.lanes {
            let h = lane_h(lane) * scale;
            lanes.push((y, h));
            y += h;
        }
        let bottom = y + MARGIN_H * scale;
        let track = Bounds::from_corners(point(px(left), px(top)), point(px(right), px(bottom)));
        let rect = |x: f32, y: f32, w: f32, h: f32| {
            Bounds::new(point(px(left + x), px(y)), size(px(w), px(h)))
        };
        let mut quads = vec![fill(track, moon(p.table_body))];
        for (from, to) in axis.stretches(model.held.spans()) {
            quads.push(fill(
                rect(from, top, to - from, bottom - top),
                moon_alpha(p.accent, 0.22),
            ));
        }
        for &(y, h) in &lanes {
            let middle = rect(0.0, (y + h / 2.0).round(), axis.width, 1.0);
            quads.push(fill(middle, moon_alpha(p.text_muted, 0.18)));
        }
        let notches = axis.notches(&model.marks);
        let mut marks = Vec::new();
        for notch in &notches {
            let (y, h) = lanes[notch.lane];
            let (middle, half) = (y + h / 2.0, h / 2.0 - scale);
            let ink = moon(model.lanes[notch.lane].side.ink(p));
            if notch.up {
                marks.push(fill(rect(notch.x, middle - half, NOTCH_W, half), ink));
            }
            if notch.down {
                marks.push(fill(rect(notch.x, middle, NOTCH_W, half), ink));
            }
            if model
                .focus
                .is_some_and(|focus| notch.marks.contains(&focus))
            {
                let around = rect(notch.x - 2.0, y, NOTCH_W + 4.0, h);
                marks.push(outline(around, moon(p.text), BorderStyle::Solid));
            }
        }
        let (closes, step_ms) = &*key.closes;
        let (low, tall) = (bottom - 2.0 * scale, bottom - top - 4.0 * scale);
        let line = price_line(axis, closes, *step_ms)
            .into_iter()
            .filter_map(|piece| {
                let mut path = PathBuilder::stroke(px(1.0));
                for (at, (x, height)) in piece.into_iter().enumerate() {
                    let to = point(px(left + x), px(low - height * tall));
                    if at == 0 {
                        path.move_to(to);
                    } else {
                        path.line_to(to);
                    }
                }
                path.build().ok()
            })
            .collect();
        let shape = |text: SharedString, color: Hsla| {
            let run = TextRun {
                len: text.len(),
                font: font(design::ui_font()),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            window
                .text_system()
                .shape_line(text, key.text, &[run], None)
        };
        let mut texts = Vec::new();
        for (lane, &(y, h)) in model.lanes.iter().zip(&lanes) {
            let alpha = if lane.is_hidden { HIDDEN_ALPHA } else { 1.0 };
            let mark_w = MARK_W * scale;
            let at = point(
                bounds.left() + design::ui_px(cx, 8.0),
                px(y + (h - mark_w) / 2.0),
            );
            let mark = Bounds::new(at, size(px(mark_w), px(mark_w)));
            let ink = moon_alpha(lane.side.ink(p), alpha);
            quads.push(fill(mark, ink).corner_radii(px(mark_w / 2.0)));
            let line = shape(lane.side.name(), moon_alpha(p.text_soft, alpha));
            texts.push((line, point(mark.right() + px(4.0 * scale), px(y)), px(h)));
        }
        let zone = crate::chartdx::axes::display_zone();
        let of = |at_ms: i64| {
            jiff::Timestamp::from_millisecond(at_ms)
                .ok()
                .map(|at| at.to_zoned(zone.clone()))
        };
        let label_w = f32::from(design::font_w_px(cx, DATE_W));
        let (step, form) = match date_step(axis, label_w) {
            DateStep::Hours(hours) => (jiff::Span::new().hours(hours), "%H:%M"),
            DateStep::Days(days) => (jiff::Span::new().days(days), "%d.%m"),
        };
        // Days are stepped by the calendar: one after a change of the clocks starts at midnight too.
        let first = of(model.period.0).and_then(|at| at.start_of_day().ok());
        let dates = std::iter::successors(first, |at| at.checked_add(step).ok())
            .map(|at| (at.timestamp().as_millisecond(), at))
            .skip_while(|(at_ms, _)| *at_ms < model.period.0)
            // A label that would run over the end is left out.
            .take_while(|(at_ms, _)| axis.x(*at_ms) + label_w <= axis.width);
        for (at_ms, at) in dates {
            let text = at.strftime(form).to_string();
            let x = (left + axis.x(at_ms)).round();
            quads.push(fill(
                rect(x - left, bottom, 1.0, 3.0 * scale),
                moon_alpha(p.text_muted, 0.5),
            ));
            let line = shape(text.into(), moon(p.text_muted));
            let at = point(px(x + 3.0 * scale), px(bottom));
            texts.push((line, at, design::ui_px(cx, DATES_H)));
        }
        Self {
            axis,
            left,
            lanes,
            track,
            notches,
            quads,
            marks,
            line,
            line_color: moon_alpha(p.text_muted, 0.7),
            texts,
        }
    }

    /// The frame over an interval, in window pixels.
    fn frame(&self, shown: Span) -> Bounds<Pixels> {
        let (from, to) = self.axis.frame(shown);
        Bounds::from_corners(
            point(px(self.left + from), self.track.top()),
            point(px(self.left + to), self.track.bottom()),
        )
    }

    /// The notch under the pointer.
    fn notch_at(&self, at: Point<Pixels>) -> Option<usize> {
        let (x, y) = (f32::from(at.x) - self.left, f32::from(at.y));
        let lane = (self.lanes.iter()).position(|&(top, h)| (top..top + h).contains(&y))?;
        notch_at(&self.notches, lane, x)
    }

    fn paint(
        &self,
        shown: Option<Span>,
        cut: Option<Span>,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut App,
    ) {
        for quad in &self.quads {
            window.paint_quad(quad.clone());
        }
        for path in &self.line {
            window.paint_path(path.clone(), self.line_color);
        }
        for quad in &self.marks {
            window.paint_quad(quad.clone());
        }
        if let Some((from, to)) = cut {
            // Minutes of a month are no pixel at all: what is marked is seen all the same.
            let left = self.axis.x(from).clamp(0.0, self.axis.width);
            let right = (self.axis.x(to))
                .clamp(left, self.axis.width)
                .max(left + 3.0);
            let at = Bounds::from_corners(
                point(px(self.left + left), self.track.top()),
                point(px(self.left + right), self.track.bottom()),
            );
            window.paint_quad(fill(at, moon_alpha(p.text, 0.45)));
        }
        if let Some(shown) = shown {
            window.paint_quad(quad(
                self.frame(shown),
                px(2.0),
                moon_alpha(p.accent, 0.07),
                px(1.5),
                moon(p.accent),
                BorderStyle::Solid,
            ));
        }
        for (line, at, height) in &self.texts {
            if let Err(error) = line.paint(*at, *height, TextAlign::Left, None, window, cx) {
                log::debug!("backtest strip: a caption was not painted: {error}");
            }
        }
    }
}

impl Strip {
    pub(super) fn new(
        chart: Entity<TradeWindowView>,
        model: Model,
        cx: &mut Context<Self>,
    ) -> Self {
        let follow = cx.subscribe(&chart, |this, chart, event: &TickerEvent, cx| match event {
            TickerEvent::Shown => cx.notify(),
            TickerEvent::Candles => {
                this.read_closes(&chart, cx);
                cx.notify();
            }
        });
        let mut this = Self {
            chart: chart.clone(),
            model: Rc::new(model),
            closes: Default::default(),
            press: None,
            hovered: None,
            look: Default::default(),
            cut: (false, None),
            _follow: follow,
        };
        this.read_closes(&chart, cx);
        this
    }

    /// Show something else.
    pub(super) fn set_model(&mut self, model: Model, cx: &mut Context<Self>) {
        self.model = Rc::new(model);
        self.hovered = None;
        cx.notify();
    }

    /// Tell the strip whether pieces are being marked, and which one is.
    pub(super) fn set_cut(&mut self, on: bool, span: Option<Span>, cx: &mut Context<Self>) {
        if self.cut != (on, span) {
            self.cut = (on, span);
            cx.notify();
        }
    }

    /// Take the price line off the candles of the period.
    fn read_closes(&mut self, chart: &Entity<TradeWindowView>, cx: &App) {
        let Some(candles) = chart.read(cx).ticker_candles() else {
            return;
        };
        let tf_ms = readable_tf(span_ms(self.model.period), LINE_BARS);
        let closes = (candles.at(tf_ms).iter())
            .map(|row| (row.t_open_ms as i64 + tf_ms / 2, row.close))
            .collect();
        self.closes = Rc::new((closes, tf_ms));
    }

    fn picture(&self) -> Option<Rc<Picture>> {
        let picture = self.look.picture.borrow();
        picture.as_ref().map(|(_, picture)| picture.clone())
    }

    fn pressed(&mut self, ev: &MouseDownEvent, cx: &App) {
        let (Some(picture), Some(shown)) = (self.picture(), self.shown(cx)) else {
            return;
        };
        let x = f32::from(ev.position.x) - picture.left;
        if x < 0.0 {
            return;
        }
        let grip = grip_at(picture.axis.frame(shown), x);
        self.press = Some(Press {
            grip,
            at: ev.position,
            from: shown,
            moved: false,
            // The frame goes on moving the chart while pieces are marked.
            mark: (self.cut.0 && grip.is_none()).then(|| picture.axis.at(x)),
        });
    }

    /// The pointer moved with the button down, wherever it is by now.
    fn dragged(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        if ev.pressed_button != Some(MouseButton::Left) {
            // The release went to another window.
            self.press = None;
            return;
        }
        let Some(picture) = self.picture() else {
            return;
        };
        let Some(press) = &mut self.press else {
            return;
        };
        let dx = f32::from(ev.position.x - press.at.x);
        press.moved |= dx.abs() >= CLICK_SLOP;
        if let (true, Some(mark)) = (press.moved, press.mark) {
            let at = picture.axis.at(f32::from(ev.position.x) - picture.left);
            cx.emit(StripEvent::Mark((mark.min(at), mark.max(at))));
            return;
        }
        let (true, Some(grip)) = (press.moved, press.grip) else {
            return;
        };
        let to = picture.axis.dragged(grip, press.from, dx);
        self.show(to, false, cx);
    }

    /// The interval on the chart.
    fn shown(&self, cx: &App) -> Option<Span> {
        self.chart.read(cx).ticker_shown()
    }

    /// Move the chart, which tells the strip it has moved.
    fn show(&mut self, to: Span, refit: bool, cx: &mut Context<Self>) {
        self.chart
            .update(cx, |chart, cx| chart.move_to(to, refit, cx));
    }

    fn released(&mut self, ev: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some(press) = self.press.take() else {
            return;
        };
        let Some(picture) = self.picture().filter(|_| !press.moved) else {
            return;
        };
        if let Some(notch) = picture.notch_at(ev.position) {
            let marks = &picture.notches[notch].marks;
            // A notch of several trades gives them one by one.
            let known = (self.model.focus)
                .and_then(|focus| marks.iter().position(|&mark| mark == focus))
                .map_or(0, |at| (at + 1) % marks.len());
            cx.emit(StripEvent::Pick(marks[known]));
        } else if press.grip.is_none() {
            let at_ms = picture.axis.at(f32::from(ev.position.x) - picture.left);
            self.show(picture.axis.centred(press.from, at_ms), true, cx);
        }
    }

    fn pointed(&mut self, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let over = at
            .filter(|_| self.press.is_none())
            .and_then(|at| self.picture()?.notch_at(at));
        if self.hovered != over {
            self.hovered = over;
            cx.notify();
        }
    }

    /// The words of the notch under the pointer, over the notch.
    fn tip(&self) -> Option<AnyElement> {
        let picture = self.picture()?;
        let notch = picture.notches.get(self.hovered?)?;
        let origin = self.look.bounds.get().origin;
        let (top, h) = picture.lanes[notch.lane];
        let words = (self.model.words)(&notch.marks);
        Some(
            div()
                .id(("an-tapes-notch", notch.marks[0]))
                .absolute()
                .left(px(picture.left + notch.x - 2.0) - origin.x)
                .top(px(top) - origin.y)
                .w(px(NOTCH_W + 4.0))
                .h(px(h))
                .cursor_pointer()
                .tooltip(crate::panels::common::text_tooltip(words))
                .into_any_element(),
        )
    }
}

impl Render for Strip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::diag::bump(&crate::diag::BACKTEST_STRIP_RENDER);
        let p = MoonPalette::active(cx);
        let (look, weak, shown) = (self.look.clone(), cx.entity().downgrade(), self.shown(cx));
        let (model, closes) = (self.model.clone(), self.closes.clone());
        let held = self.press.as_ref().and_then(|press| press.grip);
        let cut = self.cut.1;
        let still = canvas(
            move |bounds, window, cx| {
                look.bounds.set(bounds);
                let key = PictureKey {
                    bounds,
                    palette: p,
                    text: design::t_caption(cx),
                    locale: rust_i18n::locale().to_string(),
                    model,
                    closes,
                };
                let mut kept = look.picture.borrow_mut();
                let picture = match &*kept {
                    Some((known, picture)) if known.is(&key) => picture.clone(),
                    _ => {
                        crate::diag::bump(&crate::diag::BACKTEST_STRIP_PICTURE);
                        let picture = Rc::new(Picture::build(&key, window, cx));
                        *kept = Some((key, picture.clone()));
                        picture
                    }
                };
                let grips = shown.map(|shown| grips(&picture, shown, window));
                (picture, grips)
            },
            move |_, (picture, grips), window, cx| {
                picture.paint(shown, cut, p, window, cx);
                for (hitbox, style) in grips.iter().flatten() {
                    window.set_cursor_style(*style, hitbox);
                }
                if let Some(grip) = held {
                    window.set_window_cursor_style(cursor(grip, true));
                }
                // Outside the strip too: a drag goes on wherever the pointer is.
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let Some(strip) = weak.upgrade() else {
                        return;
                    };
                    if strip.read(cx).press.is_some() {
                        strip.update(cx, |this, cx| this.dragged(ev, cx));
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .size_full();
        div()
            .id("an-tapes-strip")
            .debug_selector(|| "an-tapes-strip".into())
            .relative()
            .w_full()
            .flex_none()
            .h(height(&self.model.lanes, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.pressed(ev, cx);
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseUpEvent, _, cx| {
                    this.released(ev, cx);
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseUpEvent, _, cx| {
                    if this.press.is_some() {
                        this.released(ev, cx);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                this.pointed(Some(ev.position), cx);
            }))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if !over {
                    this.pointed(None, cx);
                }
            }))
            .child(still)
            .children(self.tip())
    }
}

/// The pointer over a part of the frame, or holding it.
fn cursor(grip: Grip, held: bool) -> CursorStyle {
    match grip {
        Grip::Left | Grip::Right => CursorStyle::ResizeLeftRight,
        Grip::Body if held => CursorStyle::ClosedHand,
        Grip::Body => CursorStyle::OpenHand,
    }
}

/// The parts of the frame with the pointer each is shown by, the edges over the body.
fn grips(picture: &Picture, shown: Span, window: &mut Window) -> Vec<(Hitbox, CursorStyle)> {
    let track = picture.track;
    let parts = geom::grips(picture.axis.frame(shown));
    (parts.into_iter().rev())
        .map(|(grip, (from, to))| {
            let at = Bounds::from_corners(
                point(px(picture.left + from), track.top()),
                point(px(picture.left + to), track.bottom()),
            );
            let hitbox = window.insert_hitbox(at, HitboxBehavior::Normal);
            (hitbox, cursor(grip, false))
        })
        .collect()
}
