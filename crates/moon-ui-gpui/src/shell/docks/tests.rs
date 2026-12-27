// NOT `use super::*`: the glob would pull in the `gpui::test` macro, and `#[test]` would
// expand into itself (recursion limit).
use std::rc::Rc;

use gpui::{AppContext as _, IntoElement as _};
use moon_core::config::WorkspaceMode::{AutoTrading, Classic};
use moon_ui::{DockArea, DockItem, MoonDockPanel, PanelView};

use super::{
    DockOpenRequest, OpenAction, Shell, dock_placement_key_belongs_to, insert_beside_charts,
    on_demand_panel, open_action, open_dock_panel, tree_outline,
};

/// A fitted split and its narrow tab projection must both repin at the preferred width.
#[gpui::test]
fn exchange_books_detach_captures_the_preferred_split_basis(cx: &mut gpui::TestAppContext) {
    use moon_ui::{
        DockAreaState, DockTopologyByName, DockTopologyNode as Node, PanelInfo, PanelState,
    };
    let mut layout = DockTopologyByName {
        center: Node::Split {
            horizontal: true,
            items: vec![
                Node::Panel {
                    name: "ChartTabs".into(),
                },
                Node::Panel {
                    name: "ExchangeBooks".into(),
                },
            ],
            sizes: vec![None, Some(398.)],
        },
        ..Default::default()
    };
    let mut fit = crate::shell::presets::DockFit::default();
    // Wide enough to keep both panes but too narrow for the preferred three books.
    fit.fit(&mut layout, [960., 500.]);
    let Node::Split { sizes, .. } = &layout.center else {
        panic!("chart and books")
    };
    let fitted = sizes[1].expect("books");
    assert!(fitted < 398.);
    let state = DockAreaState {
        center: PanelState::new("")
            .child(PanelState::new("ChartTabs"))
            .child(PanelState::new("ExchangeBooks"))
            .info(PanelInfo::stack(vec![0., fitted], true)),
        ..Default::default()
    };
    let Some(super::DockSlot::Split(super::DockSplitSlot { size, .. })) =
        super::captured_slot(state, "ExchangeBooks", Some(&fit))
    else {
        panic!("split slot")
    };
    assert_eq!(size, 398.);
    fit.fit(&mut layout, [360., 500.]);
    assert!(matches!(layout.center, Node::Tabs { .. }));
    let tabbed = DockAreaState {
        center: PanelState::new("tabs")
            .child(PanelState::new("ChartTabs"))
            .child(PanelState::new("ExchangeBooks"))
            .info(PanelInfo::tabs(1)),
        ..Default::default()
    };
    assert!(matches!(
        super::captured_slot(tabbed, "ExchangeBooks", Some(&fit)),
        Some(super::DockSlot::Split(super::DockSplitSlot {
            size: 398.,
            ..
        }))
    ));
    let split = super::DockSplitSlot {
        siblings: vec!["ChartTabs".into()],
        slot_panels: vec!["ChartTabs".into()],
        placement: 1,
        index: 1,
        size,
        sibling_size: 0.,
    };
    cx.update(moon_ui::init);
    let handle = cx.add_window(|window, cx| DockArea::new("repin", None, window, cx));
    let dock = handle.root(cx).expect("live test dock");
    cx.update_window(handle.into(), |_, window, cx| {
        dock.update(cx, |area, cx| {
            area.set_center(DockItem::Panel(panel("ChartTabs")), window, cx)
        });
        insert_beside_charts(&dock, Some(&split), panel("ExchangeBooks"), window, cx);
        let Node::Split { sizes, .. } = dock.read(cx).topology_by_name(cx).center else {
            panic!("repinned split")
        };
        assert_eq!(sizes, [None, Some(398.)]);
    })
    .expect("repin");
}

/// Home tabs must still re-home on close, and an unknown name must never create a panel.
#[test]
fn only_registered_panels_without_a_home_open_beside_charts_and_close_for_good() {
    assert!(on_demand_panel("ExchangeBooks").is_some());
    assert!(on_demand_panel("Orders").is_none());
    for kind in crate::panels::registry::DOCK_PANELS {
        let expected = kind.home_order.is_none();
        assert_eq!(
            on_demand_panel(kind.name).is_some(),
            expected,
            "{}",
            kind.name
        );
    }
    assert!(on_demand_panel("Unknown").is_none());
}

/// Re-homing a closed book would recreate its subscriptions. Repinning must keep Main visible.
#[test]
fn on_demand_close_precedes_rehome_and_repin_uses_the_chart_split() {
    let docks = include_str!("../docks.rs");
    let workspace = include_str!("../workspace.rs");
    let classic = docks
        .split_once("fn defer_restore_closed_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    }"))
        .expect("Classic close handler")
        .0;
    let auto = workspace
        .split_once("fn rehome_auto_panel_from_user(")
        .and_then(|(_, tail)| tail.split_once("\n    }"))
        .expect("Auto close handler")
        .0;
    let remove = classic
        .split_once("restore_panel_to_home_tabs(")
        .and_then(|(before, _)| before.split_once("on_demand_panel(&panel_name).is_some()"))
        .and_then(|(_, branch)| branch.split_once("return;"))
        .expect("on-demand close must return before ordinary re-home")
        .0;
    assert!(remove.contains("remove_panel_by_name("));
    assert!(auto.contains("rehome_auto_panel("));
    assert!(!auto.contains("defer_restore_closed_panel("));
    let repin = docks
        .split_once("fn restore_panel_to_home_tabs(")
        .and_then(|(_, tail)| tail.split_once("\n}"))
        .and_then(|(body, _)| body.split_once("if on_demand_panel(panel_name).is_some()"))
        .and_then(|(_, tail)| tail.split_once("return;"))
        .expect("repin must handle on-demand panels separately")
        .0;
    assert!(repin.contains("insert_beside_charts("));
    assert!(
        repin.contains("split.as_ref()"),
        "repin must supply the remembered sizes"
    );
}

/// A pending open must neither survive Auto entry nor duplicate a detached window.
#[test]
fn dock_open_respects_mode_and_existing_instances() {
    for docked in [false, true] {
        for detached in [false, true] {
            assert_eq!(open_action(AutoTrading, docked, detached), OpenAction::Drop);
        }
    }
    assert_eq!(open_action(Classic, true, false), OpenAction::Activate);
    assert_eq!(open_action(Classic, true, true), OpenAction::Activate);
    assert_eq!(open_action(Classic, false, true), OpenAction::Leave);
    assert_eq!(open_action(Classic, false, false), OpenAction::Insert);
}

/// Minimal named surface for testing the real MoonUI tree without a trading session.
fn panel(name: &'static str) -> Rc<dyn PanelView> {
    Rc::new(MoonDockPanel::new(name, name, |_, _| {
        gpui::div().into_any_element()
    }))
}

/// Reopening a preset-hidden book must recover its original entity exactly once without
/// stealing the other hidden panel from the same workspace.
#[gpui::test]
fn reopening_a_parked_book_preserves_the_view(cx: &mut gpui::TestAppContext) {
    cx.update(moon_ui::init);
    cx.update(|cx| {
        let books = panel("ExchangeBooks");
        let coins = panel("Coins");
        let mut parked = vec![coins.clone(), books.clone()];
        let resumed =
            super::take_parked_panel(&mut parked, "ExchangeBooks", cx).expect("parked book");
        assert!(Rc::ptr_eq(&resumed, &books));
        assert!(super::take_parked_panel(&mut parked, "ExchangeBooks", cx).is_none());
        assert_eq!(parked.len(), 1);
        assert!(Rc::ptr_eq(&parked[0], &coins));
    });
}

/// A tab insertion hides the chart, while an indexed insertion can move other splits.
/// Both first open and repin must wrap only the chart slot and leave the rest in place.
#[gpui::test]
fn open_and_repin_preserve_the_chart_and_other_splits(cx: &mut gpui::TestAppContext) {
    cx.update(moon_ui::init);
    let handle = cx.add_window(|window, cx| DockArea::new("dock-test", None, window, cx));
    let dock = handle.root(cx).expect("live test dock");
    cx.update_window(handle.into(), |_, window, cx| {
        let weak = dock.downgrade();
        let center = Shell::default_classic_center(
            panel("ChartTabs"),
            panel("Detects"),
            vec![panel("Orders"), panel("Log")],
            &weak,
            window,
            cx,
        );
        dock.update(cx, |area, cx| area.set_center(center, window, cx));
        let books = DockOpenRequest {
            group: "GROUP_A".into(),
            name: "Books",
            strip: None,
        };
        open_dock_panel(
            &dock,
            &books,
            Classic,
            None,
            |_, _| panel("Books"),
            window,
            cx,
        );
        let expected = "Split(V)[Split(H)[Split(H)[Panel(ChartTabs), Panel(Books)], Panel(Detects)], Tabs@0[Orders,Log]]";
        assert_eq!(tree_outline(&dock.read(cx).dump(cx).center), expected);
        open_dock_panel(
            &dock,
            &books,
            Classic,
            None,
            |_, _| panic!("repeat open rebuilt the panel"),
            window,
            cx,
        );
        assert_eq!(tree_outline(&dock.read(cx).dump(cx).center), expected);
        dock.update(cx, |area, cx| {
            assert!(area.remove_panel_by_name("Books", window, cx));
        });
        insert_beside_charts(&dock, None, panel("Books"), window, cx);
        assert_eq!(tree_outline(&dock.read(cx).dump(cx).center), expected);

        let tabs = DockItem::tabs(vec![panel("Log"), panel("ChartTabs")], &weak, window, cx);
        dock.update(cx, |area, cx| area.set_center(tabs, window, cx));
        insert_beside_charts(&dock, None, panel("Books"), window, cx);
        assert_eq!(
            tree_outline(&dock.read(cx).dump(cx).center),
            "Split(H)[Tabs@1[Log,ChartTabs], Panel(Books)]"
        );

        let tabs = DockItem::tabs(vec![panel("Orders"), panel("Log")], &weak, window, cx);
        dock.update(cx, |area, cx| area.set_center(tabs, window, cx));
        insert_beside_charts(&dock, None, panel("Books"), window, cx);
        assert_eq!(
            tree_outline(&dock.read(cx).dump(cx).center),
            "Tabs@2[Orders,Log,Books]"
        );
    })
    .expect("test window update");
}

/// Removing the `quitting` gate from `docks.rs:drain_repin_requests` must fail: a detached panel
/// window dies with the application, and draining its release-queued repin at that moment docks the
/// panel and consumes its `DetachedSpec`, so the next launch starts with the detachment lost.
#[test]
fn repin_drain_refuses_to_dock_panels_while_quitting() {
    let source = include_str!("../docks.rs");
    let body = source
        .split("pub(super) fn drain_repin_requests")
        .nth(1)
        .and_then(|tail| tail.split("pub(super) fn defer_detach_panel").next())
        .expect("drain_repin_requests must exist");
    let gate = body
        .find("if self.backend.read(cx).quitting")
        .expect("the repin drain must refuse to run during application quit");
    let consume = body
        .find("b.repin_request")
        .expect("the repin drain must consume queued requests");
    assert!(
        gate < consume,
        "the quit gate must precede consuming the queue, or the requests are lost either way"
    );
    // The restore itself runs a deferred turn later, so one check is not enough: the quit can land
    // between the two, and on Linux — where a release cannot be attributed to the user — this
    // second read is the only thing left standing between the exit and a deleted `DetachedSpec`.
    let deferred = body
        .split("cx.defer(")
        .nth(1)
        .expect("the restore must stay deferred out of the Backend observer");
    assert!(
        deferred.contains("quitting"),
        "the deferred restore must re-read the exit flag before docking the panel"
    );
}

/// Replacing `shell/docks.rs:dock_placement_key_belongs_to` with a plain prefix check must fail:
/// resetting group `g` would erase `gx` or `g:sub` placement state and silently damage another
/// group's layout.
#[test]
fn dock_placement_key_matches_only_its_own_group() {
    assert!(dock_placement_key_belongs_to("g:Report", "g"));
    assert!(dock_placement_key_belongs_to("g:Orders", "g"));
    assert!(!dock_placement_key_belongs_to("gx:Report", "g"));
    assert!(!dock_placement_key_belongs_to("g:sub:Report", "g"));
    assert!(!dock_placement_key_belongs_to("g-archive:Report", "g"));
    assert!(!dock_placement_key_belongs_to("g", "g"));
}
