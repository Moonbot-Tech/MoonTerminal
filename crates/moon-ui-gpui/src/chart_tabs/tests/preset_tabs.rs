//! Presets and the chart tabs beside Main, on the real strip.

use moon_core::config::presets::sections::chart_view::ChartViews;
use moon_core::config::presets::{LoadResult, MINE_AUTO, MINE_MANUAL, PresetId, Sections};
use moon_core::config::{ChartBucket, DetectViewFile, ProfileAge, WindowLayout};
use serde_json::json;

use super::host::{GROUP, with_tabs};
use crate::persistence::chart_persist::ChartTabSpec;
use crate::shell::presets::sections::chart_view::apply_views;
use crate::shell::presets::{boot_state, seed_charts};
use crate::test_support::fixtures::in_own_data_dir;

/// Coming back to "Mine" must not give one set's settings to its neighbour.
#[test]
fn a_returning_preset_keeps_each_tabs_own_settings() {
    in_own_data_dir(
        concat!(
            module_path!(),
            "::a_returning_preset_keeps_each_tabs_own_settings"
        ),
        || {
            let specs = [(100_000, false), (100_001, true)].map(|(num, book)| {
                let mut spec = ChartTabSpec::new(GROUP.into(), num, ChartBucket::Shared);
                spec.custom_coins = Some(vec![(1, "XALPHAUSDT".into())]);
                spec.orderbook_enabled = Some(book);
                spec
            });
            with_tabs(specs.to_vec(), |tabs, visual| {
                visual.update(|_, cx| {
                    let backend = tabs.read(cx).backend.clone();
                    let books = |cx: &gpui::App| {
                        let views = tabs.read(cx).tab_views(cx);
                        let sets = views.into_iter().filter(|tab| !tab.main);
                        sets.map(|tab| tab.view.orderbook_enabled)
                            .collect::<Vec<_>>()
                    };
                    let own = vec![Some(false), Some(true)];
                    assert_eq!(books(cx), own);
                    let remembered = tabs.read(cx).preset_view(cx);
                    apply_views(&backend, GROUP, remembered.clone(), true, cx);
                    assert_eq!(books(cx), own);
                    // A value no tab shows any more is still restored, and a saved preset
                    // levels the tabs as before.
                    let mut other = remembered.clone();
                    other.add_to.as_mut().expect("sets").show_zone = Some(false);
                    apply_views(&backend, GROUP, other, true, cx);
                    assert_eq!(books(cx), [Some(false), Some(false)]);
                    let mut level = ChartViews {
                        add_to: remembered.add_to,
                        ..Default::default()
                    };
                    level.add_to.as_mut().expect("sets").orderbook_enabled = Some(true);
                    apply_views(&backend, GROUP, level, false, cx);
                    assert_eq!(books(cx), [Some(true), Some(true)]);
                });
            });
        },
    );
}

/// Tabs that stay closed after a restart, or open with their own settings, are not an edit.
#[test]
fn an_upgraded_strip_is_not_edited_by_its_extra_tabs() {
    in_own_data_dir(
        concat!(
            module_path!(),
            "::an_upgraded_strip_is_not_edited_by_its_extra_tabs"
        ),
        || {
            let mut closed = ChartTabSpec::new(GROUP.into(), 7, ChartBucket::Shared);
            closed.show_zone = Some(false);
            let mut open = ChartTabSpec::new(GROUP.into(), 100_000, ChartBucket::Shared);
            open.custom_coins = Some(vec![(1, "XALPHAUSDT".into())]);
            let specs = vec![closed, open];
            with_tabs(specs.clone(), move |tabs, visual| {
                visual.update(|_, cx| {
                    let layout = WindowLayout::default();
                    let (mut state, _, _) = boot_state(
                        LoadResult::Absent,
                        ProfileAge::Established,
                        &[GROUP.into()],
                        &layout,
                        &Default::default(),
                        None,
                        &DetectViewFile::default(),
                    );
                    assert!(seed_charts(&mut state, &layout, &specs));
                    let live = tabs.read(cx);
                    let captured = Sections::from([
                        ("chart_tabs".into(), json!(live.preset_kinds(cx))),
                        ("chart_view".into(), json!(live.preset_view(cx))),
                    ]);
                    for id in [MINE_MANUAL, MINE_AUTO].map(PresetId::from) {
                        state.remember(GROUP, &id, captured.clone());
                        assert!(
                            !state.is_edited(GROUP, &id, |_| Sections::new()),
                            "{}",
                            id.0
                        );
                    }
                });
            });
        },
    );
}
