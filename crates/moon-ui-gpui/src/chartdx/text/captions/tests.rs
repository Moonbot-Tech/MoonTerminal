//! The line rule: which captions share a line, and which share a column inside it.
//!
//! Explicit imports: the chartdx parent re-exports `gpui::*`, whose own `test` shadows the built-in
//! attribute and makes `#[test]` expand recursively.

use moon_core::config::{
    ChartLabelField, ChartLabelRow, ChartLabelsCfg, LabelAlign, LabelFlow, LabelZone,
};

use super::super::caption::CaptionGeom;
use super::super::labels::LabelText;
use super::fit::group_lines;
use super::model::{CaptionGeomInput, MAX_CAPTION_LINE_H, ZONE_PAD};
use super::zone::zone_start_y;

/// Synthetic modules cover every zone and alignment with five captions each.
fn row_plan_fixture() -> (ChartLabelsCfg, Vec<LabelText>) {
    let mut cfg = ChartLabelsCfg::empty();
    let mut texts = Vec::new();
    for (row, (zone, align)) in LabelZone::ALL
        .into_iter()
        .flat_map(|zone| LabelAlign::ALL.map(|align| (zone, align)))
        .enumerate()
    {
        cfg.rows[row] = ChartLabelRow::new(zone, align);
        for part in 0..5 {
            cfg.rows[row].push_part(ChartLabelField::Coin);
            texts.push(LabelText {
                row,
                part,
                text: format!("caption {row} {part}"),
                prefix: String::new(),
                reachable: false,
                venue: None,
                sign: None,
                color: None,
                bar: None,
                volume_menu: false,
                action: None,
            });
        }
    }
    (cfg, texts)
}

/// Prepare the chart through GPUI so the assertions see the same plates and control
/// rectangles as the renderer and the mouse hit test.
#[derive(Clone)]
struct OverlayProbe {
    ran: std::rc::Rc<std::cell::Cell<bool>>,
    slot: Option<moon_chart::view::Rect>,
    check: std::rc::Rc<dyn Fn(&mut gpui::GpuCanvasTextContext<'_>) -> anyhow::Result<()>>,
}

impl gpui::Render for OverlayProbe {
    /// Use the requested chart slot or the one measured by the 1100 by 760 dock test.
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::Styled as _;
        gpui::gpu_canvas(self.clone())
            .w(gpui::px(self.slot.map_or(638., |slot| slot.w)))
            .h(gpui::px(self.slot.map_or(460., |slot| slot.h)))
    }
}

impl gpui::GpuCanvasDriver for OverlayProbe {
    /// Request text preparation in the simulated frame.
    fn frame(&mut self, _: gpui::GpuFrameInfo) -> gpui::GpuFrameDecision {
        gpui::GpuFrameDecision::RequestPresent
    }

    /// Record completion only after all of the frame assertions ran.
    fn prepare_text(&mut self, ctx: &mut gpui::GpuCanvasTextContext<'_>) -> anyhow::Result<()> {
        (self.check)(ctx)?;
        self.ran.set(true);
        Ok(())
    }

    /// The published rectangles are available before backend-specific drawing.
    fn draw(&mut self, _: &mut gpui::GpuCanvasDrawContext<'_>) -> anyhow::Result<()> {
        Ok(())
    }
}

impl OverlayProbe {
    /// Exercise the shipped rows with synthetic values and an extra long name in the book strip.
    fn check_scale(
        ctx: &mut gpui::GpuCanvasTextContext<'_>,
        slot: Option<moon_chart::view::Rect>,
    ) -> anyhow::Result<()> {
        use super::super::labels::{ActionMark, LabelAction};
        use crate::chartdx::{ChartEngine, PaneRender};
        use moon_core::config::{ARB_PART_BASE, ChartLabelField as Field, ChartTheme};

        let chart = ChartEngine::new(0., ChartTheme::default());
        let mut state = chart.state.borrow_mut();
        let mut cfg = ChartLabelsCfg::default();
        let mut pane = PaneRender::new();
        let mut add = |field, value: &str| {
            let row = cfg
                .rows
                .iter()
                .position(|r| r.parts[0].field == field)
                .expect("shipped row");
            let venue = field == Field::ArbColumn;
            cfg.rows[row].plate = true;
            pane.labels.texts.push(LabelText {
                row,
                part: if venue { ARB_PART_BASE } else { 0 },
                text: value.into(),
                prefix: if venue {
                    "EX-XX ".into()
                } else {
                    String::new()
                },
                reachable: true,
                venue: venue.then(|| (3, String::new())),
                sign: None,
                color: None,
                bar: None,
                volume_menu: false,
                action: field
                    .action()
                    .map(|action| LabelAction::Market(ActionMark { action })),
            });
            row
        };
        let title = add(Field::Core, "CORE_A");
        let badge = add(Field::ScaleBadge, "10%");
        let venue = add(Field::ArbColumn, "1234.56789");
        let panic = add(Field::ActPanicSell, "Panic Sell");
        let cancel = add(Field::ActCancelBuy, "Cancel Buy");
        let strip = add(Field::Coin, &"CORE_B".repeat(12));
        cfg.rows[strip].parts[0].field = Field::Core;
        state.chart_labels = std::rc::Rc::new(cfg);
        state.panes.push(pane);
        if let Some(slot) = slot {
            use crate::chartdx::{BookLayout, pane_layout};
            use crate::persistence::chart_persist::PriceAxisPos;
            let areas = pane_layout(
                slot,
                BookLayout {
                    only: false,
                    enabled: true,
                    width_px: moon_core::config::book_width::DEFAULT,
                },
                true,
                PriceAxisPos::Left,
                None,
                1.,
                moon_chart::PRICE_AXIS_W,
            );
            let geom = CaptionGeomInput {
                pane_right: slot.w,
                plot_left: areas.plot.x,
                plot_right: areas.glass.x,
                plot_top: 0.,
                plot_bottom: areas.plot.h,
                orderbook_enabled: true,
                orderbook_left: areas.glass.x,
                ..plot_geom()
            };
            state.draw_pane_captions(ctx, 0, geom, gpui::black())?;
            let actions = &state.panes[0].action_rects;
            let button = |row| actions.iter().find(|r| r.row == row).expect("action");
            let (left, right) = (button(cancel), button(panic));
            assert!(left.x >= geom.plot_left && left.x + left.w < right.x);
            assert!(right.x + right.w <= geom.plot_right);
            // A truncated caption box still hosts a full MoonButton label.
            for (control, label) in [(left, "Cancel Buy"), (right, "Panic Sell")] {
                let text = super::super::measure_run_width(ctx, label, control.size);
                let required = text + super::model::ACTION_PLATE_W;
                assert!(control.w >= required, "{label}: {} < {required}", control.w);
                assert!(control.y >= geom.plot_top && control.y + control.h <= geom.plot_bottom);
            }
            return Ok(());
        }
        for len in (5..=53).step_by(3) {
            state.panes[0].labels.texts[0].text = "M".repeat(len);
            let geom = CaptionGeomInput {
                pane_right: 638.,
                plot_left: 56.,
                plot_right: 638. - 176.,
                orderbook_enabled: true,
                orderbook_left: 638. - 176.,
                ..plot_geom()
            };
            state.draw_pane_captions(ctx, 0, geom, gpui::black())?;
            let pane = &state.panes[0];
            let plates = &pane.caption_plates;
            assert!(plates[badge][2] > 0. && plates[strip][2] > 0., "{plates:?}");
            if len == 5 || len == 53 {
                assert_eq!(plates[title][2] > 0., len == 5);
            }
            assert_eq!(pane.action_rects.len(), 2);
            assert!(plates[venue][2] > 0.);
            let mut boxes: Vec<_> = plates.iter().copied().filter(|b| b[2] > 0.).collect();
            for button in &pane.action_rects {
                assert!(plates[venue][1] + plates[venue][3] <= button.y);
                boxes.push([button.x, button.y, button.w, button.h]);
            }
            for (i, &[x, y, w, h]) in boxes.iter().enumerate() {
                for &[a, b, c, d] in &boxes[..i] {
                    assert!(
                        x + w <= a || a + c <= x || y + h <= b || b + d <= y,
                        "title length {len}: {boxes:?}"
                    );
                }
            }
            if len == 5 {
                let venue_y = plates[venue][1];
                let button_y = pane.action_rects[0].y;
                let raised = CaptionGeomInput {
                    volume_band_h: 80.,
                    ..geom
                };
                state.draw_pane_captions(ctx, 0, raised, gpui::black())?;
                let pane = &state.panes[0];
                assert_eq!(pane.caption_plates[venue][1], venue_y - 80.);
                assert_eq!(pane.action_rects[0].y, button_y - 80.);
            }
        }

        // A saved comparison pane can put the two controls on different anchors.
        // Neither the edge nor the centre may spend the other one's space.
        state.panes[0]
            .labels
            .texts
            .retain(|entry| entry.action.is_some());
        for (a, b) in [
            (LabelAlign::Left, LabelAlign::Center),
            (LabelAlign::Center, LabelAlign::Right),
            (LabelAlign::Left, LabelAlign::Right),
        ] {
            let mut cfg = ChartLabelsCfg::default();
            cfg.rows[cancel].align = a;
            cfg.rows[panic].align = b;
            state.chart_labels = std::rc::Rc::new(cfg);
            let narrow = CaptionGeomInput {
                plot_left: 56.,
                plot_right: 268.,
                pane_right: 444.,
                orderbook_enabled: true,
                orderbook_left: 268.,
                ..plot_geom()
            };
            state.draw_pane_captions(ctx, 0, narrow, gpui::black())?;
            let pane = &state.panes[0];
            assert_eq!(pane.action_rects.len(), 2, "{a:?} and {b:?}");
            let button = |row| {
                pane.action_rects
                    .iter()
                    .find(|r| r.row == row)
                    .expect("reachable button")
            };
            let (left, right) = (button(cancel), button(panic));
            assert!(left.x >= narrow.plot_left && left.x + left.w <= right.x);
            assert!(right.x + right.w <= narrow.plot_right);
            for control in &pane.action_rects {
                assert!(control.w >= 40., "a distinct hit area must survive");
            }
        }
        Ok(())
    }
}

/// Run a chart geometry assertion in a real GPUI text pass without a GPU device.
fn check_overlay(check: fn(&mut gpui::GpuCanvasTextContext<'_>) -> anyhow::Result<()>) {
    check_overlay_in(gpui::size(gpui::px(1100.), gpui::px(760.)), None, check);
}

/// The same pass in a window of the given size, with the chart in the given slot.
fn check_overlay_in(
    window: gpui::Size<gpui::Pixels>,
    slot: Option<moon_chart::view::Rect>,
    check: impl Fn(&mut gpui::GpuCanvasTextContext<'_>) -> anyhow::Result<()> + Send + 'static,
) {
    crate::test_support::fixtures::on_visual_stack(move || {
        let mut app = gpui::TestAppContext::single();
        let ran = std::rc::Rc::new(std::cell::Cell::new(false));
        let window = app.open_window(window, |_, _| OverlayProbe {
            ran: ran.clone(),
            slot,
            check: std::rc::Rc::new(check),
        });
        let mut visual = gpui::VisualTestContext::from_window(window.into(), &app);
        visual.simulate_frame();
        assert!(ran.get(), "GPUI must prepare the chart overlays");
    });
}

/// Catch collisions across the width where the centre title begins to crowd the scale.
#[test]
fn live5_chart_labels_clear_the_scale_badge_at_1100_by_760() {
    check_overlay(|ctx| OverlayProbe::check_scale(ctx, None));
}

/// Prepare the shipped venue, eye and book controls on a fresh ladder with a nonzero pane origin.
fn book_frame(
    ctx: &mut gpui::GpuCanvasTextContext<'_>,
    mut cfg: ChartLabelsCfg,
) -> anyhow::Result<crate::chartdx::PaneRender> {
    use super::super::labels::{ActionInputs, LabelInputs};
    use crate::chartdx::{ChartEngine, PaneRender};
    use moon_core::config::{ChartLabelField as Field, ChartTheme};
    use moon_core::data::{LadderGrid, LadderRow};
    use moon_core::market::{ArbQuote, ArbVenue};

    let chart = ChartEngine::new(
        0.,
        ChartTheme {
            bg: [255, 255, 255],
            label_font_delta: 0.,
            readout_border_px: 2.,
            ..Default::default()
        },
    );
    let mut state = chart.state.borrow_mut();
    for row in &mut cfg.rows {
        row.visible = matches!(
            row.parts[0].field,
            Field::ActAutoFigures | Field::ArbColumn | Field::ActTempBan | Field::Coin
        );
    }
    state.chart_labels = std::rc::Rc::new(cfg);
    let mut pane = PaneRender::new();
    pane.active = true;
    let sf = ctx.scale_factor() / ctx.content_zoom();
    state.pixel_scale = sf;
    pane.pane_bounds = [10., 50., 620., 400.].map(|v| v * sf);
    pane.view.bounds = [10., 50., 400., 400.].map(|v| v * sf);
    pane.orderbook_enabled = true;
    pane.orderbook_view.bounds = [410., 50., 220., 400.].map(|v| v * sf);
    let tick = 0.00001;
    pane.orderbook_view.view_price0 = 0.5 * tick as f32;
    pane.orderbook_view.price_to_px = 20. * sf / tick as f32;
    pane.ladder_grid = Some(LadderGrid { tick, step: 1 });
    pane.ladder_rows = (1..=20)
        .map(|index| LadderRow {
            price: f64::from(index) * tick,
            notional: 100.,
            is_ask: index > 10,
        })
        .collect();
    super::super::format_ladder_labels(&pane.ladder_rows, tick, &mut pane.ladder_labels);
    let inputs = LabelInputs {
        ticker: "UNIT".into(),
        core_name: "CORE_A".into(),
        venue: "EX-XX".into(),
        actions: ActionInputs {
            live: true,
            allowed: true,
            favorite: Some(false),
            ..Default::default()
        },
        arb: [(4, 101.25), (9, 99.5)]
            .map(|(code, price)| ArbQuote {
                venue: ArbVenue::from_code(code),
                dex_name: String::new(),
                price,
                my_price: 100.,
                spread_pct: price - 100.,
                deposit_blocked: false,
                withdraw_blocked: false,
            })
            .into(),
        ..Default::default()
    };
    pane.labels
        .update(&state.chart_labels, &Default::default(), inputs);
    state.panes.push(pane);
    state.prepare_text(ctx)?;
    Ok(state.panes.pop().expect("prepared pane"))
}

/// A roster with both actionable venues at the end and, optionally, the two live controls.
fn venue_fixture(cfg: &mut ChartLabelsCfg, trading: bool) -> crate::chartdx::PaneRender {
    use super::super::labels::{ActionMark, LabelAction};
    use crate::chartdx::PaneRender;
    use moon_core::config::{ARB_PART_BASE, ChartLabelField as Field, FILTER_HEADER_PART};

    let mut pane = PaneRender::new();
    for (row, module) in cfg.rows.iter_mut().enumerate() {
        let field = module.parts[0].field;
        let count = match field {
            Field::ArbColumn => 11,
            Field::ActCancelBuy | Field::ActPanicSell if trading => 1,
            Field::StrategyFilters | Field::SessionPnl | Field::ActAutoFigures => 1,
            _ => continue,
        };
        module.plate = true;
        for code in 0..count {
            let venue = field == Field::ArbColumn;
            pane.labels.texts.push(LabelText {
                row,
                part: match field {
                    Field::ArbColumn => ARB_PART_BASE + usize::from(code),
                    Field::StrategyFilters => FILTER_HEADER_PART,
                    _ => 0,
                },
                text: match field {
                    Field::ActCancelBuy => "Cancel Buy",
                    Field::ActPanicSell => "Panic Sell",
                    Field::ActAutoFigures => "x",
                    _ => "100.25",
                }
                .into(),
                prefix: if venue {
                    format!("EX-{code} ")
                } else {
                    String::new()
                },
                venue: venue.then(|| (code, String::new())),
                reachable: matches!(code, 8 | 10),
                action: field
                    .action()
                    .map(|action| LabelAction::Market(ActionMark { action })),
                sign: None,
                color: None,
                bar: None,
                volume_menu: false,
            });
        }
    }
    pane
}

/// Bottom anchoring must leave the eye and the first actionable prices below the top captions.
#[test]
fn short_pane_fits_venues_below_captions_and_keeps_the_eye() {
    check_overlay(|ctx| {
        use moon_core::config::ChartLabelField as Field;
        let chart = crate::chartdx::ChartEngine::new(0., Default::default());
        let mut state = chart.state.borrow_mut();
        let mut cfg = ChartLabelsCfg::default();
        state.panes.push(venue_fixture(&mut cfg, false));
        state.chart_labels = std::rc::Rc::new(cfg);
        for height in [206., 92., 470.] {
            let geom = CaptionGeomInput {
                plot_bottom: plot_geom().plot_top + height,
                corner_strip_h: 12.,
                ..plot_geom()
            };
            state.draw_pane_captions(ctx, 0, geom, gpui::black())?;
            let pane = &state.panes[0];
            let bottom = [Field::StrategyFilters, Field::SessionPnl]
                .map(|field| {
                    let row = state
                        .chart_labels
                        .rows
                        .iter()
                        .position(|r| r.parts[0].field == field)
                        .unwrap();
                    let [_, y, w, h] = pane.caption_plates[row];
                    assert!(w > 0. && h > 0.);
                    y + h
                })
                .into_iter()
                .fold(0., f32::max);
            let eye = pane.action_rects.first().expect("reachable eye");
            assert!(eye.y >= bottom && eye.y + eye.h <= geom.plot_bottom);
            let codes: Vec<_> = pane.arb_hits.iter().map(|hit| hit.code).collect();
            for hit in &pane.arb_hits {
                assert!(hit.y >= bottom && hit.y >= eye.y + eye.h);
                assert!(hit.y + hit.h <= geom.plot_bottom);
            }
            if height == 206. {
                assert!((2..11).contains(&codes.len()));
                assert_eq!(&codes[..2], &[8, 10]);
            } else if height == 92. {
                assert!(codes.is_empty());
            } else {
                assert_eq!(codes, (0..11).collect::<Vec<_>>());
            }
        }
        Ok(())
    });
}

/// A short roster must leave the eye usable even with a trading pair in its own band or beside it.
#[test]
fn short_pane_fits_venues_around_controls_in_main_and_comparison() {
    check_overlay(|ctx| {
        use moon_core::config::{ChartAction, ChartLabelField as Field};
        for (mut cfg, align, height) in [
            (ChartLabelsCfg::default(), LabelAlign::Left, 200.),
            (ChartLabelsCfg::default(), LabelAlign::Right, 130.),
            (ChartLabelsCfg::compare_default(), LabelAlign::Right, 150.),
        ] {
            for row in &mut cfg.rows {
                if matches!(
                    row.parts[0].field,
                    Field::ActCancelBuy | Field::ActPanicSell
                ) {
                    row.align = align;
                }
            }
            let chart = crate::chartdx::ChartEngine::new(0., Default::default());
            let mut state = chart.state.borrow_mut();
            state.panes.push(venue_fixture(&mut cfg, true));
            state.chart_labels = std::rc::Rc::new(cfg);
            let geom = CaptionGeomInput {
                plot_left: 56.,
                plot_right: 268.,
                pane_right: 444.,
                orderbook_enabled: true,
                orderbook_left: 268.,
                plot_bottom: plot_geom().plot_top + height,
                ..plot_geom()
            };
            state.draw_pane_captions(ctx, 0, geom, gpui::black())?;
            let pane = &state.panes[0];
            assert_eq!(pane.action_rects.len(), 3, "height {height}");
            let eye = pane
                .action_rects
                .iter()
                .find(|r| r.mark.action == ChartAction::AutoFigures)
                .unwrap();
            for button in pane
                .action_rects
                .iter()
                .filter(|r| r.mark.action != ChartAction::AutoFigures)
            {
                assert!(
                    eye.y + eye.h <= button.y
                        || button.y + button.h <= eye.y
                        || eye.x + eye.w <= button.x
                );
            }
            let codes: Vec<_> = pane.arb_hits.iter().map(|hit| hit.code).collect();
            if height == 130. {
                assert!(codes.is_empty());
            } else {
                assert!(codes.starts_with(&[8, 10]), "{codes:?} at {height}");
                for hit in &pane.arb_hits {
                    assert!(hit.y + hit.h <= eye.y || hit.y >= eye.y + eye.h);
                    for (row, module) in state.chart_labels.rows.iter().enumerate() {
                        if matches!(
                            module.parts[0].field,
                            Field::StrategyFilters | Field::SessionPnl
                        ) {
                            let [_, y, w, h] = pane.caption_plates[row];
                            assert!(w > 0. && y + h <= hit.y);
                        }
                    }
                }
            }
        }
        Ok(())
    });
}

/// A soft plate lets vertical candles and grid lines cut through names and digits.
#[test]
fn venue_list_blocks_rules_across_the_whole_column() {
    check_overlay(|ctx| {
        let pane = book_frame(ctx, ChartLabelsCfg::default())?;
        assert_eq!(pane.arb_hits.len(), 2);
        let [band] = pane.column_bands.as_slice() else {
            panic!("expected one venue column")
        };
        let [x, y, w, h] = band.rect;
        let sf = ctx.scale_factor() / ctx.content_zoom();
        let [left, top, width, height] = pane.caption_plates[band.row].map(|v| v / sf);
        assert!(left < x && top < y && left + width > x + w && top + height > y + h);
        let plate = pane
            .readout_rects
            .iter()
            .find(|r| r.dst == pane.caption_plates[band.row])
            .expect("venue plate in the GPU readout batch");
        assert_eq!(plate.bg, [1.; 4], "no underlying rule may show through");
        assert_eq!(plate.m[0], 0., "no stroke inside the text box");
        assert!(pane.action_rects.iter().any(|button| {
            button.mark.action == moon_core::config::ChartAction::AutoFigures
                && button.y + button.h <= y
        }));
        Ok(())
    });
}

/// The first frame must reserve the close, star and lock before shaping any ladder price.
#[test]
fn ladder_prices_clear_the_book_controls() {
    check_overlay(|ctx| {
        let pane = book_frame(ctx, ChartLabelsCfg::default())?;
        let buttons: Vec<_> = pane.action_rects.iter().filter(|b| b.x >= 410.).collect();
        assert_eq!(buttons.len(), 2);
        let mut shown = Vec::new();
        // A fresh run pool has one price in each odd slot of a drawn grid row.
        for index in 1..=20 {
            assert!(
                pane.ladder_runs
                    .get(index * 2)
                    .is_some_and(|run| run.is_cached()),
                "right-side controls must leave volume {index} visible"
            );
            if pane
                .ladder_runs
                .get(index * 2 + 1)
                .is_some_and(|run| run.is_cached())
            {
                let center = 460. - index as f32 * 20.;
                let (top, bottom) = (center - 7.75, center + 7.75);
                assert!(top >= 75., "price {index} touches the 22 px close at y=53");
                for button in &buttons {
                    assert!(
                        bottom <= button.y || top >= button.y + button.h,
                        "price {index} touches {:?}",
                        button.mark
                    );
                }
                shown.push(index);
            }
        }
        assert_eq!(shown, (3..=18).collect::<Vec<_>>(), "keep the clear rows");
        Ok(())
    });
}

/// A readout at the book edge must hide just the ladder text it covers, for its own frame.
#[test]
fn cursor_plates_mask_ladder_text_only_where_they_land() {
    check_overlay(|ctx| {
        use crate::chartdx::{ChartEngine, CursorState};
        use moon_core::config::{CursorLabel, CursorLabelSpot};

        let mut pane = book_frame(ctx, ChartLabelsCfg::default())?;
        let chart = ChartEngine::new(0., Default::default());
        let mut state = chart.state.borrow_mut();
        let sf = ctx.scale_factor() / ctx.content_zoom();
        state.pixel_scale = sf;
        state.label_font_delta = 0.;
        pane.view.price_to_px = pane.orderbook_view.price_to_px;
        pane.view.view_price0 = pane.orderbook_view.view_price0;
        pane.view.time_to_px = 1.;
        pane.cached_last_price = Some(0.00009);
        pane.prospective_usd = Some(1234.);
        pane.orderbook_levels.push(moon_core::data::BookDepthPoint {
            price: 0.0001,
            qty: 100.,
            cum_qty: 100.,
            notional: 0.01,
            cum_notional: 0.01,
            is_ask: true,
        });
        state.panes.push(pane);
        for label in CursorLabel::DEFAULT_ORDER {
            for other in CursorLabel::DEFAULT_ORDER {
                state.panes[0]
                    .cursor_labels
                    .set_spot(other, CursorLabelSpot::Hidden);
            }
            state.panes[0]
                .cursor_labels
                .set_spot(label, CursorLabelSpot::BookAbove);
            for (x, y) in [(200., 260.), (470., 260.), (470., 340.)] {
                state.cursor = Some(CursorState {
                    pane: 0,
                    local: [x * sf, y * sf],
                });
                // A fresh cache records only the slots drawn in this pass.
                state.panes[0].ladder_runs.clear();
                state.prepare_text(ctx)?;
                let pane = &state.panes[0];
                let cached = |slot: usize| pane.ladder_runs[slot].is_cached();
                // The line at y=260 puts the plate over row 11 (centre y=240).
                if y == 260. {
                    assert!(
                        pane.label_placed
                            .iter()
                            .any(|p| p.solid && p.x >= 410. && p.y < y)
                    );
                }
                assert_eq!(cached(22), y != 260., "{label:?} at {x},{y}");
                assert!(cached(23), "uncovered price");
                assert!(cached(18), "uncovered volume");
            }
        }
        // A plate following the pointer can also cover the opposite column.
        state.panes[0].cursor_labels.percent = CursorLabelSpot::CrossLeftAbove;
        state.cursor = Some(CursorState {
            pane: 0,
            local: [625. * sf, 260. * sf],
        });
        state.panes[0].ladder_runs.clear();
        state.prepare_text(ctx)?;
        assert!(state.panes[0].ladder_runs[22].is_cached());
        assert!(!state.panes[0].ladder_runs[23].is_cached());

        // The optional after-volumes anchor must already know the width on its first frame.
        state.panes[0].cursor_labels.percent = CursorLabelSpot::AfterVolumesAbove;
        state.panes[0].ladder_runs.clear();
        state.prepare_text(ctx)?;
        assert!(
            state.panes[0]
                .label_placed
                .iter()
                .any(|p| p.solid && p.x > 420.)
        );

        state.cursor = None;
        // Without a cursor, the same column can still hold an order or current-price readout.
        let pane = &mut state.panes[0];
        pane.orderbook_labels.push(crate::chartdx::OrderBookLabel {
            uid: 1,
            interacting: false,
            price: 0.0001,
            short: false,
            notional: Some(125.),
        });
        pane.price_level = Some(moon_chart::layers::LineInstance {
            price: 0.00014,
            color: [1.; 4],
            style: 1.,
            thickness: 1.,
        });
        pane.price_level_caption =
            Some((moon_core::config::PriceLevelLabel::Book, "0.00014".into()));
        pane.ladder_runs.clear();
        state.prepare_text(ctx)?;
        let pane = &mut state.panes[0];
        for index in [11, 15] {
            assert!(!pane.ladder_runs[2 * index].is_cached());
            assert!(pane.ladder_runs[2 * index + 1].is_cached());
        }
        pane.orderbook_labels.clear();
        pane.price_level = None;
        pane.price_level_caption = None;

        // A collapsed comparison pane has no plot, but the ghost uses the same book labels.
        state.ghost_price = Some(0.0001);
        state.panes[0].view.bounds[2] = 0.;
        state.panes[0].cursor_labels.percent = CursorLabelSpot::BookAbove;
        state.panes[0].ladder_runs.clear();
        state.prepare_text(ctx)?;
        assert!(!state.panes[0].ladder_runs[22].is_cached());
        assert!(state.panes[0].ladder_runs[23].is_cached());
        Ok(())
    });
}

/// Reducing the native minimum must not squeeze Cancel Buy into Panic Sell beside the coin rail.
#[test]
fn group_window_minimum_keeps_both_chart_actions_readable() {
    use crate::design;
    use crate::panels::ExchangeBooksPanel;
    use crate::persistence::panel_meta::min_extent;
    use crate::window::group_window::{GROUP_WINDOW_MIN_H, GROUP_WINDOW_MIN_W};
    use gpui::{px, size};
    let bounds = size(px(GROUP_WINDOW_MIN_W), px(GROUP_WINDOW_MIN_H));
    // Check the collapsed book tab beside the 18% rail and the full two-sided dock.
    // Each split consumes a six-pixel handle, the chart frame one pixel per side.
    for width in [
        (GROUP_WINDOW_MIN_W - 6.) * 0.82,
        GROUP_WINDOW_MIN_W - min_extent("Coins") - ExchangeBooksPanel::MIN_WIDTH - 12.,
    ] {
        let slot = moon_chart::view::Rect {
            x: 0.,
            y: 0.,
            w: width - 2.,
            h: GROUP_WINDOW_MIN_H
                - design::HEADER_TOP_H
                - design::TOOLBAR_H
                - design::STATUS_H
                - min_extent("Orders"),
        };
        check_overlay_in(bounds, Some(slot), move |ctx| {
            OverlayProbe::check_scale(ctx, Some(slot))
        });
    }
}

/// Comparison headers reach below the close button even when their backing is disabled.
#[test]
fn ladder_prices_clear_comparison_captions_without_plates() {
    check_overlay(|ctx| {
        let mut cfg = ChartLabelsCfg::compare_default();
        for row in &mut cfg.rows {
            row.plate = false;
        }
        let pane = book_frame(ctx, cfg)?;
        // The third price is at y=100, below the close and inside the instrument block.
        let cached = |slot: usize| {
            pane.ladder_runs
                .get(slot)
                .is_some_and(|run| run.is_cached())
        };
        assert!(cached(18 * 2), "the volume is clear of the header");
        assert!(!cached(18 * 2 + 1), "the price would overwrite the header");
        assert!(cached(16 * 2 + 1), "the price below the header must remain");
        Ok(())
    });
}

/// Measures grouping and row construction against cloning pristine rows in the test profile.
#[test]
#[ignore]
fn caption_row_plan_bench() {
    use std::{hint::black_box, time::Instant};
    let engine = crate::chartdx::ChartEngine::new(
        1_700_000_000_000.0,
        moon_core::config::ChartTheme::default(),
    );
    let data = engine.data.borrow();
    let state = data.render.borrow();
    let (cfg, texts) = row_plan_fixture();
    assert_eq!(texts.len(), 60);
    let cfg = std::rc::Rc::new(cfg);
    let mut cache = None;
    super::RowPlanCache::working_rows(&mut cache, 1, &cfg, state.label_font_px(), |zone, align| {
        state.collect_rows(&cfg, &texts, zone, align)
    });
    let start = Instant::now();
    let mut rebuild_calls = 0;
    for _ in 0..10_000 {
        for zone in LabelZone::ALL {
            for align in LabelAlign::ALL {
                black_box(state.collect_rows(&cfg, &texts, zone, align));
                rebuild_calls += 1;
            }
        }
    }
    let rebuild = start.elapsed();
    let mut cached_builder_calls = 0;
    let start = Instant::now();
    for _ in 0..10_000 {
        black_box(super::RowPlanCache::working_rows(
            &mut cache,
            1,
            &cfg,
            state.label_font_px(),
            |zone, align| {
                cached_builder_calls += 1;
                state.collect_rows(&cfg, &texts, zone, align)
            },
        ));
    }
    let cached = start.elapsed();
    assert_eq!(rebuild_calls, 120_000);
    assert_eq!(cached_builder_calls, 0);
    println!(
        "caption_row_plan_bench test profile: REBUILD {rebuild:?} builder_calls={rebuild_calls}; CACHED {cached:?} builder_calls={cached_builder_calls}"
    );
}

/// A stable key must skip the production builder on the second pass.
#[test]
fn row_plan_reused_while_key_unchanged() {
    let engine = crate::chartdx::ChartEngine::new(0.0, moon_core::config::ChartTheme::default());
    let data = engine.data.borrow();
    let state = data.render.borrow();
    let (cfg, texts) = row_plan_fixture();
    let cfg = std::rc::Rc::new(cfg);
    let mut cache = None;
    let mut calls = 0;
    for pass in 0..2 {
        let before = calls;
        super::RowPlanCache::working_rows(&mut cache, 1, &cfg, 11.5, |zone, align| {
            calls += 1;
            state.collect_rows(&cfg, &texts, zone, align)
        });
        assert_eq!(calls - before, if pass == 0 { 12 } else { 0 });
    }
}

/// Each grouping or styling key input independently invalidates the plan.
#[test]
fn row_plan_rebuilt_on_generation_cfg_or_font_change() {
    let engine = crate::chartdx::ChartEngine::new(0.0, moon_core::config::ChartTheme::default());
    let data = engine.data.borrow();
    let state = data.render.borrow();
    let (cfg, texts) = row_plan_fixture();
    let cfg = std::rc::Rc::new(cfg);
    let replacement = std::rc::Rc::new((*cfg).clone());
    let mut cache = None;
    for (generation, cfg, font) in [
        (1, &cfg, 11.5),
        (2, &cfg, 11.5),
        (2, &replacement, 11.5),
        (2, &replacement, 12.5),
    ] {
        let mut calls = 0;
        super::RowPlanCache::working_rows(&mut cache, generation, cfg, font, |zone, align| {
            calls += 1;
            state.collect_rows(cfg, &texts, zone, align)
        });
        assert_eq!(calls, 12);
    }
}

/// A short pane must not permanently discard filter entries from the cached plan.
#[test]
fn filter_rows_survive_short_then_tall_pane() {
    let _locale = crate::test_locale::force("en");
    let engine = crate::chartdx::ChartEngine::new(0.0, moon_core::config::ChartTheme::default());
    let data = engine.data.borrow();
    let state = data.render.borrow();
    let mut cfg = ChartLabelsCfg::empty();
    cfg.rows[0] = moon_core::config::strategy_filters_row();
    let cfg = std::rc::Rc::new(cfg);
    let view = std::rc::Rc::new(moon_core::config::ArbViewCfg::default());
    let mut labels = super::super::labels::LabelState::default();
    labels.update(
        &cfg,
        &view,
        super::super::labels::LabelInputs {
            filter_lines: vec!["first".into(), "second".into(), "third".into()],
            ..Default::default()
        },
    );
    let mut cache = None;
    let mut short = super::RowPlanCache::working_rows(
        &mut cache,
        labels.generation,
        &cfg,
        state.label_font_px(),
        |zone, align| state.collect_rows(&cfg, &labels.texts, zone, align),
    );
    let cell = short
        .iter_mut()
        .flatten()
        .flat_map(|rows| rows.iter_mut())
        .flat_map(|row| row.cells.iter_mut())
        .find(|cell| cell.items.len() == 4)
        .expect("header and three entries");
    assert!(cell.fit_filter_header(&labels.texts, cell.items[0].block_h() * 2.0));
    assert_eq!(cell.items.len(), 2);
    let mut tall = super::RowPlanCache::working_rows(
        &mut cache,
        labels.generation,
        &cfg,
        state.label_font_px(),
        |_, _| panic!("same key must reuse"),
    );
    let cell = tall
        .iter_mut()
        .flatten()
        .flat_map(|rows| rows.iter_mut())
        .flat_map(|row| row.cells.iter_mut())
        .find(|cell| cell.items.len() == 4)
        .expect("all entries survive");
    assert!(!cell.fit_filter_header(&labels.texts, 1000.0));
    assert_eq!(cell.items.len(), 4);
}

/// Wrapped working items must not carry narrow-pane line counts or wrap indices into a wide pane.
#[test]
fn narrow_then_wide_pane_reuses_pristine_rows() {
    let engine = crate::chartdx::ChartEngine::new(0.0, moon_core::config::ChartTheme::default());
    let data = engine.data.borrow();
    let state = data.render.borrow();
    let (cfg, texts) = row_plan_fixture();
    let cfg = std::rc::Rc::new(cfg);
    let mut cache = None;
    let mut narrow = super::RowPlanCache::working_rows(&mut cache, 1, &cfg, 11.5, |zone, align| {
        state.collect_rows(&cfg, &texts, zone, align)
    });
    for item in narrow
        .iter_mut()
        .flatten()
        .flat_map(|rows| rows.iter_mut())
        .flat_map(|row| row.cells.iter_mut())
        .flat_map(|cell| cell.items.iter_mut())
    {
        item.lines = 3;
        item.wrap_ix = 42;
    }
    let wide = super::RowPlanCache::working_rows(&mut cache, 1, &cfg, 11.5, |_, _| {
        panic!("same key must reuse")
    });
    let items: Vec<_> = wide
        .iter()
        .flatten()
        .flat_map(|rows| rows.iter())
        .flat_map(|row| row.cells.iter())
        .flat_map(|cell| cell.items.iter())
        .collect();
    assert_eq!(items.len(), 60);
    assert!(
        items
            .iter()
            .all(|item| item.lines == 1 && item.wrap_ix == usize::MAX)
    );
}

/// Treating the filters header like an ordinary name places it beside the lines instead of
/// above them; retaining hidden texts prevents the following module from reclaiming height.
#[test]
fn filter_header_and_lines_share_one_stack() {
    let _locale = crate::test_locale::force("en");
    use super::super::labels::{LabelInputs, LabelState};
    use std::rc::Rc;
    let mut cfg = ChartLabelsCfg::empty();
    cfg.rows[0] = moon_core::config::strategy_filters_row();
    cfg.rows[0].flow = LabelFlow::Row;
    cfg.rows[1] = ChartLabelRow::new(LabelZone::ChartTop, LabelAlign::Left);
    cfg.rows[1].push_part(ChartLabelField::Coin);
    let inputs = LabelInputs {
        ticker: "BTC".into(),
        filter_lines: vec!["first".into(), "second".into()],
        ..Default::default()
    };
    let view = Rc::new(moon_core::config::ArbViewCfg::default());
    let mut state = LabelState::default();
    state.update(&Rc::new(cfg.clone()), &view, inputs.clone());
    assert_eq!(
        group_lines(&cfg, &state.texts, LabelZone::ChartTop, LabelAlign::Left),
        vec![vec![vec![0, 1, 2]], vec![vec![3]]]
    );
    cfg.rows[0].collapsed = true;
    state.update(&Rc::new(cfg.clone()), &view, inputs);
    assert_eq!(
        group_lines(&cfg, &state.texts, LabelZone::ChartTop, LabelAlign::Left),
        vec![vec![vec![0]], vec![vec![1]]]
    );
}

/// The shape that prompted the two axes: a scale badge, then a two-caption delta module, both in
/// the plot's top band and pushed right.
fn cfg(deltas_flow: LabelFlow, deltas_placement: LabelFlow) -> ChartLabelsCfg {
    let mut cfg = ChartLabelsCfg::empty();
    let mut badge = ChartLabelRow::new(LabelZone::ChartTop, LabelAlign::Right);
    badge.push_part(ChartLabelField::ScaleBadge);
    let mut deltas = ChartLabelRow::new(LabelZone::ChartTop, LabelAlign::Right);
    deltas.push_part(ChartLabelField::Delta1h);
    deltas.push_part(ChartLabelField::Delta24h);
    deltas.flow = deltas_flow;
    deltas.placement = deltas_placement;
    cfg.rows[0] = badge;
    cfg.rows[1] = deltas;
    cfg
}

/// Captions as the text pass emits them: module by module, caption by caption.
fn texts() -> Vec<LabelText> {
    ["29%", "Δ1ч", "Δ24ч"]
        .into_iter()
        .enumerate()
        .map(|(n, text)| LabelText {
            row: usize::from(n > 0),
            part: n.saturating_sub(1),
            text: text.into(),
            prefix: String::new(),
            reachable: false,
            venue: None,
            sign: None,
            color: None,
            bar: None,
            volume_menu: false,
            action: None,
        })
        .collect()
}

fn lines(flow: LabelFlow, placement: LabelFlow) -> Vec<Vec<Vec<usize>>> {
    group_lines(
        &cfg(flow, placement),
        &texts(),
        LabelZone::ChartTop,
        LabelAlign::Right,
    )
}

/// The default: the badge on its line, both deltas beside each other on the next.
#[test]
fn a_row_module_gives_each_caption_its_own_column() {
    assert_eq!(
        lines(LabelFlow::Row, LabelFlow::Column),
        vec![vec![vec![0]], vec![vec![1], vec![2]]]
    );
}

/// Placement alone decides the line: a row module continues the one above.
#[test]
fn a_row_placed_module_continues_the_line_above() {
    assert_eq!(
        lines(LabelFlow::Row, LabelFlow::Row),
        vec![vec![vec![0], vec![1], vec![2]]]
    );
}

/// A column module keeps its captions in ONE column.
#[test]
fn a_column_module_keeps_its_captions_in_one_column() {
    assert_eq!(
        lines(LabelFlow::Column, LabelFlow::Column),
        vec![vec![vec![0]], vec![vec![1, 2]]]
    );
}

/// THE case the two axes exist for: a module that runs down a column, standing as a BLOCK beside
/// the module above it — `29%  Δ1ч` / `      Δ24ч`.
#[test]
fn a_column_module_can_stand_beside_the_one_above_it() {
    assert_eq!(
        lines(LabelFlow::Column, LabelFlow::Row),
        vec![vec![vec![0], vec![1, 2]]],
        "one line, two columns: the badge and the delta block"
    );
}

/// A band that opens with a row-placed module still starts a line — there is nothing to continue.
#[test]
fn the_first_module_of_a_band_always_opens_a_line() {
    let mut cfg = ChartLabelsCfg::empty();
    let mut deltas = ChartLabelRow::new(LabelZone::ChartTop, LabelAlign::Right);
    deltas.push_part(ChartLabelField::Delta1h);
    deltas.placement = LabelFlow::Row;
    cfg.rows[0] = deltas;
    let texts = vec![LabelText {
        row: 0,
        part: 0,
        text: "Δ1ч".into(),
        prefix: String::new(),
        reachable: false,
        venue: None,
        sign: None,
        color: None,
        bar: None,
        volume_menu: false,
        action: None,
    }];
    assert_eq!(
        group_lines(&cfg, &texts, LabelZone::ChartTop, LabelAlign::Right),
        vec![vec![vec![0]]]
    );
}

/// An arbitrage column stacks whatever the MODULE's flow says: its lines are venues, one under
/// another, and the flow switch decides how the module's ordinary captions run instead.
///
/// Breakage this pins: letting the flow apply to the column. With "in a row" it would give each
/// venue a cell of its own across one line — a row of prices with no way to tell whose they are,
/// and the width budget then drops all but the first few.
#[test]
fn an_arbitrage_column_stacks_whatever_the_flow_says() {
    let mut cfg = ChartLabelsCfg::empty();
    let mut module = ChartLabelRow::new(LabelZone::ChartTop, LabelAlign::Left);
    module.push_part(ChartLabelField::ArbColumn);
    module.push_part(ChartLabelField::Funding);
    // The flow a user can pick, and the one that used to break the column.
    module.flow = LabelFlow::Row;
    cfg.rows[0] = module;

    // Two venue lines from the column's own run range, then the module's ordinary caption.
    let base = moon_core::config::ARB_PART_BASE;
    let texts: Vec<LabelText> = [(base, "BinanceF 1"), (base + 1, "GateF 2"), (1, "+0.01%")]
        .into_iter()
        .map(|(part, text)| LabelText {
            row: 0,
            part,
            text: text.into(),
            prefix: String::new(),
            reachable: false,
            venue: None,
            sign: None,
            color: None,
            bar: None,
            volume_menu: false,
            action: None,
        })
        .collect();

    let lines = group_lines(&cfg, &texts, LabelZone::ChartTop, LabelAlign::Left);

    assert_eq!(
        lines,
        vec![vec![vec![0, 1], vec![2]]],
        "the venues share one cell; the caption beside them takes its own, as the flow says"
    );

    // And with the column flow the module's own caption joins the block instead.
    let mut stacked = cfg.clone();
    stacked.rows[0].flow = LabelFlow::Column;
    let lines = group_lines(&stacked, &texts, LabelZone::ChartTop, LabelAlign::Left);
    assert_eq!(lines, vec![vec![vec![0, 1], vec![2]]]);
}

/// A module reserves ONE bar track, however many of its lines draw one.
///
/// Breakage: charged per line, the reserve depended on which line happened to be widest — so `Bv`
/// and `Sv`, being different widths, started their tracks in different places. A pair of bars that
/// do not share a vertical cannot be compared, which is the only thing a bar is for.
#[test]
fn a_module_reserves_one_bar_track_for_the_whole_column() {
    use super::model::{BAR_ZONE, Cell, Item, bar_zone};

    let bar = crate::chartdx::text::labels::VolumeBar {
        fill: 0.5,
        sell: false,
    };
    let with_bar = LabelText {
        row: 0,
        part: 0,
        text: "12.7K".into(),
        prefix: "Bv: ".into(),
        reachable: false,
        venue: None,
        sign: None,
        color: None,
        bar: Some(bar),
        volume_menu: true,
        action: None,
    };
    let plain = LabelText {
        part: 1,
        bar: None,
        ..with_bar.clone()
    };
    let item = |pos: usize| Item {
        pos,
        row: 0,
        part: pos,
        style: ChartLabelField::WindowBuyVolume.default_style(),
        plate: true,
        size: 11.0,
        wraps: false,
        whole: false,
        lines: 1,
        wrap_ix: usize::MAX,
    };

    let both = Cell {
        gap: 0.0,
        items: vec![item(0), item(1)],
    };
    assert_eq!(
        bar_zone(&[with_bar.clone(), plain.clone()], &both),
        BAR_ZONE,
        "two lines, one of them barred: one track"
    );

    let barless = Cell {
        gap: 0.0,
        items: vec![item(1)],
    };
    assert_eq!(
        bar_zone(&[with_bar, plain], &barless),
        0.0,
        "a module with no bars reserves nothing"
    );
}

/// Comparison's two shipped buttons share one line along the plot's bottom band.
///
/// The property the whole migration rests on: two buttons that shared an anchor were drawn in a
/// row, and a reader who never touched the setting has to find them exactly where they were. It is
/// the grouping rule that decides that — not the drawing — so it is answerable without a device.
#[test]
fn the_shipped_buttons_share_one_line_along_the_bottom() {
    let cfg = ChartLabelsCfg::compare_default();
    let rows: Vec<usize> = cfg
        .rows
        .iter()
        .enumerate()
        // The two TRADING buttons; the auto-figures eye stands alone on the opposite edge.
        .filter(|(_, row)| {
            row.parts[0]
                .field
                .action()
                .is_some_and(|action| action.commands_core())
        })
        .map(|(ix, _)| ix)
        .collect();
    assert_eq!(rows.len(), 2, "the shipped set places both buttons");
    let texts: Vec<LabelText> = rows
        .iter()
        .map(|row| LabelText {
            row: *row,
            part: 0,
            text: "Panic Sell".to_string(),
            prefix: String::new(),
            reachable: false,
            venue: None,
            sign: None,
            color: None,
            bar: None,
            volume_menu: false,
            action: None,
        })
        .collect();
    assert_eq!(
        group_lines(&cfg, &texts, LabelZone::ChartBottom, LabelAlign::Right),
        vec![vec![vec![0], vec![1]]],
        "one line, two columns — the pair as the old layout drew it"
    );
}

/// Plot 400 tall. The corner geometry is unused on ChartBottom / ChartTop.
fn plot_geom() -> CaptionGeomInput {
    CaptionGeomInput {
        pane_left: 0.0,
        pane_right: 1000.0,
        plot_left: 0.0,
        plot_right: 800.0,
        plot_top: 50.0,
        plot_bottom: 450.0,
        orderbook_enabled: false,
        orderbook_left: 0.0,
        scale_factor: 1.0,
        volume_band_h: 0.0,
        corner_strip_h: 0.0,
    }
}

fn corner() -> CaptionGeom {
    CaptionGeom {
        zone_left: 800.0,
        right_x: 970.0,
        top_y: 54.0,
        max_w: 170.0,
    }
}

/// Plot 400 tall, volume band 80. The corner geometry is unused on ChartBottom / ChartTop.
fn start_y(zone: LabelZone, align: LabelAlign, volume_band_h: f32, corner_strip_h: f32) -> f32 {
    let geom = CaptionGeomInput {
        volume_band_h,
        corner_strip_h,
        ..plot_geom()
    };
    zone_start_y(zone, align, &geom, &corner())
}

/// Every module in ChartBottom sits above the volume bars, not on them. This is the floor the
/// stack grows up from, so a Core name, the action buttons and the filter list all lift together.
#[test]
fn chart_bottom_sits_above_the_volume_band() {
    assert_eq!(
        start_y(LabelZone::ChartBottom, LabelAlign::Left, 80.0, 0.0),
        450.0 - 80.0 - ZONE_PAD
    );
}

/// Volumes off: ChartBottom stays on the plot floor, the way it always did.
#[test]
fn chart_bottom_without_volumes_sits_on_the_plot_floor() {
    assert_eq!(
        start_y(LabelZone::ChartBottom, LabelAlign::Left, 0.0, 0.0),
        450.0 - ZONE_PAD
    );
}

/// The control strip's floor is the plot's. The volume bars never reach it, so lifting it would
/// float ZoneBottom captions into empty plot for no reason.
#[test]
fn the_control_strip_floor_ignores_the_volume_band() {
    assert_eq!(
        start_y(LabelZone::ZoneBottom, LabelAlign::Left, 80.0, 0.0),
        450.0 - ZONE_PAD
    );
}

/// ChartTop is the plot's upper edge. A volume-band height must not walk it down the pane.
#[test]
fn chart_top_ignores_the_volume_band() {
    assert_eq!(
        start_y(LabelZone::ChartTop, LabelAlign::Left, 80.0, 0.0),
        50.0 + ZONE_PAD
    );
}

/// Breakage 1 (PROVE): the guard itself. Room exactly at the cutoff still reserves the strip;
/// one pixel short drops it entirely rather than pushing a caption's first line past
/// `plot_bottom` on a compressed stack slot.
#[test]
fn chart_top_left_guard_pins_the_room_boundary() {
    fn y(plot_bottom: f32) -> f32 {
        let geom = CaptionGeomInput {
            plot_bottom,
            corner_strip_h: 18.0,
            ..plot_geom()
        };
        zone_start_y(LabelZone::ChartTop, LabelAlign::Left, &geom, &corner())
    }
    let strip = 18.0;
    // room == plot_bottom - plot_top - ZONE_PAD; the boundary is where room first covers the
    // strip plus the tallest a caption line can ever be.
    let boundary_bottom = 50.0 + ZONE_PAD + strip + MAX_CAPTION_LINE_H;
    assert_eq!(
        y(boundary_bottom),
        50.0 + ZONE_PAD + strip,
        "room == strip + MAX_CAPTION_LINE_H: still reserves the strip"
    );
    assert_eq!(
        y(boundary_bottom - 1.0),
        50.0 + ZONE_PAD,
        "room one pixel short: reserves nothing"
    );
}

/// Breakage 2 (PROVE): the left-aligned top band must clear the 18px button band.
#[test]
fn chart_top_left_clears_the_corner_strip() {
    assert_eq!(
        start_y(LabelZone::ChartTop, LabelAlign::Left, 0.0, 18.0),
        50.0 + ZONE_PAD + 18.0
    );
}

/// Center/right ChartTop never compete with the corner buttons (left edge only).
#[test]
fn chart_top_center_and_right_ignore_the_corner_strip() {
    assert_eq!(
        start_y(LabelZone::ChartTop, LabelAlign::Center, 0.0, 18.0),
        50.0 + ZONE_PAD
    );
    assert_eq!(
        start_y(LabelZone::ChartTop, LabelAlign::Right, 0.0, 18.0),
        50.0 + ZONE_PAD
    );
}

/// The control strip keeps its own inset (`corner.top_y`); widening the gate would double it.
#[test]
fn the_control_strip_ignores_the_corner_strip() {
    assert_eq!(
        start_y(LabelZone::ZoneTop, LabelAlign::Left, 0.0, 18.0),
        54.0
    );
}

/// ChartBottom shares nothing with the corner strip (plot's top-left only).
#[test]
fn chart_bottom_ignores_the_corner_strip() {
    assert_eq!(
        start_y(LabelZone::ChartBottom, LabelAlign::Left, 0.0, 18.0),
        450.0 - ZONE_PAD
    );
}

fn wrap_item(part: usize, wraps: bool) -> super::model::Item {
    super::model::Item {
        pos: 0,
        row: 0,
        part,
        style: ChartLabelField::StrategyFilters.default_style(),
        plate: false,
        size: 11.0,
        wraps,
        whole: false,
        lines: 1,
        wrap_ix: usize::MAX,
    }
}

/// Omitting the pre-anchor trim puts an oversized bottom module's only control above the pane.
/// The exact-height and one-pixel-short cases also protect the last complete visible entry.
#[test]
fn overflowing_filter_cells_keep_the_header_inside_the_bottom_band() {
    let _locale = crate::test_locale::force("en");
    use super::super::labels::{LabelInputs, LabelState};
    use std::rc::Rc;
    let mut cfg = ChartLabelsCfg::empty();
    cfg.rows[0] = moon_core::config::strategy_filters_row();
    cfg.rows[0].zone = LabelZone::ChartBottom;
    let mut state = LabelState::default();
    state.update(
        &Rc::new(cfg),
        &Rc::new(Default::default()),
        LabelInputs {
            filter_lines: vec!["reason".into(); 5],
            ..Default::default()
        },
    );
    let cell = || super::model::Cell {
        gap: 0.0,
        items: state
            .texts
            .iter()
            .enumerate()
            .map(|(pos, text)| {
                let mut item = wrap_item(text.part, false);
                item.pos = pos;
                item
            })
            .collect(),
    };
    for (height, expected_items) in [(45.0, 3), (44.0, 2), (15.0, 1)] {
        let mut fitted = cell();
        fitted.fit_filter_header(&state.texts, height);
        assert_eq!(fitted.items.len(), expected_items);
        assert_eq!(fitted.items[0].part, moon_core::config::FILTER_HEADER_PART);
        assert!(
            100.0 - fitted.height() >= 100.0 - height,
            "bottom anchoring must keep the header above the retained filter lines and on-pane"
        );
    }
    let mut wrapped = cell();
    wrapped.items[1].lines = 3;
    wrapped.fit_filter_header(&state.texts, 60.0);
    assert_eq!(
        wrapped.items.len(),
        2,
        "a wrapped entry consumes all three lines"
    );
    let mut ordinary = cell();
    ordinary.items.remove(0);
    ordinary.fit_filter_header(&state.texts, 15.0);
    assert_eq!(
        ordinary.items.len(),
        5,
        "other caption cells keep their existing clipping"
    );
}

/// Moving the filter control back to the row name separates it from entries after Coin,
/// disabling the bottom-band trim and pushing the only collapse target above a short pane.
#[test]
fn mixed_filter_column_keeps_its_header_above_entries_inside_a_short_pane() {
    let _locale = crate::test_locale::force("en");
    use super::super::labels::{LabelAction, LabelInputs, LabelState};
    use std::rc::Rc;
    for zone in [LabelZone::ChartBottom, LabelZone::ZoneBottom] {
        for flow in [LabelFlow::Row, LabelFlow::Column] {
            let mut cfg = ChartLabelsCfg::empty();
            let row = &mut cfg.rows[0];
            *row = ChartLabelRow::new(zone, LabelAlign::Left);
            row.flow = flow;
            row.push_part(ChartLabelField::Coin);
            row.push_part(ChartLabelField::StrategyFilters);
            let mut state = LabelState::default();
            state.update(
                &Rc::new(cfg.clone()),
                &Rc::new(Default::default()),
                LabelInputs {
                    ticker: "BTC".into(),
                    filter_lines: vec!["reason".into(); 5],
                    ..Default::default()
                },
            );
            let grouped = group_lines(&cfg, &state.texts, zone, LabelAlign::Left);
            assert_eq!(grouped, vec![vec![vec![0], vec![1, 2, 3, 4, 5, 6]]]);
            let mut column = super::model::Cell {
                gap: 0.0,
                items: grouped[0][1]
                    .iter()
                    .map(|&pos| {
                        let mut item = wrap_item(state.texts[pos].part, false);
                        item.pos = pos;
                        item
                    })
                    .collect(),
            };
            assert!(column.fit_filter_header(&state.texts, 45.0));
            assert_eq!(column.items.len(), 3);
            let header = column.items[0];
            assert_eq!(
                state.texts[header.pos].action,
                Some(LabelAction::ToggleStrategyFilters)
            );
            assert_eq!(
                super::fit::caption_style(&cfg.rows[0], header.part),
                Some(ChartLabelRow::name_style())
            );
            let pane_top = 55.0;
            let bottom_anchor = 100.0;
            let header_y = bottom_anchor - column.height();
            assert!(header_y >= pane_top);
            let first_entry_y = header_y + header.block_h();
            assert!(first_entry_y > header_y);
            assert!(first_entry_y + column.items[1].block_h() <= bottom_anchor);
        }
    }
}

/// Skip-reason lines wrap, but they must not count as elastic prose. Two wrapping bands skip the
/// detect-line split; treating the filter column as prose would print it through the core name
/// again the moment a detect line shares the zone.
#[test]
fn a_wrapping_filter_column_is_hungry_not_elastic() {
    use super::model::Cell;
    use moon_core::config::ARB_PART_BASE;

    let cell = Cell {
        gap: 0.0,
        items: vec![wrap_item(ARB_PART_BASE, true)],
    };
    assert!(cell.has_column());
    assert!(cell.has_wrap());
    assert!(
        !cell.has_prose(),
        "a skip-reason column must not make the band elastic"
    );
}

/// A detect line is still the elastic prose the zone is divided for.
#[test]
fn a_detect_line_is_elastic_prose() {
    use super::model::Cell;

    let cell = Cell {
        gap: 0.0,
        items: vec![wrap_item(0, true)],
    };
    assert!(cell.has_prose());
    assert!(cell.has_wrap());
    assert!(!cell.has_column());
}

/// A column line grows its row's wheel band; an ordinary caption registers nothing.
#[test]
fn only_column_lines_grow_a_wheel_band() {
    let mut bands = Vec::new();
    super::fit::grow_column_band(&mut bands, &wrap_item(0, true), [0.0, 0.0, 10.0, 10.0]);
    assert!(bands.is_empty());
    let line = wrap_item(super::ARB_PART_BASE, true);
    super::fit::grow_column_band(&mut bands, &line, [4.0, 10.0, 20.0, 12.0]);
    super::fit::grow_column_band(&mut bands, &line, [4.0, 22.0, 30.0, 12.0]);
    assert_eq!(bands.len(), 1);
    assert_eq!(bands[0].rect, [4.0, 10.0, 30.0, 24.0]);
}

/// Strategy-filter lines are drawn through the wrapped branch, which `continue`s before the
/// single-line registration; without its own call the list has no band and Alt+wheel pans.
/// The draw loop needs a GPU text context, so the branch is checked in the source.
#[test]
fn the_wrapped_draw_branch_registers_column_lines() {
    let src = include_str!("stack.rs");
    let start = src
        .find("if item.wrap_ix < self.caption_wraps.len() {")
        .expect("wrapped branch");
    let end = start
        + src[start..]
            .find("self.caption_wraps[item.wrap_ix] = lines;")
            .expect("wrapped branch end");
    assert!(src[start..end].contains("grow_column_band("));
}

/// A no-book control strip can occupy the plot's top right while the filter starts on the left.
/// Letting the filter spend the full plot width paints its core name through the scope caption.
#[test]
fn widened_filter_header_clears_the_control_strip_caption() {
    use super::super::caption::caption_geom;
    use super::model::Column;
    use super::zone::{filter_header_right, zone_anchor, zone_width};

    let measure = |text: &str| text.chars().count() as f32 * 8.0;
    let scope = "EX-XX · all cores (39)";
    let head = "> UNIT_01 · 19";
    let owner = format!(" · {}", "CORE_A_".repeat(9));
    let mut cfg = ChartLabelsCfg::empty();
    cfg.rows[0] = ChartLabelRow::new(LabelZone::ZoneTop, LabelAlign::Right);
    cfg.rows[0].push_part(ChartLabelField::Core);
    let texts = [LabelText {
        row: 0,
        part: 0,
        text: scope.into(),
        prefix: String::new(),
        reachable: false,
        venue: None,
        sign: None,
        color: None,
        bar: None,
        volume_menu: false,
        action: None,
    }];
    for width in [400.0, 440.0, 540.0, 1200.0] {
        let geom = CaptionGeomInput {
            pane_right: width,
            plot_right: width,
            ..plot_geom()
        };
        let corner = caption_geom(
            geom.pane_left,
            width,
            geom.plot_left,
            width,
            geom.plot_top,
            false,
            0.0,
            220.0,
            super::CAPTION_PAD_X,
            super::CAPTION_PAD_Y,
        )
        .expect("control strip");
        let zone = LabelZone::ChartTop;
        let align = LabelAlign::Left;
        let (x, fraction) = zone_anchor(zone, align, &geom, &corner);
        let right = filter_header_right(true, &cfg, &texts, &geom, &corner);
        assert_eq!(
            filter_header_right(false, &cfg, &texts, &geom, &corner),
            None
        );
        assert_eq!(filter_header_right(true, &cfg, &[], &geom, &corner), None);
        let column = Column {
            x,
            align: fraction,
            max_w: zone_width(zone, &geom, &corner),
            filter_header_max_w: right.map(|r| r - x),
        };
        let budget = column.item_width(super::FILTER_HEADER_PART, 0.0, column.max_w);
        let (filter, filter_w) = super::fit::fit_filter_header(head, &owner, budget, measure);
        let (filter_y, scope_y) = (
            zone_start_y(zone, align, &geom, &corner) + 8.0,
            zone_start_y(LabelZone::ZoneTop, LabelAlign::Right, &geom, &corner) + 15.0,
        );
        let scope_x = corner.right_x - measure(scope);
        let filter_rect = [x, filter_y, x + filter_w, filter_y + 15.0];
        let scope_rect = [scope_x, scope_y, corner.right_x, scope_y + 15.0];
        assert!(filter.starts_with(head), "{width}: lost filter control");
        if width == 440.0 {
            assert!(filter.ends_with('…'), "{width}: {filter}");
        } else if width == 1200.0 {
            assert_eq!(filter, format!("{head}{owner}"));
        }
        assert!(filter_rect[0] < scope_rect[2] && filter_rect[1] < scope_rect[3]);
        assert!(scope_rect[1] < filter_rect[3], "fixture must share a row");
        assert!(
            filter_rect[2] <= scope_rect[0],
            "{width}: {filter_rect:?} overlaps {scope_rect:?}",
        );
    }
}

/// Truncating the whole widened header used to sacrifice the count and print its tail through the
/// centred venue/all-cores caption. Every localized title, both fold states, narrow and wide panes,
/// must instead keep the fixed head intact and cut only the core segment out of the centre's way.
/// Charging the row's far edge instead of each item's near edge breaks this at equal heights.
#[test]
fn widened_filter_header_stays_clear_in_every_locale() {
    // A CJK glyph is about twice as wide as a Latin one: count it so, or the Chinese pass would
    // measure its title at half its width and prove nothing.
    let measure = |text: &str| {
        text.chars()
            .map(|c| if crate::design::is_cjk(c) { 12.0 } else { 6.0 })
            .sum::<f32>()
    };
    let centred = "VENUE \u{b7} ALL CORES (42)";
    let long_core = format!(" \u{b7} {}", "CORE_ALPHA_LONG_".repeat(6));
    for locale in ["en", "es", "pt", "ru", "tr", "uk", "vi", "zh"] {
        let _locale = crate::test_locale::force(locale);
        let title = rust_i18n::t!("chart_labels.field.strategy_filters");
        for marker in [">", "v"] {
            let head = format!("{marker} {title} \u{b7} 19");
            let mut saw_cut = false;
            for pane_width in [600.0, 720.0, 960.0, 1400.0] {
                let geom = CaptionGeomInput {
                    pane_left: -16.0,
                    pane_right: pane_width,
                    plot_right: pane_width,
                    ..plot_geom()
                };
                let corner = CaptionGeom {
                    right_x: pane_width - 30.0,
                    ..corner()
                };
                let total = super::zone::zone_width(LabelZone::ChartTop, &geom, &corner);
                let base_left = super::zone::zone_bounds(LabelZone::ChartTop, &geom, &corner).0;
                let (left_x, _) =
                    super::zone::zone_anchor(LabelZone::ChartTop, LabelAlign::Left, &geom, &corner);
                let (centre_x, _) = super::zone::zone_anchor(
                    LabelZone::ChartTop,
                    LabelAlign::Center,
                    &geom,
                    &corner,
                );
                let centre_w = measure(centred);
                let mut taken = super::widths::Taken::default();
                taken.set_extent(LabelAlign::Center, centre_w, 15.0);
                let anchor_inset = (left_x - base_left).max(0.0);
                let hungry = super::model::HungryBudget {
                    total,
                    align: LabelAlign::Left,
                    taken,
                    inset: anchor_inset,
                };
                let budget = hungry.item_width(0.0, 15.0, 0.0, 15.0, true);
                let second_line = hungry.item_width(0.0, 30.0, 15.0, 15.0, true);
                assert_eq!(hungry.item_width(0.0, 30.0, 0.0, 15.0, true), budget);
                assert_eq!(second_line, total - anchor_inset);
                assert_eq!(hungry.item_width(0.0, 30.0, 15.0, 15.0, false), budget);
                assert_eq!(hungry.item_width(0.0, 30.0, 0.0, 15.0, false), second_line);
                let (caption, width) =
                    super::fit::fit_filter_header(&head, &long_core, budget, measure);
                if caption.is_empty() {
                    assert!(measure(&head) > budget, "{locale} {marker}: cut count");
                    continue;
                }
                assert!(caption.starts_with(&head), "{locale} {marker}: {caption}");
                let caption_right = left_x + width;
                let centre_left = centre_x - centre_w * 0.5;
                assert!(
                    caption_right + super::model::CAPTION_GAP <= centre_left + 0.001,
                    "{locale} {marker} pane {pane_width}: {caption_right} crosses {centre_left}"
                );
                if caption == head {
                    assert!(
                        !caption.contains("CORE_ALPHA"),
                        "{locale} {marker}: name stub"
                    );
                } else {
                    assert!(
                        caption.ends_with('\u{2026}'),
                        "{locale} {marker}: {caption}"
                    );
                    saw_cut = true;
                }
            }
            assert!(saw_cut, "{locale} {marker}: no truncated-name case");

            for kept_glyphs in 0..3 {
                let stub_budget = measure(&head)
                    + measure(" \u{b7} ")
                    + measure("\u{2026}")
                    + kept_glyphs as f32 * measure("C")
                    - 0.25;
                let (without_name, _) =
                    super::fit::fit_filter_header(&head, &long_core, stub_budget, measure);
                assert_eq!(
                    without_name, head,
                    "{locale} {marker}: {kept_glyphs}-glyph stub"
                );
            }
            let three_glyph_budget = measure(&head) + measure(" \u{b7} ") + measure("COR\u{2026}");
            let (three_glyphs, _) =
                super::fit::fit_filter_header(&head, &long_core, three_glyph_budget, measure);
            assert_eq!(three_glyphs, format!("{head} \u{b7} COR\u{2026}"));
            let (short, _) =
                super::fit::fit_filter_header(&head, " \u{b7} CORE_A", 1000.0, measure);
            assert_eq!(short, format!("{head} \u{b7} CORE_A"));
            let (no_count, _) =
                super::fit::fit_filter_header(&head, &long_core, measure(&head) - 1.0, measure);
            assert!(no_count.is_empty(), "{locale} {marker}: partial fixed head");
        }
    }
}
