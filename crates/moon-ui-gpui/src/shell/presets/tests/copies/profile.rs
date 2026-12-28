//! Version-two profiles exercised through real files, including detached copies.

use super::*;
use crate::persistence::{auto_dock_persist, chart_persist, dock_persist, window_state_persist};
use moon_core::config::{DetectViewFile, WindowLayout, presets::sections::columns::TableColumns};
use std::fs;

const ORDERS: &str = "Orders~copy";

/// A second user choice in every section makes accidental sharing observable.
fn profile(mode: PresetMode) -> (PresetTopology, BlocksSection) {
    let mut blocks = charts(mode);
    for (name, id, key, kind) in [
        ("Orders", 1, "token", TableKind::Real),
        (ORDERS, 2, "size", TableKind::Emu),
    ] {
        let cols: Vec<String> = vec!["core".into(), key.into()];
        blocks.entries.insert(
            name.into(),
            BlockEntry {
                label: Some(format!("Private {id}")),
                settings: Some(BlockSettings::Table(TableBlock {
                    cores: TableCores::Uids(vec![id]),
                    real: Some(kind),
                    filter_row: Some(id == 1),
                    columns: Some(TableColumns {
                        visible: cols.clone(),
                        order: cols,
                    }),
                })),
                ..Default::default()
            },
        );
    }
    for (name, style, order) in [
        (BOOK, BookKind::Ladder, [1, 2, 3]),
        (BOOK2, BookKind::Bars, [3, 2, 1]),
    ] {
        let venues = order
            .into_iter()
            .map(|id| VenueChoice {
                venue: moon_core::config::layout::VenueKey {
                    exchange: format!("{id}:0"),
                    spot: CoreVenue::from_id(ExchangeId::new(id as _))
                        .resolved()
                        .is_some_and(|v| v.is_spot()),
                },
                core: CoreRef::Uid(id),
                on: true,
            })
            .collect();
        blocks.entries.insert(
            name.into(),
            BlockEntry {
                settings: Some(BlockSettings::Books(BooksBlock {
                    style: Some(style),
                    coin: CoinRef::Shared,
                    venues: Some(venues),
                })),
                ..Default::default()
            },
        );
    }
    if let Some(BlockSettings::Chart(chart)) = blocks
        .entries
        .get_mut(OTHER)
        .and_then(|e| e.settings.as_mut())
    {
        chart.tabs.push(ChartTab {
            id: "add".into(),
            kind: TabKind::Add,
            set: None,
            coin: CoinRef::Stack,
            core: CoreRef::All,
            view: None,
            main_detects: None,
        });
    }
    let mut tree = row(&[FIRST, BOOK, "Orders"]);
    tree.center = PresetNode::Split {
        axis: Axis::Vertical,
        fixed_px: None,
        children: vec![
            (tree.center, None),
            (row(&[OTHER, BOOK2, ORDERS]).center, None),
        ],
    };
    (tree, blocks)
}

/// The workspace's three independent persistence authorities must agree on reload.
fn save(t: &mut Terminal) {
    t.with_shell(|s, _, cx| {
        let b = s.backend.read(cx);
        let mut docks = b.dock_states.clone();
        if s.applied_workspace_mode == WorkspaceMode::Classic {
            docks
                .entry(GROUP.into())
                .or_default()
                .store(s.dock.read(cx).dump(cx), b.manual_fits.get(GROUP));
        }
        assert!(window_state_persist::save_all(&docks, &b.detached));
        assert!(b.layout.save() && b.presets.save() && b.detects_view.save());
        assert!(chart_persist::save_all(&b.chart_specs));
        if let Some(topology) = b.auto_dock_topology() {
            assert!(auto_dock_persist::save(
                &auto_dock_persist::StoredAutoDock {
                    topology: topology.clone(),
                    shares: b.auto_dock_shares().to_vec(),
                }
            ));
        }
    });
}

/// Open with the production startup decoders, independent state and fresh panel factories.
fn restart(extent: [f32; 2]) -> Terminal {
    let mut cx = Terminal::app();
    let backend = cx.update(|app| fixtures::backend_with_cores(3, app));
    backend.update(&mut cx, |b, _| {
        seed(b);
        b.layout = WindowLayout::load(moon_core::config::profile_age());
        b.chart_specs = chart_persist::load_all();
        (b.dock_states, b.detached) = window_state_persist::load_all();
        let auto = auto_dock_persist::load().into_startup_state();
        b.detects_view = DetectViewFile::load();
        let loaded = crate::startup::boot::load_presets(
            &[GROUP.into()],
            &mut b.layout,
            &b.dock_states,
            auto.topology.as_ref().map(|s| &s.topology),
            &b.detects_view,
            &b.chart_specs,
            &b.detached,
            true,
        );
        assert!(loaded.writable);
        b.presets = loaded.state;
        b.presets_writable = true;
        b.auto_dock_topology = auto.topology;
        b.auto_dock_automatic_persistence_allowed = true;
    });
    cx.update(|app| {
        let names = dock_persist::instance_names(backend.read(app));
        dock_persist::register_instances(app, &backend, 0., names);
    });
    Terminal::open(cx, backend, GROUP, extent, None)
}

/// Compare the active chart views and the settings seen by every consumer.
fn check(t: &mut Terminal, mode: PresetMode, blocks: &BlocksSection) {
    t.cx.update(|app| {
        let b = t.backend.read(app);
        let hosts = &b.preset_charts[GROUP];
        assert_eq!(hosts.order, [FIRST, OTHER]);
        for (host, coin, tf) in [(FIRST, A, 5), (OTHER, B, 15)] {
            let view = hosts.named(host).expect("live host");
            assert_eq!(hosts.by_name[host].target.as_ref().unwrap().1, coin);
            assert_eq!(
                view.read(app)
                    .preset_view(app)
                    .main
                    .unwrap()
                    .candle_view
                    .tf_min,
                tf
            );
        }
        for (name, expected) in &blocks.entries {
            assert_eq!(b.block(GROUP, name), Some(expected), "{name} {mode:?}");
        }
        assert_eq!(
            b.layout.table_column_widths["orders-table:Orders~copy:win"]["size"],
            123.
        );
    });
    t.with_shell(|s, w, c| {
        let block = crate::panels::instance::BlockCx {
            group: GROUP.into(),
            name: ORDERS.into(),
        };
        let info = dock_persist::panel_state_with_group(ORDERS, GROUP).info;
        let detached = s.backend.read(c).is_detached(GROUP, ORDERS);
        let panel = crate::panels::registry::build_copy(
            moon_core::config::presets::ids::BlockKind::Orders,
            &s.backend,
            &block,
            &info,
            detached,
            w,
            c,
        );
        let orders = panel
            .content
            .view
            .downcast::<crate::panels::OrdersPanel>()
            .ok()
            .unwrap();
        ExchangeBooksPanel::check_orders(orders.read(c), c, if detached { 123. } else { 101. });
    });
    let views = books(t);
    assert_eq!(views.len(), 2);
    for (reader, coin) in views.iter().zip([A, B]) {
        let market = reader.update(&mut t.cx, |p, c| p.probe_book(c)).0;
        assert_eq!(market.map(|p| p.1).as_deref(), Some(coin));
        let (bars, order) = reader.read_with(&t.cx, |p, _| p.projected_book());
        assert_eq!(bars, coin == B);
        assert_eq!(
            order,
            if coin == A {
                ["1:0", "2:0", "3:0"]
            } else {
                ["3:0", "2:0", "1:0"]
            }
        );
    }
}

/// A portable round trip keeps the generic layout but no local account or label.
fn portable(t: &mut Terminal, id: &PresetId) {
    let path = paths::cfg_dir().join("portable.json");
    t.backend.update(&mut t.cx, |b, _| {
        let preset = b.presets.users.iter().find(|p| p.id == *id).unwrap();
        user::export(&path, preset).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        for local in ["Private", "\"uid\"", "\"uids\"", "123.0"] {
            assert!(!text.contains(local), "{local}");
        }
        let imported = user::read(&path).unwrap();
        for (section, value) in &preset.sections {
            if section.ends_with("_dock") {
                assert_eq!(imported.sections.get(section), Some(value));
            }
        }
        let original = imported.sections.clone();
        let new_id = b
            .presets
            .add_user(&paths::user_presets_dir(), imported, &[], true)
            .unwrap();
        let new = b.presets.users.iter().find(|p| p.id == new_id).unwrap();
        assert_eq!(new.sections, original);
        user::export(&path, new).unwrap();
        assert_eq!(user::read(&path).unwrap().sections, original);
    });
}

/// Record the whole fixture profile, including user definitions and optional chart files.
fn files() -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    let authorities = [
        paths::presets_state_path(),
        paths::layout_path(),
        paths::docks_path(),
        paths::detached_path(),
        paths::charts_path(),
        paths::chart_hosts_path(),
        paths::auto_dock_path(),
        paths::detects_view_path(),
    ];
    let users = fs::read_dir(paths::user_presets_dir())
        .unwrap()
        .map(|entry| entry.unwrap().path());
    authorities
        .into_iter()
        .chain(users)
        .filter(|p| p.is_file())
        .map(|p| {
            let bytes = fs::read(&p).unwrap();
            (p, bytes)
        })
        .collect()
}

/// Use a detached Orders in Manual and the editor's dock-only projection in AUTO.
fn exercise(t: &mut Terminal, mode: PresetMode) {
    if mode == PresetMode::Auto {
        t.backend.update(&mut t.cx, |b, c| {
            b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c);
            b.select_auto_workspace_core(GROUP, Some(3), c);
        });
        t.settle();
    }
    t.backend.update(&mut t.cx, |b, _| {
        for (key, width) in [
            ("orders-table:win", 78.),
            ("orders-table:Orders~copy:win", 123.),
            ("orders-table:Orders~copy:dock", 101.),
        ] {
            b.layout
                .table_column_widths
                .entry(key.into())
                .or_default()
                .insert("size".into(), width);
        }
    });
    let (tree, blocks) = profile(mode);
    let id = choose(t, mode, &tree, blocks.clone());
    check(t, mode, &blocks);
    if mode == PresetMode::Manual {
        t.act(|s, _, cx| s.defer_detach_panel(ORDERS.into(), false, cx));
        assert!(
            t.backend
                .read_with(&t.cx, |b, _| b.is_detached(GROUP, ORDERS))
        );
    }
    check(t, mode, &blocks);
    save(t);
    let before = files();
    let mut next = restart([1094., 606.]);
    let after = files();
    assert_eq!(
        before.keys().collect::<Vec<_>>(),
        after.keys().collect::<Vec<_>>()
    );
    for (path, bytes) in before {
        assert!(after[&path] == bytes, "{path:?} changed on load");
    }
    check(&mut next, mode, &blocks);
    if mode == PresetMode::Manual {
        let handle = next.backend.read_with(&next.cx, |b, _| {
            b.detached_panel_windows[&(GROUP.into(), ORDERS.into())]
        });
        assert!(gpui::VisualTestContext::from_window(handle.into(), &next.cx).simulate_close());
        handle
            .update(&mut next.cx, |_, w, _| w.remove_window())
            .unwrap();
        next.settle();
        assert!(
            !next
                .backend
                .read_with(&next.cx, |b, _| b.is_detached(GROUP, ORDERS))
        );
        check(&mut next, mode, &blocks);
    }
    choose(&mut next, mode, &row(&[FIRST]), BlocksSection::default());
    next.choose(&id);
    check(&mut next, mode, &blocks);
    portable(&mut next, &id);
}

/// Catch detached copies that become their bare counterpart after a process restart.
#[test]
fn manual_profile_restart() {
    run(concat!(module_path!(), "::manual_profile_restart"), |t| {
        exercise(t, PresetMode::Manual)
    });
}

/// AUTO must resolve the shared layer even on a newly built backend.
#[test]
fn auto_profile_restart() {
    run(concat!(module_path!(), "::auto_profile_restart"), |t| {
        exercise(t, PresetMode::Auto)
    });
}

/// Check the six painted slots in the same order used for restart, including both outer edges.
#[gpui::test]
fn profile_fits_both_window_sizes(cx: &mut gpui::TestAppContext) {
    let (tree, _) = profile(PresetMode::Manual);
    for extent in [[1094., 606.], [1600., 900.]] {
        let mut stage = super::super::strip::Stage::open(cx, &tree, extent);
        let slots = [FIRST, BOOK, "Orders", OTHER, BOOK2, ORDERS]
            .map(|name| stage.visual.debug_bounds(name).expect(name));
        for (i, slot) in slots.iter().enumerate() {
            assert!(!slot.is_empty());
            assert!(slot.left() >= gpui::px(0.) && slot.top() >= gpui::px(0.));
            assert!(slot.right() <= gpui::px(extent[0]) && slot.bottom() <= gpui::px(extent[1]));
            for other in &slots[..i] {
                assert!(
                    slot.intersect(other).is_empty(),
                    "{slot:?} overlaps {other:?}"
                );
            }
        }
    }
}
