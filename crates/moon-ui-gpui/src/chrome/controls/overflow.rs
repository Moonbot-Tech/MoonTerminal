//! The parent menu must keep its trigger mounted for the whole press inside a child popover.

use gpui::*;
use moon_ui::{
    MoonButton, MoonButtonIconSlot, MoonButtonVariant, MoonContextMenuWindowExt as _, MoonMenuItem,
    MoonPalette, MoonPopover, MoonPopoverPlacement, MoonSize, v_flex,
};
use rust_i18n::t;

use super::Drawn;
use crate::{design, shell::Shell};

/// Use the normal button surface and foreground in every row, including draft previews.
fn more_face(id: &'static str, p: MoonPalette) -> MoonButton {
    MoonButton::new(id)
        .variant(MoonButtonVariant::Panel)
        .leading_icon(MoonButtonIconSlot::new("icons/ellipsis.svg").color(p.text))
        .tooltip(t!("toolbar.more_launchers").to_string())
}

/// Header and trading rows reserve a square at the normal control height.
pub(crate) fn more_button(id: &'static str, p: MoonPalette, cx: &App) -> MoonButton {
    more_face(id, p).width(design::glyph_btn_w(cx))
}

/// An inherited toolbar has only launcher actions in More. Preserve its Root-managed
/// context menu, pointer anchor and original 120–280 design-pixel range.
pub(crate) fn launcher_menu(
    items: impl Fn() -> Vec<MoonMenuItem> + 'static,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    more_button("toolbar-overflow", p, cx)
        .on_click(move |_, window, cx| {
            window.open_fitted_moon_context_menu(
                cx,
                "toolbar-overflow-menu",
                window.mouse_position(),
                items(),
                120.,
                280.,
            );
        })
        .render()
        .into_any_element()
}

/// The row decides the packing. Keep the actual list of mounted placement keys so an
/// unrelated popup or another copy in a different host cannot block dismissal.
pub(crate) fn overflow(
    key: impl Into<SharedString>,
    button: impl IntoElement,
    body: Stateful<Div>,
    width: Option<f32>,
    keys: Vec<SharedString>,
) -> AnyElement {
    Overflow {
        key: key.into(),
        button: button.into_any_element(),
        body,
        width,
        keys,
    }
    .into_any_element()
}

/// Defer the owner lookup until the row has finished borrowing its shell.
#[derive(IntoElement)]
struct Overflow {
    key: SharedString,
    button: AnyElement,
    body: Stateful<Div>,
    width: Option<f32>,
    keys: Vec<SharedString>,
}

impl RenderOnce for Overflow {
    /// MoonUI focuses the popover itself on open. Only descendants of its body count
    /// as a nested editor. Restore outside dismissal when that editor releases focus.
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = SharedString::from(format!("{}-content-focus", self.key));
        let host = window.current_view();
        let scope = window.use_keyed_state(id, cx, |window, cx| {
            let focus = cx.focus_handle();
            // A cached panel will otherwise replay the old dismissal rule after a child
            // acquires or returns focus. Track both transitions for the lifetime of More.
            let enter = window.on_focus_in(&focus, cx, move |_, cx| cx.notify(host));
            let leave = window.on_focus_out(&focus, cx, move |_, _, cx| cx.notify(host));
            (focus, enter, leave)
        });
        let (focus, _, _) = scope.read(cx);
        let focused = focus.contains_focused(window, cx);
        let owner = window
            .root::<moon_ui::Root>()
            .flatten()
            .and_then(|root| root.read(cx).view().clone().downcast::<Shell>().ok());
        let (nested, sell) = owner.as_ref().map_or((focused, None), |shell| {
            shell
                .read(cx)
                .overflow_editors(&self.keys, focused, window, cx)
        });
        let owner = owner.as_ref().map(Entity::downgrade);
        let menu = MoonPopover::new(self.key)
            .placement(MoonPopoverPlacement::BottomEnd)
            .close_on_content_click(false)
            .overlay_closable(!nested)
            .on_open_change(move |open, window, cx| {
                if !open && let (Some(shell), Some(mount)) = (&owner, sell) {
                    let _ = shell.update(cx, |s, cx| s.finish_sell_edit(Some((mount, window)), cx));
                }
            })
            .trigger(self.button)
            .content(self.body.track_focus(focus));
        match self.width {
            Some(width) => menu.content_width(width),
            None => menu.fit_content(),
        }
    }
}

impl Drawn {
    /// Reserve room for the trigger, popup chrome and window edges at the current zoom.
    pub(crate) fn overflow_height(height: Pixels, cx: &App) -> Pixels {
        (height - design::ui_px(cx, 72.)).max(design::action_control_h_px(cx))
    }

    /// Keep a folded placement interactive, including inputs and controls with their own popovers.
    /// Chart and Detects strips both use a vertical list with one live control per slot.
    pub(crate) fn overflow(
        key: SharedString,
        faces: Vec<Self>,
        height: Pixels,
        cx: &App,
    ) -> AnyElement {
        let mut width = design::micro_control_h_value(cx);
        let mut list = v_flex()
            .id("placed-controls")
            .debug_selector(|| "placed-controls".into())
            .items_start()
            .gap(design::ui_px(cx, design::CHROME_GAP))
            .max_h(Self::overflow_height(height, cx))
            .overflow_y_scroll();
        let mut keys = Vec::with_capacity(faces.len());
        for (index, face) in faces.into_iter().enumerate() {
            keys.push(face.anchor.key.clone());
            let folded = !face.folded.is_empty();
            width = width.max(face.folded.first().map_or(face.width, |f| f.0));
            list = list.child(
                div()
                    .debug_selector(|| format!("overflow-slot-{index}"))
                    .flex_none()
                    .children(face.mount(folded)),
            );
        }
        overflow(
            key,
            Self::more_trigger("row-more", MoonPalette::active(cx)),
            list.w(px(width.ceil())),
            None,
            keys,
        )
    }

    /// Compact rows keep their own button size and share the full-height trigger's face.
    pub(crate) fn more_trigger(id: &'static str, p: MoonPalette) -> MoonButton {
        more_face(id, p).size(MoonSize::Xs)
    }
}
