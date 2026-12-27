//! Capture only the coin edits. Each confirmation applies them to that strategy's
//! own live list, preserving changes through the last publication before dispatch.
//! The wire still replaces a whole field, so concurrent edits after that can race.

use std::collections::HashSet;

use gpui::*;
use rust_i18n::t;

use super::super::super::AnalyticsView;
use super::super::shared::SaveDialog;
use super::state::PendingDelta;

pub(super) const FIELD: &str = moon_core::feed::FIELD_COINS_BLACK_LIST;
pub(super) const WHITE_FIELD: &str = "CoinsWhiteList";
const NAMED_IN_WARN: usize = 8;

impl PendingDelta {
    fn lists(&self) -> impl Iterator<Item = (&'static str, &[String], &[String])> {
        [
            (FIELD, self.added_bl.as_slice(), self.removed_bl.as_slice()),
            (
                WHITE_FIELD,
                self.added_wl.as_slice(),
                self.removed_wl.as_slice(),
            ),
        ]
        .into_iter()
        .filter(|(_, added, removed)| !added.is_empty() || !removed.is_empty())
    }

    pub(in crate::analytics::tuner) fn apply_to(
        &self,
        source: moon_core::feed::StrategySource<'_>,
        menu_list: Option<&str>,
        previewed_clears: Option<&[String]>,
    ) -> Option<Vec<(String, String)>> {
        self.lists()
            .map(|(key, added, removed)| {
                let current = menu_list
                    .filter(|_| key == FIELD)
                    .or_else(|| source.text(key));
                let updated = apply_delta(current.unwrap_or_default(), added, removed);
                if updated.trim().is_empty()
                    && previewed_clears.is_some_and(|keys| !keys.iter().any(|k| k == key))
                {
                    return None;
                }
                Some((key.to_string(), updated))
            })
            .collect()
    }
}

impl AnalyticsView {
    fn coin_edit(&self) -> SaveDialog {
        let delta = self.coins.pending_delta();
        let targets = self.selected_targets();
        let changes = delta
            .lists()
            .map(|(key, added, removed)| {
                (key.to_string(), edit_note(added, removed, targets.len()))
            })
            .collect();
        SaveDialog {
            targets,
            changes,
            coins: Some(delta),
            ..Default::default()
        }
    }

    pub(in crate::analytics::tuner) fn coins_open_save_dialog(&mut self, cx: &mut Context<Self>) {
        if !self.axis_write_ready(super::super::shared::TunerKind::Coins, cx)
            || !self.coins.has_changes()
        {
            return;
        }
        self.open_change_dialog(self.coin_edit(), cx);
    }

    pub(in crate::analytics::tuner) fn coins_open_copy_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.axis_write_ready(super::super::shared::TunerKind::Coins, cx) {
            return;
        }
        self.open_copy_with(self.coin_edit(), window, cx);
    }
}

/// Preserve each strategy's spellings and separator, placing new tokens first.
fn apply_delta(fresh: &str, added: &[String], removed: &[String]) -> String {
    use moon_core::symbol::{coin_match_key, split_coin_list};
    // Nothing to do means the field goes back BYTE FOR BYTE. Without this the rebuild
    // normalises whatever spelling the strategy used — `split_coin_list` also accepts JSON
    // array punctuation, which no separator heuristic reproduces — and "one coin edited, the
    // whole field rewritten" returns through the door it was shown out of.
    if added.is_empty() && removed.is_empty() {
        return fresh.to_string();
    }
    let gone: HashSet<&str> = removed.iter().map(String::as_str).collect();
    let mut kept: Vec<&str> = Vec::new();
    let mut present: HashSet<String> = HashSet::new();
    for entry in split_coin_list(fresh) {
        let token = coin_match_key(entry);
        // Unticking a COIN drops every spelling of it (`BTC`, `BTC_0626`, `BTC_0925`);
        // leaving one behind would mean the coin is still listed.
        if gone.contains(token.as_str()) {
            continue;
        }
        present.insert(token);
        kept.push(entry);
    }
    let mut fresh_ticks: Vec<&str> = added
        .iter()
        .filter(|t| !present.contains(t.as_str()))
        .map(String::as_str)
        .collect();
    // Sorted only so two identical edits produce the same string.
    fresh_ticks.sort_unstable();
    let sep = moon_core::symbol::coin_list_separator(fresh);
    fresh_ticks
        .into_iter()
        .chain(kept)
        .collect::<Vec<_>>()
        .join(sep)
}

/// What the write does, in words — the EDIT, not a value.
///
/// "Now → next" is unreadable for a set of hundreds whose wrapping shifts on every line, and
/// with one value per strategy there is no single "next" to show anyway. What every target
/// has in common is the edit, so that is what the dialog states.
fn edit_note(added: &[String], removed: &[String], n_targets: usize) -> String {
    let side = |sign: char, v: &[String]| {
        if v.is_empty() {
            return format!("{sign}0");
        }
        let mut names: Vec<&str> = v.iter().map(String::as_str).collect();
        names.sort_unstable();
        let n = names.len();
        names.truncate(NAMED_IN_WARN);
        let mut list = names.join(", ");
        if n > NAMED_IN_WARN {
            list.push('…');
        }
        format!("{sign}{n} ({list})")
    };
    let edit = t!(
        "analytics.coins.save_edit",
        plus = side('+', added),
        minus = side('−', removed)
    )
    .to_string();
    if n_targets > 1 {
        format!(
            "{edit} · {}",
            t!("analytics.coins.save_each", n = n_targets)
        )
    } else {
        edit
    }
}

// Explicit imports, never `use super::*`: the parent re-exports `gpui::*`, whose own `test`
// shadows the built-in attribute and makes `#[test]` expand recursively.
#[cfg(test)]
mod tests;
