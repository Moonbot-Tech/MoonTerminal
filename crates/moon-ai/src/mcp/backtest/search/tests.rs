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

fn asked(fields: Value) -> Ask {
    serde_json::from_value(json!({"core":"5","strategy_id":"7","fields":fields})).unwrap()
}

fn fields(of: Value) -> Result<Fields> {
    let own = HashMap::from([("MShotPrice".to_owned(), "1.5".to_owned())]);
    fields_of(&asked(of), &schema(), "MoonShot", &own)
}

/// A typed range is tried as typed, whole numbers stay whole, and the strategy's own value is on
/// the grid: leaving the field alone is an answer.
#[test]
fn a_typed_range_is_what_is_tried() {
    let found = fields(json!([
        {"name":"mshotprice","from":1,"to":2,"step":0.4},
        {"name":"SomeCount","from":1,"to":3,"step":1},
        {"name":"SomeSwitch"},
    ]))
    .unwrap();
    let values = |at: usize| found.grids.values(found.knobs[at]).to_vec();
    assert_eq!(values(0), [1.0, 1.4, 1.5, 1.8, 2.0]);
    assert_eq!(values(1), [1.0, 2.0, 3.0]);
    assert_eq!(found.knobs[2].kind, ParamKind::Bool);
}

/// Fields nobody asked for are held, yet known with their values: a switch turned on brings the
/// number behind it.
#[test]
fn a_field_that_is_not_asked_for_is_held_and_still_known() {
    let found = fields(json!([{"name":"SomeSwitch"}])).unwrap();
    let keys: Vec<_> = found.all.iter().map(|knob| knob.key).collect();
    assert_eq!(keys, ["MShotPrice", "SomeCount", "SomeSwitch"]);
    assert_eq!(
        found.locked,
        HashSet::from(["MShotPrice", "SomeCount"].map(String::from))
    );
    assert!(!found.grids.values(found.all[0]).is_empty());
}

#[test]
fn what_cannot_be_searched_is_refused_by_name() {
    let refused = |of: Value| fields(of).err().unwrap().to_string();
    assert!(refused(json!([{"name":"NoSuchField"}])).contains("NoSuchField"));
    // Text and what changes no run.
    assert!(refused(json!([{"name":"CoinsWhiteList"}])).contains("CoinsWhiteList"));
    assert!(refused(json!([{"name":"SoundAlert"}])).contains("SoundAlert"));
    assert!(refused(json!([{"name":"SomeSwitch","from":0}])).contains("no range"));
    let twice = json!([{"name":"SomeSwitch"},{"name":"someswitch"}]);
    assert!(refused(twice).contains("twice"));
    let inverted = json!([{"name":"MShotPrice","from":2,"to":1}]);
    assert!(refused(inverted).contains("above"));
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
