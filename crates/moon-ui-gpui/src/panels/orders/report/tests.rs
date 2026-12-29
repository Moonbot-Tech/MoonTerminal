//! Filter accounting independently of the visible viewport.
use super::{
    CoreId, Filter, Filters, Hidden, OrderKind, OrderOrigin, OrderRow, PanelFacts, StrategyQuery,
    input, kind_allows,
};

impl Filters<'_> {
    /// Feed the same publication and final kind pass as the table.
    fn count(
        &self,
        id: CoreId,
        same: bool,
        kind: OrderKind,
        rows: &[OrderRow],
        facts: &mut PanelFacts,
    ) {
        let mut hidden = Hidden::default();
        let mut shown = Vec::new();
        if same {
            for row in rows.iter().filter(|r| !r.job_is_done) {
                if self.admit(id, row, kind, &mut hidden) && kind_allows(kind, row) {
                    shown.push(row.uid);
                }
            }
        } else {
            Hidden::outside(id, Some(rows), Filter::Group, facts);
            return;
        }
        hidden.compare(id, &shown, Some(rows), facts);
    }
}

/// Registration order must not override a pressed row or the last active split.
#[test]
fn row_and_bar_choose_independent_table_counts() {
    use super::{BlockCx, OrdersPanel};
    use crate::{panels::instance::twin_label, test_support::fixtures};
    use gpui::{AppContext, px, size};
    use moon_ui::{DockTopologyByName, PanelInfo};
    const GROUP: &str = "UNIT_01";
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::row_and_bar_choose_independent_table_counts"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend_with_cores(1, cx));
                backend.update(&mut app, |b, _| {
                    *b.session.store_mut() = fixtures::core_store(1, 0, 3, 0, 0);
                    b.opening_group_windows.insert(GROUP.into());
                });
                let _window = app.open_window(size(px(1000.), px(480.)), |window, cx| {
                    let dock = DockTopologyByName::tab_preset(["Orders", "Orders~copy"]);
                    twin_label::sync(GROUP, &dock, &backend, cx);
                    let [a, b] = [("Orders", 1), ("Orders~copy", 2)].map(|(name, kind)| {
                        let block = BlockCx {
                            group: GROUP.into(),
                            name: name.into(),
                        };
                        let info = PanelInfo::panel(serde_json::json!({"kind":kind}));
                        cx.new(|cx| {
                            OrdersPanel::for_block(backend.clone(), block, &info, window, cx)
                        })
                    });
                    let id = window.window_handle().window_id();
                    b.update(cx, |_, cx| super::select(window, cx));
                    let pressed = a.read(cx).report_copy(cx).unwrap();
                    for (source, expected) in [
                        (None, [(2, 2, 1), (1, 1, 2)]),
                        (Some((id, pressed)), [(1, 1, 2), (2, 2, 1)]),
                    ] {
                        let panels =
                            OrdersPanel::report(backend.read(cx), &[id], source, cx).unwrap();
                        let observed: Vec<_> = panels
                            .iter()
                            .map(|p| {
                                let row = &p.table.rows[0];
                                (
                                    p.table.copy.unwrap(),
                                    row.shown.unwrap(),
                                    row.hidden.unwrap(),
                                )
                            })
                            .collect();
                        assert_eq!(observed, expected);
                    }
                    gpui::EmptyView
                });
            });
        },
    );
}

/// A delayed publication can swap task numbers without changing the displayed total.
#[test]
fn two_panels_keep_their_own_published_ids() {
    let mut live = crate::test_support::fixtures::order_row(0, &[]);
    live.uid = 42;
    live.emulator = true;
    let rows = [live];
    let mut first = PanelFacts {
        table: Default::default(),
        filters: vec![],
    };
    Hidden::default().compare(7, &[41], Some(&rows), &mut first);
    let stale = &first.table.rows[0];
    assert_eq!((stale.shown, stale.hidden), (Some(1), Some(0)));
    assert_eq!(stale.only_panel, [41]);
    assert_eq!(stale.only_store, [42]);
    let mut second = PanelFacts {
        table: Default::default(),
        filters: vec![],
    };
    let mut hidden = Hidden::default();
    hidden.record(7, &rows[0], OrderKind::Real, std::iter::empty());
    hidden.compare(7, &[], Some(&rows), &mut second);
    let filtered = &second.table.rows[0];
    assert_eq!((filtered.shown, filtered.hidden), (Some(0), Some(1)));
    assert!(filtered.only_store.is_empty() && filtered.only_panel.is_empty());
    let mut done = rows;
    done[0].job_is_done = true;
    let mut finished = PanelFacts {
        table: Default::default(),
        filters: vec![],
    };
    hidden.compare(7, &[], Some(&done), &mut finished);
    assert!(finished.filters.is_empty());
    let row = &finished.table.rows[0];
    assert_eq!(row.hidden, Some(0));
    assert!(row.hidden_by.is_none() && row.only_panel.is_empty() && row.only_store.is_empty());
}

/// A second reason must not double-count the order or disclose a private mask.
#[test]
fn filters_overlap_without_merging_cores() {
    let mut row = crate::test_support::fixtures::order_row(0, &[]);
    row.coin = "XALPHA".into();
    row.market = "XALPHAUSD".into();
    let mut closed = row.clone();
    closed.uid = 2;
    closed.job_is_done = true;
    let rows = [row, closed];
    let blank = StrategyQuery::default();
    let mask = StrategyQuery::parse("PRIVATE");
    let base = Filters {
        ids: &[1, 2],
        current: None,
        coin: "",
        strategy: &blank,
        origin: OrderOrigin::All,
    };
    let mut facts = PanelFacts {
        table: Default::default(),
        filters: Vec::new(),
    };
    base.count(1, true, OrderKind::All, &rows, &mut facts);
    assert_eq!(facts.table.rows[0].shown, Some(1));
    for (filters, same, kind, reason) in [
        (
            Filters { ids: &[], ..base },
            true,
            OrderKind::All,
            Filter::Cores,
        ),
        (Filters { ..base }, false, OrderKind::All, Filter::Group),
        (
            Filters { ..base },
            true,
            OrderKind::Real,
            Filter::Kind(input::OrderKind::Real),
        ),
        (
            Filters { coin: "ZZ", ..base },
            true,
            OrderKind::All,
            Filter::Coin,
        ),
        (
            Filters {
                strategy: &mask,
                ..base
            },
            true,
            OrderKind::All,
            Filter::Strategy,
        ),
        (
            Filters {
                origin: OrderOrigin::Auto,
                ..base
            },
            true,
            OrderKind::All,
            Filter::Source(input::OrderSource::Auto),
        ),
        (
            Filters {
                current: Some((1, "XALPHAUSD")),
                ..base
            },
            true,
            OrderKind::All,
            Filter::CurrentMarket,
        ),
    ] {
        let mut facts = PanelFacts {
            table: Default::default(),
            filters: Vec::new(),
        };
        filters.count(2, same, kind, &rows, &mut facts);
        assert!(facts.filters == [(2, reason, 1)]);
        assert_eq!(facts.table.rows[0].shown, Some(0));
    }
    Filters { coin: "ZZ", ..base }.count(2, true, OrderKind::Real, &rows, &mut facts);
    assert_eq!(facts.filters.len(), 2);
    assert_eq!(facts.table.rows[1].hidden, Some(1));
    assert_eq!(facts.table.rows[1].uid, 2);
    assert!(facts.table.rows[1].hidden_by.is_none());
}

/// Change a hidden core and finish a visible order without publishing another panel frame.
#[test]
fn report_uses_only_the_published_scope() {
    use crate::test_support::fixtures;
    use gpui::{px, size};
    use moon_core::feed::FeedMsg;
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::report_uses_only_the_published_scope"),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend_with_cores(2, cx));
                app.update(|cx| {
                    backend.update(cx, |b, _| {
                        b.opening_group_windows.insert("UNIT_01".into());
                        *b.session.store_mut() = fixtures::core_store(2, 0, 0, 0, 0);
                        b.session
                            .store_mut()
                            .core_mut(1)
                            .unwrap()
                            .apply(FeedMsg::Orders(vec![fixtures::order_row(0, &[])].into()));
                    })
                });
                let window = app.open_window(size(px(820.), px(400.)), |window, cx| {
                    let mut panel =
                        super::OrdersPanel::new(backend.clone(), "UNIT_01".into(), window, cx);
                    panel.sel_cores.insert(1);
                    panel.view.kind = OrderKind::All;
                    panel.rebuild_cache(backend.read(cx));
                    assert_eq!(panel.cached_entries.len(), 1);
                    panel
                });
                app.update(|cx| {
                    backend.update(cx, |b, _| {
                        let mut done = fixtures::order_row(0, &[]);
                        done.job_is_done = true;
                        let store = b.session.store_mut();
                        store
                            .core_mut(1)
                            .unwrap()
                            .apply(FeedMsg::Orders(vec![done].into()));
                        store
                            .core_mut(2)
                            .unwrap()
                            .apply(FeedMsg::Orders(vec![fixtures::order_row(1, &[])].into()));
                    });
                    let reports =
                        super::OrdersPanel::report(backend.read(cx), &[window.window_id()], cx)
                            .unwrap();
                    let panel = &reports[0];
                    assert_eq!(panel.table.rows.len(), 2);
                    for row in &panel.table.rows {
                        assert!(row.only_panel.is_empty() && row.only_store.is_empty());
                        assert_eq!(row.shown, Some(0));
                        assert_eq!(row.hidden, Some(usize::from(row.uid == 2)));
                    }
                    assert!(panel.filters == [(2, Filter::Cores, 1)]);
                });
                app.quit();
            });
        },
    );
}
