//! Each window owns its Lite edits and hidden-control shortcut policy.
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

use moon_core::config::lite::{self, bound_trade_selection};
use moon_core::config::{GroupConfig, GroupTradeSettings, KeySlot, LiteCfg, WindowLayout};

use crate::Backend;
use crate::chrome::lite::{LiteControl, stored_hides};
use crate::hotkeys::HotkeyAction;
use crate::shell::own_button::VisibleSlots;

impl Backend {
    /// Resolve this group's stored section or the legacy terminal-wide choice.
    pub(crate) fn lite_cfg(&self, group: &str) -> LiteCfg {
        lite::resolve(self.layout.lite_for(group))
    }

    /// Only a silencing preset consumes a hidden action. Slot limits use the exact
    /// counts used by the toolbar, independently of temporary control reveals.
    pub(crate) fn hotkey_silenced(
        layout: &WindowLayout,
        group: &str,
        action: HotkeyAction,
    ) -> bool {
        if !layout.lite_silences(group) {
            return false;
        }
        let stored = layout.lite_for(group);
        match action {
            HotkeyAction::OrderSize(i) => {
                stored.is_some_and(|cfg| cfg.on && i >= cfg.size_buttons())
            }
            HotkeyAction::SellPreset(i) => {
                stored.is_some_and(|cfg| cfg.on && i >= cfg.sell_buttons())
            }
            HotkeyAction::ManualStrategy(_) => stored_hides(stored, LiteControl::ManualStrategy),
            HotkeyAction::FigTool(_) | HotkeyAction::SwitchFigure | HotkeyAction::SellsToRect => {
                stored_hides(stored, LiteControl::ChartFigTools)
            }
            _ => false,
        }
    }

    /// Apply one edit to the Lite configuration, persist it and publish it.
    ///
    /// Args:
    ///     group: Window that owns the edited configuration.
    ///     edit: The change, applied to the configuration in force.
    ///     cx: Backend context, for the publication and a repaint when a selection had to move.
    ///
    /// Returns:
    ///     Nothing; an edit that changes nothing writes and publishes nothing.
    pub(crate) fn edit_lite(
        &mut self,
        group: &str,
        edit: impl FnOnce(&mut LiteCfg),
        cx: &mut gpui::Context<Self>,
    ) {
        let mut cfg = self.lite_cfg(group);
        edit(&mut cfg);
        if self.layout.lite_for(group) == Some(&cfg) {
            return;
        }
        self.layout.lite_by_group.insert(group.to_owned(), cfg);
        self.layout_dirty = true;
        // Bounded BEFORE the publication, so the first frame that draws fewer buttons already draws
        // the selection that the next order will use.
        if self.bound_lite_selection() {
            self.mark_backend_dirty(cx);
        }
        crate::chrome::lite::publish_change(cx);
    }

    /// Limit both live and Settings selections according to each owner's visible slots.
    pub(crate) fn bound_lite_selection(&mut self) -> bool {
        let mut changed = false;
        for config in std::iter::once(&mut self.config).chain(self.preview.as_mut()) {
            changed |= bound_selections(
                &self.layout,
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
    layout: &WindowLayout,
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
        if layout.lite_silences(group)
            && let Some((mut sizes, mut sells)) = lite::lite_limits(layout.lite_for(group))
            && let Some(slots) =
                own.for_group(group, super::workspace_scope::group_mode(layout, group))
        {
            if slots.contains(&KeySlot::OrderSize(trade.order_size_sel)) {
                sizes = sizes.max(trade.order_size_sel + 1);
            }
            if let Some(slot) = trade.exit.fixed_sell_slot
                && slot > 0
                && slots.contains(&KeySlot::SellPreset(slot - 1))
            {
                sells = sells.max(slot);
            }
            changed |= bound_trade_selection(trade, sizes, sells);
        }
    }
    changed
}

#[cfg(test)]
mod tests;
