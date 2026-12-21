//! A market's lines as a cell draws them, and the one it stands on the grid for.

use gpui::SharedString;
use moon_chart::auto_figures::FoundShape;
use moon_chart::auto_figures::draw::{ResolvedStyle, append_shapes};
use moon_chart::auto_figures::scan::MarketLine;
use moon_chart::figures::FigureBand;
use moon_core::config::ChartTheme;
use moon_core::config::auto_figures::{AutoFigureRow, AutoFiguresCfg, CaptionShow, DetectorParams};

use crate::chartdx::auto_figures_sync::caption::{CaptionValues, caption_text};
use crate::chartdx::auto_figures_sync::{RowTitle, resolve_rgb};
use crate::mini_chart::FigureLine;

/// How much heavier the nearest level is stroked than its row says, in pixels.
const NEAREST_EXTRA_PX: f32 = 1.0;

/// The level a coin is on the grid for: where it is, and the ATR its distance is counted in — both
/// of ONE line, so the two numbers in a cell's header never speak of different levels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct NearLevel {
    shape: FoundShape,
    atr: Option<f64>,
}

impl NearLevel {
    /// Where the level is at `now_ms` for a market at `price`: a sloped one moves with the clock,
    /// of two sides it is the nearer.
    pub(super) fn price(self, price: f64, now_ms: f64) -> Option<f64> {
        self.shape.price_near(now_ms, price)
    }

    /// The distance from `price` at `now_ms`, in percent and, where there is one, in ATRs; positive
    /// above. `None` when the line has run out of prices.
    pub(super) fn distance(self, price: f64, now_ms: f64) -> Option<(f64, Option<f64>)> {
        let away = self.price(price, now_ms)? - price;
        Some((away / price * 100.0, self.atr.map(|atr| away / atr)))
    }
}

/// The index of the line nearest in ATRs — the measure the grid is ranked by — or in percent when
/// none has an ATR.
pub(super) fn nearest(lines: &[MarketLine]) -> Option<usize> {
    let by = |away: &dyn Fn(&MarketLine) -> Option<f64>| {
        (0..lines.len())
            .filter_map(|ix| Some((ix, away(&lines[ix])?.abs())))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(ix, _)| ix)
    };
    by(&|line| line.distance_atr).or_else(|| by(&|line| Some(line.line.distance_pct)))
}

/// What a cell's chart draws over its candles.
#[derive(Clone, Debug, Default)]
pub(super) struct Dressed {
    pub(super) figures: Vec<FigureLine>,
    pub(super) bands: Vec<FigureBand>,
    pub(super) near: Option<NearLevel>,
}

/// Draw `lines`, found by the rows of `cfg`, in the colours of `theme`.
///
/// The nearest one is drawn at full strength, heavier, and always with its caption; the others at
/// the set's own opacity, captioned only where the row says "always" — a cell has no hover. It goes
/// first, because of two captions that would overlap the mini chart keeps the first.
pub(super) fn dress(
    lines: &[MarketLine],
    cfg: &AutoFiguresCfg,
    theme: &ChartTheme,
    now_ms: f64,
    tick: Option<f64>,
) -> Dressed {
    let main = nearest(lines);
    let mut out = Dressed {
        near: main.map(|ix| NearLevel {
            shape: lines[ix].found.shape,
            atr: lines[ix].atr,
        }),
        ..Dressed::default()
    };
    let others = (0..lines.len()).filter(|ix| Some(*ix) != main);
    for ix in main.into_iter().chain(others) {
        let line = &lines[ix];
        let Some(row) = cfg.rows.get(line.line.row_ix) else {
            continue;
        };
        let is_main = Some(ix) == main;
        let rgb = resolve_rgb(row.style.color, line.line.distance_pct >= 0.0, theme);
        let mut style = ResolvedStyle::new(&row.style, rgb);
        if is_main {
            style.thickness += NEAREST_EXTRA_PX;
        } else {
            style = style.with_opacity(cfg.opacity);
        }
        let mut figures = Vec::new();
        append_shapes(&line.found, &style, now_ms, &mut figures, &mut out.bands);
        let mut caption = (is_main || row.caption.show == CaptionShow::Always)
            .then(|| caption(line, row, now_ms, tick))
            .flatten();
        out.figures
            .extend(figures.into_iter().map(|figure| FigureLine {
                figure,
                // One caption per formation, on the first of its lines.
                caption: caption.take(),
            }));
    }
    out
}

/// The caption the line's row asks for, in the chart's own words.
fn caption(
    line: &MarketLine,
    row: &AutoFigureRow,
    now_ms: f64,
    tick: Option<f64>,
) -> Option<SharedString> {
    let title = RowTitle::of(row, row.detector.known().map(DetectorParams::kind)?);
    let text = caption_text(
        &row.caption.parts,
        &CaptionValues {
            title: &title,
            tag: line.found.tag,
            line_now: Some(line.line.price),
            price: None,
            touches: line.found.touches.len(),
            tf: line.line.tf,
            first_ms: line.found.born_ms(),
            events: line.events,
            now_ms,
            tick,
        },
    );
    (!text.is_empty()).then(|| text.into())
}

#[cfg(test)]
mod tests;
