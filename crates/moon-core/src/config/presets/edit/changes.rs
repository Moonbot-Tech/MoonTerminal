//! Per-instance save patches and the chart set addresses held by open drafts.

use super::super::{
    PresetMode, PresetTopology, SectionCodec, Sections,
    ids::BlockKind,
    sections::{
        blocks::{BlockEntry, BlockSettings, BlocksSection, ChartBlock},
        chart_tabs::TabKind,
        windows::{self, AUTO_WINDOWS, WINDOWS},
    },
};
use super::{EditError, EditView, Refusal, history::Journal, view};
use std::collections::{BTreeMap, BTreeSet};

/// The shell uses the first Custom address for the first unnamed comparison.
const CUSTOM_BASE: u32 = 100_000;

/// Resolve ordinal and short set references the same way as the live host.
fn number(value: Option<u32>, ordinal: u32) -> u32 {
    let n = value.unwrap_or(ordinal);
    if n >= CUSTOM_BASE {
        n
    } else {
        CUSTOM_BASE + n.saturating_sub(1)
    }
}

/// Iterate actual profile addresses, including legacy tabs without a set field.
fn sets(chart: &ChartBlock) -> impl Iterator<Item = u32> + '_ {
    chart
        .tabs
        .iter()
        .filter(|t| t.kind == TabKind::Custom)
        .enumerate()
        .map(|(i, t)| number(t.set, i as u32 + 1))
}

/// Collect from both layers, including hidden settings and a legacy strip.
pub(super) fn declared(j: &Journal) -> BTreeSet<u32> {
    let mut held = BTreeSet::new();
    let mut collect = |host: &str, chart: &ChartBlock| {
        for (i, t) in chart
            .tabs
            .iter()
            .filter(|t| t.kind == TabKind::Custom)
            .enumerate()
        {
            let explicit = t.set.or_else(|| j.numbers.get(host)?.get(&t.id).copied());
            held.insert(number(explicit, i as u32 + 1));
        }
    };
    for version in j.versions() {
        for key in ["blocks", "auto_blocks"] {
            if let Ok(blocks) = view::decode::<BlocksSection>(version, key) {
                for (host, entry) in &blocks.entries {
                    if let Some(BlockSettings::Chart(chart)) = &entry.settings {
                        collect(host, chart);
                    }
                }
            }
        }
        if let Some(chart) = view::legacy_chart(version) {
            collect(super::super::ids::BlockKind::Chart.panel_name(), &chart);
        }
    }
    held
}

/// New custom sets are issued only during acceptance. Flatten chains so a removed
/// intermediate copy never has to be created just to supply another copy.
pub(super) fn copy_sets(
    j: &Journal,
    entry: Option<&mut BlockEntry>,
    copies: &mut Vec<(u32, u32)>,
    issue: &mut dyn FnMut(&BTreeSet<u32>) -> Option<u32>,
) -> Result<(), Refusal> {
    let Some(BlockSettings::Chart(chart)) = entry.and_then(|e| e.settings.as_mut()) else {
        return Ok(());
    };
    let mut held = declared(j);
    for (i, tab) in chart
        .tabs
        .iter_mut()
        .filter(|t| t.kind == TabKind::Custom)
        .enumerate()
    {
        let old = number(tab.set, i as u32 + 1);
        let source = copies
            .iter()
            .find(|(_, to)| *to == old)
            .map_or(old, |(from, _)| *from);
        let next = issue(&held).ok_or(Refusal::Limit)?;
        if next == 0 || next > i32::MAX as u32 || !held.insert(number(Some(next), 1)) {
            return Err(Refusal::Invalid);
        }
        tab.set = Some(next);
        copies.push((source, number(tab.set, 1)));
    }
    Ok(())
}

/// List owners in dock order so editing a header cannot exchange two imported tabs.
fn owners(view: &EditView) -> BTreeMap<u32, Vec<(String, String)>> {
    let mut result: BTreeMap<u32, Vec<(String, String)>> = BTreeMap::new();
    let mut names = view.panel_names();
    for host in view.blocks.entries.keys() {
        if !names.contains(host) {
            names.push(host.clone());
        }
    }
    for host in names {
        let Some(BlockSettings::Chart(chart)) = view
            .blocks
            .entries
            .get(&host)
            .and_then(|e| e.settings.as_ref())
        else {
            continue;
        };
        for (tab, n) in chart
            .tabs
            .iter()
            .filter(|t| t.kind == TabKind::Custom)
            .zip(sets(chart))
        {
            result
                .entry(n)
                .or_default()
                .push((host.clone(), tab.id.clone()));
        }
    }
    result
}

/// An import can remove both addresses. Let the first owner keep its number
/// and reissue each later one only when that owner's block is actually written.
pub(super) fn resolve_sets(
    j: &Journal,
    before: &EditView,
    after: &mut EditView,
    name: &str,
    mut issue: Option<super::draft::Issue<'_>>,
) -> Result<(), Refusal> {
    if super::super::ids::kind_of(name) != Some(super::super::ids::BlockKind::Chart) {
        return Ok(());
    }
    let previous = owners(before);
    let next = owners(after);
    let mut used = None;
    for (n, claims) in &next {
        if claims.len() < 2 || !claims.iter().any(|(host, _)| host == name) {
            continue;
        }
        if !previous
            .get(n)
            .is_some_and(|prior| claims.iter().all(|owner| prior.contains(owner)))
        {
            return Err(Refusal::Invalid);
        }
        let Some(issuer) = issue.as_mut() else {
            continue;
        };
        for (host, id) in claims.iter().skip(1).filter(|(host, _)| host == name) {
            let held = used.get_or_insert_with(|| {
                let mut held = declared(j);
                held.extend(next.keys().copied());
                held
            });
            let fresh = issuer(held).ok_or(Refusal::Limit)?;
            if fresh == 0 || fresh > i32::MAX as u32 || !held.insert(number(Some(fresh), 1)) {
                return Err(Refusal::Invalid);
            }
            let Some(BlockSettings::Chart(chart)) = after
                .blocks
                .entries
                .get_mut(host)
                .and_then(|e| e.settings.as_mut())
            else {
                return Err(Refusal::Invalid);
            };
            let tab = chart
                .tabs
                .iter_mut()
                .find(|t| &t.id == id)
                .ok_or(Refusal::Invalid)?;
            tab.set = Some(fresh);
        }
    }
    Ok(())
}

/// A saved change merges into the latest live sections. Missing entries mean deletion.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Changes {
    pub changed: Sections,
    pub removed: BTreeSet<String>,
    pub drop_local: BTreeSet<String>,
    pub copy_sets: Vec<(u32, u32)>,
    entries: BTreeMap<String, BTreeSet<String>>,
    navigation: BTreeSet<String>,
    /// A tab switch patches only the initiating window, even on an inherited chart.
    chart_navigation: BTreeMap<String, BlockEntry>,
    /// Only a projected legacy strip can supply a selection without an explicit entry.
    legacy_navigation: bool,
    retired: BTreeSet<String>,
    /// Omission in a partial live capture means "unchanged". A deliberate disable needs a marker.
    disable_windows: Option<&'static str>,
}

impl Changes {
    /// Compare complete entries so a new setting cannot be mistaken for tab navigation.
    fn only_navigation(old: &BlockEntry, new: &BlockEntry) -> bool {
        let Some(BlockSettings::Chart(target)) = &new.settings else {
            return false;
        };
        let mut previous = old.clone();
        let Some(BlockSettings::Chart(chart)) = &mut previous.settings else {
            return false;
        };
        if chart.shown == target.shown {
            return false;
        }
        chart.shown.clone_from(&target.shown);
        &previous == new
    }

    /// Keep navigation private while collecting the settings that every window must adopt.
    pub(super) fn between(j: &Journal, view: &EditView) -> Self {
        use super::super::sections::bars;
        let start = &j.start.sections;
        let current = &j.current.sections;
        let mut result = Self::default();
        for (k, v) in current {
            if !bars::same(k, start.get(k), Some(v)) {
                result.changed.insert(k.clone(), v.clone());
            }
        }
        result.removed.extend(
            start
                .iter()
                .filter(|(k, v)| !current.contains_key(*k) && !bars::is_marker(k, v))
                .map(|(k, _)| k.clone()),
        );
        if view.windows.is_none()
            && [WINDOWS.key(), AUTO_WINDOWS.key()]
                .iter()
                .any(|&k| result.removed.contains(k))
        {
            result.disable_windows = Some(windows::for_mode(view.mode).key());
        }
        let initial = j.visible(start, &j.detached).ok();
        for key in ["blocks", "auto_blocks"] {
            let before: BlocksSection = view::decode(start, key).unwrap_or_default();
            let after: BlocksSection = view::decode(current, key).unwrap_or_default();
            let mut names: BTreeSet<_> = before
                .entries
                .keys()
                .chain(after.entries.keys())
                .filter(|n| before.entries.get(*n) != after.entries.get(*n))
                .cloned()
                .collect();
            names.retain(|name| {
                let Some(old) = before
                    .entries
                    .get(name)
                    .or_else(|| initial.as_ref()?.blocks.entries.get(name))
                else {
                    return true;
                };
                let Some(new) = after.entries.get(name) else {
                    return true;
                };
                if !Self::only_navigation(old, new) {
                    return true;
                }
                if name == BlockKind::Chart.panel_name() && !before.entries.contains_key(name) {
                    result.legacy_navigation = true;
                }
                result.chart_navigation.insert(name.clone(), new.clone());
                false
            });
            if j.start.mode == PresetMode::Auto {
                result.drop_local.extend(names.iter().cloned());
            }
            if key == "blocks" && before.shown != after.shown {
                result.navigation.extend(
                    before
                        .shown
                        .iter()
                        .chain(&after.shown)
                        .filter(|n| before.shown.contains(n) != after.shown.contains(n))
                        .cloned(),
                );
            }
            result.entries.insert(key.into(), names);
        }
        if j.start.mode == PresetMode::Auto {
            let names = view.panel_names();
            result
                .drop_local
                .extend(j.current.identity.added.keys().cloned());
            if let Some(old) = initial {
                result
                    .retired
                    .extend(old.panel_names().into_iter().filter(|p| !names.contains(p)));
                result.drop_local.extend(result.retired.iter().cloned());
            }
        }
        let targets: BTreeSet<_> = view
            .blocks
            .entries
            .values()
            .filter_map(|e| match &e.settings {
                Some(BlockSettings::Chart(c)) => Some(sets(c)),
                _ => None,
            })
            .flatten()
            .collect();
        result.copy_sets.extend(
            j.current
                .identity
                .copies
                .iter()
                .filter(|(_, to)| targets.contains(to))
                .copied(),
        );
        result
    }

    /// A selection alone should never publish a window's other settings to its peers.
    pub fn navigation_only(&self) -> bool {
        (!self.navigation.is_empty() || !self.chart_navigation.is_empty())
            && self.entries.values().all(BTreeSet::is_empty)
            && self.removed.is_empty()
            && self
                .changed
                .keys()
                .all(|key| matches!(key.as_str(), "blocks" | "auto_blocks"))
    }

    /// Recover a legacy selection only from a strip that is still installed. Retain the
    /// editor's resolved numbers because version one has only tab kinds, never addresses.
    fn legacy_entry(&self, live: &Sections, host: &str, edit: &BlockEntry) -> Option<BlockEntry> {
        if !self.legacy_navigation
            || host != BlockKind::Chart.panel_name()
            || !["manual_dock", "auto_dock"].iter().any(|key| {
                view::decode::<PresetTopology>(live, key)
                    .is_ok_and(|tree| tree.panel_names().iter().any(|p| p == host))
            })
        {
            return None;
        }
        let Some(BlockSettings::Chart(previous)) = &edit.settings else {
            return None;
        };
        let mut current = view::legacy_chart(live)?;
        for tab in &mut current.tabs {
            tab.set = previous
                .tabs
                .iter()
                .find(|old| old.id == tab.id)
                .and_then(|old| old.set);
        }
        Some(BlockEntry {
            settings: Some(BlockSettings::Chart(current)),
            ..Default::default()
        })
    }

    /// Merge over current settings. A resumed tab click cannot reopen a closed live tab.
    pub fn merge_into(&self, live: &mut Sections) -> Result<(), EditError> {
        let mut update = self.changed.clone();
        for (key, names) in &self.entries {
            if !self.changed.contains_key(key) && !self.removed.contains(key) {
                continue;
            }
            let mut blocks: BlocksSection = view::decode(live, key)?;
            let edited: BlocksSection = view::decode(&self.changed, key)?;
            for name in names {
                if let Some(value) = edited.entries.get(name) {
                    blocks.entries.insert(name.clone(), value.clone());
                } else {
                    blocks.entries.remove(name);
                }
            }
            if key == "blocks" {
                blocks.shown.retain(|p| !self.navigation.contains(p));
                blocks.shown.extend(
                    edited
                        .shown
                        .into_iter()
                        .filter(|p| self.navigation.contains(p)),
                );
            }
            if !blocks.is_empty()
                || (!self.removed.contains(key)
                    && (live.contains_key(key) || self.chart_navigation.is_empty()))
            {
                update.insert(key.clone(), serde_json::json!(blocks));
            } else {
                update.remove(key);
            }
        }
        for key in &self.removed {
            live.remove(key);
        }
        // A live drag can add a local override after the shared editor took its snapshot.
        if self.changed.contains_key(AUTO_WINDOWS.key())
            || self.removed.contains(AUTO_WINDOWS.key())
        {
            live.remove(WINDOWS.key());
        }
        live.extend(update);
        if !self.navigation.is_empty() && live.contains_key("manual_dock") {
            let mut dock: PresetTopology = view::decode(live, "manual_dock")?;
            if dock.engine.is_none() {
                let blocks: BlocksSection = view::decode(live, "blocks")?;
                for name in blocks.shown.iter().filter(|n| self.navigation.contains(*n)) {
                    dock.select_tab(name);
                }
                live.insert("manual_dock".into(), serde_json::json!(dock));
            }
        }
        if let Some(key) = self.disable_windows {
            live.remove(WINDOWS.key());
            live.insert(key.into(), serde_json::Value::Null);
        }
        if !self.chart_navigation.is_empty() {
            let mut local: BlocksSection = view::decode(live, "blocks")?;
            let shared: BlocksSection = view::decode(live, "auto_blocks")?;
            for (host, entry) in &self.chart_navigation {
                let inherited = shared.entries.get(host);
                let Some(mut next) = local
                    .entries
                    .get(host)
                    .or(inherited)
                    .cloned()
                    .or_else(|| self.legacy_entry(live, host, entry))
                else {
                    continue;
                };
                if let (Some(BlockSettings::Chart(current)), Some(BlockSettings::Chart(edit))) =
                    (&mut next.settings, &entry.settings)
                {
                    let Some(id) = edit
                        .shown
                        .as_ref()
                        .filter(|id| current.tabs.iter().any(|tab| &tab.id == *id))
                    else {
                        continue;
                    };
                    current.shown = Some(id.clone());
                } else {
                    continue;
                }
                if inherited == Some(&next) {
                    local.entries.remove(host);
                } else {
                    local.entries.insert(host.clone(), next);
                }
            }
            if !local.is_empty() || live.contains_key("blocks") {
                live.insert("blocks".into(), serde_json::json!(local));
            }
        }
        Ok(())
    }

    /// Apply to each AUTO window's local layer, including the window that edited it.
    pub fn clear_local(&self, local: &mut BlocksSection) {
        local.shown.retain(|name| !self.retired.contains(name));
        local
            .entries
            .retain(|name, _| !self.drop_local.contains(name));
    }
}
