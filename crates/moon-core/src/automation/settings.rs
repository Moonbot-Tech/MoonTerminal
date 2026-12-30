//! Full safe-share reads and exact-field patches use ActiveLib's own catalog and typed values.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use anyhow::{Context, Result, ensure};
use moonproto::shared_config::SharedConfig;
use serde_json::{Value, json};

use crate::session::SessionManager;

impl SessionManager {
    /// Read current values and matching schema entries without projecting through UI settings;
    /// `compact` skips per-field schema expansion when a caller already knows the settings.
    pub fn automation_settings_view(
        &self,
        core: u64,
        field: Option<&str>,
        offset: usize,
        compact: bool,
    ) -> Result<Value> {
        let config = self
            .automation_client(core)?
            .settings()
            .build_shared_config()?;
        read(&config, field, offset, compact)
    }
}

/// Settings an AI client may read and never write, whatever its permissions.
///
/// `ignore_protection` turns off the core's order protection. Moonbot itself makes its owner type a
/// refusal of technical support before it sets the value, and a patch would skip that.
const OWNER_ONLY: [&str; 1] = ["trading.orders_control.ignore_protection"];

/// What a changed setting can do to real trades, by field path; a path ending in `.` or `_` covers
/// everything under it. The names alone do not say it: `sell_all_on_ping` reads like a preference.
/// The texts name what the setting decides, not a direction: a patch may turn it either way.
const WARNINGS: [(&str, &[&str]); 9] = [
    (
        "Automatic entries: decides which signals the core buys by itself, or whether it may.",
        &["signals.", "trading.manual_mode", "trading.dont_buy_"],
    ),
    (
        "Fee token: the core may buy it with the account's funds.",
        &["trading.auto_buy_bnb", "trading.auto_buy_bnb_"],
    ),
    (
        "Entries: changes which coins the core may enter, how many orders it holds, or at what price.",
        &[
            "trading.max_orders",
            "trading.unlimited_orders",
            "trading.coins_black_list_text",
            "trading.use_coins_black_list",
            "trading.use_moon_bl",
            "trading.x_ask",
            "trading.use_current_ask",
            "trading.pending_orders_",
        ],
    ),
    (
        "Order size: later orders that use the core's default amount change with it.",
        &[
            "trading.play_with",
            "trading.use_manual_balance",
            "trading.fixed_trade_balance",
            "trading.auto_reduce_order",
        ],
    ),
    (
        "Leverage and margin: the core may change leverage or margin mode on the exchange, or borrow.",
        &[
            "trading.auto_manage_lev.",
            "trading.auto_lev_control",
            "trading.auto_lower_lev",
            "trading.moonbot_config.auto_margin_",
        ],
    ),
    (
        "Exits: changes the stop, trailing or sell target of orders that follow the core's own settings.",
        &[
            "trading.panic_if_price_drop",
            "trading.price_drop_level",
            "trading.vol_drop_level",
            "trading.trailing_",
            "trading.x_sell",
            "trading.x_sell_scalp",
            "trading.x_t_mode",
            "trading.fixed_sell_",
            "trading.g_take_profit",
            "trading.use_g_take_profit",
            "trading.use_lev_for_take",
            "trading.use_stop_market",
            "trading.sell_auto_move",
            "trading.auto_sell_partial",
            "trading.random_price",
            "trading.ignore_strat_sell_price",
        ],
    ),
    (
        "Start, stop and protection: may decide when the core trades, stops, resumes, updates or closes every position. A threshold the market already meets can act at once.",
        &[
            "trading.auto_start.",
            "trading.auto_start_2.restart_on_market",
            "trading.auto_start_2.btc_",
            "trading.auto_start_2.market_higher_then",
            "trading.auto_start_2.cancel_buys_on_exit",
            "trading.orders_control.",
            "trading.h_pos_",
        ],
    ),
    (
        "Trust management: affects the bots linked to this one, which may belong to other people.",
        &["trading.tm_"],
    ),
    (
        "Publication: decides which screenshots of real trades leave the core, Moonbot's public service included.",
        &["trading.send_shots_config."],
    ),
];

/// Said of a trading setting that no rule of [`WARNINGS`] names, so that a field the SDK adds is
/// never passed over in silence.
const UNNAMED: &str =
    "This setting may affect real trades. Read its MoonDoc entry before applying.";

/// The settings under `signals.` and `trading.` that only draw, sound, log or remember a view.
const VIEW_ONLY: [&str; 34] = [
    "signals.signal_sound",
    "signals.signal_sound_2",
    "signals.play_signal_sound",
    "signals.play_sell_alert",
    "signals.sell_alert_level",
    "signals.buy_signal_sound",
    "signals.play_buy_alert",
    "signals.buy_alert_level",
    "signals.show_cross",
    "signals.auto_show_on_signal",
    "signals.base_vol_",
    "signals.last_used_order_type",
    "signals.full_screen_prevent_signals",
    "signals.use_last_detect_caption",
    "signals.strats_filter",
    "signals.news_tags_filter",
    "signals.news_tokens_filter",
    "trading.log_level",
    "trading.auto_delete_logs",
    "trading.fav_markets",
    "trading.price_range",
    "trading.x9_mode",
    "trading.show_order_comment",
    "trading.chart_",
    "trading.draw_",
    "trading.pending_buy_price",
    "trading.fixed_balance_warning",
    "trading.iceberg_click_count",
    "trading.report_config.",
    "trading.alert_config.",
    "trading.spot_config.",
    "trading.cashback_settings.",
    "trading.transfer_config.",
    "trading.arb_view_config.",
];

/// Whether a rule of [`WARNINGS`] or [`VIEW_ONLY`] names `path`.
fn covers(rule: &str, path: &str) -> bool {
    path == rule || (rule.ends_with(['.', '_']) && path.starts_with(rule))
}

/// The warnings of the fields that really change, in the order of [`WARNINGS`].
fn warnings(before: &BTreeMap<String, Value>, after: &BTreeMap<String, Value>) -> Vec<Value> {
    let mut left: Vec<&String> = after
        .iter()
        .filter(|(path, value)| before.get(*path) != Some(*value))
        .map(|(path, _)| path)
        .filter(|path| path.starts_with("signals.") || path.starts_with("trading."))
        .filter(|path| !VIEW_ONLY.iter().any(|rule| covers(rule, path)))
        .collect();
    let mut told = Vec::new();
    for (effect, rules) in WARNINGS {
        let (fields, rest): (Vec<_>, Vec<_>) =
            (left.into_iter()).partition(|path| rules.iter().any(|rule| covers(rule, path)));
        left = rest;
        if !fields.is_empty() {
            told.push(json!({"effect":effect,"fields":fields}));
        }
    }
    if !left.is_empty() {
        told.push(json!({"effect":UNNAMED,"fields":left}));
    }
    told
}

/// Compile the static SDK catalog once; no dependency is inferred from similarly named UI fields.
fn catalog() -> &'static BTreeMap<String, Value> {
    static CATALOG: LazyLock<BTreeMap<String, Value>> = LazyLock::new(|| {
        let schema = SharedConfig::json_schema();
        let mut fields = BTreeMap::new();
        flatten(&schema, &schema, "", &mut fields);
        for path in OWNER_ONLY {
            if let Some(schema) = fields.get_mut(path) {
                schema["readOnly"] = json!(true);
            }
        }
        fields
    });
    &CATALOG
}

/// Follow local schema references and emit only fields that can be read or patched as a unit.
fn flatten(root: &Value, schema: &Value, prefix: &str, fields: &mut BTreeMap<String, Value>) {
    let schema = inline(root, schema);
    if let Some(properties) = schema["properties"].as_object() {
        for (name, schema) in properties {
            let path = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}.{name}")
            };
            flatten(root, schema, &path, fields);
        }
    } else {
        fields.insert(prefix.into(), schema);
    }
}

/// Inline the non-recursive config catalog so a returned field's array item schema is self-contained.
fn inline(root: &Value, schema: &Value) -> Value {
    match schema {
        Value::Object(object) => {
            let mut value = object
                .get("$ref")
                .and_then(Value::as_str)
                .and_then(|reference| reference.strip_prefix('#'))
                .and_then(|pointer| root.pointer(pointer))
                .map(|target| inline(root, target))
                .unwrap_or_else(|| json!({}));
            for (name, child) in object
                .iter()
                .filter(|(name, _)| name.as_str() != "$ref" && name.as_str() != "$defs")
            {
                value[name] = inline(root, child);
            }
            value
        }
        Value::Array(values) => {
            Value::Array(values.iter().map(|value| inline(root, value)).collect())
        }
        value => value.clone(),
    }
}

/// Resolve exact Rust catalog paths; arrays are replaced as a whole and are never indexed as objects.
pub(crate) fn field<'a>(values: &'a Value, path: &str) -> Result<&'a Value> {
    path.split('.').try_fold(values, |value, part| {
        value
            .as_object()
            .and_then(|object| object.get(part))
            .with_context(|| format!("unknown setting: {path}"))
    })
}

/// Current values are distinct from schema defaults and retain a source catalog version.
fn read(
    config: &SharedConfig,
    selected: Option<&str>,
    offset: usize,
    compact: bool,
) -> Result<Value> {
    ensure!(
        selected.is_none() || offset == 0,
        "field selects one exact setting; omit offset"
    );
    if let Some(path) = selected.filter(|path| !catalog().contains_key(*path)) {
        let parent = path.rsplit_once('.').map(|(parent, _)| parent);
        let nearby = catalog()
            .keys()
            .filter(|known| {
                parent.is_some_and(|parent| {
                    known
                        .rsplit_once('.')
                        .is_some_and(|(group, _)| group == parent)
                })
            })
            .take(8)
            .map(String::as_str)
            .collect::<Vec<_>>();
        anyhow::bail!(
            "unknown SDK setting path {path:?}. Read settings_read with compact=true and no field to discover exact paths. Catalogue examples: {}",
            if nearby.is_empty() {
                catalog()
                    .keys()
                    .take(5)
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            } else {
                nearby.join(", ")
            }
        );
    }
    let values = config.json_values()?;
    let fields: Vec<_> = catalog()
        .iter()
        .filter(|(path, _)| selected.is_none_or(|wanted| wanted == path.as_str()))
        .skip(offset)
        .take(40)
        .map(|(path, schema)| {
            let mut row = json!({"path":path,"value":field(&values,path)?});
            if !compact {
                row["schema"] = schema.clone();
            }
            Ok(row)
        })
        .collect::<Result<_>>()?;
    Ok(
        json!({"source":"ActiveLib core safe-share snapshot","core_config_version":config.core_config_version(),
        "fields":fields,"has_more":selected.is_none() && offset.saturating_add(fields.len()) < catalog().len(),"next_offset":offset.saturating_add(fields.len()),"total_fields":catalog().len(),
        "contract":"Types and field paths come from the SDK; MoonDoc supplies units and dependencies. JSON null represents a nonfinite core number, not a value to copy into a patch. On an optional field (such as trading.auto_start_2.cancel_buys_on_exit) null means the core's full snapshot omitted it because its build predates the field; such a core can also read false here once its compact settings arrive, does not act on the setting, and is not changed by patching it. Preserve unknown fields. A schema default is not a core value. UI-only preferences do not imply a working headless feature."}),
    )
}

/// Preview only the fields being changed; unrelated updates do not invalidate the operation.
pub(crate) fn preview(config: &SharedConfig, changes: &BTreeMap<String, Value>) -> Result<Value> {
    ensure!(
        !changes.is_empty() && changes.len() <= 64,
        "patch requires 1..64 exact fields"
    );
    // Dispatch builds the preview again, so this holds for a send as well.
    if let Some(path) = OWNER_ONLY.iter().find(|path| changes.contains_key(**path)) {
        anyhow::bail!(
            "{path} is not available to AI clients: it turns the core's order protection off. Only the owner changes it, in MoonTerminal or Moonbot."
        );
    }
    let before = config.json_values()?;
    let after = config.patch_json(changes)?.json_values()?;
    let mut old_values = BTreeMap::new();
    let mut new_values = BTreeMap::new();
    for name in changes.keys() {
        ensure!(name.len() <= 256, "setting path is too long");
        old_values.insert(name.clone(), field(&before, name)?.clone());
        new_values.insert(name.clone(), field(&after, name)?.clone());
    }
    Ok(
        json!({"before":old_values,"after":new_values,"warnings":warnings(&old_values,&new_values),"core_config_version":config.core_config_version(),
        "limits":"The core imports a full safe-share snapshot, without a server-side CAS or transaction. Station reapplies only these fields to its fresh base. Other terminals can still race after dispatch. Observe every changed field after submission."}),
    )
}

/// Compare the requested fields on a later full echo; compact overlays are not confirmation.
pub(crate) fn matches(config: &SharedConfig, expected: &Value) -> Result<bool> {
    let values = config.json_values()?;
    let expected = expected
        .as_object()
        .context("expected settings must be an object")?;
    for (path, expected) in expected {
        if field(&values, path)? != expected {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests;
