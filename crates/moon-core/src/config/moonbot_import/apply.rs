//! Applies SELECTED [`MoonBotImportPlan`] items to an `AppConfig` draft copy.
//! Local settings only: terminal (UI theme, hotkeys), chart/lines (colors), and the group-local
//! manual-trading generation applied through target cores. Nothing here reaches a core: the
//! sizes and percentages land in the group's own set, once, and the cores read them from there
//! the way they read a toolbar edit.
//!
//! The function mutates the supplied config IN MEMORY and writes nothing to disk. The Save button
//! calls `AppConfig::save()` (spec section 12). Daily recovery snapshots remain independent of the
//! number of edits applied by one import.

use std::collections::HashSet;

use super::plan::{MoonBotImportPlan, PlannedValue, SettingChange};
use super::preview::PreviewValue;
use crate::config::hotkeys::HotkeysConfig;
use crate::config::{AppConfig, UiThemeMode};

/// Application result: how many items were applied and which ids were unrecognized.
///
/// The unrecognized list is a bug guard and is normally empty. This does not panic, so one
/// item cannot abort the entire application operation.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ApplyOutcome {
    pub applied: usize,
    pub unknown_ids: Vec<String>,
    /// A selected row disappeared or shares a provisional ID with a new connection.
    pub ambiguous_target: bool,
}

/// Applies selected local plan changes to `cfg`, where `selected` contains item ids.
///
/// `target_core_ids` identifies cores whose unique groups receive group-local values.
pub fn apply_local(
    cfg: &mut AppConfig,
    plan: &MoonBotImportPlan,
    selected: &HashSet<String>,
    target_core_ids: &[u64],
) -> ApplyOutcome {
    let mut out = ApplyOutcome::default();
    let groups = target_groups(cfg, target_core_ids);
    if groups.is_none()
        && plan
            .group_items
            .iter()
            .any(|item| selected.contains(&item.id))
    {
        out.ambiguous_target = true;
        return out;
    }
    let groups = groups.unwrap_or_default();
    for item in plan
        .terminal
        .iter()
        .chain(plan.hotkeys.iter())
        .chain(plan.chart.iter())
        .filter(|c| selected.contains(&c.id))
    {
        if apply_item(cfg, item) {
            out.applied += 1;
        } else {
            out.unknown_ids.push(item.id.clone());
        }
    }
    for item in plan.group_items.iter().filter(|c| selected.contains(&c.id)) {
        if apply_group_item(cfg, item, &groups) {
            out.applied += 1;
        } else {
            out.unknown_ids.push(item.id.clone());
        }
    }
    out
}

/// Applies a terminal/chart item by id. Returns `false` for an unrecognized id.
fn apply_item(cfg: &mut AppConfig, item: &SettingChange) -> bool {
    match (&item.value, item.id.as_str()) {
        (PlannedValue::UiThemeLight(light), "ui.theme_mode") => {
            // The plan carries a theme as ONE BOOLEAN, so "dark" cannot say WHICH dark theme it
            // means. Writing `Dark` unconditionally would convert Graphite to Dark — and it would
            // do it on a row the preview marks `same` (`plan.rs:145` compares the same boolean),
            // so the user is told nothing changes and then loses their theme. Move the mode only
            // when the colour SET actually differs; importing "dark" onto a mode that already
            // draws the dark set is genuinely a no-op.
            if *light != cfg.ui_theme_mode.is_light() {
                cfg.ui_theme_mode = if *light {
                    UiThemeMode::Light
                } else {
                    UiThemeMode::Dark
                };
            }
            true
        }
        (PlannedValue::Rgb(rgb), id) => apply_color(cfg, id, *rgb),
        _ => apply_hotkey(&mut cfg.hotkeys, item),
    }
}

/// Apply one keyboard setting to the shortcut layout or its preview copy.
///
/// The id is read back through `plan::slot_for_id`, the same table that wrote it, so the plan and
/// the application cannot disagree about which field an id means. They used to be two hand-kept
/// maps in two files — eighteen names each, with a comment in this one saying it "mirrors" the
/// other — and each ended in a silent fallback, so a name typed differently on one side imported
/// nothing and reported nothing.
///
/// `false` for an id this build does not know, which the caller counts as an unapplied item.
pub fn apply_hotkey(hotkeys: &mut HotkeysConfig, item: &SettingChange) -> bool {
    match (&item.value, item.id.as_str()) {
        (PlannedValue::SplitParts(parts), "hotkey.split_parts") => hotkeys.split_parts = *parts,
        (PlannedValue::Keystroke(ks), id) => {
            let Some(slot) = super::plan::slot_for_id(id) else {
                return false;
            };
            hotkeys.set_key(slot, ks.to_string());
        }
        _ => return false,
    }
    // Writing the value it already held is not a failure to import: the caller counts items it
    // applied, and `set_key` answers whether anything CHANGED, which is a different question.
    true
}

/// Applies a color item, including explicit level overrides: `{target}.{side}`, side = light|dark.
fn apply_color(cfg: &mut AppConfig, id: &str, rgb: [u8; 3]) -> bool {
    let (target, side) = match id.rsplit_once('.') {
        Some(pair) => pair,
        None => return false,
    };
    let light = match side {
        "light" => true,
        "dark" => false,
        _ => return false,
    };
    let theme = cfg.theme.get_mut(light);
    let orders = cfg.orders.get_mut(light);
    match target {
        "theme.bg" => theme.bg = rgb,
        "theme.grid" => theme.grid = rgb,
        "theme.cross" => theme.cross = rgb,
        // graphFont: one item colors all neutral labels (spec section 8).
        "theme.labels" => {
            theme.axis_label = rgb;
            theme.caption_label = rgb;
            theme.readout_label = rgb;
            theme.label_neutral = rgb;
        }
        "theme.candle_up" => theme.candle_up = rgb,
        "theme.candle_down" => theme.candle_down = rgb,
        "theme.candle_neutral" => theme.candle_neutral = rgb,
        "theme.book_bid" => theme.book_bid = rgb,
        "theme.book_ask" => theme.book_ask = rgb,
        "theme.book_level_bid" => theme.book_level_bid = Some(rgb),
        "theme.book_level_ask" => theme.book_level_ask = Some(rgb),
        "orders.buy.color" => orders.buy.color = rgb,
        "orders.buy.pending_color" => orders.buy.pending_color = Some(rgb),
        "orders.sell.color" => orders.sell.color = rgb,
        "orders.buy_short.color" => orders.buy_short.color = rgb,
        "orders.sell_short.color" => orders.sell_short.color = rgb,
        "orders.trailing.color" => orders.trailing.color = rgb,
        "orders.liq.color" => orders.liq.color = rgb,
        _ => return false,
    }
    true
}

/// Applies a group-local item, including a canonicalized TP mode, to selected cores' unique groups.
///
/// An empty core list is not a plan error: the item is deliberately applied to no groups. A
/// selected core that keeps its OWN manual-trading set (`own_trade_config`) is skipped: the
/// import writes the group's set and never a core's, so through such a core nothing would be
/// visible — and its group is still reached through any other selected core in it.
///
/// Args:
///     cfg: Draft configuration to update.
///     item: Planned group-local setting.
///     groups: Resolved shared groups that receive the setting.
///
/// Returns:
///     Whether the item id and typed value form a supported group-local change.
fn apply_group_item(cfg: &mut AppConfig, item: &SettingChange, groups: &[String]) -> bool {
    match (&item.value, item.id.as_str()) {
        (PlannedValue::TakeProfitMode(mode), "group.take_profit_mode") => {
            for group in groups {
                let exit = &mut cfg.group_mut(group).trade.exit;
                if let Some(pct) = mode.canonical_take_profit_pct(exit.take_profit_pct) {
                    exit.take_profit_mode = *mode;
                    exit.take_profit_pct = pct;
                }
            }
            true
        }
        (PlannedValue::OrderSizeSel(sel), "group.order_size_sel") => {
            for group in groups {
                cfg.group_mut(group).trade.order_size_sel = *sel;
            }
            true
        }
        (PlannedValue::OrderSizes(sizes), "group.order_sizes") => {
            for group in groups {
                cfg.group_mut(group).trade.order_sizes_usd = *sizes;
            }
            true
        }
        (PlannedValue::FixedSellPrices(pcts), "group.fixed_sell_prices") => {
            for group in groups {
                let exit = &mut cfg.group_mut(group).trade.exit;
                // Through the same quantization a toolbar edit gets, in the group's own TP mode:
                // the number shown must be the number the wire will carry. The plan admits only
                // finite non-negative values, which this never refuses.
                for (slot, pct) in exit.fixed_sell_pcts.iter_mut().zip(pcts) {
                    if let Some(canonical) = exit.take_profit_mode.canonical_fixed_sell_pct(*pct) {
                        *slot = canonical;
                    }
                }
            }
            true
        }
        (PlannedValue::FixedSellSel(sel), "group.fixed_sell_sel") => {
            let slot = usize::from(*sel);
            for group in groups {
                cfg.group_mut(group).trade.exit.fixed_sell_slot = Some(slot);
            }
            true
        }
        _ => false,
    }
}

/// Resolve a group-local item's preview against current targets so it matches application.
///
/// The TP-mode row reports each target group whose main TP can be canonicalized. Other group-local
/// rows retain their planned preview value because they do not depend on the target configuration.
///
/// Args:
///     cfg: Current draft configuration containing the target groups.
///     item: Planned group-local setting to preview.
///     target_core_ids: Selected cores used to resolve unique target groups.
///
/// Returns:
///     The target-aware TP preview, or the item's original planned preview for other settings.
pub fn group_item_preview(
    cfg: &AppConfig,
    item: &SettingChange,
    target_core_ids: &[u64],
) -> PreviewValue {
    if let PlannedValue::TakeProfitMode(mode) = item.value {
        let groups = target_groups(cfg, target_core_ids)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|group| {
                mode.canonical_take_profit_pct(cfg.group(&group).trade.exit.take_profit_pct)
                    .map(|pct| (group, pct))
            })
            .collect();
        PreviewValue::ExtendedTakeProfit { groups }
    } else {
        item.new.clone()
    }
}

/// Return selected group names once, excluding cores that use their own manual-trading set.
///
/// Args:
///     cfg: Configuration that maps selected cores to groups.
///     target_core_ids: Core ids selected for import.
///
/// Returns:
///     Unique groups reached through selected cores that inherit their group's trading settings.
fn target_groups(cfg: &AppConfig, target_core_ids: &[u64]) -> Option<Vec<String>> {
    let mut groups = Vec::new();
    for id in target_core_ids {
        // The connection wizard may have added a saved core since the
        // preview opened. Its UID can match an unsaved row's provisional ID.
        let mut rows = cfg.servers.iter().filter(|server| server.id == *id);
        let server = rows.next()?;
        if rows.next().is_some() {
            return None;
        }
        if !server.own_trade_config && !groups.contains(&server.group) {
            groups.push(server.group.clone());
        }
    }
    Some(groups)
}

#[cfg(test)]
mod tests;
