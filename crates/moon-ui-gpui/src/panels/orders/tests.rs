//! Synthetic equivalence tests and manual benchmarks for Orders cache work.

use std::collections::{HashMap, HashSet};
use std::hint::black_box;
use std::time::Instant;

use moon_core::feed::OrderRow;

impl super::OrdersPanel {
    /// Change only the published percentage, leaving the public prices and fill identical.
    pub(crate) fn set_return_fixture(&mut self, pct: Option<f64>) {
        // A missing strategy also paints an en dash. Only the return can be absent here.
        self.view.columns = OrdCol::Fill.bit() | OrdCol::PnlPct.bit();
        let mut entry = OrderEntry::new(
            1,
            "CORE_A".into(),
            crate::test_support::fixtures::order_row(0, &[]).into(),
        );
        entry.pnl_pct = pct;
        self.cached_entries = std::rc::Rc::new(vec![entry]);
    }

    /// Inspect the keys used by the row painter, independently of saved preferences.
    pub(crate) fn painted_keys(&self) -> Vec<&str> {
        self.view
            .visible_columns()
            .iter()
            .map(|col| col.key())
            .collect()
    }

    /// Simulate a live picker change before its dock dump.
    pub(crate) fn pick_for_editor(&mut self) {
        self.sel_cores = [2].into();
        self.view.kind = super::OrderKind::Emu;
    }

    /// Count actual row builds, including work repeated before paint.
    pub(crate) fn preview_cache_builds(&self) -> usize {
        self.cache_builds
    }

    /// Read the rows published to the table, independently of the feed store.
    pub(crate) fn has_order(&self, market: &str) -> bool {
        self.cached_entries
            .iter()
            .any(|entry| entry.row.market == market)
    }
}

use super::sort::orders_signatures_from;
use super::{
    CoreId, ObserveAction, OrdCol, OrderEntry, OrdersCacheKey, OrdersInputs, OrdersViewState,
    apply_main_lift, collect_scoped, collect_scoped_shared, main_highlights, orders_observe_action,
    orders_observe_step, prepare_entries,
};

/// A copy must have the same fifth order as the first instance, down to the last pixel.
#[test]
fn fifth_order_reaches_the_footer_in_every_copy() {
    use crate::panels::common::tests::with_panel;
    use gpui::px;

    with_panel(
        concat!(
            module_path!(),
            "::fifth_order_reaches_the_footer_in_every_copy"
        ),
        |t| {
            t.backend.update(&mut t.app, |b, _| {
                *b.session.store_mut() = crate::test_support::fixtures::core_store(3, 0, 12, 0, 0);
            });
            for name in ["Orders", "Orders~ab12"] {
                let panel = t.detached::<super::OrdersPanel>(name);
                let scroll = panel.read_with(&t.app, |p, _| {
                    assert!(p.cached_entries.len() >= 5);
                    p.row_scroll.0.borrow().base_handle.clone()
                });
                let mut view = t.draw_panel(panel);
                let (head, row) = view.update(|_, cx| {
                    (
                        crate::design::table_head_h(cx),
                        crate::design::table_row_h(cx),
                    )
                });
                let slot = view.debug_bounds("table-slot").expect("table slot");
                let dock = view.debug_bounds("footer-slot").expect("panel");
                let height = head + 5. * row - 1.;
                t.set_height(f32::from(dock.size.height - slot.size.height) + height);
                for _ in 0..2 {
                    view.update(|w, cx| {
                        w.refresh();
                        let _ = w.draw(cx);
                    });
                }
                let slot = view.debug_bounds("table-slot").expect("resized table");
                assert_eq!(slot.size.height, px(height));
                let visible = scroll.bounds().size.height - px(4. * row);
                assert_eq!(visible, px(row - 1.), "{name}");
            }
        },
    );
}

/// Measure a complete revision with 10 cores and 200 traced open orders per core.
#[test]
#[ignore = "manual heavy-user timing probe"]
fn bench_goal_b_orders_revision() {
    let seed = fixture().remove(0).2.remove(0);
    let cores: Vec<_> = (1..=10)
        .map(|core| {
            let rows: Vec<_> = (0..200)
                .map(|uid| {
                    let mut row = seed.clone();
                    row.uid = uid;
                    row.coin = format!("XALPHA{}", (uid * 73) % 200);
                    row.buy_trace = Some(moon_core::feed::OrderTrace {
                        points: (0..(50 + uid as usize % 151))
                            .map(|i| moon_core::feed::OrderTracePoint {
                                time_ms: 1_000.0 + i as f64,
                                price: 10.0 + i as f32 * 0.01,
                            })
                            .collect(),
                        ..Default::default()
                    });
                    row
                })
                .collect();
            (core, format!("CORE_A{core}"), rows)
        })
        .collect();
    for column in [
        None,
        Some((super::OrdCol::Token, true)),
        Some((super::OrdCol::Pnl, false)),
    ] {
        let view = OrdersViewState {
            kind: super::OrderKind::All,
            header_sort: column,
            ..Default::default()
        };
        measure(&format!("goal_b_orders_{column:?}"), 100, || {
            prepare_entries(
                collect_scoped(
                    cores
                        .iter()
                        .map(|(id, name, rows)| (*id, name.as_str(), rows.as_slice())),
                    |_, _| true,
                ),
                &view,
                &HashMap::new(),
                &[],
                None,
            )
        });
    }
    let view = OrdersViewState {
        kind: super::OrderKind::All,
        header_sort: Some((super::OrdCol::Token, true)),
        ..Default::default()
    };
    let current = || {
        prepare_entries(
            collect_scoped(
                cores
                    .iter()
                    .map(|(id, name, rows)| (*id, name.as_str(), rows.as_slice())),
                |_, _| true,
            ),
            &view,
            &HashMap::new(),
            &[],
            None,
        )
    };
    let previous = current();
    let previous_rows: HashMap<_, _> = previous
        .0
        .iter()
        .map(|entry| ((entry.core, entry.row.uid), entry))
        .collect();
    let revisions: HashMap<_, _> = (1..=10).map(|core| (core, 0)).collect();
    measure("goal_b_orders_reused_revision", 100, || {
        prepare_entries(
            collect_scoped_shared(
                cores
                    .iter()
                    .map(|(id, name, rows)| (*id, name.as_str(), rows.as_slice())),
                |_, _| true,
                &previous_rows,
                &revisions,
                &revisions,
            ),
            &view,
            &HashMap::new(),
            &previous.0,
            Some(previous.3),
        )
    });
    // Frozen pre-change inline-row layout and Token comparator, including source-order ties.
    let original = || {
        let mut entries: Vec<_> = cores
            .iter()
            .flat_map(|(core, name, rows)| {
                rows.iter()
                    .map(move |row| (*core, name.clone(), row.clone()))
            })
            .collect();
        entries.sort_by(|a, b| {
            a.2.coin
                .cmp(&b.2.coin)
                .then_with(|| a.0.cmp(&b.0).then_with(|| a.2.uid.cmp(&b.2.uid)))
        });
        entries
    };
    let actual = current().0;
    let expected = original();
    assert_eq!(
        actual.len(),
        expected.len(),
        "sorting must preserve every row"
    );
    for (actual, expected) in actual.iter().zip(expected) {
        assert_eq!(
            (
                actual.core,
                actual.core_name.as_str(),
                format!("{:?}", actual.row)
            ),
            (expected.0, expected.1.as_str(), format!("{:?}", expected.2))
        );
    }
    let mut elapsed = [0u128; 2];
    for repetition in 0..100 {
        for arm in [repetition % 2, 1 - repetition % 2] {
            let start = Instant::now();
            if arm == 0 {
                black_box(original());
            } else {
                black_box(current());
            }
            elapsed[arm] += start.elapsed().as_nanos();
        }
    }
    println!(
        "goal_b_orders_token_paired_inline: {} ns/iter",
        elapsed[0] / 100
    );
    println!(
        "goal_b_orders_token_paired_boxed: {} ns/iter",
        elapsed[1] / 100
    );
    let cores: Vec<_> = cores
        .into_iter()
        .map(|(id, name, mut rows)| {
            for row in &mut rows {
                row.status = "SellSet".into();
            }
            (id, name, rows)
        })
        .collect();
    measure("goal_b_assets_sell_markers_all_selling", 1_000, || {
        cores
            .iter()
            .flat_map(|(id, _, rows)| {
                rows.iter()
                    .filter(|o| {
                        !o.job_is_done && matches!(o.status.as_str(), "SellSet" | "SellAlmostDone")
                    })
                    .map(move |o| (*id, o.coin.to_ascii_uppercase()))
            })
            .collect::<HashSet<_>>()
    });
}

/// Build 200 synthetic cores with 25 orders each, without reading terminal data.
pub(super) fn fixture() -> Vec<(u64, String, Vec<OrderRow>)> {
    (1..=200)
        .map(|core| {
            let rows = (1..=25)
                .map(|uid| OrderRow {
                    market: format!("TOKEN{}USDT", uid % 5),
                    market_display: format!("TOKEN{}USDT", uid % 5),
                    coin: format!("TOKEN{}", uid % 5),
                    quote: "USDT".to_string(),
                    is_short: false,
                    size: 1.0,
                    remaining_size: 1.0,
                    sl_on: false,
                    ts_on: false,
                    vstop_on: false,
                    sl_fixed: false,
                    ts_fixed_pct: None,
                    vstop_fixed: false,
                    vstop_level: 0.0,
                    vstop_vol: 0.0,
                    buy_price: 10.0,
                    sell_price: 12.0,
                    create_time_ms: uid as f64,
                    sell_create_time_ms: 0.0,
                    entry_fill_time_ms: 0.0,
                    exit_close_time_ms: 0.0,
                    price: 11.0,
                    fill_pct: 100.0,
                    strat: "EMA".to_string(),
                    strat_name: format!("Synthetic {uid}"),
                    strat_id: 1,
                    status: "BuyDone".to_string(),
                    uid,
                    target: uid.into(),
                    emulator: uid % 2 == 0,
                    job_is_done: false,
                    pending: false,
                    filled: true,
                    stop_loss: None,
                    trailing: None,
                    take_profit: None,
                    vstop: None,
                    pending_cond: None,
                    liq: None,
                    panic_sell: false,
                    immune_for_clicks: false,
                    is_moon_shot: false,
                    corridor_price_down: 0.0,
                    corridor_price_up: 0.0,
                    buy_trace: None,
                    sell_trace: None,
                })
                .collect();
            (core, format!("Synthetic core {core}"), rows)
        })
        .collect()
}

/// Reproduce the original collect-all path as an independent equivalence oracle.
fn reference_collect(cores: &[(u64, String, Vec<OrderRow>)]) -> Vec<OrderEntry> {
    let mut entries = Vec::new();
    for (core, name, rows) in cores {
        for row in rows {
            entries.push(OrderEntry::new(
                *core,
                name.clone().into(),
                std::sync::Arc::new(row.clone()),
            ));
        }
    }
    entries
}

/// Print the same manual-loop timing unit for each benchmark.
fn measure<T>(name: &str, iterations: u32, mut work: impl FnMut() -> T) {
    let started = Instant::now();
    for _ in 0..iterations {
        black_box(work());
    }
    println!(
        "{name}: {} ns/iter",
        started.elapsed().as_nanos() / u128::from(iterations)
    );
}

/// The line states the split by kind whatever the list height, and a single-kind filter must not say
/// there are no orders of the other kind.
#[test]
fn dock_orders_footer_names_only_the_counted_kinds() {
    use super::{OrderKind, render::footer_counts};
    let _locale = crate::test_locale::force("ru");
    assert_eq!(
        footer_counts(OrderKind::All, 684, 89).0,
        "Всего: 773 · реальные: 684 · эмуляторные: 89"
    );
    let real = "Реальные: 684".to_string();
    assert_eq!(footer_counts(OrderKind::Real, 684, 0), (real.clone(), real));
    assert_eq!(footer_counts(OrderKind::Emu, 0, 2).0, "Эмуляторные: 2");
}

/// The footer states its counts in full wherever they fit, and one line cut with an ellipsis
/// where they do not.
///
/// The rows sit in the shape of an uncached dock panel: an absolute host in a column nested in a
/// flex item. Sizing that item lays the row out at zero width first, and a head with no width of
/// its own then keeps the lone ellipsis measured there.
#[gpui::test]
fn dock_orders_footer_states_its_counts_on_one_line(cx: &mut gpui::TestAppContext) {
    use super::{
        OrderKind,
        render::{footer_counts, footer_head},
    };
    use gpui::{InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _, px};
    /// 125% on the test window's own 2x: explicit widths round to device pixels.
    const ZOOM: f32 = 0.625;
    type Drawn = Vec<(&'static str, String, gpui::TextLayout)>;
    let drawn = std::rc::Rc::new(std::cell::RefCell::new(Drawn::new()));
    for width in [2125.0, 220.0] {
        let frame_texts = drawn.clone();
        crate::controls::trigger_fit::probe::at_width(
            cx,
            width * ZOOM,
            move |window, app| {
                window.set_content_zoom(ZOOM, app);
                frame_texts.borrow_mut().clear();
                let p = moon_ui::MoonPalette::active(app);
                let row = |head: String, id: &'static str, tail| {
                    let text = gpui::StyledText::new(head.clone());
                    let layout = text.layout().clone();
                    let row = crate::panels::footer_row(app)
                        .debug_selector(move || id.into())
                        .child(footer_head(&head, p, app).child(text))
                        .children(crate::workspace::scope_marker::scope_footer_tail(
                            id,
                            tail,
                            String::new(),
                            crate::design::t_body(app),
                            p.text_soft,
                        ));
                    frame_texts.borrow_mut().push((id, head, layout));
                    row
                };
                let counts = footer_counts(OrderKind::All, 684, 89).0;
                let panel = moon_ui::v_flex()
                    .size_full()
                    .font_family(crate::design::mono())
                    // Five glyphs are 42 px exactly, 52.5 device px at this zoom.
                    .child(row("77777".into(), "short", Vec::new()))
                    .child(row(counts.clone(), "counts", Vec::new()))
                    .child(row(counts, "scoped", vec!["· preset".to_string()]));
                let host = gpui::div().absolute().inset_0().child(panel);
                let body = gpui::div().relative().flex_1().w_full().child(host);
                let column = moon_ui::v_flex().size_full().child(body);
                gpui::div()
                    .flex()
                    .size_full()
                    .child(gpui::div().flex_1().min_w(px(0.0)).h_full().child(column))
                    .into_any_element()
            },
            |frame| {
                let line = frame.bounds("short").size.height;
                for (row, head, layout) in drawn.borrow().iter() {
                    let (text, at) = (layout.text(), format!("{row} {width} {}", frame.at));
                    assert_eq!(frame.bounds(row).size.height, line, "{at}");
                    if width > 2000.0 || *row == "short" {
                        assert_eq!(&text, head, "{at}");
                    } else if &text != head {
                        let kept = text.strip_suffix('…').expect(&at);
                        // 204 px hold 24 glyphs; a tail that shared the room would leave 14.
                        assert!(kept.chars().count() > 18, "{text:?} {at}");
                        assert!(head.starts_with(kept), "{text:?} {at}");
                    }
                    assert!(layout.bounds().right() <= frame.bounds(row).right(), "{at}");
                }
            },
        );
    }
}

/// Borrow an owned key as the observer's inputs, field for field.
fn inputs_of(key: &OrdersCacheKey) -> OrdersInputs<'_> {
    OrdersInputs {
        signatures: (key.data_sig, key.names_sig),
        view: key.view,
        scope_ids: &key.scope_cores,
        current: key
            .current
            .as_ref()
            .map(|(core, market)| (*core, market.as_str())),
        coin: &key.coin,
        strategy_mask: &key.strategy_mask,
        main_open: &key.main_open,
    }
}

/// Supply all eight independently mutable key inputs with 200 synthetic cores.
fn key_fixture() -> OrdersCacheKey {
    OrdersCacheKey {
        data_sig: 123,
        names_sig: 456,
        view: OrdersViewState::default(),
        scope_cores: (1..=200).collect(),
        current: Some((1, "TOKEN1USDT".to_string())),
        coin: "TOKEN".to_string(),
        strategy_mask: "drops !test".to_string(),
        main_open: (1..=200).map(|id| (id, format!("TOKEN{id}USDT"))).collect(),
    }
}

/// Omitting any borrowed field comparison would keep a stale row cache after that input changes.
#[test]
fn orders_key_match_agrees_with_owned_key() {
    let stored = key_fixture();
    for field in 0..=13 {
        let mut owned = key_fixture();
        match field {
            0 => owned.data_sig += 1,
            1 => owned.names_sig += 1,
            2 => owned.view.only_current_market = !owned.view.only_current_market,
            3 => {
                owned.scope_cores.pop();
            }
            4 => owned.current.as_mut().unwrap().1.push('X'),
            5 => owned.coin.push('X'),
            6 => owned.main_open[0].1.push('X'),
            7 => owned.current = None,
            8 => owned.current.as_mut().unwrap().0 += 1,
            9 => owned.main_open[0].0 += 1,
            10 => owned.scope_cores.swap(0, 1),
            11 => owned.main_open.swap(0, 1),
            12 => owned.strategy_mask.push('X'),
            _ => {}
        }
        assert_eq!(
            stored.matches(&inputs_of(&owned)),
            owned == stored,
            "key field {field}"
        );
    }
}

/// Measure key construction and comparison on the unchanged observer path.
#[test]
#[ignore]
fn bench_orders_observer_key_200_cores() {
    let key = key_fixture();
    let inputs = key_fixture();
    measure(
        "bench_orders_observer_key_200_cores_owned_reference",
        20_000,
        || black_box(&inputs).clone() == *black_box(&key),
    );
    measure("bench_orders_observer_key_200_cores", 20_000, || {
        black_box(&key).matches(&inputs_of(black_box(&inputs)))
    });
}

/// Reproduce the original first-row highlight loop independently of the production helper.
fn reference_highlights(
    entries: &[OrderEntry],
    main_open: &HashSet<(u64, String)>,
) -> HashSet<(u64, u64)> {
    let mut seen = HashSet::new();
    let mut highlights = HashSet::new();
    for entry in entries {
        let pair = (entry.core, entry.row.market.clone());
        if main_open.contains(&pair) && seen.insert(pair) {
            highlights.insert((entry.core, entry.row.uid));
        }
    }
    highlights
}

/// Restoring due-tick rebuilds would clone and sort an unchanged cache once per second.
#[test]
fn unchanged_key_due_ticks_repaint_without_rebuild() {
    let key = OrdersCacheKey {
        data_sig: 7,
        names_sig: 11,
        view: OrdersViewState::default(),
        scope_cores: vec![1, 2],
        current: None,
        coin: String::new(),
        strategy_mask: String::new(),
        main_open: vec![],
    };
    let mut rebuilds = 0;
    let mut repaints = 0;
    for _ in 0..60 {
        let (action, replacement) = orders_observe_step(
            Some(&key),
            OrdersInputs {
                signatures: (7, 11),
                view: OrdersViewState::default(),
                scope_ids: &[1, 2],
                current: None,
                coin: "",
                strategy_mask: "",
                main_open: &[],
            },
            true,
        );
        assert!(replacement.is_none());
        match action {
            ObserveAction::Rebuild => {
                rebuilds += 1;
                repaints += 1;
            }
            ObserveAction::Repaint => repaints += 1,
            ObserveAction::Skip => {}
        }
    }
    assert_eq!(rebuilds, 0, "unchanged due ticks must reuse the row cache");
    assert_eq!(repaints, 60, "each due tick must still repaint");
    assert_eq!(orders_observe_action(true, false), ObserveAction::Rebuild);
    assert_eq!(orders_observe_action(false, false), ObserveAction::Skip);
    assert_eq!(orders_observe_action(false, true), ObserveAction::Repaint);
    let (action, replacement) = orders_observe_step(
        Some(&key),
        OrdersInputs {
            signatures: (7, 12),
            view: OrdersViewState::default(),
            scope_ids: &[1, 2],
            current: None,
            coin: "",
            strategy_mask: "",
            main_open: &[],
        },
        false,
    );
    assert_eq!(action, ObserveAction::Rebuild);
    assert_eq!(replacement.unwrap().names_sig, 12);
}

/// Reverting the observer to unconditional rebuilding or dropping names from owned keys breaks wiring.
#[test]
fn orders_observer_calls_tested_step_and_preserves_names() {
    let source: String = include_str!("mod.rs")
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    assert!(source.contains("orders_observe_step(this.cache_key.as_ref(),this.cache_inputs("));
    assert!(source.contains("ifletSome(key)=key{this.rebuild_cache_with(b,&scope,key);}"));
    assert!(source.contains("self.cache_inputs(b,&scope,signatures,current).into_key()"));
    assert!(source.contains("names_sig:self.signatures.1"));
}

/// Dropping scoped names from the signature would keep stale Core cells after a rename.
#[test]
fn core_rename_changes_the_orders_names_sig() {
    let mut cores: Vec<_> = (1u64..=200)
        .map(|id| (id, format!("Synthetic core {id}")))
        .collect();
    let before = orders_signatures_from(
        cores
            .iter()
            .map(|(id, name)| (*id, id * 7, Some(name.as_str()))),
    );
    // Frozen formula from the original order-table revision signature, independent of names.
    let expected_data = (1u64..=200).fold(0u64, |signature, id| {
        signature
            .wrapping_mul(31)
            .wrapping_add(id)
            .wrapping_mul(31)
            .wrapping_add(id * 7)
    });
    assert_eq!(
        before.0, expected_data,
        "the gate's data signature must remain unchanged"
    );
    for index in 0..cores.len() {
        let original_len = cores[index].1.len();
        cores[index].1.push_str(" renamed");
        let after = orders_signatures_from(
            cores
                .iter()
                .map(|(id, name)| (*id, id * 7, Some(name.as_str()))),
        );
        assert_eq!(after.0, expected_data);
        assert_ne!(
            after.1, before.1,
            "rename of scoped core {}",
            cores[index].0
        );
        cores[index].1.truncate(original_len);
    }
}

/// Retain the measured rejected one-pass candidate beside the unchanged signature path.
#[test]
#[ignore]
fn bench_orders_signatures_200() {
    let sessions: Vec<_> = (1u64..=200)
        .map(|id| (id, format!("Synthetic {id}")))
        .collect();
    for size in [5, 200] {
        let ids: Vec<_> = (1..=size).collect();
        measure(&format!("orders_signatures_current_{size}"), 20_000, || {
            orders_signatures_from(black_box(&ids).iter().map(|id| {
                (
                    *id,
                    id * 7,
                    sessions
                        .iter()
                        .find(|(core, _)| core == id)
                        .map(|(_, name)| name.as_str()),
                )
            }))
        });
        measure(
            &format!("orders_signatures_rejected_{size}"),
            20_000,
            || {
                let names = rejected_scoped_session_names(
                    black_box(&ids),
                    sessions.iter().map(|(id, name)| (*id, name.as_str())),
                );
                orders_signatures_from(ids.iter().map(|id| (*id, id * 7, names.get(id).copied())))
            },
        );
    }
}

/// Reproduce the rejected map allocation and linear scope predicate for the manual benchmark.
fn rejected_scoped_session_names<'a>(
    scope: &[u64],
    sessions: impl Iterator<Item = (u64, &'a str)>,
) -> HashMap<u64, &'a str> {
    let mut names = HashMap::with_capacity(scope.len());
    for (core, name) in sessions.filter(|(core, _)| scope.contains(core)) {
        names.entry(core).or_insert(name);
    }
    names
}

/// Resolve the same core-and-order inputs used by the session-first collector.
fn bench_order_inputs(
    fixture: &crate::test_support::fixtures::PanelFixture,
) -> impl Iterator<Item = (CoreId, &str, &[OrderRow])> {
    fixture.sessions.iter().map(|session| {
        let core = fixture.store.core(session.id).unwrap();
        (session.id, session.name.as_str(), core.orders.as_slice())
    })
}

/// Measure cold collection and a changed first core against the prior populated cache.
#[test]
#[ignore = "bench: S-smooth"]
fn bench_s_orders_rebuild_5k() {
    use crate::test_support::{bench, fixtures::PanelFixture};
    let mut fixture = PanelFixture::new(20, 100, 5000, 0, 0);
    let view = OrdersViewState {
        kind: super::OrderKind::All,
        ..OrdersViewState::default()
    };
    let overlays = HashMap::new();
    let main_open: Vec<_> = fixture
        .sessions
        .iter()
        .map(|session| (session.id, "XALPHAUSDT".to_owned()))
        .collect();
    bench::measure("orders_rebuild_5k_cold", 24, || {
        let entries = collect_scoped(bench_order_inputs(&fixture), |_, _| true);
        let (mut entries, real, emulated, _) =
            prepare_entries(entries, &view, &overlays, &[], None);
        let highlights = main_highlights(&entries, &main_open);
        apply_main_lift(&mut entries, &view, &highlights, &main_open);
        assert_eq!(
            (entries.len(), real, emulated, highlights.len()),
            (5000, 2500, 2500, 20)
        );
        (entries, highlights)
    });
    let (base, _, _, signature) = prepare_entries(
        collect_scoped(bench_order_inputs(&fixture), |_, _| true),
        &view,
        &overlays,
        &[],
        None,
    );
    let old_revisions: HashMap<_, _> = fixture
        .store
        .cores()
        .map(|(id, core)| (id, core.orders_table_rev))
        .collect();
    let core = fixture.store.core_mut(1).unwrap();
    let mut rows = core.orders.clone();
    rows[0].price += 1.0;
    core.apply(moon_core::feed::FeedMsg::Orders(rows.into()));
    let revisions: HashMap<_, _> = fixture
        .store
        .cores()
        .map(|(id, core)| (id, core.orders_table_rev))
        .collect();
    assert_ne!(revisions[&1], old_revisions[&1]);
    bench::measure("orders_rebuild_5k_revision_change", 24, || {
        let previous = base
            .iter()
            .map(|entry| ((entry.core, entry.row.uid), entry))
            .collect();
        let entries = collect_scoped_shared(
            bench_order_inputs(&fixture),
            |_, _| true,
            &previous,
            &revisions,
            &old_revisions,
        );
        let (mut entries, real, emulated, _) =
            prepare_entries(entries, &view, &overlays, &base, Some(signature));
        let highlights = main_highlights(&entries, &main_open);
        apply_main_lift(&mut entries, &view, &highlights, &main_open);
        assert_eq!(
            (entries.len(), real, emulated, highlights.len()),
            (5000, 2500, 2500, 20)
        );
        (entries, highlights)
    });
}

/// Measure header sorting of a populated table, with each sample starting in feed order.
#[test]
#[ignore = "bench: S-smooth"]
fn bench_s_orders_sort_5k() {
    use crate::test_support::{bench, fixtures::PanelFixture};
    let fixture = PanelFixture::new(20, 100, 5000, 0, 0);
    let entries = collect_scoped(bench_order_inputs(&fixture), |_, _| true);
    assert_eq!(entries.len(), 5000);
    let view = OrdersViewState {
        header_sort: Some((OrdCol::CurP, false)),
        ..OrdersViewState::default()
    };
    let overlays = HashMap::new();
    let mut unsorted = (0..26)
        .map(|_| entries.clone())
        .collect::<Vec<_>>()
        .into_iter();
    bench::measure("orders_sort_5k_populated_header_change", 24, || {
        let mut rows = unsorted.next().unwrap();
        super::sort::sort_entries(&mut rows, &view, &overlays);
        assert_eq!(rows.len(), 5000);
        rows
    });
}

/// Measure the real clone, sort, highlight, and lift work avoided by each unchanged due tick.
#[test]
#[ignore]
fn bench_orders_rebuild_5k() {
    let cores = fixture();
    let view = OrdersViewState::default();
    let overlays = HashMap::new();
    let main_open: Vec<_> = (1u64..=200)
        .map(|core| (core, "TOKEN1USDT".to_string()))
        .collect();
    let reference_open = main_open.iter().cloned().collect();
    measure("bench_orders_rebuild_5k", 200, || {
        let (mut entries, real, emu, _) = prepare_entries(
            reference_collect(black_box(&cores)),
            &view,
            &overlays,
            &[],
            None,
        );
        let highlights = reference_highlights(&entries, &reference_open);
        apply_main_lift(&mut entries, &view, &highlights, &main_open);
        black_box((real, emu, highlights));
        entries
    });
    let mut rebuilds = 0;
    let mut repaints = 0;
    for _ in 0..60 {
        match orders_observe_action(black_box(false), black_box(true)) {
            ObserveAction::Rebuild => {
                rebuilds += 1;
                repaints += 1;
            }
            ObserveAction::Repaint => repaints += 1,
            ObserveAction::Skip => {}
        }
    }
    println!("bench_orders_rebuild_5k: {rebuilds} rebuilds, {repaints} repaints / 60 due ticks");
}

/// Filtering before ownership must preserve every retained field and session-then-row order.
#[test]
fn scoped_collect_matches_collect_then_retain() {
    let cores = fixture();
    let scope: HashSet<_> = (1u64..=10).collect();
    for mode in 0..4 {
        let keep = |core, row: &OrderRow| {
            scope.contains(&core)
                && (mode != 1 || (core == 3 && row.market == "TOKEN1USDT"))
                && (mode != 2 || row.coin == "TOKEN2")
                && mode != 3
        };
        let mut expected = reference_collect(&cores);
        expected.retain(|entry| keep(entry.core, &entry.row));
        let actual = collect_scoped(
            cores
                .iter()
                .map(|(core, name, rows)| (*core, name.as_str(), rows.as_slice())),
            keep,
        );
        assert_eq!(actual.len(), expected.len());
        for (actual, expected) in actual.iter().zip(&expected) {
            assert_eq!(actual.core, expected.core);
            assert_eq!(actual.core_name, expected.core_name);
            assert_eq!(format!("{:?}", actual.row), format!("{:?}", expected.row));
        }
    }
}

/// Measure collection with ten retained cores out of 200 synthetic sessions and 5k rows.
#[test]
#[ignore]
fn bench_orders_collect_5k_rows_10_of_200_cores() {
    let cores = fixture();
    let scope: HashSet<_> = (1u64..=10).collect();
    measure("bench_orders_collect_5k_rows_10_of_200_cores", 200, || {
        collect_scoped(
            black_box(&cores)
                .iter()
                .map(|(core, name, rows)| (*core, name.as_str(), rows.as_slice())),
            |core, _| black_box(&scope).contains(&core),
        )
    });
}

/// Borrowed pair keys must preserve the original first-row-per-open-pair highlight selection.
#[test]
fn main_highlight_marks_first_row_per_open_pair() {
    let entries = reference_collect(&fixture());
    let main_open: Vec<_> = (1u64..=200)
        .map(|core| (core, "TOKEN1USDT".to_string()))
        .collect();
    let reference_open = main_open.iter().cloned().collect();
    let highlights = main_highlights(&entries, &main_open);
    assert_eq!(highlights, reference_highlights(&entries, &reference_open));
    assert_eq!(highlights, (1u64..=200).map(|core| (core, 1)).collect());
    let reversed: Vec<_> = entries.into_iter().rev().collect();
    let reversed_highlights = main_highlights(&reversed, &main_open);
    assert_eq!(
        reversed_highlights,
        reference_highlights(&reversed, &reference_open)
    );
    assert_eq!(
        reversed_highlights,
        (1u64..=200).map(|core| (core, 21)).collect()
    );
    assert!(main_highlights(&reversed, &[]).is_empty());
}

/// Measure pair membership and first-row selection over 5k synthetic rows.
#[test]
#[ignore]
fn bench_orders_highlight_5k() {
    let entries = reference_collect(&fixture());
    let main_open: Vec<_> = (1u64..=200)
        .map(|core| (core, "TOKEN1USDT".to_string()))
        .collect();
    measure("bench_orders_highlight_5k", 2_000, || {
        main_highlights(black_box(&entries), black_box(&main_open))
    });
}

/// One changed core does not force clones elsewhere, and its unchanged rows stay shared too.
#[test]
fn shared_collect_tracks_each_core_revision() {
    let cores = fixture();
    let revisions: HashMap<_, _> = cores.iter().map(|(core, _, _)| (*core, 0)).collect();
    let collect = |rows: &[(u64, String, Vec<OrderRow>)], previous, current| {
        collect_scoped_shared(
            rows.iter()
                .map(|(core, name, rows)| (*core, name.as_str(), rows.as_slice())),
            |_, _| true,
            previous,
            current,
            &revisions,
        )
    };
    let empty = HashMap::new();
    let initial = collect(&cores, &empty, &revisions);
    let previous: HashMap<_, _> = initial
        .iter()
        .map(|entry| ((entry.core, entry.row.uid), entry))
        .collect();
    let shared = collect(&cores, &previous, &revisions);
    assert!(std::sync::Arc::ptr_eq(&initial[0].row, &shared[0].row));

    let mut updated = cores.clone();
    updated[0].2[0].price += 1.0;
    let mut changed_revisions = revisions.clone();
    changed_revisions.insert(updated[0].0, 1);
    let fresh = collect(&updated, &previous, &changed_revisions);
    assert!(!std::sync::Arc::ptr_eq(&initial[0].row, &fresh[0].row));
    assert!(std::sync::Arc::ptr_eq(&initial[1].row, &fresh[1].row));
    assert_eq!(fresh[0].row.price, updated[0].2[0].price);
}

/// Reusing entries must preserve the fresh row, footer totals and sort after control changes.
#[test]
fn shared_revision_scope_and_sort_match_a_full_rebuild() {
    let mut cores = fixture();
    let old = reference_collect(&cores);
    let previous = old
        .iter()
        .map(|entry| ((entry.core, entry.row.uid), entry))
        .collect();
    let old_revisions = cores.iter().map(|(core, _, _)| (*core, 0)).collect();
    let changed = cores[0].0;
    cores[0].2[0].price += 4.0;
    let revisions = cores
        .iter()
        .map(|(core, _, _)| (*core, u64::from(*core == changed)))
        .collect();
    let overlays = HashMap::new();
    let default_view = OrdersViewState {
        kind: super::OrderKind::All,
        ..Default::default()
    };
    let (base, _, _, old_signature) =
        prepare_entries(old.clone(), &default_view, &overlays, &[], None);
    for (scope, view) in [
        (None, default_view),
        (Some(changed), default_view),
        (
            None,
            OrdersViewState {
                header_sort: Some((super::OrdCol::CurP, true)),
                ..default_view
            },
        ),
    ] {
        let keep = |core, _: &OrderRow| scope.is_none_or(|id| id == core);
        let mut full = reference_collect(&cores);
        full.retain(|entry| keep(entry.core, &entry.row));
        let fresh = prepare_entries(full, &view, &overlays, &[], None);
        let reused = collect_scoped_shared(
            cores
                .iter()
                .map(|(core, name, rows)| (*core, name.as_str(), rows.as_slice())),
            keep,
            &previous,
            &revisions,
            &old_revisions,
        );
        let actual = prepare_entries(reused, &view, &overlays, &base, Some(old_signature));
        assert_eq!((actual.1, actual.2), (fresh.1, fresh.2));
        let rows = |entries: Vec<OrderEntry>| {
            entries
                .into_iter()
                .map(|e| (e.core, e.row.uid, e.row.price, e.pnl, e.pnl_pct, e.pnl_tp))
                .collect::<Vec<_>>()
        };
        assert_eq!(rows(actual.0), rows(fresh.0));
    }
}

/// Equal active keys reuse the old permutation even when the source sequence is reversed.
#[test]
fn unchanged_sort_keys_reuse_the_previous_permutation() {
    let cores = fixture();
    let view = OrdersViewState {
        kind: super::OrderKind::All,
        header_sort: Some((super::OrdCol::Token, true)),
        ..Default::default()
    };
    let collect = |rows: &[(u64, String, Vec<OrderRow>)]| {
        collect_scoped(
            rows.iter()
                .map(|(core, name, rows)| (*core, name.as_str(), rows.as_slice())),
            |_, _| true,
        )
    };
    let first = prepare_entries(collect(&cores), &view, &HashMap::new(), &[], None);
    let reversed: Vec<_> = cores.iter().rev().cloned().collect();
    let second = prepare_entries(
        collect(&reversed),
        &view,
        &HashMap::new(),
        &first.0,
        Some(first.3),
    )
    .0;
    let ids = |entries: &[OrderEntry]| {
        entries
            .iter()
            .map(|entry| (entry.core, entry.row.uid))
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&second), ids(&first.0));
}

/// Counting before the last filter would include emulator rows in a real-only list and vice versa.
#[test]
fn dock_orders_footer_counts_only_filtered_rows() {
    use super::OrderKind;
    let cores = fixture();
    for (kind, expected) in [
        (OrderKind::Real, (4, 0)),
        (OrderKind::Emu, (0, 3)),
        (OrderKind::All, (4, 3)),
    ] {
        let view = OrdersViewState {
            kind,
            ..Default::default()
        };
        let mut entries = reference_collect(&cores[..1]);
        entries.truncate(7);
        let (shown, real, emu, _) = prepare_entries(entries, &view, &HashMap::new(), &[], None);
        assert_eq!((real, emu), expected);
        assert_eq!(real + emu, shown.len());
    }
}

/// A kind-sized cap cuts Auto/Manual even when the Auto dock has spare room.
#[gpui::test]
fn dock_orders_origin_shows_both_sources(cx: &mut gpui::TestAppContext) {
    use gpui::{InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _, px};
    use rust_i18n::t;
    crate::controls::trigger_fit::probe::at_width(
        cx,
        2131.0,
        |_, app| {
            gpui::div()
                .flex()
                .w(px(2131.0))
                .debug_selector(|| "filters".into())
                .child(
                    gpui::div()
                        .flex_none()
                        .debug_selector(|| "origin".into())
                        .child(super::controls::origin_trigger(
                            t!("orders.origin.both"),
                            app,
                        )),
                )
                .into_any_element()
        },
        |frame| {
            frame.assert_holds("origin", &t!("orders.origin.both"));
            frame.assert_inside("origin", "filters");
        },
    );
}

/// Two live Orders copies share a GPUI element tree.
struct OrderPair([gpui::Entity<super::OrdersPanel>; 2]);

impl gpui::Render for OrderPair {
    /// Each half has enough height for the real toolbar and rows.
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement, Styled};
        moon_ui::v_flex().size_full().children(
            self.0
                .iter()
                .map(|view| gpui::div().flex_1().min_h(gpui::px(0.)).child(view.clone())),
        )
    }
}

/// Intersect the portable core with the AUTO rail before counting either kind of order.
#[test]
fn two_blocks_keep_disjoint_rows_and_footer_counts() {
    use super::{BlockCx, OrdersPanel};
    use crate::test_support::fixtures;
    use gpui::{AppContext, px, size};
    use moon_core::config::WorkspaceMode;
    use moon_core::config::presets::sections::blocks::BlockEntry;
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::two_blocks_keep_disjoint_rows_and_footer_counts"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("en");
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend_with_cores(2, cx));
                let group = backend.update(&mut app, |b, _| {
                    *b.session.store_mut() = fixtures::core_store(2, 0, 7, 0, 0);
                    let group = b.config.servers[0].group.clone();
                    // Production registers the opening window before constructing its first panel.
                    b.opening_group_windows.insert(group.clone());
                    b.layout
                        .workspace_mode_by_group
                        .insert(group.clone(), WorkspaceMode::AutoTrading);
                    assert_eq!(b.group_workspace_scope(&group).ids().len(), 2);
                    for (name, id) in [("Orders", 1), ("Orders~ab12", 2), ("Orders~lost", 77)] {
                        let entry: BlockEntry = serde_json::from_value(serde_json::json!({
                            "settings":{"kind":"table","cores":{"uids":[id]},"real":"real"}
                        }))
                        .expect("table block");
                        b.presets
                            .live_auto
                            .blocks
                            .entries
                            .insert(name.into(), entry);
                    }
                    group
                });
                let window = app.open_window(size(px(1000.), px(480.)), |window, cx| {
                    let info = moon_ui::PanelInfo::panel(serde_json::json!({"group":group}));
                    let mut build = |name: &str, cx: &mut gpui::App| {
                        cx.new(|cx| {
                            let block = BlockCx {
                                preview: None,
                                group: group.clone(),
                                name: name.into(),
                            };
                            OrdersPanel::for_block(backend.clone(), block, &info, window, cx)
                        })
                    };
                    let a = build("Orders", cx);
                    let b = build("Orders~ab12", cx);
                    let lost = build("Orders~lost", cx);
                    let rows = |p: &OrdersPanel| {
                        p.cached_entries.iter().map(|e| e.core).collect::<Vec<_>>()
                    };
                    assert_eq!(rows(a.read(cx)), [1, 1]);
                    assert_eq!(a.read(cx).count_real, 2);
                    assert_eq!(rows(b.read(cx)), [2]);
                    assert_eq!(b.read(cx).count_real, 1);
                    let reason = |p: &OrdersPanel, cx: &gpui::App| {
                        let backend = backend.read(cx);
                        p.block.missing(backend, &p.effective_scope(backend))
                    };
                    assert_eq!(reason(lost.read(cx), cx).as_deref(), Some("— No core"));
                    backend.update(cx, |b, _| {
                        b.layout
                            .auto_workspace_core_by_group
                            .insert(group.clone(), 1);
                    });
                    for panel in [&a, &b] {
                        panel.update(cx, |p, cx| p.rebuild_cache(backend.read(cx)));
                    }
                    assert_eq!(rows(a.read(cx)), [1, 1]);
                    assert!(rows(b.read(cx)).is_empty());
                    assert_eq!(
                        reason(b.read(cx), cx).as_deref(),
                        Some("— Core outside selection")
                    );
                    let source = backend.read(cx);
                    let second = b.read(cx);
                    assert_eq!(
                        second
                            .block
                            .header_scope(source, second.effective_scope(source))
                            .ids(),
                        &[1]
                    );
                    moon_ui::Root::new(cx.new(|_| OrderPair([a, b])), window, cx)
                });
                let mut view = gpui::VisualTestContext::from_window(window.into(), &app);
                for _ in 0..3 {
                    view.update(|window, cx| {
                        let _ = window.draw(cx);
                    });
                }
                let top = view.debug_bounds("orders-panel").expect("first panel");
                let bottom = view
                    .debug_bounds("orders-panel:Orders~ab12")
                    .expect("second panel");
                assert!(top.bottom() <= bottom.top() && bottom.bottom() <= gpui::px(480.));
            });
        },
    );
}

/// Walking a dock by kind instead of by bare name would capture the copy's order.
#[test]
fn shared_columns_skip_a_leading_copy() {
    use crate::persistence::dock_persist::StoredDock;
    use crate::shell::presets::sections::columns;
    use moon_ui::{PanelInfo, PanelState};
    let mut dock = StoredDock::default();
    let panel = |name, key: &str| {
        PanelState::new(name).info(PanelInfo::panel(serde_json::json!({"column_order":[key]})))
    };
    dock.dock.center = PanelState::new("Tabs")
        .info(PanelInfo::tabs(0))
        .child(panel("Orders~ab12", "size"))
        .child(panel("Orders", "side"));
    let saved = columns::saved(&Default::default(), "A", Some(&dock));
    assert_eq!(saved.orders.order, ["side"]);
}

/// An explicit All must outlive a restore over the dock's default Real.
#[test]
fn tablefix_all_orders_survives_reload() {
    use crate::panels::common::tests::{instance, with_panel};
    use gpui::AppContext as _;
    with_panel(
        concat!(module_path!(), "::tablefix_all_orders_survives_reload"),
        |t| {
            t.publish(
                "Orders",
                serde_json::json!({"settings":{"kind":"table","cores":"all"}}),
            );
            let panel = t.step(|b, w, cx| {
                let info = moon_ui::PanelInfo::panel(serde_json::json!({"kind":1}));
                let panel = cx.new(|cx| {
                    super::OrdersPanel::for_block(b.clone(), instance("Orders"), &info, w, cx)
                });
                super::OrdersPanel::mutate(&panel, cx, |view| view.kind = super::OrderKind::All);
                panel
            });
            panel.update(&mut t.app, |p, cx| {
                p.set_block(instance("Orders"), cx);
                assert!(p.view.kind == super::OrderKind::All);
            });
        },
    );
}

/// Check real orders figures under every translated caption and clip edge.
#[test]
fn tablefix_whole_footer() {
    use gpui::AppContext as _;
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::tablefix_whole_footer"),
        |t| {
            let panel = t.step(|b, w, cx| {
                cx.new(|cx| super::OrdersPanel::new(b.clone(), "UNIT_01".into(), w, cx))
            });

            t.check_figures(panel, None, 1);
        },
    );
}

/// Preserve exchange picks, independent display filters and the AUTO intersection in the menu.
#[test]
fn tablefix_orders_picker_and_recipients() {
    use crate::panels::common::tests::{instance, with_panel};
    use gpui::AppContext as _;
    with_panel(
        concat!(module_path!(), "::tablefix_orders_picker_and_recipients"),
        |t| {
            let panel = t.step(|b, w, cx| {
                cx.new(|cx| super::OrdersPanel::new(b.clone(), "UNIT_01".into(), w, cx))
            });
            let row = crate::test_support::fixtures::order_row(0, &[]);
            let recipients = |p: &super::OrdersPanel, cx: &gpui::App| {
                super::table::row_coin_menu(p, p.backend.read(cx), 1, &row).selected_cores
            };
            panel.update(&mut t.app, |p, cx| {
                p.toggle_core(Some(2), cx);
                assert_eq!(recipients(p, cx), [2]);
            });
            t.publish(
                "Orders",
                serde_json::json!({"settings":{"kind":"table","cores":"all"}}),
            );
            panel.update(&mut t.app, |p, cx| {
                p.toggle_exchange_cores(vec![1, 3], cx);
                p.set_block(instance("Orders"), cx);
                p.coin_query = "NO_MATCH".into();
                assert_eq!(recipients(p, cx), [1, 3]);
                p.toggle_core(Some(3), cx);
                assert_eq!(recipients(p, cx), [1]);
            });
            t.rail(2);
            t.publish(
                "Orders",
                serde_json::json!({"settings":{"kind":"table","cores":{"uids":[1]}}}),
            );
            panel.read_with(&t.app, |p, cx| assert!(recipients(p, cx).is_empty()));
            t.rail(1);
            panel.read_with(&t.app, |p, cx| assert_eq!(recipients(p, cx), [1]));
        },
    );
}

/// AUTO overview must name the one configured core even without a rail choice.
#[test]
fn tablefix_pinned_header_in_overview() {
    use crate::panels::common::tests::{instance, with_panel};
    with_panel(
        concat!(module_path!(), "::tablefix_pinned_header_in_overview"),
        |t| {
            t.rail(999);
            t.publish(
                "Orders",
                serde_json::json!({"settings":{"kind":"table","cores":{"uids":[1]}}}),
            );
            t.step(|b, _, cx| {
                let b = b.read(cx);
                let block = instance("Orders");
                let scope = block.scope(b, crate::workspace::RetainedCoreScope::All);
                assert_eq!(
                    block.header_scope(b, scope).label(),
                    crate::workspace::EffectiveScopeLabel::Core(1)
                );
            });
        },
    );
}

/// A retained copy must show the same columns that a restart would restore.
#[test]
fn table_copy_orders_visibility_follows_preset() {
    use crate::panels::common::tests::{instance, with_panel};
    use gpui::AppContext as _;
    with_panel(
        concat!(
            module_path!(),
            "::table_copy_orders_visibility_follows_preset"
        ),
        |t| {
            let panel = t.step(|b, w, cx| {
                let info = moon_ui::PanelInfo::panel(serde_json::json!({}));
                cx.new(|cx| {
                    super::OrdersPanel::for_block(b.clone(), instance("Orders~ab12"), &info, w, cx)
                })
            });
            t.publish_visibility();
            panel.read_with(&t.app, |p, cx| {
                assert_eq!(
                    p.view
                        .visible_columns()
                        .iter()
                        .map(|col| col.key())
                        .collect::<Vec<_>>(),
                    ["side"]
                );
                assert!(p.block.entry(p.backend.read(cx)).is_none());
            });
        },
    );
}

/// Recreate the copy from its own journal with an independent order on each core.
#[test]
fn table_copy_orders_ban_and_restarted_totals() {
    use crate::panels::common::tests::{instance, with_panel};
    use gpui::AppContext as _;
    use moon_core::config::presets::{LoadResult, PresetState};
    with_panel(
        concat!(
            module_path!(),
            "::table_copy_orders_ban_and_restarted_totals"
        ),
        |t| {
            let open = |t: &mut crate::panels::common::tests::PanelTest| {
                t.step(|b, w, cx| {
                    let info = moon_ui::PanelInfo::panel(serde_json::json!({"kind":1}));
                    cx.new(|cx| {
                        super::OrdersPanel::for_block(
                            b.clone(),
                            instance("Orders~ab12"),
                            &info,
                            w,
                            cx,
                        )
                    })
                })
            };
            t.backend.update(&mut t.app, |b, _| {
                *b.session.store_mut() = crate::test_support::fixtures::core_store(3, 0, 6, 0, 0);
            });
            let panel = open(t);
            panel.update(&mut t.app, |p, cx| {
                let recipients = |p: &super::OrdersPanel, cx: &gpui::App| {
                    let clicked = p
                        .cached_entries
                        .iter()
                        .find(|e| e.core == 1)
                        .expect("real order");
                    let menu = super::table::row_coin_menu(p, p.backend.read(cx), 1, &clicked.row);
                    assert!(!menu.coin.is_empty());
                    menu.selected_cores
                };
                p.toggle_core(Some(1), cx);
                assert_eq!(recipients(p, cx), [1]);
                p.toggle_core(None, cx);
                assert_eq!(recipients(p, cx), [1, 2, 3]);
                p.toggle_core(Some(1), cx);
                p.toggle_core(Some(3), cx);
            });
            drop(panel);
            for exchange in [false, true] {
                if exchange {
                    open(t).update(&mut t.app, |p, cx| {
                        p.toggle_core(None, cx);
                        p.toggle_exchange_cores(vec![1, 3], cx);
                    });
                }
                t.backend.update(&mut t.app, |b, _| {
                    assert!(b.presets.save());
                    let LoadResult::Loaded(saved) = PresetState::load() else {
                        panic!("journal missing")
                    };
                    b.presets = *saved;
                });
                open(t).read_with(&t.app, |p, _| {
                    let mut cores = p.cached_entries.iter().map(|e| e.core).collect::<Vec<_>>();
                    cores.sort_unstable();
                    assert_eq!(cores, [1, 3]);
                    assert_eq!(p.count_real, 2);
                    assert_eq!(p.sel_cores, [1, 3].into());
                });
            }
        },
    );
}

/// A hand-hidden column must disappear immediately in an untouched copy.
#[test]
fn table_regression_orders_menu() {
    use crate::panels::common::tests::{instance, with_panel};
    use gpui::{AppContext as _, IntoElement as _};
    with_panel(
        concat!(module_path!(), "::table_regression_orders_menu"),
        |t| {
            let (first, copy) = t.step(|b, w, cx| {
                let first =
                    cx.new(|cx| super::OrdersPanel::new(b.clone(), "UNIT_01".into(), w, cx));
                let copy = cx.new(|cx| {
                    super::OrdersPanel::for_block(
                        b.clone(),
                        instance("Orders~ab12"),
                        &moon_ui::PanelInfo::panel(serde_json::json!({})),
                        w,
                        cx,
                    )
                });
                (first, copy)
            });
            let trigger = first.clone();
            t.choose(
                move |app| trigger.update(app, |p, cx| p.columns_menu(cx).into_any_element()),
                "orders-columns:menu:item:1",
            );
            for panel in [first, copy] {
                panel.read_with(&t.app, |p, cx| {
                    assert!(!p.view.shows(OrdCol::Core));
                    assert!(p.view.shows(OrdCol::Side));
                    assert!(!p.block.owns_display());
                    assert!(p.block.entry(p.backend.read(cx)).is_none());
                });
            }
        },
    );
}

/// The first detached window inherits the dock mask. A saved window mask then takes precedence.
#[test]
fn table_regression_orders_detach() {
    use gpui::AppContext as _;
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::table_regression_orders_detach"),
        |t| {
            let first = t.step(|b, w, cx| {
                cx.new(|cx| super::OrdersPanel::new(b.clone(), "UNIT_01".into(), w, cx))
            });
            let hidden = OrdCol::Core.bit() | OrdCol::Side.bit();
            t.step(|_, _, cx| super::OrdersPanel::mutate(&first, cx, |v| v.columns &= !hidden));
            let expected = first.read_with(&t.app, |p, _| p.view.columns);
            for name in ["Orders", "Orders~ab12"] {
                let window = t.detached::<super::OrdersPanel>(name);
                window.read_with(&t.app, |p, _| {
                    assert_eq!(p.view.columns, expected, "{name}")
                });
            }
            let window = t.detached::<super::OrdersPanel>("Orders");
            t.step(|_, _, cx| super::OrdersPanel::mutate(&window, cx, |v| v.columns |= hidden));
            let reopened = t.detached::<super::OrdersPanel>("Orders");
            reopened.read_with(&t.app, |p, _| assert_eq!(p.view.columns, expected | hidden));
        },
    );
}
