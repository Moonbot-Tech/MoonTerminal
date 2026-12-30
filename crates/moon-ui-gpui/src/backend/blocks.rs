//! Per-window live choices and the profile-wide AUTO fallback.

use gpui::Context;
use moon_core::config::WorkspaceMode;
use moon_core::config::presets::PresetMode;
use moon_core::config::presets::ids::{BlockKind, kind_of};
use moon_core::config::presets::sections::blocks::{BlockEntry, effective};

use crate::Backend;

/// Resolve one entry without borrowing the live trade settings during selection reconciliation.
pub(super) fn entry<'a>(
    presets: &'a moon_core::config::presets::PresetState,
    group: &str,
    name: &str,
    mode: PresetMode,
) -> Option<&'a BlockEntry> {
    let local = presets.groups.get(group);
    match mode {
        PresetMode::Manual => effective(None, &local?.live_manual.blocks, name),
        PresetMode::Auto => {
            let shared = &presets.live_auto.blocks;
            match local {
                Some(group) => effective(Some(shared), &group.live_auto.blocks, name),
                None => shared.entries.get(name),
            }
        }
    }
}

impl Backend {
    /// Resolve a whole instance before a panel reads or edits it.
    pub(crate) fn block(&self, group: &str, name: &str) -> Option<&BlockEntry> {
        self.block_for_mode(group, name, self.workspace_mode(group).into())
    }

    /// During a flip capture still belongs to the leaving mode.
    pub(crate) fn block_for_mode(
        &self,
        group: &str,
        name: &str,
        mode: PresetMode,
    ) -> Option<&BlockEntry> {
        entry(&self.presets, group, name, mode)
    }

    /// The first local edit inherits all shared fields. A read-only book keeps session choices
    /// in the live layer without scheduling a journal write.
    pub(crate) fn edit_block(
        &mut self,
        group: &str,
        name: &str,
        edit: impl FnOnce(&mut BlockEntry),
        cx: &mut Context<Self>,
    ) {
        let Some(kind) = kind_of(name) else {
            return;
        };
        if !self.presets_writable && kind != BlockKind::Books {
            return;
        }
        let mut entry = self.block(group, name).cloned().unwrap_or_default();
        edit(&mut entry);
        let mode = self.workspace_mode(group);
        // Clearing the last inherited field must mask the shared entry in this window.
        let inherited = (mode == WorkspaceMode::AutoTrading)
            .then(|| self.presets.live_auto.blocks.entries.get(name))
            .flatten();
        let remove = inherited.map_or_else(|| entry == BlockEntry::default(), |e| *e == entry);
        if !remove && self.block(group, name) == Some(&entry) {
            return;
        }
        let local = self.presets.group_mut(group);
        let live = match mode {
            WorkspaceMode::Classic => &mut local.live_manual,
            WorkspaceMode::AutoTrading => &mut local.live_auto,
        };
        if remove {
            if live.blocks.entries.remove(name).is_none() {
                return;
            }
        } else {
            live.blocks.entries.insert(name.to_owned(), entry);
        }
        self.presets.invalidate_rows();
        self.presets_dirty |= self.presets_writable;
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
