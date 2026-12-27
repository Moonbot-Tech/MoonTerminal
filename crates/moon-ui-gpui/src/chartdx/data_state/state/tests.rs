//! What wakes a chart that receives no orders and no ticks.

use moon_core::config::{ChartLabelField, ChartLabelRow, ChartLabelsCfg, LabelAlign, LabelZone};

/// A session of one core with a blank key, which reaches no network.
fn quiet_session(config: &moon_core::config::AppConfig) -> moon_core::session::SessionManager {
    moon_core::session::SessionManager::start(config, 0.0, None, None)
}

/// The captions drawn in the first pane.
fn captions(engine: &crate::chartdx::ChartEngine) -> Vec<String> {
    let data = engine.data.borrow();
    let render = data.render.borrow();
    render.panes[0]
        .labels
        .texts
        .iter()
        .map(|caption| caption.text.clone())
        .collect()
}

/// A core rename and a language switch reach the corner captions of a chart nothing else moves,
/// and the chart stays asleep when neither happened.
///
/// The session opens files in the data folder, whose override is one per process, so the body
/// runs in a child of its own.
#[test]
fn a_quiet_chart_follows_the_core_name_and_the_language() {
    const ROOT: &str = "MOON_QUIET_CAPTION_ROOT";
    let Some(root) = std::env::var_os(ROOT) else {
        let root = std::env::temp_dir().join(format!("moon-quiet-caption-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "chartdx::data_state::state::tests::a_quiet_chart_follows_the_core_name_and_the_language",
                "--nocapture",
            ])
            .env(ROOT, &root)
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(root);
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    };
    assert!(moon_core::config::paths::set_data_dir_override(root.into()));
    crate::test_support::fixtures::on_visual_stack(|| {
        let _locale = crate::test_locale::force("en");
        let mut config = crate::test_support::fixtures::app_config(1);
        let mut session = quiet_session(&config);
        let core = config.servers[0].id;

        let mut row = ChartLabelRow::new(LabelZone::ChartTop, LabelAlign::Left);
        row.preset = Some(moon_core::config::LabelPreset::Scale);
        row.show_name = true;
        row.push_part(ChartLabelField::Core);
        let mut labels = ChartLabelsCfg::empty();
        labels.rows[0] = row;

        let mut engine = crate::chartdx::ChartEngine::new(0.0, Default::default());
        engine.open(core, "XALPHAUSDT");
        engine.set_scene_visible(true);
        engine.set_chart_labels(std::rc::Rc::new(labels));
        engine.sync_orders_if_visible(&session, false);
        let opened = captions(&engine);
        assert_eq!(opened.len(), 2, "{opened:?}");
        assert_eq!(opened[1], "CORE_A");
        let asleep = engine.notify_signature(&session);
        assert!(!engine.sync_orders_if_visible(&session, false));

        config.servers[0].name = "UNIT_01".into();
        session.reconcile(&config, None);
        assert_ne!(engine.notify_signature(&session), asleep);
        assert!(engine.sync_orders_if_visible(&session, false));
        assert_eq!(captions(&engine)[1], "UNIT_01");
        assert!(!engine.sync_orders_if_visible(&session, false));

        rust_i18n::set_locale("ru");
        assert!(engine.sync_orders_if_visible(&session, false));
        let switched = captions(&engine);
        assert_ne!(switched[0], opened[0], "the module's name is translated");
        assert_eq!(switched[1], "UNIT_01");
    });
}

#[test]
fn offline_figures_and_archived_lines() {
    use crate::test_support::fixtures;
    use moon_core::figures::{Figure, FigureKind, FigureStore, tools::HLine};
    use moon_core::session::order_lines::{ArchivedOrdersInput, OrderLineStore, ReportExit};
    use std::rc::Rc;

    fixtures::in_own_data_dir(
        concat!(module_path!(), "::offline_figures_and_archived_lines"),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("en");
                let session = quiet_session(&fixtures::app_config(0));
                let mut engine = crate::chartdx::ChartEngine::new(0.0, Default::default());
                let render = engine.data.borrow().render.clone();
                let market = "XALPHAUSDT";
                engine.open(7, market);
                engine.set_scene_visible(true);
                let mut drawings = FigureStore::default();
                let line = FigureKind::HLine(HLine { price: 42.0 });
                drawings.add(7, market, Figure::new(line, Default::default(), 1.0));
                engine.set_figures_store(Rc::new(drawings.into()));
                assert!(engine.sync_orders_if_visible(&session, false));
                assert_eq!(render.borrow().panes[0].ud_scratch.hlines.len(), 1);
                assert!(session.store().core(7).is_none());

                engine.set_historical(true);
                engine.set_chart_graphics(moon_core::config::ChartGraphicsCfg {
                    trade_history_style: moon_core::config::TradeHistoryStyle::MoonbotLines,
                    ..Default::default()
                });
                engine.sync_orders_if_visible(&session, true);
                assert!(render.borrow().panes[0].ud_scratch.segs.is_empty());
                let trade = ArchivedOrdersInput {
                    market,
                    is_short: false,
                    quantity: 1.0,
                    entry_fill_ms: Some(1_000.0),
                    close_ms: 4_000.0,
                    exit: Some(ReportExit {
                        price: 43.0,
                        set_ms: 2_000.0,
                    }),
                    entry: None,
                    bright: true,
                    strategy_id: 0,
                };
                engine.set_frozen_orders(Some(Rc::new(OrderLineStore::archived(trade, &[]))), None);
                assert!(engine.sync_orders_if_visible(&session, false));
                assert!(!render.borrow().panes[0].ud_scratch.segs.is_empty());
            });
        },
    );
}

#[test]
fn a_later_table_fill_updates_ages_without_moving_the_line() {
    use crate::test_support::fixtures;
    use moon_core::feed::FeedMsg;
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::a_later_table_fill_updates_ages_without_moving_the_line"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("en");
                let mut session = quiet_session(&fixtures::app_config(0));
                session.store_mut().ensure(7);
                let mut order = fixtures::order_row(0, &[]);
                order.entry_fill_time_ms = order.create_time_ms + 1.0;
                let mut engine = crate::chartdx::ChartEngine::new(0.0, Default::default());
                engine.open(7, &order.market);
                engine.set_scene_visible(true);
                engine.set_chart_labels(std::rc::Rc::new(ChartLabelsCfg::empty()));
                let render = engine.data.borrow().render.clone();
                let data = session.store_mut().core_mut(7).unwrap();
                data.apply(FeedMsg::OrderLines(vec![order.clone()].into()));
                let lines = data.order_lines_rev;
                engine.sync_orders_if_visible(&session, true);
                assert!(render.borrow().panes[0].order_age_fills.is_empty());
                let data = session.store_mut().core_mut(7).unwrap();
                data.apply(FeedMsg::Orders(vec![order].into()));
                assert_eq!(lines, data.order_lines_rev);
                assert!(engine.sync_orders_if_visible(&session, false));
                assert_eq!(render.borrow().panes[0].order_age_fills.len(), 1);
                engine.set_show_position_age(false);
                let quiet = engine.notify_signature(&session);
                session.store_mut().core_mut(7).unwrap().orders_table_rev += 1;
                assert_eq!(quiet, engine.notify_signature(&session));
            });
        },
    );
}
