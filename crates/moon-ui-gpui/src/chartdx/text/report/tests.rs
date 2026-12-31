//! Run the real caption and cursor layout in a headless GPU text callback.

use super::super::{
    captions::CaptionGeomInput,
    cursor_labels::{CursorLabelFrame, CursorLabelTexts},
    labels::LabelText,
};
use super::{Alias, Field, Kind};
use crate::chartdx::{ChartEngine, PRIO_SELL_PCT, PRIO_STOP_PCT, PaneRender};
use gpui::{GpuCanvasTextContext, Styled, px};
use moon_core::config::{ChartLabelRow, ChartLabelsCfg, ChartTheme, LabelAlign, LabelZone};
use std::{cell::Cell, rc::Rc};

/// The differential oracle alone retains unredacted strings and public runs.
#[derive(Debug)]
pub(super) struct Run {
    pub(super) text: String,
    pub(super) rect: gpui::Bounds<gpui::Pixels>,
    pub(super) cover: Option<Kind>,
}

/// The test fails if the simulated canvas never reaches the independent text pass.
#[derive(Clone)]
struct Probe(Rc<Cell<bool>>);

impl gpui::Render for Probe {
    /// Leave space for every row so a missing caption cannot pass as a cropped one.
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::gpu_canvas(self.clone()).w(px(1000.)).h(px(600.))
    }
}

/// The live chart must not display a fabricated amount while the native reader is armed.
#[test]
fn private_slots_never_paint_a_number() {
    assert_eq!(super::SLOT.chars().count(), 8);
    for (priority, text) in [
        (super::PRIO_BUY, "71.25"),
        (super::PRIO_BUY, "71.25 [BUY]"),
        (super::PRIO_SELL_SIZE, "81234.5"),
    ] {
        let painted = super::order_text(text, priority, false);
        assert!(painted.starts_with(super::SLOT));
        assert!(!painted.chars().any(char::is_numeric), "{painted}");
    }
    assert_eq!(
        super::order_text("71.25 [X2]", super::PRIO_BUY, false),
        "········ [X2]"
    );
}

impl gpui::GpuCanvasDriver for Probe {
    /// Drive the same text callback as a GPU-only tick.
    fn frame(&mut self, _: gpui::GpuFrameInfo) -> gpui::GpuFrameDecision {
        gpui::GpuFrameDecision::RequestPresent
    }

    /// The differential oracle also checks that the market readouts remain public.
    fn prepare_text(&mut self, ctx: &mut GpuCanvasTextContext<'_>) -> anyhow::Result<()> {
        let first = collect(ctx, false)?;
        let second = collect(ctx, true)?;
        assert_eq!(first.len(), second.len());
        let mut private = 0;
        for (a, b) in first.iter().zip(&second) {
            assert_eq!(a.rect, b.rect);
            assert_eq!(a.cover, b.cover);
            if a.text == super::SLOT {
                assert_eq!(b.text, super::SLOT);
                assert!(matches!(a.cover, Some(Kind::Sum | Kind::Name(_))));
            } else {
                assert_eq!(a.cover.is_some(), a.text != b.text, "{}", a.text);
            }
            if a.cover.is_some() {
                private += 1;
            }
        }
        assert!(
            first
                .iter()
                .any(|r| r.cover == Some(Kind::Name(Alias::Core(7))))
        );
        assert!(
            first
                .iter()
                .any(|r| r.text == "EX_A" && r.cover == Some(Kind::Whole))
        );
        assert!(first.iter().any(|r| r.text == "10%" && r.cover.is_none()));
        for setup in ["3x", "cross"] {
            assert!(
                first.iter().any(|r| r.text == setup && r.cover.is_none()),
                "{first:?}"
            );
        }
        assert!(first.iter().any(|r| r.text == "420" && r.cover.is_none()));
        assert!(
            first
                .iter()
                .any(|r| r.text == "731" && r.cover == Some(Kind::Sum))
        );
        // The position return must have the same fixed slot as the four monetary fields.
        assert_eq!(
            first
                .iter()
                .filter(|r| r.text == super::SLOT && r.cover == Some(Kind::Sum))
                .count(),
            5
        );
        for amount in ["71.25", "82.25"] {
            assert!(
                first
                    .iter()
                    .any(|r| r.text == amount && r.cover == Some(Kind::Sum)),
                "{first:?}"
            );
        }
        for tag in ["[9]", "[X2]"] {
            let number = first.iter().find(|r| r.text == tag).expect("order number");
            assert_eq!(number.cover, None);
            assert!(
                first
                    .iter()
                    .filter(|r| r.cover.is_some())
                    .all(|r| r.rect.intersect(&number.rect).is_empty())
            );
        }
        assert!(private >= 8, "a missing private run: {first:?}");
        self.0.set(true);
        Ok(())
    }

    /// The caption list is independent of the platform graphics backend.
    fn draw(&mut self, _: &mut gpui::GpuCanvasDrawContext<'_>) -> anyhow::Result<()> {
        Ok(())
    }
}

/// Change the length of every private amount without moving its public neighbours.
fn collect(ctx: &mut GpuCanvasTextContext<'_>, second: bool) -> anyhow::Result<Vec<Run>> {
    let chart = ChartEngine::new(0., ChartTheme::default());
    let mut state = chart.state.borrow_mut();
    let mut cfg = ChartLabelsCfg::empty();
    let mut pane = PaneRender::new();
    pane.core = Some(7);
    pane.private_venue = true;
    let values = [
        (Field::Core, "CORE_A", "CORE_B_WITH_A_LONGER_NAME"),
        (Field::Venue, "EX_A", "EX_B"),
        (Field::OrderStrategy, "UNIT_11", "UNIT_12"),
        (Field::OpenPnlMoney, "1.2", "-123 456.78"),
        (Field::CoinBalance, "44.71", "123 456.78"),
        (Field::SessionProfit, "55.31", "-123 456.78"),
        (Field::LiqPrice, "63.25", "123 456.78"),
        (Field::Leverage, "3x", "3x"),
        (Field::MarginMode, "cross", "cross"),
        (Field::OpenPnlPct, "-1.55%", "+1234.56%"),
        (Field::Delta24h, "10%", "10%"),
        (Field::LastPrice, "150", "150"),
    ];
    for (row, (field, a, b)) in values.into_iter().enumerate() {
        cfg.rows[row] = ChartLabelRow::new(LabelZone::ChartTop, LabelAlign::Left);
        cfg.rows[row].visible = true;
        assert!(cfg.rows[row].push_part(field));
        pane.labels.texts.push(LabelText {
            row,
            part: 0,
            text: if second { b } else { a }.into(),
            sign: (field == Field::OpenPnlPct).then_some(if second {
                moon_core::util::fmt::DeltaSign::Positive
            } else {
                moon_core::util::fmt::DeltaSign::Negative
            }),
            ..Default::default()
        });
    }
    state.chart_labels = Rc::new(cfg);
    state.panes.push(pane);
    assert_eq!(state.report_text.runs.capacity(), 0);
    state.report_text.probe = Some(Vec::new());
    state.draw_pane_captions(
        ctx,
        0,
        CaptionGeomInput {
            pane_left: 0.,
            pane_right: 1000.,
            plot_left: 0.,
            plot_right: 800.,
            plot_top: 50.,
            plot_bottom: 550.,
            orderbook_enabled: false,
            orderbook_left: 0.,
            scale_factor: ctx.scale_factor(),
            volume_band_h: 0.,
            corner_strip_h: 0.,
        },
        gpui::black(),
    )?;
    state.draw_cursor_labels(
        ctx,
        0,
        &CursorLabelFrame {
            zone_left: 700.,
            cy: 300.,
            cross_x: Some(400.),
            gap: 5.,
            badge_bottom: None,
            pane_x: [0., 1000.],
            color: gpui::black(),
        },
        &CursorLabelTexts {
            order_size: Some(if second { "123 456.78" } else { "731" }.into()),
            depth: Some("420".into()),
            percent: Some("5%".into()),
        },
        &mut Vec::new(),
    )?;
    for (index, (priority, a, b)) in [
        (super::PRIO_BUY, "71.25 [9]", "123 456.78 [9]"),
        (super::PRIO_SELL_SIZE, "82.25", "123 456.78"),
        (super::PRIO_BUY, "[X2]", "[X2]"),
        (PRIO_SELL_PCT, "+10% [9]", "+10% [9]"),
    ]
    .into_iter()
    .enumerate()
    {
        state.panes[0]
            .order_labels
            .push(crate::chartdx::OrderLabel {
                uid: 9,
                price: 50.,
                text: if second { b } else { a }.into(),
                above: true,
                color: 0,
                priority,
                interacting: false,
                pinned: false,
                age: None,
                age_drawn: false,
            });
        if index == 0 {
            // The ordinary draw consumes just the original run, with no tag or amount measurement.
            let probe = state.report_text.probe.take();
            let cursor = state.text_run_cursor;
            let stored = state.report_text.runs.len();
            state.draw_order_label(ctx, 0, index, 550., 320., gpui::black())?;
            assert_eq!(state.text_run_cursor, cursor + 1);
            assert_eq!(state.report_text.runs.len(), stored);
            state.report_text.probe = probe;
        }
        state.draw_order_label(
            ctx,
            0,
            index,
            550.,
            320. + 30. * index as f32,
            gpui::black(),
        )?;
    }
    state.report_text.finish(ctx);
    Ok(state.report_text.probe.take().expect("recorded pass"))
}

/// Arming must override an unchanged canvas's Skip decision before GPUI reuses its old text.
#[test]
fn first_armed_tick_forces_a_resting_canvas_to_prepare() {
    use crate::chartdx::ChartCanvasDriver;
    use gpui::{AppContext as _, GpuCanvasDriver as _, GpuFrameDecision, GpuFrameInfo};
    crate::test_support::fixtures::on_visual_stack(|| {
        let mut app = gpui::TestAppContext::single();
        let handle = app.open_window(gpui::size(px(400.), px(240.)), |_, _| gpui::EmptyView);
        app.update_window(handle.into(), |_, window, cx| {
            let chart = ChartEngine::new(0., ChartTheme::default());
            let mut driver = ChartCanvasDriver {
                state: chart.state.clone(),
                data: std::rc::Weak::new(),
            };
            let info = GpuFrameInfo {
                now: std::time::Instant::now(),
                bounds: gpui::Bounds::new(gpui::point(px(0.), px(0.)), window.viewport_size()),
                scale_factor: window.scale_factor(),
                content_zoom: window.content_zoom(),
                presentable: true,
            };
            let _ = driver.frame(info);
            assert_eq!(driver.frame(info), GpuFrameDecision::Skip);
            assert!(!chart.state.borrow().report_text.recording());
            let capture = crate::problem_report::covers::arm(window, cx).unwrap();
            chart.report_text(window);
            assert_eq!(driver.frame(info), GpuFrameDecision::RequestPresent);
            assert!(chart.state.borrow().report_text.recording());
            chart.state.borrow_mut().report_text.invalidate();
            assert_eq!(
                capture.numbers.refusal(),
                Some(crate::problem_report::covers::Refusal::MissingFrame)
            );
        })
        .unwrap();
    });
}

/// Dropping a caption or concealing the depth beside the order amount both fail this test.
#[test]
fn chart_private_runs_keep_bounds_across_amount_lengths() {
    crate::test_support::fixtures::on_visual_stack(|| {
        let mut app = gpui::TestAppContext::single();
        let ran = Rc::new(Cell::new(false));
        let handle = app.open_window(gpui::size(px(1100.), px(700.)), |_, _| Probe(ran.clone()));
        let mut visual = gpui::VisualTestContext::from_window(handle.into(), &app);
        visual.simulate_frame();
        assert!(ran.get(), "chart text was not drawn");
    });
    for priority in [super::PRIO_BUY, super::PRIO_SELL_SIZE] {
        assert_eq!(super::order(priority, false), Some(Kind::Sum));
    }
    for priority in [PRIO_SELL_PCT, PRIO_STOP_PCT] {
        assert_eq!(super::order(priority, false), None);
    }
}
