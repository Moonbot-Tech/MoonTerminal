//! One-time preset selection from the profile's startup provenance.

use super::{
    GroupPresets, MINE_AUTO, MINE_MANUAL, PresetId, PresetMode, PresetState, SectionScope,
    Sections, codec, model::initial_preset,
};
use crate::config::ProfileAge;

/// Freeze both personal layouts once, before the UI repairs any saved docks.
pub fn init_state(
    existing: Option<PresetState>,
    age: ProfileAge,
    groups: &[String],
    mut capture: impl FnMut(&str, PresetMode) -> Sections,
) -> PresetState {
    let first_run = existing.is_none() && age == ProfileAge::FirstRun;
    let mut state = existing.unwrap_or_default();
    if first_run {
        state.highlight_picker = true;
        state.active_auto = initial_preset(PresetMode::Auto);
    }
    for group in groups {
        if state.groups.contains_key(group) {
            continue;
        }
        let mut selection = GroupPresets::default();
        if first_run {
            state.pending_first_apply.insert(group.clone());
            selection.active_manual = initial_preset(PresetMode::Manual);
        } else {
            for mode in [PresetMode::Manual, PresetMode::Auto] {
                let id = PresetId::from(match mode {
                    PresetMode::Manual => MINE_MANUAL,
                    PresetMode::Auto => MINE_AUTO,
                });
                let mut sections = capture(group, mode);
                sections.retain(|key, value| {
                    if codec(key).is_none_or(|c| c.scope() != SectionScope::Profile) {
                        return true;
                    }
                    state
                        .auto_baselines
                        .entry(id.clone())
                        .or_default()
                        .entry(key.clone())
                        .or_insert_with(|| value.clone());
                    // Resolve untouched Auto layouts from the baseline so each window
                    // can supply its own selected tab without duplicating the tree.
                    false
                });
                selection.memory.insert(id, sections);
            }
            state
                .baselines
                .insert(group.clone(), selection.memory.clone());
        }
        state.groups.insert(group.clone(), selection);
    }
    state
}
