//! The public exchange API key a core trades with: the whole key and a copy button, or one line on
//! why there is none to show.
//!
//! One control for both places that show it — the expert settings' Login page and the API-keys page
//! of the command window — so neither can word "this core has no key" and "this build does not say"
//! alike. The key is public, not a secret; the write boxes beside it are never filled from here.

use gpui::*;
use moon_core::session::store::{CoreData, ExchangeKey};
use moon_ui::{
    MoonButton, MoonButtonVariant, MoonNotification, MoonPalette, MoonWindowExt as _, h_flex,
    rgba_from,
};
use rust_i18n::t;

use crate::design;

/// What to show for one core, taken out of the store for a view to keep. No `Debug`: the store's
/// own type masks the key, and this one must not undo that.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) enum CoreKey {
    /// Not connected, or not identified yet.
    #[default]
    Unread,
    /// This build of the core does not report its key.
    NotReported,
    /// The core has no exchange key.
    NotSet,
    Set(SharedString),
}

impl CoreKey {
    /// What `core` reports on its present connection.
    pub(crate) fn of(core: Option<&CoreData>) -> Self {
        match core.map_or(ExchangeKey::Unread, CoreData::exchange_key) {
            ExchangeKey::Unread => Self::Unread,
            ExchangeKey::NotReported => Self::NotReported,
            ExchangeKey::NotSet => Self::NotSet,
            ExchangeKey::Set(key) => Self::Set(key.expose().to_owned().into()),
        }
    }
}

/// Draw `key`. A long one wraps instead of being cut: two keys of one account may differ only at
/// the end.
///
/// Args:
///     id: Element id of the block; the copy button derives its own from it.
///     key: What the core reported.
///     cx: Application context for the palette and scaled sizes.
pub(crate) fn exchange_key(id: &'static str, key: &CoreKey, cx: &App) -> AnyElement {
    let p = MoonPalette::active(cx);
    let frame = div()
        .debug_selector(move || id.to_owned())
        .flex_1()
        .min_w_0()
        .px(design::ui_px(cx, 8.0))
        .py(design::ui_px(cx, 5.0))
        .rounded(design::ui_px(cx, 4.0))
        .border_1()
        .border_color(rgba_from(p.border, 1.0))
        .bg(rgba_from(p.panel, 1.0))
        .text_size(design::t_body(cx));
    let missing = match key {
        CoreKey::Set(key) => {
            let copied = key.clone();
            return h_flex()
                .w_full()
                .items_center()
                .gap(design::ui_px(cx, 8.0))
                .child(
                    frame
                        .font_family(design::mono())
                        .text_color(rgba_from(p.text, 1.0))
                        .child(key.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .debug_selector(move || format!("{id}-copy"))
                        .child(
                            MoonButton::new(SharedString::from(format!("{id}-copy")))
                                .label(t!("core_cmds.common.copy").to_string())
                                .variant(MoonButtonVariant::Neutral)
                                .mono(false)
                                .on_click(move |_, window, app| {
                                    app.write_to_clipboard(ClipboardItem::new_string(
                                        copied.to_string(),
                                    ));
                                    window.push_notification(
                                        MoonNotification::success(
                                            t!("core_cmds.keys.copied").to_string(),
                                        ),
                                        app,
                                    );
                                })
                                .render(),
                        ),
                )
                .into_any_element();
        }
        CoreKey::Unread => t!("core_cmds.keys.unread"),
        CoreKey::NotReported => t!("core_cmds.keys.not_reported"),
        CoreKey::NotSet => t!("core_cmds.keys.not_set"),
    };
    frame
        .w_full()
        .text_color(rgba_from(p.text_muted, 1.0))
        .child(missing.to_string())
        .into_any_element()
}

#[cfg(test)]
mod tests;
