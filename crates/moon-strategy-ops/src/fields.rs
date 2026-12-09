//! Typed strategy field conversion and schema policy.

use std::fmt::Display;

use moonproto::{
    FieldValue, StrategyFieldType, StrategyFields, StrategyKind, StrategySchema, StrategySnapshot,
};

/// Whether `text` typed into a field of schema type `type_name` is a value the core can be sent.
///
/// Answers THROUGH [`fv_from_str`] on purpose, so the panel marks a field rejected by the same
/// rule the sender applies instead of a copy of it that can drift. `type_name` is the name
/// a projected schema field carries, so the UI needs no protocol type
/// of its own. An unknown type name, like `String`, accepts anything.
///
/// One case still parts them: the sender prefers the type of the value the CORE last sent for that
/// field, while this knows only the schema's type. Where a core disagrees with its own schema the
/// panel can accept text the sender then refuses — the field keeps its value and the log says so,
/// which is why the sender warns rather than trusting this check.
///
/// Empty text counts as rejected: for a single strategy a numeric field always resolves to a value
/// (the schema default, or `0`), so an empty control means the user cleared it, and clearing a
/// number is not an edit the core can carry out. The empty control a MIXED selection renders is the
/// caller's business, not this rule's.
pub fn field_text_is_valid(type_name: &str, text: &str) -> bool {
    // Looked up through `name()` rather than spelled out here: `type_name` was produced by that
    // very function, and a hand-written inverse of it in this repository would answer `true` for
    // every field of a type moonproto renamed — silently turning the check off.
    let Some(stype) = FIELD_TYPES.iter().copied().find(|t| t.name() == type_name) else {
        return true;
    };
    fv_from_str(None, Some(stype), text).is_some()
}

/// Every typed schema field a strategy can carry. `Unknown` is deliberately absent: it names a wire
/// type this build cannot judge, and both this module's callers treat it as free text.
const FIELD_TYPES: [StrategyFieldType; 9] = [
    StrategyFieldType::Bool,
    StrategyFieldType::Int32,
    StrategyFieldType::Int64,
    StrategyFieldType::UInt32,
    StrategyFieldType::UInt64,
    StrategyFieldType::Byte,
    StrategyFieldType::Word,
    StrategyFieldType::Double,
    StrategyFieldType::Single,
];

/// The numeric text behind a UI field: trimmed, with a decimal COMMA rewritten as a dot.
///
/// A Russian keyboard produces "0,5" for half a percent, and `parse` accepts only the dot. This
/// follows the terminal's decimal input convention so the same text means the same number in
/// the order dialog and here. A comma reads as the decimal separator, so "1,000" is one, not a
/// thousand — the forms where that is genuinely ambiguous ("1,000.5", "1,2,3") end up unparsable
/// and are refused.
fn num_text(s: &str) -> std::borrow::Cow<'_, str> {
    let trimmed = s.trim();
    if trimmed.contains(',') {
        std::borrow::Cow::Owned(trimmed.replace(',', "."))
    } else {
        std::borrow::Cow::Borrowed(trimmed)
    }
}

/// The schema type that matches a value the core already sent, so both sources of type information
/// can be answered by ONE dispatch below.
fn field_type_of(v: &FieldValue) -> StrategyFieldType {
    match v {
        FieldValue::Bool(_) => StrategyFieldType::Bool,
        FieldValue::Int32(_) => StrategyFieldType::Int32,
        FieldValue::Int64(_) => StrategyFieldType::Int64,
        FieldValue::UInt32(_) => StrategyFieldType::UInt32,
        FieldValue::UInt64(_) => StrategyFieldType::UInt64,
        FieldValue::Byte(_) => StrategyFieldType::Byte,
        FieldValue::Word(_) => StrategyFieldType::Word,
        FieldValue::Double(_) => StrategyFieldType::Double,
        FieldValue::Single(_) => StrategyFieldType::Single,
        FieldValue::String(_) => StrategyFieldType::String,
    }
}

/// Builds a `FieldValue` from a UI string according to the field TYPE, preferring the type of the
/// value the core last sent, then the schema type, then string.
///
/// `None` means the text is NOT a value of that type — the caller must then leave the field alone
/// rather than send something the user never typed. This function used to answer `0` for anything
/// unparsable, and that zero went to the core as a real edit: a comma, a stray `%`, a fraction in
/// an integer field all silently became "no distance", "no stop", "no size", and the core answered
/// with its own default. Out of range is rejected for the same reason, instead of the `as` casts
/// that wrapped 300 into a byte field as 44.
///
/// Bool and String stay total: a checkbox has only two states, and any text is a valid string.
pub fn fv_from_str(
    existing: Option<&FieldValue>,
    stype: Option<StrategyFieldType>,
    s: &str,
) -> Option<FieldValue> {
    let b = || {
        matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "yes" | "true" | "1" | "on"
        )
    };
    let i = || num_text(s).parse::<i64>().ok();
    let u = || num_text(s).parse::<u64>().ok();
    // Two ways a float parse produces a number nobody typed, and both end in the silent zero this
    // function exists to stop: `1e400` becomes `inf` and `1e-400` becomes `0.0`, neither of them an
    // error. So a result of zero is only accepted from text that actually spells zero.
    let f = || {
        num_text(s)
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .filter(|v| *v != 0.0 || !s.bytes().any(|c| c.is_ascii_digit() && c != b'0'))
    };
    // `as f32` underflows a small but perfectly good f64 straight to zero — the same defect one
    // type down, so the cast is checked rather than trusted.
    let single = || {
        f().and_then(|v| {
            let narrowed = v as f32;
            (narrowed.is_finite() && (narrowed != 0.0 || v == 0.0)).then_some(narrowed)
        })
    };
    match existing.map(field_type_of).or(stype) {
        Some(StrategyFieldType::Bool) => Some(FieldValue::Bool(b())),
        Some(StrategyFieldType::Int32) => i()
            .and_then(|v| i32::try_from(v).ok())
            .map(FieldValue::Int32),
        Some(StrategyFieldType::Int64) => i().map(FieldValue::Int64),
        Some(StrategyFieldType::UInt32) => u()
            .and_then(|v| u32::try_from(v).ok())
            .map(FieldValue::UInt32),
        Some(StrategyFieldType::UInt64) => u().map(FieldValue::UInt64),
        Some(StrategyFieldType::Byte) => {
            u().and_then(|v| u8::try_from(v).ok()).map(FieldValue::Byte)
        }
        Some(StrategyFieldType::Word) => u()
            .and_then(|v| u16::try_from(v).ok())
            .map(FieldValue::Word),
        Some(StrategyFieldType::Double) => f().map(FieldValue::Double),
        Some(StrategyFieldType::Single) => single().map(FieldValue::Single),
        _ => Some(FieldValue::String(s.to_string())),
    }
}

/// One schema field the paste filter and the adjustment diff can hold after the schema borrow ends.
///
/// `visible_ordinals` is the raw kind list `StrategySchemaField::visible_strategy_kinds` reports.
/// A paste accepts the field only when the strategy's kind is in that list. The diff uses the same
/// list the way moonproto's `field_matches` does: a value missing on one side equals the schema
/// default only when the field is visible for that side's kind.
pub struct KnownStrategyField {
    pub name: String,
    pub type_id: StrategyFieldType,
    pub default_value: Option<FieldValue>,
    pub visible_ordinals: Vec<u8>,
}

/// MoonBot export keys that are bookkeeping, not strategy parameters.
///
/// `Active` is the checkbox and `FVersion` is the export format. Neither is a schema field, and
/// naming them on the info line would make every paste look like it dropped a parameter.
fn moonbot_service_key(key: &str) -> bool {
    key.eq_ignore_ascii_case("Active") || key.eq_ignore_ascii_case("FVersion")
}

/// Schema fields, in schema order, with the kinds each one is visible for.
pub fn known_fields(schema: &StrategySchema) -> Vec<KnownStrategyField> {
    schema
        .fields
        .iter()
        .map(|field| KnownStrategyField {
            name: field.name.clone(),
            type_id: field.type_id,
            default_value: field.default_value.clone(),
            visible_ordinals: field
                .visible_strategy_kinds()
                .map(|kind| kind.ordinal())
                .collect(),
        })
        .collect()
}

/// The schema field `key` names, preferring an exact spelling over an ASCII case-insensitive one.
///
/// MoonBot's grid writes `BuyPrice` for a field the schema calls `buyPrice`. The lookup has to
/// find that field, and the caller then stores it under the schema's own spelling: the wire writer
/// and `field_matches` both compare names with `==`.
fn paste_slot<'a>(known: &'a [KnownStrategyField], key: &str) -> Option<&'a KnownStrategyField> {
    known.iter().find(|field| field.name == key).or_else(|| {
        known
            .iter()
            .find(|field| field.name.eq_ignore_ascii_case(key))
    })
}

/// Convert `(name, text)` pairs into strategy fields, dropping any the core could not be sent.
///
/// Shared by the create and restore paths, which differ only in what they call the strategy in the
/// log. An unparsable field is OMITTED rather than zeroed: the core then gives it the default it
/// stands behind, which for a field whose schema carries no non-zero default is the same zero the
/// writer would have skipped anyway. Empty text is that very case rather than a defect —
/// `ops::default_fields` spells "no schema default" as an empty string — so it passes silently,
/// while text that means something and cannot be read does say so.
///
/// When `schema` is present, a key is sent only if a field visible for `kind` answers to it, and
/// it is stored under that field's schema spelling. MoonBot service keys (`Active`, `FVersion`)
/// are dropped at debug; every other dropped key is named once, on one info line. Without a schema
/// there is nothing to match against, so the pairs pass through under the spelling they arrived
/// with — dropping them would send an empty strategy and the core would fill every field with its
/// default.
///
/// Args:
///     schema: Live strategy schema, or `None` before the core has sent one.
///     kind: Kind of the strategy being created or restored.
///     pairs: Incoming `name=text` fields, in paste order.
///     label: Core label used in the log.
///     what: Short phrase naming the strategy, already including the verb (`create strategy 4`).
///
/// Returns:
///     Fields safe to put on the snapshot. Never includes a name the schema does not show for
///     `kind` when `schema` is `Some`.
pub fn fields_from_text(
    schema: Option<&StrategySchema>,
    kind: StrategyKind,
    pairs: &[(String, String)],
    label: impl Display,
    what: &str,
) -> StrategyFields {
    match schema {
        Some(schema) => fields_from_known(&known_fields(schema), kind, pairs, label, what),
        None => fields_from_untyped(pairs, label, what),
    }
}

/// Pass pairs through when no schema can say which names exist.
fn fields_from_untyped(
    pairs: &[(String, String)],
    label: impl Display,
    what: &str,
) -> StrategyFields {
    let mut fields = StrategyFields::new();
    for (name, val) in pairs {
        match fv_from_str(None, None, val) {
            Some(value) => {
                fields.insert(name.as_str(), value);
            }
            None if !val.trim().is_empty() => log::warn!(
                "core {} {what}: field {name} omitted, {val:?} is not a value of its type",
                label
            ),
            None => {}
        }
    }
    fields
}

/// Keep the pairs a visible schema field answers to, under that field's own spelling.
fn fields_from_known(
    known: &[KnownStrategyField],
    kind: StrategyKind,
    pairs: &[(String, String)],
    label: impl Display,
    what: &str,
) -> StrategyFields {
    let mut fields = StrategyFields::new();
    let mut taken: Vec<String> = Vec::new();
    let mut dropped: Vec<String> = Vec::new();
    let mut service: Vec<String> = Vec::new();
    for (name, val) in pairs {
        let Some(slot) =
            paste_slot(known, name).filter(|slot| slot.visible_ordinals.contains(&kind.ordinal()))
        else {
            if moonbot_service_key(name) {
                service.push(name.clone());
            } else {
                dropped.push(name.clone());
            }
            continue;
        };
        if taken.iter().any(|seen| seen == &slot.name) {
            dropped.push(name.clone());
            continue;
        }
        match fv_from_str(None, Some(slot.type_id), val) {
            Some(value) => {
                taken.push(slot.name.clone());
                fields.insert(slot.name.as_str(), value);
            }
            None if !val.trim().is_empty() => log::warn!(
                "core {} {what}: field {name} omitted, {val:?} is not a value of its type",
                label
            ),
            None => {}
        }
    }
    if !dropped.is_empty() {
        log::info!(
            "core {} {what}: dropped fields the schema does not show: {}",
            label,
            dropped.join(", ")
        );
    }
    if !service.is_empty() {
        log::debug!(
            "core {} {what}: dropped Moonbot service fields: {}",
            label,
            service.join(", ")
        );
    }
    fields
}

/// The edits of one strategy the core can store, under the schema's own spelling.
///
/// A name the schema does not show for the strategy's kind is never written by the core: a spot
/// core's schema has no `MaxLeverage` or `MarkPriceMin`, a TopMarket strategy no mark-price bounds.
/// Patched onto the snapshot anyway, such a name is absent from the echo, and moonproto's
/// `field_matches` reads that as the core having saved something else — the whole strategy
/// resolves `Adjusted` although every field it can hold was written (#1160). So it is not sent.
/// Without a schema nothing can be judged, and every pair passes as sent.
///
/// Args:
///     schema: Live strategy schema, or `None` before the core has sent one.
///     kind: Kind the strategy has once this edit lands — the new one when it sets `SignalType`.
///     changes: `(name, text)` pairs as the caller sent them.
///
/// Returns:
///     The pairs to apply, renamed to the schema's spelling, and the names left out.
pub fn storable_edits<'a>(
    schema: Option<&StrategySchema>,
    kind: StrategyKind,
    changes: &'a [(String, String)],
) -> (Vec<(String, &'a str)>, Vec<&'a str>) {
    let Some(schema) = schema else {
        return (
            changes
                .iter()
                .map(|(name, val)| (name.clone(), val.as_str()))
                .collect(),
            Vec::new(),
        );
    };
    storable_known(&known_fields(schema), kind, changes)
}

/// [`storable_edits`] against the schema's fields once they are read out.
fn storable_known<'a>(
    known: &[KnownStrategyField],
    kind: StrategyKind,
    changes: &'a [(String, String)],
) -> (Vec<(String, &'a str)>, Vec<&'a str>) {
    let mut kept = Vec::new();
    let mut dropped = Vec::new();
    for (name, val) in changes {
        match paste_slot(known, name).filter(|slot| slot.visible_ordinals.contains(&kind.ordinal()))
        {
            Some(slot) => kept.push((slot.name.clone(), val.as_str())),
            None => dropped.push(name.as_str()),
        }
    }
    (kept, dropped)
}

/// Zero moonproto uses when a schema field has no explicit default.
///
/// `field_matches` does `default_value.or_else(zero_for_type_id)`. The zero helper is crate-private
/// on moonproto, and the public `StrategyFieldType` is that same type id with the flag bits already
/// cleared, so this table is the copy the terminal can call.
pub fn zero_for_type(type_id: StrategyFieldType) -> Option<FieldValue> {
    Some(match type_id {
        StrategyFieldType::Bool => FieldValue::Bool(false),
        StrategyFieldType::Int32 => FieldValue::Int32(0),
        StrategyFieldType::Int64 => FieldValue::Int64(0),
        StrategyFieldType::UInt32 => FieldValue::UInt32(0),
        StrategyFieldType::UInt64 => FieldValue::UInt64(0),
        StrategyFieldType::Byte => FieldValue::Byte(0),
        StrategyFieldType::Word => FieldValue::Word(0),
        StrategyFieldType::Double => FieldValue::Double(0.0),
        StrategyFieldType::Single => FieldValue::Single(0.0),
        StrategyFieldType::String => FieldValue::String(String::new()),
        StrategyFieldType::Unknown(_) => return None,
    })
}

/// Returns the user-visible name of a strategy, or `strat <id>` when the core sent none.
///
/// The serializer does NOT transmit a field equal to its schema default, so an unnamed strategy
/// arrives with no `StrategyName` at all; an explicitly emptied name arrives as `""`. Both are the
/// same thing to a reader, so both take the identifier fallback — a strategy always has an id, and
/// a blank label in a table or on a detect card names nothing.
pub fn strat_display_name(s: &StrategySnapshot) -> String {
    s.strategy_name()
        .filter(|n| !n.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| strat_id_name(s.strategy_id))
}

/// Names a strategy by the one thing it always has.
pub fn strat_id_name(strategy_id: u64) -> String {
    format!("strat {strategy_id}")
}

/// Whether a core strategy kind is internal-only and must not be offered as a user choice.
///
/// The ordinal remains in schemas and saved snapshots; this gates only creation, paste, and filters.
pub fn strategy_kind_is_hidden(ordinal: u8) -> bool {
    ordinal == moonproto::StrategyKind::CHART_WALL.ordinal()
}

/// Whether a strategy kind name denotes the internal-only Chart Wall kind.
pub fn hidden_kind_name(value: &str) -> bool {
    let value = value.trim();
    value.eq_ignore_ascii_case("ChartWall") || value.eq_ignore_ascii_case("Chart Wall")
}

/// Returns the Moonbot strategy type (kind) for a `StrategyKind` ordinal.
///
/// Public because `OrderRow::strat` carries the kind only as this name: a reader classifying an
/// order by kind (the Orders panel's origin filter) compares against this producer's output
/// instead of keeping a second copy of the literal.
pub fn strat_kind_name(ordinal: u8) -> &'static str {
    match ordinal {
        0 => "Unknown",
        1 => "Telegram",
        2 => "Drops",
        3 => "Walls",
        4 => "Volumes",
        5 => "PumpDetection",
        6 => "MoonShot",
        7 => "V Lite",
        8 => "Delta",
        9 => "Waves",
        10 => "Combo",
        11 => "UDP",
        12 => "Manual",
        13 => "MoonStrike",
        14 => "New Listing",
        15 => "Liquidations",
        16 => "TopMarket",
        17 => "EMA",
        18 => "Spread",
        19 => "Unknown",
        20 => "MoonHook",
        21 => "Activity",
        22 => "Alerts",
        23 => "Watcher",
        _ => "?",
    }
}

/// Maps a `SignalType` field value to a strategy-kind (`StrategyKind`) ordinal. In Moonbot, a
/// strategy's type (kind) is its SignalType, but the snapshot stores the kind in a separate `kind`
/// byte rather than a field. Editing the field alone therefore does not change the kind, so map
/// the string to an ordinal and rebuild the snapshot consistently. First match the authoritative
/// kind names from the core schema, then fall back to our hard-coded names. No match means `None`
/// (leave the kind unchanged).
pub fn signaltype_to_kind_ordinal(schema: Option<&StrategySchema>, value: &str) -> Option<u8> {
    let v = value.trim();
    if v.is_empty() {
        return None;
    }
    if let Some(s) = schema {
        if let Some(k) = s.kinds.iter().find(|k| k.name.eq_ignore_ascii_case(v)) {
            return Some(k.ordinal());
        }
    }
    (0u8..=23).find(|o| strat_kind_name(*o).eq_ignore_ascii_case(v))
}

#[cfg(test)]
mod tests;
