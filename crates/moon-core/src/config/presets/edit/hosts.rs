//! A covered host still owns its placements. Only the last disabled host frees the row.

use crate::config::presets::{
    PresetNode,
    ids::{BlockKind, kind_of},
    sections::{
        bars::{BarId, RowState},
        blocks::BlockSettings,
    },
};

use super::EditView;

/// Calling this with each node rather than with the painted leaves also sees covered tabs
/// and a just-edited draft before GPUI measures its replacement.
fn visit(node: &PresetNode, visible: bool, found: &mut impl FnMut(&str, bool)) {
    match node {
        PresetNode::Panel { name, .. } => found(name, visible),
        PresetNode::Tabs { panels, active } => {
            let active = active
                .as_ref()
                .filter(|n| panels.contains(n))
                .or_else(|| panels.first());
            for name in panels {
                found(name, visible && Some(name) == active);
            }
        }
        PresetNode::Split { children, .. } => {
            for (child, _) in children {
                visit(child, visible, found);
            }
        }
        PresetNode::Empty => {}
    }
}

impl EditView {
    /// Every chart and Detects host shares a single list. One visible host wins over any
    /// number of disabled ones. A covered placement is never offered as a fresh copy.
    pub fn row_state(&self, row: &BarId) -> RowState {
        if matches!(row, BarId::Header | BarId::Trading) {
            return RowState::Shown;
        }
        let mut state = RowState::Off;
        let mut check = |name: &str, visible: bool| {
            let entry = self.blocks.entries.get(name);
            let carries = match row {
                BarId::Chart => {
                    kind_of(name) == Some(BlockKind::Chart)
                        && !matches!(entry.and_then(|e| e.settings.as_ref()),
                        Some(BlockSettings::Chart(chart)) if chart.strip == Some(false))
                }
                BarId::Detects => {
                    kind_of(name) == Some(BlockKind::Detects)
                        && entry.and_then(|e| e.header).unwrap_or(true)
                }
                BarId::Panel(panel) => panel == name,
                _ => false,
            };
            if carries {
                if visible {
                    state = RowState::Shown;
                } else if state != RowState::Shown {
                    state = RowState::BehindTab;
                }
            }
        };
        let others = self
            .windows
            .iter()
            .flat_map(|w| w.windows.iter().filter(|w| w.enabled).map(|w| &w.dock));
        for dock in std::iter::once(&self.dock).chain(others) {
            visit(&dock.center, true, &mut check);
            for (side, closed) in [
                (&dock.left, dock.left_closed),
                (&dock.right, dock.right_closed),
                (&dock.bottom, dock.bottom_closed),
            ] {
                if let Some((node, _)) = side {
                    visit(node, !closed, &mut check);
                }
            }
        }
        state
    }
}
