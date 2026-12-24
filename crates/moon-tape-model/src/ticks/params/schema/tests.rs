use super::{FieldUse, field_use};
use crate::schema::{SchemaField, SchemaFieldUi};
use crate::ticks::params::{ParamGroup, ParamKind};

fn field(name: &str, type_name: &str, ui: SchemaFieldUi, picklist: &[&str]) -> SchemaField {
    SchemaField {
        name: name.into(),
        type_name: type_name.into(),
        ui,
        picklist: picklist.iter().map(|v| v.to_string()).collect(),
        default: None,
    }
}

fn searched(title: &str, field: &SchemaField) -> &'static crate::ticks::TickParam {
    match field_use(title, field) {
        FieldUse::Searched(param) => param,
        other => panic!("{} should be searched, got {other:?}", field.name),
    }
}

/// Mutation: drop the picklist branch — a list would be typed as text and leave the search.
#[test]
fn a_number_a_switch_and_a_list_are_searched_and_text_is_held() {
    let number = field("MinVolume", "Int64", SchemaFieldUi::Edit, &[]);
    let switch = field("IgnoreVolume", "Bool", SchemaFieldUi::Checkbox, &[]);
    let list = field("FilterBy", "String", SchemaFieldUi::Combo, &["1h", "3h"]);
    let text = field("CoinsBlackList", "String", SchemaFieldUi::Edit, &[]);
    assert_eq!(searched("Filters / Volume", &number).kind, ParamKind::Num);
    assert_eq!(searched("Filters / Volume", &switch).kind, ParamKind::Bool);
    assert_eq!(
        searched("Filters / Delta", &list).kind,
        ParamKind::Enum(&["1h", "3h"])
    );
    assert_eq!(field_use("Filters", &text), FieldUse::Held);
}

/// Mutation: drop the colour test or a title of `INERT_SECTIONS` — the search would spend a run
/// on the strategy's sound.
#[test]
fn what_only_shows_the_strategy_is_not_offered() {
    let sound = field("SoundKind", "String", SchemaFieldUi::Combo, &["a", "b"]);
    let log = field("DontWriteLog", "Bool", SchemaFieldUi::Checkbox, &[]);
    let colour = field("LineColor", "String", SchemaFieldUi::Color, &[]);
    assert_eq!(field_use("Main", &sound), FieldUse::Inert);
    assert_eq!(field_use("User Interface", &log), FieldUse::Inert);
    assert_eq!(field_use("Stops", &colour), FieldUse::Inert);
}

/// The model's table stays the source of the fields it knows, and a made parameter is one per
/// field: a second schema of the same fields adds nothing.
#[test]
fn a_known_field_is_the_tables_and_a_made_one_is_made_once() {
    let known = field("StopLossEMA", "Int32", SchemaFieldUi::Combo, &["0", "7"]);
    assert_eq!(
        searched("Stops", &known).kind,
        ParamKind::Enum(&["0", "3", "5", "10"])
    );
    let made = field("SellShotDelay", "Double", SchemaFieldUi::Edit, &[]);
    let first = searched("Sell order / SellShot", &made);
    assert_eq!(first.group, ParamGroup::Exit);
    assert!(std::ptr::eq(
        first,
        searched("Sell order / SellShot", &made)
    ));
}
