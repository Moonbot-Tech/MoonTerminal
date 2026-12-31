//! Window-local shortcut policy and selection limits over the effective button rows.
//! Changes wake chrome through [`crate::chrome::lite::LiteBus`].
//!
//! # Why the selection is bounded on a tick as well
//!
//! A selected F slot or engaged S slot can land past the visible buttons by more routes than this
//! module owns: the Settings window applying a whole candidate config (`settings::apply`), a
//! Moonbot settings import, the station, Telegram and key-change paths that each replace
//! `Backend::config` wholesale, and a core switching on its own manual sizes with a generation
//! stored before Lite. Hooking each of those writers would spread one rule over eight files that
//! know nothing about Lite. So [`Backend::bound_lite_selection`] runs at every Lite change (the
//! immediate case) and on the 100 ms coordination tick. Only windows that silence hidden
//! shortcuts restrict selections. Each server inherits the limits of its owning group.
//!
//! A moved selection stays where it was moved when the operator switches back to Full: it really
//! changed, and orders already went out with it, so Full shows the selection in force rather than
//! restoring the one Lite displaced.

use moon_core::config::lite::bound_trade_selection;
use moon_core::config::presets::sections::bars::{self, BarId, RowState, controls};
use moon_core::config::{GroupConfig, GroupTradeSettings};

use super::bars::{BarLayout, BarSource, TradeSlots};
use crate::Backend;
use crate::hotkeys::HotkeyAction;
use crate::shell::own_button::VisibleSlots;
use std::rc::Rc;

impl BarSource<'_> {
    /// Only explicit rows can assign slots or drawing actions to a disabled chart strip.
    fn restricted(&self, group: &str) -> Option<(Rc<BarLayout>, bool)> {
        if !self.layout.lite_silences(group) {
            return None;
        }
        let rows = self.bars(group);
        if !rows.effective.stored && !self.layout.lite_for(group).is_some_and(|cfg| cfg.on) {
            return None;
        }
        let chart = !rows.effective.stored || self.chart_enabled(group);
        Some((rows, chart))
    }

    /// Unrestricted layouts still need the first explicit grant to keep B1 reachable.
    fn trade_slots(&self, group: &str, own: &VisibleSlots) -> TradeSlots {
        let restricted = self.restricted(group);
        let limited = restricted.is_some();
        let (rows, chart) = restricted.unwrap_or_else(|| {
            let rows = self.bars(group);
            let chart = !rows.effective.stored || self.chart_enabled(group);
            (rows, chart)
        });
        let blocks = own.for_group(
            group,
            super::workspace_scope::group_mode(self.layout, group),
        );
        let slots = rows.trade_slots(blocks, &self.presets.library, chart);
        if limited {
            slots
        } else {
            TradeSlots {
                first_size_button: slots.first_size_button,
                ..TradeSlots::ALL
            }
        }
    }

    /// Local strategies cannot be assigned to portable buttons.
    fn silenced(&self, group: &str, action: HotkeyAction, own: &VisibleSlots) -> bool {
        let key = match action {
            HotkeyAction::OrderSize(i) => {
                return self.trade_slots(group, own).sizes.get(i) != Some(&true);
            }
            HotkeyAction::SellPreset(i) => {
                return self.trade_slots(group, own).sells.get(i) != Some(&true);
            }
            HotkeyAction::ManualStrategy(_) => controls::STRATEGY,
            HotkeyAction::FigTool(_) | HotkeyAction::SwitchFigure | HotkeyAction::SellsToRect => {
                controls::FIGURES
            }
            _ => return false,
        };
        self.restricted(group)
            .is_some_and(|(rows, chart)| hidden(&rows, chart, key))
    }
}

/// A custom drawing button needs to know whether the picker is available even
/// when the group has opted into hidden shortcuts.
fn hidden(rows: &BarLayout, chart: bool, key: &str) -> bool {
    bars::hotkey_silenced(&rows.effective, true, key, 0, &|row| {
        if !chart && *row == BarId::Chart {
            RowState::Off
        } else {
            RowState::Shown
        }
    })
}

impl Backend {
    /// Keep a visible way to disarm drawing if all copies of the picker are unreachable.
    pub(crate) fn figure_picker_hidden(&self, group: &str) -> bool {
        let rows = self.bars(group);
        let chart = !rows.effective.stored || self.bar_source().chart_enabled(group);
        hidden(&rows, chart, controls::FIGURES)
    }

    /// Snapshot the actual grants in the toolbar comparison key, including peer edits.
    pub(crate) fn trade_slots(&self, group: &str) -> TradeSlots {
        self.bar_source().trade_slots(group, &self.own_button_slots)
    }

    /// Resolve a live keyboard shortcut against the same rows as the coordination tick.
    pub(crate) fn hotkey_silenced(&self, group: &str, action: HotkeyAction) -> bool {
        self.bar_source()
            .silenced(group, action, &self.own_button_slots)
    }

    /// Check all groups when an external update may have replaced either configuration.
    pub(crate) fn bound_lite_selection(&mut self) -> bool {
        self.bound_groups(None)
    }

    /// Other AUTO groups may still be receiving their local settings during a switch.
    pub(crate) fn bound_bar_selection(&mut self, group: &str) -> bool {
        self.bound_groups(Some(group))
    }

    /// Bound both live and Settings-preview selections, never the editor's draft.
    fn bound_groups(&mut self, group: Option<&str>) -> bool {
        let source = BarSource {
            layout: &self.layout,
            presets: &self.presets,
            cache: &self.bar_cache,
            charts: &self.preset_charts,
            detached: &self.detached_chart_windows,
        };
        let mut changed = false;
        for config in std::iter::once(&mut self.config).chain(self.preview.as_mut()) {
            changed |= bound_selections(
                &source,
                group,
                &self.own_button_slots,
                &mut config.groups,
                config.servers.iter_mut().filter_map(|server| {
                    server
                        .trade
                        .as_mut()
                        .map(|trade| (server.group.as_str(), trade))
                }),
            );
        }
        if changed {
            self.config_dirty = true;
            // The toolbar, the hotkeys and every size reader key their repaint on this revision.
            self.order_size_rev = self.order_size_rev.wrapping_add(1);
        }
        changed
    }
}

/// Wait for the owner's first publication in this mode, then extend each built-in
/// range only for the exact selection the owner can still see.
fn bound_selections<'a>(
    source: &BarSource<'_>,
    owner: Option<&str>,
    own: &VisibleSlots,
    groups: &'a mut [GroupConfig],
    servers: impl Iterator<Item = (&'a str, &'a mut GroupTradeSettings)>,
) -> bool {
    let mut changed = false;
    for (group, trade) in groups
        .iter_mut()
        .map(|group| (group.name.as_str(), &mut group.trade))
        .chain(servers)
    {
        if owner.is_none_or(|selected| selected == group)
            && let Some((rows, chart)) = source.restricted(group)
            && let Some(slots) = own.for_group(
                group,
                super::workspace_scope::group_mode(source.layout, group),
            )
        {
            let (mut sizes, mut sells) = rows.slot_counts(chart);
            let selected = trade.order_size_sel;
            let fixed = trade.exit.fixed_sell_slot.unwrap_or_default();
            if selected < sizes && fixed <= sells {
                continue;
            }
            // Only extend the limit for the exact selection. A refused B4 returns to
            // the last built-in size even when B5 is granted by another command.
            let allowed = rows.trade_slots(Some(slots), &source.presets.library, chart);
            if allowed.sizes.get(selected) == Some(&true) {
                sizes = sizes.max(selected + 1);
            }
            if fixed > sells && allowed.sells.get(fixed - 1) == Some(&true) {
                sells = fixed;
            }
            changed |= bound_trade_selection(trade, sizes, sells);
        }
    }
    changed
}

#[cfg(test)]
mod tests;
