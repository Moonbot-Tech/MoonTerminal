//! [OrdersPanel] event/focus/panel/render trait impls.

use super::*;

impl EventEmitter<PanelEvent> for OrdersPanel {}
impl Focusable for OrdersPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Panel for OrdersPanel {
    /// Coalesces hidden-tab work into one rebuild when the panel becomes visible.
    fn set_active(&mut self, active: bool, _window: &mut Window, cx: &mut Context<Self>) {
        let _stall = crate::diag::stall::span(crate::diag::stall::StallKind::Activate, "orders")
            .with_window(|| _window.window_handle().window_id().as_u64());
        if self.gate.set_active(active) {
            let backend = self.backend.clone();
            self.rebuild_cache(backend.read(cx));
            cx.notify();
        }
    }

    fn panel_name(&self) -> &'static str {
        "Orders"
    }
    /// Visible tab caption. `panel_name` is the stable persistence key and stays untouched.
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        crate::persistence::panel_meta::tab_label(self.panel_name())
    }
    // Closing returns the panel to the bottom row rather than deleting it; see
    // `Shell::PanelCloseRequested` handling.
    fn closable(&self, _cx: &App) -> bool {
        true
    }
    // A single panel split out on its own keeps its header so it still has a drag handle and close
    // button.
    fn show_dock_header(&self, _cx: &App) -> bool {
        true
    }
    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        crate::persistence::panel_meta::panel_title(self.panel_name())
    }
    fn dump(&self, cx: &App) -> PanelState {
        // Persist the group for reconstruction and the view's sorting, kind, filter, and column
        // settings. Since schema v11, Core IDs equal stable `ServerConfig.uid` values, but the
        // product intentionally resets the selected-core filter to All instead of persisting it,
        // matching the egui behavior.
        PanelState {
            panel_name: "Orders".to_string(),
            children: Vec::new(),
            info: PanelInfo::panel(serde_json::json!({
                "group": self.group,
                "primary": self.view.primary.to_u8(),
                "kind": self.view.kind.to_u8(),
                "origin": self.view.origin.to_u8(),
                "newest_first": self.view.newest_first,
                "only_current": self.view.only_current_market,
                "coin": self.coin_query,
                "strategy_mask": self.strategy_mask,
                "main_on_top": self.view.main_on_top.to_u8(),
                // Store visible columns as stable keys rather than a mask so enum reordering is
                // harmless. A missing field restores every column as visible.
                "columns": self
                    .view
                    .visible_columns()
                    .iter()
                    .map(|c| c.key())
                    .collect::<Vec<_>>(),
                // Persist header drag order as stable keys. It lives in `table_state`, so read it
                // directly; an empty list leaves the default `ALL` order.
                "column_order": self
                    .table_state
                    .read(cx)
                    .column_order
                    .iter()
                    .map(|k| k.to_string())
                    .collect::<Vec<_>>(),
            })),
        }
    }
    fn on_added_to(
        &mut self,
        dock_area: WeakEntity<DockArea>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        self.dock = Some(dock_area);
    }
    fn toolbar_buttons(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Vec<AnyElement>> {
        Some(vec![
            crate::persistence::table_persist::reset_button(
                "orders-reset-widths",
                &self.table_state,
            ),
            crate::panels::detach_button(
                "Orders",
                self.group.clone(),
                self.backend.clone(),
                self.dock.clone(),
                cx,
            ),
        ])
    }
}

/// Count the rows intersecting MoonUI's measured list viewport, including partial edge rows.
/// Before the first layout there is no viewport, so show the filtered total alone.
pub(super) fn shown_orders(
    scroll: &moon_ui::MoonVirtualListScrollHandle,
    row_height: f32,
    total: usize,
) -> Option<usize> {
    let scroll = scroll.0.borrow();
    let height = f32::from(scroll.last_item_size?.item.height);
    if height <= 0.0 || row_height <= 0.0 {
        return None;
    }
    let top = (-f32::from(scroll.base_handle.offset().y)).max(0.0);
    let first = (top / row_height).floor() as usize;
    let end = ((top + height) / row_height).ceil() as usize;
    Some(end.min(total).saturating_sub(first))
}

/// Build the footer line and its tooltip. A scrolling list states the viewport count and then
/// the split by kind; under `All` the total is left out of the split, since the viewport count
/// already ends with it. A single-kind filter names only that kind so a hidden category never
/// appears to have zero orders.
pub(super) fn footer_counts(
    kind: OrderKind,
    real: usize,
    emu: usize,
    shown: Option<usize>,
) -> (String, String) {
    let total = real + emu;
    let summary = match kind {
        OrderKind::All => {
            t!("orders.footer_total", total = total, real = real, emu = emu).to_string()
        }
        OrderKind::Real => format!("{}: {real}", t!("orders.kind.real")),
        OrderKind::Emu => format!("{}: {emu}", t!("orders.kind.emu")),
    };
    let tip = if kind == OrderKind::All {
        t!(
            "orders.footer_total_tip",
            total = total,
            real = real,
            emu = emu
        )
        .to_string()
    } else {
        summary.clone()
    };
    let head = match shown {
        Some(shown) if shown < total => {
            let split = match kind {
                OrderKind::All => format!(
                    "{}: {real} · {}: {emu}",
                    t!("orders.kind.real"),
                    t!("orders.kind.emu")
                ),
                OrderKind::Real | OrderKind::Emu => summary,
            };
            let shown = t!("orders.footer_shown", shown = shown, total = total);
            format!("{shown} · {split}")
        }
        _ => summary,
    };
    (head, tip)
}

/// The box of the footer's head, held to one line and cut with an ellipsis where the dock is too
/// narrow. The caller adds `head` itself as the child.
///
/// Its height must not depend on its text: the text carries the visible-row count, the count
/// follows the list height, and a wrapping head lets the two flip each other on every frame.
/// A scope tail has a zero flex basis, so it yields its space before the head is cut.
///
/// The width is measured here because GPUI's truncating text has no reliable width of its own.
/// An uncached dock panel is laid out at zero width before its real one; the text is cut to a
/// lone "…" there, and the next unconstrained measure returns that cached size. The extra pixel
/// is for a fractional scale, where rounding to device pixels takes up to half of one and the
/// text loses its last letters.
pub(super) fn footer_head(head: &str, p: MoonPalette, cx: &App) -> Div {
    crate::panels::footer_text_style(div(), crate::panels::FooterWeight::Regular, p.text_soft, cx)
        .w(px(
            design::mono_body_text_width(cx, head, 400.0).ceil() + 1.0
        ))
        .min_w_0()
        .truncate()
}

impl Render for OrdersPanel {
    /// Render the Orders panel: the control bar, the order table and the footer.
    ///
    /// The root fills itself with `table_body` and draws solid rules between the three bands.
    /// Under the Facet skin it paints no fill, so the dock's surface shows through, and the rules
    /// fade toward the panel edges.
    ///
    /// Args:
    ///     _window: Host window; unused.
    ///     cx: Panel context used to read the backend and wire the controls.
    ///
    /// Returns:
    ///     The complete Orders panel element tree.
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _stall = crate::diag::stall::span(crate::diag::stall::StallKind::Render, "orders")
            .with_window(|| _window.window_handle().window_id().as_u64());
        crate::diag::bump(&crate::diag::ORDERS_RENDER);
        let _render_us = crate::diag::scope(&crate::diag::ORDERS_RENDER_US);
        let view = self.view;
        let scope = self.effective_scope(self.backend.read(cx));
        let auto_core = scope.is_auto_core();
        let marker = self.scope_marker(self.backend.read(cx), &scope);
        let cores = self.group_cores(self.backend.read(cx));
        let p = MoonPalette::active(cx);

        // Expiring an optimistic stop changes the displayed SL/TS/VStop key back to the feed-owned
        // value. Rebuild once when such a column is active so row order and cells change together.
        let overlay_len = self.stop_overlay.len();
        self.stop_overlay
            .retain(|_, (_, t)| t.elapsed() < Duration::from_secs(3));
        if self.stop_overlay.len() != overlay_len
            && self.view.header_sort.is_some_and(|(column, _)| {
                matches!(column, OrdCol::Sl | OrdCol::Ts | OrdCol::Vstop)
            })
        {
            let backend = self.backend.clone();
            self.rebuild_cache(backend.read(cx));
        }

        // Control bar.
        let mut controls = h_flex()
            .w_full()
            .flex_none()
            .gap_2()
            .items_center()
            .px_2()
            .py_1()
            .child(self.source_combo(&cores, cx))
            .child(self.kind_combo(cx))
            .child(self.origin_combo(cx))
            // Sized as the Alerts and Report coin fields are; at a narrow panel it shrinks toward a
            // floor that still shows a few letters rather than pushing the menus off the bar.
            .child(
                div().w(px(90.0)).min_w(px(48.0)).flex_shrink(1.0).child(
                    MoonInput::new("orders-coin")
                        .state(&self.coin_input)
                        // The Report's placeholder, as the Alerts coin filter uses: one control,
                        // one wording.
                        .placeholder(t!("report.filter.coin_ph").to_string())
                        .size(design::INPUT_SIZE)
                        .cleanable(true),
                ),
            )
            // The strategy mask stays with the filters, right of the coin field and left of the
            // column picker: the typed text is the visible reason a table is short. It shrinks the
            // way the coin field does, to the same floor, before the menus are pushed off the bar.
            // The wrapper carries the tooltip, since GPUI hangs one only off an element with an id.
            .child(
                div()
                    .id("orders-strategy-mask-tip")
                    .w(design::font_w_px(cx, 120.0))
                    .min_w(px(48.0))
                    .flex_shrink(1.0)
                    .tooltip(crate::panels::common::text_tooltip(
                        crate::panels::common::strategy_query_tip(t!("orders.strategy_mask_tip")),
                    ))
                    .child(
                        MoonInput::new("orders-strategy-mask")
                            .state(&self.strategy_mask_input)
                            // The Report's placeholder: one control, one wording.
                            .placeholder(t!("report.filter.strategy_mask_ph").to_string())
                            .size(design::INPUT_SIZE)
                            .cleanable(true),
                    ),
            );
        if view.only_current_market {
            controls = controls.child(
                div()
                    .text_size(design::t_body(cx))
                    .text_color(rgb(p.text_muted))
                    .child(format!("· {}", t!("orders.only_current"))),
            );
        }
        // Field selector and settings sit at the RIGHT edge of the bar, apart from the filters that
        // change what the table shows: view configuration is a different job from filtering, and the
        // same pairing sits on the right in the Screener and Assets bars.
        let controls = if auto_core {
            controls.flex_wrap().child(
                h_flex()
                    .ml_auto()
                    .gap_2()
                    .child(self.columns_menu(cx))
                    .child(self.sort_menu(cx)),
            )
        } else {
            controls
                .child(div().flex_1())
                .child(self.columns_menu(cx))
                .child(self.sort_menu(cx))
        };

        // Virtualized table using the reference HTML geometry.
        // Highlight one row per Main-open `(core, market)` pair; see `table::orders_table`.
        // Prune optimistic stop toggles aged three seconds or more, then snapshot the survivors for
        // SL/TS/Vstop cells.
        let stop_overlay: Rc<std::collections::HashMap<(CoreId, u64, u8), bool>> = Rc::new(
            self.stop_overlay
                .iter()
                .map(|(k, (v, _))| (*k, *v))
                .collect(),
        );
        let table = table::orders_table(self, stop_overlay, marker, cx);
        let scroll = self.row_scroll.clone();
        let row_height = design::table_row_h(cx);
        let total = self.cached_entries.len();
        let shown = shown_orders(&scroll, row_height, total);
        let (head, mut head_tip) = footer_counts(view.kind, self.count_real, self.count_emu, shown);
        // Name the active origin filter alongside the filtered counts.
        let origin_label = match view.origin {
            OrderOrigin::All => None,
            OrderOrigin::Auto => Some(t!("orders.origin.auto")),
            OrderOrigin::Manual => Some(t!("orders.origin.manual")),
        };
        if let Some(origin) = origin_label {
            head_tip.push('\n');
            head_tip.push_str(&t!("orders.footer_origin_tip", origin = origin));
        }
        // The strategy mask narrows these counts the way the coin filter does; say so while it is
        // on, so a short footer has a visible reason.
        if !self.strategy_mask.is_empty() {
            head_tip.push('\n');
            head_tip.push_str(&t!(
                "orders.footer_mask_tip",
                mask = self.strategy_mask.as_str()
            ));
        }
        let footer_split = scope_marker::scope_footer(head, Some(&marker));
        let footer_tip = scope_marker::scope_footer_tooltip(&footer_split, Some(&marker));
        let footer = crate::panels::footer_row(cx)
            .child(
                footer_head(&footer_split.head, p, cx)
                    .child(footer_split.head)
                    // The id is what lets the head carry a tooltip at all — GPUI hangs one off an
                    // interactive element only. It changes nothing about the layout.
                    .id("orders-footer-head")
                    .tooltip(crate::panels::common::text_tooltip(SharedString::from(
                        head_tip,
                    ))),
            )
            .children(scope_marker::scope_footer_tail(
                "orders-footer-tail",
                footer_split.tail,
                footer_tip,
                design::t_body(cx),
                p.text_soft,
            ));

        v_flex()
            // Layout publishes the list bounds after render. Redraw only when the count
            // changes, including the first frame and a resize on a quiet account.
            .on_children_prepainted(move |_, window, _| {
                if shown_orders(&scroll, row_height, total) != shown {
                    window.request_animation_frame();
                }
            })
            .id("orders-panel")
            .size_full()
            .min_h(px(0.0))
            .overflow_hidden()
            .track_focus(&self.focus)
            .font_family(design::mono())
            .text_size(design::t_body(cx))
            // Facet skin: the body stays unfilled so the dock's own surface shows through, and
            // the rules between the bands fade toward the panel edges.
            .when(!design::is_facet(cx), |this| this.bg(rgb(p.table_body)))
            .child(controls)
            .child(design::panel_rule(
                cx,
                p,
                div().w_full().h(px(1.0)).flex_none().bg(rgb(p.border)),
            ))
            .child(table)
            .child(design::panel_rule(
                cx,
                p,
                div().w_full().h(px(1.0)).flex_none().bg(rgb(p.border)),
            ))
            .child(footer)
    }
}
