//! A market's lines as a cell draws them, and the one it stands on the grid for.

use gpui::SharedString;
use moon_chart::auto_figures::FoundShape;
use moon_chart::auto_figures::draw::{ResolvedStyle, append_shapes};
use moon_chart::auto_figures::events::EventSet;
use moon_chart::auto_figures::first_wick::{self, PriceSpan};
use moon_chart::auto_figures::scan::{MarketLine, ScanRow, Sought};
use moon_chart::figures::FigureBand;
use moon_chart::mini_chart::Scale;
use moon_core::config::ChartTheme;
use moon_core::config::auto_figures::{
    AutoFigureRow, AutoFiguresCfg, CaptionPart, CaptionShow, DetectorParams,
};
use rust_i18n::t;

use crate::chartdx::auto_figures_sync::caption::{CaptionValues, caption_text, event_key};
use crate::chartdx::auto_figures_sync::{RowTitle, resolve_rgb};
use crate::mini_chart::FigureLine;
use crate::panels::chart::FIGURE_HIT_PX;
use crate::panels::chart::line_card::CardLine;

/// How much heavier the line a coin stands on the grid for is stroked than its row says, in pixels.
const MAIN_EXTRA_PX: f32 = 1.0;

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

/// Whether the price of a market at `price` now is past one of its `lines`, found by `rows`, that lives
/// until the first wick: the market is read anew then, and the scan leaves the line out.
pub(super) fn any_swept(lines: &[MarketLine], rows: &[ScanRow], price: f32) -> bool {
    let now = PriceSpan::default().with(price, price);
    lines.iter().any(|line| {
        rows.iter()
            .filter(|row| row.row_ix == line.line.row_ix)
            .any(|row| first_wick::swept(&row.params, &line.found, now))
    })
}

/// The index of the line the coin stands on the grid for: the nearest one that shows `event`, or, when
/// no event is looked for or it is over, the nearest of the rows of `cfg` that choose coins
/// ([`AutoFiguresCfg::chooses_coins`]). `None` for a coin with no such line: the others are drawn, and
/// say nothing of where it stands.
///
/// Nearest as the grid is ranked ([`MarketLine::ranked_atr`]), or in percent when none has an ATR.
pub(super) fn main_line(
    lines: &[MarketLine],
    cfg: &AutoFiguresCfg,
    event: Option<Sought>,
) -> Option<usize> {
    let shows = |ix: usize| event.is_some_and(|event| lines[ix].events.contains(event.event()));
    let picked = (0..lines.len()).any(shows);
    let by = |away: &dyn Fn(&MarketLine) -> Option<f64>| {
        (0..lines.len())
            .filter(|&ix| match picked {
                true => shows(ix),
                false => cfg.chooses_coins(lines[ix].line.row_ix),
            })
            .filter_map(|ix| Some((ix, away(&lines[ix])?.abs())))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(ix, _)| ix)
    };
    by(&MarketLine::ranked_atr).or_else(|| by(&|line| Some(line.line.distance_pct)))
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
/// The one the coin stands on the grid for ([`main_line`]) is drawn at full strength, heavier, and
/// always with its caption, `event` named in it while the line shows it; the others at the set's own
/// opacity, captioned where the row says "always", or while the line is the one `pointed` at. Those two
/// go first, because of two captions that would overlap the mini chart keeps the first.
pub(super) fn dress(
    lines: &[MarketLine],
    cfg: &AutoFiguresCfg,
    event: Option<Sought>,
    pointed: Option<usize>,
    theme: &ChartTheme,
    now_ms: f64,
    tick: Option<f64>,
) -> Dressed {
    let main = main_line(lines, cfg, event);
    let mut out = Dressed {
        near: main.map(|ix| NearLevel {
            shape: lines[ix].found.shape,
            atr: lines[ix].atr,
        }),
        ..Dressed::default()
    };
    let pointed = pointed.filter(|ix| Some(*ix) != main);
    let others = (0..lines.len()).filter(|ix| Some(*ix) != main && Some(*ix) != pointed);
    for ix in main.into_iter().chain(pointed).chain(others) {
        let line = &lines[ix];
        let Some(row) = cfg.rows.get(line.line.row_ix) else {
            continue;
        };
        let is_main = Some(ix) == main;
        let rgb = resolve_rgb(row.style.color, line.line.distance_pct >= 0.0, theme);
        let mut style = ResolvedStyle::new(&row.style, rgb);
        if is_main {
            style.thickness += MAIN_EXTRA_PX;
        } else {
            style = style.with_opacity(cfg.opacity);
        }
        let mut figures = Vec::new();
        append_shapes(&line.found, &style, now_ms, &mut figures, &mut out.bands);
        let named = event.filter(|_| is_main);
        let captioned = is_main || Some(ix) == pointed || row.caption.show == CaptionShow::Always;
        let mut caption = captioned
            .then(|| caption(line, row, named, now_ms, tick))
            .flatten();
        out.figures
            .extend(figures.into_iter().map(|figure| FigureLine {
                figure,
                // One caption per formation, on the first of its lines.
                private_caption: caption.is_some()
                    && !row.name.is_empty()
                    && row.caption.parts.contains(&CaptionPart::RowName),
                caption: caption.take(),
                cross: None,
            }));
    }
    out
}

/// The index of the line drawn under the pixel `at`, the nearest of several, by the figures it is
/// drawn as. An alert line over it does not hide it, as a figure of the user's does on the main chart:
/// here an alert is set at the level itself, and would keep the level's card from ever showing.
///
/// Of lines at one price, which are common (a level at the day's low), it is the [`main_line`]: the
/// heavy one with the caption is the one the trader points at.
pub(super) fn line_at(
    lines: &[MarketLine],
    cfg: &AutoFiguresCfg,
    event: Option<Sought>,
    at: (f32, f32),
    scale: &Scale,
    now_ms: f64,
) -> Option<usize> {
    let mut figures = Vec::new();
    let mut bands = Vec::new();
    let away = |ix: usize| {
        let line = &lines[ix];
        let row = cfg.rows.get(line.line.row_ix)?;
        figures.clear();
        // No colour: where the line runs does not depend on it.
        let style = ResolvedStyle::new(&row.style, [0; 3]);
        append_shapes(&line.found, &style, now_ms, &mut figures, &mut bands);
        let hits = figures.iter().map(|f| f.kind.shape().hit(at, scale));
        Some((ix, hits.min_by(f32::total_cmp)?))
    };
    // `min_by` keeps the first of equals.
    main_line(lines, cfg, event)
        .into_iter()
        .chain(0..lines.len())
        .filter_map(away)
        .filter(|(_, away)| *away <= FIGURE_HIT_PX)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(ix, _)| ix)
}

/// What the line `line` is called: its row's name, or its detector's.
pub(super) fn title(line: &MarketLine, cfg: &AutoFiguresCfg) -> Option<RowTitle> {
    row_title(cfg.rows.get(line.line.row_ix)?)
}

fn row_title(row: &AutoFigureRow) -> Option<RowTitle> {
    let kind = row.detector.known().map(DetectorParams::kind)?;
    Some(RowTitle::of(row, kind))
}

/// What the main chart's card says of the line, `title` being its [`title`].
pub(super) fn card_line<'a>(line: &MarketLine, title: &'a RowTitle) -> CardLine<'a> {
    CardLine {
        title,
        tag: line.found.tag,
        tf: line.line.tf,
        touches: line.found.touches.len(),
        born_ms: line.found.born_ms(),
        events: line.events,
    }
}

/// The caption the line's row asks for, in the chart's own words, with `event` before it when the line
/// shows it and nothing else says so: neither the row's events nor its name, as a squeeze's does.
fn caption(
    line: &MarketLine,
    row: &AutoFigureRow,
    event: Option<Sought>,
    now_ms: f64,
    tick: Option<f64>,
) -> Option<SharedString> {
    let title = row_title(row)?;
    let mut parts = row.caption.parts.clone();
    let mut events = line.events;
    if let Some(event) = event.map(Sought::event)
        && events.contains(event)
        && !parts.contains(&CaptionPart::Event)
        && !(parts.contains(&CaptionPart::RowName) && title.text() == t!(event_key(event)))
    {
        parts.insert(0, CaptionPart::Event);
        events = EventSet::default();
        events.insert(event);
    }
    let text = caption_text(
        &parts,
        &CaptionValues {
            title: &title,
            tag: line.found.tag,
            line_now: Some(line.line.price),
            price: None,
            touches: line.found.touches.len(),
            tf: line.line.tf,
            first_ms: line.found.born_ms(),
            events,
            now_ms,
            tick,
        },
    );
    (!text.is_empty()).then(|| text.into())
}

#[cfg(test)]
mod tests;
