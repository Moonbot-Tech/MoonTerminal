//! Hit regions and visible controls inside the chart toolbar's measured tab slot.

use gpui::*;
use moon_core::config::presets::sections::chart_tabs::TabKind;
use moon_ui::{MoonButton, MoonPalette, MoonSize};
use rust_i18n::t;

use super::{Action, Editor, active, block, label, ordered};
use crate::{design, panels::common::text_tooltip, shell::editor::scene};

/// The input gate and painter share the same rectangle and command.
pub(in crate::shell::editor) struct Control {
    pub rect: Bounds<Pixels>,
    pub action: Action,
    id: String,
    text: String,
    selected: bool,
}

impl Control {
    /// Read the whole caption, including characters elided from the button but kept on hover.
    #[cfg(test)]
    pub(in crate::shell::editor) fn caption(&self) -> &str {
        &self.text
    }

    /// This face never sends an action to the preview or opens a menu over a live panel.
    pub fn face(&self, origin: Point<Pixels>, p: MoonPalette, cx: &App) -> AnyElement {
        let mut rect = self.rect;
        rect.origin -= origin;
        let width = rect.size.width.as_f32();
        let base = MoonButton::new(SharedString::from(self.id.clone()))
            .ghost()
            .xsmall()
            .width(width)
            .padding_x(2.)
            .selected(self.selected);
        let button = match &self.action {
            Action::Menu => base.icon("icons/plus.svg"),
            Action::Close(_) => base.icon("icons/close.svg"),
            _ => base
                .mono(false)
                .label(design::fit_text(&self.text, width - 8., |s| label_width(s, cx)).0),
        };
        scene::at(rect)
            .id(SharedString::from(format!("{}-target", self.id)))
            .debug_selector(|| self.id.clone())
            .overflow_hidden()
            .flex()
            .items_center()
            .cursor_pointer()
            .bg(rgb(p.shell_high))
            .tooltip(text_tooltip(self.text.clone()))
            .child(crate::problem_report::covers::covered_if(
                matches!(self.action, Action::Open(_)),
                button,
            ))
            .into_any_element()
    }
}

/// The Xs button uses a regular proportional segment in both selection states.
fn label_width(text: &str, cx: &App) -> f32 {
    design::ui_text_width_zoomed(
        cx,
        text,
        MoonSize::Xs.control_metrics().font_size,
        400.,
        false,
    )
}

/// Keep the selected tab, a neighbour when it fits, and the plus button. The inspector
/// always offers the whole list. The first tab is permanent even on imported hosts.
pub(in crate::shell::editor) fn controls(
    editor: &Editor,
    name: &str,
    rect: Bounds<Pixels>,
    adding: bool,
    cx: &App,
) -> Vec<Control> {
    let chart = block(editor, name);
    let width = rect.size.width.as_f32();
    if chart.strip == Some(false) || rect.size.height < px(24.) || width < 88. {
        return Vec::new();
    }
    let mut left = rect.left();
    let top = rect.top();
    let mut controls = vec![];
    let mut push = |id: String, action: Action, text: String, selected: bool, w: f32| {
        let w = px(w).min(rect.right() - left);
        if w <= px(0.) {
            return;
        }
        let rect = Bounds::new(point(left, top), size(w, rect.size.height));
        left += w;
        controls.push(Control {
            rect,
            action,
            id,
            text,
            selected,
        });
    };
    if adding {
        // Stay inside the captured surface even when the editor only has a single narrow slot.
        for (id, kind, word) in [
            ("add", TabKind::Add, t!("editor.add")),
            ("set", TabKind::Custom, t!("dock.twin.set")),
        ] {
            push(
                format!("editor-chart-{id}-{name}"),
                Action::New(kind),
                word.to_string(),
                false,
                ((width - 24.) / 2.).min(88.),
            );
        }
    } else {
        let tabs = ordered(&chart);
        let selected = chart.tabs.get(active(&chart));
        let shown = tabs
            .iter()
            .position(|t| selected.is_some_and(|s| s.id == t.id))
            .unwrap_or_default();
        let room = width - 24.;
        let count = ((room / 70.).floor() as usize).max(1).min(chart.tabs.len());
        let first = (shown + 1).saturating_sub(count);
        for (i, tab) in tabs.into_iter().enumerate().skip(first).take(count) {
            let text = label(editor, name, &chart, tab, cx);
            let close = if i == 0 { 0. } else { 20. };
            let w = (label_width(&text, cx).ceil() + 16.)
                .clamp(42., 170.)
                .min(room / count as f32 - close);
            push(
                format!("editor-chart-tab-{name}-{i}"),
                Action::Open(tab.id.clone()),
                text,
                i == shown,
                w,
            );
            if i != 0 {
                push(
                    format!("editor-chart-close-{name}-{i}"),
                    Action::Close(tab.id.clone()),
                    t!("editor.close_tab").to_string(),
                    false,
                    close,
                );
            }
        }
    }
    push(
        format!("editor-chart-plus-{name}"),
        Action::Menu,
        t!("dock.ctl.add_tab").to_string(),
        adding,
        24.,
    );
    controls
}
