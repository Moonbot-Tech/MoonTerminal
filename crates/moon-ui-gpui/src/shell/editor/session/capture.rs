//! Capture live preferences without installing the draft or migrating a personal workspace.

use gpui::{App, Context, Window};
use moon_core::config::presets::{
    Area, Axis, DockEngine, Draft, EditError, MINE_AUTO, MINE_MANUAL, Preset, PresetId, PresetMode,
    PresetName, PresetNode as Node, PresetState, PresetTopology, Sections,
    allocate::native_lengths,
    drafts::{KeptDraft, definition_hash},
    edit::{DraftRecord, Drawn, TabNumbers},
    ids::{BlockKind, kind_of},
    slots::{self, Around},
    user,
};
use rust_i18n::t;

use super::{Entry, label, reserved};
use crate::shell::{
    Shell,
    presets::{self, factory},
};

/// Personal baselines are local definitions, independent of the text in the active locale.
pub(super) fn definition(
    state: &PresetState,
    group: &str,
    mode: PresetMode,
    id: &PresetId,
) -> Option<Preset> {
    if let Some(p) = presets::definition(state, mode, id) {
        return Some(p.clone());
    }
    let personal = match mode {
        PresetMode::Manual => MINE_MANUAL,
        PresetMode::Auto => MINE_AUTO,
    };
    (id.0 == personal).then(|| Preset {
        id: id.clone(),
        name: PresetName::Key("presets.name.mine".into()),
        description: PresetName::default(),
        mode,
        sections: state.defaults(group, id, |id| factory(mode, id)),
    })
}

/// A shared personal AUTO draft has no stored group. Find its original baseline
/// before a one-time migration adds settings to each group's snapshot.
pub(crate) fn personal_auto_owner<'a>(state: &'a PresetState, item: &KeptDraft) -> Option<&'a str> {
    let source = item.preset();
    state
        .groups
        .keys()
        .find(|g| item.applies_to(definition(state, g, source.mode, &source.id).as_ref()))
        .map(String::as_str)
}

/// Check provenance on startup and before reusing a notice, including a changed built-in.
pub(crate) fn valid(state: &PresetState, item: &KeptDraft) -> bool {
    let source = item.preset();
    if source.id.0 == MINE_AUTO {
        return personal_auto_owner(state, item).is_some();
    }
    let group = item.group.as_deref().unwrap_or_default();
    let current = definition(state, group, source.mode, &source.id);
    item.applies_to(current.as_ref())
}

/// Resolve every live strip by host name. A hidden or missing strip must not borrow a peer's tab.
fn numbers(shell: &Shell, cx: &App) -> TabNumbers {
    let Some(hosts) = shell.backend.read(cx).preset_charts.get(&shell.group) else {
        return TabNumbers::new();
    };
    hosts
        .live()
        .filter_map(|(name, host)| {
            let entity = host.view.as_ref()?.upgrade()?;
            Some((name.to_owned(), entity.read(cx).preset_numbers(cx)))
        })
        .collect()
}

/// Old layouts could lose an out-of-strip detached panel's slot before the first capture.
fn fill_slots(
    shell: &Shell,
    sections: &mut Sections,
    detached: &[String],
    cx: &App,
) -> Result<(), EditError> {
    if detached.is_empty() {
        return Ok(());
    }
    let Some(value) = sections.get_mut("manual_dock") else {
        return Ok(());
    };
    let mut tree: PresetTopology = serde_json::from_value(value.clone())
        .map_err(|_| EditError::InvalidSection("manual_dock".into()))?;
    let mut changed = false;
    for name in detached {
        if tree.panel_names().contains(name) {
            continue;
        }
        let key = format!("{}:{name}", shell.group);
        let layout = &shell.backend.read(cx).layout;
        let outside = matches!(
            kind_of(name),
            Some(BlockKind::Books | BlockKind::Coins | BlockKind::BtcMini)
        );
        let next_to_chart = outside
            && !layout.dock_split_slot.contains_key(&key)
            && !layout.dock_tab_left.contains_key(&key)
            && slots::beside(
                &mut tree,
                &[BlockKind::Chart.panel_name().into()],
                &Around {
                    axis: Axis::Horizontal,
                    before: false,
                    size: None,
                    fixed_px: None,
                },
                (
                    Node::Panel {
                        name: name.clone(),
                        fixed_px: None,
                        bare: false,
                    },
                    None,
                ),
            );
        if !next_to_chart {
            shell.draft_slot(&mut tree, name, cx);
        }
        changed = true;
    }
    if changed {
        *value = serde_json::json!(tree);
    }
    Ok(())
}

/// Empty drops all panel memberships and explicit placements. Capture the policy the
/// preview derives its rows from so applying it clears any outgoing row override.
fn empty(mode: PresetMode, shell: &Shell, cx: &App) -> Sections {
    let key = match mode {
        PresetMode::Manual => "manual_dock",
        PresetMode::Auto => "auto_dock",
    };
    let dock = PresetTopology {
        engine: Some(DockEngine::Editor),
        ..Default::default()
    };
    let mut sections = Sections::from([
        ("mode".into(), serde_json::json!(mode)),
        (key.into(), serde_json::json!(dock)),
        (
            "lite".into(),
            serde_json::json!(presets::sections::lite::saved(
                &shell.backend.read(cx).layout,
                &shell.group
            )),
        ),
        ("blocks".into(), serde_json::json!({})),
    ]);
    if mode == PresetMode::Auto {
        sections.insert("auto_blocks".into(), serde_json::json!({}));
    }
    sections
}

/// Read sections from the live adapters, including unswitched changes to a partial definition.
pub(super) fn live(
    shell: &mut Shell,
    mode: PresetMode,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> Result<Sections, EditError> {
    let detached = shell.preset_detached(cx);
    let mut sections = shell.unmeasured_lease(mode, window, cx).capture(mode, true);
    fill_slots(shell, &mut sections, &detached, cx)?;
    Ok(sections)
}

/// Include only visible side roots in the geometry used by the scene and notices.
pub(in crate::shell) fn native_root(mut tree: PresetTopology) -> Node {
    /// Collapse absent sides without introducing an extra level in the split paths.
    fn combine(axis: Axis, nodes: Vec<(Node, Option<f32>)>) -> Node {
        let mut children = nodes
            .into_iter()
            .filter(|(n, _)| !matches!(n, Node::Empty))
            .collect::<Vec<_>>();
        match children.len() {
            0 => Node::Empty,
            1 => children.pop().map(|p| p.0).unwrap_or_default(),
            _ => Node::Split {
                axis,
                fixed_px: None,
                children,
            },
        }
    }
    let mut row = vec![(tree.center, None)];
    if let Some((n, size)) = tree.left.take().filter(|_| !tree.left_closed) {
        row.insert(0, (n, Some(size)));
    }
    if let Some((n, size)) = tree.right.take().filter(|_| !tree.right_closed) {
        row.push((n, Some(size)));
    }
    let mut roots = vec![(combine(Axis::Horizontal, row), None)];
    if let Some((n, size)) = tree.bottom.take().filter(|_| !tree.bottom_closed) {
        roots.push((n, Some(size)));
    }
    combine(Axis::Vertical, roots)
}

/// Capture actual pixel lengths for the same paths the editor will expose.
fn drawn(tree: PresetTopology, extent: [f32; 2], gap: f32) -> Drawn {
    /// Native splits reserve one handle per boundary and have one flexible remainder.
    fn visit(node: &Node, area: [f32; 2], gap: f32, path: &mut Vec<u16>, out: &mut Drawn) {
        let Node::Split { axis, children, .. } = node else {
            return;
        };
        let d = usize::from(*axis == Axis::Vertical);
        let bases = children.iter().map(|(_, size)| *size).collect::<Vec<_>>();
        let sizes = native_lengths(&bases, area[d], gap);
        for (i, ((child, _), size)) in children.iter().zip(&sizes).enumerate() {
            let Ok(i) = u16::try_from(i) else { break };
            let mut next = area;
            next[d] = *size;
            path.push(i);
            visit(child, next, gap, path, out);
            path.pop();
        }
        out.insert(path.clone(), sizes);
    }
    let mut out = Drawn::new();
    visit(&native_root(tree), extent, gap, &mut Vec::new(), &mut out);
    out
}

/// The scene updates its own area after the first frame. Entry starts with the last real host size.
pub(super) fn area(
    shell: &mut Shell,
    mode: PresetMode,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> Area {
    let size = shell.unmeasured_lease(mode, window, cx).extent();
    Area {
        size,
        gap: crate::design::ui_value(cx, 8.),
    }
}

/// Build the provisional identity before accepting the first gesture, without creating a user file.
pub(super) fn start(
    shell: &mut Shell,
    entry: Entry,
    mode: PresetMode,
    area: Area,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> Result<KeptDraft, EditError> {
    let empty_start = matches!(entry, Entry::New { empty: true });
    let mut captured = if empty_start {
        empty(mode, shell, cx)
    } else {
        live(shell, mode, window, cx)?
    };
    if matches!(entry, Entry::New { empty: false }) {
        presets::windows::take_open(
            shell.backend.read(cx),
            &shell.group,
            mode,
            &mut captured,
            window,
            cx,
        )
        .map_err(|_| EditError::InvalidSection("windows".into()))?;
    } else if mode == PresetMode::Auto
        && let Some(set) = moon_core::config::presets::sections::windows::effective(&captured, mode)
            .map_err(|_| EditError::InvalidSection("windows".into()))?
    {
        presets::windows::project_dock(mode, &mut captured, &set)
            .map_err(|_| EditError::InvalidSection("auto_dock".into()))?;
    }
    let state = &shell.backend.read(cx).presets;
    let group = &shell.group;
    let id = state.active(group, mode);
    let original =
        definition(state, group, mode, &id).ok_or(EditError::InvalidSection("mode".into()))?;
    let (start, previous, hash) = if matches!(entry, Entry::New { .. }) {
        let base = if empty_start {
            t!("presets.new").to_string()
        } else {
            label(&original.name)
        };
        let name = state
            .check_name(&base, mode, &reserved(state, mode), None)
            .map_err(|_| EditError::Limit)?
            .suggested();
        let start = user::snapshot(&name, mode, captured).map_err(|_| EditError::Limit)?;
        let hash = definition_hash(&start);
        (start, Some(id), hash)
    } else {
        let hash = definition_hash(&original);
        (
            Preset {
                sections: captured,
                ..original
            },
            None,
            hash,
        )
    };
    let name = label(&start.name);
    let import_widened = state.drafts.widened.contains(&start.id);
    let (held, tabs) = if empty_start {
        (Drawn::new(), TabNumbers::new())
    } else {
        let (tree, gap) = shell.preset_pixels(cx);
        (drawn(tree, area.size, gap), numbers(shell, cx))
    };
    let mut seed = [0; 8];
    getrandom::getrandom(&mut seed).map_err(|_| EditError::Limit)?;
    let draft = Draft::open(
        start,
        &shell.preset_detached(cx),
        u64::from_ne_bytes(seed),
        held,
        tabs,
    )?;
    Ok(KeptDraft::new(
        (mode == PresetMode::Manual).then(|| group.clone()),
        previous,
        name,
        DraftRecord {
            definition_hash: hash,
            import_widened,
            draft,
        },
    ))
}
