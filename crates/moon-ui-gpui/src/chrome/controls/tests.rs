//! Drive two real clock placements and compare their anchors to their independent layout slots.

use super::{ControlHost, PopupAnchor, draw, unavailable};
use crate::{Backend, shell::presets::tests::terminal::Terminal, test_support::fixtures};
use gpui::{
    Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    Window, div, px,
};
use moon_core::config::{
    WorkspaceMode,
    presets::{
        edit::spare::Reason,
        sections::bars::{BarId, controls},
    },
};
use moon_ui::{MoonPalette, h_flex};

thread_local! {
    /// Count visits before any drawing or invalidate decision, including unchanged snapshots.
    pub(crate) static ROW_FACTS: std::cell::Cell<(usize,usize)>=const {std::cell::Cell::new((0,0))};
}

/// Header and toolbar have independent caches. Isolate work done for the two visiting hosts.
pub(super) fn record_facts(row: &BarId) {
    let (chart, panel) = ROW_FACTS.get();
    match row {
        BarId::Chart => ROW_FACTS.set((chart + 1, panel)),
        BarId::Panel(_) => ROW_FACTS.set((chart, panel + 1)),
        _ => {}
    }
}

const GROUP: &str = "UNIT_01";
const SLOTS: [&str; 3] = ["clock-first", "clock-copy", "clock-panel"];

/// Check the actual allocations as well as equality: identical data rebuilt per button
/// wastes the whole core and slot scan. A subsequent row must see an updated snapshot.
#[test]
fn visiting_header_faces_share_one_snapshot_only_for_the_current_row() {
    use super::{Facts, RowControls};

    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::visiting_header_faces_share_one_snapshot_only_for_the_current_row"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut cx = Terminal::app();
                let backend = cx.update(|app| fixtures::backend_with_cores(2, app));
                let window = cx.add_empty_window();
                window.update(|w, app| {
                    let read = |row: &RowControls, key: &'static str, app: &gpui::App| {
                        let host = ControlHost {
                            window: w.window_handle(),
                            group: GROUP,
                            row: &BarId::Trading,
                            host: "trading",
                            place: key,
                            count: None,
                            tab: None,
                        };
                        let Some(Facts::Header(inputs)) = row.facts(key, &host, &backend, app)
                        else {
                            panic!("no header inputs for {key}")
                        };
                        inputs
                    };
                    backend.update(app, |b, _| b.layout.header_clock_zone = Some("UTC".into()));
                    let first = RowControls::default();
                    let core = read(&first, controls::CORE, app);
                    let shared = first.header.get().expect("core snapshot").clone();
                    let ticker = read(&first, "header.ticker", app);
                    assert_eq!(
                        std::rc::Rc::strong_count(&shared),
                        4,
                        "row, probe and two faces"
                    );
                    let clock = read(&first, "header.clock", app);
                    backend.update(app, |b, _| {
                        b.layout.header_clock_zone = Some("Australia/Eucla".into())
                    });
                    let next = RowControls::default();
                    assert!(
                        core == read(&next, controls::CORE, app),
                        "core woke with the clock"
                    );
                    assert!(
                        ticker == read(&next, "header.ticker", app),
                        "ticker woke with the clock"
                    );
                    assert!(clock != read(&next, "header.clock", app));
                    assert!(!std::rc::Rc::ptr_eq(&shared, next.header.get().unwrap()));
                    backend.update(app, |b, _| {
                        b.layout
                            .workspace_mode_by_group
                            .insert(GROUP.into(), WorkspaceMode::AutoTrading);
                    });
                    assert!(
                        core != read(&RowControls::default(), controls::CORE, app),
                        "the core selector must follow the switch to Overview"
                    );
                });
            });
        },
    );
}

/// The same instance name in two windows and a second clock in the first window.
struct Clocks {
    backend: Entity<Backend>,
    anchors: Vec<PopupAnchor>,
}

impl Render for Clocks {
    /// Neither a panel host nor a duplicate may borrow another clock's anchor.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.anchors.clear();
        let mut row = h_flex().gap(px(18.)).pl(px(24.)).pt(px(14.));
        for (index, (host, place)) in [
            ("header", "header.clock"),
            ("header", "header.clock~copy"),
            ("Buttons", "header.clock"),
        ]
        .into_iter()
        .enumerate()
        {
            let bar = if host == "header" {
                BarId::Header
            } else {
                BarId::Panel(host.into())
            };
            let host = ControlHost {
                window: window.window_handle(),
                group: GROUP,
                row: &bar,
                host,
                place,
                count: None,
                tab: None,
            };
            let clock = draw(
                "header.clock",
                host,
                &self.backend,
                None,
                MoonPalette::active(cx),
                cx,
            )
            .expect("clock");
            assert!(
                clock.anchor.bounds.get().is_none(),
                "measurement cannot publish a popup anchor"
            );
            self.anchors.push(clock.anchor.clone());
            row = row.child(
                div()
                    .flex_none()
                    .debug_selector(move || SLOTS[index].into())
                    .child(clock.mount(false).unwrap()),
            );
        }
        row
    }
}

/// A wrapper adding a layout node, offsetting bounds by hand, or indexing by key alone fails here.
#[test]
fn popup_anchors_are_painted_and_scoped_by_window_host_and_place() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::popup_anchors_are_painted_and_scoped_by_window_host_and_place"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut cx = Terminal::app();
                let backend = cx.update(|app| fixtures::backend_with_cores(1, app));
                let mut keys = std::collections::HashSet::new();
                for _ in 0..2 {
                    let (probe, visual) = cx.add_window_view(|_, _| Clocks {
                        backend: backend.clone(),
                        anchors: vec![],
                    });
                    let anchors = probe.read_with(visual, |p, _| p.anchors.clone());
                    assert_eq!(anchors.len(), 3);
                    for (i, anchor) in anchors.into_iter().enumerate() {
                        let slot = visual.debug_bounds(SLOTS[i]).expect("mounted clock");
                        assert_eq!(anchor.bounds.get(), Some(slot));
                        assert!(keys.insert(anchor.key));
                    }
                }
            });
        },
    );
}

/// Moving a core-only control cannot turn the first account into an Overview target.
#[test]
fn overview_suppresses_every_core_specific_face_before_drawing() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::overview_suppresses_every_core_specific_face_before_drawing"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut cx = Terminal::app();
                let backend = cx.update(|app| fixtures::backend_with_cores(2, app));
                backend.update(&mut cx, |b, _| {
                    b.layout
                        .workspace_mode_by_group
                        .insert(GROUP.into(), WorkspaceMode::AutoTrading);
                });
                cx.update(|app| {
                    assert!(backend.read(app).is_auto_overview_scope(GROUP));
                    for key in [
                        controls::MARKET,
                        controls::TRADE_MODE,
                        controls::GEAR,
                        controls::BALANCE,
                        controls::STRATEGY,
                    ] {
                        assert_eq!(
                            unavailable(key, GROUP, &backend, app),
                            Some(Reason::OneCore)
                        );
                    }
                    assert_eq!(unavailable("header.clock", GROUP, &backend, app), None);
                    assert_eq!(unavailable(controls::ALL_CORES, GROUP, &backend, app), None);
                });
            });
        },
    );
}
