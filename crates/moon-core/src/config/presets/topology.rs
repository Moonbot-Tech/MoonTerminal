//! Name-only dock layouts whose dimensions scale with the destination window.

use serde::{Deserialize, Serialize};

/// Direction in which a split divides its parent extent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    Horizontal,
    Vertical,
}

/// Omit the ordinary tab header setting from portable layouts.
fn is_false(value: &bool) -> bool {
    !value
}

/// Fixed children carry fractions of their parent and flexible children omit the size.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum PresetNode {
    #[default]
    Empty,
    Panel {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fixed_px: Option<f32>,
        #[serde(default, skip_serializing_if = "is_false")]
        bare: bool,
    },
    Tabs {
        panels: Vec<String>,
        active: Option<String>,
    },
    Split {
        axis: Axis,
        /// A nested split may itself be a fixed-width column in its parent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fixed_px: Option<f32>,
        children: Vec<(PresetNode, Option<f32>)>,
    },
}

/// Editor layouts can deliberately park every panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DockEngine {
    Editor,
}

/// Each side consumes a fraction of the window's width or height. Additive display
/// options may occur both on the layout and on individual nodes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PresetTopology {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<DockEngine>,
    /// Auto's shared cores rail sits outside the dock. An absent preference
    /// uses the same width as a fresh workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rail_width: Option<f32>,
    /// One ExchangeBooks per dock, including when it lives in a named tab strip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exchange_books: Option<crate::config::BookKind>,
    pub center: PresetNode,
    pub left: Option<(PresetNode, f32)>,
    pub right: Option<(PresetNode, f32)>,
    pub bottom: Option<(PresetNode, f32)>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub left_closed: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub right_closed: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub bottom_closed: bool,
}

/// Capture a size even when layout has yet to assign a positive parent extent.
pub fn frac_from_px(px: f32, extent: f32) -> f32 {
    if extent > 0.0 {
        (px / extent).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Resolve a saved fraction without shrinking the panel past its minimum.
pub fn px_from_frac(frac: f32, extent: f32, min_px: f32) -> f32 {
    (frac * extent).max(min_px)
}

impl PresetTopology {
    /// The rail stores logical pixels, independent of temporary window fitting.
    pub fn auto_rail_width(&self) -> f32 {
        self.rail_width
            .unwrap_or(crate::config::AUTO_WORKSPACE_RAIL_WIDTH_DEFAULT)
    }

    /// Visit occupied side docks in the same order used to enumerate names.
    fn sides(&self) -> impl Iterator<Item = &(PresetNode, f32)> {
        [&self.left, &self.right, &self.bottom]
            .into_iter()
            .flatten()
    }

    /// Validate every side and the center before applying any dock.
    pub(super) fn valid_fractions(&self) -> bool {
        let mut seen = std::collections::HashSet::new();
        self.panel_names().into_iter().all(|name| seen.insert(name))
            && self.center.valid_fractions()
            && self
                .sides()
                .all(|(node, size)| (0.0..=1.0).contains(size) && node.valid_fractions())
    }

    /// Select a panel's tab wherever it is visible. A closed side keeps its own tab.
    pub fn select_tab(&mut self, name: &str) {
        self.center.select_tab(name);
        for (side, closed) in [
            (&mut self.left, self.left_closed),
            (&mut self.right, self.right_closed),
            (&mut self.bottom, self.bottom_closed),
        ] {
            if let (Some((node, _)), false) = (side, closed) {
                node.select_tab(name);
            }
        }
    }

    /// Keep explicit navigation when deciding whether a stored detached slot can be reused.
    pub(super) fn matches(&self, captured: &Self) -> bool {
        self.clone().compare(captured.clone(), false)
    }

    /// The edited marker compares tab order and geometry, independently of navigation.
    pub(super) fn same_layout(self, captured: Self) -> bool {
        self.compare(captured, true)
    }

    /// Normalize the two disposable projections only. The saved trees retain every choice.
    fn compare(self, mut live: Self, ignore_tab: bool) -> bool {
        let mut base = self;
        base.center.align(&mut live.center, ignore_tab);
        for (side, other) in [
            (&mut base.left, &mut live.left),
            (&mut base.right, &mut live.right),
            (&mut base.bottom, &mut live.bottom),
        ] {
            if let (Some((node, _)), Some((other, _))) = (side, other) {
                node.align(other, ignore_tab);
            }
        }
        base == live
    }

    /// List center, left, right and bottom panels in layout order, including unknown names.
    pub fn panel_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        self.center.collect_names(&mut names);
        for (node, _) in self.sides() {
            node.collect_names(&mut names);
        }
        names
    }

    /// Drop unavailable panels and reclaim the space of any emptied side dock.
    pub fn retain_panels(&mut self, keep: impl Fn(&str) -> bool) {
        self.center.retain(&keep);
        for side in [&mut self.left, &mut self.right, &mut self.bottom] {
            if let Some((node, _)) = side {
                node.retain(&keep);
                if matches!(node, PresetNode::Empty) {
                    *side = None;
                }
            }
        }
        if self.exchange_books.is_some() && !self.panel_names().iter().any(|n| n == "ExchangeBooks")
        {
            self.exchange_books = None;
        }
    }
}

impl PresetNode {
    /// Larger live divider positions must use a portable fraction instead.
    pub const MAX_FIXED_PX: f32 = 4000.;

    /// Select only an existing member. A changed layout never gains a missing panel.
    fn select_tab(&mut self, name: &str) {
        match self {
            Self::Tabs { panels, active } if panels.iter().any(|panel| panel == name) => {
                *active = Some(name.to_owned());
            }
            Self::Split { children, .. } => {
                for (child, _) in children {
                    child.select_tab(name);
                }
            }
            _ => {}
        }
    }

    /// Bring two nodes to one spelling, leaving every real difference in place.
    fn align(&mut self, live: &mut Self, ignore_tab: bool) {
        for node in [&mut *self, &mut *live] {
            let Self::Tabs { panels, .. } = node else {
                continue;
            };
            if let [name] = panels.as_mut_slice() {
                *node = Self::Panel {
                    name: std::mem::take(name),
                    fixed_px: None,
                    bare: false,
                };
            }
        }
        match (self, live) {
            (
                Self::Tabs {
                    panels,
                    active: chosen,
                },
                Self::Tabs {
                    panels: shown,
                    active,
                },
            ) if panels == shown && (ignore_tab || chosen.is_none()) => chosen.clone_from(active),
            (Self::Split { children, .. }, Self::Split { children: live, .. }) => {
                for ((child, _), (other, _)) in children.iter_mut().zip(live) {
                    child.align(other, ignore_tab);
                }
            }
            _ => {}
        }
    }

    /// Check every fixed child relative to its immediate parent.
    fn valid_fractions(&self) -> bool {
        match self {
            Self::Empty => true,
            Self::Panel { fixed_px, .. } => {
                fixed_px.is_none_or(|px| px > 0.0 && px <= Self::MAX_FIXED_PX)
            }
            Self::Tabs { panels, active } => {
                active.as_ref().is_none_or(|name| panels.contains(name))
            }
            Self::Split {
                children, fixed_px, ..
            } => {
                fixed_px.is_none_or(|px| px > 0.0 && px <= Self::MAX_FIXED_PX)
                    && children.iter().all(|(node, size)| {
                        size.is_none_or(|f| (0.0..=1.0).contains(&f)) && node.valid_fractions()
                    })
                    && children.iter().filter_map(|(_, size)| *size).sum::<f32>() <= 1.0 + 1e-3
            }
        }
    }

    /// Append leaf names without treating the active tab as a second panel.
    fn collect_names(&self, names: &mut Vec<String>) {
        match self {
            Self::Empty => {}
            Self::Panel { name, .. } => names.push(name.clone()),
            Self::Tabs { panels, .. } => names.extend_from_slice(panels),
            Self::Split { children, .. } => {
                for (child, _) in children {
                    child.collect_names(names);
                }
            }
        }
    }

    /// Prune bottom-up so a disappearing subtree cannot leave an empty split slot.
    fn retain(&mut self, keep: &impl Fn(&str) -> bool) {
        match self {
            Self::Empty => {}
            Self::Panel { name, .. } => {
                if !keep(name) {
                    *self = Self::Empty;
                }
            }
            Self::Tabs { panels, active } => {
                panels.retain(|name| keep(name));
                if panels.is_empty() {
                    *self = Self::Empty;
                } else if active.as_ref().is_some_and(|name| !panels.contains(name)) {
                    *active = None;
                }
            }
            Self::Split {
                children, fixed_px, ..
            } => {
                children.retain_mut(|(child, _)| {
                    child.retain(keep);
                    !matches!(child, Self::Empty)
                });
                match children.as_mut_slice() {
                    [] => *self = Self::Empty,
                    // Tabs cannot carry their parent's fixed dimension. Keep its wrapper
                    // but discard the surviving child's obsolete inner allocation.
                    [(Self::Tabs { .. }, size)] if fixed_px.is_some() => *size = None,
                    [(only, _)] => {
                        // A child's former dimension was relative to the disappearing split.
                        // The remaining panel now occupies the outer column or row.
                        if let Self::Panel { fixed_px: size, .. }
                        | Self::Split { fixed_px: size, .. } = only
                        {
                            *size = *fixed_px;
                        }
                        *self = std::mem::take(only);
                    }
                    _ => {}
                }
            }
        }
    }
}
