//! Import a preset and its library entries as one serial transaction.

use super::{Context, Preset, Shell, label, reserved, session, skipped, widened_titles};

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
        if !session::write_catalogue(self, journal, Some(local), cx, move |s, ok, c| {
            if ok {
                s.finish_import((id, name), mode, titles, unavailable, facts.own, c);
            } else {
                s.editor_problem(None, c);
            }
        }) {
            self.editor_problem(None, cx);
        }
    }
}
