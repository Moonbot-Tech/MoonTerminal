//! A covered dock tab must stay asleep while a different arrangement shows the same block.

use super::*;
use moon_core::{
    config::presets::edit::{Side, Source, Target},
    feed::{FeedMsg, Level, MarketDirty, MarketDirtyFlags, OrderBook},
};

const NEW_ORDER: &str = "XGAMMAUSDT";

/// The generated tape installs its own process-wide root before the first chart read.
fn with_history(test: &str, body: impl FnOnce()) {
    fixtures::in_own_data_dir_with(test, |_| {
        let fixture = moon_core::fixture::prepare("dense").expect("generated chart history");
        body();
        assert_eq!(
            fixture.root().parent(),
            Some(std::env::temp_dir().as_path())
        );
        let _ = std::fs::remove_dir_all(fixture.root());
    });
}

/// Start with an inactive live panel. Only the draft's tab selection changes.
fn covered(test: &str, name: &'static str, check: fn(&mut Terminal, Entity<Slot>, Draft, AnyView)) {
    let run = || {
        fixtures::on_visual_stack(move || {
            let _locale = crate::test_locale::force("en");
            let mut tree: PresetTopology = if name == "ChartTabs" {
                copies::row(&[name, "Orders"])
            } else {
                copies::row(&["ChartTabs", name])
            };
            let PresetNode::Split { children, .. } = &mut tree.center else {
                unreachable!()
            };
            children[usize::from(name != "ChartTabs")].0 = PresetNode::Tabs {
                panels: vec!["Log".into(), name.into()],
                active: Some("Log".into()),
            };
            let market = moon_core::fixture::active().map_or(A, |f| f.market());
            let (mut t, slot) = open_layout(&tree, market);
            let live = t.with_shell(|s, _, cx| {
                crate::panels::instance::live::view(s.dock.entity_id(), name, cx).expect(name)
            });
            let mut d = with_layout(tree);
            d.show(name);
            check(&mut t, slot, d, live);
        });
    };
    if name == "ChartTabs" {
        with_history(test, run);
    } else {
        fixtures::in_own_data_dir(test, run);
    }
}

/// Replace the row through the same revision path that wakes the Orders observer.
pub(in crate::shell::editor::preview::tests) fn publish_order(t: &mut Terminal) {
    t.backend.update(&mut t.cx, |b, cx| {
        let mut row = fixtures::order_row(14, &[]);
        row.market = NEW_ORDER.into();
        row.market_display = NEW_ORDER.into();
        row.coin = "XGAMMA".into();
        row.emulator = false;
        b.session
            .store_mut()
            .core_mut(2)
            .unwrap()
            .apply(FeedMsg::Orders(vec![row].into()));
        cx.notify();
    });
    t.settle();
}

/// Moving the uncovered block out of its strip and covering it again must not wake the dock.
#[test]
fn covered_orders_publish_only_to_the_visible_copy() {
    covered(
        concat!(
            module_path!(),
            "::covered_orders_publish_only_to_the_visible_copy"
        ),
        "Orders",
        |t, slot, mut d, live| {
            let dock = live.downcast::<OrdersPanel>().ok().unwrap();
            let initial = dock.read_with(&t.cx, |v, _| v.preview_cache_builds());
            let mut p = mount(t, &d);
            let copy = p
                .view("Orders")
                .unwrap()
                .downcast::<OrdersPanel>()
                .ok()
                .unwrap();
            assert_ne!(copy.entity_id(), dock.entity_id());
            paint(t, &slot, p.view("Orders"));
            assert!(!copy.read_with(&t.cx, |v, _| v.has_order(NEW_ORDER)));
            publish_order(t);
            assert!(copy.read_with(&t.cx, |v, _| v.has_order(NEW_ORDER)));
            d.apply(
                EditOp::Place {
                    source: Source::Existing("Orders".into()),
                    target: Target::Window { side: Side::Right },
                },
                AREA,
            )
            .unwrap();
            t.with_shell(|_, w, cx| p.sync_draft(&d, w, cx));
            assert_eq!(p.view("Orders").unwrap().entity_id(), copy.entity_id());
            assert!(d.undo());
            d.show("Log");
            t.with_shell(|_, w, cx| p.sync_draft(&d, w, cx));
            paint(t, &slot, None);
            drop(p);
            assert_eq!(
                dock.read_with(&t.cx, |v, _| v.preview_cache_builds()),
                initial
            );
            assert!(!dock.read_with(&t.cx, |v, _| v.has_order(NEW_ORDER)));
        },
    );
}

/// Read a third venue's displayed bid after its timer fires, without forcing a catalog refresh.
#[test]
fn covered_book_paints_new_prices_without_subscribing() {
    covered(
        concat!(
            module_path!(),
            "::covered_book_paints_new_prices_without_subscribing"
        ),
        "ExchangeBooks",
        |t, slot, d, live| {
            let p = mount(t, &d);
            let book = p
                .view("ExchangeBooks")
                .unwrap()
                .downcast::<ExchangeBooksPanel>()
                .ok()
                .unwrap();
            assert_ne!(book.entity_id(), live.entity_id());
            paint(t, &slot, p.view("ExchangeBooks"));
            let bid = |t: &Terminal| book.read_with(&t.cx, |v, _| v.bid_ticks(3));
            assert_eq!(bid(t), Some(99));
            t.backend.update(&mut t.cx, |b, cx| {
                let source = b.session.market_source();
                source.store().write().unwrap().apply_book(
                    3,
                    A,
                    &OrderBook {
                        bids: vec![Level {
                            price: 98.,
                            qty: 5.,
                        }],
                        asks: vec![Level {
                            price: 102.,
                            qty: 5.,
                        }],
                    },
                );
                source.mark_dirty(3, &[MarketDirty::new(A, MarketDirtyFlags::ORDERBOOK)]);
                b.market_data_revision().update(cx, |_, c| c.notify());
                cx.notify();
            });
            t.cx.executor()
                .advance_clock(std::time::Duration::from_millis(260));
            t.settle();
            assert_eq!(bid(t), Some(98));
            assert!(!book.read_with(&t.cx, |v, _| v.has_subscriptions()));
        },
    );
}

/// The live strip's stack and its data consumer must remain hidden even after cancel.
#[test]
fn covered_chart_advances_in_the_scene_and_remains_parked_in_the_dock() {
    covered(
        concat!(
            module_path!(),
            "::covered_chart_advances_in_the_scene_and_remains_parked_in_the_dock"
        ),
        "ChartTabs",
        |t, slot, d, live| {
            let dock = live.downcast::<ChartTabs>().ok().unwrap();
            let parked = |t: &Terminal| {
                dock.read_with(&t.cx, |v, cx| {
                    !v.main_visible(cx)
                        && v.first_main_chart(cx).is_none_or(|pane| {
                            !pane.read(cx).debug_data_handle().is_scene_visible()
                        })
                })
            };
            assert!(parked(t));
            let p = mount(t, &d);
            let chart = p
                .view("ChartTabs")
                .unwrap()
                .downcast::<ChartTabs>()
                .ok()
                .unwrap();
            assert_ne!(chart.entity_id(), dock.entity_id());
            paint(t, &slot, p.view("ChartTabs"));
            let pane = chart
                .read_with(&t.cx, |v, cx| v.first_main_chart(cx))
                .expect("preview chart");
            assert!(pane.read_with(&t.cx, |v, _| v.debug_data_handle().is_scene_visible()));
            let fixture = moon_core::fixture::active().unwrap();
            let history = fixture.dense_history().unwrap();
            let first = history.lock().unwrap().last_price();
            assert_eq!(
                pane.update(&mut t.cx, |v, _| v.frame_price()),
                Some(f64::from(first))
            );
            let next = {
                let mut tape = history.lock().unwrap();
                tape.advance(17, 250);
                tape.last_price()
            };
            assert_ne!(first, next);
            t.backend.update(&mut t.cx, |b, cx| {
                let source = b.session.market_source();
                source.mark_dirty(
                    1,
                    &[MarketDirty::new(
                        fixture.market(),
                        MarketDirtyFlags::HISTORY,
                    )],
                );
                b.market_data_revision().update(cx, |_, c| c.notify());
                cx.notify();
            });
            t.settle();
            assert_eq!(
                pane.update(&mut t.cx, |v, _| v.frame_price()),
                Some(f64::from(next))
            );
            assert!(parked(t));
            paint(t, &slot, None);
            drop((p, chart, pane));
            gpui::AnyWindowHandle::from(t.window)
                .update(&mut t.cx, |_, w, cx| {
                    gate::end(&t.backend, w, cx);
                    w.replace_root(cx, |w, cx| Root::new(t.shell.clone(), w, cx));
                })
                .unwrap();
            t.settle();
            assert!(parked(t));
        },
    );
}
