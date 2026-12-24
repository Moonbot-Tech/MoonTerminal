//! Parameters made out of the live strategy schema, for an axis that searches every field a
//! strategy has rather than the ones the tape model knows ([`TICK_PARAMS`]).
//!
//! The grid, the ranges and the search carry a parameter as `&'static TickParam`, so a field of
//! the schema becomes one too: the table's own entry where the table knows the field, else an
//! entry made here once per distinct field and kept for the process ([`interned`]). The schema
//! holds a few hundred fields, the same ones on every core, so what is kept is bounded.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};

use super::{ParamGroup, ParamKind, ParamSection, TICK_PARAMS, TickParam};
use crate::schema::{SchemaField, SchemaFieldUi};

/// What a schema field is to a run of the whole strategy.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FieldUse {
    /// A number, a switch or a list: the search can turn it.
    Searched(&'static TickParam),
    /// Text — a coin list, a schedule, a formula: the run takes it as the strategy has it.
    Held,
    /// Changes no run: the strategy's name, a sound, a colour.
    Inert,
}

/// Sections whose every field is about showing or announcing the strategy, never about trading:
/// the strategy's name, comment, kind, channel, reports, sounds, chart and emulator marks; its
/// line colours, log and chart clean-up.
const INERT_SECTIONS: [&str; 2] = ["Main", "User Interface"];

/// Sections that move the exit; the fields of every other one move the entry.
const EXIT_SECTIONS: [ParamSection; 5] = [
    ParamSection::Stops,
    ParamSection::SellOrder,
    ParamSection::SellShot,
    ParamSection::SellSpread,
    ParamSection::DeltaModifiers,
];

/// Whether the schema types a field as a number.
pub fn is_numeric(type_name: &str) -> bool {
    matches!(
        type_name,
        "Int32" | "Int64" | "Double" | "Single" | "Byte" | "Word" | "UInt32" | "UInt64"
    )
}

/// What the field of the section `title` is to a run.
pub fn field_use(title: &str, field: &SchemaField) -> FieldUse {
    if field.ui == SchemaFieldUi::Color
        || INERT_SECTIONS
            .iter()
            .any(|inert| title.trim().eq_ignore_ascii_case(inert))
    {
        return FieldUse::Inert;
    }
    if let Some(known) = TICK_PARAMS
        .iter()
        .find(|p| p.key.eq_ignore_ascii_case(&field.name))
    {
        return FieldUse::Searched(known);
    }
    if field.type_name == "Bool" {
        FieldUse::Searched(interned(title, field, || ParamKind::Bool))
    } else if !field.picklist.is_empty() {
        FieldUse::Searched(interned(title, field, || {
            let values: Vec<&'static str> = field.picklist.iter().map(|v| text(v)).collect();
            ParamKind::Enum(Vec::leak(values))
        }))
    } else if is_numeric(&field.type_name) {
        FieldUse::Searched(interned(title, field, || ParamKind::Num))
    } else {
        FieldUse::Held
    }
}

/// A schema section as the grid carries it, under the title the core sent.
pub fn section(title: &str) -> ParamSection {
    ParamSection::Schema(text(title))
}

/// The parameter of one field, made once: later calls with the same section, name, type and list
/// answer the same entry.
fn interned(
    title: &str,
    field: &SchemaField,
    kind: impl FnOnce() -> ParamKind,
) -> &'static TickParam {
    type Key = (String, String, String, Vec<String>);
    static MADE: OnceLock<Mutex<HashMap<Key, &'static TickParam>>> = OnceLock::new();
    let key = (
        title.to_string(),
        field.name.clone(),
        field.type_name.clone(),
        field.picklist.clone(),
    );
    let mut made = MADE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    made.entry(key).or_insert_with(|| {
        let exit = EXIT_SECTIONS
            .iter()
            .any(|s| s.schema_title().eq_ignore_ascii_case(title.trim()));
        Box::leak(Box::new(TickParam {
            key: text(&field.name),
            group: if exit {
                ParamGroup::Exit
            } else {
                ParamGroup::Entry
            },
            section: section(title),
            kind: kind(),
            kinds: &[],
            not_kinds: &[],
        }))
    })
}

/// A string kept for the process, one copy per distinct text.
fn text(value: &str) -> &'static str {
    static KEPT: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let mut kept = KEPT
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(known) = kept.get(value) {
        return known;
    }
    let leaked: &'static str = Box::leak(value.to_string().into_boxed_str());
    kept.insert(value.to_string(), leaked);
    leaked
}

#[cfg(test)]
mod tests;
