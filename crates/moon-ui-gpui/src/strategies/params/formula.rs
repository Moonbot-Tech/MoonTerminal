//! Strategies parameter formula implementation.

use super::*;

impl StrategiesView {
    pub(super) fn formula_helper(
        &self,
        keys: Vec<Key>,
        field: String,
        cx: &Context<Self>,
    ) -> AnyElement {
        let keys = Rc::new(keys);
        let p = MoonPalette::active(cx);
        // Facet skin: a snippet is a raised chip, and the helper a rail on the window backdrop
        // whose left edge is a rule that fades toward both ends.
        let facet = design::is_facet(cx);
        let snippets = formula_snippets();
        let mut list = v_flex().w_full().gap_1();
        for (label, detail, insert) in snippets {
            let field = field.clone();
            let keys = keys.clone();
            list = list.child(
                v_flex()
                    .id(SharedString::from(format!("helper-{label}")))
                    .w_full()
                    .rounded(design::r_button(cx))
                    .border_1()
                    .border_color(moon(p.border))
                    .bg(moon(p.panel))
                    .when(facet, |this| {
                        design::facet_surface(this, moon_ui::MoonFacetKind::Raised, cx)
                    })
                    .px(design::ui_px(cx, 8.0))
                    .py(design::ui_px(cx, 6.0))
                    .cursor_pointer()
                    .hover(move |s| s.border_color(moon_alpha(p.amber, 0.72)))
                    .child(
                        div()
                            .font_family(design::mono())
                            .text_size(design::t_body(cx))
                            .text_color(moon(p.text))
                            .child(label),
                    )
                    .child(
                        div()
                            .font_family(design::mono())
                            .text_size(design::t_body(cx))
                            .text_color(moon(p.text_muted))
                            .child(detail),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.append_formula_snippet(&keys, &field, insert, cx);
                    })),
            );
        }
        v_flex()
            .w(design::font_w_px(cx, 280.0))
            .h_full()
            .flex_none()
            .gap(design::ui_px(cx, 10.0))
            .px(design::ui_px(cx, 16.0))
            .py(design::ui_px(cx, 14.0))
            .when(!facet, |this| this.bg(moon(p.shell_high)))
            .border_l_1()
            .border_color(moon(p.border))
            .when(facet, |this| {
                design::facet_left_rule(this, design::facet_ink(p, design::FACET_CHROME_RULE))
            })
            .child(
                div()
                    .text_size(design::t_body(cx))
                    .text_color(moon(p.text_muted))
                    .child(format!("{field} · formula helper")),
            )
            .child(list)
            .into_any_element()
    }
}
