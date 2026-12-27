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
    crate::test_support::fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::a_quiet_chart_follows_the_core_name_and_the_language"
        ),
        check_quiet_chart,
    );
}

fn check_quiet_chart() {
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
