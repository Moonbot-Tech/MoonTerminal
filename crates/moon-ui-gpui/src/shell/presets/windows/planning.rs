//! Plan the journal and ownership of every physical desktop from one selection snapshot.

use gpui::{Context, WindowHandle};
use moon_core::config::presets::{
    PresetId, PresetMode, PresetTopology, WindowsSection,
    sections::windows::session::{
        WindowClaim, WindowOrder, WindowSession, WindowTarget, ownership,
    },
};
use moon_ui::Root;
use std::collections::{HashMap, HashSet};

use super::{Binding, effective, legacy, local, session};
use crate::Backend;

/// Materialize the local layer once, including for a peer without a native secondary window.
struct Choice {
    group: String,
    mode: PresetMode,
    owner: WindowHandle<Root>,
    preset: PresetId,
    windows: Option<WindowsSection>,
    entered: u64,
}

impl Choice {
    /// An absent section leaves the user's own windows entirely alone.
    fn claim(&self) -> Option<WindowClaim<'_, WindowHandle<Root>>> {
        Some(WindowClaim {
            group: &self.group,
            mode: self.mode,
            preset: &self.preset,
            entered: self.entered,
            windows: self.windows.as_ref()?,
            scope: self.owner,
        })
    }
}

/// A simultaneous AUTO selection starts at the initiating Shell. A restored session keeps
/// its persisted order regardless of the order in which the platform created the handles.
fn choices(b: &Backend, first: Option<&str>) -> Vec<Choice> {
    let mut groups = b.group_windows.keys().collect::<Vec<_>>();
    groups.sort_by(|a, b| (first != Some(a.as_str()), *a).cmp(&(first != Some(b.as_str()), *b)));
    let mut entered = b.presets.next_window_entry().unwrap_or(u64::MAX);
    groups
        .into_iter()
        .filter_map(|group| {
            let mode = b.workspace_mode(group).into();
            let image = session(&b.presets, group, mode);
            let held = super::held_by_draft(&b.presets, group, mode);
            let mut windows = if held {
                image.filter(|s| s.claim.is_some()).map(|s| WindowsSection {
                    main: None,
                    windows: s.open.iter().map(|w| w.window.clone()).collect(),
                })
            } else {
                effective(&b.presets, group, mode)
            };
            // Navigation is group-local even when the window definition is shared.
            if !held
                && let Some(set) = &mut windows
                && let Some(entry) = b.presets.groups.get(group)
            {
                let shown = match mode {
                    PresetMode::Manual => &entry.live_manual.blocks.shown,
                    PresetMode::Auto => &entry.live_auto.blocks.shown,
                };
                for window in &mut set.windows {
                    for name in shown {
                        window.dock.select_tab(name);
                    }
                }
            }
            let current = image.and_then(|s| s.claim.as_ref());
            if windows.is_none()
                && current.is_none()
                && !session(&b.presets, group, super::other_mode(mode))
                    .is_some_and(|s| s.claim.is_some())
            {
                return None;
            }
            let preset = b.presets.active(group, mode);
            let existing = current.filter(|claim| claim.preset == preset);
            let order = existing.map(|c| c.entered).unwrap_or_else(|| {
                let next = entered;
                entered = entered.saturating_add(1);
                next
            });
            Some(Choice {
                group: group.clone(),
                owner: b.group_windows[group],
                mode,
                preset,
                windows,
                entered: order,
            })
        })
        .collect()
}

/// Preserve a healthy image on restart and avoid treating an ordinary notification as a switch.
fn matches(image: &WindowSession, target: WindowTarget<'_>) -> bool {
    !image.incomplete
        && image
            .claim
            .as_ref()
            .is_some_and(|c| c.preset == *target.preset && c.entered == target.entered)
        && image.open.iter().map(|w| &w.window).eq(target
            .windows
            .windows
            .iter()
            .filter(|w| w.enabled && target.owner))
}

/// Remember the acting owner's edits even if it is leaving the workspace entirely.
/// Only currently lent charts are held. An address in an inactive preset is a way back.
fn switch(
    b: &mut Backend,
    group: &str,
    mode: PresetMode,
    current: &WindowSession,
    target: Option<WindowTarget<'_>>,
) -> WindowSession {
    let empty = WindowsSection::default();
    let old = current.claim.as_ref().map(|claim| WindowTarget {
        preset: &claim.preset,
        windows: &empty,
        entered: claim.entered,
        owner: !current.open.is_empty()
            || b.preset_windows
                .owners
                .get(group)
                .is_some_and(|owner| owner.mode == mode && owner.claim == *claim),
    });
    let next = current.switch(&PresetTopology::default(), old, target).next;
    if current.claim.is_some() {
        for item in &current.open {
            let id = item.window.id;
            if !next.open.iter().any(|w| w.window.id == id)
                && let Some(chart) = current.origins.get(&id).and_then(|o| o.chart.as_ref())
            {
                b.chart_repin_request.push((
                    group.to_owned(),
                    chart.host.clone(),
                    chart.num,
                    chart.bucket.clone(),
                ));
            }
        }
    }
    next
}

/// A parked desktop belongs to the group. Transfer its native addresses together, without
/// reopening them between managed modes or making the old mode a second restoration source.
fn depart(
    b: &mut Backend,
    group: &str,
    mode: PresetMode,
    entering: &mut WindowSession,
    managed: bool,
    cx: &mut Context<Backend>,
) -> bool {
    let previous = super::other_mode(mode);
    let Some(prior) = session(&b.presets, group, previous)
        .filter(|s| s.claim.is_some())
        .cloned()
    else {
        return false;
    };
    let mut left = switch(b, group, previous, &prior, None);
    if managed {
        let kept = entering.kept_windows.get_or_insert_with(Vec::new);
        for item in left.open.drain(..) {
            let id = item.window.id;
            if let Some(origin) = left.origins.remove(&id)
                && !kept.iter().any(|w| w.window.id == id)
            {
                entering.origins.insert(id, origin);
                kept.push(item);
            }
        }
    } else {
        legacy::restore(b, group, &mut left, cx);
    }
    *local(&mut b.presets, group, previous) = Some(left);
    true
}

/// Recalculate before the persistence snapshot and again after a deferred owner change.
/// A move or close is already journalled at the event, never read back from a retiring host.
pub(super) fn prepare(
    b: &mut Backend,
    first: Option<&str>,
    cx: &mut Context<Backend>,
) -> Option<HashMap<String, Binding>> {
    let choices = choices(b, first);
    let claims = choices.iter().filter_map(Choice::claim).collect::<Vec<_>>();
    // A native restore can finish or disappear while an order guard is held. Refresh
    // every affected group first, so one bad capture cannot park only half the desktop.
    let mut staged = HashMap::new();
    for choice in &choices {
        let group = &choice.group;
        let mode = choice.mode;
        if choice.windows.is_none()
            || super::held_by_draft(&b.presets, group, mode)
            || !super::replaces_desktop(&b.presets, group, mode)
        {
            continue;
        }
        let prior = session(&b.presets, group, mode);
        if prior.is_some_and(|s| s.claim.is_some() && s.kept_windows.is_some()) {
            continue;
        }
        let mut current = prior.cloned().unwrap_or_default();
        if let Err(error) = legacy::stage(b, group, mode, &mut current, cx) {
            if b.preset_windows.failed_capture.as_deref() != Some(group) {
                log::warn!("cannot capture detached windows: {error:#}");
                super::notice(b, group, None, cx);
                b.preset_windows.failed_capture = Some(group.clone());
            }
            b.preset_windows.waiting_for_display =
                crate::window::preset_window::geometry::monitors(cx).is_empty();
            return None;
        }
        staged.insert(group, current);
    }
    b.preset_windows.failed_capture = None;
    let mut owners = HashMap::new();
    let mut reserved = HashMap::<String, HashSet<String>>::new();
    let mut dirty = false;
    for choice in &choices {
        let mode = choice.mode;
        let group = &choice.group;
        let target = choice.claim().map(|claim| {
            let election = ownership(mode, &choice.preset, None, &claims);
            let target = election.target(&claim);
            if target.owner {
                owners.insert(
                    group.clone(),
                    Binding {
                        group: group.clone(),
                        mode,
                        owner: choice.owner,
                        claim: WindowOrder {
                            preset: choice.preset.clone(),
                            entered: choice.entered,
                        },
                    },
                );
            }
            reserved.insert(group.clone(), claim.windows.panel_names().collect());
            target
        });
        if super::held_by_draft(&b.presets, group, mode) {
            if let Some(names) = b.preset_windows.reserved.get(group) {
                reserved.insert(group.clone(), names.clone());
            }
            continue;
        }
        let prior = session(&b.presets, group, mode);
        let replace = target.is_some() && super::replaces_desktop(&b.presets, group, mode);
        let leaving =
            session(&b.presets, group, super::other_mode(mode)).is_some_and(|s| s.claim.is_some());
        if !leaving
            && let (Some(image), Some(target)) = (prior, target)
            && image.kept_windows.is_some() == replace
            && matches(image, target)
        {
            continue;
        }
        let prepared = staged.remove(group);
        let should_park = prepared.is_some();
        let mut current = prepared.or_else(|| prior.cloned()).unwrap_or_default();
        if should_park {
            legacy::park(
                b,
                group,
                &current,
                target.filter(|t| t.owner).map(|t| t.windows),
                cx,
            );
        }
        dirty |= depart(b, group, mode, &mut current, replace, cx);
        if target.is_none() && current.claim.is_none() {
            continue;
        }
        let mut next = switch(b, group, mode, &current, target);
        if target.is_none() {
            legacy::restore(b, group, &mut next, cx);
        } else if !replace {
            legacy::release_kept(b, group, &mut next, cx);
        }
        *local(&mut b.presets, group, mode) = Some(next);
        crate::panels::instance::own::slots::register(b, group, cx);
        dirty = true;
    }
    b.preset_windows.reserved = reserved;
    if dirty {
        b.preset_windows.files_dirty |= b.presets_writable;
        b.presets_dirty |= b.presets_writable;
        b.preset_switch_pending |= b.presets_writable;
        b.presets.invalidate_rows();
        cx.notify();
    }
    Some(owners)
}
