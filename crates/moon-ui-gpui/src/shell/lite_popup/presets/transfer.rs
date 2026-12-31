//! Import a preset and its library entries as one serial transaction.

use super::{Context, Preset, Shell, label, reserved, session, skipped, widened_titles};
use crate::{Backend, shell::own_button::action::Description};
use moon_core::config::presets::{
    actions::ButtonAction,
    library::{Library, OwnBlock},
};

/// The transaction may reuse local cards. Only new definitions contribute commands,
/// in picker order regardless of file ids, caption or the number of placements.
fn added_commands(library: &Library, group: &str, b: &Backend) -> Vec<String> {
    let added: std::collections::HashSet<_> = library
        .entries()
        .filter_map(|entry| {
            let OwnBlock::Button(button) = &entry.block else {
                return None;
            };
            button
                .action
                .filter(|_| b.presets.library.get(entry.id).is_none())
        })
        .collect();
    ButtonAction::all()
        .filter(|action| added.contains(action))
        .filter_map(|action| Description::effective(action, group, b))
        .filter(Description::trading)
        .map(|info| info.name)
        .collect()
}

impl Shell {
    /// Resolve foreign ids in a private copy. Publish neither file until both have committed.
    pub(super) fn import_cards(
        &mut self,
        preset: Preset,
        widened: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let mode = preset.mode;
        let unavailable = skipped(&preset);
        let titles = widened_titles(&preset, &widened);
        let mut journal = self.backend.read(cx).presets.clone();
        let names = reserved(&journal, mode);
        let (local, facts) = match journal.prepare_import(preset, &names) {
            Ok(data) => data,
            Err(error) => {
                self.picker.error = Some(super::Problem::import(error));
                cx.notify();
                return;
            }
        };
        let id = local.id.clone();
        let name = label(&local.name);
        let commands = added_commands(&journal.library, &self.group, self.backend.read(cx));
        if !session::write_catalogue(self, journal, Some(local), cx, move |s, ok, c| {
            if ok {
                s.finish_import(
                    (id, name),
                    mode,
                    titles,
                    unavailable,
                    (facts.own, commands),
                    c,
                );
            } else {
                s.editor_problem(None, c);
            }
        }) {
            self.editor_problem(None, cx);
        }
    }
}
