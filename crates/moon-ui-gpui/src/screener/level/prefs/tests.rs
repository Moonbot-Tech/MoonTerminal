//! The stored keys, what stands for one that is not there, and how much of a grid fits a window.

use moon_chart::auto_figures::scan::Sought;
use moon_core::config::ChartTabKind;
use moon_core::config::auto_figures::{AutoFigureSet, TfId};
use moon_core::config::layout::ScreenerVolumes;
use moon_core::config::{ScreenerLevels, WindowLayout};

use super::{
    CellTf, EVENTS, Grid, Prefs, SortBy, Volumes, store_event, store_grid, store_most_volatile,
    store_sort, store_timeframe,
};

fn layout(levels: ScreenerLevels) -> WindowLayout {
    let mut layout = WindowLayout::default();
    layout.screener_levels = Some(Box::new(levels));
    layout
}

/// Every choice comes back as it was made, so no two share a key.
#[test]
fn every_choice_reads_back_as_it_was_stored() {
    let read = |change: &dyn Fn(&mut ScreenerLevels)| {
        let mut levels = ScreenerLevels::default();
        change(&mut levels);
        Prefs::saved(&layout(levels))
    };
    for tf in CellTf::ALL {
        assert_eq!(read(&|levels| store_timeframe(levels, tf)).tf, tf);
    }
    for sort in SortBy::ALL {
        assert_eq!(read(&|levels| store_sort(levels, sort)).sort, sort);
    }
    for grid in Grid::ALL {
        assert_eq!(read(&|levels| store_grid(levels, grid)).grid, grid);
    }
    for event in EVENTS {
        assert_eq!(read(&|levels| store_event(levels, event)).event, event);
    }
    // Zero is a choice of its own, all coins, and not the number the tab ships with.
    for coins in [0, 30] {
        let read = read(&|levels| store_most_volatile(levels, coins));
        assert_eq!(read.most_volatile, coins as usize);
    }
}

/// The keys are pinned: renaming one forgets every trader's choice.
#[test]
fn the_stored_keys_are_these() {
    let mut levels = ScreenerLevels::default();
    store_timeframe(&mut levels, CellTf::One(TfId::H4));
    store_sort(&mut levels, SortBy::Range24h);
    store_grid(&mut levels, Grid::ALL[2]);
    assert_eq!(levels.timeframe.as_deref(), Some("240"));
    assert_eq!(levels.sort.as_deref(), Some("range_24h"));
    assert_eq!(levels.grid.as_deref(), Some("4x3"));
    let events = EVENTS.map(|event| {
        store_event(&mut levels, event);
        levels.event.clone()
    });
    let keys = ["breakout", "false_break", "squeeze"].map(|key| Some(key.to_string()));
    assert_eq!((&events[0], &events[1..]), (&None, &keys[..]));
}

/// Nothing stored, or nothing usable, is the tab as shipped — never an error, and never a floor of
/// "not a number" that no coin passes.
#[test]
fn an_unusable_setting_is_the_shipped_one() {
    let shipped = Prefs::saved(&WindowLayout::default());
    assert_eq!(shipped.tf, CellTf::Auto);
    assert_eq!(shipped.sort, SortBy::Level);
    assert_eq!(shipped.event, None);
    assert_eq!(shipped.grid.key(), "3x3");
    assert_eq!(shipped.volumes.floor("2:0"), 5e6);
    assert_eq!(shipped.most_volatile, 50);
    assert!(shipped.volume_bars);
    let odd = Prefs::saved(&layout(ScreenerLevels {
        timeframe: Some("2".into()),
        sort: Some("NEAR".into()),
        event: Some("retest".into()),
        grid: Some("9x9".into()),
        min_volume: Some(f64::NAN),
        ..ScreenerLevels::default()
    }));
    assert_eq!(odd, shipped);
}

/// Changing how a cell looks, or how many there are, ranks nothing anew.
#[test]
fn only_what_moves_the_coins_asks_for_a_ranking() {
    let shipped = Prefs::saved(&WindowLayout::default());
    let mut looks = shipped.clone();
    looks.volume_bars = false;
    looks.grid = Grid::ALL[5];
    looks.figures.opacity = 1.0;
    assert!(!shipped.reranks(&looks));
    looks.volumes = Volumes::saved(&WindowLayout::default(), 0.0);
    assert!(shipped.reranks(&looks));
    let mut pool = shipped.clone();
    pool.most_volatile = 30;
    assert!(shipped.reranks(&pool));
    let mut broken = shipped.clone();
    broken.event = Some(Sought::Breakout);
    assert!(shipped.reranks(&broken) && broken.reranks(&shipped));

    // More places under an order that reads no level: the newcomers have no timeframe yet.
    let mut small = shipped.clone();
    small.sort = SortBy::Volume;
    let mut large = small.clone();
    large.grid = Grid::ALL[5];
    assert!(small.reranks(&large));
    assert!(!large.reranks(&small));
    // An event was looked for on every coin, so every one of them has its timeframe.
    small.event = Some(Sought::Breakout);
    large.event = small.event;
    assert!(!small.reranks(&large));
}

/// A window too small for the grid shows fewer charts, columns and rows on their own, and at least
/// one; a large one never shows more than was chosen.
#[test]
fn a_small_window_drops_charts_instead_of_shrinking_them() {
    let grid = Grid::ALL[4];
    let fit = |w, h| grid.fitting((w, h), (250.0, 130.0)).key();
    assert_eq!(fit(1250.0, 520.0), "5x4");
    assert_eq!(fit(9999.0, 9999.0), "5x4");
    assert_eq!(fit(1249.0, 520.0), "4x4");
    assert_eq!(fit(800.0, 300.0), "3x2");
    assert_eq!(fit(10.0, 0.0), "1x1");
}

/// What coins are picked by is Main's marked rows, on or off the chart and whatever its master
/// switch says, at the tab's own opacity: an edit of what only the chart does changes nothing here, so it starts no scan.
#[test]
fn coins_are_picked_by_the_marked_rows_of_the_one_list() {
    let mut layout = WindowLayout::default();
    let shipped = Prefs::saved(&layout);
    assert_eq!(shipped.figures.rows.len(), 7);
    let main = AutoFigureSet::Chart(ChartTabKind::Main);

    let mut on_chart = layout.auto_figures_of(main);
    on_chart.enabled = false;
    on_chart.opacity = 1.0;
    on_chart.modifier_only = false;
    on_chart.rows.remove(0);
    for row in &mut on_chart.rows {
        row.visible = !row.visible;
    }
    layout.set_auto_figures_of(main, on_chart.clone());
    assert_eq!(Prefs::saved(&layout), shipped);

    on_chart.rows[0].picks_coins = false;
    layout.set_auto_figures_of(main, on_chart);
    assert_eq!(
        Prefs::saved(&layout).figures.rows,
        shipped.figures.rows[1..]
    );
}

/// An empty grid says "nothing" only of what a ranking has answered. Another timeframe or another
/// number of coins finds the same coins on offer — but not under an event, and not when one was
/// just chosen or dropped: until that ranking is in, the grid is being worked on.
#[test]
fn an_event_makes_every_change_a_new_question() {
    let plain = Prefs::saved(&WindowLayout::default());
    let other_tf = |prefs: &Prefs| Prefs {
        tf: CellTf::One(TfId::H1),
        ..prefs.clone()
    };
    assert!(plain.offers_alike(&other_tf(&plain)));
    let sought = Prefs {
        event: Some(Sought::Squeeze),
        ..plain.clone()
    };
    assert!(!sought.offers_alike(&other_tf(&sought)));
    assert!(!sought.offers_alike(&plain) && !plain.offers_alike(&sought));
    let floor = Prefs {
        volumes: Volumes::saved(&WindowLayout::default(), 0.0),
        ..plain.clone()
    };
    assert!(!plain.offers_alike(&floor));
}

/// The least turnover stored before the exchanges had each its number goes on ruling the tab, and only
/// the exchange shown asks for a ranking when its number moves.
///
/// Mutation: the shipped number in place of the stored one while the shared set is not there; every
/// edit of the set, that of the lock included, ranking the market anew.
#[test]
fn a_ranking_is_asked_for_by_the_floors_of_what_is_shown() {
    let mut saved = ScreenerLevels {
        min_volume: Some(2e7),
        ..ScreenerLevels::default()
    };
    let old = Prefs::saved(&layout(saved.clone()));
    assert_eq!(old.volumes.floor("2:0"), 2e7);

    let mut volumes = ScreenerVolumes::starting(2e7);
    volumes.set_unlocked(true);
    saved.volumes = Some(volumes.clone());
    let unlocked = Prefs::saved(&layout(saved.clone()));
    assert!(unlocked != old && !old.reranks(&unlocked) && old.offers_alike(&unlocked));

    volumes.set_floor("2:0", 1e6);
    saved.volumes = Some(volumes);
    let edited = Prefs::saved(&layout(saved));
    assert!(unlocked.reranks(&edited) && !unlocked.offers_alike(&edited));
    for (shown, moves) in [("2:0", true), ("13:77", false)] {
        let only = |prefs: &Prefs| Prefs {
            exchange: Some(shown.into()),
            ..prefs.clone()
        };
        assert_eq!(only(&unlocked).reranks(&only(&edited)), moves, "{shown}");
    }
}
