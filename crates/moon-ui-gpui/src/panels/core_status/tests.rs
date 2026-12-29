//! Regression tests for Core Status defaults and server-name ordering.
//!
//! The warning detectors (sustained CPU, memory growth) moved to `backend::core_warn`; their tests
//! live beside that engine now.

use super::ordering::natural_cmp;
use super::{CoreStatusMode, mode_ctx_id};
use crate::test_support::{bench, fixtures};

/// Equal CPU and memory and nearby latency readings must fit in four distinct single lines.
#[gpui::test]
fn graph_values_have_separate_lines(cx: &mut gpui::TestAppContext) {
    crate::controls::trigger_fit::probe::at_width(
        cx,
        720.0,
        |_, app| {
            super::chart::server_chart(
                &[(49, 49)].into(),
                &[500, 266].into(),
                &[20].into(),
                "CORE_A".into(),
                super::ChartWindow::Min5,
                0,
                gpui::WeakEntity::new_invalid(),
                moon_ui::MoonPalette::active(app),
                app,
            )
        },
        |frame| {
            let mut labels = ["cpu", "mem", "ping", "exch"]
                .map(|series| frame.bounds(&format!("cs-value-{series}")));
            let width = frame.measure(|app| {
                let text = format!("266 {}", rust_i18n::t!("core_status.ms"));
                crate::design::mono_caption_text_width(app, &text, 400.0)
            });
            assert!(f32::from(labels[2].size.width) >= width, "{}", frame.at);
            labels.sort_by_key(|label| label.origin.y);
            assert!(
                labels
                    .windows(2)
                    .all(|pair| pair[0].bottom() <= pair[1].origin.y)
            );
        },
    );
}

/// Pair the headless model inputs with their configured names and synthetic feed status.
fn bench_status_rows() -> Vec<super::CoreStatusRow> {
    let fixture = fixtures::PanelFixture::new(200, 100, 0, 0, 0);
    let sample = super::layout_fixture::cores().remove(4);
    fixture
        .sessions
        .iter()
        .map(|session| {
            let mut row = sample.clone();
            row.id = session.id;
            row.name.clone_from(&session.name);
            row.status = fixture.store.core(session.id).unwrap().status.clone();
            row.endpoint.as_mut().unwrap().address =
                std::net::IpAddr::from([10, 0, 0, ((session.id - 1) / 10 + 1) as u8]);
            row
        })
        .collect()
}

/// Measure cold grouping on 200 status rows across 20 machines.
#[test]
#[ignore = "bench: S-smooth"]
fn bench_s_core_status_rebuild_200() {
    let rows = bench_status_rows();
    let names = Default::default();
    let addresses: Vec<_> = (1..=20)
        .map(|i| std::net::IpAddr::from([10, 0, 0, i]))
        .collect();
    bench::measure(
        "core_status_rebuild_200_cold_server_aggregation",
        24,
        || {
            let mut groups = super::model::aggregate_servers(&rows);
            super::ordering::assign_server_names(&mut groups, &names, &addresses);
            assert_eq!(groups.len(), 20);
            assert_eq!(
                groups.iter().map(|group| group.cores.len()).sum::<usize>(),
                200
            );
            groups
        },
    );
}

/// Headless production server-card grid for a populated Core Status draw.
struct BenchStatusGrid(Vec<super::ServerStatusGroup>);

impl gpui::Render for BenchStatusGrid {
    /// Build the same card grid as the Servers view, with no live view to receive clicks.
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement, Styled};
        let ordered = super::servers_view::card_order(&self.0, "", false);
        assert_eq!(
            ordered.iter().map(|group| group.cores.len()).sum::<usize>(),
            200
        );
        moon_ui::v_flex()
            .size_full()
            .child(super::servers_view::ordered_server_grid(
                ordered,
                false,
                None,
                None,
                None,
                None,
                &Default::default(),
                &Default::default(),
                1640.0,
                gpui::WeakEntity::new_invalid(),
                cx,
            ))
    }
}

/// Measure a populated repaint of the 200-core Servers grid.
#[test]
#[ignore = "bench: S-smooth"]
fn bench_s_core_status_draw_200() {
    fixtures::on_visual_stack(|| {
        let mut app = fixtures::visual_app();
        let rows = bench_status_rows();
        let groups = super::model::aggregate_servers(&rows);
        let mut visual = super::layout_fixture::open(&mut app, 1640.0, 900.0, move |_, _| {
            BenchStatusGrid(groups)
        });
        bench::measure("core_status_draw_200_populated_servers_grid", 24, || {
            visual.update(|window, cx| {
                window.refresh();
                let _ = window.draw(cx);
            });
        });
    });
}

/// `mode.rs:CoreStatusMode::default` must stay Flat. A fresh panel that opened on Servers would
/// hide the one-row table the toolbar calls Ядра.
#[test]
fn new_core_status_panels_default_to_flat() {
    assert_eq!(CoreStatusMode::default(), CoreStatusMode::Flat);
}

/// `mod.rs:mode_ctx_id` must preserve the dock/window suffix chosen by its argument. Hard-coding
/// the detached flag would let a dock tab silently overwrite the mode a detached Core Status window
/// restores.
#[test]
fn core_status_mode_contexts_are_distinct_for_dock_and_window() {
    assert_eq!(mode_ctx_id(false), "core-status-mode:dock");
    assert_eq!(mode_ctx_id(true), "core-status-mode:win");
    assert_ne!(mode_ctx_id(false), mode_ctx_id(true));
}

/// `mode.rs:CoreStatusMode::code/from_code` must keep the persisted vocabulary. Renaming the
/// Servers variant's code, or treating `"by-ip"` as unknown, would reopen a stored server view
/// on the Flat table. An unknown code follows the fresh-panel default, Flat.
#[test]
fn core_status_mode_codes_round_trip_and_unknown_codes_fall_back() {
    for (mode, code) in [
        (CoreStatusMode::Servers, "by-ip"),
        (CoreStatusMode::Flat, "flat"),
        (CoreStatusMode::Problems, "problems"),
        (CoreStatusMode::Warnings, "warnings"),
        (CoreStatusMode::Updates, "updates"),
    ] {
        assert_eq!(mode.code(), code);
        assert_eq!(CoreStatusMode::from_code(code), mode);
    }

    assert_eq!(CoreStatusMode::from_code(" flat "), CoreStatusMode::Flat);
    assert_eq!(
        CoreStatusMode::from_code(" by-ip "),
        CoreStatusMode::Servers
    );
    for code in ["", "garbage", "tree"] {
        assert_eq!(CoreStatusMode::from_code(code), CoreStatusMode::Flat);
    }
}

/// `CoreStatusView::new` must restore without calling `set_core_status_mode`, while it and
/// `interactions.rs:set_mode` both derive the key from their real detached state. A constructor
/// write would mark fresh layouts dirty, and a literal context flag would merge dock and window tabs.
#[test]
fn core_status_mode_restore_is_read_only_and_uses_each_real_context() {
    let panel_source = include_str!("mod.rs");
    let constructor = panel_source
        .split_once("fn new(")
        .expect("Core Status constructor must remain present")
        .1;
    let restore_start = constructor
        .find("let mode =")
        .expect("constructor must restore the Core Status mode");
    let restore_end = constructor[restore_start..]
        .find("let saved_widths")
        .expect("mode restoration must precede table-state setup")
        + restore_start;
    let restore = &constructor[restore_start..restore_end];
    assert!(restore.contains("&mode_ctx_id(detached)"));
    assert!(!restore.contains("set_core_status_mode"));
    assert!(!restore.contains("mode_ctx_id(false)"));
    assert!(!restore.contains("mode_ctx_id(true)"));

    let interactions_source = include_str!("interactions.rs");
    let set_mode = interactions_source
        .split_once("fn set_mode(")
        .expect("Core Status mode writer must remain present")
        .1;
    assert!(set_mode.contains("&super::mode_ctx_id(self.detached)"));
    assert!(!set_mode.contains("mode_ctx_id(false)"));
    assert!(!set_mode.contains("mode_ctx_id(true)"));
}

/// `ordering.rs:natural_cmp` sorts server names as a human reads them: numbers by value (so `Server 2`
/// precedes `Server 10`, not the lexical reverse) and custom names alphabetically.
#[test]
fn server_names_sort_naturally() {
    let mut names = [
        "Server 10",
        "Server 2",
        "QQ",
        "F1",
        "Server 1",
        "HLFutures2",
    ];
    names.sort_by(|a, b| natural_cmp(a, b));
    assert_eq!(
        names,
        [
            "F1",
            "HLFutures2",
            "QQ",
            "Server 1",
            "Server 2",
            "Server 10"
        ]
    );
}

#[test]
fn a_filtered_server_keeps_its_fleet_number() {
    let _locale = crate::test_locale::force("en");
    let mut store = fixtures::core_store(4, 0, 0, 0, 0);
    for (id, addr) in [(1, 3), (2, 1), (3, 2), (4, 1)] {
        store.core_mut(id).unwrap().endpoint = Some(moon_core::feed::CoreEndpoint {
            address: [10, 0, 0, addr].into(),
            port: 1000,
        });
    }
    let addresses = super::ordering::reported_server_addresses(&fixtures::app_config(4), &store);
    let mut rows = super::layout_fixture::cores();
    let row = &mut rows[4];
    row.endpoint.as_mut().unwrap().address = [10, 0, 0, 3].into();
    let mut groups = super::model::aggregate_servers(std::slice::from_ref(row));
    let names = Default::default();
    super::ordering::assign_server_names(&mut groups, &names, &addresses);
    assert_eq!(
        groups[0].display_name,
        super::ordering::server_display_name([10, 0, 0, 3].into(), 3, &names)
    );
}

#[test]
fn cyrillic_server_names_compare_by_numeric_suffix_regardless_of_case() {
    assert!(natural_cmp("сервер 2", "Сервер 10").is_lt());
}

/// A new live field must also survive import and export of this panel's columns.
#[test]
fn portable_columns_match_the_panel_catalogue() {
    use moon_core::config::presets::sections::columns::STATUS_KEYS;
    assert_eq!(STATUS_KEYS, super::table::order_keys());
}

/// A header drag in a previously unconfigured copy must never change the bare table.
#[test]
fn tablefix_drag_in_copy() {
    use crate::panels::common::tests::{instance, with_panel};
    use gpui::AppContext as _;
    with_panel(concat!(module_path!(), "::tablefix_drag_in_copy"), |t| {
        let (panel, state) = t.step(|b, w, cx| {
            let panel = cx.new(|cx| {
                super::CoreStatusView::for_block(
                    b.clone(),
                    instance("CoreStatus~ab12"),
                    false,
                    w,
                    cx,
                )
            });
            let state = panel.read(cx).table_state.clone();
            (panel, state)
        });
        t.drag(
            "CoreStatus~ab12",
            state,
            moon_core::config::presets::sections::columns::STATUS_KEYS,
        );
        drop(panel);
    });
}

/// Flat reads its mask on every frame, so sharing it also requires a repaint.
#[test]
fn table_follow_status_visibility() {
    use crate::panels::common::tests::{instance, with_panel};
    use gpui::AppContext as _;
    with_panel(
        concat!(module_path!(), "::table_follow_status_visibility"),
        |t| {
            let (first, copy) = t.step(|b, w, cx| {
                let first = cx.new(|cx| {
                    super::CoreStatusView::restored_group(b.clone(), "UNIT_01".into(), w, cx)
                });
                let copy = cx.new(|cx| {
                    super::CoreStatusView::for_block(
                        b.clone(),
                        instance("CoreStatus~ab12"),
                        false,
                        w,
                        cx,
                    )
                });
                (first, copy)
            });
            let painted = std::rc::Rc::new(std::cell::Cell::new(false));
            let observed = painted.clone();
            let _subscription = t
                .app
                .update(|cx| cx.observe(&copy, move |_, _| observed.set(true)));
            first.update(&mut t.app, |p, cx| p.toggle_flat_column("ping", cx));
            assert!(painted.get(), "copy was not notified");
            copy.read_with(&t.app, |p, cx| {
                assert!(p.user_hidden_columns(cx).contains("ping"))
            });
        },
    );
}

/// Row selection can only narrow the table's core scope, including a conflicting rail.
#[test]
fn tablefix_status_recipients() {
    use crate::panels::common::tests::with_panel;
    use gpui::AppContext as _;
    with_panel(
        concat!(module_path!(), "::tablefix_status_recipients"),
        |t| {
            let panel = t.step(|b, w, cx| {
                cx.new(|cx| {
                    super::CoreStatusView::restored_group(b.clone(), "UNIT_01".into(), w, cx)
                })
            });
            let recipients = |t: &mut crate::panels::common::tests::PanelTest| {
                t.step(|b, _, cx| {
                    let p = panel.read(cx);
                    p.selected_or_visible(p.effective_scope(b.read(cx)).ids())
                })
            };
            panel.update(&mut t.app, |p, cx| p.toggle_core(Some(2), cx));
            assert_eq!(recipients(t), [2]);
            t.publish(
                "CoreStatus",
                serde_json::json!({"settings":{"kind":"table","cores":"all"}}),
            );
            panel.update(&mut t.app, |p, cx| {
                p.toggle_core(Some(1), cx);
                p.toggle_core(Some(3), cx);
            });
            assert_eq!(recipients(t), [1, 3]);
            t.rail(2);
            t.publish(
                "CoreStatus",
                serde_json::json!({"settings":{"kind":"table","cores":{"uids":[1,3]}}}),
            );
            assert!(recipients(t).is_empty());
            t.rail(1);
            assert_eq!(recipients(t), [1]);
        },
    );
}

/// Check real core status figures under every translated caption and clip edge.
#[test]
fn tablefix_whole_footer() {
    use gpui::AppContext as _;
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::tablefix_whole_footer"),
        |t| {
            let panel = t.step(|b, w, cx| {
                cx.new(|cx| {
                    super::CoreStatusView::restored_group(b.clone(), "UNIT_01".into(), w, cx)
                })
            });

            t.check_figures(panel, None, 5);
        },
    );
}

/// A pinned pair in AUTO must be distinguishable from the unrestricted Overview.
#[test]
fn table_copy_pinned_pair_caption() {
    use gpui::AppContext as _;
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::table_copy_pinned_pair_caption"),
        |t| {
            t.rail(999);
            let _locale = crate::test_locale::force("en");
            t.publish(
                "CoreStatus",
                serde_json::json!({"settings":{"kind":"table","cores":{"uids":[1,3]}}}),
            );
            let panel = t.step(|b, w, cx| {
                cx.new(|cx| {
                    super::CoreStatusView::restored_group(b.clone(), "UNIT_01".into(), w, cx)
                })
            });
            panel.read_with(&t.app, |p, cx| {
                let scope = p.frame_scope(p.backend.read(cx));
                assert!(scope.workspace_owned);
                assert_eq!(scope.owned_label.as_deref(), Some("Cores: 2"));
            });
        },
    );
}
