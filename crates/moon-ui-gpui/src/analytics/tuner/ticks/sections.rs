//! The rows of the Entry/Exit grid, laid out by the strategy editor's sections — Strategy
//! settings, Stops, Sell order, SellShot, SellSpread, Delta Modifiers — with the fields each
//! section holds for the scope's kinds, as the Strategies window shows them. Only the knobs of
//! [`TICK_PARAMS`](moon_core::db::tuner::ticks::TICK_PARAMS) are searched, and they are always
//! drawn; every other field is drawn fixed, and only while a strategy of the scope switches it
//! on (`unmodelled::fields_in_use`: its rule holds and it is off its default), so what the model
//! does not turn yet stays in sight where the user looks for it, and what no strategy uses does
//! not crowd it. The sections the model does not have at all — SellShot and SellSpread
//! ([`ParamSection::modelled`]) — follow the same rule, every row of them inactive; a section
//! left without a row is not drawn.
//!
//! The field lists come from the live schema of each deal's strategy kind — the store's strategy
//! row gives the kind ordinal, as `strategies::logic::selected_sections` does; the `SignalType`
//! the deals carry is spelled differently from the schema's kind names (`PumpsDetection`). With
//! no connected core holding a schema, only the knobs are drawn, under their
//! [`TickParam::section`].
//!
//! The "Backtest" axis runs the whole strategy, so its grid is the schema itself: every section
//! under its own title with every field that can change a run (`params::schema::field_use`) —
//! numbers, switches and lists as knobs, text fixed at the strategy's value.

use std::collections::{HashMap, HashSet};

use moon_core::db::tuner::ticks::Deal;
use moon_core::db::tuner::ticks::params::schema::{FieldUse, field_use, section as schema_section};
use moon_core::db::tuner::ticks::params::{
    ParamGroup, ParamKind, ParamSection, TickParam, formula_slot, is_model_only, params_for,
};
use moon_core::db::tuner::ticks::unmodelled::fields_in_use;
use moon_core::feed::SchemaSection;
use moon_core::feed::strategy_deps::FieldDeps;
use moon_core::session::CoreStore;

use super::axis::TicksAxis;
use crate::strategies::sections::section_title_eq;

#[cfg(test)]
mod tests;

/// What a row of the grid is to the model.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::analytics::tuner) enum RowRole {
    /// A field the search can turn.
    Knob(&'static TickParam),
    /// A field the model reads at the strategy's value and does not turn.
    Fixed,
    /// A field the model does not take into account.
    Outside,
    /// A field of a section the model does not have at all ([`ParamSection::modelled`]): a
    /// strategy that switches the section on is not judged.
    Unmodelled,
}

/// One row: the field as the schema spells it, and its role.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::analytics::tuner) struct GridRow {
    /// A numeric-looking name is still private. Keep the field type with the cached value.
    pub(in crate::analytics::tuner) scalar: bool,
    pub(in crate::analytics::tuner) key: String,
    pub(in crate::analytics::tuner) role: RowRole,
}

/// One section of the grid with its rows in the schema's order.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::analytics::tuner) struct GridSection {
    pub(in crate::analytics::tuner) section: ParamSection,
    pub(in crate::analytics::tuner) rows: Vec<GridRow>,
}

impl GridSection {
    /// The knobs of the section.
    pub(in crate::analytics::tuner) fn knobs(
        &self,
    ) -> impl Iterator<Item = &'static TickParam> + '_ {
        self.rows.iter().filter_map(|r| match r.role {
            RowRole::Knob(p) => Some(p),
            _ => None,
        })
    }

    /// The search group whose knobs are the fewer in a section that holds both — a field the
    /// strategy editor files among the other group's, as `MShotSellPriceAdjust` (an exit field)
    /// sits in Strategy settings among the entry's corridor. The grid marks those, so a search
    /// of one group is not read as leaving the whole section alone. `None` for a section of one
    /// group, and for an even split, where neither side is the odd one out.
    pub(in crate::analytics::tuner) fn minority_group(&self) -> Option<ParamGroup> {
        let entry = self
            .knobs()
            .filter(|k| k.group == ParamGroup::Entry)
            .count();
        let exit = self.knobs().filter(|k| k.group == ParamGroup::Exit).count();
        match (entry, exit) {
            (0, _) | (_, 0) => None,
            (entry, exit) if entry < exit => Some(ParamGroup::Entry),
            (entry, exit) if exit < entry => Some(ParamGroup::Exit),
            _ => None,
        }
    }
}

/// Count changed live ticked knobs of this section, excluding fixed and foreign fields.
pub(super) fn changed_in(
    section: &GridSection,
    live_keys: &[&str],
    changes: &[(String, String)],
) -> (usize, usize) {
    let keys: HashSet<&str> = section
        .knobs()
        .map(|k| k.key)
        .filter(|k| live_keys.contains(k))
        .collect();
    let changed: HashSet<&str> = changes
        .iter()
        .map(|(key, _)| key.as_str())
        .filter(|key| keys.contains(key))
        .collect();
    (changed.len(), keys.len())
}

/// The knobs the scope's kinds understand — the union over the kinds present, in descriptor
/// order.
pub(in crate::analytics::tuner) fn scope_knobs(kinds: &[String]) -> Vec<&'static TickParam> {
    moon_core::db::tuner::ticks::TICK_PARAMS
        .iter()
        .filter(|f| {
            kinds
                .iter()
                .any(|k| params_for(f.group, k).any(|g| g.key == f.key))
        })
        .collect()
}

/// Compact the deal-dependent grid inputs off the UI thread, keeping first-occurrence order.
/// Only kind and strategy/core identity are read by `grid_for`; prices and repeated deals add no rows.
pub(super) fn grid_deals(deals: &[Deal]) -> Vec<Deal> {
    let mut seen = HashSet::new();
    deals
        .iter()
        .filter(|deal| seen.insert((deal.strategy_id, deal.core_uid, deal.kind.as_str())))
        .cloned()
        .collect()
}

/// The grid's rows for the deals' kinds, by section: the fields the live schema files under
/// each of the kinds that a strategy of the scope switches on, every knob, the knobs no schema
/// places under their own section.
///
/// Args:
///     store: The connected cores, for their schemas and strategy lists.
///     deals: The scope's deals.
///     strategies: Every strategy of the scope with its values, by `(strategy_id, core_uid)` —
///         the deals' own and the selected ones. One whose kind the store cannot tell — no core
///         given, or its core no longer lists it (renamed or deleted since the trade) — is read
///         against every kind of the scope, so a field it switches on is not lost.
///     deps: The fields' dependency rules, read for this load.
pub(in crate::analytics::tuner) fn grid_for<'a>(
    store: &CoreStore,
    deals: &[Deal],
    strategies: impl IntoIterator<Item = ((i64, Option<u64>), &'a HashMap<String, String>)>,
    deps: &FieldDeps,
) -> Vec<GridSection> {
    let mut kinds: Vec<String> = Vec::new();
    for deal in deals {
        if !kinds.contains(&deal.kind) {
            kinds.push(deal.kind.clone());
        }
    }
    let strategies: Vec<_> = strategies.into_iter().collect();
    let owns: Vec<_> = strategies.iter().map(|(_, values)| *values).collect();
    let knobs = moon_core::db::tuner::ticks::search::compatible_slots(
        scope_knobs(&kinds),
        &owns,
        &HashMap::new(),
    );
    let schema = scope_schema(store, deals.iter().map(|d| (d.strategy_id, d.core_uid)));
    let mut in_use: HashSet<String> = HashSet::new();
    for ((sid, core), values) in strategies {
        match core.and_then(|core| strategy_schema(store, sid, core)) {
            Some(sections) => in_use.extend(fields_in_use(sections, values, deps)),
            None => {
                for sections in &schema {
                    in_use.extend(fields_in_use(sections, values, deps));
                }
            }
        }
    }
    layout(&bare_order(TicksAxis::Model), &schema, &knobs, &in_use)
}

/// The grid of "Backtest": every field of the schemas of the strategies' kinds that can change a
/// run, or the knobs alone while no connected core gives a schema.
///
/// Args:
///     store: The connected cores, for their schemas and strategy lists.
///     kinds: The kinds of the selected strategies.
///     strategies: Those strategies with their values, by `(strategy_id, core_uid)`.
pub(in crate::analytics::tuner) fn whole_grid(
    store: &CoreStore,
    kinds: &[String],
    strategies: &[((i64, u64), &HashMap<String, String>)],
) -> Vec<GridSection> {
    let owns: Vec<_> = strategies.iter().map(|(_, values)| *values).collect();
    let knobs = moon_core::db::tuner::ticks::search::compatible_slots(
        scope_knobs(kinds),
        &owns,
        &HashMap::new(),
    );
    let schema = scope_schema(store, strategies.iter().map(|(key, _)| *key));
    if schema.is_empty() {
        return layout(
            &bare_order(TicksAxis::Backtest),
            &[],
            &knobs,
            &HashSet::new(),
        );
    }
    whole_layout(&schema, &knobs)
}

/// The sections drawn while no schema gives them: the grid's own order, and on "Backtest" without
/// the two the model names as outside itself.
pub(in crate::analytics::tuner) fn bare_order(axis: TicksAxis) -> Vec<ParamSection> {
    ParamSection::GRID_ORDER
        .into_iter()
        .filter(|section| axis == TicksAxis::Model || section.modelled())
        .collect()
}

/// Every section of the kinds' schemas in the schema's order, with every field that can change a
/// run. `known` — the scope's knobs of the model's table — gives the thresholds of a custom EMA
/// formula, which are no field of the schema.
fn whole_layout(
    kind_sections: &[&[SchemaSection]],
    known: &[&'static TickParam],
) -> Vec<GridSection> {
    let mut order: Vec<ParamSection> = Vec::new();
    let mut knobs: Vec<&'static TickParam> = known
        .iter()
        .copied()
        .filter(|knob| formula_slot(knob.key).is_some())
        .collect();
    let mut held: HashSet<String> = HashSet::new();
    for section in kind_sections.iter().copied().flatten() {
        if !order
            .iter()
            .any(|known| section_title_eq(known.schema_title(), &section.title))
        {
            order.push(schema_section(&section.title));
        }
        for field in &section.fields {
            match field_use(&section.title, field) {
                FieldUse::Searched(knob) => knobs.push(knob),
                FieldUse::Held => {
                    held.insert(field.name.to_ascii_lowercase());
                }
                FieldUse::Inert => {}
            }
        }
    }
    layout(&order, kind_sections, &knobs, &held)
}

/// The grid's sections, every one of `order`, empty ones
/// included — the grid drops those once the scope is known.
///
/// A field goes where the first kind's schema that has it files it; a field two sections share
/// is drawn once. A knob no schema places goes under its own [`TickParam::section`]. A field
/// that is not a knob is drawn only when `in_use` holds it.
///
/// Args:
///     order: The sections to draw, in the order to draw them.
///     kind_sections: The schema sections of each kind in the scope.
///     knobs: The knobs of the scope ([`scope_knobs`]).
///     in_use: The fields some strategy of the scope switches on, lowercase
///         (`unmodelled::fields_in_use`).
pub(in crate::analytics::tuner) fn layout(
    order: &[ParamSection],
    kind_sections: &[&[SchemaSection]],
    knobs: &[&'static TickParam],
    in_use: &HashSet<String>,
) -> Vec<GridSection> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<GridSection> = order
        .iter()
        .map(|&section| GridSection {
            section,
            rows: Vec::new(),
        })
        .collect();
    for grid in &mut out {
        let title = grid.section.schema_title();
        for sections in kind_sections {
            for section in sections
                .iter()
                .filter(|s| section_title_eq(&s.title, title))
            {
                for field in &section.fields {
                    let key = field.name.to_ascii_lowercase();
                    if !seen.insert(key.clone()) {
                        continue;
                    }
                    let row = row(&field.name, &field.type_name, grid.section, knobs);
                    if matches!(row.role, RowRole::Knob(_)) || in_use.contains(&key) {
                        grid.rows.push(row);
                    }
                }
            }
        }
    }
    for &knob in knobs {
        if seen.insert(knob.key.to_ascii_lowercase())
            && let Some(grid) = out
                .iter_mut()
                .find(|g| section_title_eq(g.section.schema_title(), knob.section.schema_title()))
        {
            grid.rows.push(GridRow {
                scalar: true,
                key: knob.key.to_string(),
                role: RowRole::Knob(knob),
            });
        }
    }
    out
}

/// A schema field's row: a knob of the scope, a field the model reads, or one it does not —
/// and every field of a section the model does not have, whatever the field. In a section of the
/// schema's own ([`ParamSection::Schema`]) a field that is no knob is one the run takes as the
/// strategy has it.
fn row(name: &str, ty: &str, section: ParamSection, knobs: &[&'static TickParam]) -> GridRow {
    let role = match knobs.iter().find(|k| k.key.eq_ignore_ascii_case(name)) {
        _ if !section.modelled() => RowRole::Unmodelled,
        Some(&knob) => RowRole::Knob(knob),
        None if matches!(section, ParamSection::Schema(_)) || is_model_only(name) => RowRole::Fixed,
        None => RowRole::Outside,
    };
    let key = match role {
        RowRole::Knob(knob) => knob.key.to_string(),
        _ => name.to_string(),
    };
    let scalar = matches!(
        ty,
        "Bool" | "Int32" | "Int64" | "UInt32" | "UInt64" | "Byte" | "Word" | "Double" | "Single"
    );
    GridRow { key, role, scalar }
}

/// The schema sections of each distinct kind the strategies of `pairs` are, by
/// `(strategy_id, core_uid)`. A strategy on a core without a schema, or no longer in the core's
/// list, gives nothing.
pub(in crate::analytics::tuner) fn scope_schema(
    store: &CoreStore,
    pairs: impl IntoIterator<Item = (i64, u64)>,
) -> Vec<&[SchemaSection]> {
    let mut by_core: HashMap<u64, HashSet<i64>> = HashMap::new();
    for (strategy, core) in pairs {
        by_core.entry(core).or_default().insert(strategy);
    }
    let mut kinds: HashSet<(u64, u8)> = HashSet::new();
    let mut out = Vec::new();
    for (core, strategies) in by_core {
        let Some(data) = store.core(core) else {
            continue;
        };
        let Some(schema) = data.schema.as_ref() else {
            continue;
        };
        for row in &data.strategies {
            if !strategies.iter().any(|&id| same_strategy(row.id, id)) {
                continue;
            }
            if !kinds.insert((core, row.kind_ordinal)) {
                continue;
            }
            if let Some(kind) = schema.kinds.iter().find(|k| k.ordinal == row.kind_ordinal) {
                out.push(kind.sections.as_slice());
            }
        }
    }
    out
}

/// The schema sections of one strategy's kind, when its core is connected with a schema and
/// still lists the strategy.
fn strategy_schema(store: &CoreStore, strategy: i64, core: u64) -> Option<&[SchemaSection]> {
    let data = store.core(core)?;
    let schema = data.schema.as_ref()?;
    let row = data
        .strategies
        .iter()
        .find(|row| same_strategy(row.id, strategy))?;
    schema
        .kinds
        .iter()
        .find(|k| k.ordinal == row.kind_ordinal)
        .map(|k| k.sections.as_slice())
}

/// Every field name any kind of any connected core's schema holds — the keys the "now" column
/// reads beside the models' own, so a fixed row shows the strategy's value, and the ones the
/// grid's rows are chosen by ([`grid_for`]): a field's rule may read a field of a section the grid
/// does not draw (`HODLmode`), and one left unread would stand at its default.
pub(in crate::analytics::tuner) fn schema_keys(store: &CoreStore) -> Vec<String> {
    let mut seen: HashSet<&str> = HashSet::new();
    for (_, core) in store.cores() {
        let Some(schema) = core.schema.as_ref() else {
            continue;
        };
        for kind in &schema.kinds {
            for section in &kind.sections {
                seen.extend(section.fields.iter().map(|f| f.name.as_str()));
            }
        }
    }
    seen.into_iter().map(str::to_string).collect()
}

/// Every field of every connected core's schema that the axis has a knob for, with the schema's
/// type name. The kinds and the cores repeat one another's fields, so each distinct one is looked
/// up once.
fn schema_knobs(axis: TicksAxis, store: &CoreStore) -> Vec<(&'static TickParam, &str)> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for (_, core) in store.cores() {
        let Some(schema) = core.schema.as_ref() else {
            continue;
        };
        for section in schema.kinds.iter().flat_map(|k| &k.sections) {
            for field in &section.fields {
                if !seen.insert((&section.title, &field.name, &field.type_name)) {
                    continue;
                }
                let knob = match axis {
                    TicksAxis::Model => moon_core::db::tuner::ticks::TICK_PARAMS
                        .iter()
                        .find(|f| f.key.eq_ignore_ascii_case(&field.name)),
                    TicksAxis::Backtest => match field_use(&section.title, field) {
                        FieldUse::Searched(knob) => Some(knob),
                        FieldUse::Held | FieldUse::Inert => None,
                    },
                };
                if let Some(knob) = knob {
                    out.push((knob, field.type_name.as_str()));
                }
            }
        }
    }
    out
}

/// The number knobs every connected core's schema types as an integer (`Int32`, `Int64`) —
/// wherever it lists them at all: a typed range on such a field is cut to whole numbers
/// (`params::range::resolve`). A field one schema types otherwise is not among them.
pub(in crate::analytics::tuner) fn integer_keys(
    axis: TicksAxis,
    store: &CoreStore,
) -> HashSet<&'static str> {
    let mut integer: HashSet<&'static str> = HashSet::new();
    let mut other: HashSet<&'static str> = HashSet::new();
    for (knob, type_name) in schema_knobs(axis, store) {
        if type_name.starts_with("Int") {
            integer.insert(knob.key);
        } else {
            other.insert(knob.key);
        }
    }
    integer.retain(|key| !other.contains(key));
    integer
}

/// The number knobs of the model's table, whose search ranges a load works out.
pub(in crate::analytics::tuner) fn table_numbers() -> Vec<&'static str> {
    (moon_core::db::tuner::ticks::TICK_PARAMS.iter())
        .filter(|knob| knob.kind == ParamKind::Num)
        .map(|knob| knob.key)
        .collect()
}

/// The number knobs of "Backtest": the table's, and every number of every schema besides.
pub(in crate::analytics::tuner) fn schema_numbers(store: &CoreStore) -> Vec<&'static str> {
    let mut numbers = table_numbers();
    let mut seen: HashSet<&str> = numbers.iter().copied().collect();
    let made = schema_knobs(TicksAxis::Backtest, store).into_iter();
    numbers.extend(
        made.map(|(knob, _)| knob)
            .filter(|knob| knob.kind == ParamKind::Num && seen.insert(knob.key))
            .map(|knob| knob.key),
    );
    numbers
}

/// A signature of the schemas the store holds: which cores have one, at which revision. It moves
/// whenever a core's schema arrives, changes or goes, and is independent of the order the store
/// lists its cores in.
pub(in crate::analytics::tuner) fn schema_signature(store: &CoreStore) -> u64 {
    store
        .cores()
        .filter(|(_, core)| core.schema.is_some())
        .map(|(id, core)| {
            (id ^ core.schema_rev.rotate_left(32)).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        })
        .fold(0u64, u64::wrapping_add)
}

/// Whether a store strategy row (`id` as the core sends it) is the report's `strategyid`.
///
/// The report keeps the core's `u64` in a signed column, so an id past `i64::MAX` reads back
/// negative: the bits are the same, the value is not (as `tuner/mod.rs` maps `live_id`).
fn same_strategy(row_id: u64, strategy_id: i64) -> bool {
    row_id == strategy_id as u64
}
