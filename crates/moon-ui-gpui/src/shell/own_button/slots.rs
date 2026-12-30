//! The size and sell slots visible outside the built-in strips.

use std::collections::{HashMap, HashSet};

use moon_core::config::{KeySlot, ORDER_SIZE_KEYS, SELL_PRESET_KEYS, WorkspaceMode};

use crate::Backend;

/// A sparse set matters here. Showing S6 must not keep a hidden S5 selected.
#[derive(Default)]
pub(crate) struct VisibleSlots(HashMap<String, (WorkspaceMode, HashSet<KeySlot>)>);

impl VisibleSlots {
    /// A mode switch invalidates the previous window's published controls immediately.
    pub(crate) fn for_group(&self, group: &str, mode: WorkspaceMode) -> Option<&HashSet<KeySlot>> {
        let (owner, slots) = self.0.get(group)?;
        (*owner == mode).then_some(slots)
    }

    /// An installed preset without extra buttons is known. Missing publication means
    /// the tick cannot yet determine which of the persisted selections are hidden.
    pub(crate) fn publish(
        &mut self,
        group: &str,
        mode: WorkspaceMode,
        slots: impl Iterator<Item = KeySlot>,
    ) {
        let visible: HashSet<_> = slots
            .filter(|slot| match slot {
                KeySlot::OrderSize(i) => *i < ORDER_SIZE_KEYS,
                KeySlot::SellPreset(i) => *i < SELL_PRESET_KEYS,
                _ => false,
            })
            .collect();
        self.0.insert(group.to_owned(), (mode, visible));
    }
}

impl Backend {
    /// Publish the incoming preset's complete live set, even when empty, before applying
    /// Lite at startup and on a preset or mode switch. Republish after tab and library edits.
    /// Editor previews must never publish over the live window.
    pub(crate) fn set_own_button_slots(
        &mut self,
        group: &str,
        slots: impl Iterator<Item = KeySlot>,
    ) {
        let mode = self.workspace_mode(group);
        self.own_button_slots.publish(group, mode, slots);
    }
}
