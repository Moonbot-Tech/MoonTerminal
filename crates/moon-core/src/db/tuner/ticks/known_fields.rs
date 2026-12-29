//! What the live schema and the live strategies tell of a field: its default and the span its search
//! is cut over.

use std::collections::HashMap;

use super::params;
use super::params::range::{FieldSpan, Population, field_span};
use crate::feed::strategy_deps::FieldDeps;
use crate::feed::types::StrategySchemaModel;

/// Every field's default by its lowercase name: numbers as themselves, switches as 1/0, and zero
/// for a field the schema sends no default for ([`schema_default`]). A field kinds share keeps the
/// default of the first.
pub fn schema_defaults(schema: &StrategySchemaModel) -> HashMap<String, f64> {
    let mut defaults = HashMap::new();
    let sections = schema.kinds.iter().flat_map(|kind| &kind.sections);
    for field in sections.flat_map(|section| &section.fields) {
        if let Some(value) = schema_default(&field.type_name, field.default.as_deref()) {
            defaults
                .entry(field.name.to_ascii_lowercase())
                .or_insert(value);
        }
    }
    defaults
}

/// One schema field's default as the table keeps it: a number as itself, a switch as 1 or 0.
///
/// moonproto sends a default only when it is not zero (`FLAG_DEFAULT_NZ` in its
/// `strategy_schema.rs`), so a number or switch field without one defaults to ZERO — a value,
/// not "no data" (`moon_strategy_ops::fields::zero_for_type` supplies the typed zero).
/// Read as no default, a field every strategy leaves out had no value at all. The search turned
/// `UseSecondStop` on and left `PriceToSwitch2Stop` unwritten, and the model scored it at its own fallback. A
/// switch's default arrives spelled `Yes`/`No` (`fmt_field`), which no number parse reads.
///
/// Args:
///     type_name: The schema type (`SchemaField::type_name`).
///     default: The formatted default, `None` when the schema sends none.
///
/// Returns:
///     The default, or `None` for a text field or a type the terminal does not know.
fn schema_default(type_name: &str, default: Option<&str>) -> Option<f64> {
    let numeric = params::schema::is_numeric(type_name);
    match default {
        None => (numeric || type_name == "Bool").then_some(0.0),
        Some(text) if type_name == "Bool" => {
            crate::feed::strategy_deps::as_bool(text).map(|on| if on { 1.0 } else { 0.0 })
        }
        Some(text) if numeric => text
            .trim()
            .trim_end_matches('%')
            .replace(',', ".")
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite()),
        Some(_) => None,
    }
}

/// Each number knob's automatic search span: the live strategies of the scope's `kinds`, read
/// once per state of the strategies file (`live_strategies`), under the field rules `deps`,
/// widened to the schema default and the selected strategies' values — a strategy that leaves a
/// field out holds its default. A field nothing is known of is left out.
pub fn range_spans(
    numbers: &[&'static str],
    kinds: &[String],
    selected: &[&HashMap<String, String>],
    defaults: &HashMap<String, f64>,
    deps: &FieldDeps,
) -> HashMap<&'static str, FieldSpan> {
    // The knobs and every field their rules read, so "in effect" is asked of real values.
    let mut keys: Vec<String> = numbers.iter().map(|k| k.to_string()).collect();
    keys.push("SellByCustomEMA".into());
    for key in numbers {
        for condition in deps.conditions_of(key) {
            if !keys.iter().any(|k| k.eq_ignore_ascii_case(condition)) {
                keys.push(condition.to_string());
            }
        }
    }
    let started = std::time::Instant::now();
    let live = crate::db::tuner::live_strategies(&keys);
    let population = Population::of(&live, numbers, defaults, deps);
    let spans: HashMap<&'static str, FieldSpan> = numbers
        .iter()
        .filter_map(|&key| {
            let default = defaults.get(&key.to_ascii_lowercase()).copied();
            let own: Vec<f64> = selected
                .iter()
                .filter_map(|values| {
                    params::formula_slot_values(values)
                        .get(key)
                        .copied()
                        .or_else(|| {
                            values
                                .get(key)
                                .and_then(|text| text.trim().replace(',', ".").parse::<f64>().ok())
                                .or(default)
                        })
                })
                .collect();
            let span = field_span(&population.values(kinds, key), default, &own)?;
            Some((key, span))
        })
        .collect();
    log::info!(
        target: crate::diagnostics::TICKS_AXIS_TARGET,
        "[x] ticks ranges: {} span(s) over {} live strategies of kinds {kinds:?} in {} ms",
        spans.len(),
        live.len(),
        started.elapsed().as_millis()
    );
    spans
}

#[cfg(test)]
mod tests;
