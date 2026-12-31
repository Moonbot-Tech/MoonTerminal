//! Shared UI helpers: adaptive number formatting, mutually exclusive dropdown items, a data table
//! host, the settings-popup frame with its gear trigger and close button, repaint gating, and the
//! detached-window toolbar action. Panel-specific behavior stays in its owning module.
//!
//! "Panel" is where these grew, not where they are limited to: the settings-popup pieces are used
//! by the chart tab strip and the Profit Monitor too, because a popup should look the same wherever
//! it opens.

pub(crate) mod table_scope;
pub(crate) mod whole_rows;

use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    DockArea, MoonBackgroundPolicy, MoonBadge, MoonBadgeVariant, MoonButton, MoonButtonIconSlot,
    MoonButtonVariant, MoonGroupBox, MoonMenuItem, MoonPalette, MoonSize, MoonTooltip,
};

use crate::Backend;
use crate::design;
use crate::window::detached::DetachedSpec;

/// Formats a quantity or price with the shared adaptive number formatter.
pub(crate) fn num(v: f64) -> String {
    moon_core::util::fmt::adaptive(v)
}

/// Full-scale value (ms) for a latency line drawn into a 0..100 % plot, shared by the Core Status
/// chart and the warning-badge card so both scale the ping axis identically.
///
/// Rounds the series maximum UP to a tidy 50 ms step, with ~15 % headroom so a line sitting at its
/// own maximum stays visibly below the ceiling instead of hugging (or clipping past) the top edge.
/// Floors at 50 ms, so it is never zero (no divide-by-zero / NaN when mapping into the plot).
pub(crate) fn ms_axis_scale(max_ms: u16) -> f32 {
    (f32::from(max_ms) * 1.15 / 50.0).ceil().max(1.0) * 50.0
}

/// Human duration of a warning episode, shared by the Core Status list and the chart badge's card
/// so the same episode never reads differently in the two places that show it.
///
/// Steps through seconds, minutes, hours and days: an episode can be a five-second CPU spike or an
/// expiring API key that has been warning for weeks, and a minute-only format renders the latter as
/// a five-digit number.
///
/// Args:
///     start_ms: Unix ms the warning opened.
///     end_ms: Unix ms it cleared, or `None` while it is still active.
///
/// Returns:
///     Localized elapsed text, or the "ongoing" word for an open episode.
pub(crate) fn warn_duration_text(start_ms: i64, end_ms: Option<i64>) -> String {
    let Some(end) = end_ms else {
        return rust_i18n::t!("core_status.warn_ongoing").to_string();
    };
    let secs = (end - start_ms).max(0) / 1000;
    if secs < 60 {
        rust_i18n::t!("core_status.ago_s", n = secs).to_string()
    } else if secs < 3_600 {
        rust_i18n::t!("core_status.ago_m", n = secs / 60).to_string()
    } else if secs < 86_400 {
        rust_i18n::t!("core_status.ago_h", n = secs / 3_600).to_string()
    } else {
        rust_i18n::t!("core_status.ago_d", n = secs / 86_400).to_string()
    }
}

/// Localized word for one trade-direction filter value, shared by every panel that offers the
/// filter (the Report scope field, the Analytics toolbar) so the three read identically.
pub(crate) fn side_label(side: moon_core::db::SideFilter) -> String {
    match side {
        moon_core::db::SideFilter::All => rust_i18n::t!("report.filter.all").to_string(),
        moon_core::db::SideFilter::Long => rust_i18n::t!("report.side.long").to_string(),
        moon_core::db::SideFilter::Short => rust_i18n::t!("report.side.short").to_string(),
    }
}

// ---- goal D: report table ----

/// Full word for a trade's long/short side, shared by every table cell that draws the
/// [`side_badge`] so the word painted and the word measured for column width are the same call.
///
/// `LONG` / `SHORT` are on the deliberately-untranslated list (`locales/README.md`), so the badge
/// reads the same in every locale; the localized word lives in the badge's tooltip instead, via
/// [`side_label`]. Full words rather than `L`/`S` by the owner's decision: the single letter did
/// not read at a glance.
pub(crate) fn side_word(is_short: bool) -> &'static str {
    if is_short { "SHORT" } else { "LONG" }
}

/// Builder for the long/short side badge, shared by the Report table and the Analytics top-trades
/// list so the two can never draw the direction in different colors.
///
/// Returns the BUILDER rather than a rendered element: each call site renders it as a plain child
/// so its `RenderOnce` impl reads the window's active theme tokens (font scale included), instead
/// of `render_with_palette`'s frozen defaults.
///
/// Args:
///     is_short: Trade direction.
///     p: Active palette.
///
/// Returns:
///     Unrendered `MoonBadge`, colored red for short / green for long — the same colors the Report
///     table's `isshort` cell has always used.
pub(crate) fn side_badge(is_short: bool, p: MoonPalette) -> MoonBadge {
    tag_badge(side_word(is_short), if is_short { p.red } else { p.green })
}

/// Builder for a short all-caps tag painted in one semantic colour: a soft fill of that colour
/// under text in the same colour.
///
/// The shape [`side_badge`] introduced, with the direction knowledge taken out, so any surface that
/// needs "one word standing for a state" draws the same pill instead of inventing another. The Log
/// panel's severity and category tags are the second caller; a third must reuse this rather than
/// spell the density-sized `Soft` badge again, or the two drift apart the moment either is retuned.
///
/// Returns the BUILDER rather than a rendered element for [`side_badge`]'s reason: rendered as a
/// plain child, its `RenderOnce` impl reads the window's live theme tokens — font scale included —
/// while `render_with_palette` would freeze the defaults.
///
/// Args:
///     text: Tag word, already in the casing it should read in.
///     color: Semantic colour, used for both the fill and the text.
///
/// Returns:
///     Unrendered `MoonBadge`.
pub(crate) fn tag_badge(text: impl Into<SharedString>, color: u32) -> MoonBadge {
    MoonBadge::new(text)
        .variant(MoonBadgeVariant::Soft)
        .bg_color(color)
        .text_color(color)
}

/// Highest count a tab badge prints before it becomes `99+`.
///
/// Named once so every dock badge clamps at the same figure. A count clamped on one tab and left
/// raw on another is how a tab gets stretched by a fleet-sized figure.
pub(crate) const COUNT_BADGE_MAX: usize = 99;

/// The house count badge for a dock tab, tinted by one palette token.
///
/// Shared rather than re-inlined per panel, on the reasoning `theme_contract/report.rs` already
/// applies to [`side_badge`] — that two copies of a badge drift apart. That test constrains only
/// the two files it names; nothing yet guards THIS helper, so the argument for using it is the
/// argument itself rather than a failing build.
///
/// Args:
///     n: The count; clamped by the component itself so a large one cannot stretch the tab.
///     color: Palette token tinting both fill and text — pass it through `design::danger_color`
///         where the meaning is a fault, so a light theme gets its readable red.
///
/// Returns:
///     The rendered badge.
pub(crate) fn count_badge(n: usize, color: u32) -> impl IntoElement {
    MoonBadge::new("")
        .count_max(n, COUNT_BADGE_MAX)
        .variant(MoonBadgeVariant::Soft)
        .bg_color(color)
        .text_color(color)
        .mono(true)
        .render()
}

/// Floor of a sound picker's closed trigger, in design units.
pub(crate) const SOUND_TRIGGER_MIN_W: f32 = 94.0;
/// Cap of a sound picker's closed trigger, in design units: wider than every built-in name, so
/// only a user's own long file name is ellipsized — and the tooltip then carries it whole.
pub(crate) const SOUND_TRIGGER_MAX_W: f32 = 180.0;

/// A sound picker's closed trigger: grows to the chosen sound's name, caret included.
///
/// Every sound picker in the application is built from this, so the core-settings, warning,
/// expert and figure pickers cannot drift apart again. The caller adds its variant and items.
///
/// Args:
///     id: Stable element identity.
///     label: The chosen sound's name as the menu lists it.
///     min_w: Design-unit floor for this surface's column.
///     cx: Application context used for the density tier.
///
/// Returns:
///     The dropdown, without items.
pub(crate) fn sound_dropdown(
    id: impl Into<SharedString>,
    label: String,
    min_w: f32,
    cx: &App,
) -> moon_ui::MoonDropdown {
    moon_ui::MoonDropdown::new(id)
        .trigger_tooltip(label.clone())
        .label(label)
        .trigger_caret(true)
        .trigger_size(moon_ui::MoonButtonSize::density(cx))
        .fit_trigger_width(min_w, SOUND_TRIGGER_MAX_W.max(min_w))
        .fit_menu_width(128.0, 560.0)
}

/// The square ▶ that plays whatever a sound picker currently holds.
///
/// Shared rather than redrawn per surface: it appeared beside the core-warning sound picker first,
/// and the price-approach alerts in the core-settings popup need the same control down to its
/// disabled state — a picker holding nothing, or an ordinal this build cannot name, has nothing to
/// play and says so by going dim rather than by silently doing nothing when clicked.
///
/// Under the Facet skin the live button takes MoonUI's raised surface.
///
/// Args:
///     id: Stable element identity.
///     sound: Sound stem to play, or `None` to render the button inert. A name the catalog does
///         not hold renders inert too — a preview must play the chosen file or nothing, never the
///         fallback that the live paths would substitute.
///     side: Side of the square — pass the row's control height, so the button can neither outgrow
///         the row it sits in nor leave a gap under it.
///     p: Active palette.
///     cx: Application context used for font-scaled geometry.
///
/// Returns:
///     The preview button.
pub(crate) fn sound_preview_button(
    id: SharedString,
    sound: Option<String>,
    side: Pixels,
    p: MoonPalette,
    cx: &App,
) -> impl IntoElement {
    let sound = sound.filter(|name| crate::media::sound::is_playable(name));
    let enabled = sound.is_some();
    div()
        .id(id)
        .size(side)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(design::ui_px(cx, 5.0))
        .border_1()
        .border_color(rgb(p.border))
        // Facet skin: a live button stands off its surface the way MoonUI's own buttons do; an
        // inert one stays the flat outline, as theirs do.
        .when(enabled && design::is_facet(cx), |el| {
            design::facet_surface(el, moon_ui::MoonFacetKind::Raised, cx)
        })
        .text_size(design::t_caption(cx))
        .text_color(rgb(if enabled { p.text_soft } else { p.text_dim }))
        .when(enabled, |el| {
            el.cursor_pointer()
                .hover(|s| s.border_color(rgb(p.accent)).text_color(rgb(p.accent)))
                .on_click(move |_, _, _| {
                    if let Some(name) = &sound {
                        crate::media::sound::play(name);
                    }
                })
        })
        .child("▶")
}

/// Selection decoration for a mutually exclusive menu item. `Check` applies the menu item's checked
/// state, while `Highlight` applies its selected state; callers choose the style explicitly.
#[derive(Clone, Copy)]
pub(crate) enum RadioMark {
    Check,
    Highlight,
}

/// Builds mutually exclusive `MoonDropdown` items from `(value, key, label)` options. The item whose
/// copied value equals `current` receives the requested selection mark, and clicking an item invokes
/// `on_select(app, value)`. Returns the menu items in input order.
pub(crate) fn radio_items<T, F>(
    options: impl IntoIterator<Item = (T, SharedString, SharedString)>,
    current: T,
    mark: RadioMark,
    on_select: F,
) -> Vec<MoonMenuItem>
where
    T: Copy + PartialEq + 'static,
    F: Fn(&mut App, T) + Clone + 'static,
{
    options
        .into_iter()
        .map(|(value, key, label)| {
            let on_select = on_select.clone();
            let sel = value == current;
            let item = MoonMenuItem::with_key(key, label);
            let item = match mark {
                RadioMark::Check => item.checked(sel),
                RadioMark::Highlight => item.selected(sel),
            };
            item.on_click(move |_, _, app| on_select(app, value))
        })
        .collect()
}

/// The rows of a sound picker over the catalog's stems, with the stored name appended when no file
/// answers to it.
///
/// The catalog can change under a stored setting — the user deleted a file, or the name came from
/// a strategy on a core whose `sounds.zip` is longer than ours. Listing only what exists would
/// leave such a picker showing nothing selected and the next click silently overwriting a name the
/// user never meant to give up; listing the stored name, marked, shows what is stored and what is
/// wrong with it. `radio_items` needs a `Copy` value, so rows are addressed by index into `stems`.
pub(crate) struct SoundChoices {
    /// Stem per row, catalog order; the marked missing name, if any, is last.
    pub stems: Vec<String>,
    /// Display label per row: the file's own spelling, or the stored name with the missing mark.
    pub labels: Vec<SharedString>,
    /// The row holding `current`, or `None` when `current` was empty.
    pub selected: Option<usize>,
}

impl SoundChoices {
    /// Rows for `current`, matched by the shared path-independent key while preserving missing names.
    pub(crate) fn for_current(current: &str) -> Self {
        let current = current.trim();
        let mut stems = crate::media::sound::stems();
        let mut labels: Vec<SharedString> = stems
            .iter()
            .map(|stem| {
                SharedString::from(
                    crate::media::sound::label_of(stem).unwrap_or_else(|| stem.clone()),
                )
            })
            .collect();
        let current_stem = moon_core::util::sound::sound_stem(current);
        let mut selected = stems
            .iter()
            .position(|stem| !current_stem.is_empty() && *stem == current_stem);
        if selected.is_none() && !current.is_empty() {
            stems.push(current.to_string());
            labels.push(SharedString::from(format!(
                "{current} ({})",
                rust_i18n::t!("sounds.missing_mark")
            )));
            selected = Some(stems.len() - 1);
        }
        Self {
            stems,
            labels,
            selected,
        }
    }

    /// `(index, key, label)` rows for [`radio_items`], keyed under `prefix`.
    pub(crate) fn rows(&self, prefix: &str) -> Vec<(usize, SharedString, SharedString)> {
        self.stems
            .iter()
            .zip(&self.labels)
            .enumerate()
            .map(|(i, (stem, label))| {
                (
                    i,
                    SharedString::from(format!("{prefix}-{stem}")),
                    label.clone(),
                )
            })
            .collect()
    }

    /// The label the dropdown trigger shows for the selection, or `None` when nothing is selected.
    pub(crate) fn selected_label(&self) -> Option<SharedString> {
        self.labels.get(self.selected?).cloned()
    }
}

/// Design-unit padding [`popup_group`] applies inside its frame, on every side.
pub(crate) const POPUP_GROUP_PAD: f32 = 6.0;

/// Design-unit width a [`popup_group`] frame consumes across BOTH sides: its padding plus the
/// 1-wide border `MoonGroupBox` draws.
///
/// Width constants that must fit content inside a group subtract this instead of restating the
/// frame's metrics — three of them used to, and a change to the padding above silently wrong-sized
/// all three.
pub(crate) const POPUP_GROUP_INSET: f32 = 2.0 * (POPUP_GROUP_PAD + 1.0);

/// Design-unit checkbox metrics mirrored for popup measurement and neighbouring captions.
///
/// The base checkbox supports Xs, Sm and Md; geometry and text follow UI zoom at the caller.
pub(crate) struct CheckboxMetrics {
    pub(crate) mark: f32,
    pub(crate) gap: f32,
    pub(crate) font: f32,
}

/// The box, gap and font `MoonCheckbox` draws at [`design::CONTROL_TIER`]: a 16px mark with the
/// tier's gap and control font, unscaled, for use with [`design::ui_px`] and
/// [`design::ui_text_width_zoomed`].
pub(crate) const CHECKBOX_METRICS: CheckboxMetrics = CheckboxMetrics {
    mark: 16.0,
    gap: design::CONTROL_TIER.control_metrics().gap,
    font: design::CONTROL_TIER.control_metrics().font_size,
};

/// `MoonCheckbox` label weight (medium), as GPUI's numeric font weight.
pub(crate) const COMPACT_CHECKBOX_WEIGHT: f32 = 500.0;

/// Opacity a compact `MoonCheckbox` fades its label to while disabled.
///
/// A caption that sits beside such a checkbox and greys out with it has to fade by the same
/// amount, or the two read as two states of "off" in one group.
pub(crate) const COMPACT_CHECKBOX_DISABLED_ALPHA: f32 = 0.45;

/// Design-unit gap between the rows of a settings popup's group ([`popup_group`], [`popup_frame`]).
///
/// Also the pitch of rows a popup lists OUTSIDE a frame, so a list does not change pitch at a
/// border. Stated once for the reason [`POPUP_GROUP_INSET`] is.
pub(crate) const POPUP_GROUP_GAP: f32 = 4.0;

/// `MoonGroupBox` caption size before font scaling, as [`popup_group`] renders it.
pub(crate) const POPUP_GROUP_CAPTION_FONT: f32 = 10.5;

/// [`POPUP_GROUP_INSET`] in rendered pixels at the current UI scale.
///
/// Args:
///     cx: Application context supplying the active UI scale.
///
/// Returns:
///     Scaled width the group frame takes from the row inside it.
pub(crate) fn popup_group_inset_px(cx: &App) -> f32 {
    f32::from(design::ui_px(cx, POPUP_GROUP_INSET))
}

/// A micro glyph button, matching the detect popup's slot toggles.
///
/// One builder for every list line in the caption popup and its editor: a toggle and an action
/// differ only in the variant they take, and two builders drifted apart on size and width the
/// moment either was touched.
pub(crate) fn micro_button(
    id: String,
    glyph: &'static str,
    tip: String,
    variant: MoonButtonVariant,
    selected: bool,
    width: f32,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    micro_frame(SharedString::from(id), tip, variant, width, on_click)
        .label(glyph)
        .selected(selected)
        .render()
}

/// The same micro button carrying an ASSET instead of a glyph.
///
/// Shares [`micro_frame`] with [`micro_button`] rather than repeating its metrics, which is the
/// drift that builder's own note warns about. The icon carries its own colour, so a Ghost frame —
/// flat, like the settings gear — can still say green/amber/red without reaching for a filled
/// variant to convey state.
///
/// Args:
///     id: Stable element identity.
///     icon: Already-coloured icon slot.
///     tip: Tooltip text.
///     variant: Button variant, normally `Ghost`.
///     width: Scaled width, as [`micro_button`] takes.
///     on_click: Click handler.
///
/// Returns:
///     The rendered button.
pub(crate) fn micro_icon_button(
    id: impl Into<ElementId>,
    icon: MoonButtonIconSlot,
    tip: String,
    variant: MoonButtonVariant,
    width: f32,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    micro_frame(id, tip, variant, width, on_click)
        .leading_icon(icon)
        .render()
}

/// The frame both micro builders share: size, width, variant, tooltip and click.
///
/// `MoonButton::width` applies a raw `px`, so the caller hands it an already scaled value; see
/// `design::font_w` and `design::ui_value`.
fn micro_frame(
    id: impl Into<ElementId>,
    tip: String,
    variant: MoonButtonVariant,
    width: f32,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> MoonButton {
    MoonButton::new(id)
        .width(width)
        .variant(variant)
        .tooltip(tip)
        .on_click(move |_, w: &mut Window, app: &mut App| on_click(w, app))
}

/// The variant a toggle takes for its current state.
pub(crate) fn toggle_variant(on: bool) -> MoonButtonVariant {
    if on {
        MoonButtonVariant::Blue
    } else {
        MoonButtonVariant::Ghost
    }
}

/// Builds the shared captioned group box used inside **settings popups**.
///
/// Scope is the settings surfaces — the gear popup and the expert settings window
/// (`crate::core_expert`), which draw the same Moonbot groups and must not frame them differently.
/// `panels/order_edit` builds its own `MoonGroupBox` with a heavier padding and an opaque fill,
/// which is right for a dialog body sitting on a panel and wrong here.
///
/// `NoFill` keeps the frame transparent: every caller already sits on a surface that paints its own
/// background — a popover's, or the expert window's shell — and a second opaque fill on top of one
/// only muddies it. It is also what Moonbot's own pages look like: a titled border, nothing behind
/// it.
///
/// Args:
///     id: Stable element identity, unique within the hosting popup.
///     title: Localized caption rendered above the group's contents.
///
/// Returns:
///     A group box ready to receive children.
pub(crate) fn popup_group(
    id: impl Into<SharedString>,
    title: impl Into<SharedString>,
) -> MoonGroupBox {
    popup_frame(id).title(title)
}

/// Builds the same frame as [`popup_group`] with no caption of its own.
///
/// For a group whose first row IS its caption — a checkbox that switches the whole group on, with
/// the rows it governs under it. A caption above such a switch would name the group twice, and a
/// switch inside a captioned group reads as one more setting rather than as the gate. Same border,
/// padding, gap and fill as the captioned one, so the two cannot drift apart in one popup.
///
/// Args:
///     id: Stable element identity, unique within the hosting popup.
///
/// Returns:
///     A group box ready to receive children.
pub(crate) fn popup_frame(id: impl Into<SharedString>) -> MoonGroupBox {
    MoonGroupBox::new(id)
        .background_policy(MoonBackgroundPolicy::NoFill)
        .padding(POPUP_GROUP_PAD)
        .gap(POPUP_GROUP_GAP)
}

/// Builds the title cell of a settings popup's head row.
///
/// A popup title has to outrank the group captions beneath it, and `MoonGroupBox` draws those at a
/// larger, bolder step than `t_caption` — so the title sits on `t_body`. It also claims the row's
/// free width and truncates, which keeps a long localized title from pushing the head row's
/// trailing controls (apply-to-all, copy/paste, close) off the popup's edge.
///
/// Args:
///     title: Localized popup title.
///     p: Active palette.
///     cx: Application context supplying the text scale.
///
/// Returns:
///     The title cell, ready to be the first child of the head row.
pub(crate) fn popup_title(title: impl Into<SharedString>, p: MoonPalette, cx: &App) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_size(design::t_body(cx))
        .text_color(rgb(p.text))
        .child(title.into())
}

/// Builds the ✕ that dismisses a settings popup.
///
/// Every settings popup needs one, and for the popups that must disable outside-click dismissal to
/// protect a nested dropdown menu it is the ONLY reliable way out — Escape is not, see the Popover
/// entry in `docs-internal/FORK_BUGS.md`.
///
/// Args:
///     id: Stable element identity, unique within the hosting popup.
///     on_click: Handler that closes the popup, normally a `cx.listener`.
///
/// Returns:
///     The rendered close button.
pub(crate) fn popup_close_button(
    id: impl Into<ElementId>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    MoonButton::new(id)
        .label("✕")
        .variant(MoonButtonVariant::Ghost)
        .on_click(on_click)
        .render()
}

/// Builds the ⧉ that copies a popup's settings to every other chart tab and window.
///
/// Three popups carry this button (layout, candles, graphics) and each had its own copy of the same
/// chain; it sits here beside [`popup_close_button`] for the same reason that one does — a popup
/// header button whose geometry must match the ✕ next to it.
///
/// Args:
///     id: Stable element identity, unique within the hosting popup.
///     tooltip: Localized description of what this popup's press copies.
///     on_click: Handler that performs the copy.
///
/// Returns:
///     The rendered apply-to-all button.
pub(crate) fn popup_apply_all_button(
    id: impl Into<ElementId>,
    tooltip: String,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    MoonButton::new(id)
        .label("⧉")
        .tooltip(tooltip)
        .variant(MoonButtonVariant::Ghost)
        .on_click(on_click)
        .render()
}

/// Builds the ⚙ that OPENS a settings popup, as the popover's own trigger.
///
/// An icon, never a "⚙" label: any label at all costs MoonUI's square icon-only geometry, so a
/// labelled gear comes out a different size from the stroke-icon buttons beside it, and the glyph
/// carries its own rendering instead of taking the button's colour. Lit while its popup is up,
/// because every other popup trigger in the terminal says whether it is open.
///
/// It carries no click handler on purpose: the popover owns the press, and a second handler here
/// would fight it and toggle the popup twice.
///
/// Args:
///     id: Stable element identity.
///     tooltip: Localized description of what the popup holds.
///     open: Whether that popup is currently showing.
///
/// Returns:
///     The trigger, ready to hand to a `MoonPopover`.
pub(crate) fn popup_gear_trigger(
    id: impl Into<ElementId>,
    tooltip: impl Into<SharedString>,
    open: bool,
) -> impl IntoElement {
    MoonButton::new(id)
        .leading_icon(MoonButtonIconSlot::new("icons/settings.svg"))
        .tooltip(tooltip)
        .variant(if open {
            MoonButtonVariant::Blue
        } else {
            MoonButtonVariant::Ghost
        })
        .selected(open)
        .render()
}

/// Builds the ⚙ that opens a settings popup on a fixed-height chrome strip.
///
/// Same as [`popup_gear_trigger`] but pinned to `MoonSize::Xs`, the dense strip's own tier rather
/// than [`design::CONTROL_TIER`].
pub(crate) fn popup_gear_trigger_dense(
    id: impl Into<ElementId>,
    tooltip: impl Into<SharedString>,
    open: bool,
) -> impl IntoElement {
    MoonButton::new(id)
        .leading_icon(MoonButtonIconSlot::new("icons/settings.svg"))
        .tooltip(tooltip)
        .size(MoonSize::Xs)
        .variant(if open {
            MoonButtonVariant::Blue
        } else {
            MoonButtonVariant::Ghost
        })
        .selected(open)
        .render()
}

/// Hover tooltip whose face is chosen explicitly.
///
/// `MoonTooltipView` always asks for the mono face. `MoonText` ignores a parent
/// `font_family`, so the face is [`MoonTooltip::mono`]: `false` paints the theme
/// proportional family, the same string as [`design::ui_font`], and `true` paints
/// [`design::mono`].
struct TooltipFace {
    text: SharedString,
    detail: Option<SharedString>,
    mono: bool,
    max_width: Option<f32>,
}

impl Render for TooltipFace {
    /// Render the existing MoonUI tooltip with its optional muted detail.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let want = if self.mono {
            design::mono()
        } else {
            design::ui_font()
        };
        // `MoonTooltip` paints exactly two families and has no family argument:
        // "Geist Mono" when `mono` is true, "Inter" when it is false. The flag is
        // which of those names equals the design font this tooltip asked for. An
        // unknown name keeps the caller's request, because there is no third face.
        let mono = match want.as_ref() {
            "Geist Mono" => true,
            "Inter" => false,
            _ => self.mono,
        };
        #[cfg(test)]
        tests::TOOLTIP_LOOK.set(Some((
            moon_ui::MoonPalette::active(cx),
            design::ui_value(cx, 1.) * window.content_zoom(),
        )));
        let tooltip = MoonTooltip::new(self.text.clone())
            .mono(mono)
            .when_some(self.detail.clone(), MoonTooltip::detail)
            .when_some(self.max_width, MoonTooltip::max_width)
            .render(window, cx);
        #[cfg(test)]
        let tooltip = div()
            .debug_selector(|| format!("value-tooltip:{}", self.text))
            .child(tooltip);
        crate::problem_report::covers::covered_whole(tooltip)
    }
}

/// A dock splitter can change the width without invalidating the panel entity.
/// Lay out the content once against the final slot in the same frame.
pub(crate) fn fitted_content(
    build: impl FnOnce(Size<Pixels>, &mut App) -> AnyElement + 'static,
) -> AnyElement {
    canvas(
        move |bounds, window, cx| {
            let mut element = build(bounds.size, cx);
            element.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
            element
        },
        |_, mut element, window, cx| element.paint(window, cx),
    )
    .size_full()
    .into_any_element()
}

/// GPUI retains the visible tooltip across repaints. Keep a single view per live
/// element so a pending or open tooltip always has the command or figure on screen.
#[derive(IntoElement)]
pub(crate) struct LiveTip {
    pub id: SharedString,
    pub text: String,
    pub root: Stateful<Div>,
}

impl RenderOnce for LiveTip {
    /// An unchanged reading must not schedule another frame.
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let text = SharedString::from(self.text);
        let key = SharedString::from(format!("{}:tooltip", self.id));
        let tip = window.use_keyed_state(key, cx, |_, _| TooltipFace {
            text: text.clone(),
            detail: None,
            mono: false,
            max_width: None,
        });
        if tip.read(cx).text != text {
            tip.update(cx, |view, cx| {
                view.text = text;
                cx.notify();
            });
        }
        // A scheduled hover can outlive the window. Only the mounted element or
        // the visible tooltip may keep the view alive until it is dismissed.
        let tip = tip.downgrade();
        self.root.tooltip(move |_, cx| {
            tip.upgrade()
                .map_or_else(|| cx.new(|_| Empty).into(), Into::into)
        })
    }
}

/// Build a single-text tooltip in the requested face.
pub(crate) fn tooltip_face(
    text: impl Into<SharedString>,
    mono: bool,
    max_width: Option<f32>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    tooltip_face_with_detail(text, mono, None, max_width)
}

/// Build a tooltip factory with optional secondary text.
///
/// Args:
///     text: Complete tooltip content.
///     mono: `true` for [`design::mono`], `false` for [`design::ui_font`].
///     detail: Optional muted text below the main content.
///     max_width: Override the default wrapping width for long notes.
///
/// Returns:
///     A handler suitable for `Styled::tooltip`.
fn tooltip_face_with_detail(
    text: impl Into<SharedString>,
    mono: bool,
    detail: Option<SharedString>,
    max_width: Option<f32>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_window, cx| {
        cx.new(|_| TooltipFace {
            text: text.clone(),
            detail: detail.clone(),
            mono,
            max_width,
        })
        .into()
    }
}

/// Build the handler for a prose tooltip.
///
/// A sentence, label, or caption uses [`design::ui_font`]. GPUI takes a factory rather than a
/// string; taking a [`SharedString`] keeps each clone a refcount bump. A tooltip that is only a
/// number, coin, core, strategy name, timestamp, or hotkey uses [`text_tooltip_value`].
///
/// Args:
///     text: Complete tooltip content.
///
/// Returns:
///     A handler suitable for `Styled::tooltip`.
pub(crate) fn text_tooltip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    tooltip_face(text, false, None)
}

/// Build a prose tooltip with a muted detail line under the main text.
pub(crate) fn text_tooltip_with_detail(
    text: impl Into<SharedString>,
    detail: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    tooltip_face_with_detail(text, false, Some(detail.into()), None)
}

/// Build the handler for a tooltip that is only a value.
///
/// A number, coin, core, strategy name, timestamp, hotkey, or other identifier with no sentence
/// stays in [`design::mono`]. A sentence that mentions one of those still uses [`text_tooltip`].
///
/// Args:
///     text: The value alone.
///
/// Returns:
///     A handler suitable for `Styled::tooltip`.
pub(crate) fn text_tooltip_value(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    tooltip_face(text, true, None)
}

/// Build the tooltip text of a strategy-name search field.
///
/// The lead line names the field; the second part is the one shared description of the query
/// syntax, so the Strategies tree, Analytics and the Report explain it identically.
///
/// Args:
///     lead: Already-translated first line naming what the field filters.
///
/// Returns:
///     The lead line followed by the shared syntax description and its examples.
pub(crate) fn strategy_query_tip(lead: impl std::fmt::Display) -> String {
    format!("{lead}\n{}", rust_i18n::t!("common.strategy_query_syntax"))
}

/// Explain a real-only empty report and change only its trade-kind filter on request.
pub(crate) fn emulator_empty_action(
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    moon_ui::h_flex()
        .flex_wrap()
        .items_center()
        .gap(design::ui_px(cx, 8.0))
        .child(rust_i18n::t!("report.only_real").to_string())
        .child(
            MoonButton::new("show-emulator-trades")
                .size(MoonSize::Sm)
                .label(rust_i18n::t!("report.show_emu").to_string())
                .on_click(click)
                .render(),
        )
        .into_any_element()
}

/// Repaint the view that hosts a table once its width is known or has changed.
///
/// A `MoonDataTable` fits its columns to the width measured in the PREVIOUS frame and announces a new
/// one on its state only. A dock tab is a cached view: that notification schedules a frame but leaves
/// the view itself clean, so its columns stay fitted to the old width until something else repaints
/// the panel. On a first start nothing else does. Retained column widths are not touched here.
fn refit_on_resize() -> impl IntoElement {
    canvas(
        |bounds, window, cx| {
            // A keyed state notifies the view being drawn, which is the cached one.
            let fitted = window.use_keyed_state("fitted-width", cx, |_, _| px(0.0));
            let width = bounds.size.width;
            // MoonUI ignores a change of its viewport up to the same half pixel.
            if (*fitted.read(cx) - width).abs() > px(0.5) {
                fitted.update(cx, |fitted, cx| {
                    *fitted = width;
                    cx.notify();
                });
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

/// Hosts a caller-built data table in the shared table-body surface. The container fills available
/// flex space and clips overflow; when `empty` is true, it adds an absolute placeholder row below
/// the table header. `empty_msg` must already be localized by the caller. The columns follow the
/// host's own width, see [`refit_on_resize`].
///
/// Under the Facet skin the host adds no fill of its own; the table and the surface the panel
/// sits on are what shows.
pub(crate) fn data_table_host(
    host_id: impl Into<SharedString>,
    empty: bool,
    empty_msg: impl IntoElement,
    p: MoonPalette,
    cx: &App,
    table: impl IntoElement,
) -> Stateful<Div> {
    div()
        .id(host_id.into())
        .debug_selector(|| "table-slot".into())
        .relative()
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .overflow_hidden()
        // Facet skin: the host adds no fill of its own behind the table.
        .when(!design::is_facet(cx), |this| this.bg(rgb(p.table_body)))
        .child(refit_on_resize())
        .child(table)
        .when(empty, |this| {
            this.child(
                div()
                    .absolute()
                    .left(px(10.0))
                    .top(px(design::table_head_h(cx)))
                    .h(px(design::table_row_h(cx)))
                    .flex()
                    .items_center()
                    // An empty state is a sentence, not a row: it reads as prose even though it
                    // sits where data would. One hunk covers every table panel that hosts here.
                    .font_family(design::ui_font())
                    .text_size(design::t_body(cx))
                    .text_color(rgb(p.text_muted))
                    .child(empty_msg),
            )
        })
}

/// Non-interactive scope chip a pinned Auto workspace host renders in place of its disabled
/// dropdown trigger.
///
/// It sets NO tooltip and wires NO handler — ever. The tooltip belongs to [`pinned_scope_host`],
/// its sole caller, which wraps this chip in the tooltip contract. Non-interactivity is the
/// point: this element exists so that a pinned selector cannot be clicked at all, rather than
/// being a control that refuses.
///
/// Args:
///     id: Stable element identity.
///     label: The SAME text the disabled trigger showed — never a new wording.
///     width: Rendered width, already scaled by the caller.
///     p: Active palette.
///     cx: Application context used for font-scaled geometry.
///
/// Returns:
///     The rendered chip.
pub(crate) fn pinned_scope_label(
    id: impl Into<ElementId>,
    label: String,
    width: Pixels,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    moon_ui::h_flex()
        .id(id)
        .flex_none()
        .w(width)
        .h(design::action_control_h_px(cx))
        .items_center()
        .gap(design::ui_px(cx, design::PINNED_SCOPE_GAP))
        .px(design::ui_px(cx, design::PINNED_SCOPE_PAD_X))
        .rounded(design::r_button(cx))
        .border_1()
        .border_color(design::moon_alpha(p.border, 0.42))
        .font_family(design::mono())
        .text_size(design::ui_px(
            cx,
            design::CONTROL_TIER.control_metrics().font_size,
        ))
        .text_color(rgb(design::chrome_label_color(p)))
        .child(div().flex_none().child(design::PINNED_SCOPE_GLYPH))
        .child(div().min_w_0().truncate().child(label))
        .into_any_element()
}

/// The one place the pinned-scope tooltip contract lives: wraps [`pinned_scope_label`] in the
/// tooltip host every pinned-scope call site used to build by hand, so the tooltip text and its
/// wiring cannot drift between the seven hosts that render this chip.
///
/// Args:
///     tip_id: Stable identity for the tooltip-hosting wrapper.
///     chip_id: Stable identity for the chip itself, forwarded to [`pinned_scope_label`].
///     label: The SAME text the disabled trigger showed — never a new wording.
///     width: Rendered width, already scaled by the caller.
///     p: Active palette.
///     cx: Application context used for font-scaled geometry.
///
/// Returns:
///     The tooltip-hosting wrapper around the rendered chip.
pub(crate) fn pinned_scope_host(
    tip_id: impl Into<ElementId>,
    chip_id: impl Into<ElementId>,
    label: String,
    width: Pixels,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    div()
        .id(tip_id)
        .flex_none()
        .tooltip(text_tooltip(
            rust_i18n::t!("workspace.scope.pinned_hint", scope = label.clone()).to_string(),
        ))
        .child(pinned_scope_label(chip_id, label, width, p, cx))
        .into_any_element()
}

/// The container every panel footer builds: one full-width row floored at
/// [`design::panel_band_min_h_px`] so a footer carrying only text never sits shorter than one
/// carrying a Micro control beside it.
pub(crate) fn footer_row(cx: &App) -> Div {
    moon_ui::h_flex()
        .w_full()
        .flex_none()
        .gap_2()
        .items_center()
        .px_2()
        .py_1()
        .min_h(design::panel_band_min_h_px(cx))
}

/// Which typographic step a footer element renders at — [`footer_total`]'s SEMIBOLD emphasis, or
/// the regular weight every other footer element uses.
#[derive(Clone, Copy)]
pub(crate) enum FooterWeight {
    Regular,
    Total,
}

/// A footer's caption text — a muted label naming what the value beside it is, one step smaller
/// than the value it names. Deliberately NOT [`footer_text_style`], which is `t_body`-based: a
/// caption sits at `t_caption`.
pub(crate) fn footer_caption(text: impl Into<SharedString>, p: MoonPalette, cx: &App) -> Div {
    div()
        .text_size(design::t_caption(cx))
        .text_color(rgb(p.text_muted))
        .child(text.into())
}

/// A footer's plain value text, one step brighter than [`footer_caption`].
pub(crate) fn footer_value(text: impl Into<SharedString>, p: MoonPalette, cx: &App) -> Div {
    footer_text_style(div(), FooterWeight::Regular, p.text_soft, cx).child(text.into())
}

/// A footer's ONE emphasised total, SEMIBOLD at the panel's full text colour.
///
/// No call site in this crate today: Report's own SEMIBOLD fact goes through
/// [`footer_text_style`] directly (it must also carry an id and a border), and Orders/Core Status
/// are barred from emphasising their single-string totals (see their footer docs). Kept as the
/// convenience wrapper a future single-string total would reach for, matching the frozen shape
/// this goal's spec defines.
#[allow(dead_code)]
pub(crate) fn footer_total(text: impl Into<SharedString>, p: MoonPalette, cx: &App) -> Div {
    footer_text_style(div(), FooterWeight::Total, p.text, cx).child(text.into())
}

/// Styling only, for a footer fact whose element the caller must own because it carries an id, a
/// tooltip or a border. Applies [`design::t_body`], the given colour, and SEMIBOLD when `Total`.
pub(crate) fn footer_text_style(el: Div, weight: FooterWeight, color: u32, cx: &App) -> Div {
    let el = el.text_size(design::t_body(cx)).text_color(rgb(color));
    match weight {
        FooterWeight::Regular => el,
        FooterWeight::Total => el.font_weight(FontWeight::SEMIBOLD),
    }
}

/// The container every panel's top band builds: one full-width row floored at
/// [`design::action_control_h_px`].
///
/// Every sibling band derives its height from the density-tier control it carries (Orders, Alerts,
/// Core Status, Report and News all use the same chain with no explicit height). The Detects band
/// carries only a gear ([`popup_gear_trigger`]) that follows the same tier, and this floor tracks
/// that height so the row cannot sit shorter than every tab beside it.
pub(crate) fn panel_band(cx: &App) -> Div {
    moon_ui::h_flex()
        .w_full()
        .flex_none()
        .gap_2()
        .items_center()
        .px_2()
        .py_1()
        .min_h(design::action_control_h_px(cx))
}

/// Coalesces panel repaint requests by data signature and wall-clock second. A signature change or a
/// new second bucket makes a notification eligible, while a monotonic 250 ms floor limits accepted
/// requests to at most 4 Hz.
pub(crate) struct RenderGate {
    last_sig: u64,
    last_sec: u64,
    last_notify_at: Option<Instant>,
    active: bool,
    pending: bool,
}

/// Work admitted by the shared signature and clock gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GateStep {
    Rebuild,
    Repaint,
    Idle,
}

impl Default for RenderGate {
    /// Detached panels remain live without a dock activation callback.
    fn default() -> Self {
        Self {
            last_sig: 0,
            last_sec: 0,
            last_notify_at: None,
            active: true,
            pending: false,
        }
    }
}

impl RenderGate {
    /// Only the front dock panel has its toolbar controls alongside its tab.
    pub(crate) fn is_active(&self) -> bool {
        self.active
    }

    /// A caller with an exact change predicate already knows whether work is needed.
    /// Use the executor's monotonic clock so the retry and the throttle share a time base.
    pub(crate) fn wait_for_change(&mut self, now: Instant) -> Option<Duration> {
        if let Some(last) = self.last_notify_at {
            let remaining =
                Duration::from_millis(250).saturating_sub(now.saturating_duration_since(last));
            if !remaining.is_zero() {
                return Some(remaining);
            }
        }
        self.last_notify_at = Some(now);
        None
    }

    /// Separates data work from clock repainting, retaining one catch-up while hidden.
    pub(crate) fn step(&mut self, sig: u64, now_ms: f64) -> GateStep {
        let sec = (now_ms as u64) / 1000;
        let changed = sig != self.last_sig || sec != self.last_sec;
        if changed && self.wait_for_change(Instant::now()).is_none() {
            let step = if sig != self.last_sig {
                GateStep::Rebuild
            } else {
                GateStep::Repaint
            };
            self.last_sig = sig;
            self.last_sec = sec;
            if self.active {
                step
            } else {
                self.pending = true;
                GateStep::Idle
            }
        } else {
            GateStep::Idle
        }
    }

    /// Preserves the notification contract for consumers that need no work distinction.
    pub(crate) fn should_notify(&mut self, sig: u64, now_ms: f64) -> bool {
        self.step(sig, now_ms) != GateStep::Idle
    }

    /// Returns one catch-up request when a hidden panel with deferred work becomes visible.
    pub(crate) fn set_active(&mut self, active: bool) -> bool {
        let catch_up = active && !self.active && self.pending;
        self.active = active;
        if catch_up {
            self.pending = false;
        }
        catch_up
    }

    /// Defers explicit invalidations that bypass the periodic gate while their tab is hidden.
    pub(crate) fn defer_if_inactive(&mut self) -> bool {
        if self.active {
            false
        } else {
            self.pending = true;
            true
        }
    }
}

#[cfg(test)]
pub(in crate::panels) mod tests;
#[cfg(test)]
pub(crate) use tests::take_tooltip_look;

/// Builds the toolbar action that opens a fresh detached window for a panel. A docked panel asks
/// its dock, as a double-click on the tab does. Without a dock the button opens the window itself
/// and records a unique `DetachedSpec` in `backend.detached`. `name` must be the stable panel
/// identifier shared by `panel_name` and `DetachedSpec`.
pub fn detach_button(
    name: String,
    group: String,
    backend: Entity<Backend>,
    dock: Option<WeakEntity<DockArea>>,
    cx: &App,
) -> AnyElement {
    // Standby terminals and ordinary AUTO layouts cannot create a second physical host.
    if !crate::shell::presets::windows::can_detach(backend.read(cx), &group)
        || backend
            .read(cx)
            .preset_windows
            .panel_window(&group, &name)
            .is_some()
    {
        return div().into_any_element();
    }
    MoonButton::new(SharedString::from(format!("detach-{name}")))
        .ghost()
        .label("⧉")
        .tooltip(rust_i18n::t!("dock.detach_hint").to_string())
        .on_click(move |_, window, app| {
            // Refuse what the dock route refuses, for the same reasons it does: Auto owns navigation
            // and can be entered between render and click, an unsupported panel has no detached
            // form, and a detach finishing during teardown creates a window whose spec is never
            // saved. All three gates lived only in `shell/docks.rs` while this button — rendered by
            // six panels — went straight to `spawn`.
            if !crate::shell::presets::windows::can_detach(backend.read(app), &group)
                || !crate::window::detached::supports_panel(&name)
                || backend.read(app).preset_guards.blocked(&group)
                || app.has_active_drag()
                || backend.read(app).quitting
            {
                return;
            }
            // The dock's own route records the slot the panel leaves, so a docked panel takes it.
            if let Some(dock) = dock.as_ref().and_then(|d| d.upgrade()) {
                dock.update(app, |_, cx| {
                    cx.emit(moon_ui::DockEvent::DetachRequested {
                        panel_name: name.clone().into(),
                    });
                });
                return;
            }
            // Decline an already-detached panel, as the dock's own detach route does, before
            // building the spec: a second window for one `(group, panel)` takes over the handle map
            // and orphans the first, which can then never repin. The user clicking a second time is
            // asking to SEE that window, so raise it rather than doing nothing.
            if backend.read(app).is_detached(&group, &name) {
                crate::window::detached::raise_existing(&backend, &group, &name, app);
                return;
            }
            if crate::shell::presets::windows::managed(backend.read(app), &group) {
                return;
            }
            let mut spec =
                DetachedSpec::with_saved_geom(&backend, app, group.clone(), name.to_string());
            // Captured here for the same reason as the dock's detach route: this click handler runs
            // inside its window's update, so `spawn` cannot resolve the owner display by itself and
            // macOS would open the panel on the primary display.
            let owner_display = crate::window::windowing::window_display_id(window, app);
            let detached_window = match crate::window::detached::spawn(
                app,
                &backend,
                &mut spec,
                Some(window.window_handle()),
                owner_display,
            ) {
                Ok(detached_window) => detached_window,
                Err(err) => {
                    log::warn!(
                        "detach panel failed {} panel={name}: {err:#}",
                        moon_core::feed::group_label(&group)
                    );
                    return;
                }
            };
            // Record the specification after the successful spawn.
            backend.update(app, |b, _| {
                if !b.is_detached(&spec.group, &spec.panel) {
                    b.detached.push(spec);
                    b.detached_dirty = true;
                }
            });
            // Raised last, once the panel is out of the dock and its spec recorded: on macOS a
            // window created on another display stays hidden until the next app activation.
            crate::window::windowing::activate_new_window(detached_window.into(), app);
        })
        .render()
        .into_any_element()
}
