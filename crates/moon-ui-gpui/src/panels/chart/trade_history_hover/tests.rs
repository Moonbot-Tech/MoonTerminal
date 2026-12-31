//! Layout regressions for the production trade card on a headless GPUI window.

use gpui::{
    Bounds, Context, InteractiveElement, IntoElement, ParentElement, Pixels, Render, Styled,
    TestAppContext, VisualTestContext, Window, div,
};
use moon_chart::trade_marks::ExitFill;
use moon_core::config::{Language, UiThemeMode};
use moon_core::db::{ChartTradeRecord, QuoteCurrency, ReportAxis};
use moon_ui::MoonTheme;

use super::{CARD_W, card_surface, clock, trade_row};
use crate::design;

/// Static selectors for the first, hovered and last pieces of a 25-fill trade.
const VISIBLE: [(usize, &str, [&str; 4]); 3] = [
    (
        0,
        "exit-0",
        ["exit-0-0", "exit-0-1", "exit-0-2", "exit-0-3"],
    ),
    (
        9,
        "exit-9",
        ["exit-9-0", "exit-9-1", "exit-9-2", "exit-9-3"],
    ),
    (
        24,
        "exit-24",
        ["exit-24-0", "exit-24-1", "exit-24-2", "exit-24-3"],
    ),
];
const START: i64 = 1_700_000_000_115;

/// Equal-sized fills yield 4% and +29.98 independently of the card's formatting code.
struct CardProbe;

impl Render for CardProbe {
    /// Exercise the actual surface, including its border, content padding and core caption.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonTheme::active_tokens(cx).palette;
        let record = ChartTradeRecord {
            core_uid: 7,
            record_id: 1,
            coin: "XALPHA".into(),
            buy_date: START / 1000 - 60,
            close_date: START / 1000 + 24 * 60,
            buy_ms: Some(START - 60_000),
            close_ms: Some(START + 24 * 60_000),
            sell_set_date: 0,
            sell_set_ms: None,
            buy_set_ms: None,
            corridor: None,
            buy_price: 1.204,
            sell_price: 1.2187,
            quantity: 50_000.0,
            is_short: false,
            emulator: false,
            // None: this fixture never came from a strategy store, and the hover row under
            // test asserts on the figures, not on the name's line.
            strategy: None,
            profit: Some(749.50),
            quote: Some(QuoteCurrency::usdt()),
            profit_pct: Some(1.2),
            report_uid: Some(10),
            strategy_id: None,
        };
        let exits: Vec<_> = (0..25)
            .map(|i| ExitFill {
                t_ms: START + i * 60_000,
                price: 1.2187,
                qty: 2000.0,
            })
            .collect();
        let row = trade_row(
            &record,
            &ReportAxis::identity_core_local(),
            START,
            p,
            Some("CORE_A".into()),
            &exits,
            false,
            false,
            Some(&[9]),
            cx,
        );
        div()
            .debug_selector(|| "exit-card".into())
            .w(design::ui_px(cx, CARD_W))
            .child(card_surface(vec![row], 0, p, cx))
    }
}

/// A row may wrap between whole cells but no cell may escape the row or overlap a sibling.
fn inside(parent: Bounds<Pixels>, child: Bounds<Pixels>) {
    assert!(
        child.size.width > gpui::px(0.0)
            && child.size.height > gpui::px(0.0)
            && child.origin.x >= parent.origin.x
            && child.origin.y >= parent.origin.y
            && child.right() <= parent.right()
            && child.bottom() <= parent.bottom(),
        "child {child:?} outside {parent:?}"
    );
}

/// Check the actual mono advances in each locale, including the heavier highlighted row.
fn probe() {
    crate::test_locale::warm();
    let mut cx = TestAppContext::single();
    cx.update(moon_ui::init);
    cx.update(|app| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.0),
            app,
        )
    });
    for language in Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        let window = cx.add_window(|_, _| CardProbe);
        let mut visual = VisualTestContext::from_window(window.into(), &cx);
        visual.update(|window, app| {
            let _ = window.draw(app);
        });
        let card = visual.debug_bounds("exit-card").expect("card laid out");
        assert_eq!(card.size.width, cx.update(|app| design::ui_px(app, CARD_W)));
        let mut bottom = card.origin.y;
        for (index, selector, cells) in VISIBLE {
            let row = visual.debug_bounds(selector).expect("fill row laid out");
            inside(card, row);
            assert!(row.origin.y >= bottom, "overlapping fill rows");
            bottom = row.bottom();
            let time = clock(START + index as i64 * 60_000, true, START);
            let mut prior: Option<Bounds<Pixels>> = None;
            for (name, value) in
                cells
                    .into_iter()
                    .zip([time.as_str(), "1.2187", "2000 · 4%", "+29.98"])
            {
                let cell = visual.debug_bounds(name).expect("fill cell laid out");
                inside(row, cell);
                if let Some(prev) = prior {
                    assert!(cell.origin.x >= prev.right() || cell.origin.y >= prev.bottom());
                }
                prior = Some(cell);
                let weight = if index == 9 { 600.0 } else { 400.0 };
                let width = cx.update(|app| design::mono_caption_text_width(app, value, weight));
                assert!(
                    f32::from(cell.size.width) + 0.01 >= width,
                    "{language:?} {name} clips {value}, needs {width}px, got {cell:?}"
                );
            }
        }
    }
    cx.quit();
}

/// Regressions in the preferred width, bar inset or number sizing would clip a fill.
#[test]
fn fills_fit_card_width_every_locale() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(probe)
        .expect("layout probe thread")
        .join()
        .expect("trade card layout");
}
