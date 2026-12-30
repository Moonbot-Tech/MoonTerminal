//! After the last declared tab disappears a visible strip still has its search field.

use super::super::{MAIN, key};
use super::{GROUP, Tab, anchors, install, other_row, with_cores};
use gpui::Modifiers;
use moon_core::config::presets::sections::{
    blocks::{BlockSettings, ChartBlock},
    chart_tabs::TabKind,
};

/// Use a real suggestion in the search popup. The placeholder Main must remain unrecorded
/// until the explicit pick, then become both the visible chart and a tab of the preset.
fn first_pick(test: &str, moved: bool) {
    const SEARCH: &[&str] = &["chart.coin_search"];
    with_cores(test, move |app, backend| {
        backend.update(app, |b, _| {
            b.presets.group_mut(GROUP);
            b.presets_writable = true;
            b.push_recent_coin(MAIN.0, MAIN.1);
        });
        let (mut s, row) = other_row(app, backend.clone(), if moved { SEARCH } else { &[] });
        backend.update(app, |b, cx| {
            b.edit_block(
                GROUP,
                "ChartTabs",
                |entry| {
                    entry.settings = Some(BlockSettings::Chart(ChartBlock {
                        tabs: Vec::new(),
                        shown: None,
                        strip: Some(true),
                    }));
                },
                cx,
            );
        });
        install(&mut s, if moved { &[] } else { SEARCH });
        s.tabs(|tabs, _| {
            assert!(tabs.host_visible && tabs.strip_visible());
            assert_eq!(tabs.active, Tab::Main);
            assert!(!tabs.includes_tab(&Tab::Main));
        });
        let field = if moved {
            anchors(&s, &row)[0]
        } else {
            s.visual.debug_bounds("coin-field").expect("native search")
        };
        s.visual.simulate_click(field.center(), Modifiers::none());
        s.draw();
        assert!(
            s.visual.debug_bounds("chart-coin-list").is_some(),
            "an empty strip rejected the search"
        );
        s.tabs(|tabs, _| {
            assert!(
                tabs.block.as_ref().unwrap().tabs.is_empty(),
                "opening the field alone changed the preset"
            )
        });
        let hit = s
            .visual
            .debug_bounds("coin-row")
            .expect("recent coin")
            .center();
        s.visual.simulate_click(hit, Modifiers::none());
        s.draw();
        assert!(s.visual.debug_bounds("chart-coin-list").is_none());
        assert_eq!(
            s.active_chart().expect("the pick must reveal Main").market,
            key(MAIN)
        );
        s.tabs(|tabs, cx| {
            let b = tabs.backend.read(cx);
            let block =
                crate::chart_tabs::blocks::chart(b, GROUP, "ChartTabs").expect("chart block");
            assert_eq!(block.tabs.len(), 1);
            assert_eq!(block.tabs[0].kind, TabKind::Main);
            assert_eq!(tabs.active, Tab::Main);
        });
        s.close();
    });
}

/// Reaching the controller through a moved field must remain possible before a tab exists.
#[test]
fn moved_search_creates_the_first_main_on_a_pick() {
    first_pick(
        concat!(
            module_path!(),
            "::moved_search_creates_the_first_main_on_a_pick"
        ),
        true,
    );
}

/// A native field must not leave the picked market in an invisible stack.
#[test]
fn native_search_creates_the_first_main_on_a_pick() {
    first_pick(
        concat!(
            module_path!(),
            "::native_search_creates_the_first_main_on_a_pick"
        ),
        false,
    );
}
