//! Real window layouts for controls that cross between the header, toolbar, chart and dock.

use super::*;
use crate::{chrome::controls::PopupAnchor, shell::presets::tests::copies};
use moon_core::config::presets::{PresetNode, sections::bars::Refusal};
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
fn dock(t: &mut Terminal, mode: PresetMode, panel_width: f32) {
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
    copies::choose(t, mode, &dock, blocks);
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
