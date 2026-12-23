//! Regression checks for shared report-axis cache identities.

use super::*;
use gpui::AppContext as _;

/// Failing to return the same allocation would restore per-tick axis allocation.
#[test]
fn axis_cache_hits_on_same_epoch_and_zone() {
    let axis = Arc::new(moon_core::db::ReportAxis::from_measured(
        Default::default(),
        jiff::tz::TimeZone::UTC,
    ));
    let entries = vec![(jiff::tz::TimeZone::UTC, (1, 2), axis.clone())];
    let hit = axis_cache_lookup(&entries, &jiff::tz::TimeZone::UTC, (1, 2)).unwrap();
    assert!(Arc::ptr_eq(&hit, &axis));
}

/// Ignoring the fleet epoch would keep corrected report timestamps on the old offset.
#[test]
fn axis_cache_misses_when_offset_epoch_moves() {
    let axis = Arc::new(moon_core::db::ReportAxis::from_measured(
        Default::default(),
        jiff::tz::TimeZone::UTC,
    ));
    let entries = vec![(jiff::tz::TimeZone::UTC, (1, 2), axis)];
    assert!(axis_cache_lookup(&entries, &jiff::tz::TimeZone::UTC, (2, 2)).is_none());
}

/// Ignoring the zone would reuse another window's civil-day boundaries.
#[test]
fn axis_cache_keeps_separate_entries_per_zone() {
    let utc = Arc::new(moon_core::db::ReportAxis::from_measured(
        Default::default(),
        jiff::tz::TimeZone::UTC,
    ));
    let warsaw = Arc::new(moon_core::db::ReportAxis::from_measured(
        Default::default(),
        jiff::tz::TimeZone::get("Europe/Warsaw").unwrap(),
    ));
    let entries = vec![
        (jiff::tz::TimeZone::UTC, (1, 2), utc.clone()),
        (
            jiff::tz::TimeZone::get("Europe/Warsaw").unwrap(),
            (1, 2),
            warsaw.clone(),
        ),
    ];
    assert!(Arc::ptr_eq(
        &axis_cache_lookup(&entries, &jiff::tz::TimeZone::UTC, (1, 2)).unwrap(),
        &utc
    ));
    assert!(Arc::ptr_eq(
        &axis_cache_lookup(
            &entries,
            &jiff::tz::TimeZone::get("Europe/Warsaw").unwrap(),
            (1, 2)
        )
        .unwrap(),
        &warsaw
    ));
    assert!(
        axis_cache_lookup(
            &entries,
            &jiff::tz::TimeZone::get("Asia/Tokyo").unwrap(),
            (1, 2)
        )
        .is_none()
    );
}

/// Omitting either configured id or durable uid would retain a removed core's report mapping.
#[test]
fn axis_cache_misses_when_server_uid_set_changes() {
    let original = axis_servers_key([(41, 51), (42, 52)].into_iter());
    let axis = Arc::new(moon_core::db::ReportAxis::from_measured(
        Default::default(),
        jiff::tz::TimeZone::UTC,
    ));
    let entries = vec![(jiff::tz::TimeZone::UTC, (1, original), axis)];
    for mapping in [[(41, 53), (42, 52)], [(43, 51), (42, 52)]] {
        let changed = axis_servers_key(mapping.into_iter());
        assert!(axis_cache_lookup(&entries, &jiff::tz::TimeZone::UTC, (1, changed)).is_none());
    }
}

/// Draws nothing and counts the report-revision wakes an open report surface would get.
struct Surface(usize);

impl gpui::Render for Surface {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::div()
    }
}

/// A rename commits no rows, so without this wake an open Report and Analytics keep the old name
/// until the next trade, and a window titled by a core keeps it until it is reopened.
#[gpui::test]
fn a_core_rename_reaches_open_surfaces_and_titles(cx: &mut gpui::TestAppContext) {
    let before = crate::test_support::fixtures::app_config(2).servers;
    let name = std::rc::Rc::new(std::cell::RefCell::new(before[0].name.clone()));
    let reports = cx.new(|_| crate::ReportRevision);
    let window = cx.add_window(|_, cx| {
        cx.observe(&reports, |this: &mut Surface, _, _| this.0 += 1)
            .detach();
        Surface(0)
    });
    let title = name.clone();
    cx.update(|cx| {
        crate::window::titles::track(
            window.into(),
            false,
            move |_: &App| format!("MoonTerminal - {}", title.borrow()),
            cx,
        );
    });
    let wakes = |cx: &mut gpui::TestAppContext| window.update(cx, |this, _, _| this.0).unwrap();

    let mut recoloured = before.clone();
    recoloured[0].color = [9, 9, 9];
    cx.update(|cx| publish_core_names(&before, &recoloured, &reports, cx));
    assert_eq!(wakes(cx), 0, "nothing was renamed");

    let mut after = before.clone();
    after[0].name = "UNIT_01".into();
    *name.borrow_mut() = after[0].name.clone();
    cx.update(|cx| publish_core_names(&before, &after, &reports, cx));
    assert_eq!(wakes(cx), 1);
    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    assert_eq!(
        visual.window_title().as_deref(),
        Some("MoonTerminal - UNIT_01")
    );
}

/// The report database answers with the name a core had at its newest trade, so a list read after
/// a rename must be renamed too, or the selector goes back to the old name on the next read.
#[test]
fn a_core_list_read_after_a_rename_takes_the_configured_names() {
    let names = CoreNames::from_pairs([(1, "UNIT_01")]);
    let mut stored = vec![(1, "CORE_A".to_string()), (9, "CORE_X".to_string())];
    apply_core_names(&names, &mut stored);
    assert_eq!(
        stored,
        [(1, "UNIT_01".to_string()), (9, "CORE_X".to_string())]
    );
}
