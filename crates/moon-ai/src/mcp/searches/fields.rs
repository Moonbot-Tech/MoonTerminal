//! What the searches for better values of a strategy's fields share: the fields with the values to
//! try, and how an answer is told.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, bail, ensure};
use moon_core::automation::backtest::Scope;
use moon_core::db::metrics::Tally;
use moon_core::db::tuner::ticks::known_fields::{range_spans, schema_defaults};
use moon_core::db::tuner::ticks::params::range::{
    Grids, MAX_STEPS, MIN_STEPS, RangeError, TickRange, resolve_field, steps_of,
};
use moon_core::db::tuner::ticks::params::{ParamKind, TickParam};
use moon_core::db::tuner::ticks::search::{Candidate, MIN_SEARCH_DEALS, SearchMiss};
use moon_core::feed::strategy_deps::FieldDeps;
use moon_core::feed::types::{SchemaField, StrategySchemaModel};
use serde::Deserialize;
use serde_json::{Value, json};

/// A field to search, over the range the page would take unless one is given.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::mcp) struct Field {
    pub(in crate::mcp) name: String,
    from: Option<f64>,
    to: Option<f64>,
    step: Option<f64>,
}

/// What a result is counted in.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(in crate::mcp) enum Metric {
    #[default]
    Money,
    Percent,
}

/// The share of the period held back, per cent.
pub(in crate::mcp) fn default_holdout() -> u32 {
    30
}

/// What a result is counted in, in words.
pub(in crate::mcp) fn counted_in(metric: Metric, scope: &Scope) -> String {
    match metric {
        Metric::Money => {
            (scope.currency.clone()).unwrap_or_else(|| "the core's quote currency".to_owned())
        }
        Metric::Percent => "per cent of what is spent".to_owned(),
    }
}

/// The arguments every such search takes, by their names.
pub(in crate::mcp) fn common_schema() -> Value {
    let number = json!({"type":"number"});
    json!({
        "fields":{"type":"array","minItems":1,"maxItems":24,"items":{"type":"object","properties":{
            "name":{"type":"string","minLength":1,"maxLength":128},"from":number,"to":number,"step":number},
            "required":["name"],"additionalProperties":false}},
        "metric":{"enum":["money","percent"]},
        "holdout_pct":{"type":"integer","minimum":10,"maximum":50},
        "min_trades":{"type":"integer","minimum":1,"maximum":100_000},
        "restarts":{"type":"integer","minimum":1,"maximum":200},
        "passes":{"type":"integer","minimum":1,"maximum":100},
        "steps":{"type":"integer","minimum":MIN_STEPS,"maximum":MAX_STEPS},
        "seed":{"type":"string","pattern":"^[0-9]{1,20}$"},
    })
}

/// A seed as the arguments tell it: JSON numbers lose the last digits of a `u64`.
pub(in crate::mcp) fn seed_of(text: Option<&str>) -> Result<Option<u64>> {
    text.map(str::parse)
        .transpose()
        .context("seed must be a decimal unsigned integer")
}

/// What is searched and how: the fields with their candidate values.
pub(in crate::mcp) struct Fields {
    /// Every field of the kind a run reads: a switch the search turns on brings the numbers behind
    /// it, asked for or not.
    pub(in crate::mcp) all: Vec<&'static TickParam>,
    /// Those asked for, in their order, and the rest, which are held.
    pub(in crate::mcp) knobs: Vec<&'static TickParam>,
    pub(in crate::mcp) locked: HashSet<String>,
    pub(in crate::mcp) grids: Grids,
    pub(in crate::mcp) defaults: HashMap<String, f64>,
}

/// The fields asked for with their candidate values, by the core's live schema.
///
/// Args:
///     asked: What is to be searched.
///     steps: How many values a range is cut into.
///     own: The strategy's fields as they are saved.
///     knob_of: The knob a field of a schema section is searched by, where it changes the outcome.
pub(in crate::mcp) fn fields_of(
    asked: &[Field],
    steps: Option<u32>,
    schema: &StrategySchemaModel,
    kind: &str,
    own: &HashMap<String, String>,
    knob_of: impl Fn(&str, &SchemaField) -> Option<&'static TickParam>,
) -> Result<Fields> {
    let sections = (schema.kinds.iter())
        .find(|known| known.name.eq_ignore_ascii_case(kind))
        .map(|known| &known.sections)
        .with_context(|| format!("the core's schema has no kind {kind}"))?;
    let mut knobs: Vec<&'static TickParam> = Vec::new();
    for field in asked {
        let found = (sections.iter())
            .flat_map(|section| section.fields.iter().map(move |known| (section, known)))
            .find(|(_, known)| known.name.eq_ignore_ascii_case(&field.name));
        let (section, known) =
            found.with_context(|| format!("{kind} has no field {}", field.name))?;
        let Some(knob) = knob_of(&section.title, known) else {
            bail!(
                "{} is no number, switch or choice that changes the result",
                field.name
            );
        };
        ensure!(
            !knobs.iter().any(|before| before.key == knob.key),
            "{} is named twice",
            field.name
        );
        let ranged = field.from.or(field.to).or(field.step).is_some();
        ensure!(
            knob.kind == ParamKind::Num || !ranged,
            "{} is a switch or a choice and takes no range",
            field.name
        );
        knobs.push(knob);
    }
    let mut all: Vec<(&'static TickParam, bool)> = Vec::new();
    for section in sections {
        for known in &section.fields {
            let Some(knob) = knob_of(&section.title, known) else {
                continue;
            };
            if !all.iter().any(|(before, _)| before.key == knob.key) {
                all.push((knob, known.type_name.starts_with("Int")));
            }
        }
    }
    let defaults = schema_defaults(schema);
    let numbers: Vec<&'static str> = (all.iter())
        .filter(|(knob, _)| knob.kind == ParamKind::Num)
        .map(|(knob, _)| knob.key)
        .collect();
    let kinds = [kind.to_owned()];
    let spans = range_spans(&numbers, &kinds, &[own], &defaults, &FieldDeps::load());
    let typed = |knob: &TickParam| {
        let at = knobs.iter().position(|asked| asked.key == knob.key)?;
        let Field { from, to, step, .. } = asked[at];
        Some(TickRange { from, to, step })
    };
    let mut grids = Grids::default();
    for &(knob, integer) in all.iter().filter(|(knob, _)| knob.kind == ParamKind::Num) {
        let typed = typed(knob);
        let range = typed.unwrap_or_default();
        let steps = steps_of(steps);
        let resolved = resolve_field(knob.key, spans.get(knob.key), &range, integer, steps);
        if typed.is_some() {
            if let Some(error) = resolved.error {
                bail!("{}: {}", knob.key, wrong_range(error));
            }
            ensure!(
                resolved.points.len() > 1,
                "{} has no other value to try: give from, to and step",
                knob.key
            );
        }
        if !resolved.points.is_empty() {
            grids.insert(knob.key, resolved.points);
        }
    }
    let locked = (all.iter())
        .filter(|(knob, _)| !knobs.iter().any(|asked| asked.key == knob.key))
        .map(|(knob, _)| knob.key.to_owned())
        .collect();
    Ok(Fields {
        all: all.into_iter().map(|(knob, _)| knob).collect(),
        knobs,
        locked,
        grids,
        defaults,
    })
}

pub(in crate::mcp) fn wrong_range(error: RangeError) -> String {
    match error {
        RangeError::Inverted => "from is above to",
        RangeError::BadStep => "step must be above zero",
        RangeError::TooMany => return format!("the range has more than {MAX_STEPS} steps"),
        RangeError::NoEdges => "give from and to: no strategy tells a range for it",
    }
    .to_owned()
}

/// The candidate values of a field, as they were tried.
pub(in crate::mcp) fn grid_of(knob: &TickParam, grids: &Grids) -> Value {
    match knob.kind {
        ParamKind::Num => {
            let values = grids.values(knob);
            json!({"field":knob.key,"from":values.first(),"to":values.last(),"values":values.len()})
        }
        ParamKind::Bool => json!({"field":knob.key,"choices":["NO","YES"]}),
        ParamKind::Enum(choices) => json!({"field":knob.key,"choices":choices}),
    }
}

/// Why a search has no answer.
///
/// Args:
///     of: What it learns on, in the plural.
pub(in crate::mcp) fn missed(miss: &SearchMiss, of: &str) -> String {
    match miss {
        SearchMiss::Nothing => "nothing was searched before it was stopped".into(),
        SearchMiss::Floor => "no values kept as many trades as they must".into(),
        SearchMiss::Corridor => {
            "no values kept MShotPriceMin below MShotPrice as the strategy has them".into()
        }
        SearchMiss::UnknownTake => "the take of some trade is not known".into(),
        SearchMiss::Risk => "no values kept the risk within its limits".into(),
        SearchMiss::Unclosed => "no values closed every trade".into(),
        SearchMiss::TooFew { n } => format!(
            "{n} {of} are too few to search on, at least {MIN_SEARCH_DEALS} are needed; choose more of them, by a longer period for one"
        ),
    }
}

/// The figures of some trades.
pub(in crate::mcp) fn tally(tally: &Tally) -> Value {
    let round = |value: f64| (value * 1e4).round() / 1e4 + 0.0;
    json!({"trades":tally.n,"net":round(tally.profit),"winrate_pct":round(tally.winrate()),
        "max_drawdown":round(tally.max_dd)})
}

/// Values beside those the strategy has.
pub(in crate::mcp) fn changed(values: &[(String, String)], own: &HashMap<String, String>) -> Value {
    let was = |name: &str| {
        let held = own.iter().find(|(key, _)| key.eq_ignore_ascii_case(name));
        held.map(|(_, value)| value)
    };
    (values.iter())
        .map(|(name, value)| json!({"field":name,"value":value,"saved":was(name)}))
        .collect()
}

/// Values that earn more on the trades they closed but leave some open.
///
/// Args:
///     of: The name of the count they are left open of.
pub(in crate::mcp) fn candidate(
    other: &Candidate,
    own: &HashMap<String, String>,
    of: &str,
) -> Value {
    json!({"values":changed(&other.values, own),"train":tally(&other.train),"open":other.open,
        of:other.deals})
}

#[cfg(test)]
mod tests;
