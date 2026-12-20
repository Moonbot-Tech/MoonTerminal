//! The right side of the Strategies window: which of its three views is open, and the switch
//! between them with the window's one set of save controls beside it.
//!
//! All three are views of the same strategy editor over the same tree selection; only the open
//! one is built.

use gpui::*;
use moon_ui::{MoonSegmentItem, MoonSegmentedControl, h_flex};
use rust_i18n::t;

use super::StrategiesView;
use crate::design;

/// The open view of the right side.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum RightTab {
    /// Versions, sections and parameter panes.
    #[default]
    Params,
    /// "WL distribution": the whitelist / blacklist split between cores.
    Distribution,
    /// "Triggers": the trigger-key map of the cores and strategies the tree selects.
    Triggers,
}

impl RightTab {
    /// Tabs in switch order.
    const ALL: [RightTab; 3] = [RightTab::Params, RightTab::Distribution, RightTab::Triggers];
}

impl StrategiesView {
    /// The three-item switch between the right side's views, and the save controls.
    pub(in crate::strategies) fn right_tab_switch(
        &self,
        width: f32,
        trigger_pages: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let view = cx.entity();
        let open = self.right_tab;
        let max = super::split::segment_limit(width, 140.0, cx);
        let items = RightTab::ALL.map(|tab| {
            let item = match tab {
                RightTab::Params => MoonSegmentItem::new("", t!("strat.tab_params").to_string()),
                RightTab::Distribution => {
                    MoonSegmentItem::new("", t!("strat.tab_distribution").to_string())
                        .tooltip(t!("strat.tab_distribution_tip").to_string())
                }
                RightTab::Triggers => {
                    // Describe the destination even when another tab is still selected.
                    let tip = if trigger_pages {
                        format!(
                            "{} · {} · {}",
                            t!("toolbar.strategies"),
                            t!("strat.trig_view_scheme"),
                            t!("strat.trig_view_matrix")
                        )
                    } else {
                        t!("strat.tab_triggers_tip").to_string()
                    };
                    MoonSegmentItem::new("", t!("strat.tab_triggers").to_string()).tooltip(tip)
                }
            };
            item.fit_width(cx, 64.0, max).selected(tab == open)
        });
        let switch = MoonSegmentedControl::new("strat-right-tab")
            .items(items)
            .on_click(move |ix, _, _window, app| {
                let Some(tab) = RightTab::ALL.get(ix).copied() else {
                    return;
                };
                view.update(app, |this, cx| this.open_right_tab(tab, cx));
            })
            .render();
        h_flex()
            .w_full()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px(design::ui_px(cx, 8.0))
            .py(design::ui_px(cx, 4.0))
            .child(switch)
            .child(div().flex_1())
            .children(self.field_edit_actions(cx))
            .into_any_element()
    }

    /// Open `tab`, repainting only when it changes.
    pub(in crate::strategies) fn open_right_tab(&mut self, tab: RightTab, cx: &mut Context<Self>) {
        if self.right_tab != tab {
            if tab != RightTab::Triggers {
                self.triggers.close_popup();
            }
            self.right_tab = tab;
            self.persist_session(cx);
            cx.notify();
        }
    }
}
