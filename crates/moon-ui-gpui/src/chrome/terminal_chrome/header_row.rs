//! Place selectors, trading controls and the native frame in one or two rows.

use super::*;

/// The compact title and inherited trading row keep their original tight padding.
pub(super) const COMPACT_PAD: f32 = 4.;

/// A placed control needs the same space on both sides, even on a continuation line.
pub(super) fn lower_gap(ordered: bool) -> f32 {
    if ordered {
        design::CHROME_GAP
    } else {
        COMPACT_PAD
    }
}

/// The same production layout accepts controls backed by a session or by synthetic test facts.
pub(in crate::chrome) struct HeaderRow {
    pub(in crate::chrome) ordered: bool,
    pub(in crate::chrome) brand: AnyElement,
    pub(in crate::chrome) edit_frame: Option<crate::shell::editor::gate::Frame>,
    pub(in crate::chrome) selectors: Div,
    pub(in crate::chrome) trading: Div,
    pub(in crate::chrome) room: Div,
    pub(in crate::chrome) update: Option<Div>,
    pub(in crate::chrome) ambient: Vec<AnyElement>,
}

impl HeaderRow {
    /// At high content zoom use a second row for trading controls. Keep the system buttons
    /// on the title bar and leave the updater outside the measured strategy space.
    pub(in crate::chrome) fn render(
        self,
        base: Div,
        compact: bool,
        p: MoonPalette,
        cx: &App,
    ) -> AnyElement {
        // Only edited lists keep controls beyond the updater in the compact layout.
        let mut tail = self.ambient;
        let edge = design::chrome_section(cx)
            .when(!compact, |edge| edge.children(std::mem::take(&mut tail)))
            .when(!design::show_custom_window_controls(), |this| {
                this.debug_selector(|| "window-controls".into())
            })
            .when(design::show_custom_window_controls(), |this| {
                this.child(crate::shell::editor::gate::mark(
                    MoonWindowFrame::main("terminal-header-controls", 0.0)
                        .show_controls(true)
                        .visual_controls(cx)
                        .flex_none()
                        .debug_selector(|| "window-controls".into()),
                    &self.edit_frame,
                ))
            });
        let gap = design::ui_px(
            cx,
            if compact {
                COMPACT_PAD
            } else {
                design::CHROME_GAP
            },
        );
        let pad = design::ui_px(
            cx,
            if compact {
                COMPACT_PAD
            } else {
                design::HEADER_PAD_X
            },
        );
        let base = base
            .items_center()
            .gap(gap)
            .px(pad)
            .when(cfg!(target_os = "macos"), |row| {
                row.pl(design::ui_px(cx, design::titlebar_leading_inset()))
            })
            .bg(rgb(p.shell_high))
            // Facet skin: the header is the upper half of one top-lit band whose lower half is the
            // toolbar. Still opaque — the group window's root paints no fill behind this row.
            // The band also carries the window's ambient light, which a tool window has in its
            // backdrop; the layer goes in first, so the row's contents paint over it.
            .when(design::is_facet(cx), |row| {
                row.relative()
                    .bg(design::facet_header_fill(p))
                    .child(design::facet_band_lights(design::FacetBandRow::Header, cx))
            });
        if compact {
            let top = base
                .child(self.selectors)
                .child(crate::shell::editor::gate::mark(
                    MoonWindowFrame::main("terminal-header-top-drag", 0.)
                        .drag_handle()
                        .flex_1()
                        .min_w_0()
                        .h_full(),
                    &self.edit_frame,
                ))
                .child(edge);
            let gap = design::ui_px(cx, lower_gap(self.ordered));
            let lower = h_flex()
                .w_full()
                .h(design::header_height_px(cx))
                .flex_none()
                .items_center()
                .gap(gap)
                .px(gap)
                .bg(rgb(p.shell_high))
                .child(self.brand)
                .child(self.trading.gap(gap))
                .child(self.room)
                .children(self.update)
                .children(tail);
            moon_ui::v_flex()
                .w_full()
                .flex_none()
                .child(top)
                .child(lower)
                .into_any_element()
        } else {
            base.child(self.brand)
                .child(self.selectors)
                .child(design::chrome_divider(cx, p))
                .child(self.trading)
                .child(self.room)
                .children(self.update)
                .child(edge)
                .into_any_element()
        }
    }
}
