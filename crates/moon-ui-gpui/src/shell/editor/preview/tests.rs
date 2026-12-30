//! Exercise the scene with the real panel factories and a private, instrumented profile.

pub(super) mod regression;
mod scene;

use std::{collections::BTreeMap, path::PathBuf};

use gpui::{
    AnyView, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render,
    Styled as _, Window, div, px,
};
use moon_core::config::{
    BookKind, WorkspaceMode,
    layout::MiniCoin,
    paths,
    presets::{
        Preset, PresetMode, Sections,
        edit::{Area, Draft, Drawn, EditOp, TabNumbers},
        ids::BlockKind as K,
        sections::{
            blocks::{
                BlockEntry, BlockSettings as S, BooksBlock, BtcBlock, ChartBlock, ChartTab,
                CoinRef, CoreRef, DetectsBlock, ReportBlock, TableBlock, TableCores, TableKind,
            },
            chart_tabs::TabKind,
            chart_view::KindView,
        },
    },
};
use moon_core::session::take_sent_core_commands;
use moon_ui::Root;
use serde_json::{Value, json};

use super::Previews;
use crate::{
    Backend,
    shell::{
        editor::gate,
        presets::tests::{copies, terminal::Terminal},
    },
    test_support::fixtures,
};

const GROUP: &str = "UNIT_01";
const A: &str = "XALPHAUSDT";
const B: &str = "XBETAUSDT";
const AREA: Area = Area {
    size: [1920., 960.],
    gap: 8.,
};

impl Previews {
    /// Exercise the same plan and install path without depending on the editor's controls.
    fn sync_draft(&mut self, draft: &Draft, w: &mut Window, cx: &mut Context<crate::shell::Shell>) {
        let plan = self.plan(draft, None, cx);
        self.reconcile(plan, Vec::new(), w, cx);
    }
}

/// Paint a single scene slot in the edited window with the same pointer shield as the editor.
struct Slot {
    backend: Entity<Backend>,
    panel: Option<AnyView>,
}

impl Render for Slot {
    /// Let keyboard and pointer events arrive through the actual window.
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .size_full()
            .child(gate::capture(&self.backend, GROUP))
            .children(self.panel.clone())
            .children(gate::shield(self.backend.read(cx), w, px(0.)))
            .child(gate::finish_release(&self.backend))
    }
}

/// Keep the real dock alive in its Shell while only the scene paints.
fn open_scene() -> (Terminal, Entity<Slot>) {
    open_layout(&copies::row(&["ChartTabs", "Orders", "ExchangeBooks"]), A)
}

/// Let the real dock set the initial activity of each child before entering the editor.
fn open_layout(
    tree: &moon_core::config::presets::PresetTopology,
    market: &str,
) -> (Terminal, Entity<Slot>) {
    let mut cx = Terminal::app();
    let backend = cx.update(|app| fixtures::backend_with_cores(3, app));
    backend.update(&mut cx, |b, _| {
        copies::seed(b);
        *b.session.store_mut() = fixtures::core_store(3, 1, 24, 24, 0);
        b.layout
            .workspace_mode_by_group
            .insert(GROUP.into(), WorkspaceMode::Classic);
        b.presets.group_mut(GROUP);
        b.presets_writable = true;
    });
    let mut t = Terminal::open(cx, backend, GROUP, AREA.size, Some((1, market.into())));
    copies::choose(&mut t, PresetMode::Manual, tree, Default::default());
    t.backend.update(&mut t.cx, |b, cx| {
        assert!(b.open_on_main_if_authorized(Some(GROUP), (1, market.into()), false));
        cx.notify();
    });
    t.settle();
    // The gate itself updates Root to dismiss popups. Enter through the window
    // without leasing the root a second time.
    let slot = gpui::AnyWindowHandle::from(t.window)
        .update(&mut t.cx, |_, w, cx| {
            gate::begin(&t.backend, w, cx, None);
            let slot = cx.new(|_| Slot {
                backend: t.backend.clone(),
                panel: None,
            });
            w.replace_root(cx, |w, cx| Root::new(slot.clone(), w, cx));
            slot
        })
        .unwrap();
    t.settle();
    take_sent_core_commands();
    (t, slot)
}

/// An isolated profile and a fresh GPUI window for each scene.
fn run(test: &str, check: fn(&mut Terminal, Entity<Slot>)) {
    fixtures::in_own_data_dir(test, || {
        fixtures::on_visual_stack(move || {
            let _locale = crate::test_locale::force("en");
            let (mut t, slot) = open_scene();
            check(&mut t, slot);
        });
    });
}

/// Open through the public editor codec, including its legacy chart projection.
fn draft(names: &[&str]) -> Draft {
    with_layout(copies::row(names))
}

/// A separate draft can cover a block which is still displayed by the live dock.
fn with_layout(tree: moon_core::config::presets::PresetTopology) -> Draft {
    draft_in(PresetMode::Manual, tree)
}

/// AUTO changes a separate section and can override a group-local block with the same name.
fn draft_in(mode: PresetMode, tree: moon_core::config::presets::PresetTopology) -> Draft {
    let key = match mode {
        PresetMode::Manual => "manual_dock",
        PresetMode::Auto => "auto_dock",
    };
    Draft::open(
        Preset {
            id: "user.test".into(),
            mode,
            name: Default::default(),
            description: Default::default(),
            sections: Sections::from([(key.into(), json!(tree))]),
        },
        &[],
        471,
        Drawn::new(),
        TabNumbers::new(),
    )
    .unwrap()
}

/// Include files outside cfg as well, especially the Report preference database.
fn profile() -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut dirs = vec![paths::data_dir()];
    while let Some(dir) = dirs.pop() {
        for item in std::fs::read_dir(dir).unwrap() {
            let item = item.unwrap();
            let path = item.path();
            if item.file_type().unwrap().is_dir() {
                dirs.push(path);
            } else {
                files.insert(path.clone(), std::fs::read(path).unwrap());
            }
        }
    }
    files
}

/// Consumer handles compare by identity, independently of the serialized profile.
struct Stores {
    consumers: Vec<crate::chartdx::ChartDataHandle>,
    values: Value,
}

/// Snapshot actual values, including the pending writes which have not reached disk yet.
fn stores(b: &Backend) -> Stores {
    use crate::hotkeys::HotkeyAction;

    let orders: Vec<_> = b
        .session
        .sessions()
        .iter()
        .filter_map(|s| {
            let data = b.session.store().core(s.id)?;
            Some((s.id, format!("{:?}", data.orders)))
        })
        .collect();
    let mut hosts = BTreeMap::new();
    for (group, h) in &b.preset_charts {
        let mut states = BTreeMap::new();
        for (name, state) in &h.by_name {
            let panes: Vec<_> = state
                .panes
                .iter()
                .map(|p| (&p.market, format!("{:?}", p.pane.entity_id())))
                .collect();
            states.insert(
                name,
                json!([
                    format!("{:?}", state.view.as_ref().map(|v| v.entity_id())),
                    state.visible,
                    state.numbered,
                    state.shared,
                    state.following,
                    state.custom,
                    state.target,
                    format!("{:?}", state.tab),
                    panes,
                    state.open,
                    state.books,
                    state.numbers,
                ]),
            );
        }
        hosts.insert(
            group,
            json!([
                h.order,
                h.ordered,
                h.parked,
                h.legacy_hidden,
                h.allocation_snapshot(),
                h.revision,
                states,
                format!("{:?}", h.visible_book.as_ref().map(|v| v.entity_id())),
                h.rested.as_ref().map(|r| (
                    &r.host,
                    &r.market,
                    format!("{:?}", r.pane.entity_id())
                )),
            ]),
        );
    }
    let books: Vec<_> = b
        .book_panels
        .iter()
        .map(|p| format!("{:?}", p.entity_id()))
        .collect();
    let kinds: BTreeMap<_, _> = b
        .preset_books
        .iter()
        .map(|(g, e)| (g, format!("{:?}", e.entity_id())))
        .collect();
    let values = json!({
        "layout": b.layout,
        "hotkeys": [Backend::hotkey_silenced(b,GROUP,HotkeyAction::OrderSize(8)),
            Backend::hotkey_silenced(b,GROUP,HotkeyAction::SellPreset(7))],
        "presets": b.presets,
        "detects": b.detects_view,
        "badges": b.tab_badges,
        "preferences": b.news_tag_settings,
        "targets": [b.main_chart_targets,b.main_open_markets,format!("{:?}",b.tab_charts),format!("{:?}", b.open_main_request),
            format!("{:?}", b.open_compare_request), b.open_compare_request_rev],
        "hosts": hosts,
        "books":[books,kinds,b.chart_books(GROUP),b.desired_orderbook],
        "specs": b.chart_specs,
        "windows": [b.detached_chart_windows.iter().map(|(group,w)|format!("{group} {:?}",gpui::AnyWindowHandle::from(*w).window_id())).collect::<Vec<_>>(),
            format!("{:?}",b.chart_repin_request),b.chart_apply_all.iter().map(|r|&r.group).collect::<Vec<_>>(),b.chart_defaults_rev],
        "commands":[orders,b.super_zoom_rev,b.center_chart_rev,b.switch_charts_rev,b.close_active_chart_rev,
            b.close_all_charts_rev,b.chart_x_sync_rev,b.last_live_chart_interaction_ms,b.last_detect_seq,b.core_status_updates_request],
        "requests": [b.chart_consumers.len(),format!("{:?}",b.chart_market_refs),
            format!("{:?}", b.chart_orderbook_refs),format!("{:?}",b.chart_text_refs),b.chart_text_last,b.chart_text_sent,
            format!("{:?}",b.mini_chart_leases)],
        "hover": [format!("{:?}",b.hovered_chart.as_ref().map(|p|p.entity_id())),
            format!("{:?}",b.last_chart.iter().map(|(w,p)|(w.window_id(),p.entity_id())).collect::<Vec<_>>())],
        "selection": [b.active_trade_core(GROUP),b.order_size_rev,b.write_aligned_order_sizes(GROUP),
            b.write_aligned_group_exit(GROUP),b.manual_strat_state(1),b.manual_strat_state(2),b.manual_strat_state(3),b.core_filter,
            b.follow,b.fig_selected,b.figures.borrow().rev(),b.fig_draw_mode,format!("{:?}",b.fig_tool),b.sells_zone_armed()],
        "dirty": [b.config_dirty,b.layout_dirty,b.dock_dirty,b.auto_dock_dirty,b.detached_dirty,b.presets_dirty,
            b.chart_specs_dirty,b.tab_badges_dirty,b.detects_view_dirty,b.desired_open_dirty,b.preset_switch_pending],
    });
    Stores {
        consumers: b.chart_consumers.clone(),
        values,
    }
}

/// Report a single affected authority on failure, not a dump of an entire profile.
fn unchanged(t: &Terminal, before: &Stores, files: &BTreeMap<PathBuf, Vec<u8>>, step: &str) {
    unchanged_stores(t, before, step);
    let after = profile();
    assert_eq!(
        files.keys().collect::<Vec<_>>(),
        after.keys().collect::<Vec<_>>(),
        "{step}"
    );
    for (path, bytes) in files {
        assert!(after.get(path) == Some(bytes), "{step}: {path:?}");
    }
}

/// A writer-backed fixture can advance its own database without changing the UI stores.
fn unchanged_stores(t: &Terminal, before: &Stores, step: &str) {
    let sent = take_sent_core_commands();
    assert!(sent.is_empty(), "{step}: {sent:?}");
    let now = t.backend.read_with(&t.cx, |b, _| stores(b));
    for (key, value) in before.values.as_object().unwrap() {
        assert_eq!(&now.values[key], value, "{step}: {key}");
    }
    assert!(
        now.consumers == before.consumers,
        "{step}: chart consumer changed"
    );
}

/// Produce distinct valid settings, including cards without their controls and a numbered set.
fn entry(k: K, n: u32) -> BlockEntry {
    if k == K::Buttons {
        return BlockEntry {
            label: Some(format!("Panel {n}")),
            ..Default::default()
        };
    }
    let even = n.is_multiple_of(2);
    let table = TableBlock {
        cores: if even {
            TableCores::Active
        } else {
            TableCores::Uids(vec![2])
        },
        real: Some(if even { TableKind::Emu } else { TableKind::All }),
        filter_row: Some(even),
        columns: None,
    };
    let settings = match k {
        K::Chart => {
            let mut view = KindView::default();
            view.candle_view.tf_min = if even { 15 } else { 5 };
            let tabs = [
                ("main", TabKind::Main, None, CoinRef::Fixed(B.into())),
                ("add", TabKind::Add, Some(3), CoinRef::Shared),
                ("set", TabKind::Custom, Some(7), CoinRef::Stack),
            ]
            .into_iter()
            .map(|(id, kind, set, coin)| ChartTab {
                id: id.into(),
                kind,
                set,
                coin,
                core: CoreRef::Uid(2),
                view: Some(view.clone()),
                main_detects: None,
            })
            .collect();
            S::Chart(ChartBlock {
                tabs,
                shown: Some(["main", "add", "set"][n as usize % 3].into()),
                strip: Some(even),
            })
        }
        K::Books => S::Books(BooksBlock {
            style: Some(if even {
                BookKind::Bars
            } else {
                BookKind::Ladder
            }),
            coin: if even {
                CoinRef::Fixed(B.into())
            } else {
                CoinRef::Shared
            },
            venues: None,
        }),
        K::BtcMini => S::BtcMini(BtcBlock {
            coin: if even { MiniCoin::Btc } else { MiniCoin::Eth },
        }),
        K::Detects | K::DetectsStrip => S::Detects(DetectsBlock {
            view: Box::new(moon_core::config::DetectViewCfg {
                show_add_to_chart: even,
                ..Default::default()
            }),
        }),
        K::Report => S::Report(ReportBlock {
            table,
            filters: None,
            show_comment: Some(even),
        }),
        _ => S::Table(table),
    };
    BlockEntry {
        label: Some(format!("Panel {n}")),
        header: Some(even),
        settings: Some(settings),
    }
}

/// Exercise rebinds through the same admission path as the form.
fn set(d: &mut Draft, k: K, n: u32) {
    d.apply(
        EditOp::SetBlock {
            name: k.panel_name().into(),
            entry: Box::new(entry(k, n)),
        },
        AREA,
    )
    .unwrap();
}

/// A real chart, book or table constructor can publish before the first frame or a pointer event.
#[test]
fn every_kind_reads_a_moving_draft_without_touching_the_profile() {
    run(
        concat!(
            module_path!(),
            "::every_kind_reads_a_moving_draft_without_touching_the_profile"
        ),
        |t, slot| {
            let entities = t.cx.update(|app| app.leak_detector_snapshot());
            let mut panels = t.with_shell(|s, _, cx| Previews::new(s, cx));
            let before = t.backend.read_with(&t.cx, |b, _| stores(b));
            let files = profile();
            let mut seed = 73_u32;
            let mut seen = Vec::new();
            for &k in K::ALL {
                let name = k.panel_name();
                let mut d = draft(&[name]);
                let mut id = None;
                for _ in 0..5 {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    set(&mut d, k, seed);
                    t.with_shell(|_, w, cx| panels.sync_draft(&d, w, cx));
                    let view = panels.view(name).expect(name);
                    if let Some(old) = id {
                        assert_eq!(view.entity_id(), old, "rebuilt {name}");
                    } else {
                        seen.push((name, view.downgrade()));
                    }
                    id = Some(view.entity_id());
                    slot.update(&mut t.cx, |s, cx| {
                        s.panel = Some(view);
                        cx.notify();
                    });
                    t.backend.update(&mut t.cx, |_, cx| cx.notify());
                    t.settle();
                    unchanged(t, &before, &files, name);
                }
            }
            slot.update(&mut t.cx, |s, cx| {
                s.panel = None;
                cx.notify();
            });
            drop(panels);
            t.backend.update(&mut t.cx, |_, cx| cx.notify());
            t.settle();
            for (name, weak) in seen {
                assert!(weak.upgrade().is_none(), "{name} still mounted");
            }
            t.cx.update(|app| app.assert_no_new_leaks(&entities));
            unchanged(t, &before, &files, "cancel");
        },
    );
}

/// A discarded redo branch permits the same bare name, with a different generation.
#[test]
fn reuses_live_identity_and_retires_each_generation() {
    run(
        concat!(
            module_path!(),
            "::reuses_live_identity_and_retires_each_generation"
        ),
        |t, _| {
            let mut d = draft(&["ChartTabs", "Orders"]);
            let live = t.backend.read_with(&t.cx, |b, _| {
                b.preset_charts[GROUP].named("ChartTabs").unwrap()
            });
            let mut panels = t.with_shell(|s, _, cx| Previews::new(s, cx));
            t.with_shell(|_, w, cx| panels.sync_draft(&d, w, cx));
            assert_eq!(
                panels.view("ChartTabs").unwrap().entity_id(),
                live.entity_id()
            );
            let orders = panels.view("Orders").unwrap().entity_id();
            set(&mut d, K::Orders, 4);
            t.with_shell(|_, w, cx| panels.sync_draft(&d, w, cx));
            let replacement = panels.view("Orders").unwrap();
            assert_ne!(replacement.entity_id(), orders);
            let gone = replacement.downgrade();
            drop(replacement);
            assert!(d.undo());
            t.with_shell(|_, w, cx| panels.sync_draft(&d, w, cx));
            assert_eq!(panels.view("Orders").unwrap().entity_id(), orders);
            assert!(gone.upgrade().is_none());
            let mut d = draft(&["ChartTabs"]);
            assert_eq!(
                d.apply(EditOp::Add(K::Orders), AREA).unwrap().name,
                "Orders"
            );
            t.with_shell(|_, w, cx| panels.sync_draft(&d, w, cx));
            let first = panels.view("Orders").unwrap().entity_id();
            assert_ne!(first, orders);
            assert!(d.undo());
            d.apply(EditOp::Add(K::News), AREA).unwrap();
            assert_eq!(
                d.apply(EditOp::Add(K::Orders), AREA).unwrap().name,
                "Orders"
            );
            t.with_shell(|_, w, cx| panels.sync_draft(&d, w, cx));
            assert_ne!(panels.view("Orders").unwrap().entity_id(), first);
            d.apply(EditOp::Remove("Orders".into()), AREA).unwrap();
            t.with_shell(|_, w, cx| panels.sync_draft(&d, w, cx));
            assert!(panels.view("Orders").is_none());
        },
    );
}
