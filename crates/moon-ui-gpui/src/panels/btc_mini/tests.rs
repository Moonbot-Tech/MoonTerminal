// Explicit imports (not `use super::*`): the panel module re-exports `gpui::*`, whose `test`
// macro would shadow the built-in `#[test]`.
use super::facts::{self, Candidate, Held, RefChange};
use crate::design;
use gpui::{
    Context, IntoElement, ParentElement, Render, Styled, TestAppContext, VisualTestContext, Window,
    div, px,
};
use moon_core::config::UiThemeMode;
use moon_ui::MoonTheme;
use rust_i18n::t;

fn cand(core: u64, connected: bool, btc: Option<&str>) -> Candidate {
    Candidate {
        core,
        connected,
        btc_market: btc.map(str::to_string),
    }
}

/// The chart core wins when it is connected and lists BTC; otherwise the first such core in
/// workspace order; otherwise nothing.
#[test]
fn pick_prefers_chart_core_then_first_allowed_core_then_none() {
    let cores = [
        cand(1, false, Some("BTCUSDT")),
        cand(2, true, None),
        cand(3, true, Some("BTC-USDT")),
        cand(4, true, Some("BTCUSDC")),
    ];
    assert_eq!(
        facts::pick_btc(Some(4), &cores),
        Some((4, "BTCUSDC".to_string()))
    );
    // A disconnected or BTC-less chart core falls through to workspace order.
    assert_eq!(
        facts::pick_btc(Some(1), &cores),
        Some((3, "BTC-USDT".to_string()))
    );
    assert_eq!(
        facts::pick_btc(Some(2), &cores),
        Some((3, "BTC-USDT".to_string()))
    );
    assert_eq!(
        facts::pick_btc(
            None,
            &[cand(1, false, Some("BTCUSDT")), cand(2, true, None)]
        ),
        None
    );
}

/// One retain per pick: a switch releases the old and retains the new, an unchanged pick does
/// nothing, no BTC releases, and the panel's teardown gives back what it holds.
#[test]
fn retain_lifecycle_switch_none_and_drop() {
    let a = (1, "BTCUSDT".to_string());
    let b = (2, "BTCUSDT".to_string());
    let mut held = Held::default();
    assert_eq!(
        held.switch(Some(a.clone())),
        RefChange {
            release: None,
            retain: Some(a.clone())
        }
    );
    assert_eq!(held.switch(Some(a.clone())), RefChange::default());
    assert_eq!(
        held.switch(Some(b.clone())),
        RefChange {
            release: Some(a),
            retain: Some(b.clone())
        }
    );
    assert_eq!(
        held.switch(None),
        RefChange {
            release: Some(b.clone()),
            retain: None
        }
    );
    assert_eq!(held.take(), None);
    held.switch(Some(b.clone()));
    assert_eq!(held.take(), Some(b));
    assert_eq!(held.take(), None);
}

/// A tight price range still spans the drawable height: the line scales to what it observed.
#[test]
fn tight_range_line_fills_height() {
    let prices: Vec<f32> = (0..100).map(|k| 97_000.0 + (k % 7) as f32 * 0.5).collect();
    let h = 60.0;
    let pts = crate::panels::price_line::line_points(&prices, 240.0, h);
    let ys: Vec<f32> = pts.iter().map(|p| p.1).collect();
    let top = ys.iter().copied().fold(f32::INFINITY, f32::min);
    let bottom = ys.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let pad = h * 0.18;
    assert!((top - pad).abs() < 0.5, "top {top}");
    assert!((bottom - (h - pad)).abs() < 0.5, "bottom {bottom}");
}

/// Side padding of the panel body (`p_2`) and the caption's two gaps (`gap_2`) plus each figure's
/// inner gap (`gap_1`).
const CHROME: f32 = 2.0 * 8.0 + 2.0 * 8.0 + 2.0 * 4.0;

/// Lay out the real caption with the panel's padding and fractional losses.
struct CaptionProbe;

impl Render for CaptionProbe {
    /// Keep the natural height of the price as the reference for a complete line.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonTheme::active_tokens(cx).palette;
        let (price, hour, day) = facts::caption(45_376.0, Some(-0.5), Some(-2.0));
        div()
            .w(px(240.0))
            .p_2()
            .child(super::caption_row(price, hour, day, p, window, cx))
    }
}

/// Shrinking the caption to a font size cuts off decimal points even when all figures fit
/// horizontally. Check the full text line at 240 px in every language and both themes.
#[gpui::test]
fn btc_mini_states_fit_at_240px_light_and_dark(cx: &mut TestAppContext) {
    crate::test_locale::warm();
    cx.update(moon_ui::init);
    let (price, d1h, d24h) = facts::caption(123_456.7, Some(-12.34), Some(45.6));
    let mut misses = Vec::new();
    for mode in [UiThemeMode::Light, UiThemeMode::Dark] {
        cx.update(|app| {
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(mode, 1.0),
                app,
            )
        });
        for language in moon_core::config::Language::ALL {
            let _locale = crate::test_locale::force(language.code());
            let window = cx.add_window(|_, _| CaptionProbe);
            let mut visual = VisualTestContext::from_window(window.into(), cx);
            visual.update(|window, app| {
                let _ = window.draw(app);
            });
            let row = visual.debug_bounds("btc-mini-caption").expect("caption");
            let line = visual
                .debug_bounds("btc-mini-caption-price")
                .expect("price");
            assert!(
                line.size.height > px(0.0)
                    && row.top() <= line.top()
                    && row.bottom() >= line.bottom(),
                "caption {row:?} clips the price line {line:?}"
            );
            cx.update(|app| {
                let figure =
                    |f: &facts::Figure| f.as_ref().map_or("—".into(), |(t, _)| t.clone());
                let w = design::mono_body_text_width(app, &price, 400.0)
                    + design::ui_body_text_width(app, &t!("dock.coins.d1h"), 400.0)
                    + design::mono_body_text_width(app, &figure(&d1h), 400.0)
                    + design::ui_body_text_width(app, &t!("dock.coins.d24h"), 400.0)
                    + design::mono_body_text_width(app, &figure(&d24h), 400.0)
                    + CHROME;
                if w > 240.0 {
                    misses.push(format!("{}: caption needs {w:.1} px", language.code()));
                }
            });
            assert!(!t!("dock.btc_mini.empty").starts_with("dock."));
        }
    }
    misses.dedup();
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}

/// An unmeasured delta prints a dash, never a zero, by the same rule the Coins panel reads.
#[test]
fn caption_shows_unmeasured_delta_as_dash() {
    crate::test_locale::warm();
    let (_, d1h, d24h) = facts::caption(
        100.0,
        moon_core::market::measured_signed_delta(5.0, 0.0),
        moon_core::market::measured_signed_delta(5.0, 1.5),
    );
    assert_eq!(d1h, None);
    assert!(d24h.is_some());
    let text = super::caption_text("100", &d1h, &d24h);
    assert!(text.contains("—"));
}
