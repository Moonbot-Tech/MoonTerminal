//! Placement identity and visibility in the editor's two secondary lists.

use super::*;
use crate::config::presets::{
    edit::bars::{BarOp, Source, apply},
    sections::bars::{PlaceId, derive},
};

const SINGLE: WindowFacts = WindowFacts {
    auto_overview: false,
    detached_charts: false,
    has_size_core: true,
    has_trade_mode: true,
    has_market: true,
};

/// A disabled strip contributes its actual placements, never additional catalogue copies.
#[test]
fn moving_from_a_disabled_strip_removes_exactly_that_place() {
    let mut bars = derive(&|k| k == "chart.scale" || k == "panels.detects_gear", 1, 0);
    let id = PlaceId("chart.scale".into());
    let first = bars.find(&id).unwrap().1.clone();
    let create = BarOp::CreatePanel {
        name: "Buttons".into(),
        source: Some(Source::Duplicate(id.clone())),
    };
    apply(&mut bars, &create, 4).unwrap();
    let panel = BarId::Panel("Buttons".into());
    let clone = bars.row(&panel).unwrap()[0].place().clone();
    let status = |row: &BarId| {
        if row == &panel {
            RowState::BehindTab
        } else {
            RowState::Off
        }
    };
    let inventory = list(&bars, SINGLE, &status);
    let off: Vec<_> = inventory
        .outside
        .iter()
        .filter_map(|s| match s {
            Spare::RowOff(item) => Some(item.place().as_str()),
            Spare::Missing(_) => None,
        })
        .collect();
    assert_eq!(off, ["chart.scale", "detects.detects_gear"]);
    assert!(!inventory.outside.contains(&Spare::Missing("chart.scale")));
    assert!(inventory.outside.contains(&Spare::Missing("header.clock")));
    assert_eq!(inventory.unseen[&Reason::PanelBehindTab][0].place(), &clone);
    let op = BarOp::Place {
        source: Source::Move(id.clone()),
        row: BarId::Trading,
        index: 0,
    };
    apply(&mut bars, &op, 8).unwrap();
    let inventory = list(&bars, SINGLE, &status);
    assert!(!inventory.outside.contains(&Spare::RowOff(&first)));
    assert_eq!(bars.find(&id).unwrap(), (&BarId::Trading, &first));
    assert_eq!(inventory.unseen[&Reason::PanelBehindTab][0].place(), &clone);
}

/// Even a hovered chart with private sizes must not expose its owner switch in Overview.
/// Context follows a button into another row and covered hosts take precedence over scope.
#[test]
fn overview_one_core_and_covered_tabs_have_distinct_reasons() {
    let mut bars = derive(&|_| true, 6, 6);
    let move_balance = BarOp::Place {
        source: Source::Move(PlaceId("header.balance".into())),
        row: BarId::Trading,
        index: 0,
    };
    apply(&mut bars, &move_balance, 0).unwrap();
    let overview = list(
        &bars,
        WindowFacts {
            auto_overview: true,
            ..SINGLE
        },
        &|_| RowState::Shown,
    );
    let keys = |reason| {
        overview.unseen[&reason]
            .iter()
            .map(|item| item.key())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        keys(Reason::OneCore),
        [MARKET, TRADE_MODE, GEAR, STRATEGY, BALANCE, OWN_TRADE]
    );
    assert_eq!(keys(Reason::NoDetachedCharts), [GATHER]);
    assert_eq!(overview.unseen.len(), 2);
    let single = list(
        &bars,
        WindowFacts {
            detached_charts: true,
            ..SINGLE
        },
        &|_| RowState::Shown,
    );
    assert_eq!(single.unseen.len(), 1);
    assert_eq!(single.unseen[&Reason::OverviewOnly][0].key(), ALL_CORES);
    let covered = list(&bars, SINGLE, &|_| RowState::BehindTab);
    assert_eq!(covered.unseen.len(), 2);
    assert_eq!(
        covered.unseen[&Reason::ChartBehindTab].len(),
        bars.row(&BarId::Chart).unwrap().len()
    );
    assert_eq!(
        covered.unseen[&Reason::DetectsBehindTab][0].key(),
        "panels.detects_gear"
    );
    assert!(covered.outside.is_empty());
}

/// The size-source toggle can be unavailable even when the header has one selected core.
#[test]
fn own_trade_follows_the_size_source_and_covered_tabs_take_precedence() {
    let mut bars = derive(&|key| key == OWN_TRADE, 1, 0);
    let place = PlaceId("trading.own_trade".into());
    let facts = WindowFacts {
        has_size_core: false,
        ..SINGLE
    };
    let check = |section: &BarsSection| {
        let missing = list(section, facts, &|_| RowState::Shown);
        assert_eq!(missing.unseen[&Reason::NoSizeCore].len(), 1);
        assert_eq!(missing.unseen[&Reason::NoSizeCore][0].place(), &place);
        assert!(!missing.outside.contains(&Spare::Missing(OWN_TRADE)));
        assert!(
            list(section, SINGLE, &|_| RowState::Shown)
                .unseen
                .is_empty()
        );
    };
    check(&bars);
    apply(
        &mut bars,
        &BarOp::Place {
            source: Source::Move(place.clone()),
            row: BarId::Chart,
            index: 0,
        },
        3,
    )
    .unwrap();
    check(&bars);
    let behind = list(&bars, facts, &|_| RowState::BehindTab);
    assert_eq!(behind.unseen.len(), 1);
    assert_eq!(behind.unseen[&Reason::ChartBehindTab][0].place(), &place);
    let off = list(&bars, facts, &|_| RowState::Off);
    assert!(off.unseen.is_empty());
    assert_eq!(
        off.outside
            .iter()
            .filter(|s| matches!(s, Spare::RowOff(i) if i.place() == &place))
            .count(),
        1
    );
}

/// Setting a visible strip to zero must leave a route back to its original address.
#[test]
fn the_shelf_returns_the_same_zero_count_sell_strip() {
    let mut bars = derive(&|_| true, 6, 3);
    let place = PlaceId("trading.sell_buttons".into());
    apply(
        &mut bars,
        &BarOp::SetCount {
            place: place.clone(),
            count: 0,
        },
        3,
    )
    .unwrap();
    let inventory = list(&bars, SINGLE, &|_| RowState::Shown);
    let item = bars.find(&place).unwrap().1;
    assert_eq!(inventory.outside, [Spare::RowOff(item)]);
    let row = BarId::Header;
    apply(
        &mut bars,
        &BarOp::Place {
            source: Source::Move(place.clone()),
            row: row.clone(),
            index: 3,
        },
        4,
    )
    .unwrap();
    let (to, restored) = bars.find(&place).unwrap();
    assert_eq!(to, &row);
    assert_eq!(restored.count(), Some(6));
    assert!(list(&bars, SINGLE, &|_| RowState::Shown).outside.is_empty());
}

/// Tab chrome remains visible with the feed's own header off. It cannot host a gear.
#[test]
fn a_tab_does_not_restore_a_hidden_detects_toolbar() {
    use crate::config::presets::{
        PresetMode, PresetNode, PresetTopology, edit::EditView, sections::blocks::BlockEntry,
    };
    let rows = derive(&|key| key == "panels.detects_gear", 1, 0);
    let id = PlaceId("detects.detects_gear".into());
    let gear = rows.find(&id).unwrap().1;
    let mut view = EditView {
        mode: PresetMode::Manual,
        dock: PresetTopology::default(),
        blocks: Default::default(),
        windows: None,
    };
    for (header, top, state) in [
        (false, "Detects", RowState::Off),
        (false, "Orders", RowState::Off),
        (true, "Detects", RowState::Shown),
        (true, "Orders", RowState::BehindTab),
    ] {
        view.dock.center = PresetNode::Tabs {
            panels: vec!["Detects".into(), "Orders".into()],
            active: Some(top.into()),
        };
        view.blocks.entries.insert(
            "Detects".into(),
            BlockEntry {
                header: Some(header),
                ..Default::default()
            },
        );
        let inventory = list(&rows, SINGLE, &|row| view.row_state(row));
        assert_eq!(view.row_state(&BarId::Detects), state);
        assert_eq!(
            inventory.outside.contains(&Spare::RowOff(gear)),
            state == RowState::Off
        );
        assert_eq!(
            inventory
                .unseen
                .get(&Reason::DetectsBehindTab)
                .is_some_and(|items| items.contains(&gear)),
            state == RowState::BehindTab
        );
        assert!(
            !inventory
                .outside
                .contains(&Spare::Missing("panels.detects_gear"))
        );
    }
}

/// A missing snapshot, a missing currency and Overview have separate recovery conditions.
#[test]
fn unavailable_readouts_follow_their_own_input_outside_overview() {
    let rows = derive(&|k| k == MARKET, 2, 0);
    for (has_market, has_trade_mode, missing) in [
        (true, false, vec![TRADE_MODE]),
        (false, true, vec![MARKET]),
        (false, false, vec![MARKET, TRADE_MODE]),
    ] {
        let facts = WindowFacts {
            has_market,
            has_trade_mode,
            ..SINGLE
        };
        let inventory = list(&rows, facts, &|_| RowState::Shown);
        assert_eq!(
            inventory.unseen[&Reason::CoreData]
                .iter()
                .map(|i| i.key())
                .collect::<Vec<_>>(),
            missing
        );
        let overview = list(
            &rows,
            WindowFacts {
                auto_overview: true,
                ..facts
            },
            &|_| RowState::Shown,
        );
        assert!(!overview.unseen.contains_key(&Reason::CoreData));
        for key in [MARKET, TRADE_MODE] {
            assert!(
                overview.unseen[&Reason::OneCore]
                    .iter()
                    .any(|i| i.key() == key)
            );
        }
    }
}
