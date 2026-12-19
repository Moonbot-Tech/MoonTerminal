//! Page chrome of the Settings window: the header every page opens with (title, save-mode chip,
//! description, page actions) and the save bar under the page body.
//!
//! Page files build only their body and actions and hand them over as [`PageParts`]; `render.rs`
//! is the one place that composes the navigation, the header, the body and the bar.

use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    MoonButton, MoonButtonVariant, MoonPalette, MoonTag, MoonTagRadius, MoonTagVariant, MoonTheme,
    MoonTone, facet_glow, h_flex, rgba_from, v_flex,
};
use rust_i18n::t;

use super::{SaveMode, SettingsView, Tab};
use crate::design;

/// Click handler of a save-bar or header button.
pub(super) type OnClick = Rc<dyn Fn(&mut Window, &mut App)>;

/// Strength of the highlight ink in the fading rule under a page header, Facet skin only.
const FACET_PAGE_RULE: f32 = 0.09;

/// Opacity of the glow the dirty save bar's top rule casts, Facet skin only.
const FACET_DIRTY_GLOW_ALPHA: f32 = 0.45;

/// Blur radius of that glow, in design-reference pixels.
const FACET_DIRTY_GLOW_BLUR: f32 = 8.0;

/// What the header of one page shows.
pub(super) struct PageHeader {
    pub(super) tab: Tab,
    pub(super) mode: SaveMode,
    /// Replaces the page's stock description when the page knows something more specific.
    pub(super) desc_override: Option<String>,
    /// Buttons drawn at the right of the title.
    pub(super) actions: Vec<AnyElement>,
}

/// A station-applied page's bar: what is pending there and how to send or drop it.
pub(super) struct RemoteBar {
    /// Optional semantic emphasis; absent keeps the existing neutral bar.
    pub(super) tone: Option<MoonTone>,
    pub(super) msg: String,
    pub(super) dirty: bool,
    pub(super) apply: OnClick,
    pub(super) revert: Option<OnClick>,
    /// The apply button's caption, already localized; a counted send names its count.
    pub(super) label: String,
}

/// The bar under a page body.
pub(super) enum SaveBar {
    /// Draft page: names the dirty pages, offers revert and Save. `dirty` is the window's one
    /// unsaved-work verdict; it can hold with no page to name.
    Draft { dirty_pages: Vec<Tab>, dirty: bool },
    /// Everything on the page applies at once.
    Live,
    /// The page applies its edits on the station.
    Remote(RemoteBar),
    /// The page draws no bar.
    None,
}

/// Everything one page hands to `render.rs`.
pub(super) struct PageParts {
    pub(super) header: PageHeader,
    pub(super) body: AnyElement,
    pub(super) bar: SaveBar,
}

/// The chip's caption for a save mode.
fn mode_label(mode: SaveMode) -> String {
    match mode {
        SaveMode::Draft => t!("settings.mode.draft"),
        SaveMode::Live => t!("settings.mode.live"),
        SaveMode::Remote => t!("settings.mode.remote"),
    }
    .to_string()
}

/// Draw a page header.
///
/// Under the Facet skin the rule under the header fades toward both edges of the page.
/// Hotkey edits take effect before Save, so the notice must stay visible with all actions.
///
/// Args:
///     h: Title source, chip, description and actions.
///     narrow: Whether the window is below the navigation breakpoint; the actions then wrap under
///         the title instead of sharing its row.
///     cx: Application context for theme and scale.
///
/// Returns:
///     The header row.
pub(super) fn page_header(h: PageHeader, narrow: bool, cx: &App) -> AnyElement {
    let p = MoonPalette::active(cx);
    let tone = match h.mode {
        SaveMode::Draft => MoonTone::Info,
        SaveMode::Live => MoonTone::Positive,
        SaveMode::Remote => MoonTone::Warning,
    };
    // The mockup's `.mode` chip: a soft wash, 3px corners, a compact row and a leading dot.
    let chip = MoonTag::new()
        .tone(tone)
        .variant(MoonTagVariant::Soft)
        .radius(MoonTagRadius::Small)
        .compact(true)
        .mono(false)
        .child(
            div()
                .flex_none()
                .size(design::ui_px(cx, 6.0))
                .rounded_full()
                .bg(rgba_from(tone.color(p), 1.0)),
        )
        // A child, not `label()`: the mockup's chip is sentence case, `label()` upper-cases.
        .child(mode_label(h.mode));
    let desc = h.desc_override.unwrap_or_else(|| h.tab.desc());
    // Let the notice take its natural width. When the actions no longer fit beside it,
    // they move below it and the text can wrap across the entire header.
    let keep_notice = h.tab == Tab::Hotkeys;
    let title = v_flex()
        .min_w_0()
        .when(!keep_notice, |col| col.flex_1())
        .gap(design::ui_px(cx, 4.0))
        .child(
            h_flex()
                .min_w_0()
                .gap(design::ui_px(cx, 10.0))
                .items_center()
                .child(
                    div()
                        .debug_selector({
                            let id = h.tab.id();
                            move || format!("settings-page-title-{id}")
                        })
                        // Never truncated: a truncating text in this nested flex row collapses
                        // to a bare ellipsis, and page titles are short enough to always fit.
                        .flex_none()
                        .whitespace_nowrap()
                        .font_family(design::ui_font())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(design::ui_px(cx, 17.0))
                        .child(h.tab.title()),
                )
                .child(
                    div()
                        .debug_selector({
                            let id = h.tab.id();
                            move || format!("settings-page-mode-{id}")
                        })
                        .flex_none()
                        .child(chip),
                ),
        )
        .child(
            div()
                .debug_selector({
                    let id = h.tab.id();
                    move || format!("settings-page-desc-{id}")
                })
                .min_w_0()
                .when(!keep_notice, |el| el.truncate())
                .text_color(rgba_from(p.text_muted, 1.0))
                .child(desc),
        );
    let actions = (!h.actions.is_empty()).then(|| {
        h_flex()
            .flex_none()
            .flex_wrap()
            .when(keep_notice, |row| row.max_w_full())
            .gap(design::ui_px(cx, 8.0))
            .children(h.actions)
    });
    let row = if narrow {
        v_flex()
            .gap(design::ui_px(cx, 8.0))
            .child(title)
            .children(actions)
            .into_any_element()
    } else {
        // `w_full`: a content-sized row gives the `flex_1` title column no room, and its
        // truncating title collapses to a bare ellipsis.
        h_flex()
            .w_full()
            .when(keep_notice, |row| row.flex_wrap().justify_between())
            .gap(design::ui_px(cx, 12.0))
            .items_start()
            .child(title)
            .children(actions)
            .into_any_element()
    };
    div()
        .id(SharedString::from(format!(
            "settings-page-head-{}",
            h.tab.id()
        )))
        .w_full()
        .flex_none()
        .px(design::ui_px(cx, super::render::BODY_PAD))
        .pt(design::ui_px(cx, 14.0))
        .pb(design::ui_px(cx, 10.0))
        .border_b_1()
        .border_color(rgba_from(p.border, 1.0))
        // Facet skin: the rule under the page header fades toward the edges of the page.
        .when(design::is_facet(cx), |el| {
            design::facet_bottom_rule(el, design::facet_ink(p, FACET_PAGE_RULE))
        })
        .child(row)
        .into_any_element()
}

/// The dirty bar's sentence naming how many pages hold unsaved edits, and which.
///
/// Args:
///     pages: Dirty pages in navigation order.
///
/// Returns:
///     The localized sentence, in the plural form `pages.len()` takes.
pub(super) fn dirty_text(pages: &[Tab]) -> String {
    let names = pages
        .iter()
        .map(|t| t.title())
        .collect::<Vec<_>>()
        .join(", ");
    let n = pages.len();
    let key = super::telegram::plural_key("settings.savebar.dirty", n as u64);
    t!(&key, n = n, pages = names).to_string()
}

/// Draw the bar under a page body.
///
/// Under the Flat skin a dirty bar is washed blue and a clean one takes the chrome fill. Under
/// the Facet skin the bar paints no fill and its top edge is a fading rule, which turns blue and
/// glows while the bar is dirty. The sentence and its colour are the same under either skin.
///
/// Args:
///     bar: Which bar the page asked for.
///     status: The last Save, paste or import outcome as `(text, is_error)`; it replaces the
///         bar's own sentence while it is shown.
///     on_save: Save handler of a draft bar.
///     on_revert: Revert handler of a draft bar.
///     cx: Application context for theme and scale.
///
/// Returns:
///     The bar, or `None` for [`SaveBar::None`].
pub(super) fn save_bar(
    bar: SaveBar,
    status: Option<(String, bool)>,
    on_save: OnClick,
    on_revert: OnClick,
    cx: &App,
) -> Option<AnyElement> {
    let p = MoonPalette::active(cx);
    let facet = design::is_facet(cx);
    let status = if matches!(&bar, SaveBar::Remote(_)) {
        None
    } else {
        status
    };
    let remote_tone = match &bar {
        SaveBar::Remote(remote) => remote.tone,
        _ => None,
    };
    let (msg, dirty, buttons): (String, bool, Vec<AnyElement>) = match bar {
        SaveBar::None => return None,
        SaveBar::Live => (t!("settings.savebar.live").to_string(), false, Vec::new()),
        SaveBar::Draft {
            dirty_pages,
            dirty: true,
        } => (
            if dirty_pages.is_empty() {
                t!("settings.savebar.dirty_other").to_string()
            } else {
                dirty_text(&dirty_pages)
            },
            true,
            vec![
                MoonButton::new("settings-revert")
                    .ghost()
                    .label(t!("settings.savebar.revert").to_string())
                    .on_click(move |_, window, cx| on_revert(window, cx))
                    .render()
                    .into_any_element(),
                MoonButton::new("save")
                    .variant(MoonButtonVariant::Blue)
                    .label(t!("settings.savebar.save").to_string())
                    .on_click(move |_, window, cx| on_save(window, cx))
                    .render()
                    .into_any_element(),
            ],
        ),
        SaveBar::Draft { .. } => (
            t!("settings.savebar.clean").to_string(),
            false,
            vec![
                // Disabled while nothing differs from disk: the approved design shows a clean
                // window by a Save that cannot be pressed, beside a line saying so.
                MoonButton::new("save")
                    .variant(MoonButtonVariant::Neutral)
                    .disabled(true)
                    .label(t!("settings.savebar.save").to_string())
                    .render()
                    .into_any_element(),
            ],
        ),
        SaveBar::Remote(remote) => {
            let mut buttons = Vec::new();
            if let Some(revert) = remote.revert {
                buttons.push(
                    MoonButton::new("settings-remote-revert")
                        .ghost()
                        .disabled(!remote.dirty)
                        .label(t!("settings.savebar.revert").to_string())
                        .on_click(move |_, window, cx| revert(window, cx))
                        .render()
                        .into_any_element(),
                );
            }
            let apply = remote.apply;
            buttons.push(
                div()
                    .debug_selector(|| "settings-remote-apply".into())
                    .child(
                        MoonButton::new("settings-remote-apply")
                            .variant(MoonButtonVariant::Blue)
                            .disabled(!remote.dirty)
                            .label(remote.label.clone())
                            .on_click(move |_, window, cx| apply(window, cx))
                            .render(),
                    )
                    .into_any_element(),
            );
            (remote.msg, remote.dirty, buttons)
        }
    };
    let (text, color) = match status {
        Some((text, true)) => (text, p.red),
        Some((text, false)) => (text, p.green),
        None => (
            msg,
            match remote_tone {
                Some(MoonTone::Warning) => p.amber,
                Some(MoonTone::Danger) => p.red,
                _ => {
                    if dirty {
                        p.text
                    } else {
                        p.text_muted
                    }
                }
            },
        ),
    };
    Some(
        h_flex()
            .id("settings-save-bar")
            .w_full()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(design::ui_px(cx, 10.0))
            .px(design::ui_px(cx, super::render::BODY_PAD))
            .py(design::ui_px(cx, 8.0))
            .border_t_1()
            .when(!facet && dirty, |el| {
                el.bg(rgba_from(p.blue, 0.12))
                    .border_color(rgba_from(p.blue, 1.0))
            })
            .when(!facet && !dirty, |el| {
                el.bg(rgba_from(p.shell_high, 1.0))
                    .border_color(rgba_from(p.border, 1.0))
            })
            // Facet skin: the bar paints no fill, so the window backdrop runs under it, and its
            // top edge is a fading rule. A dirty bar says so with that rule alone: it turns blue
            // and glows, where the Flat skin washes the whole bar.
            .when(facet, |el| {
                if dirty {
                    design::facet_top_rule_lit(
                        el,
                        rgba_from(p.blue, 1.0),
                        facet_glow(
                            p.blue,
                            FACET_DIRTY_GLOW_ALPHA,
                            FACET_DIRTY_GLOW_BLUR,
                            &MoonTheme::active_tokens(cx),
                        ),
                    )
                } else {
                    design::facet_top_rule(el, design::facet_ink(p, design::FACET_CHROME_RULE))
                }
            })
            .child(
                div()
                    .debug_selector(|| "settings-save-bar-text".into())
                    .flex_1()
                    .min_w(design::ui_px(cx, 200.0))
                    .text_color(rgba_from(color, 1.0))
                    .child(
                        div()
                            .min_w_0()
                            .debug_selector(move || {
                                if remote_tone == Some(MoonTone::Warning) {
                                    "server-tape-widen-warning".into()
                                } else {
                                    "settings-save-bar-message".into()
                                }
                            })
                            .child(text),
                    ),
            )
            .children(buttons)
            .into_any_element(),
    )
}

/// Whether a window holds unsaved work of any kind.
///
/// Args:
///     draft_dirty: The draft differs from the saved config, in any field.
///     pages_dirty: Some page names edits (config fields or a password change).
///     station_pending: The station's draft was edited and not applied.
///
/// Returns:
///     `true` when Save has work or closing must ask.
pub(super) fn has_unsaved(draft_dirty: bool, pages_dirty: bool, station_pending: bool) -> bool {
    draft_dirty || pages_dirty || station_pending
}

/// Whether the draft save bar is dirty: only what Save writes. A station draft is applied by its
/// own pages' buttons, so `station_pending` never makes the bar dirty (it still makes closing ask,
/// see [`has_unsaved`]).
///
/// Args:
///     draft_dirty: The draft differs from the saved config, in any field.
///     pages_dirty: Some page names edits (config fields or a password change).
///     station_pending: The station's draft was edited and not applied.
///
/// Returns:
///     `true` when Save has work.
pub(super) fn bar_dirty(draft_dirty: bool, pages_dirty: bool, station_pending: bool) -> bool {
    let _ = station_pending;
    draft_dirty || pages_dirty
}

impl SettingsView {
    /// Assemble a page from its body and header actions, with the save mode and bar its tab
    /// takes.
    ///
    /// Args:
    ///     tab: The page.
    ///     body: The page body.
    ///     actions: Header buttons.
    ///     cx: Settings context used to read the station and security state.
    ///
    /// Returns:
    ///     The parts `render.rs` composes.
    pub(super) fn page_parts(
        &self,
        tab: Tab,
        body: AnyElement,
        actions: Vec<AnyElement>,
        cx: &App,
    ) -> PageParts {
        let mode = tab.save_mode(self.bot_on_station(cx));
        let bar = match mode {
            SaveMode::Draft => SaveBar::Draft {
                dirty_pages: self.dirty_page_set(cx).iter().collect(),
                dirty: self.config_unsaved(cx),
            },
            SaveMode::Live => SaveBar::Live,
            // Station pages wire their own apply bar in phase 4.
            SaveMode::Remote => SaveBar::None,
        };
        PageParts {
            header: PageHeader {
                tab,
                mode,
                desc_override: None,
                actions,
            },
            body,
            bar,
        }
    }

    /// Pages with unsaved edits: the config memo plus Security while a password change is
    /// typed (Save applies it before writing the config) or accepted but not yet written.
    pub(super) fn dirty_page_set(&self, cx: &App) -> super::TabSet {
        let mut pages = self.dirty_pages;
        if self.security.has_unsaved(cx) {
            pages.insert(Tab::Security);
        }
        pages
    }

    /// What Save writes: a draft that differs from disk, a page with edits, or a password change.
    /// The save bar and Save read this one; a station draft is applied by its own pages' buttons,
    /// so it never makes the bar dirty.
    pub(super) fn config_unsaved(&self, cx: &App) -> bool {
        bar_dirty(
            self.draft_dirty,
            self.dirty_page_set(cx).len() > 0,
            self.station_draft_pending(),
        )
    }

    /// Every kind of unsaved work, read by the close request and the navigation dots: what Save
    /// writes plus a station draft not yet applied.
    pub(super) fn has_unsaved(&self, cx: &App) -> bool {
        has_unsaved(
            self.draft_dirty,
            self.dirty_page_set(cx).len() > 0,
            self.station_draft_pending(),
        )
    }

    /// Pages the navigation marks: the dirty pages plus the station's bot pages while its draft
    /// waits to be applied.
    pub(super) fn nav_dirty_pages(&self, cx: &App) -> super::TabSet {
        let mut pages = self.dirty_page_set(cx);
        if self.station_draft_pending() {
            pages.insert(Tab::TgBot);
            pages.insert(Tab::TgMessages);
        }
        pages
    }

    /// Copy and Paste header buttons of a page with a portable file.
    pub(super) fn share_actions(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        vec![
            MoonButton::new("share-copy")
                .variant(MoonButtonVariant::Neutral)
                .label(t!("settings.copy").to_string())
                .on_click(cx.listener(|this, _, _, cx| this.copy_tab(cx)))
                .render()
                .into_any_element(),
            MoonButton::new("share-paste")
                .variant(MoonButtonVariant::Neutral)
                .label(t!("settings.paste").to_string())
                .on_click(cx.listener(|this, _, window, cx| this.paste_tab(window, cx)))
                .render()
                .into_any_element(),
        ]
    }
}

#[cfg(test)]
mod tests;
