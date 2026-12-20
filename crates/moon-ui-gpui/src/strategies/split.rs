//! Panel splitter layout: drag state, widths persistence, and the resize handles.

use super::*;

/// Panel boundary being dragged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum PanelSplit {
    Tree,
    Versions,
    Sections,
}

/// Splitter drag payload.
#[derive(Clone)]
pub(super) struct PanelResizeDrag {
    pub(super) which: PanelSplit,
}

/// Empty splitter drag ghost; the panel itself follows the pointer.
struct SplitGhost;
impl Render for SplitGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// Width of a panel splitter in logical pixels.
pub(super) const PANEL_SPLIT_W: f32 = 5.0;
/// Tree controls fit down to the icon-only footer at this width.
const TREE_MIN_W: f32 = 240.0;
/// Width of the collapsed Versions strip.
const VERSIONS_COLLAPSED_W: f32 = 22.0;

/// Compute responsive first-run widths for the tree and schema-sections panels.
///
/// Args:
///     viewport_width: Current logical viewport width.
///     longest_section_label_width: Measured width of the longest selected section title.
///
/// Returns:
///     The clamped tree and schema-sections widths, respectively.
pub(super) fn default_panel_widths(
    viewport_width: f32,
    longest_section_label_width: f32,
) -> (f32, f32) {
    (
        (viewport_width * 0.30).clamp(TREE_MIN_W, 900.0),
        (longest_section_label_width + 32.0).clamp(150.0, 320.0),
    )
}

/// At high content zoom the minimum window can be only 460 logical pixels wide.
/// The tree then gets a page in the trigger switch instead of squeezing the editor out.
#[derive(Clone, Copy, Default)]
pub(super) enum TreeLayout {
    #[default]
    Normal,
    Beside(f32),
    Page(f32),
}

impl TreeLayout {
    /// Reserve room for a trigger editor without rewriting the preferred splitter width.
    pub(super) fn fit(tab: right_tab::RightTab, viewport: f32, pane: f32) -> Self {
        let available = viewport - PANEL_SPLIT_W - pane;
        if tab != right_tab::RightTab::Triggers {
            Self::Normal
        } else if available < TREE_MIN_W {
            Self::Page(viewport)
        } else {
            Self::Beside(available)
        }
    }

    /// Width shared by all controls in the tree, including deferred tree rows.
    pub(super) fn width(self, preferred: f32) -> f32 {
        match self {
            Self::Normal => preferred,
            Self::Beside(max) => preferred.min(max),
            Self::Page(width) => width,
        }
    }

    /// Only a separate tree page hides the splitter.
    pub(super) fn paged(self) -> bool {
        matches!(self, Self::Page(_))
    }

    /// The main tab switch must remain reachable after leaving the trigger page,
    /// even if the preferred tree consumes the entire window on another tab.
    pub(super) fn switch_above_tree(self, viewport: f32, preferred: f32, minimum: f32) -> bool {
        !self.paged() && self.right_width(viewport, preferred) < minimum
    }

    /// Remaining content width to the right of a split tree, or the whole page.
    pub(super) fn right_width(self, viewport: f32, preferred: f32) -> f32 {
        if self.paged() {
            viewport
        } else {
            viewport - self.width(preferred) - PANEL_SPLIT_W
        }
    }
}

/// `MoonSegmentItem::fit_width` takes font-relative bounds. Reserve the strip's
/// padding and gaps before fitting three labels into a small content width.
pub(super) fn segment_limit(width: f32, usual: f32, cx: &App) -> f32 {
    usual.min((width - design::ui_value(cx, 32.0)) / (3.0 * design::font_scale(cx)))
}

impl StrategiesView {
    /// Shared by the tree, the deferred row renderers and the opposite pane.
    pub(super) fn tree_width(&self) -> f32 {
        self.tree_layout.width(self.panels.tree_w)
    }

    /// Persist panel widths and Versions collapse state in layout.
    /// The debounced save loop drains `layout_dirty`, as it does for window geometry.
    pub(super) fn save_panels(&mut self, cx: &mut Context<Self>) {
        let mut p = self.panels;
        p.versions_collapsed = self.versions.collapsed;
        self.panels = p;
        self.backend.update(cx, |b, _| {
            let cur = b.layout.strategies_panels;
            if (
                cur.tree_w,
                cur.versions_w,
                cur.sections_w,
                cur.widths_user_set,
                cur.versions_collapsed,
            ) != (
                p.tree_w,
                p.versions_w,
                p.sections_w,
                p.widths_user_set,
                p.versions_collapsed,
            ) {
                b.layout.strategies_panels = p;
                b.layout_dirty = true;
            }
        });
    }

    /// Build a draggable vertical splitter between panels.
    pub(super) fn panel_splitter(&self, which: PanelSplit, cx: &Context<Self>) -> AnyElement {
        let p = MoonPalette::active(cx);
        div()
            .id(SharedString::from(format!("strat-split-{which:?}")))
            .w(px(PANEL_SPLIT_W))
            .h_full()
            .flex_none()
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(move |s| s.bg(moon_alpha(p.blue, 0.35)))
            .on_drag(PanelResizeDrag { which }, |_, _, _, cx| {
                cx.new(|_| SplitGhost)
            })
            .into_any_element()
    }

    /// Resize a panel from the pointer's window-relative position minus the panel's left edge.
    /// Absolute positioning remains stable when intermediate drag events are missed.
    pub(super) fn on_panel_split_drag(
        &mut self,
        x: f32,
        which: PanelSplit,
        cx: &mut Context<Self>,
    ) {
        if self.tree_layout.paged() {
            return;
        }
        self.panels.widths_user_set = true;
        match which {
            PanelSplit::Tree => {
                self.panels.tree_w =
                    (x - PANEL_SPLIT_W / 2.0).clamp(TREE_MIN_W, self.tree_layout.width(900.0));
            }
            PanelSplit::Versions => {
                self.panels.versions_w =
                    (x - self.panels.tree_w - PANEL_SPLIT_W * 1.5).clamp(90.0, 420.0);
            }
            PanelSplit::Sections => {
                let vers = if self.versions.collapsed {
                    VERSIONS_COLLAPSED_W
                } else {
                    self.panels.versions_w + PANEL_SPLIT_W
                };
                self.panels.sections_w =
                    (x - self.panels.tree_w - PANEL_SPLIT_W - vers - PANEL_SPLIT_W / 2.0)
                        .clamp(150.0, 520.0);
            }
        }
        self.save_panels(cx);
        cx.notify();
    }
}
