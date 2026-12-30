//! Regression tests for detection presentation scoping.

pub(super) mod native;
mod placements;

use super::cards::{self, strategy_chip_text};
use super::crowd::crowd_chip_text;
use super::rules::{
    crowd_card_yields, detection_core_visible, detection_route_visible, empty_feed_text,
    should_select_detection_core,
};
use crate::workspace::scope_marker::ScopeMarker;
use moon_app::detects::detect_expired;
use moon_core::config::WorkspaceMode;
use rust_i18n::t;

/// Measure cold ring traversal and selection before the panel starts history requests.
#[test]
#[ignore = "bench: S-smooth"]
fn bench_s_detects_ingest_300() {
    use super::selection::{Incoming, select};
    use crate::test_support::{
        bench,
        fixtures::{EPOCH_MS, PanelFixture},
    };
    use moon_app::detects::{feed_admits, newest_per_market};

    let fixture = PanelFixture::new(20, 100, 0, 0, 300);
    let held = Default::default();
    bench::measure("detects_ingest_300_cold_ring_selection", 24, || {
        let mut incoming = Vec::new();
        for session in &fixture.sessions {
            let core = fixture.store.core(session.id).unwrap();
            let fresh = newest_per_market(core.detects.iter().map(|row| &**row), 0);
            for row in fresh.into_iter().rev() {
                let ttl_ms = feed_admits(row, false, 60, EPOCH_MS as f64 + 1000.0).unwrap();
                incoming.push(Incoming {
                    core: session.id,
                    name: &session.name,
                    color: [1, 2, 3],
                    row,
                    ttl_ms,
                });
            }
        }
        assert_eq!(incoming.len(), 300);
        let selected = select(&held, incoming, false);
        assert_eq!(selected.len(), 48);
        selected
    });
}

/// Headless grid of capped Detects cards with populated chart vectors and a fixture clock.
struct BenchDetectGrid {
    items: std::collections::VecDeque<super::DetectItem>,
    visible: Option<super::VisibleCards>,
    config: moon_core::config::AppConfig,
    now: std::rc::Rc<std::cell::Cell<f64>>,
    prune: bool,
}

impl gpui::Render for BenchDetectGrid {
    /// Paint production cards, optionally running the expiry pass the timer runs before drawing.
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement, Styled};
        let cfg = moon_core::config::DetectViewCfg::default();
        let p = moon_ui::MoonPalette::active(cx);
        let now = self.now.get();
        if self.prune {
            super::VisibleCards::prune(&mut self.visible, &mut self.items, now);
        }
        let indices =
            super::VisibleCards::get(&mut self.visible, &self.items, (1..=20).collect(), false);
        assert_eq!(indices.len(), 48);
        moon_ui::h_flex()
            .size_full()
            .flex_wrap()
            .gap_1p5()
            .content_start()
            .children(indices.iter().map(|&index| {
                let item = &self.items[index];
                let secs = ((item.ttl_ms - (now - item.born_ms)) / 1000.0)
                    .ceil()
                    .max(0.0) as u32;
                cards::card(
                    item,
                    secs,
                    &cfg,
                    self.config.chart_theme(),
                    &self.config.badges,
                    p,
                    p.is_light(),
                    cx,
                )
            }))
    }
}

/// A settings tutorial or a second gear would crowd the empty feed out of a side dock.
#[gpui::test]
fn dock_detects_empty_is_one_short_line(cx: &mut gpui::TestAppContext) {
    use gpui::{InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _, px};
    let message = || {
        let marker = ScopeMarker::new(Some(WorkspaceMode::AutoTrading), 1, 1);
        empty_feed_text(WorkspaceMode::AutoTrading, &marker, 0, 1)
    };
    crate::controls::trigger_fit::probe::every_locale(
        cx,
        move |_, app| {
            gpui::div()
                .w(px(290.0))
                .px_3()
                .font_family(crate::design::ui_font())
                .text_size(crate::design::t_body(app))
                .child(
                    gpui::div()
                        .debug_selector(|| "sentence".into())
                        .w_full()
                        .text_center()
                        .child(message()),
                )
                .into_any_element()
        },
        |frame| {
            let text = message();
            if frame.at.starts_with("ru ") {
                assert_eq!(text, "Детектов пока нет");
            }
            let width = frame.measure(|app| crate::design::ui_body_text_width(app, &text, 400.0));
            assert!(
                f32::from(frame.bounds("sentence").size.width) >= width,
                "{}",
                frame.at
            );
        },
    );
    let render = include_str!("mod.rs");
    assert!(!render.contains("empty_settings_hint") && !render.contains(".child(\"⚙\")"));
}

/// Run the capped headless draw, with the optional one-second expiry/countdown stimulus.
fn bench_detects_draw(name: &'static str, tick: bool) {
    use crate::test_support::{bench, fixtures};

    fixtures::on_visual_stack(move || {
        let mut app = fixtures::visual_app();
        let cfg = fixtures::app_config(20);
        let born = fixtures::EPOCH_MS as f64;
        let candles = fixtures::candles(super::DETECT_THUMB_BARS);
        let items = (0..super::FEED_SEATS)
            .map(|i| {
                let mut item = detect_item(
                    Some((i % 20 + 1) as u64),
                    &format!("XALPHA{i}USDT"),
                    born,
                    0,
                );
                item.snapshot.bars = candles
                    .iter()
                    .map(|bar| (bar.open, bar.high, bar.low, bar.close))
                    .collect();
                item.snapshot.line = candles.iter().map(|bar| bar.close).collect();
                item
            })
            .collect();
        let now = std::rc::Rc::new(std::cell::Cell::new(born));
        let clock = now.clone();
        let window = app.open_window(
            gpui::size(gpui::px(1280.0), gpui::px(900.0)),
            move |_, _| BenchDetectGrid {
                items,
                visible: None,
                config: cfg,
                now: clock,
                prune: tick,
            },
        );
        let mut visual = gpui::VisualTestContext::from_window(window.into(), &app);
        bench::measure(name, 24, || {
            if tick {
                now.set(now.get() + 1000.0);
            }
            visual.update(|window, cx| {
                window.refresh();
                let _ = window.draw(cx);
            });
        });
    });
}

/// Measure a warm repaint with 48 detection cards and chart vectors.
#[test]
#[ignore = "bench: S-smooth"]
fn bench_s_detects_draw_48() {
    bench_detects_draw("detects_draw_48_warm_card_grid", false);
}

/// Measure a one-second change of the countdown with all retained cards still visible.
#[test]
#[ignore = "bench: S-smooth"]
fn bench_s_detects_tick_1s() {
    bench_detects_draw("detects_tick_1s_expiry_and_countdown_draw", true);
}

/// An expired core card must release a retained crowd card, and changing scope does the same.
#[test]
fn visible_queue_reveals_crowd_in_reverse_order_after_scope_change_or_expiry() {
    use super::VisibleCards;
    use std::collections::VecDeque;

    let mut items = VecDeque::from([
        detect_item(None, "XALPHA", 30_000.0, 0),
        detect_item(Some(1), "XALPHA", 0.0, 0),
        detect_item(Some(2), "XBETA", 30_000.0, 0),
    ]);
    let mut cache = None;
    assert_eq!(
        VisibleCards::get(&mut cache, &items, vec![1, 2], true),
        [2, 1]
    );
    assert_eq!(VisibleCards::get(&mut cache, &items, vec![2], true), [2, 0]);
    assert_eq!(
        VisibleCards::get(&mut cache, &items, vec![1, 2], true),
        [2, 1]
    );
    assert!(VisibleCards::prune(&mut cache, &mut items, 61_000.0));
    let indices = VisibleCards::get(&mut cache, &items, vec![1, 2], true);
    assert_eq!(
        indices
            .iter()
            .map(|&i| items[i].market.as_str())
            .collect::<Vec<_>>(),
        ["XBETA", "XALPHA"]
    );
    assert!(items[indices[1]].crowd().is_some());
}

/// Build a synthetic card without an application or market-data connection.
pub(super) fn detect_item(
    core: Option<u64>,
    market: &str,
    born_ms: f64,
    generation: u64,
) -> super::DetectItem {
    super::DetectItem {
        origin: core.map_or(
            super::crowd::DetectOrigin::Crowd {
                profit: 1.0,
                trades: 1,
            },
            super::crowd::DetectOrigin::Core,
        ),
        core_name: "CORE_A".to_string(),
        market: market.to_string(),
        base: market.to_string(),
        identity: market.to_string(),
        color: [1, 2, 3],
        kind: 0,
        is_short: false,
        strat_name: "UNIT_01".to_string(),
        is_alert: false,
        add_to_chart: 0,
        born_ms,
        ttl_ms: 60_000.0,
        snapshot: Default::default(),
        snapshot_core: core,
        snapshot_pending: false,
        snapshot_generation: generation,
        snapshot_task: None,
    }
}

/// One already-qualified detection; production ingestion applies eligibility before selection.
pub(super) fn detect_row(index: usize, time_ms: f64) -> moon_core::feed::DetectRow {
    moon_core::feed::DetectRow {
        native: None,
        seq: index as u64,
        market: format!("XALPHA{index}"),
        time_ms,
        sound_alert: true,
        keep_alert_secs: 60,
        add_to_chart: 0,
        keep_in_chart_secs: 60,
        sound_name: None,
        is_alert: false,
        kind: 0,
        is_short: false,
        msg: String::new(),
        strat_name: "UNIT_01".to_string(),
    }
}

/// Time the old ingest's replace-in-place search at ten cores with 2000 live distinct markets.
/// This ignored probe keeps full scale because a quadratic replay is the regression it measures.
#[test]
#[ignore = "synthetic ten-core replay timing"]
fn detects_replay_scale_probe() {
    let start = std::time::Instant::now();
    let mut queue: Vec<(u64, usize, f64)> = Vec::new();
    for core in 0..10 {
        for market in 0..2000 {
            if let Some(item) = queue.iter_mut().find(|it| it.0 == core && it.1 == market) {
                item.2 = market as f64;
            } else {
                queue.push((core, market, market as f64));
            }
        }
    }
    queue.drain(..queue.len().saturating_sub(48));
    std::hint::black_box(&queue);
    eprintln!(
        "detects_replay old_selection_ms={:.6} snapshot_requests=20000 survivors={}",
        start.elapsed().as_secs_f64() * 1000.0,
        queue.len()
    );
    assert_eq!(queue.len(), 48);
}

/// Measure the frozen old row-copy/conversion/aggregation with 100000 retained trade prints.
#[test]
#[ignore = "synthetic retained-print snapshot timing"]
fn detects_snapshot_scale_probe() {
    use moon_core::feed::{Side, Tick};
    let rows: Vec<_> = (0..100_000)
        .map(|i| Tick {
            time_ms: i as f64 * 864.0,
            price: 100.0 + (i % 100) as f32 * 0.01,
            qty: 1.0,
            side: Side::Buy,
        })
        .collect();
    let start = std::time::Instant::now();
    for _ in 0..48 {
        let copied = rows.clone();
        let ticks = copied.clone();
        let mut candles = Vec::new();
        moon_core::market::candles::aggregate_trades(&ticks, 300_000, &mut candles);
        assert_eq!(candles.len(), 288);
        std::hint::black_box(candles);
    }
    eprintln!(
        "detects_snapshot old_48_cpu_ms={:.6} (excludes cache wait and provider locking)",
        start.elapsed().as_secs_f64() * 1000.0
    );
}

/// Body of `DetectsPanel::ingest`, the subject of the source-shape assertions below. Its closing
/// brace is the first at method indentation.
///
/// The feed's admission rule (`feed_admits` and the TTL and expiry it applies) lives in the
/// GUI-free `moon-app` crate so the station can share it; its source joins the ingest text in the
/// place `selection.rs` held it before the move.
fn ingest_body() -> String {
    let ingest = include_str!("mod.rs")
        .split("fn ingest(")
        .nth(1)
        .and_then(|tail| tail.split("\n    }").next())
        .expect("Detects ingest must exist");
    format!(
        "{ingest}\n{}\n{}\n{}",
        include_str!("../../../../moon-app/src/detects.rs"),
        include_str!("selection.rs"),
        include_str!("snapshots.rs")
    )
}

/// Narrowing either ingest or presentation to the selected Auto core would hide detects that
/// belong to the same group.
#[test]
fn selected_auto_rail_keeps_the_feed_group_wide() {
    use crate::workspace::{RetainedCoreScope, resolve_group_scope};
    use std::collections::VecDeque;

    let available = [11, 22];
    let items = VecDeque::from([
        detect_item(Some(11), "XALPHA", 100.0, 0),
        detect_item(Some(22), "XBETA", 200.0, 0),
        detect_item(Some(33), "XGAMMA", 300.0, 0),
    ]);
    let selected = resolve_group_scope(
        WorkspaceMode::AutoTrading,
        Some(11),
        &available,
        RetainedCoreScope::All,
    );
    assert_eq!(selected.ids(), [11]);
    let feed = resolve_group_scope(
        WorkspaceMode::AutoTrading,
        None,
        &available,
        RetainedCoreScope::All,
    );
    let mut cache = None;
    let shown = super::VisibleCards::get(&mut cache, &items, feed.ids().to_vec(), true);
    assert_eq!(shown, [1, 0], "show both available cores, newest first");

    let src = include_str!("mod.rs");
    let ingest = ingest_body();
    assert!(ingest.contains(".filter(|s| s.group == self.group)"));
    assert!(!ingest.contains("effective_workspace_scope"));

    let render = src
        .split("impl Render for DetectsPanel")
        .nth(1)
        .expect("Detects render must exist");
    assert!(render.contains("self.scope_facts("));
    let strip: String = render
        .split("strip::empty(")
        .nth(1)
        .expect("the strip must name why it is empty")
        .split_whitespace()
        .collect();
    assert!(strip.starts_with("empty_feed_text(mode,&marker,retained,available_cores)"));
    let facts = src
        .split("fn scope_facts(")
        .nth(1)
        .and_then(|rest| rest.split("fn ").next())
        .expect("the feed's scope must exist");
    assert!(facts.contains("b.group_workspace_scope(&self.group)"));
    assert!(render.contains("VisibleCards::get(") && render.contains("feed_cores,"));
    assert!(src.contains("detection_core_visible(item.core(), &cores)"));
}

/// The AddToChart setting gates BOTH ends. Ingestion skips a chart-routed row while the setting is
/// off, so a disabled feed pays for none of the snapshot work; presentation repeats the rule, so
/// switching the setting off clears cards taken in while it was on instead of leaving them for the
/// rest of their `KeepAlert`.
///
/// Mutation: drop either gate. Dropping the ingest one makes the setting cost a market snapshot per
/// chart detect even when nobody wants the cards; dropping the presentation one leaves stale cards
/// on screen for up to a minute after the operator turns the setting off.
#[test]
fn add_to_chart_cards_are_gated_at_ingest_and_at_presentation() {
    // An ordinary detect never depends on the setting; a chart-routed one always does.
    assert!(detection_route_visible(0, false));
    assert!(detection_route_visible(0, true));
    assert!(!detection_route_visible(3, false));
    assert!(detection_route_visible(3, true));

    // Both ingest gates, and the sound gate standing apart from the routing one, are pinned by
    // behaviour where the rule lives, in `moon_app::detects`:
    // `a_row_enters_the_feed_only_through_all_three_gates` and
    // `a_strategy_less_alert_lives_for_the_panel_duration`.
    let src = include_str!("mod.rs");

    let render = src
        .split("impl Render for DetectsPanel")
        .nth(1)
        .expect("Detects render must exist");
    assert!(render.contains("VisibleCards::get(") && render.contains("cfg.show_add_to_chart,"));
    assert!(src.contains("detection_route_visible(item.add_to_chart, show_routed)"));
}

/// The setting must work in BOTH directions. Ingestion drops chart-routed rows while it is off and
/// the cursor moves on regardless, so the pass that sees it come on replays each core's ring; the
/// signature carries the setting so every panel of the group takes that pass, not only the one
/// whose checkbox was clicked.
///
/// Mutation: delete the cursor reset, or seed the signature with `0`. Ticking the box would then
/// leave the feed unchanged until an unrelated detect happened to fire.
#[test]
fn turning_the_setting_on_replays_the_ring_for_every_panel_of_the_group() {
    let ingest = ingest_body();
    let reset = ingest
        .find("if show_add_to_chart {")
        .expect("the pass that sees the setting come on must be recognizable");
    let clear = ingest.find("self.last_seq.clear();").expect("ring replay");
    assert!(reset < clear, "the ring is replayed outside that pass");
    // Only the cursors are rewound. Dropping the retained cards too would destroy a long-lived one
    // whose row has already left its core's ring, and the replay could not rebuild it.
    assert!(
        !ingest.contains("self.items.clear();"),
        "the replay must not throw away cards it cannot rebuild"
    );
    // The falling edge drops what it hides, so invisible cards stop holding slots in the queue.
    assert!(ingest.contains("self.items.retain(|it| it.add_to_chart == 0);"));
    // A replay appends rows older than cards already held, so the queue is re-ordered by birth
    // before the trim; stable sorting keeps same-instant detects in ingest order.
    assert!(ingest.contains("if replayed {"));
    assert!(ingest.contains("slots.sort_by(replay_order)"));
    // Only the newest row per market survives collection: an older one would be overwritten in
    // place anyway, after paying for a market snapshot of its own.
    assert!(ingest.contains("if newest_of_market.insert(det.market.as_str()) {"));

    // Free function: its body ends at the first unindented brace. Scanning to end-of-file instead
    // would match the render gate and pass with no setting in the signature at all.
    let sig = include_str!("rules.rs")
        .split("fn detects_sig(")
        .nth(1)
        .and_then(|tail| tail.split("\n}").next())
        .expect("Detects signature must exist");
    assert!(sig.contains("shows_add_to_chart"));
    // The setting rides as its own value. Folded into the revision hash as `31 * flag + rev`, a
    // core advancing by exactly 31 in the same flush would cancel the flip out.
    assert!(sig.contains("(revs, b.detects_view.shows_add_to_chart(group))"));
}

/// A replayed ring must not pay for what it is about to throw away: a row already past its
/// `KeepAlert` is skipped BEFORE snapshot preparation, which reads the kline cache and a day of trades
/// per accepted row. Cursors are empty whenever a panel is built or the setting comes on, so the
/// whole per-core ring — thousands of rows — walks through this loop.
///
/// Mutation: move the check below the snapshot, or drop it. Opening the panel after hours of
/// uptime would then block the UI thread on one cache read per expired detect.
#[test]
fn expired_rows_are_dropped_before_paying_for_a_snapshot() {
    // One rule for the queue and for ingestion: a card is gone exactly when its KeepAlert is up.
    assert!(detect_expired(1_000.0, 0.0, 1_000.0));
    assert!(detect_expired(1_500.0, 0.0, 1_000.0));
    assert!(!detect_expired(999.0, 0.0, 1_000.0));
    // A core whose clock runs ahead of ours must not have its detects dropped on arrival.
    assert!(!detect_expired(0.0, 500.0, 1_000.0));

    let ingest = ingest_body();
    let expiry = ingest
        .find("detect_expired(now_ms, det.time_ms, ttl)")
        .expect("expired rows must be recognized");
    // A row already held at the same instant is a replay of a card that exists: it keeps the chart
    // frozen at detection time, and pays for no market read.
    let held = ingest
        .find("slot.born_ms == next.row.time_ms")
        .expect("a row already held must be recognized");
    let snapshot = ingest
        .find("prepare_detect_snapshot(")
        .expect("snapshot capture must remain");
    assert!(held < snapshot, "a replayed card is re-frozen and re-read");
    assert!(
        expiry < snapshot,
        "an expired row still pays for a snapshot"
    );
    // That a strategy-less alert lives for the panel duration rather than one second is pinned by
    // behaviour in `moon_app::detects` (`a_strategy_less_alert_lives_for_the_panel_duration`);
    // what is pinned here is that the ingest goes through that shared rule rather than its own.
    assert!(
        ingest.contains("feed_admits(det, show_add_to_chart, b.alert_duration_s(), now_ms)"),
        "the panel ingest must admit through `moon_app::detects::feed_admits`"
    );
}

/// Detect cards must validate Main/Compare authority before removing their retained card.
///
/// Mutation: move either `retain` call before its authorized request or queue the request before
/// switching the rail. A stale card would disappear or a valid cross-core click would do nothing.
#[test]
fn stale_detect_navigation_is_rejected_before_card_removal() {
    let source = include_str!("mod.rs");
    let prepare_body = source
        .split_once("fn prepare_card_navigation(")
        .and_then(|(_, tail)| tail.split_once("\n    }"))
        .expect("Detect rail preparation must exist")
        .0;
    assert!(prepare_body.contains("should_select_detection_core("));
    let membership = prepare_body
        .find("b.core_displayed_in_group(")
        .expect("preset membership must be checked before selection");
    let select = prepare_body
        .find("b.select_auto_workspace_core(group, Some(core), cx)")
        .expect("Detect navigation must use the rail's setter");
    assert!(membership < select);

    for (method, authority) in [
        ("fn open(&mut self", "open_on_main_if_authorized"),
        ("fn open_compare(&mut self", "open_compare_if_authorized"),
    ] {
        let body = source
            .split(method)
            .nth(1)
            .expect("Detect navigation method must exist");
        let prepare = body
            .find("Self::prepare_card_navigation(")
            .expect("Detect navigation must prepare the Auto selection");
        let guard = body.find(authority).expect("workspace guard must exist");
        let removal = body.find("self.items").expect("card removal must remain");
        assert!(
            prepare < guard && guard < removal,
            "{method} must prepare the rail, authorize the request, then remove the card"
        );
    }
}

/// Selecting any Auto card unconditionally would turn Overview into a single-core workspace.
/// Reusing the current core for a foreign card would leave the chart request unauthorized.
#[test]
fn detect_navigation_switches_only_an_explicit_different_auto_core() {
    use WorkspaceMode::{AutoTrading, Classic};

    assert!(should_select_detection_core(AutoTrading, Some(11), 22));
    assert!(!should_select_detection_core(AutoTrading, Some(11), 11));
    assert!(!should_select_detection_core(AutoTrading, None, 22));
    assert!(!should_select_detection_core(Classic, Some(11), 22));
}

/// The strategy chip names the firer, and an alert firing names ITSELF rather than leaving the
/// slot the user configured empty.
///
/// Mutation: make the empty arm return the alert label unconditionally. The third case reddens —
/// a detect whose card exists but whose strategy did not name it would then be mislabelled an
/// alert. `DetectRow.strat_name` already substitutes `strat <id>` for an unnamed strategy, so an
/// empty name reaching here means no strategy at all.
#[test]
fn strategy_chip_names_the_firer_or_the_alert() {
    let alert = "Алерт";
    assert_eq!(
        strategy_chip_text("EMA_scalp", false, alert),
        Some("EMA_scalp")
    );
    assert_eq!(strategy_chip_text("", true, alert), Some(alert));
    assert_eq!(strategy_chip_text("", false, alert), None);
    // A strategy named with blanks alone names nothing; an alert still says what it is.
    assert_eq!(strategy_chip_text("   ", false, alert), None);
    assert_eq!(strategy_chip_text("   ", true, alert), Some(alert));
    // Surrounding blanks never reach the card as leading indentation.
    assert_eq!(strategy_chip_text("  Waves  ", false, alert), Some("Waves"));
    // A named strategy is itself even on an alert firing: both can be true at once.
    assert_eq!(strategy_chip_text("Waves", true, alert), Some("Waves"));
}

/// Turning a card's chart off must hand its width to the text, and a lone edge must not reserve
/// space for a neighbour that is not there.
///
/// Mutation: subtract the chart zone unconditionally in `medium_col_name_w`. The first assertion
/// reddens — that is the version that cut names to a third of a card standing half empty.
#[test]
fn name_budget_follows_the_space_a_card_actually_has() {
    let mut cfg = moon_core::config::DetectSizeCfg {
        w: 210,
        chart: moon_core::config::DetectChart::Candles,
        ..Default::default()
    };
    let with_chart = cards::medium_col_name_w(&cfg);
    cfg.chart = moon_core::config::DetectChart::None;
    let without_chart = cards::medium_col_name_w(&cfg);
    assert!(
        without_chart > with_chart * 1.5,
        "a chart-less card must spend the freed zone on text: {without_chart} vs {with_chart}"
    );
    // Roughly five more characters at the caption step is what the chart costs the name.
    assert!(
        with_chart > 60.0,
        "a 210px card with a chart still owes the name a readable run, got {with_chart}"
    );

    // A cluster alone in its row keeps the whole width; one facing a neighbour splits it.
    assert_eq!(cards::side_name_w(100.0, false), 100.0);
    assert_eq!(cards::side_name_w(100.0, true), 50.0);
    // Never below the floor, however narrow the card is configured.
    assert!(cards::side_name_w(1.0, true) >= 24.0);
}

/// `detects/rules.rs:empty_feed_text` must check `available == 0` before `retained > 0`.
///
/// Mutation: swap the first two branches. A card retained across a disconnected core would claim a
/// preset hid it instead of explaining that no core in the group can currently detect.
#[test]
fn empty_feed_no_available_cores_outrank_retained_cards() {
    let _locale = crate::test_locale::force("en");
    let hidden_marker = ScopeMarker::new(Some(WorkspaceMode::Classic), 0, 3);

    assert_eq!(
        empty_feed_text(WorkspaceMode::Classic, &hidden_marker, 1, 0),
        t!("detects.empty_no_cores")
    );
}

/// `detects/rules.rs:empty_feed_text` must apply `scope_empty_text` only when cards are retained.
///
/// Mutation: wrap all branches in `scope_empty_text`. An empty feed that never received a detect
/// would incorrectly say that the preset hid every core instead of saying no detects have fired.
#[test]
fn empty_feed_all_hidden_preset_does_not_rewrite_an_unretained_feed() {
    let _locale = crate::test_locale::force("en");
    let hidden_marker = ScopeMarker::new(Some(WorkspaceMode::Classic), 0, 3);

    assert_eq!(
        empty_feed_text(WorkspaceMode::Classic, &hidden_marker, 0, 3),
        t!("detects.empty")
    );
}

/// Preserve the filtered sentence for partial Manual membership and the all-hidden reason in Auto.
///
/// Mutation: replace the retained branch with `detects.empty`. A retained detect hidden by only
/// part of the preset would lose the scope explanation. Reusing the branch in Auto would claim
/// its group-wide feed was hiding detections by scope.
#[test]
fn empty_feed_distinguishes_manual_filtering_from_auto_membership() {
    let _locale = crate::test_locale::force("en");
    let partial_marker = ScopeMarker::new(Some(WorkspaceMode::Classic), 1, 3);

    assert_eq!(
        empty_feed_text(WorkspaceMode::Classic, &partial_marker, 1, 3),
        t!("detects.empty_filtered")
    );
    let auto_partial = ScopeMarker::new(Some(WorkspaceMode::AutoTrading), 1, 3);
    let auto_hidden = ScopeMarker::new(Some(WorkspaceMode::AutoTrading), 0, 3);
    assert_eq!(
        empty_feed_text(WorkspaceMode::AutoTrading, &auto_partial, 1, 3),
        t!("detects.empty")
    );
    assert_eq!(
        empty_feed_text(WorkspaceMode::AutoTrading, &auto_hidden, 1, 3),
        t!("workspace.scope.all_hidden")
    );
    assert_eq!(
        empty_feed_text(WorkspaceMode::AutoTrading, &auto_hidden, 0, 3),
        t!("detects.empty")
    );
    assert_eq!(
        empty_feed_text(WorkspaceMode::AutoTrading, &auto_hidden, 1, 0),
        t!("detects.empty_no_cores")
    );
}

/// A crowd detection has no core, so no display preset can address it — and one that hid it would
/// send the reader widening a preset that does not mention the crowd at all.
///
/// Mutation: make the rule fall through to `visible.contains`. Every crowd card then disappears the
/// moment a group scopes itself to one core, with nothing on screen saying why.
#[test]
fn a_crowd_card_belongs_to_every_scope() {
    assert!(detection_core_visible(None, &[]));
    assert!(detection_core_visible(None, &[11, 22]));
    // And a core card is still judged by the scope it belongs to.
    assert!(!detection_core_visible(Some(11), &[22]));
}

/// The card states the two figures the rule was actually read against, in the crowd feature's own
/// money format: always two decimals, so the card and the table it came from say the same number
/// the same way.
#[test]
fn a_crowd_card_states_what_fired_it() {
    assert_eq!(crowd_chip_text(999.5, 42), "+999.50 · 42");
    // EXACT past a thousand, where the tables compact. A card is the evidence for a threshold, and
    // "+1.20K" beside a line drawn at 1200 prints a figure that does not clear the line it crossed.
    assert_eq!(crowd_chip_text(1234.5, 7), "+1234.50 · 7");
    assert_eq!(crowd_chip_text(1204.0, 3), "+1204.00 · 3");
    // The sign is written out: the same chip position on another card can hold a loss.
    assert_eq!(crowd_chip_text(0.0, 10), "+0.00 · 10");
}

/// A crowd card lives the window it was computed from, until somebody says otherwise.
///
/// Mutation: raise the default and the feed keeps pointing at a minute that has gone; drop it to
/// zero and the card is pruned on the pass that ingests it, so the rule appears to do nothing.
#[test]
fn a_crowd_card_lives_one_window_by_default() {
    let cards = crate::chart_tabs::crowd_cards(&moon_core::config::layout::WindowLayout::default());
    assert_eq!(cards.keep_ms(), moon_core::crowd::minute::WINDOW_MS as f64);
    // And the feed follows the market rather than holding the first five it ever saw.
    assert!(cards.evict);

    let born = 1_000_000.0;
    assert!(!detect_expired(
        born + cards.keep_ms() - 1.0,
        born,
        cards.keep_ms()
    ));
    assert!(detect_expired(
        born + cards.keep_ms(),
        born,
        cards.keep_ms()
    ));
}

/// A coin a core has already reported is not announced a second time by the crowd.
///
/// The two land together more often than not — the crowd is trading it because something is
/// happening there, which is also why a strategy fired — and the core's card is the one with a
/// strategy, an exchange and a chart of its own behind it.
///
/// Mutation: drop the yield and a busy coin takes three seats in a 48-card feed, one per core plus
/// the crowd's, all saying the same thing.
#[test]
fn the_crowd_yields_a_coin_a_core_already_reported() {
    // What the cards CARRY: `MarketLabel::identity`, which is the core's own canonic where the
    // catalog has one. Bybit's `1kBONKPERP` and Binance's spelling of it both resolve to the same
    // string here, which is the whole reason the comparison is made on this field and not on a
    // fold of the name.
    let cored: std::collections::HashSet<&str> = ["BONKPERP", "AAVE"].into_iter().collect();

    assert!(crowd_card_yields("BONKPERP", &cored));
    assert!(crowd_card_yields("AAVE", &cored));

    // A different coin is a different coin, however close it looks on screen.
    assert!(!crowd_card_yields("NIULAI", &cored));
    // `1000SATS` carries a thousand that is part of its real ticker, not a multiplier; nothing here
    // is allowed to fold it into `SATS`, and the catalog is what keeps them apart.
    assert!(!crowd_card_yields(
        "SATS",
        &["1000SATS"].into_iter().collect()
    ));
    // Nothing on screen, nothing to yield to.
    assert!(!crowd_card_yields(
        "AAVE",
        &std::collections::HashSet::new()
    ));
}

/// The identity a card carries is the CROSS-EXCHANGE one, and it is not the same question as
/// "does this core's own coin list name it".
///
/// Mutation: build the card's `identity` from `match_key` instead. Everything still compiles and
/// every same-named coin still de-duplicates — but the multiplier spellings the field exists for
/// stop matching, which is exactly the case that is invisible without a catalog in front of you.
#[test]
fn the_card_carries_the_cross_exchange_key_and_not_the_local_one() {
    let src = include_str!("mod.rs");
    assert!(
        src.contains("item.identity = label.identity();"),
        "a core card must freeze the catalog's cross-exchange identity"
    );
    assert!(
        src.contains(".map(|item| item.identity.as_str())")
            && src.contains("crowd_card_yields(&item.identity, &cored)"),
        "the duplicate rule must compare the identity the card froze"
    );
    let crowd = include_str!("crowd.rs");
    assert!(
        crowd.contains(
            ".market_label(hit.core, &hit.market)\n                            .identity()"
        ),
        "a crowd card must borrow its identity from the market it borrowed its chart from"
    );
}

/// A price move is drawn when there IS one, whoever the card came from.
///
/// The chart, the venue and the deltas come out of ONE snapshot of ONE market, so a card that draws
/// the picture and hides the numbers summarising it is inconsistent about a single set of facts.
/// The one pair that needs a gate is the deltas: `DetectSnapshot` returns them at `0.0` when the
/// market has no retained history, and `delta_chip` renders that as a measured `0.00%`.
///
/// Mutation: gate on the card's ORIGIN again and every crowd card loses its deltas even when the
/// market behind it supplied them; gate on the market NAME and a borrowed market with no history
/// prints a flat day it measured from nothing.
#[test]
fn a_price_move_is_drawn_only_when_there_is_one() {
    use moon_core::config::DetectField;

    for field in [DetectField::Delta24h, DetectField::Delta1h] {
        assert!(
            super::crowd::field_applies(field, true),
            "{field:?} was hidden with history behind it"
        );
        assert!(
            !super::crowd::field_applies(field, false),
            "{field:?} was drawn from nothing"
        );
    }
    // Everything else answers for its own absence and is never gated here — the exchange chip
    // returns None without a venue, the badge without a strategy kind.
    for field in [
        DetectField::Coin,
        DetectField::Time,
        DetectField::Badge,
        DetectField::Core,
        DetectField::Exchange,
        DetectField::ExchangeKind,
        DetectField::Strategy,
    ] {
        assert!(
            super::crowd::field_applies(field, false),
            "{field:?} was gated on price history"
        );
    }
}

/// `detects/crowd.rs:rail_color` must lift a core card's frozen colour through the shared
/// `core_color::readable` against the card's own ground, `p.shell_high`; otherwise a yellow that
/// reads on the dark card vanishes on the light one, or the rail and the arrival frame disagree on
/// the one rule that keeps them the same hue. A `DetectItem` cannot be built here without an
/// `App`, so this holds the source the way `ingest` is held above.
#[test]
fn rail_color_lifts_the_core_colour_against_the_card_ground() {
    let body = include_str!("crowd.rs")
        .split("fn rail_color(")
        .nth(1)
        .and_then(|tail| tail.split("\n}").next())
        .expect("rail_color must exist");

    assert!(body.contains("crate::core_color::readable("));
    assert!(body.contains("p.shell_high"));
    assert!(
        !body.contains("rgb_to_u32(it.color)"),
        "the frozen colour is painted unlifted"
    );
}

/// Reverting the slot field to a fixed 76-wide box, or the popup to a literal width, must fail:
/// every field name, every language, both font steps, shows whole and three large slots with
/// their toggles still fit the popup's grid card.
#[gpui::test]
fn slot_fields_show_their_whole_name_and_the_grid_fits_the_popup(cx: &mut gpui::TestAppContext) {
    use gpui::{InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _};
    use moon_core::config::DetectField;

    crate::controls::trigger_fit::probe::every_locale(
        cx,
        |_, cx| {
            let mut row = gpui::div().flex();
            for (ix, f) in DetectField::ALL.iter().enumerate() {
                let label = t!(super::popup::field_key(*f)).to_string();
                row = row.child(
                    gpui::div()
                        .flex_none()
                        .debug_selector(move || format!("slot-{ix}"))
                        .child(super::popup::slot_dropdown(
                            format!("probe-slot-{ix}").into(),
                            label,
                            cx,
                        )),
                );
            }
            row.into_any_element()
        },
        |frame| {
            let mut widest = 0.0f32;
            for (ix, f) in DetectField::ALL.iter().enumerate() {
                let label = t!(super::popup::field_key(*f)).to_string();
                let sel = format!("slot-{ix}");
                frame.assert_holds(&sel, &label);
                widest = widest.max(f32::from(frame.bounds(&sel).size.width));
            }
            let (popup, row) = frame.measure(|app| {
                let ui = |v: f32| crate::design::ui_value(app, v);
                let popup = ui(super::popup::popup_w(app) - crate::panels::POPUP_GROUP_INSET);
                // Three cells of field plus three 20-wide toggles with 2-pixel gaps, two 6-pixel
                // cell gaps, and the card's 12 + 8 padding.
                let row = 3.0 * (widest + ui(66.0)) + ui(12.0) + 12.0 + ui(8.0);
                (popup, row)
            });
            assert!(
                row <= popup + 0.5,
                "slot grid {row} overflows popup {popup}: {}",
                frame.at
            );
        },
    );
}

/// `v 24ч` and `v 1ч` fit the 76-wide closed slot whole at both font steps wherever the delta label
/// does, and are never wider than the delta label, so the two new choices never widen the slot grid.
///
/// Breakage: a long label (`Объём 24ч`) is cut to `Объё…` in the closed box, as `Монета` is.
#[gpui::test]
fn volume_labels_fit_the_76_wide_closed_slot(cx: &mut gpui::TestAppContext) {
    use gpui::{InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _};
    use moon_core::config::DetectField;

    const FIELDS: [DetectField; 2] = [DetectField::Vol24h, DetectField::Vol1h];
    crate::controls::trigger_fit::probe::every_locale(
        cx,
        |_, cx| {
            let w = super::popup::SLOT_FIELD_MIN_W;
            let mut row = gpui::div().flex();
            for (ix, f) in FIELDS.iter().enumerate() {
                let label = t!(super::popup::field_key(*f)).to_string();
                row = row.child(
                    gpui::div()
                        .flex_none()
                        .debug_selector(move || format!("vol-{ix}"))
                        .child(
                            moon_ui::MoonDropdown::new(format!("probe-vol-{ix}"))
                                .label(label)
                                .trigger_caret(true)
                                .trigger_variant(moon_ui::MoonButtonVariant::Soft)
                                .trigger_size(moon_ui::MoonButtonSize::density(cx))
                                .fit_trigger_width(w, w),
                        ),
                );
            }
            row.into_any_element()
        },
        |frame| {
            // Each volume label is never wider than its own locale's delta label, so the new
            // choices cannot widen the slot grid in any language.
            for (vol, delta) in [
                (DetectField::Vol24h, DetectField::Delta24h),
                (DetectField::Vol1h, DetectField::Delta1h),
            ] {
                let v = t!(super::popup::field_key(vol)).to_string();
                let d = t!(super::popup::field_key(delta)).to_string();
                let (vw, dw) = frame.measure(|app| {
                    let w = |s: &str| crate::design::ui_text_width(app, s, 14.0, 400.0, true);
                    (w(&v), w(&d))
                });
                assert!(vw <= dw + 0.5, "{v:?} wider than {d:?}: {}", frame.at);
            }
            // Where the delta label itself fits the 76-wide box (Russian, English and the other
            // `24h` locales), the volume label fits it whole too. Ukrainian and Turkish spell the
            // hour as a word (`Δ 24 год`, `Δ 24 sa`) and already widen the slot past 76.
            let words = frame.at.starts_with("uk") || frame.at.starts_with("tr");
            if !words {
                for (ix, f) in FIELDS.iter().enumerate() {
                    let label = t!(super::popup::field_key(*f)).to_string();
                    frame.assert_holds(&format!("vol-{ix}"), &label);
                }
            }
        },
    );
}

/// The card prints a volume in the same form as the Screener's volume columns, muted zero included.
///
/// Breakage: routing the card through the column form (`163.4 k`) or a local formatter makes the
/// card and the `Vol.` column disagree on the same figure.
#[test]
fn card_volume_uses_the_screener_form() {
    let body = include_str!("cards.rs")
        .split("fn volume_text(")
        .nth(1)
        .and_then(|tail| tail.split("\n}").next())
        .expect("volume_text must exist");
    let screener = include_str!("../../screener/table.rs")
        .split("let vol_cell = ")
        .nth(1)
        .and_then(|tail| tail.split("};").next())
        .expect("the Screener's vol_cell must exist");
    assert!(body.contains("short(v, Form::Label)"), "{body}");
    assert!(
        screener.contains("fmt::short(v, fmt::Form::Label)"),
        "{screener}"
    );
    assert!(body.contains("p.text_muted"), "zero is not the muted 0");
    assert!(
        !body.contains("pos_col") && !body.contains("neg_col"),
        "a volume is coloured like a delta"
    );
}

/// A tight price range still spans the drawable height: the line scales to what it observed.
#[test]
fn tight_range_line_fills_height() {
    let prices: Vec<f32> = (0..100).map(|k| 97_000.0 + (k % 7) as f32 * 0.5).collect();
    let h = 60.0;
    let pts = crate::panels::price_line::line_points(&prices, 240.0, h);
    let ys: Vec<f32> = pts.iter().map(|p| p.1).collect();
    let top = ys.iter().copied().fold(f32::INFINITY, f32::min);
    let bottom = ys.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let pad = h * 0.18;
    assert!((top - pad).abs() < 0.5, "top {top}");
    assert!((bottom - (h - pad)).abs() < 0.5, "bottom {bottom}");
}

/// Names only, with a crowd chip and enough other cores to require horizontal scrolling.
struct StripProbe(Option<String>);

impl gpui::Render for StripProbe {
    /// Build the same strip both ways: with detects, or with the reason there are none.
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        if let Some(reason) = &self.0 {
            return super::strip::empty(reason.clone(), cx);
        }
        let items = [
            detect_item(Some(1), "XALPHA", 10_000., 1),
            detect_item(None, "XBETA", 9_000., 2),
            detect_item(Some(2), "XGAMMA", 7_000., 3),
            detect_item(Some(3), "XDELTA", 5_000., 4),
            detect_item(Some(4), "XEPSILON", 4_000., 5),
        ]
        .into_iter()
        .collect();
        super::strip::render(&items, &[0, 1, 2, 3, 4], 10_500., cx, |_| |_, _, _| {})
    }
}

/// The strip names the panel's own reason for an empty feed and keeps every chip whole, on one
/// line. A reason longer than a narrow strip ends in an ellipsis at its edge.
#[gpui::test]
fn detects_strip_empty_and_overflow(cx: &mut gpui::TestAppContext) {
    use gpui::{px, size};
    use moon_core::config::UiThemeMode;
    crate::test_locale::warm();
    for mode in [
        UiThemeMode::Light,
        UiThemeMode::Dark,
        UiThemeMode::Graphite,
        UiThemeMode::Obsidian,
        UiThemeMode::LightExperimental,
        UiThemeMode::DarkExperimental,
    ] {
        cx.update(|app| {
            moon_ui::MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(mode, 1.0),
                app,
            )
        });
        for language in moon_core::config::Language::ALL {
            let _locale = crate::test_locale::force(language.code());
            let hidden = ScopeMarker::new(Some(WorkspaceMode::Classic), 1, 3);
            let reasons = [(0, 3), (1, 3), (0, 0)].map(|(retained, available)| {
                empty_feed_text(WorkspaceMode::Classic, &hidden, retained, available)
            });
            for (reason, key) in reasons.iter().zip([
                "detects.empty",
                "detects.empty_filtered",
                "detects.empty_no_cores",
            ]) {
                assert_eq!(*reason, t!(key));
            }
            for reason in reasons.map(Some).into_iter().chain([None]) {
                let shown = reason.clone();
                let window = cx.open_window(size(px(300.), px(90.)), move |_, _| StripProbe(shown));
                let mut view = gpui::VisualTestContext::from_window(window.into(), cx);
                view.update(|window, app| {
                    let _ = window.draw(app);
                });
                let strip = view.debug_bounds("detects-strip").expect("strip");
                assert_eq!(strip.size.height, px(26.));
                if let Some(reason) = reason {
                    let text = view.debug_bounds("detects-strip-empty").expect("empty");
                    let sentence = view
                        .update(|_, app| crate::design::ui_body_text_width(app, &reason, 400.0));
                    // The strip leaves 8 px on each side.
                    let width = f32::from(text.size.width);
                    assert!(
                        (width - sentence.min(284.)).abs() <= 2.0,
                        "{width} for «{reason}» in {}",
                        language.code()
                    );
                    assert!(text.bottom() <= strip.bottom() && text.right() <= strip.right());
                    assert!(view.debug_bounds("strip-row").is_none());
                    continue;
                }
                assert!(view.debug_bounds("detects-strip-empty").is_none());
                let row = view.debug_bounds("strip-row").expect("row");
                let first = view.debug_bounds("strip-chip-0").expect("first");
                let crowd = view.debug_bounds("strip-chip-1").expect("crowd");
                assert!(first.right() <= crowd.origin.x && first.origin.x >= row.origin.x);
                assert!(first.bottom() <= strip.bottom() && crowd.bottom() <= strip.bottom());
                assert!(first.origin.y < crowd.bottom() && crowd.origin.y < first.bottom());
                view.update(|_, app| {
                    let width = crate::design::mono_body_text_width(app, "XALPHA", 700.);
                    assert!(width <= f32::from(first.size.width));
                });
                let last = view.debug_bounds("strip-chip-4").expect("overflow chip");
                assert!(last.right() > row.right());
                view.simulate_event(gpui::ScrollWheelEvent {
                    position: row.center(),
                    delta: gpui::ScrollDelta::Pixels(gpui::point(px(-10000.), px(0.))),
                    ..Default::default()
                });
                view.update(|window, app| {
                    let _ = window.draw(app);
                });
                let seen = view.debug_bounds("strip-chip-4").expect("scrolled chip");
                assert!(seen.origin.x < last.origin.x && seen.right() <= row.right());
                assert_eq!(seen.size.width, last.size.width);
                assert_eq!(seen.origin.y, first.origin.y);
            }
        }
    }
}

/// Editing an inherited choice in a second tab must not publish it to the whole group.
#[test]
fn tablefix_first_edit_is_local() {
    use crate::panels::common::tests::{instance, with_panel};
    use gpui::AppContext as _;
    with_panel(
        concat!(module_path!(), "::tablefix_first_edit_is_local"),
        |t| {
            t.step(|b, w, cx| {
                let panel = cx.new(|cx| {
                    super::DetectsPanel::new(b.clone(), "UNIT_01".into(), w.window_handle(), cx)
                });
                panel.update(cx, |p, cx| {
                    p.set_block(instance("Detects~ab12"), cx);
                    p.write_view(cx, |cfg| cfg.show_add_to_chart = true);
                });
                let b = b.read(cx);
                assert!(!b.detects_view.shows_add_to_chart("UNIT_01"));
                assert!(
                    b.block("UNIT_01", "Detects~ab12")
                        .and_then(|e| e.settings.as_ref())
                        .is_some()
                );
            });
        },
    );
}

/// Every copy ingests the same ring. Dispatching a sound or opening a market here
/// would multiply the feed-wide action by the number of copies.
#[test]
fn card_ingest_cannot_dispatch_feed_actions() {
    let source = include_str!("mod.rs");
    let ingest = source
        .split_once("fn ingest(")
        .expect("card ingest")
        .1
        .split_once("\n    }")
        .expect("end of ingest")
        .0;
    assert!(ingest.contains("b: &Backend"));
    for action in [
        "play_detect_sounds(",
        "open_on_main",
        "open_main_request",
        "add_to_chart(",
    ] {
        assert!(
            !ingest.contains(action),
            "display-only ingest called {action}"
        );
    }
}

/// A replay preference belongs to the edited copy and must not reach the other feed.
#[test]
fn card_view_write_stays_in_its_entry() {
    use crate::test_support::fixtures;
    use gpui::{AppContext, px, size};
    use moon_core::config::presets::sections::blocks::BlockEntry;
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::card_view_write_stays_in_its_entry"),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend(Vec::new(), cx));
                backend.update(&mut app, |backend, _| {
                    backend.presets_writable = true;
                    backend
                        .presets
                        .group_mut("A")
                        .live_manual
                        .blocks
                        .entries
                        .insert(
                            "Detects~ab12".into(),
                            BlockEntry {
                                header: Some(true),
                                ..Default::default()
                            },
                        );
                });
                app.open_window(size(px(520.), px(240.)), |window, cx| {
                    let panel = cx.new(|cx| {
                        super::DetectsPanel::new(
                            backend.clone(),
                            "A".into(),
                            window.window_handle(),
                            cx,
                        )
                    });
                    panel.update(cx, |panel, cx| {
                        panel.set_block(
                            super::BlockCx {
                                preview: None,
                                group: "A".into(),
                                name: "Detects~ab12".into(),
                            },
                            cx,
                        );
                        panel.write_view(cx, |cfg| cfg.show_add_to_chart = true);
                        assert!(panel.view_cfg(cx).show_add_to_chart);
                    });
                    assert!(!backend.read(cx).detects_view.shows_add_to_chart("A"));
                    moon_ui::Root::new(panel, window, cx)
                });
            });
        },
    );
}

/// The strip lists the admitted detects newest-born first; equal births keep feed order.
#[test]
fn strip_orders_by_birth_newest_left() {
    let items: std::collections::VecDeque<_> = [
        detect_item(Some(1), "XALPHAUSDT", 1_000.0, 1),
        detect_item(Some(1), "XBETAUSDT", 3_000.0, 2),
        detect_item(Some(2), "XGAMMAUSDT", 2_000.0, 3),
        detect_item(Some(2), "XDELTAUSDT", 2_000.0, 4),
    ]
    .into_iter()
    .collect();
    assert_eq!(super::strip::order(&items, &[0, 1, 2, 3]), [1, 2, 3, 0]);
    // Only what the feed admitted is listed.
    assert_eq!(super::strip::order(&items, &[0, 2]), [2, 0]);
}

/// A crowd detect has no server: its mark is the theme accent, a core detect's is its server
/// colour, exactly as the cards paint them.
#[test]
fn strip_marks_crowd_with_accent() {
    let p = moon_ui::MoonPalette::default();
    let crowd = detect_item(None, "XALPHA", 0.0, 1);
    assert_eq!(super::crowd::rail_color(&crowd, p), p.accent);
    assert_eq!(
        super::strip::click(&crowd),
        super::strip::StripClick::Crowd("XALPHA".into())
    );
    let core = detect_item(Some(7), "XALPHAUSDT", 0.0, 2);
    assert_ne!(super::crowd::rail_color(&core, p), p.accent);
}

/// A click on a foreign core's detect opens that core's market, and in Auto the navigation
/// selects that core first (the card's own path, `prepare_card_navigation`).
#[test]
fn strip_click_on_foreign_core_selects_core_then_opens() {
    let it = detect_item(Some(22), "XALPHAUSDT", 0.0, 1);
    assert_eq!(
        super::strip::click(&it),
        super::strip::StripClick::Core(22, "XALPHAUSDT".into())
    );
    assert!(should_select_detection_core(
        WorkspaceMode::AutoTrading,
        Some(11),
        22
    ));
}

/// A detect is highlighted for two seconds and then not, with no event needed: the panel's
/// one-second prune timer repaints while the queue holds anything, and freshness is read from the
/// clock at that render.
#[test]
fn strip_highlight_expires_without_event() {
    assert!(super::strip::is_fresh(10_000.0, 10_000.0));
    assert!(super::strip::is_fresh(10_000.0, 11_999.0));
    assert!(!super::strip::is_fresh(10_000.0, 12_000.0));
    let src = include_str!("mod.rs");
    assert!(
        src.contains("if self.prune_timer_armed || self.items.is_empty()"),
        "the prune timer must keep running while the strip holds detects"
    );
}

/// The strip's texts are one line in every language and both themes: the empty sentence and the
/// crowd suffix are localized and never wrap (`whitespace_nowrap` in `strip.rs`); a long feed
/// scrolls sideways rather than wrapping.
#[gpui::test]
fn strip_one_line_states_light_and_dark(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    let src = include_str!("strip.rs");
    assert!(src.contains(".overflow_x_scroll()"));
    assert!(src.matches(".whitespace_nowrap()").count() >= 3);
    for mode in [
        moon_core::config::UiThemeMode::Light,
        moon_core::config::UiThemeMode::Dark,
    ] {
        cx.update(|app| {
            moon_ui::MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(mode, 1.0),
                app,
            )
        });
        for language in moon_core::config::Language::ALL {
            let _locale = crate::test_locale::force(language.code());
            for key in ["detects.empty", "dock.detects_strip.crowd"] {
                let text = t!(key).to_string();
                assert!(
                    text != key && !text.is_empty(),
                    "{key} missing in {}",
                    language.code()
                );
                assert!(!text.contains('\n'));
            }
        }
    }
}
