//! One built picture of a mini chart: the primitives a paint hands to gpui, in window pixels.

use gpui::*;
use jiff::tz::TimeZone;
use moon_chart::axes::{
    TimeCaptionKind, TimeCaptionWalk, TimeCaptionWidths, format_price, time_step,
};
use moon_chart::mini_chart::{Direction, PlotRect, Scale, Span, price_range, visible};
use moon_ui::MoonPalette;

use super::MiniChartSpec;
use super::cross::{Cross, cross_box};
use super::lines::{Pt, clip, dash_pattern, figure_ends, stroke_dashed};
use crate::chartdx::axes as clock;
use crate::design::{self, moon, moon_alpha};

/// Smallest plot worth drawing, in pixels either way.
const MIN_PLOT_PX: f32 = 8.0;

/// Horizontal grid lines stand at every quarter of the price plot, as fixed as the main chart's;
/// with axes on each carries its price.
const GRID_ROWS: usize = 4;

/// Share of the plot's height the turnover bars take, from the bottom.
const VOLUME_SHARE: f32 = 0.16;

/// Opacity of a turnover bar: it stands behind the reading of price, not beside it.
const VOLUME_ALPHA: f32 = 0.35;

/// Gap between a caption and what it stands beside, in pixels.
const CAPTION_GAP: f32 = 3.0;

/// Line height of a caption as a share of its font size.
pub(super) const CAPTION_LINE: f32 = 1.25;

/// Share of its box a cross leaves free on each side, and its stroke in pixels.
const CROSS_INSET: f32 = 0.28;
const CROSS_PX: f32 = 1.5;

/// What a picture depends on besides its spec.
#[derive(Clone, PartialEq)]
pub(super) struct PictureKey {
    bounds: Bounds<Pixels>,
    font_size: Pixels,
    palette: MoonPalette,
    /// The zone the time axis is written in; `None` without axes, when no instant is printed.
    zone: Option<TimeZone>,
}

impl PictureKey {
    /// The key a picture painted now inside `bounds` has.
    pub(super) fn now(bounds: Bounds<Pixels>, axes: bool, cx: &App) -> Self {
        Self {
            bounds,
            font_size: design::t_caption(cx),
            palette: MoonPalette::active(cx),
            zone: axes.then(clock::display_zone),
        }
    }
}

/// The primitives of one chart, each list in paint order. The default paints nothing.
#[derive(Default)]
pub(super) struct Picture {
    background: Option<PaintQuad>,
    /// What `quads` and `strokes` are masked to.
    plot: Bounds<Pixels>,
    quads: Vec<PaintQuad>,
    strokes: Vec<(Path<Pixels>, Rgba)>,
    /// The boxes of the crosses and the crosses in them, over every line: a level may run through
    /// the end of the alert that stands at it.
    crosses: Vec<(PaintQuad, Path<Pixels>, Rgba)>,
    /// The last flag marks captions containing a user-supplied line name.
    texts: Vec<(ShapedLine, Point<Pixels>, bool)>,
    line_h: Pixels,
    /// What prices and times were turned into pixels by; `None` when there was nothing to scale.
    scale: Option<Scale>,
}

impl Picture {
    /// See [`super::MiniChart::scale`].
    pub(super) fn scale(&self) -> Option<Scale> {
        self.scale
    }

    /// Paint the picture where it was built for.
    pub(super) fn paint(&self, window: &mut Window, cx: &mut App) {
        if let Some(background) = &self.background {
            window.paint_quad(background.clone());
        }
        let mask = Some(ContentMask { bounds: self.plot });
        window.with_content_mask(mask, |window| {
            for quad in &self.quads {
                window.paint_quad(quad.clone());
            }
            for (path, color) in &self.strokes {
                window.paint_path(path.clone(), *color);
            }
            for (ground, cross, color) in &self.crosses {
                window.paint_quad(ground.clone());
                window.paint_path(cross.clone(), *color);
            }
        });
        for (line, origin, private) in &self.texts {
            if *private && crate::problem_report::covers::active() {
                crate::problem_report::covers::record(
                    window,
                    Bounds::new(*origin, size(line.width(), self.line_h)),
                    crate::problem_report::covers::Kind::Whole,
                );
            }
            if let Err(error) = line.paint(*origin, self.line_h, TextAlign::Left, None, window, cx)
            {
                log::debug!("mini chart: a caption was not painted: {error}");
            }
        }
    }

    /// Build the picture of `spec` for the bounds, font and palette in `key`.
    ///
    /// Nothing for a chart without bars, the bare background when no readable bar is in view — a
    /// pan over a hole in the history — or when there is no room for a plot.
    pub(super) fn build(spec: &MiniChartSpec, key: &PictureKey, window: &Window) -> Self {
        if spec.bars.is_empty() {
            return Self::default();
        }
        let mut picture = Self::plotted(spec, key, window).unwrap_or_default();
        let background = moon(design::rgb_to_u32(spec.theme.bg));
        picture.background = Some(fill(key.bounds, background));
        picture
    }

    /// Everything but the background; `None` when there is nothing to scale the plot by.
    fn plotted(spec: &MiniChartSpec, key: &PictureKey, window: &Window) -> Option<Self> {
        let text = Captions {
            window,
            size: key.font_size,
        };
        let line_h = f32::from(key.font_size) * CAPTION_LINE;
        let time = spec
            .view
            .time_window(spec.bars.last()?.t_open_ms, spec.tf_ms);
        let in_view = &spec.bars[visible(&spec.bars, spec.tf_ms, time)];
        let prices = price_range(in_view, &spec.keep_prices, spec.keep_reach)?;

        let whole = PlotRect {
            left: f32::from(key.bounds.left()),
            top: f32::from(key.bounds.top()),
            right: f32::from(key.bounds.right()),
            bottom: f32::from(key.bounds.bottom()),
        };
        let mut plot = whole;
        let ink = moon(key.palette.text_muted);
        let mut price_labels = Vec::new();
        if spec.axes {
            plot.bottom -= line_h;
            let (lo, hi) = prices;
            price_labels = (1..GRID_ROWS)
                .map(|row| {
                    let price = hi - (hi - lo) * row as f64 / GRID_ROWS as f64;
                    text.shape(format_price(price, spec.price_tick), ink)
                })
                .collect();
            let widest = price_labels
                .iter()
                .map(|l| f32::from(l.width()))
                .fold(0.0, f32::max);
            plot.right -= widest + 2.0 * CAPTION_GAP;
        }
        let mut price_plot = plot;
        let volume = spec.volume.then(|| {
            price_plot.bottom -= plot.height() * VOLUME_SHARE;
            Span {
                top: price_plot.bottom,
                bottom: plot.bottom,
            }
        });
        if price_plot.width() < MIN_PLOT_PX || price_plot.height() < MIN_PLOT_PX {
            return None;
        }
        let scale = Scale::new(price_plot, time, prices)?;

        let mut picture = Self {
            plot: bounds_of(plot),
            line_h: px(line_h),
            scale: Some(scale),
            ..Self::default()
        };
        picture.grid(spec, price_plot, price_labels, line_h);
        picture.candles(spec, &scale, volume);
        picture.bands(spec, &scale);
        picture.lines(spec, key, &scale, &text, line_h);
        if spec.axes {
            picture.times(&scale, &text, ink, plot);
        }
        Some(picture)
    }

    /// The horizontal grid, and the price of each line beside the plot when `labels` has them.
    fn grid(&mut self, spec: &MiniChartSpec, plot: PlotRect, labels: Vec<ShapedLine>, line_h: f32) {
        let color = moon_alpha(
            design::rgb_to_u32(spec.theme.grid),
            spec.theme.grid_alpha.clamp(0.05, 1.0),
        );
        let y_of = |row: usize| plot.top + plot.height() * row as f32 / GRID_ROWS as f32;
        for row in 1..GRID_ROWS {
            let y = y_of(row);
            self.quad((plot.left, y), (plot.right, y + 1.0), color);
        }
        for (row, label) in (1..GRID_ROWS).zip(labels) {
            let origin = point(px(plot.right + CAPTION_GAP), px(y_of(row) - line_h / 2.0));
            self.texts.push((label, origin, false));
        }
    }

    /// The turnover bars, then the candles over them.
    fn candles(&mut self, spec: &MiniChartSpec, scale: &Scale, volume: Option<Span>) {
        let theme = &spec.theme;
        let shapes = moon_chart::mini_chart::build(&spec.bars, spec.tf_ms, scale, volume);
        let half = shapes.body_w / 2.0;
        // A bar that has only a range went no known way: the theme's neutral, body or turnover.
        let rgb = |direction: Option<Direction>| {
            design::rgb_to_u32(match direction {
                Some(Direction::Up) => theme.candle_up,
                Some(Direction::Down) => theme.candle_down,
                None => theme.candle_neutral,
            })
        };
        for c in &shapes.columns {
            if let Some(v) = c.volume {
                let color = moon_alpha(rgb(c.body.map(|b| b.0)), VOLUME_ALPHA);
                self.quad((c.x - half, v.top), (c.x + half, v.bottom), color);
            }
        }
        for c in &shapes.columns {
            let color = moon(rgb(c.body.map(|b| b.0)));
            self.quad((c.x - 0.5, c.wick.top), (c.x + 0.5, c.wick.bottom), color);
            if let Some((_, body)) = c.body {
                self.quad((c.x - half, body.top), (c.x + half, body.bottom), color);
            }
        }
    }

    /// The zones, cut to the price plot: one may run "to the plot's edge" with an infinite time.
    fn bands(&mut self, spec: &MiniChartSpec, scale: &Scale) {
        let (from, to) = scale.window();
        let plot = scale.plot();
        let y = |price: f64| scale.y(price).clamp(plot.top, plot.bottom);
        for band in &spec.bands {
            let t0 = band.t0_ms.max(from);
            let t1 = band.t1_ms.min(to);
            let (top, bottom) = (y(band.p0.max(band.p1)), y(band.p0.min(band.p1)));
            if !(t1 > t0) || !(bottom > top) || band.color[3] <= 0.0 {
                continue;
            }
            let [r, g, b, a] = band.color;
            self.quad(
                (scale.x(t0), top),
                (scale.x(t1), bottom),
                Rgba { r, g, b, a }.into(),
            );
        }
    }

    /// The figure lines in the dash and width of each, their crosses, and their captions. A caption
    /// a cross would cover moves left of it.
    fn lines(
        &mut self,
        spec: &MiniChartSpec,
        key: &PictureKey,
        scale: &Scale,
        text: &Captions,
        line_h: f32,
    ) {
        let plot = scale.plot();
        let mut captions: Vec<PlotRect> = Vec::new();
        let mut boxes: Vec<PlotRect> = Vec::new();
        for line in &spec.lines {
            let Some((look, place)) =
                line.cross
                    .zip(cross_box(&line.figure.kind, scale, key.font_size))
            else {
                continue;
            };
            let color = match look {
                Cross::Resting => rgba(u32::from_be_bytes(line.figure.color)),
                Cross::Hot => rgb(key.palette.red),
            };
            self.cross(place, moon(design::rgb_to_u32(spec.theme.bg)), color);
            boxes.push(place);
        }
        for line in &spec.lines {
            let figure = &line.figure;
            let Some((a, b)) = figure_ends(&figure.kind, scale.window()) else {
                continue;
            };
            let at = |(t, price): (f64, f64)| (scale.x(t), scale.y(price));
            let Some((a, b)) = clip(at(a), at(b), plot, figure.thickness) else {
                continue;
            };
            let color = rgba(u32::from_be_bytes(figure.color));
            let pattern = dash_pattern(figure.line_kind, figure.thickness);
            if let Some(path) = stroke_dashed(a, b, &pattern, figure.thickness.max(0.5)) {
                self.strokes.push((path, color));
            }
            let Some(caption) = &line.caption else {
                continue;
            };
            let shaped = text.shape(caption.clone(), color.into());
            let width = f32::from(shaped.width());
            let mut place = caption_place((a, b), width, line_h, plot);
            let beside = boxes.iter().filter(|cross| overlap(&place, cross));
            if let Some(right) = beside.map(|cross| cross.left).min_by(f32::total_cmp) {
                let room = PlotRect {
                    right: right - CAPTION_GAP,
                    ..plot
                };
                place = caption_place((a, b), width, line_h, room);
            }
            let taken = |place: &PlotRect| captions.iter().any(|other| overlap(place, other));
            if taken(&place) && line.cross.is_some() {
                // The alert at a level says its price on the other side of the line.
                let under = PlotRect {
                    top: place.bottom + 1.0,
                    bottom: place.bottom + 1.0 + line_h,
                    ..place
                };
                let free = !boxes.iter().any(|cross| overlap(&under, cross));
                if free && under.bottom <= plot.bottom {
                    place = under;
                }
            }
            if !taken(&place) {
                captions.push(place);
                self.texts.push((
                    shaped,
                    point(px(place.left), px(place.top)),
                    line.private_caption,
                ));
            }
        }
    }

    /// The time captions under the plot, at round marks of the display zone — the main chart's own
    /// step, marks and wording.
    fn times(&mut self, scale: &Scale, text: &Captions, ink: Hsla, plot: PlotRect) {
        let now = crate::chartdx::now_unix_ms();
        let (from, to) = scale.window();
        let width = |s: String| f32::from(text.shape(s, ink).width());
        let widths = TimeCaptionWidths {
            millis: width(clock::format_millis_caption(from)),
            seconds: width(clock::format_clock_dated(from, true, now)),
            minutes: width(clock::format_clock_dated(from, false, now)),
            date: width(clock::format_date_caption(from))
                .max(width(clock::format_date_caption(to))),
        };
        let step = time_step((to - from) / 1000.0, plot.width(), &widths);
        let dates = TimeCaptionKind::of_step(step) == TimeCaptionKind::Date;
        let mut walk = TimeCaptionWalk::new(plot.left, plot.right);
        for t in clock::aligned_ticks_ms(from, to, step * 1000.0) {
            // No dates for a time that has not come, as on the main chart.
            if t > now {
                break;
            }
            let label = if dates {
                clock::format_date_caption(t)
            } else {
                clock::format_clock_dated(t, false, now)
            };
            let line = text.shape(label, ink);
            let half = f32::from(line.width()) / 2.0;
            let x = scale.x(t);
            if walk.place(x - half, x + half, false) {
                self.texts
                    .push((line, point(px(x - half), px(plot.bottom)), false));
            }
        }
    }

    /// Add the cross of one line in its box, on `ground`.
    fn cross(&mut self, place: PlotRect, ground: Hsla, color: Rgba) {
        let inset = place.width() * CROSS_INSET;
        let (left, right) = (place.left + inset, place.right - inset);
        let (top, bottom) = (place.top + inset, place.bottom - inset);
        let mut path = PathBuilder::stroke(px(CROSS_PX));
        for (from, to) in [
            ((left, top), (right, bottom)),
            ((left, bottom), (right, top)),
        ] {
            path.move_to(point(px(from.0), px(from.1)));
            path.line_to(point(px(to.0), px(to.1)));
        }
        if let Ok(path) = path.build() {
            let ground = quad(
                bounds_of(place),
                px(2.0),
                ground,
                px(1.0),
                color,
                BorderStyle::Solid,
            );
            self.crosses.push((ground, path, color));
        }
    }

    /// Add one filled rectangle from its top left to its bottom right corner.
    fn quad(&mut self, from: Pt, to: Pt, color: Hsla) {
        let corners =
            Bounds::from_corners(point(px(from.0), px(from.1)), point(px(to.0), px(to.1)));
        self.quads.push(fill(corners, color));
    }
}

/// Where the caption of the line drawn from `a` to `b` stands: at its right end — from its left end
/// on when the line is the shorter of the two, so the text stays with the line instead of reaching
/// back over older candles — above the line, or under it when the plot has no room above.
fn caption_place((a, b): (Pt, Pt), width: f32, line_h: f32, plot: PlotRect) -> PlotRect {
    let end = if b.0 >= a.0 { b } else { a };
    let start = if b.0 >= a.0 { a } else { b };
    let left = (end.0 - width - CAPTION_GAP)
        .max(start.0)
        .min(plot.right - width)
        .max(plot.left);
    // The line's highest point over the caption, so a slope does not run through it.
    let along = |x: f32| {
        let run = end.0 - start.0;
        if run > 0.0 {
            start.1 + (end.1 - start.1) * ((x - start.0) / run).clamp(0.0, 1.0)
        } else {
            end.1.min(start.1)
        }
    };
    let (y0, y1) = (along(left), end.1);
    let above = y0.min(y1) - line_h;
    let top = if above >= plot.top {
        above
    } else {
        y0.max(y1) + 1.0
    };
    PlotRect {
        left,
        top,
        right: left + width,
        bottom: top + line_h,
    }
}

/// Whether two boxes share any ground.
fn overlap(a: &PlotRect, b: &PlotRect) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

/// `rect` as gpui bounds.
fn bounds_of(rect: PlotRect) -> Bounds<Pixels> {
    Bounds::from_corners(
        point(px(rect.left), px(rect.top)),
        point(px(rect.right), px(rect.bottom)),
    )
}

/// Shapes captions in the terminal's mono face at one size.
pub(super) struct Captions<'a> {
    pub(super) window: &'a Window,
    pub(super) size: Pixels,
}

impl Captions<'_> {
    pub(super) fn shape(&self, text: impl Into<SharedString>, color: Hsla) -> ShapedLine {
        let text = text.into();
        let run = TextRun {
            len: text.len(),
            font: font(design::mono()),
            color,
            ..TextRun::default()
        };
        self.window
            .text_system()
            .shape_line(text, self.size, &[run], None)
    }
}

#[cfg(test)]
mod tests;
