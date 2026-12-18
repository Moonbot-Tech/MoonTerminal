use std::collections::HashSet;
use std::time::{Duration, Instant};

use moon_core::config::LiteCfg;

use super::{LiteControl, LiteKind, LiteSection, LiteView, stored_hides};

/// Protects the persisted ids: two controls sharing a key would share one saved choice, so hiding
/// one would silently hide the other on the next start.
#[test]
fn every_control_has_its_own_stable_key_and_label() {
    let keys: HashSet<_> = LiteControl::ALL.iter().map(|c| c.key()).collect();
    assert_eq!(keys.len(), LiteControl::ALL.len());
    let labels: HashSet<_> = LiteControl::ALL.iter().map(|c| c.label_key()).collect();
    assert_eq!(labels.len(), LiteControl::ALL.len());
    // The popup groups by section in `ALL` order, so a section must be one contiguous run.
    for section in LiteSection::ALL {
        let first = LiteControl::ALL.iter().position(|c| c.section() == section);
        let last = LiteControl::ALL
            .iter()
            .rposition(|c| c.section() == section);
        let (first, last) = (first.unwrap(), last.unwrap());
        assert!(
            LiteControl::ALL[first..=last]
                .iter()
                .all(|c| c.section() == section),
            "{section:?} controls must be listed together"
        );
    }
}

/// Protects the developer's never-hide list: the core selector, the emulator/real tag and the
/// stop loss stay on screen in Lite whatever is stored, and the size strip can never drop below
/// one button.
#[test]
fn the_never_hidden_controls_survive_any_stored_choice() {
    let mut cfg = LiteCfg {
        on: true,
        ..LiteCfg::default()
    };
    for control in LiteControl::ALL {
        cfg.set_shown(control.key(), control.lite_default(), false);
    }
    cfg.size_buttons = 0;
    let view = LiteView {
        cfg: Some(cfg),
        reveal: None,
    };
    let never_hidden: Vec<_> = LiteControl::ALL
        .into_iter()
        .filter(|c| c.kind() == LiteKind::Toggle { hideable: false })
        .collect();
    assert_eq!(
        never_hidden,
        vec![
            LiteControl::CoreSelector,
            LiteControl::TradeModeTag,
            LiteControl::StopLoss
        ]
    );
    for control in never_hidden {
        assert!(view.shows(control), "{control:?} must stay on screen");
    }
    assert!(view.shows(LiteControl::SizeButtons));
    assert_eq!(view.size_buttons(), 1);
    assert!(
        !view.shows(LiteControl::Clock),
        "a hideable control obeys the stored choice"
    );
}

/// Protects the newcomer set the developer specified: what a fresh Lite profile shows.
#[test]
fn the_newcomer_set_matches_the_specification() {
    let view = LiteView {
        cfg: Some(LiteCfg {
            on: true,
            ..LiteCfg::default()
        }),
        reveal: None,
    };
    let shown: Vec<_> = LiteControl::ALL
        .into_iter()
        .filter(|&c| view.shows(c))
        .collect();
    assert_eq!(
        shown,
        vec![
            LiteControl::CoreSelector,
            LiteControl::TradeModeTag,
            LiteControl::Balance,
            LiteControl::Clock,
            LiteControl::SizeButtons,
            LiteControl::Leverage,
            LiteControl::StopLoss,
            LiteControl::TakeProfit,
            LiteControl::Live,
            LiteControl::Strategies,
            LiteControl::Settings,
            LiteControl::ChartCoinSearch,
            LiteControl::ChartScale,
            LiteControl::TabOrders,
            LiteControl::TabAssets,
            LiteControl::TabDetects,
        ]
    );
    assert_eq!(view.size_buttons(), 3);
    assert_eq!(view.sell_buttons(), 0);
    assert!(
        !view.shows(LiteControl::SellButtons),
        "zero S buttons draws no strip"
    );
}

/// Protects Full mode: the per-control set describes Lite only and must hide nothing in Full.
#[test]
fn full_mode_shows_everything_whatever_lite_stores() {
    let view = LiteView::default();
    for control in LiteControl::ALL {
        assert!(view.shows(control), "{control:?} hidden in Full");
    }
    assert_eq!(view.size_buttons(), 6);
    assert_eq!(view.sell_buttons(), 6);
}

/// Protects «Show»: a hidden control is drawn while it flashes and hidden again once the flash is
/// over, and a flashing count strip shows all of its buttons.
#[test]
fn a_hidden_control_is_drawn_only_while_it_flashes() {
    let cfg = Some(LiteCfg {
        on: true,
        ..LiteCfg::default()
    });
    let flashing = LiteView {
        cfg: cfg.clone(),
        reveal: Some((LiteControl::Ticker, Instant::now())),
    };
    assert!(flashing.shows(LiteControl::Ticker));
    assert!(
        !flashing.shows(LiteControl::Quiet),
        "only the flashing control is revealed"
    );

    let over = LiteView {
        cfg: cfg.clone(),
        reveal: Some((
            LiteControl::Ticker,
            Instant::now() - crate::pulse::FLASH - Duration::from_millis(1),
        )),
    };
    assert!(!over.shows(LiteControl::Ticker));

    let sells = LiteView {
        cfg,
        reveal: Some((LiteControl::SellButtons, Instant::now())),
    };
    assert!(sells.shows(LiteControl::SellButtons));
    assert_eq!(sells.sell_buttons(), 6);
}

/// Protects the chart hosts' repaint: they key it on `CHART_STRIP`, so a strip control listed in
/// `ALL` but missing there would flip in the popup and leave the strip drawing the old answer.
#[test]
fn the_chart_strip_list_is_exactly_the_chart_strip_section() {
    let section: Vec<_> = LiteControl::ALL
        .into_iter()
        .filter(|c| c.section() == LiteSection::ChartStrip)
        .collect();
    assert_eq!(section, LiteControl::CHART_STRIP.to_vec());
}

/// Protects the dock: every panel the dock can hold answers `Panel::visible` through a registry
/// entry, so a new dock panel without one fails here instead of being impossible to hide.
#[test]
fn every_dock_panel_has_its_tab_in_the_registry() {
    let names = crate::panels::registry::DOCK_PANELS
        .iter()
        .map(|k| k.name)
        .chain(["Detects"]);
    for name in names {
        let control = LiteControl::for_dock_panel(name)
            .unwrap_or_else(|| panic!("dock panel {name} has no Lite tab"));
        assert_eq!(control.dock_panel_name(), Some(name));
        assert_eq!(control.section(), LiteSection::DockTabs);
    }
    assert_eq!(
        LiteControl::for_dock_panel("ChartTabs"),
        None,
        "charts are never hidden"
    );
}

/// Protects the manual-strategy hotkey rule: silent exactly while Lite is on and hides the
/// cluster, and never for a control that cannot be hidden.
#[test]
fn a_hotkey_is_silenced_only_by_lite_hiding_its_control() {
    let mut cfg = LiteCfg {
        on: true,
        ..LiteCfg::default()
    };
    assert!(stored_hides(Some(&cfg), LiteControl::ManualStrategy));
    assert!(
        !stored_hides(None, LiteControl::ManualStrategy),
        "no section is Full"
    );
    cfg.set_shown(LiteControl::ManualStrategy.key(), false, true);
    assert!(!stored_hides(Some(&cfg), LiteControl::ManualStrategy));
    cfg.set_shown(LiteControl::StopLoss.key(), true, false);
    assert!(!stored_hides(Some(&cfg), LiteControl::StopLoss));
    cfg.on = false;
    cfg.set_shown(LiteControl::ManualStrategy.key(), false, false);
    assert!(!stored_hides(Some(&cfg), LiteControl::ManualStrategy));
}
