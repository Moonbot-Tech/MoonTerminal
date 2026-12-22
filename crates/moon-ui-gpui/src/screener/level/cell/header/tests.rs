//! What the line over a chart prints, and what gives way in a narrow cell.

use gpui::{
    Bounds, Context, Entity, IntoElement, ParentElement, Pixels, Render, Styled, TestAppContext,
    VisualTestContext, Window, div, px, size,
};
use moon_core::config::RulerDrag;
use moon_core::config::auto_figures::TfId;

use super::super::tests::{cell_on, near_levels, shown};
use super::super::{CellPlace, LevelCell, Shown};
use super::{distance_text, ruler_tip};
use crate::test_locale;

/// The distance is a size: which side the level is on is on the chart.
#[test]
fn the_distance_is_printed_without_a_sign() {
    let _locale = test_locale::force("en");
    let printed = |pct: &str, atr: Option<&str>| Some((pct.into(), atr.map(Into::into)));
    assert_eq!(
        distance_text((-0.42, Some(-1.337))),
        printed("0.42%", Some("· 1.34 ATR"))
    );
    assert_eq!(distance_text((0.0, None)), printed("0.00%", None));
    assert_eq!(distance_text((f64::NAN, None)), None);
}

/// The tip names the gesture the hotkey settings leave, and none where it is switched off.
///
/// Breakage: Shift written into the text, for a trader who has the ruler on Alt or has none.
#[test]
fn the_ruler_names_the_gesture_that_is_set() {
    let _locale = test_locale::force("en");
    assert!(ruler_tip(false, RulerDrag::Alt).contains("Alt + left drag"));
    let without = ruler_tip(false, RulerDrag::None);
    assert!(!without.contains("Shift") && !without.contains("%{") && !without.contains("Off"));
}

/// A cell at a width of its own.
struct Frame(Entity<LevelCell>, f32);

impl Render for Frame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(self.1)).h(px(160.0)).child(self.0.clone())
    }
}

/// The pieces of the header, and which of them stand on its line.
fn on_the_line(
    cx: &mut VisualTestContext,
    place: CellPlace,
    coin: &str,
    width: f32,
) -> Vec<&'static str> {
    let (cell, _, _) = cell_on(place, cx);
    let named = Shown {
        coin: coin.to_string().into(),
        ..shown("SOL", TfId::M5)
    };
    cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            cell.show(Some(named), cell.rows.clone(), cx);
            let mut read = near_levels(400);
            // Ten times the price of a day ago: as wide as a change gets.
            let now_ms = moon_core::util::time::now_unix_ms_i64();
            read.day_ago = vec![moon_core::market::ChartCandle {
                t_open_ms: (now_ms - 86_400_000 - 300_000) as f64,
                close: 40.0,
                ..read.bars.bars[0]
            }];
            cell.take(Some(read), now_ms, cx);
        });
    });
    let window = cx.open_window(size(px(900.0), px(300.0)), |_, _| Frame(cell, width));
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    for _ in 0..2 {
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
    }
    let bell = cx.debug_bounds("level-cell-bell").expect("the bell");
    assert!(
        bell.right() <= px(width),
        "the bell left the cell: {bell:?}"
    );
    let ruler = cx.debug_bounds("level-cell-ruler").expect("the ruler");
    assert!(ruler.right() <= bell.left(), "{ruler:?} {bell:?}");
    let line = |b: &Bounds<Pixels>| b.top() < bell.bottom() && b.right() <= ruler.left();
    [
        "level-cell-coin",
        "level-cell-tf",
        "level-cell-venue",
        "level-cell-change",
        "level-cell-distance",
        "level-cell-atr",
    ]
    .into_iter()
    .filter(|part| cx.debug_bounds(part).is_some_and(|b| line(&b)))
    .collect()
}

/// At the least width a cell is given the coin, its change and its distance are all there, whole:
/// the ATR gives way first, the timeframe of a coin with a long name after it. A wider cell has
/// everything.
///
/// Breakage: one row that shrinks its pieces together — a coin named `BROC…` beside a full ATR.
#[gpui::test]
fn a_narrow_header_keeps_the_coin_the_change_and_the_distance(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    cx.update(moon_ui::init);
    let cx = cx.add_empty_window();
    // The width a cell is given at least (`CELL_MIN`), in the headless text system: its glyphs are
    // 8.5 px wide where the terminal's face has 6.6.
    let least = 250.0 * 8.5 / 6.6;
    let kept = [
        "level-cell-coin",
        "level-cell-change",
        "level-cell-distance",
    ];
    for coin in ["SOL", "BROCCOLI714", "1000000MOGUSDT"] {
        let there = on_the_line(cx, CellPlace::Grid, coin, least);
        assert!(
            kept.iter().all(|part| there.contains(part)),
            "{coin}: {there:?}"
        );
        assert!(!there.contains(&"level-cell-atr"), "{coin}: {there:?}");
    }
    assert!(on_the_line(cx, CellPlace::Grid, "SOL", least).contains(&"level-cell-tf"));
    assert_eq!(
        on_the_line(cx, CellPlace::Grid, "SOL", 2.0 * least).len(),
        6
    );
}

/// In the preview the header over the charts names the coin; the least of four charts still says which
/// timeframe it is on and how far its price went.
#[gpui::test]
fn a_cell_of_the_preview_leaves_the_coin_to_the_header_above(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    cx.update(moon_ui::init);
    let cx = cx.add_empty_window();
    // Half of the narrowest preview, in the headless text system.
    let there = on_the_line(cx, CellPlace::Preview, "SOL", 150.0 * 8.5 / 6.6);
    assert!(!there.contains(&"level-cell-coin"), "{there:?}");
    for part in ["level-cell-tf", "level-cell-change"] {
        assert!(there.contains(&part), "{part}: {there:?}");
    }
}
