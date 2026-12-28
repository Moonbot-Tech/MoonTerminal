//! Isolated full-window reference for the cost of drawing an unedited preset.

use std::sync::atomic::Ordering;

use gpui::{AppContext, VisualTestContext, px, size};
use moon_core::config::WorkspaceMode;
use moon_core::config::presets::{PresetId, PresetMode};
use moon_core::feed::{Level, OrderBook};

use crate::diag;
use crate::persistence::dock_persist;
use crate::shell::Shell;
use crate::test_support::{bench::measure, fixtures};

const GROUP: &str = "UNIT_01";
const MARKET: &str = "XALPHAUSDT";
const FRAMES: u32 = 300;

/// The standard fixture launcher drops ignored tests and captures stdout. Forward the two
/// timing rows from an isolated child so the data root never leaks into another test.
#[test]
#[ignore = "draws 300 frames twice on a synthetic backend"]
fn bench_unedited_window() {
    const TEST: &str = concat!(module_path!(), "::bench_unedited_window");
    const ROOT: &str = "MOON_TEST_DATA_ROOT";
    if std::env::var_os(ROOT).is_some() {
        fixtures::in_own_data_dir(TEST, || fixtures::on_visual_stack(draw_window));
        return;
    }
    let test = TEST.split_once("::").expect("test name").1;
    let root = std::env::temp_dir().join(format!("moon-preset-bench-{}", std::process::id()));
    std::fs::create_dir(&root).expect("private profile");
    let result = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([test, "--exact", "--ignored", "--nocapture"])
        .env(ROOT, &root)
        .output();
    std::fs::remove_dir_all(&root).expect("remove private profile");
    let output = result.expect("benchmark child");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    for line in stdout.lines().filter(|line| line.starts_with("BENCH")) {
        println!("{line}");
    }
}

/// Draw the real header, trading row, chart, books and Orders without a feed or a GPU.
fn draw_window() {
    let _locale = crate::test_locale::force("en");
    let mut app = fixtures::visual_app();
    app.update(moon_ui::init);
    let backend = app.update(|cx| fixtures::backend_with_cores(2, cx));
    backend.update(&mut app, |b, _| {
        b.layout
            .workspace_mode_by_group
            .insert(GROUP.into(), WorkspaceMode::Classic);
        b.presets.group_mut(GROUP);
        b.presets_writable = true;
        *b.session.store_mut() = fixtures::core_store(2, 1, 4, 2, 0);
    });
    app.update(|cx| dock_persist::register_panels(cx, backend.clone(), 0.));
    let mut shell = None;
    let window = app.open_window(size(px(1600.), px(900.)), |window, cx| {
        let view = cx.new(|cx| {
            Shell::new(
                backend.clone(),
                GROUP.into(),
                Some((1, MARKET.into())),
                0.,
                Default::default(),
                window,
                cx,
            )
        });
        shell = Some(view.clone());
        moon_ui::Root::new(view, window, cx)
    });
    let shell = shell.expect("group window");
    let mut visual = VisualTestContext::from_window(window.into(), &app);
    let (source, revision) = backend.update(&mut app, |b, _| {
        b.group_windows.insert(GROUP.into(), window);
        (b.session.market_source(), b.market_data_revision())
    });
    visual.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            assert!(shell.switch_preset(
                PresetMode::Manual,
                &PresetId::builtin("scalping"),
                window,
                cx,
            ));
        });
    });
    visual.run_until_parked();
    visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear();
    });
    visual.run_until_parked();
    app.update(|cx| {
        let names = shell
            .read(cx)
            .dock
            .read(cx)
            .topology_by_name(cx)
            .panel_names();
        for name in ["ChartTabs", "Orders", "ExchangeBooks"] {
            assert!(names.iter().any(|n| n == name), "{name}");
        }
        assert_eq!(
            backend.read(cx).main_chart_target_ref(GROUP),
            Some((1, MARKET))
        );
    });

    source.set_provider_map(&[(1, 1)].into());
    let store = source.store();
    let mut book = OrderBook {
        bids: vec![Level {
            price: 99.,
            qty: 1.,
        }],
        asks: vec![Level {
            price: 101.,
            qty: 1.,
        }],
    };
    {
        let mut data = store.write().expect("market store");
        data.reset(1, MARKET);
        data.apply_book(1, MARKET, &book);
    }
    let mut draw = || {
        visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear();
        });
    };
    diag::force_enable();
    measure("preset_unedited_window", FRAMES, &mut draw);

    let mut changes = 0;
    let mut before = (0, 0);
    let renders = || {
        (
            diag::SHELL_RENDER.load(Ordering::Relaxed),
            diag::CHART_TABS_RENDER.load(Ordering::Relaxed),
        )
    };
    measure("preset_unedited_bid_change", FRAMES, || {
        if changes == 2 {
            // The first two calls are measure's untimed warm-ups.
            before = renders();
        }
        changes += 1;
        book.bids[0].price = 99. + (changes % 2) as f32 * 0.5;
        store
            .write()
            .expect("market store")
            .apply_book(1, MARKET, &book);
        revision.update(&mut app, |_, cx| cx.notify());
        draw();
    });
    let (routed, _) = source.orderbook_top(1, MARKET, 1).expect("routed book");
    assert_eq!(routed.bids[0].price, book.bids[0].price);
    assert_eq!(changes, FRAMES + 2, "unexpected warm-up count");
    let after = renders();
    println!(
        "BENCH_RENDERS per_bid_change shell={} chart_tabs={}",
        (after.0 - before.0) as f64 / f64::from(FRAMES),
        (after.1 - before.1) as f64 / f64::from(FRAMES),
    );
}
