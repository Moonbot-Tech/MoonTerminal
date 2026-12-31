//! Real window layouts for controls that cross between the header, toolbar, chart and dock.

use super::*;
use crate::{chrome::controls::PopupAnchor, shell::presets::tests::copies};
use moon_core::config::presets::{
    Preset, PresetNode, PresetTopology, Sections,
    sections::{bars::Refusal, blocks::BlocksSection},
    user,
};
use moon_core::feed::FeedMsg;

mod cached;
mod matrix;
mod navigation;
mod own;
mod panel;
mod slots;

/// Enter and leave the real per-window input gate, allowing every hosted view to observe it.
fn lock(t: &mut Terminal, v: &mut VisualTestContext, editing: bool) {
    use crate::shell::editor::gate;
    v.update(|w, cx| {
        if editing {
            gate::begin(&t.backend, w, cx, None);
        } else {
            gate::end(&t.backend, w, cx);
        }
        assert_eq!(
            gate::is_edited(t.backend.read(cx), w.window_handle()),
            editing
        );
    });
    t.settle();
}

const PANEL: &str = "Buttons";
const CHART: &str = "ChartTabs";
const SYMBOL: &str = "XALPHAUSDT";

/// Seed real trading generations and a live chart market without connecting to any core.
fn seed(t: &mut Terminal) {
    t.backend.update(&mut t.cx, |b, _| {
        *b.session.store_mut() = fixtures::core_store(2, 0, 0, 0, 0);
        b.config.charts_split_by_core = false;
        for id in 1..=2 {
            copies::seed_markets(b, id);
            let core = b.session.store_mut().core_mut(id).unwrap();
            core.client_settings = Some(fixtures::client_settings(false, ""));
            core.assets.leverage.insert(SYMBOL.into(), 7);
            let mut strategy = fixtures::strategy_row(0);
            strategy.kind = "Manual".into();
            strategy.kind_ordinal = crate::backend::MANUAL_STRATEGY_KIND;
            core.apply(FeedMsg::Strategies(vec![strategy]));
        }
        b.layout.header_clock_zone = Some("Australia/Eucla".into());
    });
}

/// Put an addressable chart and a real button panel in the same window. Narrow panels
/// use an exact extent because a relative divider can reclaim space under a resize.
fn host_layout(mode: PresetMode, panel_width: f32) -> (PresetTopology, BlocksSection) {
    let mut dock = match mode {
        PresetMode::Manual => copies::row(&[CHART, PANEL]),
        PresetMode::Auto => copies::row(&[CHART, PANEL, "Detects"]),
    };
    let PresetNode::Split { children, .. } = &mut dock.center else {
        unreachable!()
    };
    let PresetNode::Panel { fixed_px, .. } = &mut children[1].0 else {
        unreachable!()
    };
    *fixed_px = Some(panel_width);
    let mut blocks = copies::charts(PresetMode::Manual);
    blocks.entries.retain(|name, _| name == CHART);
    (dock, blocks)
}

/// Apply the same chart and button panel to an interactive window.
fn dock(t: &mut Terminal, mode: PresetMode, panel_width: f32) {
    let (dock, blocks) = host_layout(mode, panel_width);
    copies::choose(t, mode, &dock, blocks);
}

/// Fill all four real hosts at once. Even a single sell strip exceeds the narrow panel.
pub(super) fn folded_preset() -> Preset {
    use serde_json::json;

    let mode = PresetMode::Manual;
    let (dock, blocks) = host_layout(mode, 110.);
    let mut rows = empty();
    for row in [BarId::Header, BarId::Trading, BarId::Chart] {
        for _ in 0..8 {
            append(&mut rows, &row, controls::SELLS);
        }
    }
    append(&mut rows, &BarId::Panel(PANEL.into()), controls::SELLS);
    user::snapshot(
        "Overflow",
        mode,
        Sections::from([
            ("manual_dock".into(), json!(dock)),
            ("blocks".into(), json!(blocks)),
            ("bars".into(), json!(rows)),
        ]),
    )
    .unwrap()
}

/// Keep the mandatory faces and make an empty named row using the editor's own operation.
fn empty() -> BarsSection {
    let mut rows = bars::derive(&|_| false, 6, 0);
    edit::apply(
        &mut rows,
        &BarOp::CreatePanel {
            name: PANEL.into(),
            source: None,
        },
        0,
    )
    .unwrap();
    rows
}

/// Insert before the frame buttons, which must stay last even in a custom header.
fn append(rows: &mut BarsSection, row: &BarId, key: &'static str) -> PlaceId {
    let index = rows.row(row).unwrap().len() - usize::from(*row == BarId::Header);
    place(rows, Source::Add(key), row.clone(), index)
}

/// Look up this placement's painted trigger in this window. A folded, detached or
/// duplicated copy must never get credit for its neighbour's successful gesture.
fn painted(
    t: &Terminal,
    v: &mut VisualTestContext,
    row: &BarId,
    place: &PlaceId,
) -> Option<Bounds<Pixels>> {
    let id = ControlHost {
        window: t.window.into(),
        group: GROUP,
        row,
        host: if *row == BarId::Chart {
            CHART
        } else {
            row.as_str()
        },
        place: place.as_str(),
        count: None,
        tab: None,
    }
    .key();
    PopupAnchor::painted(v).get(&id).copied()
}

/// Read the live Main stack rather than the preset it was created from.
fn timeframe(t: &Terminal) -> u32 {
    t.backend.read_with(&t.cx, |b, cx| {
        b.preset_charts[GROUP]
            .named(CHART)
            .expect("live chart")
            .read(cx)
            .preset_view(cx)
            .main
            .expect("Main view")
            .candle_view
            .tf_min
    })
}

/// The real catalogue includes immutable frame controls and order controls that cannot
/// leave a persistent strip. Never construct an impossible placement to exercise a painter.
fn refusal(key: &str, row: &BarId) -> Option<Refusal> {
    use controls::*;
    let pinned = matches!(key, LOGO | MODE | PRESET | UPDATE | WINDOW_BUTTONS);
    let required = matches!(key, CORE | TRADE_MODE | SIZES | STOP);
    if (pinned || required) && matches!(row, BarId::Chart | BarId::Panel(_) | BarId::Detects) {
        Some(Refusal::HeaderOrTradingOnly)
    } else if *row == BarId::Detects && key != DETECTS_GEAR {
        Some(Refusal::DetectsGearOnly)
    } else {
        pinned.then_some(Refusal::Pinned)
    }
}

/// Compact rows used to halve the gap between a moved action and the next caption.
/// Keep the measured controls clear of the frame edges even when the optional tail folds.
#[test]
fn placed_header_actions_keep_the_native_gap_on_both_sides_and_at_the_edges() {
    use crate::design::window_look::Look;
    use moon_core::config::KeySlot;
    run(
        concat!(
            module_path!(),
            "::placed_header_actions_keep_the_native_gap_on_both_sides_and_at_the_edges"
        ),
        |t, v| {
            seed(t);
            let mut rows = bars::derive(&|k| k == "header.ticker", 3, 0);
            let row = BarId::Header;
            let own = own::insert(t, KeySlot::OrderSize(4));
            let left = place(&mut rows, Source::Button(own), row.clone(), 3);
            let stop = place(
                &mut rows,
                Source::Move(PlaceId("trading.stop_loss".into())),
                row.clone(),
                5,
            );
            let before = rows
                .row(&row)
                .unwrap()
                .iter()
                .position(|i| i.key() == "header.ticker")
                .unwrap();
            let launcher = place(
                &mut rows,
                Source::Add("toolbar.strategies"),
                row.clone(),
                before,
            );
            let end = rows.row(&row).unwrap().len() - 1;
            let right = place(&mut rows, Source::Button(own), row.clone(), end);
            install(t, &rows);
            for (width, height, zoom) in [
                (1920., 1044., 1.),
                (GROUP_WINDOW_MIN_W, GROUP_WINDOW_MIN_H, 1.),
                (GROUP_WINDOW_MIN_W, GROUP_WINDOW_MIN_H, 2.),
                // A smaller monitor work area caps even the native window minimum.
                (960., GROUP_WINDOW_MIN_H, 2.),
            ] {
                let extent = size(px(width), px(height));
                v.update(|w, cx| {
                    // A preset-owned scale would increase the native minimum and make the
                    // test measure a wider window. Common zoom keeps the work area fixed.
                    moon_ui::MoonTheme::install_config(
                        crate::startup::moon_theme_config_for_presentation(UiThemeMode::Dark, zoom),
                        cx,
                    );
                    w.set_content_zoom(zoom, cx);
                    let minimum =
                        crate::window::group_window::minimum(Look::default(), Some(extent), cx);
                    w.set_min_size(Some(minimum), cx);
                });
                v.simulate_resize(extent);
                for language in Language::ALL {
                    let _locale = crate::test_locale::force(language.code());
                    t.settle();
                    let room = v.update(|w, _| {
                        assert_eq!(w.content_zoom(), zoom);
                        w.viewport_size().width
                    });
                    assert!(
                        (room - px(width / zoom)).abs() <= px(1.),
                        "actual width {room:?} at {width}px and {zoom}x"
                    );
                    let slots = PopupAnchor::painted(v);
                    let lookup = |place: &PlaceId| {
                        let key = ControlHost {
                            window: t.window.into(),
                            group: GROUP,
                            row: &row,
                            host: row.as_str(),
                            place: place.as_str(),
                            count: None,
                            tab: None,
                        }
                        .key();
                        slots.get(&key).copied()
                    };
                    let at = format!("{width}px {zoom}x {language:?}");
                    let mut visible: Vec<_> = rows
                        .row(&row)
                        .unwrap()
                        .iter()
                        .filter(|item| !controls::PINNED.contains(&item.key()))
                        .filter_map(|item| lookup(item.place()))
                        .collect();
                    assert!(lookup(&stop).is_some(), "required stop: {at}");
                    if width == 960. {
                        let title = bounds(v, "edit-title");
                        assert!(
                            title.top() > px(0.),
                            "expected a second row at {at} {title:?} in {room:?}"
                        );
                        assert!((title.left() - px(8.)).abs() <= px(1.), "{at} {title:?}");
                        let first = *visible.first().expect("required stop");
                        assert!(
                            first.left() - title.right() >= px(7.),
                            "{at} {title:?} {first:?}"
                        );
                    }
                    if width == 1920. {
                        for id in [&left, &right, &launcher] {
                            assert!(lookup(id).is_some(), "{id:?} folded at {at}");
                        }
                        let ticker = bounds(v, "header-ticker");
                        let moved = lookup(&launcher).unwrap();
                        let before = ticker.left() - moved.right();
                        assert!(
                            (before - px(8.)).abs() <= px(1.),
                            "{at} {moved:?} {ticker:?}"
                        );
                        let after = lookup(&right).unwrap().left() - ticker.right();
                        assert!(
                            (after - px(8.)).abs() <= px(1.),
                            "{at} ticker to own: {after:?}"
                        );
                    }
                    if let Some(more) = v.debug_bounds("header-more") {
                        visible.push(more);
                    }
                    if crate::design::show_custom_window_controls() {
                        let frame = bounds(v, "window-controls");
                        if width == 1920. {
                            let after = frame.left() - lookup(&right).unwrap().right();
                            assert!(
                                (after - px(8.)).abs() <= px(1.),
                                "{at} own to frame: {after:?}"
                            );
                        }
                    }
                    for area in &visible {
                        assert!(
                            area.left() >= px(7.) && area.right() <= room - px(7.),
                            "{at} {area:?} in {room:?}"
                        );
                    }
                    for pair in visible.windows(2) {
                        let [a, b] = [pair[0], pair[1]];
                        if (a.center().y - b.center().y).abs() <= px(2.) {
                            assert!(b.left() - a.right() >= px(7.), "{at} {a:?} {b:?}");
                        }
                    }
                }
            }
        },
    );
}

/// The same admission check applies before a row fits its inline and overflow positions.
#[test]
fn each_host_enforces_the_frame_and_required_control_boundaries() {
    for row in [
        BarId::Header,
        BarId::Trading,
        BarId::Chart,
        BarId::Panel(PANEL.into()),
        BarId::Detects,
    ] {
        for key in controls::catalog() {
            let mut rows = empty();
            let original = rows.clone();
            let result = edit::apply(
                &mut rows,
                &BarOp::Place {
                    source: Source::Add(key),
                    row: row.clone(),
                    index: if row == BarId::Header { 3 } else { 0 },
                },
                1,
            );
            assert_eq!(
                result.as_ref().err().copied(),
                refusal(key, &row),
                "{row:?} {key}"
            );
            if let Err(why) = result {
                assert_eq!(rows, original);
                println!("inline and More | {row:?} | {key} | editor refused {why:?}");
            } else {
                assert!(rows.row(&row).unwrap().iter().any(|item| item.key() == key));
            }
        }
    }
}
