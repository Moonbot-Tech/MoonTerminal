use moon_core::feed::types::{SchemaField, SchemaFieldUi, SchemaKind, SchemaSection};

use super::*;

/// A schema of one kind with a number, a whole number, a switch and a text.
fn schema() -> StrategySchemaModel {
    let field = |name: &str, type_name: &str| SchemaField {
        name: name.into(),
        type_name: type_name.into(),
        ui: SchemaFieldUi::Edit,
        picklist: Vec::new(),
        default: None,
    };
    let section = |title: &str, fields| SchemaSection {
        title: title.into(),
        fields,
    };
    StrategySchemaModel {
        kinds: vec![SchemaKind {
            ordinal: 1,
            name: "MoonShot".into(),
            sections: vec![
                section("Main", vec![field("SoundAlert", "Bool")]),
                section(
                    "Strategy settings",
                    vec![
                        field("MShotPrice", "Double"),
                        field("SomeCount", "Int32"),
                        field("SomeSwitch", "Bool"),
                        field("CoinsWhiteList", "String"),
                    ],
                ),
            ],
        }],
    }
}

/// A search over a copy of a host's data folder, with the library beside it, and the sample of a
/// finished run in a filter search.
///
/// `MOON_AI_BACKTEST`: as for `runs_over_recorded_tapes`; the strategy is a MoonShot.
#[test]
#[ignore = "needs MOON_AI_BACKTEST"]
fn searches_over_recorded_tapes() {
    use crate::mcp::{auth, local_fixture::read_binding};
    use moon_backtest::library::Installer;

    let given: Value = serde_json::from_str(&std::env::var("MOON_AI_BACKTEST").unwrap()).unwrap();
    let text = |key: &str| given[key].as_str().unwrap();
    assert!(moon_core::config::paths::set_data_dir_override(
        PathBuf::from(text("data"))
    ));
    let _lease = moon_core::db::report_recovery::prepare().unwrap();
    let core = ids::parse(&given["ask"]["core"]).unwrap();
    let shared = Shared::channel(String::new(), auth::Auth::inactive(), Default::default()).0;
    let who = Caller::Local(read_binding(core, 997));
    let asked = json!({"core":core.to_string(),"strategy_id":given["ask"]["strategies"][0],
        "select":given["ask"]["select"],"seed":"7","restarts":3,"passes":3,"steps":8,
        "fields":[{"name":"MShotPrice"},{"name":"SellPrice","from":0.5,"to":3,"step":0.5}]});
    let mut schema = schema();
    schema.kinds[0].sections.push(SchemaSection {
        title: "Sell order".into(),
        fields: vec![SchemaField {
            name: "SellPrice".into(),
            type_name: "Double".into(),
            ui: SchemaFieldUi::Edit,
            picklist: Vec::new(),
            default: None,
        }],
    });
    let search = Search {
        asked: serde_json::from_value(asked).unwrap(),
        file: moon_core::config::paths::trades_db_path_no_create(),
        scope: Scope::unconnected(core, text("exchange"), given["btc"].as_str()),
        peers: vec![core],
        before: None,
        schema,
        engine: Engine::Here(Installer::new(text("library")).open().unwrap()),
        who,
        cores: vec![core],
        shared: Arc::downgrade(&shared),
    };
    let started = std::time::Instant::now();
    let found = search.run(&SearchHandle::new()).unwrap();
    println!("searched in {:?}\n{found:#}", started.elapsed());
    assert!(found["variants_calculated"].as_u64().unwrap() > 1);
    assert!(found["trust"]["own_trades_judged"].as_u64().unwrap() > 0);
}
