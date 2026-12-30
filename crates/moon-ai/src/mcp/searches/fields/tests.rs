use moon_core::db::tuner::ticks::params::schema::{FieldUse, field_use};
use moon_core::feed::types::{SchemaFieldUi, SchemaKind, SchemaSection};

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

fn fields(of: Value) -> Result<Fields> {
    let own = HashMap::from([("MShotPrice".to_owned(), "1.5".to_owned())]);
    let asked: Vec<Field> = serde_json::from_value(of).unwrap();
    let knob_of = |title: &str, field: &SchemaField| match field_use(title, field) {
        FieldUse::Searched(knob) => Some(knob),
        _ => None,
    };
    fields_of(&asked, None, &schema(), "MoonShot", &own, knob_of)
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
