use moon_core::feed::types::{SchemaFieldUi, SchemaKind, SchemaSection};

use super::*;

const NAMES: [(&str, &str); 4] = [
    ("MShotPrice", "Double"),
    ("SellPrice", "Double"),
    ("UseTrailing", "Bool"),
    ("OrderSize", "Double"),
];

fn schema(kind: &str) -> StrategySchemaModel {
    let fields = NAMES.map(|(name, type_name)| SchemaField {
        name: name.into(),
        type_name: type_name.into(),
        ui: SchemaFieldUi::Edit,
        picklist: Vec::new(),
        default: None,
    });
    StrategySchemaModel {
        kinds: vec![SchemaKind {
            ordinal: 1,
            name: kind.into(),
            sections: vec![SchemaSection {
                title: "Strategy settings".into(),
                fields: fields.to_vec(),
            }],
        }],
    }
}

fn search(kind: &str, fields: Value) -> Search {
    let asked = json!({"core":"5","strategy_id":"7","from_ms":0,"to_ms":1_000,"fields":fields});
    Search {
        asked: serde_json::from_value(asked).unwrap(),
        strategy: 7,
        seed: Some(1),
        file: PathBuf::new(),
        scope: Scope::unconnected(5, "4:00000000", None),
        quote: "USDT".into(),
        schema: schema(kind),
        rules: Rules {
            model: Default::default(),
            min_tail_s: 60,
            refused: Default::default(),
            max_prints: 12_000_000,
        },
    }
}

fn fields(kind: &str, asked: Value) -> Result<Fields> {
    let own = HashMap::from([
        ("MShotPrice".to_owned(), "1.5".to_owned()),
        ("SellPrice".to_owned(), "1".to_owned()),
    ]);
    search(kind, asked).fields(kind, &own)
}

/// A field left out is held even where the core's schema does not name it: the model's search would
/// vary it otherwise.
#[test]
fn every_field_of_the_model_not_asked_for_is_held() {
    let found = fields("MoonShot", json!([{"name":"sellprice"}])).unwrap();
    assert_eq!(found.knobs.len(), 1);
    assert_eq!(found.locked.len(), TICK_PARAMS.len() - 1);
    assert!(!found.locked.contains("SellPrice"));
}

#[test]
fn what_the_model_cannot_replay_is_refused_by_name() {
    let refused = |kind, name| {
        let asked = fields(kind, json!([{"name":name}]));
        asked.err().unwrap().to_string()
    };
    // The size of an order moves no price.
    assert!(refused("MoonShot", "OrderSize").contains("OrderSize"));
    // The entry of another kind is the report's.
    assert!(refused("Spread", "MShotPrice").contains("MShotPrice"));
    assert!(refused("Spread", "MShotPrice").contains("no entry of Spread"));
    assert!(fields("Spread", json!([{"name":"UseTrailing"}])).is_ok());
}

/// The search over a copy of a host's data folder.
///
/// `MOON_AI_ENTRY_EXIT`: JSON with `data`, the folder that holds `data/`; `exchange` and `btc`, as the
/// stores spell them; `quote`, what a coin's market ends with; `ask`, the tool's arguments.
#[test]
#[ignore = "needs MOON_AI_ENTRY_EXIT"]
fn searches_over_recorded_trades() {
    let given: Value = serde_json::from_str(&std::env::var("MOON_AI_ENTRY_EXIT").unwrap()).unwrap();
    let text = |key: &str| given[key].as_str().unwrap();
    assert!(moon_core::config::paths::set_data_dir_override(
        PathBuf::from(text("data"))
    ));
    let _lease = moon_core::db::report_recovery::prepare().unwrap();
    let asked: Ask = serde_json::from_value(given["ask"].clone()).unwrap();
    let core = ids::parse(&asked.core).unwrap();
    let kind = given["kind"].as_str().unwrap_or("MoonShot");
    let search = Search {
        strategy: ids::parse(&asked.strategy_id).unwrap(),
        file: moon_core::config::paths::trades_db_path_no_create(),
        scope: Scope::unconnected(core, text("exchange"), given["btc"].as_str()),
        asked,
        ..search(kind, json!([]))
    };
    let klines = crate::mcp::candle_cache();
    let started = std::time::Instant::now();
    let market_of = |_: &TapeFile, coin: &str| Some(format!("{coin}{}", text("quote")));
    let found = search.run_with(klines.as_ref(), &market_of, &SearchHandle::new());
    println!("searched in {:?}\n{:#}", started.elapsed(), found.unwrap());
}
