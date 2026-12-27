//! A piece of the ticker's tape marked on its chart, to be put into a set or into a file.
//!
//! It is marked in a mode of its own, which a button of the pane turns on: the plain drag is the
//! chart's own (it moves the chart), and so are the drags with a key held (the ruler, the gestures
//! of trading). While it is on a drag over the plot marks, either edge can be taken and moved, and
//! the wheel and the strip's frame go on moving the chart. What is marked is kept in time and not in
//! pixels, so it stays where it is as the chart moves.

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::db::backtest_sets::{SetMarket, Stretch};
use moon_core::market::trade_replay::Coverage;
use moon_ui::{MoonButton, MoonButtonSize, MoonButtonVariant, MoonPalette, h_flex};
use rust_i18n::t;

use super::super::super::axis::TicksAxis;
use super::super::card::{length_text, moment_second};
use super::super::files;
use super::strip::geom::Axis;
use crate::analytics::AnalyticsView;
use crate::design::{self, moon, moon_alpha};
use crate::trade_window::TradeWindowView;
use crate::trade_window::ticker::{Span, span_ms};

#[cfg(test)]
mod tests;

/// How far from an edge it is still taken by it, pixels.
const EDGE_GRIP: f32 = 6.0;

/// A drag shorter than this was a click, pixels.
const CLICK_SLOP: f32 = 3.0;

/// The mode and what is marked.
#[derive(Default)]
pub(super) struct Cut {
    pub(super) on: bool,
    /// Its first and its last moment, Unix ms.
    pub(super) span: Option<Span>,
    drag: Option<Drag>,
}

/// A piece being marked, or an edge of one being moved.
#[derive(Clone, Copy, Debug)]
struct Drag {
    /// The end that stays.
    fixed: i64,
    /// Where the pointer was pressed, pixels.
    from_x: f32,
    /// What was marked before, which a click leaves.
    before: Option<Span>,
    moved: bool,
}

impl Cut {
    /// Forget what is marked: it was of another ticker.
    pub(super) fn clear(&mut self) {
        self.span = None;
        self.drag = None;
    }

    /// A press on the plot: on an edge it takes the edge, elsewhere it begins another piece.
    ///
    /// Args:
    ///     axis: What the plot shows over its width.
    ///     x: Where, pixels from the plot's left.
    fn press(&mut self, axis: &Axis, x: f32) {
        // One that is off the plot is not seen, and is not taken.
        let near = |at_ms: i64| {
            let at = axis.x(at_ms);
            (0.0..=axis.width).contains(&at) && (at - x).abs() <= EDGE_GRIP
        };
        // Of two edges side by side the nearer one is meant.
        let edges = self.span.map(|(from, to)| {
            let nearer = (axis.x(from) - x).abs() <= (axis.x(to) - x).abs();
            if nearer { (from, to) } else { (to, from) }
        });
        let fixed = match edges.filter(|&(edge, _)| near(edge)) {
            Some((_, other)) => other,
            None => axis.at(x),
        };
        self.drag = Some(Drag {
            fixed,
            from_x: x,
            before: self.span,
            moved: false,
        });
    }

    /// The pointer moved with the button down; whether anything changed.
    fn drag(&mut self, axis: &Axis, x: f32) -> bool {
        let Some(drag) = &mut self.drag else {
            return false;
        };
        drag.moved |= (x - drag.from_x).abs() >= CLICK_SLOP;
        if !drag.moved {
            return false;
        }
        let at = axis.at(x);
        let span = Some((drag.fixed.min(at), drag.fixed.max(at)));
        let changed = self.span != span;
        self.span = span;
        changed
    }

    fn release(&mut self) {
        if let Some(drag) = self.drag.take()
            && !drag.moved
        {
            self.span = drag.before;
        }
    }
}

/// The parts of a marked piece the store holds, and how much they are together, milliseconds.
fn held_of(held: &Coverage, span: Span) -> (Vec<Span>, i64) {
    let held = held.clip(&Coverage::one(span));
    (held.spans().to_vec(), held.width_ms())
}

/// The plot of a chart in window pixels, and what it shows.
fn plot_of(chart: &Entity<TradeWindowView>, cx: &App) -> Option<(Bounds<Pixels>, Axis)> {
    let chart = chart.read(cx);
    let (plot, period) = (chart.ticker_plot(cx)?, chart.ticker_shown()?);
    let width = f32::from(plot.size.width).max(1.0);
    Some((plot, Axis { period, width }))
}

impl AnalyticsView {
    fn cut(&mut self) -> &mut Cut {
        &mut self.ticks[TicksAxis::Backtest].tapes.pane.cut
    }

    /// Turn the marking on or off; off it forgets what is marked.
    pub(super) fn toggle_cut(&mut self, cx: &mut Context<Self>) {
        let cut = self.cut();
        cut.on = !cut.on;
        cut.clear();
        self.tell_strip_the_cut(cx);
        cx.notify();
    }

    /// Mark a piece: the strip was dragged over.
    pub(super) fn mark_cut(&mut self, span: Span, cx: &mut Context<Self>) {
        self.cut().span = Some(span);
        self.tell_strip_the_cut(cx);
        cx.notify();
    }

    fn tell_strip_the_cut(&mut self, cx: &mut Context<Self>) {
        let pane = &self.ticks[TicksAxis::Backtest].tapes.pane;
        let (on, span) = (pane.cut.on, pane.cut.span);
        if let Some(strip) = pane.strip.clone() {
            strip.update(cx, |strip, cx| strip.set_cut(on, span, cx));
        }
    }

    /// The marked piece as stretches of the store: one, more where the tape has a gap, none where
    /// nothing is held.
    fn cut_stretches(&self) -> Vec<Stretch> {
        let pane = &self.ticks[TicksAxis::Backtest].tapes.pane;
        let (Some(span), Some((exchange, market))) = (pane.cut.span, &pane.chosen) else {
            return Vec::new();
        };
        let (held, _) = held_of(&pane.laid.1, span);
        (held.into_iter())
            .map(|(from_ms, to_ms)| Stretch {
                at: SetMarket {
                    exchange: exchange.to_string(),
                    market: market.to_string(),
                },
                from_ms,
                to_ms,
            })
            .collect()
    }

    /// The layer over the chart the piece is marked on.
    pub(super) fn cut_layer(
        &self,
        chart: &Entity<TradeWindowView>,
        p: MoonPalette,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let cut = &self.ticks[TicksAxis::Backtest].tapes.pane.cut;
        if !cut.on {
            return None;
        }
        let (span, page) = (cut.span, cx.entity().downgrade());
        let (seen, pressed, moved) = (chart.clone(), chart.clone(), chart.clone());
        let layer = canvas(
            move |_, window, cx| {
                let (plot, axis) = plot_of(&seen, cx)?;
                let over = window.insert_hitbox(plot, HitboxBehavior::Normal);
                let edges = span.map(|(from, to)| {
                    [from, to].map(|at_ms| {
                        let x = axis.x(at_ms);
                        let at = point(plot.left() + px(x - EDGE_GRIP), plot.top());
                        let grip = Bounds::new(at, size(px(EDGE_GRIP * 2.0), plot.size.height));
                        // One that is off the plot cannot be taken.
                        let seen = (0.0..=axis.width).contains(&x);
                        (
                            x,
                            seen.then(|| window.insert_hitbox(grip, HitboxBehavior::Normal)),
                        )
                    })
                });
                Some((plot, axis, over, edges))
            },
            move |_, laid, window, _| {
                if let Some((plot, axis, over, edges)) = laid {
                    window.set_cursor_style(CursorStyle::Crosshair, &over);
                    if let Some([(from, left), (to, right)]) = edges {
                        paint(plot, axis.width, (from, to), p, window);
                        for grip in [left, right].into_iter().flatten() {
                            window.set_cursor_style(CursorStyle::ResizeLeftRight, &grip);
                        }
                    }
                }
                // A drag goes on wherever the pointer is.
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx: &mut App| {
                    let Some(page) = page.upgrade().filter(|_| phase == DispatchPhase::Capture)
                    else {
                        return;
                    };
                    let pane = &page.read(cx).ticks[TicksAxis::Backtest].tapes.pane;
                    if pane.cut.drag.is_none() {
                        return;
                    }
                    let held = ev.pressed_button == Some(MouseButton::Left);
                    let plot = plot_of(&moved, cx);
                    page.update(cx, |this, cx| {
                        let cut = this.cut();
                        let changed = match plot.filter(|_| held) {
                            Some((plot, axis)) => {
                                cut.drag(&axis, f32::from(ev.position.x - plot.left()))
                            }
                            // The release went to another window.
                            None => {
                                cut.release();
                                true
                            }
                        };
                        if changed {
                            this.tell_strip_the_cut(cx);
                            cx.notify();
                        }
                    });
                    cx.stop_propagation();
                });
            },
        )
        .absolute()
        .size_full();
        let release =
            |this: &mut Self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>| {
                if this.cut().drag.is_some() {
                    this.cut().release();
                    this.tell_strip_the_cut(cx);
                    cx.notify();
                }
            };
        let press = cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
            let Some((plot, axis)) = plot_of(&pressed, cx) else {
                return;
            };
            if plot.contains(&ev.position) {
                (this.cut()).press(&axis, f32::from(ev.position.x - plot.left()));
                cx.stop_propagation();
            }
        });
        Some(
            div()
                .id("an-tapes-cut")
                .debug_selector(|| "an-tapes-cut".into())
                .absolute()
                .inset_0()
                .on_mouse_down(MouseButton::Left, press)
                .on_mouse_up(MouseButton::Left, cx.listener(release))
                .on_mouse_up_out(MouseButton::Left, cx.listener(release))
                .child(layer)
                .into_any_element(),
        )
    }

    /// The row of the marked piece: from when to when, how much of it is held, and where it can go.
    pub(super) fn cut_bar(&self, p: MoonPalette, cx: &Context<Self>) -> Option<AnyElement> {
        let pane = &self.ticks[TicksAxis::Backtest].tapes.pane;
        if !pane.cut.on {
            return None;
        }
        let row = (h_flex().w_full().flex_none().flex_wrap().items_center())
            .debug_selector(|| "an-tapes-cut-bar".into())
            .gap(design::ui_px(cx, 8.0))
            .px(design::ui_px(cx, 8.0))
            .py(design::ui_px(cx, 3.0))
            .border_t_1()
            .border_color(moon(p.border))
            .when(design::is_facet(cx), |el| {
                design::facet_top_rule(el, design::facet_ink(p, design::FACET_PANEL_RULE))
            })
            .bg(moon(p.panel))
            .font_family(design::ui_font())
            .text_size(design::t_caption(cx));
        let Some(span) = pane.cut.span else {
            let hint = t!("backtest_files.cut.hint").to_string();
            return Some(
                row.text_color(moon(p.text_muted))
                    .child(hint)
                    .into_any_element(),
            );
        };
        let (parts, held_ms) = held_of(&pane.laid.1, span);
        let whole = span_ms(span) + 1;
        let said = match parts.len() {
            0 => Some(t!("backtest_files.cut.none")),
            // A piece that reaches over the ends of a tape is cut to it, and one over a gap is
            // several.
            1 if held_ms < whole => {
                Some(t!("backtest_files.cut.part", held = length_text(held_ms)))
            }
            1 => None,
            n => Some(t!(
                "backtest_files.cut.gap",
                n = n,
                held = length_text(held_ms)
            )),
        };
        let button = |id: &'static str, variant: MoonButtonVariant, label: String| {
            MoonButton::new(id)
                .variant(variant)
                .size(MoonButtonSize::density(cx))
                .mono(false)
                .label(label)
                .disabled(parts.is_empty())
        };
        let when = format!(
            "{} – {} · {}",
            moment_second(span.0),
            moment_second(span.1),
            length_text(whole)
        );
        Some(
            row.child(
                div()
                    .flex_none()
                    .font_family(design::mono())
                    .text_color(moon(p.text))
                    .child(when),
            )
            .when_some(said, |el, said| {
                el.child(
                    div()
                        .min_w_0()
                        .text_color(moon(p.amber))
                        .child(said.to_string()),
                )
            })
            .child(div().flex_1())
            .child(
                (h_flex().flex_none())
                    .gap(design::ui_px(cx, 6.0))
                    .child(
                        button(
                            "an-tapes-cut-set",
                            MoonButtonVariant::Blue,
                            t!("backtest_files.cut.into_set").to_string(),
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            let of = this.cut_stretches();
                            this.keep_stretches(of, window, cx);
                        }))
                        .render(),
                    )
                    .child(
                        button(
                            "an-tapes-cut-file",
                            MoonButtonVariant::Soft,
                            t!("backtest_files.cut.into_file").to_string(),
                        )
                        .disabled(parts.is_empty() || self.has_files_job())
                        .on_click(cx.listener(|this, _, _, cx| {
                            let of = this.cut_stretches().iter().map(files::shared).collect();
                            this.save_file(String::new(), of, cx);
                        }))
                        .render(),
                    ),
            )
            .into_any_element(),
        )
    }
}

/// Paint a marked piece: the rest of the plot stands back, the edges can be taken.
fn paint(
    plot: Bounds<Pixels>,
    width: f32,
    (from, to): (f32, f32),
    p: MoonPalette,
    window: &mut Window,
) {
    // An edge the chart is not looking at is not drawn: it would stand at the plot's own end.
    let edges = [from, to].into_iter().filter(|x| (0.0..=width).contains(x));
    let (from, to) = (from.clamp(0.0, width), to.clamp(0.0, width));
    let column = |x: f32, w: f32| {
        let at = point(plot.left() + px(x), plot.top());
        Bounds::new(at, size(px(w.max(0.0)), plot.size.height))
    };
    let rest = moon_alpha(p.shell, 0.55);
    window.paint_quad(fill(column(0.0, from), rest));
    window.paint_quad(fill(column(to, width - to), rest));
    for x in edges {
        window.paint_quad(fill(column(x - 1.0, 2.0), moon(p.text)));
        // A handle in the middle, where the hand looks for one.
        let grip = Bounds::centered_at(
            point(plot.left() + px(x), plot.center().y),
            size(px(7.0), px(22.0)),
        );
        window.paint_quad(fill(grip, moon(p.text)).corner_radii(px(2.0)));
    }
}
