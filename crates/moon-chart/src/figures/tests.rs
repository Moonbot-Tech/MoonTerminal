use super::*;

use moon_core::figures::tools::{Channel, FibRetracement, HLine, Segment};
use moon_core::figures::{DrawStyle, FigureKind};

const EPOCH: f64 = 1_700_000_000_000.0;

type Buffers = (
    Vec<ZoneInstance>,
    Vec<LineInstance>,
    Vec<SegInstance>,
    Vec<MarkerInstance>,
    Vec<FigureLabel>,
);

fn buffers() -> Buffers {
    (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new())
}

fn hline_fig(id: u64) -> Figure {
    let mut f = Figure::new(
        FigureKind::HLine(HLine { price: 100.0 }),
        DrawStyle {
            color: [10, 20, 30, 255],
            thickness: 2.0,
            kind: LineKind::Dash,
            fill: [10, 20, 30, 64],
        },
        0.0,
    );
    f.id = id;
    f
}

fn segment_fig(id: u64) -> Figure {
    let mut f = Figure::new(
        FigureKind::Segment(Segment {
            a: FigNode::new(EPOCH, 100.0),
            b: FigNode::new(EPOCH + 60_000.0, 110.0),
        }),
        DrawStyle::default(),
        0.0,
    );
    f.id = id;
    f
}

/// Runs the builder over one figure in the given interaction state.
fn build_one(fig: &Figure, hovered: Option<u64>, selected: Option<u64>) -> Buffers {
    let (mut zones, mut hlines, mut segs, mut markers, mut labels) = buffers();
    let mut out = FigureBuffers {
        zones: &mut zones,
        hlines: &mut hlines,
        segs: &mut segs,
        markers: &mut markers,
        labels: &mut labels,
    };
    build_figure_geometry(
        std::iter::once(fig),
        None,
        FigureView {
            epoch_ms: EPOCH,
            hovered,
            selected,
            dragging: None,
        },
        &mut out,
    );
    (zones, hlines, segs, markers, labels)
}

/// Regressing hot paint to Solid hides the chosen pen kind until the pointer leaves.
#[test]
fn selected_and_hovered_figures_keep_their_stored_line_kind() {
    for kind in LineKind::ALL {
        let mut line = hline_fig(1);
        line.line_kind = kind;
        let mut segment = segment_fig(2);
        segment.line_kind = kind;
        for (hovered, selected) in [(true, false), (false, true)] {
            let ctx = fig_ctx(&line, hovered, selected);
            assert_eq!(ctx.stroke.kind, kind);
            let (_, lines, ..) = build_one(&line, hovered.then_some(1), selected.then_some(1));
            assert_eq!(lines[0].style, kind.to_pen() as f32);
            let (_, _, segs, ..) = build_one(&segment, hovered.then_some(2), selected.then_some(2));
            assert_eq!(segs[0].pattern, kind.to_pen() as f32);
        }
        let (_, preview, ..) = build_draft(&line, None);
        let (_, landed, ..) = build_one(&line, None, Some(1));
        assert_eq!(preview[0].style, landed[0].style);
    }
}

/// Dropping the alert hue from hot paint makes armed and disarmed borders indistinguishable.
/// The wash and stored colour must survive arming unchanged, including non-opaque strokes.
#[test]
fn an_armed_figure_inverts_only_its_stroke_in_every_state() {
    let mut fig = draft_fig(FigureKind::Channel(Channel {
        price1: 100.0,
        price2: 110.0,
    }));
    fig.color = [10, 20, 30, 128];
    let original = fig.clone();
    let (idle_fill, ..) = build_one(&fig, None, None);
    fig.alert = true;
    use moon_core::figures::AlertState;
    for state in [AlertState::DifferentGeometry, AlertState::Unconfirmed] {
        fig.alert_state = state;
        assert_eq!(resting_stroke(&fig).color, resting_stroke(&original).color);
        assert_eq!(
            resting_stroke(&fig).thickness,
            resting_stroke(&original).thickness
        );
    }
    fig.alert_state = AlertState::Confirmed;
    for (hovered, selected) in [(None, None), (Some(7), None), (None, Some(7))] {
        let (fill, lines, ..) = build_one(&fig, hovered, selected);
        for line in lines {
            assert_eq!(rgb_u32(line.color), 0xF5_EB_E1);
            assert_eq!(line.color[3], 128.0 / 255.0);
        }
        assert_eq!(fill[0].color, idle_fill[0].color);
        assert_eq!(fig.color, original.color);
        assert_eq!(fig.fill, original.fill);
    }
    fig.alert = false;
    for (hovered, selected) in [(None, None), (Some(7), None), (None, Some(7))] {
        let (_, lines, ..) = build_one(&fig, hovered, selected);
        assert_eq!(rgb_u32(lines[0].color), 0x0A_14_1E);
    }
}

/// Removing the resting measurement or treating selection as hover loses the rectangle's
/// duration or keeps an unwanted signed percent visible after the pointer leaves.
#[test]
fn rectangle_duration_survives_rest_and_line_labels_off_in_both_directions() {
    use moon_core::figures::tools::Rect;

    let a = FigNode::new(EPOCH, 100.0);
    let b = FigNode::new(EPOCH + 10_900.0, 110.0);
    for (a, b) in [(a, b), (b, a)] {
        let fig = draft_fig(FigureKind::Rect(Rect { a, b }));
        for selected in [None, Some(7)] {
            let (_, _, _, _, labels) = build_one(&fig, None, selected);
            assert_eq!(labels.len(), 1);
            assert_eq!(
                labels[0].text,
                LabelValue::RectSpan {
                    duration_ms: 10_900.0,
                    price_move: None,
                }
            );
            assert!(labels[0].permanent);
            assert!(labels[0].visible(false));
            assert_eq!(labels[0].place, LabelPlace::Above);
            assert_eq!((labels[0].t_rel, labels[0].price), (10_900.0, 110.0));
        }
        let (_, _, _, _, hovered) = build_one(&fig, Some(7), None);
        let (_, _, _, _, draft) = build_draft(&fig, None);
        for labels in [hovered, draft] {
            assert_eq!(labels.len(), 1, "percent and duration share one label");
            assert_eq!(
                labels[0].text,
                LabelValue::RectSpan {
                    duration_ms: 10_900.0,
                    price_move: Some((a.price, b.price)),
                }
            );
            assert!(labels[0].visible(false));
        }
    }
}

#[test]
fn an_idle_figure_is_thin_dimmed_and_keeps_its_line_kind() {
    let fig = hline_fig(1);
    let (_, hlines, _, markers, labels) = build_one(&fig, None, None);
    assert_eq!(hlines.len(), 1);
    assert_eq!(
        hlines[0].thickness, fig.thickness,
        "idle draws at face width"
    );
    assert_eq!(hlines[0].style, 1.0, "dashed maps to style 1");
    assert!(
        hlines[0].color[3] < 1.0,
        "an idle figure must sit behind the data, not on top of it"
    );
    assert!(markers.is_empty());
    assert!(labels.is_empty(), "an idle chart draws no figure text");
}

/// Hot paint and arming retain their weight cues without overriding the pen kind.
#[test]
fn arming_and_hovering_each_make_a_figure_stand_out_more_than_idle() {
    let fig = hline_fig(1);
    let mut armed = fig.clone();
    armed.alert = true;
    armed.alert_state = moon_core::figures::AlertState::Sent;
    let (_, idle, ..) = build_one(&fig, None, None);
    let (_, armed_lines, ..) = build_one(&armed, None, None);
    let (_, hovered, ..) = build_one(&fig, Some(1), None);

    assert!(
        armed_lines[0].thickness > idle[0].thickness,
        "an armed figure must read as armed"
    );
    assert!(hovered[0].thickness > idle[0].thickness);
    assert_eq!(armed_lines[0].color[3], 1.0);
    assert_eq!(hovered[0].color[3], 1.0);
    assert_eq!(
        armed_lines[0].style, idle[0].style,
        "arming must not change the line kind"
    );
    assert_eq!(hovered[0].style, idle[0].style, "hover keeps the pen kind");
}

#[test]
fn a_hovered_figure_gains_its_readout() {
    let fig = hline_fig(7);
    let (_, _, _, markers, labels) = build_one(&fig, Some(7), None);
    assert!(markers.is_empty(), "hover alone shows no drag knots");
    assert_eq!(labels.len(), 1);
    assert_eq!(labels[0].text, LabelValue::Price(100.0));
    assert!(
        labels[0].permanent,
        "a figure already on the chart carries permanent readouts, hovered or not"
    );
    assert_eq!(labels[0].place, LabelPlace::RightEdge);
    assert_eq!(labels[0].color, 0x0A_14_1E, "label takes the figure color");
}

#[test]
fn selection_alone_carries_no_readout() {
    // Selection is sticky: a label kept alive by it would be re-formatted and re-shaped by the
    // text pass on every frame for as long as the figure stays selected.
    let fig = segment_fig(3);
    let (_, _, _, markers, labels) = build_one(&fig, None, Some(3));
    assert!(!markers.is_empty(), "a selected figure still shows handles");
    assert!(labels.is_empty());
}

#[test]
fn a_selected_segment_gains_a_knot_per_end_at_epoch_relative_times() {
    let fig = segment_fig(3);
    let (_, _, segs, markers, _) = build_one(&fig, None, Some(3));
    assert_eq!(segs.len(), 1);
    assert_eq!(segs[0].t0_rel, 0.0);
    assert_eq!(segs[0].t1_rel, 60_000.0, "times are relative to the epoch");
    assert_eq!(markers.len(), 2);
    assert_eq!(markers[0].t_rel, 0.0);
    assert_eq!(markers[1].t_rel, 60_000.0);
    assert_eq!(markers[0].shape, MARKER_SHAPE_KNOT);
}

#[test]
fn a_draft_draws_bright_and_thick_without_knots() {
    let (mut zones, mut hlines, mut segs, mut markers, mut labels) = buffers();
    let mut out = FigureBuffers {
        zones: &mut zones,
        hlines: &mut hlines,
        segs: &mut segs,
        markers: &mut markers,
        labels: &mut labels,
    };
    let draft = hline_fig(0);
    build_figure_geometry(
        std::iter::empty(),
        Some(&draft),
        FigureView {
            epoch_ms: EPOCH,
            hovered: None,
            selected: None,
            dragging: None,
        },
        &mut out,
    );
    assert_eq!(hlines.len(), 1);
    assert!(
        hlines[0].thickness > draft.thickness,
        "the figure under the cursor must stand out while it is being placed"
    );
    assert_eq!(hlines[0].color[3], 1.0);
    assert!(markers.is_empty());
    assert_eq!(labels.len(), 1, "a draft reads out while it is drawn");
    assert!(
        !labels[0].permanent,
        "the figure being drawn keeps its numbers whatever the label switch says"
    );
}

/// Builds one draft, optionally alongside a figure the mouse is dragging.
fn build_draft(draft: &Figure, alongside: Option<(&Figure, u64)>) -> Buffers {
    let (mut zones, mut hlines, mut segs, mut markers, mut labels) = buffers();
    let mut out = FigureBuffers {
        zones: &mut zones,
        hlines: &mut hlines,
        segs: &mut segs,
        markers: &mut markers,
        labels: &mut labels,
    };
    let (others, dragging) = match alongside {
        Some((fig, id)) => (vec![fig], Some(id)),
        None => (Vec::new(), None),
    };
    build_figure_geometry(
        others,
        Some(draft),
        FigureView {
            epoch_ms: EPOCH,
            hovered: None,
            selected: None,
            dragging,
        },
        &mut out,
    );
    (zones, hlines, segs, markers, labels)
}

/// A draft figure in a style whose fill is a DIFFERENT colour from its line.
fn draft_fig(kind: FigureKind) -> Figure {
    let mut f = Figure::new(
        kind,
        DrawStyle {
            color: [10, 20, 30, 255],
            thickness: 2.0,
            kind: LineKind::Dash,
            fill: [200, 40, 90, 64],
        },
        0.0,
    );
    f.id = 7;
    f
}

/// A band being DRAWN shows the area it is choosing, in the fill the finished figure will have —
/// including when the figure listed just before it is being dragged, which suppresses ITS fill.
///
/// Plausible breakage: the draft is built with an empty fill again — the state this replaced — and
/// the Zone being placed shows two bare lines with nothing between them, which is the one thing the
/// user is aiming; or the fill flag leaks in from the last figure of the loop and the area vanishes
/// only while some other figure happens to be dragged.
#[test]
fn a_draft_band_fills_the_area_it_is_choosing() {
    let draft = draft_fig(FigureKind::Channel(Channel {
        price1: 100.0,
        price2: 110.0,
    }));
    let dragged = hline_fig(3);
    for alongside in [None, Some((&dragged, 3))] {
        // The dragged neighbour contributes its own line, and no fill — that is its own rule.
        let others = usize::from(alongside.is_some());
        let (zones, hlines, ..) = build_draft(&draft, alongside);
        assert_eq!(zones.len(), 1, "the band being drawn painted no area");
        assert!(
            (zones[0].color[3] - 64.0 / 255.0).abs() < 1e-6,
            "the preview must use the style's own fill opacity"
        );
        assert_eq!(
            rgb_u32(zones[0].color),
            0x00C8_285A,
            "the preview filled with the line colour instead of the fill colour"
        );
        assert_eq!(hlines.len(), 2 + others, "both bounds are still drawn");
    }
}

/// Only a BAND fills while it is drawn; every other tool's draft stays lines-only.
///
/// Plausible breakage: the exception is widened back to every tool, and a Fibonacci preview pushes
/// ten moving bands through the zone signature on every mouse move — each one re-baking the base
/// cache of every pane.
#[test]
fn a_non_band_draft_paints_no_fill() {
    let draft = draft_fig(FigureKind::FibRetracement(FibRetracement {
        a: FigNode::new(EPOCH, 100.0),
        b: FigNode::new(EPOCH + 60_000.0, 110.0),
        hidden_levels: 0,
    }));
    let (zones, _, segs, ..) = build_draft(&draft, None);
    assert!(
        zones.is_empty(),
        "a ratio scale being drawn re-baked the base cache for its level bands"
    );
    assert!(!segs.is_empty(), "its lines are still previewed");
}

#[test]
fn the_builder_appends_and_never_clears() {
    let (mut zones, mut hlines, mut segs, mut markers, mut labels) = buffers();
    hlines.push(LineInstance {
        price: 1.0,
        color: [0.0; 4],
        style: 0.0,
        thickness: 1.0,
    });
    let mut out = FigureBuffers {
        zones: &mut zones,
        hlines: &mut hlines,
        segs: &mut segs,
        markers: &mut markers,
        labels: &mut labels,
    };
    let fig = hline_fig(1);
    build_figure_geometry(
        std::iter::once(&fig),
        None,
        FigureView {
            epoch_ms: EPOCH,
            hovered: None,
            selected: None,
            dragging: None,
        },
        &mut out,
    );
    assert_eq!(hlines.len(), 2, "the order layer's line was dropped");
    assert_eq!(hlines[0].price, 1.0);
}

/// Each of the five line kinds reaches the shader as its own pattern, and as the pen index the
/// blob carries.
///
/// It used to be three looks for five kinds — Dash and DashDot were folded into DashDotDot — so a
/// figure drawn in Moonbot as a dash came back dash-dot-dot. The oracle is `to_pen`, the number the
/// core's own format uses, not a table repeated here.
#[test]
fn every_line_kind_reaches_the_shader_as_its_own_pen_index() {
    let mut seen = Vec::new();
    for kind in LineKind::ALL {
        let pattern = seg_pattern(kind);
        assert_eq!(
            pattern,
            kind.to_pen() as f32,
            "{kind:?} is drawn as a style the blob does not name"
        );
        assert!(
            !seen.contains(&pattern),
            "{kind:?} shares a pattern with another kind: {seen:?}"
        );
        seen.push(pattern);
    }
    assert_eq!(seen.len(), 5, "all five kinds are distinct");
}

#[test]
fn a_fill_reaches_the_zone_layer_bounded_in_time() {
    use moon_core::figures::tools::FibRetracement;

    let f = Figure::new(
        FigureKind::FibRetracement(FibRetracement {
            a: FigNode::new(EPOCH, 100.0),
            b: FigNode::new(EPOCH + 60_000.0, 80.0),
            hidden_levels: 0,
        }),
        DrawStyle::default(),
        0.0,
    );
    let (zones, ..) = build_one(&f, None, None);
    assert!(!zones.is_empty(), "the scale drew no fill");
    for z in &zones {
        assert_eq!(
            (z.t0_rel, z.t1_rel),
            (0.0, 60_000.0),
            "fill is not bounded to the move"
        );
        assert!(
            z.price0 < z.price1,
            "band prices must be ordered for the shader"
        );
        // The DEFAULT strength, not a cap: the opacity is the user's and the stepper reaches 100%.
        // What is pinned here is that a fill drawn with the default style stays a wash rather than
        // a curtain over the plot.
        assert!(
            z.color[3] < 0.5,
            "the default fill is no longer faint enough to read the chart through"
        );
    }
}

#[test]
fn an_order_zone_spans_the_whole_plot_with_a_finite_sentinel() {
    // The shader clamps the sentinel to the plot's edge, so order zones keep looking exactly as
    // they did. It must stay FINITE: the Metal library is built with fast math, where an infinite
    // operand is not guaranteed to survive `clamp`.
    let z = ZoneInstance::full_width(1.0, 2.0, [0.0; 4]);
    assert_eq!(z.t0_rel, -crate::layers::TIME_UNBOUNDED);
    assert_eq!(z.t1_rel, crate::layers::TIME_UNBOUNDED);
    assert!(z.t0_rel.is_finite() && z.t1_rel.is_finite());
}

#[test]
fn a_fill_never_reacts_to_hover_or_selection() {
    // A fill rides the base cache; re-tinting it on hover re-bakes the whole chart background.
    use moon_core::figures::tools::FibRetracement;
    let f = Figure::new(
        FigureKind::FibRetracement(FibRetracement {
            a: FigNode::new(EPOCH, 100.0),
            b: FigNode::new(EPOCH + 60_000.0, 80.0),
            hidden_levels: 0,
        }),
        DrawStyle::default(),
        7.0,
    );
    let (idle, ..) = build_one(&f, None, None);
    let (hovered, ..) = build_one(&f, Some(7), None);
    let (selected, ..) = build_one(&f, None, Some(7));
    let colors = |z: &[ZoneInstance]| z.iter().map(|z| z.color).collect::<Vec<_>>();
    assert_eq!(colors(&idle), colors(&hovered));
    assert_eq!(colors(&idle), colors(&selected));
}

#[test]
fn a_level_readout_is_rendered_to_text_once_not_every_frame() {
    use moon_core::figures::tools::FibRetracement;
    let f = Figure::new(
        FigureKind::FibRetracement(FibRetracement {
            a: FigNode::new(EPOCH, 63_713.5),
            b: FigNode::new(EPOCH + 60_000.0, 61_240.25),
            hidden_levels: 0,
        }),
        DrawStyle::default(),
        0.0,
    );
    let (_, _, _, _, labels) = build_one(&f, None, None);
    assert!(!labels.is_empty());
    for l in &labels {
        assert!(
            l.permanent,
            "a scale's readouts are drawn without the pointer on it"
        );
        assert!(
            !l.visible(false),
            "line labels off still hides scale captions"
        );
        match &l.text {
            LabelValue::Ready(s) => {
                assert!(s.contains('('), "a level must name its price: {s}");
                // The price axis would round this to one decimal above 1000; a level must not.
                assert!(s.contains('.'), "level price lost its precision: {s}");
            }
            other => panic!("a level readout must arrive finished: {other:?}"),
        }
    }
    // Two neighbouring levels must not print as the same number.
    let texts: Vec<String> = labels
        .iter()
        .map(|l| match &l.text {
            LabelValue::Ready(s) => s.to_string(),
            _ => unreachable!(),
        })
        .collect();
    let mut sorted = texts.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(
        sorted.len(),
        texts.len(),
        "two levels read alike: {texts:?}"
    );
}

#[test]
fn the_figure_being_dragged_paints_no_fill() {
    // A fill lives in the base cache; one that moved with the cursor would re-bake the whole
    // chart background at mouse-move rate.
    use moon_core::figures::tools::FibRetracement;
    let mut f = Figure::new(
        FigureKind::FibRetracement(FibRetracement {
            a: FigNode::new(EPOCH, 100.0),
            b: FigNode::new(EPOCH + 60_000.0, 80.0),
            hidden_levels: 0,
        }),
        DrawStyle::default(),
        0.0,
    );
    f.id = 5;
    let (still, ..) = build_one(&f, None, None);
    assert!(!still.is_empty());

    let (mut zones, mut hlines, mut segs, mut markers, mut labels) = buffers();
    let mut out = FigureBuffers {
        zones: &mut zones,
        hlines: &mut hlines,
        segs: &mut segs,
        markers: &mut markers,
        labels: &mut labels,
    };
    build_figure_geometry(
        std::iter::once(&f),
        None,
        FigureView {
            epoch_ms: EPOCH,
            hovered: None,
            selected: Some(5),
            dragging: Some(5),
        },
        &mut out,
    );
    assert!(zones.is_empty(), "a dragged figure re-baked the base cache");
    assert!(!segs.is_empty(), "but its lines must still be drawn");
}

#[test]
fn an_invisible_or_degenerate_fill_never_reaches_the_gpu() {
    use moon_core::figures::tools::Rect;

    // A fill turned off must cost nothing: no instance, so no upload and no change to the
    // signature that re-bakes the chart's base cache.
    let mut off = Figure::new(
        FigureKind::Rect(Rect {
            a: FigNode::new(EPOCH, 100.0),
            b: FigNode::new(EPOCH + 60_000.0, 80.0),
        }),
        DrawStyle::default(),
        0.0,
    );
    off.fill = [10, 20, 30, 0];
    let (zones, _, segs, ..) = build_one(&off, None, None);
    assert!(zones.is_empty(), "an invisible fill still uploaded a quad");
    assert_eq!(segs.len(), 4, "its outline must still draw");

    // A zero-height box rasterizes to nothing; it must not take an instance either.
    let mut flat = off.clone();
    flat.fill = [10, 20, 30, 200];
    flat.kind = FigureKind::Rect(Rect {
        a: FigNode::new(EPOCH, 100.0),
        b: FigNode::new(EPOCH + 60_000.0, 100.0),
    });
    let (zones, ..) = build_one(&flat, None, None);
    assert!(zones.is_empty(), "a zero-height band took a GPU instance");
}
