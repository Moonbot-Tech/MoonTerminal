//! When a chart builds its picture, and what lands on it.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{Bounds, Pixels, TestAppContext, point, px, size};
use moon_chart::mini_chart::{PlotRect, Viewport, series_slots};
use moon_core::config::UiThemeMode;
use moon_core::figures::tools::HLine;
use moon_core::figures::{DrawStyle, Figure, FigureKind, LineKind};
use moon_core::market::ChartCandle;
use moon_ui::MoonTheme;

use super::{Picture, PictureKey, caption_place};
use crate::mini_chart::{Cross, FigureLine, MiniChart, MiniChartSpec, cross_box};

const M5: i64 = 300_000;

fn bounds(w: f32, h: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(10.0), px(20.0)), size(px(w), px(h)))
}

/// Eighty bars between 9 and 12, on a wide plot.
fn spec() -> MiniChartSpec {
    let bars: Arc<[ChartCandle]> = (0..80)
        .map(|i| ChartCandle {
            t_open_ms: 1_763_553_600_000.0 + (i * M5) as f64,
            open: 10.0,
            high: 12.0,
            low: 9.0,
            close: 11.0,
            volume: 1.0,
            quote_volume: 10.0,
        })
        .collect();
    let len = series_slots(&bars, M5);
    MiniChartSpec {
        bars,
        tf_ms: M5,
        view: Viewport::latest(len, 0.0, len),
        ..MiniChartSpec::default()
    }
}

/// A publicly captioned line for checking overlap with other chart text.
fn level(price: f64, caption: &'static str) -> FigureLine {
    let style = DrawStyle {
        color: [255, 255, 255, 255],
        thickness: 1.0,
        kind: LineKind::Solid,
        fill: [0; 4],
    };
    FigureLine {
        figure: Figure::new(FigureKind::HLine(HLine { price }), style, 0.0),
        caption: Some(caption.into()),
        private_caption: false,
        cross: None,
    }
}

/// Run `f` with a chart of `spec` and a way to ask it for its picture as a paint does.
fn with_chart(
    cx: &mut TestAppContext,
    spec: MiniChartSpec,
    f: impl FnOnce(&MiniChart, &mut dyn FnMut(Bounds<Pixels>) -> Rc<Picture>),
) {
    cx.update(moon_ui::init);
    let window = cx.add_empty_window();
    let chart = MiniChart::default();
    chart.edit(|s| *s = spec);
    let handle = chart.clone();
    window.update(|window, app| {
        f(&chart, &mut |b| handle.picture(b, window, app));
    });
}

/// The whole point of keeping a chart: a repaint builds nothing. Mutation: compare a key that is
/// never equal, or drop the kept picture.
#[gpui::test]
fn a_repaint_reuses_the_picture_until_something_moves(cx: &mut TestAppContext) {
    with_chart(cx, spec(), |chart, picture| {
        let first = picture(bounds(400.0, 120.0));
        assert!(Rc::ptr_eq(&first, &picture(bounds(400.0, 120.0))));

        let resized = picture(bounds(300.0, 120.0));
        assert!(!Rc::ptr_eq(&first, &resized));

        chart.edit(|s| s.view = s.view.zoom(0.5, 1.0, 80.0));
        let zoomed = picture(bounds(300.0, 120.0));
        assert!(!Rc::ptr_eq(&resized, &zoomed));
        assert!(zoomed.quads.len() < resized.quads.len());
    });
}

/// What the chart notices by itself: the caption size, the palette, and the display zone once times
/// are written in it. Mutation: leave one out of the key — the captions keep the old size or colour,
/// or the hours of the zone the reader has just left.
#[gpui::test]
fn the_key_follows_the_look_and_the_zone(cx: &mut TestAppContext) {
    let install = |cx: &mut gpui::App, mode, text_scale| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(mode, 1.0).with_ui_scale(text_scale),
            cx,
        );
    };
    cx.update(|cx| {
        moon_ui::init(cx);
        let key = |cx: &gpui::App, axes| PictureKey::now(bounds(400.0, 120.0), axes, cx);
        install(cx, UiThemeMode::Dark, 1.0);
        let dark = key(cx, false);
        assert!(dark == key(cx, false));

        install(cx, UiThemeMode::Dark, 1.25);
        assert!(dark != key(cx, false), "the caption size");
        install(cx, UiThemeMode::Light, 1.0);
        assert!(dark != key(cx, false), "the palette");

        let zone = Some(crate::chartdx::axes::display_zone());
        assert!(key(cx, true).zone == zone && key(cx, false).zone.is_none());
    });
}

/// Without axes the plot is the whole element and nothing is written; with them it gives up a strip
/// on the right and one below, and both carry text. Mutation: reserve the strips always, or print
/// into the plot.
#[gpui::test]
fn axes_take_their_strips_and_write_in_them(cx: &mut TestAppContext) {
    with_chart(cx, spec(), |chart, picture| {
        let b = bounds(400.0, 160.0);
        let bare = picture(b);
        assert_eq!(bare.plot, b);
        assert!(bare.texts.is_empty());

        chart.edit(|s| s.axes = true);
        let with = picture(b);
        assert!(with.plot.right() < b.right() && with.plot.bottom() < b.bottom());
        let beside = |p: &gpui::Point<Pixels>| p.x >= with.plot.right();
        let under = |p: &gpui::Point<Pixels>| p.y >= with.plot.bottom();
        assert_eq!(with.texts.iter().filter(|t| beside(&t.1)).count(), 3);
        assert!(with.texts.iter().any(|t| under(&t.1)));
        assert!(with.texts.iter().all(|t| beside(&t.1) || under(&t.1)));
    });
}

/// A level and the alert at it: the cross is drawn, and the level's caption stands beside it instead
/// of under it, the alert's below the line. Mutation: place the captions without asking for the
/// crosses, or drop the alert's, which carries its price.
#[gpui::test]
fn a_caption_makes_room_for_a_cross(cx: &mut TestAppContext) {
    let mut spec = spec();
    let alert = FigureLine {
        cross: Some(Cross::Resting),
        ..level(10.0, "alert")
    };
    let kind = alert.figure.kind.clone();
    spec.lines = vec![level(10.0, "level"), alert];
    with_chart(cx, spec, |_, picture| {
        let picture = picture(bounds(400.0, 120.0));
        assert_eq!(picture.crosses.len(), 1);
        let font_size = picture.line_h / super::CAPTION_LINE;
        let scale = picture.scale().expect("a plot");
        let cross = cross_box(&kind, &scale, font_size).expect("on the plot");
        let texts: Vec<&str> = picture.texts.iter().map(|t| t.0.text.as_ref()).collect();
        assert_eq!(texts, ["level", "alert"]);
        for (text, at, _) in &picture.texts {
            assert!(f32::from(at.x + text.width()) <= cross.left);
        }
    });
}

/// Two levels a hair apart cannot both be read; the first one written keeps its place, and a level
/// off the plot writes nothing. Mutation: write every caption.
#[gpui::test]
fn a_caption_never_covers_another(cx: &mut TestAppContext) {
    let mut spec = spec();
    spec.lines = vec![
        level(10.0, "first"),
        level(10.01, "covered"),
        level(11.5, "apart"),
        level(50.0, "off the plot"),
    ];
    with_chart(cx, spec, |_, picture| {
        let shown = picture(bounds(400.0, 160.0));
        let texts: Vec<&str> = shown.texts.iter().map(|t| t.0.text.as_ref()).collect();
        assert_eq!(texts, ["first", "apart"]);
        assert_eq!(shown.strokes.len(), 3);
    });
}

/// A caption longer than its line starts with it and never runs into the price axis. Mutation: hang
/// it from the right end whatever the line's length — it lies over candles the line has not reached.
#[test]
fn a_caption_longer_than_its_line_starts_with_it() {
    let plot = PlotRect {
        left: 0.0,
        top: 0.0,
        right: 200.0,
        bottom: 100.0,
    };
    let left = |x0: f32, x1: f32| caption_place(((x0, 50.0), (x1, 50.0)), 60.0, 12.0, plot).left;
    assert_eq!(left(0.0, 200.0), 137.0);
    assert_eq!(left(80.0, 100.0), 80.0);
    assert_eq!(left(190.0, 200.0), 140.0);
}

/// A pan over a hole in the history, a cell squeezed to nothing and a chart without bars: none of
/// them panics, and only the last leaves the background to its owner. Mutation: give the empty
/// picture back whenever there is no scale — the chart blinks out over a hole.
#[gpui::test]
fn a_chart_without_a_plot_keeps_its_background(cx: &mut TestAppContext) {
    let mut unreadable = spec();
    unreadable.bars = unreadable
        .bars
        .iter()
        .map(|b| ChartCandle { low: 0.0, ..*b })
        .collect();
    unreadable.axes = true;
    with_chart(cx, unreadable, |chart, picture| {
        let bare = picture(bounds(400.0, 120.0));
        assert!(bare.background.is_some() && bare.quads.is_empty());

        chart.edit(|s| {
            *s = MiniChartSpec {
                axes: true,
                volume: true,
                ..spec()
            }
        });
        assert!(picture(bounds(20.0, 12.0)).quads.is_empty());

        chart.edit(|s| s.bars = Arc::default());
        assert!(picture(bounds(400.0, 120.0)).background.is_none());
    });
}
