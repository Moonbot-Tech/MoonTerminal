//! The Cores page builders: the list of cores by group and exchange, the card of the selected
//! core, the empty state, and the two layouts that place them (side by side in a wide window,
//! stacked in one scroll below the navigation breakpoint).
//!
//! Every builder here is a free function over a model ([`CoresModel`], [`CoreCard`]) and one
//! action callback ([`CoreAct`]): the page cannot be built in a test as a whole `SettingsView`
//! (it needs a `Backend`), so the layout probe draws these with synthetic data, and
//! `SettingsView::on_core_action` is the one place an action touches the draft.

use std::rc::Rc;

use crate::backend::core_cmds::CoreFacts;
use crate::backend::key_change::{KeyNotice, KeyTone};
use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_remote::core_cmds::Cmd;
use moon_ui::{
    MoonButton, MoonButtonIconSlot, MoonButtonSize, MoonButtonVariant, MoonCheckbox,
    MoonColorPickerState, MoonDisclosure, MoonDisclosureDirection, MoonDropdown, MoonInput,
    MoonInputState, MoonMenuItem, MoonPalette, MoonSegmentItem, MoonSegmentSelection,
    MoonSegmentedControl, MoonSpinner, MoonTag, MoonToggle, MoonTone, h_flex, rgba_from, v_flex,
};
use rust_i18n::t;

#[cfg(test)]
use super::entries::CoreDot;
use super::entries::{CoreListRow, CoresModel, GroupBlock};
use super::local::LocalCard;
use super::table::{FEED_FLAGS, FEED_TOTAL};
use crate::design;
use crate::settings::common::{Action, column_row, floored_checkbox};
use moon_core::config::{TotalMode, TransportVersion, WorkspaceMembership};

/// Something the user did on the Cores page.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum CoreAction {
    /// Show this core's card.
    Select(u64),
    /// Open server commands for the saved core identity.
    CoreMenu(u64),
    /// Open the command window without starting a modifying command.
    CoreCmd(u64, Cmd),
    /// Add a confirmed SSH login for this IP.
    AddLogin(String),
    /// Start an exchange-login retry for the core shown by the banner.
    BannerRetry(u64),
    /// Switch a window group on or off.
    GroupActive(String, bool),
    /// Bring a group's main window up.
    ShowGroup(String),
    /// Open a group's "⋯" menu.
    GroupMenu(String),
    /// Open a group's icon picker.
    PickIcon(String),
    /// Set every core of a group to one transport mode.
    GroupMode(String, TransportVersion),
    /// Add a core to a group.
    AddCore(String),
    /// Import cores from MoonBot.
    Import,
    /// Switch the selected core on or off.
    SetActive(bool),
    /// Whether the station dials the selected core's typed address too.
    ForStation(bool),
    /// Move the selected core to a group.
    SetGroup(String),
    /// Ask for a new group's name and move the selected core there.
    NewGroup,
    /// Turn data kind `n` (0..8 filters, 8 `log_delivery`) on or off.
    Feed(usize, bool),
    Proto(Option<TransportVersion>),
    Preset(WorkspaceMembership),
    Total(TotalMode),
    /// Fold or unfold a disclosure or a long help text.
    Disclose(&'static str),
    /// Put the clipboard's key into the selected core.
    PasteKey,
    /// Replace this core's connection key on the core itself.
    ChangeKey(u64),
    /// Send the new key to the station.
    KeyToStation(u64),
    /// Put a finished key change's notice away.
    KeyDismiss(u64),
    Reconnect,
    /// Open the connect wizard on the selected core's move to a Linux server.
    MoveToVps,
    /// Ask to switch the selected core's Compact (extreme RAM savings) mode to the given value.
    CompactMode(bool),
    /// Start the selected core, which stands on this computer.
    LocalStart,
    /// Stop it: asks first.
    LocalStop,
    /// The delete button: asks first.
    AskDelete,
    /// The dialog's confirm: deletes the core at this draft index.
    DeleteConfirmed(usize),
}

/// The draft index an action deletes. Only the dialog's confirm deletes; the card's button only
/// asks.
pub(crate) fn deletes(action: &CoreAction) -> Option<usize> {
    match action {
        CoreAction::DeleteConfirmed(i) => Some(*i),
        _ => None,
    }
}

/// Runs a [`CoreAction`].
pub(crate) type CoreAct = Rc<dyn Fn(CoreAction, &mut Window, &mut App)>;

/// Disclosure keys of the card (`SettingsView::more_open`).
pub(crate) const FEEDS_KEY: &str = "core-feeds";
pub(crate) const ADVANCED_KEY: &str = "core-advanced";

/// Whether the list marks a core with "n/9": it receives fewer than all nine data kinds.
pub(crate) fn feeds_partial(feeds_on: u8) -> bool {
    feeds_on < FEED_TOTAL
}

/// The dot's color.
#[cfg(test)]
pub(crate) fn dot_color(dot: CoreDot, p: MoonPalette) -> u32 {
    match dot {
        CoreDot::Ok => p.green,
        CoreDot::Wait => p.amber,
        CoreDot::Bad => p.red,
        CoreDot::Off | CoreDot::Unknown => p.text_soft,
    }
}

/// A status dot without the live verdict tooltip (the probe's).
#[cfg(test)]
pub(crate) fn plain_dot(dot: CoreDot, cx: &App) -> AnyElement {
    div()
        .flex_none()
        .w(design::ui_px(cx, 8.0))
        .h(design::ui_px(cx, 8.0))
        .rounded_full()
        .bg(rgb(dot_color(dot, MoonPalette::active(cx))))
        .into_any_element()
}

/// Run `action` from a click.
fn on(act: &CoreAct, action: CoreAction) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let act = act.clone();
    move |_, window, cx| act(action.clone(), window, cx)
}

/// An [`Action`] that runs `action`, for `hint_row`'s "подробнее".
fn toggle(act: &CoreAct, key: &'static str) -> Action {
    let act = act.clone();
    Rc::new(move |window, cx| act(CoreAction::Disclose(key), window, cx))
}

/// Lay out the page-wide market and ordering controls above the list. Only the market
/// selector has optional help, so neither field needs a permanent caption.
pub(super) fn select_rows(
    market: AnyElement,
    sort: AnyElement,
    market_open: bool,
    act: &CoreAct,
    cx: &App,
) -> AnyElement {
    const SELECT_LABEL_W: f32 = 250.0;
    let p = moon_ui::MoonPalette::active(cx);
    // The mockup's form card: a bordered box, a label column and each select beside it.
    v_flex()
        .w_full()
        .flex_none()
        .px(design::ui_px(cx, 14.0))
        .border_1()
        .border_color(moon_ui::rgba_from(p.border, 1.0))
        .rounded(design::r_container(cx))
        .child(column_row(
            "conn-market-src",
            t!("conn.market_src").to_string(),
            None,
            Some(t!("conn.market_src.more").to_string()),
            market,
            market_open,
            toggle(act, "conn-market-src"),
            SELECT_LABEL_W,
            cx,
        ))
        .child(column_row(
            "conn-core-sort",
            t!("conn.core_sort").to_string(),
            None,
            None,
            sort,
            false,
            toggle(act, "conn-core-sort"),
            SELECT_LABEL_W,
            cx,
        ))
        .into_any_element()
}

/// Elements the page hands in where the live app draws more than the model knows: the status dot
/// with its verdict tooltip, and a group's icon with its picker.
pub(crate) struct ListParts<'a> {
    pub(crate) dot: &'a dyn Fn(&CoreListRow, &App) -> AnyElement,
    pub(crate) icon: &'a dyn Fn(&GroupBlock, &App) -> AnyElement,
}

/// One group's header: on/off switch, icon, name, core count, window button, "⋯" menu.
fn group_header(g: &GroupBlock, parts: &ListParts<'_>, act: &CoreAct, cx: &App) -> AnyElement {
    let p = MoonPalette::active(cx);
    let name = g.name.clone();
    let switch_act = act.clone();
    h_flex()
        .id(SharedString::from(format!("cores-group-{}", g.name)))
        .w_full()
        .gap(design::ui_px(cx, 6.0))
        .items_center()
        .px(design::ui_px(cx, 8.0))
        .py(design::ui_px(cx, 6.0))
        .bg(rgba_from(p.shell_high, 1.0))
        .border_b_1()
        .border_color(rgba_from(p.border, 1.0))
        .child(
            MoonToggle::new(SharedString::from(format!("cores-group-on-{}", g.name)))
                .checked(g.active)
                .on_change(move |v: &bool, window, cx| {
                    switch_act(CoreAction::GroupActive(name.clone(), *v), window, cx)
                }),
        )
        .child((parts.icon)(g, cx))
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(g.name.clone()),
        )
        .child(
            div()
                .flex_none()
                .text_color(rgba_from(p.text_muted, 1.0))
                .child(super::super::common::count_label(
                    "conn.list.group_count",
                    g.count() as u64,
                )),
        )
        .child(div().flex_1())
        .child(
            MoonButton::new(SharedString::from(format!("cores-group-win-{}", g.name)))
                .ghost()
                .size(MoonButtonSize::density(cx))
                .leading_icon(MoonButtonIconSlot::new("icons/window-restore.svg"))
                .tooltip(t!("conn.list.group_window").to_string())
                .on_click(on(act, CoreAction::ShowGroup(g.name.clone())))
                .render(),
        )
        .child(
            MoonButton::new(SharedString::from(format!("cores-group-menu-{}", g.name)))
                .ghost()
                .size(MoonButtonSize::density(cx))
                .label("⋯")
                .tooltip(t!("conn.list.group_menu").to_string())
                .on_click(on(act, CoreAction::GroupMenu(g.name.clone())))
                .render(),
        )
        .into_any_element()
}

/// Slot the status dot sits in, unscaled: the live dot is 10 px wide.
const DOT_SLOT: f32 = 10.0;
/// Widest the group, chart-link and address columns grow to fit their values, unscaled; a longer
/// value truncates with its full text in a tooltip.
const GROUP_COL_MAX: f32 = 110.0;
const LINK_COL_MAX: f32 = 90.0;
const ADDR_COL_MAX: f32 = 170.0;
/// Size of the column captions above the list, unscaled.
const HEAD_TEXT: f32 = 11.0;

/// What an empty group or chart link shows.
const EMPTY_VALUE: &str = "—";

/// Widths of the list's fixed columns, logical pixels: each sized from its widest value, capped,
/// and never narrower than its caption.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ListCols {
    pub(crate) group: f32,
    pub(crate) link: f32,
    pub(crate) addr: f32,
}

/// A value as its cell shows it: an empty one as a dash.
fn shown(value: &str) -> &str {
    if value.trim().is_empty() {
        EMPTY_VALUE
    } else {
        value
    }
}

/// Width of a cell value, logical pixels (mono, body size).
fn value_w(cx: &App, text: &str) -> f32 {
    design::mono_body_text_width(cx, text, 400.0)
}

/// Width of a column caption, logical pixels.
fn head_w(cx: &App, text: &str) -> f32 {
    design::ui_text_width_zoomed(cx, text, HEAD_TEXT, 400.0, false)
}

/// The list's column widths over every row of `model`.
pub(crate) fn list_cols(model: &CoresModel, cx: &App) -> ListCols {
    let rows = || {
        model
            .groups
            .iter()
            .flat_map(|g| g.exchanges.iter())
            .flat_map(|e| e.rows.iter())
    };
    let col = |caption: String, cap: f32, value: &dyn Fn(&CoreListRow) -> &str| {
        let widest = rows()
            .map(|r| value_w(cx, shown(value(r))))
            .fold(value_w(cx, EMPTY_VALUE), f32::max);
        // A pixel of slack: the measure is a glyph-advance sum, the layout rounds.
        widest
            .min(design::ui_value(cx, cap))
            .max(head_w(cx, &caption))
            + 1.0
    };
    ListCols {
        group: col(t!("conn.list.col_group").to_string(), GROUP_COL_MAX, &|r| {
            &r.group
        }),
        link: col(t!("conn.list.col_link").to_string(), LINK_COL_MAX, &|r| {
            &r.link
        }),
        addr: col(t!("conn.list.col_addr").to_string(), ADDR_COL_MAX, &|r| {
            &r.addr
        }),
    }
}

/// A fixed-width value cell: mono, a muted dash when empty, truncated with its full text in a
/// tooltip when it does not fit.
fn value_cell(
    id: (&'static str, u64),
    value: &str,
    width: f32,
    muted: bool,
    cx: &App,
) -> AnyElement {
    let p = MoonPalette::active(cx);
    let text = shown(value).to_string();
    let empty = value.trim().is_empty();
    let clipped = !empty && value_w(cx, &text) > width;
    let (name, key) = id;
    div()
        .id(id)
        .debug_selector(move || format!("{name}-{key}"))
        .flex_none()
        .w(px(width))
        .min_w_0()
        .truncate()
        .font_family(design::mono())
        .text_color(rgba_from(
            if empty {
                p.text_soft
            } else if muted {
                p.text_muted
            } else {
                p.text
            },
            1.0,
        ))
        .when(clipped, |el| {
            let full = text.clone();
            el.tooltip(move |_, cx| {
                cx.new(|_| moon_ui::MoonTooltipView::new(full.clone()))
                    .into()
            })
        })
        .child(text)
        .into_any_element()
}

/// The captions above the list's columns.
fn list_head(cols: ListCols, cx: &App) -> AnyElement {
    let p = MoonPalette::active(cx);
    let caption = |sel: &'static str, key: &str| {
        div()
            .debug_selector(move || sel.into())
            .whitespace_nowrap()
            .font_family(design::ui_font())
            .child(t!(key).to_string())
    };
    h_flex()
        .debug_selector(|| "cores-head".into())
        .w_full()
        .gap(design::ui_px(cx, 8.0))
        .items_center()
        .px(design::ui_px(cx, 10.0))
        .py(design::ui_px(cx, 4.0))
        .text_size(design::ui_px(cx, HEAD_TEXT))
        .text_color(rgba_from(p.text_soft, 1.0))
        .border_b_1()
        .border_color(rgba_from(p.border, 1.0))
        .child(div().flex_none().w(design::ui_px(cx, DOT_SLOT)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(caption("cores-head-name", "conn.list.col_name")),
        )
        .child(
            div()
                .flex_none()
                .w(px(cols.group))
                .child(caption("cores-head-group", "conn.list.col_group")),
        )
        .child(
            div()
                .flex_none()
                .w(px(cols.link))
                .child(caption("cores-head-link", "conn.list.col_link")),
        )
        .child(
            div()
                .flex_none()
                .w(px(cols.addr))
                .child(caption("cores-head-addr", "conn.list.col_addr")),
        )
        .into_any_element()
}

/// One core in the list: dot, name (with the feeds tag), group, chart link, address.
fn core_item(
    row: &CoreListRow,
    cols: ListCols,
    selected: bool,
    parts: &ListParts<'_>,
    act: &CoreAct,
    cx: &App,
) -> AnyElement {
    let p = MoonPalette::active(cx);
    let menu_act = act.clone();
    let uid = row.uid;
    let tag = feeds_partial(row.feeds_on).then(|| {
        div()
            .id(("cores-feeds-tag", row.row_key))
            .flex_none()
            .tooltip(|_, cx| {
                cx.new(|_| moon_ui::MoonTooltipView::new(t!("conn.list.feeds_partial").to_string()))
                    .into()
            })
            .child(
                MoonTag::warning()
                    .mono(true)
                    .label(format!("{}/{}", row.feeds_on, FEED_TOTAL)),
            )
    });
    h_flex()
        .id(("cores-row", row.row_key))
        .w_full()
        .gap(design::ui_px(cx, 8.0))
        .items_center()
        .px(design::ui_px(cx, 10.0))
        .py(design::ui_px(cx, 5.0))
        .cursor_pointer()
        .when(selected, |el| el.bg(rgba_from(p.blue, 0.16)))
        .when(!selected, |el| {
            el.hover(|s| s.bg(rgba_from(p.panel_high, 1.0)))
        })
        .when(!row.active, |el| el.opacity(0.6))
        .on_click(on(act, CoreAction::Select(row.row_key)))
        .on_mouse_down(MouseButton::Right, move |_, window, cx| {
            cx.stop_propagation();
            menu_act(CoreAction::CoreMenu(uid), window, cx);
        })
        .child(
            h_flex()
                .flex_none()
                .w(design::ui_px(cx, DOT_SLOT))
                .justify_center()
                .child((parts.dot)(row, cx)),
        )
        // The name gives way first: it truncates, and the feeds tag stays whole at the end of
        // its column. Both sit in the row itself, an intermediate flex around a truncating text
        // collapses it to "…".
        .child(
            div()
                .debug_selector({
                    let key = row.row_key;
                    move || format!("cores-name-{key}")
                })
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(design::mono())
                .child(row.name.clone()),
        )
        // A sibling in the row like the feeds tag, for the reason given above.
        .children(row.compact.then(|| {
            crate::controls::compact_badge::compact_badge(("cores-compact", row.row_key), cx)
        }))
        .children(tag)
        .child(value_cell(
            ("cores-cell-group", row.row_key),
            &row.group,
            cols.group,
            false,
            cx,
        ))
        .child(value_cell(
            ("cores-cell-link", row.row_key),
            &row.link,
            cols.link,
            false,
            cx,
        ))
        .child(value_cell(
            ("cores-addr", row.row_key),
            &row.addr,
            cols.addr,
            true,
            cx,
        ))
        .into_any_element()
}

/// The list of cores: per group a header, per exchange a sub-header, then the cores.
///
/// Args:
///     model: Groups, exchanges, cores and the selection.
///     parts: The status dot and group icon builders.
///     act: Runs what the user clicks.
///     cx: Application context.
///
/// Returns:
///     The list, without its own scroll.
pub(crate) fn cores_list(
    model: &CoresModel,
    parts: &ListParts<'_>,
    act: &CoreAct,
    cx: &App,
) -> AnyElement {
    let p = MoonPalette::active(cx);
    let mut list = v_flex()
        .w_full()
        .debug_selector(|| "cores-list".into())
        .border_1()
        .border_color(rgba_from(p.border, 1.0))
        .rounded(design::r_container(cx))
        .overflow_hidden();
    let cols = list_cols(model, cx);
    list = list.child(list_head(cols, cx));
    for g in &model.groups {
        list = list.child(group_header(g, parts, act, cx));
        for (ex_index, ex) in g.exchanges.iter().enumerate() {
            list = list.child(
                h_flex()
                    .id(SharedString::from(format!(
                        "cores-ex-{}-{ex_index}",
                        g.name
                    )))
                    .w_full()
                    .gap(design::ui_px(cx, 6.0))
                    .items_center()
                    .px(design::ui_px(cx, 10.0))
                    .pt(design::ui_px(cx, 6.0))
                    .pb(design::ui_px(cx, 2.0))
                    .text_color(rgba_from(p.text_muted, 1.0))
                    .child(
                        div().min_w_0().truncate().child(
                            t!(
                                "conn.list.exchange_count",
                                exchange = ex.caption,
                                n = ex.rows.len()
                            )
                            .to_string(),
                        ),
                    ),
            );
            for row in &ex.rows {
                list = list.child(core_item(
                    row,
                    cols,
                    model.selected == Some(row.row_key),
                    parts,
                    act,
                    cx,
                ));
            }
        }
    }
    list.into_any_element()
}

/// The selected core as its card shows it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CoreCard {
    /// Draft index of the core.
    pub(crate) draft_index: usize,
    /// Saved identity used by the login-retry action.
    pub(crate) uid: u64,
    pub(crate) name: String,
    pub(crate) active: bool,
    /// An unreadable key needs a validation message under the field.
    pub(crate) key_bad: bool,
    /// Why this core's connection key cannot be changed now.
    pub(crate) key_blocked: Option<String>,
    /// How this core's connection-key change stands, if there is one.
    pub(crate) key_notice: Option<KeyNotice>,
    /// The address field's state: `Some(text)` explains a problem (danger when `addr_invalid`).
    pub(crate) addr_note: Option<String>,
    pub(crate) addr_invalid: bool,
    /// A typed address exists, so the station box means something.
    pub(crate) has_override: bool,
    pub(crate) for_station: bool,
    pub(crate) group: String,
    /// Every group name in the draft, sorted.
    pub(crate) groups: Vec<String>,
    /// The nine data kinds (eight filters, then `log_delivery`).
    pub(crate) feeds: [bool; 9],
    /// An older core keeps sending its log although `log_delivery` is off.
    pub(crate) log_ignored: bool,
    pub(crate) proto: Option<TransportVersion>,
    pub(crate) preset: WorkspaceMembership,
    pub(crate) total: TotalMode,
    /// The Compact switch, while the core is connected and has reported its mode; never for a
    /// Windows core on this computer ([`compact_offered`]).
    pub(crate) compact: Option<CompactSwitch>,
    /// The core stands on this computer: how it is.
    pub(crate) local: Option<LocalCard>,
}

/// The core's Compact (extreme RAM savings) mode as the card's switch shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CompactSwitch {
    /// The mode the core runs in now, from its Ping.
    pub(crate) on: bool,
    /// Whether the core's build takes the switch request (MoonBot 7.73 N7+).
    pub(crate) supported: bool,
}

/// The Compact switch the card offers for a core whose mode it read as `compact`; `here` when the
/// core stands on this computer. A Windows core on this computer is a service with no window, and
/// a core on Windows takes the switch from nowhere: it is not offered there. The table's badge still
/// shows the mode. A core elsewhere says nothing of its system, so its switch stays, and the
/// question before it says which cores take it.
pub(crate) fn compact_offered(compact: Option<CompactSwitch>, here: bool) -> Option<CompactSwitch> {
    compact.filter(|_| !(here && cfg!(windows)))
}

impl CoreCard {
    /// Data kinds on.
    pub(crate) fn feeds_on(&self) -> usize {
        self.feeds.iter().filter(|on| **on).count()
    }
}

/// The card's input states, owned by the page's row editors.
pub(crate) struct CardInputs<'a> {
    pub(crate) name: &'a Entity<MoonInputState>,
    pub(crate) key: &'a Entity<MoonInputState>,
    pub(crate) address: &'a Entity<MoonInputState>,
    pub(crate) bundle: &'a Entity<MoonInputState>,
    pub(crate) color: &'a Entity<MoonColorPickerState>,
}

/// Width of the card's text fields and pickers, unscaled.
const FIELD_W: f32 = 200.0;
/// Room a `trigger_caret_end` chevron takes beyond the caret glyph the fit measures, unscaled.
const CHEVRON_SLACK_W: f32 = 12.0;

/// Design width of the card's field column: [`FIELD_W`], or wider when a fixed choice of the
/// accounting picker needs it (`Otomatik (hesaba göre)`), so no fixed word is ever ellipsized.
///
/// Args:
///     cx: Application context supplying the theme's text metrics.
///
/// Returns:
///     The column width in design units.
pub(crate) fn field_col_w(cx: &App) -> f32 {
    let labels: Vec<String> = TotalMode::ALL.into_iter().map(total_label).collect();
    let natural = crate::controls::trigger_fit::widest_design(
        cx,
        labels.iter().map(String::as_str),
        MoonButtonSize::density(cx),
        0.0,
    );
    FIELD_W.max(natural + CHEVRON_SLACK_W)
}

/// A disclosure header of the card: caret, title, muted summary.
fn disclosure(
    id: &'static str,
    title: String,
    summary: String,
    open: bool,
    act: &CoreAct,
    cx: &App,
) -> AnyElement {
    let p = MoonPalette::active(cx);
    h_flex()
        .id(id)
        .w_full()
        .flex_wrap()
        .gap(design::ui_px(cx, 6.0))
        .items_center()
        .py(design::ui_px(cx, 8.0))
        .cursor_pointer()
        .border_t_1()
        .border_color(rgba_from(p.border, 1.0))
        .on_click(on(act, CoreAction::Disclose(id)))
        .child(
            // The row owns the click: a caret with one of its own would undo it.
            MoonDisclosure::glyph(open)
                .direction(MoonDisclosureDirection::RightDown)
                .size(design::DISCLOSURE_GLYPH_MARKER)
                .box_size(design::DISCLOSURE_BOX),
        )
        // A short title kept whole, and the summary taking the rest of the row from a zero basis:
        // a content-sized text beside it is painted from its min-content measure, one word a line.
        .child(
            div()
                .flex_none()
                .whitespace_nowrap()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            crate::settings::common::prose(format!("{id}-summary"), summary, false, cx)
                .flex_1()
                .text_color(rgba_from(p.text_muted, 1.0)),
        )
        .into_any_element()
}

/// A dropdown over `items`, with `label` on the trigger.
fn dropdown(id: &'static str, label: String, items: Vec<MoonMenuItem>, cx: &App) -> AnyElement {
    let label_tip = label.clone();
    MoonDropdown::new(id)
        .label(label)
        .trigger_caret(true)
        // Label left, chevron at the right edge, as the page's selects read.
        .trigger_caret_end(true)
        .trigger_variant(MoonButtonVariant::Neutral)
        .trigger_size(MoonButtonSize::density(cx))
        // Grows to the chosen label — a fixed choice whole, a group name up to the field column
        // and ellipsized past it, the whole name in the tooltip.
        .trigger_tooltip(label_tip)
        .fit_trigger_width(FIELD_W, field_col_w(cx))
        .fit_menu_width(0.0, f32::INFINITY)
        .items(items)
        .into_any_element()
}

/// Menu items for `values`, the current one checked, each running `to(value)`.
fn choice<T: Copy + PartialEq + 'static>(
    id: &str,
    values: impl IntoIterator<Item = (T, String)>,
    current: T,
    to: impl Fn(T) -> CoreAction + Clone + 'static,
    act: &CoreAct,
) -> Vec<MoonMenuItem> {
    values
        .into_iter()
        .enumerate()
        .map(|(index, (value, label))| {
            let to = to.clone();
            let act = act.clone();
            MoonMenuItem::with_key(format!("{id}-{index}"), label)
                .checked(value == current)
                .on_click(move |_, window, cx| act(to(value), window, cx))
        })
        .collect()
}

/// Localized label of a workspace preset.
pub(crate) fn preset_label(m: WorkspaceMembership) -> String {
    match m {
        WorkspaceMembership::Both => t!("conn.preset.both"),
        WorkspaceMembership::ClassicOnly => t!("conn.preset.classic"),
        WorkspaceMembership::AutoOnly => t!("conn.preset.auto"),
    }
    .to_string()
}

/// Localized label of a footer-total mode.
pub(crate) fn total_label(m: TotalMode) -> String {
    match m {
        TotalMode::Auto => t!("conn.total.auto"),
        TotalMode::Exclude => t!("conn.total.exclude"),
        TotalMode::Separate => t!("conn.total.separate"),
    }
    .to_string()
}

/// The card of the selected core.
///
/// Args:
///     card: What the card shows.
///     inputs: The core's text fields and color picker.
///     dot: The status dot for the header.
///     facts: Cached SSH status for the login-error banner.
///     open: Whether a disclosure or long help (by key) is unfolded.
///     act: Runs what the user clicks.
///     cx: Application context.
///
/// Returns:
///     The card.
pub(crate) fn core_card(
    card: &CoreCard,
    inputs: &CardInputs<'_>,
    dot: AnyElement,
    facts: Option<&CoreFacts>,
    open: &dyn Fn(&'static str) -> bool,
    act: &CoreAct,
    cx: &App,
) -> AnyElement {
    let p = MoonPalette::active(cx);
    let field_w = design::ui_px(cx, FIELD_W);
    let active_act = act.clone();
    let header = h_flex()
        .id("core-card-head")
        .w_full()
        .gap(design::ui_px(cx, 8.0))
        .items_center()
        .pb(design::ui_px(cx, 8.0))
        .child(dot)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(design::mono())
                .font_weight(FontWeight::SEMIBOLD)
                .child(card.name.clone()),
        )
        .child(
            MoonToggle::new("core-card-active")
                .label(t!("conn.card.active").to_string())
                .mono(false)
                .checked(card.active)
                .on_change(move |v: &bool, window, cx| {
                    active_act(CoreAction::SetActive(*v), window, cx)
                }),
        );

    let row = |id: &'static str,
               label: String,
               hint: Option<String>,
               more: Option<String>,
               control: AnyElement| {
        // A validation message takes priority over optional help in the same slot.
        let more = more.filter(|_| hint.is_none());
        column_row(
            id,
            label,
            hint,
            more,
            control,
            open(id),
            toggle(act, id),
            CARD_LABEL_W,
            cx,
        )
    };

    let key_fields = h_flex()
        .w_full()
        .gap(design::ui_px(cx, 6.0))
        .items_center()
        .child(
            div()
                .debug_selector(|| "core-card-key".into())
                .relative()
                .flex_1()
                .min_w(field_w)
                .child(
                    MoonInput::new("core-card-key")
                        .state(inputs.key)
                        .mono(true)
                        .placeholder(t!("conn.key_ph").to_string())
                        .small()
                        .mask_toggle()
                        .cleanable(true)
                        .when(card.key_bad, |i| i.tone(MoonTone::Danger).selected(true)),
                ),
        )
        .child(
            div().debug_selector(|| "core-card-paste".into()).child(
                MoonButton::new("core-card-paste")
                    .variant(moon_ui::MoonButtonVariant::Neutral)
                    .size(MoonButtonSize::density(cx))
                    .label(t!("conn.card.paste").to_string())
                    .on_click(on(act, CoreAction::PasteKey))
                    .render(),
            ),
        );
    let key = v_flex()
        .w_full()
        .gap(design::ui_px(cx, 6.0))
        .child(key_fields)
        // Only a saved core has a key another terminal may hold; an empty row is just filled in.
        .when(card.uid != 0, |el| {
            let tip = card
                .key_blocked
                .clone()
                .unwrap_or_else(|| t!("key_change.button_tip").to_string());
            el.child(
                h_flex().child(
                    div()
                        .flex_none()
                        .debug_selector(|| "core-card-key-change".into())
                        .child(
                            MoonButton::new("core-card-key-change")
                                .variant(MoonButtonVariant::Neutral)
                                .size(MoonButtonSize::density(cx))
                                .label(t!("key_change.button").to_string())
                                .tooltip(tip)
                                .disabled(card.key_blocked.is_some())
                                .on_click(on(act, CoreAction::ChangeKey(card.uid)))
                                .render(),
                        ),
                ),
            )
        })
        .when_some(card.key_notice.as_ref(), |el, notice| {
            el.child(key_change_banner(card.uid, notice, act, cx))
        })
        .into_any_element();

    let station_act = act.clone();
    let address = v_flex()
        .w_full()
        .gap(design::ui_px(cx, 4.0))
        .child(
            div().w_full().min_w(field_w).child(
                MoonInput::new("core-card-addr")
                    .state(inputs.address)
                    .mono(true)
                    // Empty follows the key, so the key's own endpoint is the placeholder: the
                    // row always shows which address is in effect, and typing replaces it (#616).
                    .placeholder(super::address_placeholder(&inputs.key.read(cx).value()))
                    .small()
                    .cleanable(true)
                    .when(card.addr_invalid, |i| {
                        i.tone(MoonTone::Danger).selected(true)
                    })
                    .when(!card.addr_invalid && card.addr_note.is_some(), |i| {
                        i.tone(MoonTone::Warning).selected(true)
                    }),
            ),
        )
        .child({
            let label = t!("conn.card.for_station").to_string();
            floored_checkbox(
                "core-card-station",
                &label,
                MoonCheckbox::new("core-card-station")
                    .label(label.clone())
                    .checked(card.for_station)
                    .disabled(!card.has_override)
                    .on_change(move |v: &bool, window, cx| {
                        station_act(CoreAction::ForStation(*v), window, cx)
                    }),
                cx,
            )
        })
        .into_any_element();

    let mut group_items = card
        .groups
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let act = act.clone();
            let name = name.clone();
            MoonMenuItem::with_key(format!("core-card-group-{index}"), name.clone())
                .checked(name == card.group)
                .on_click(move |_, window, cx| act(CoreAction::SetGroup(name.clone()), window, cx))
        })
        .collect::<Vec<_>>();
    group_items.push(MoonMenuItem::separator());
    {
        let act = act.clone();
        group_items.push(
            MoonMenuItem::with_key("core-card-group-new", t!("conn.card.new_group").to_string())
                .on_click(move |_, window, cx| act(CoreAction::NewGroup, window, cx)),
        );
    }

    let feeds_open = open(FEEDS_KEY);
    let feeds = feeds_open.then(|| {
        let mut col = v_flex()
            .id("core-card-feeds")
            .gap(design::ui_px(cx, 6.0))
            .pb(design::ui_px(cx, 8.0));
        for (index, on_now) in card.feeds.iter().copied().enumerate() {
            let label = match FEED_FLAGS.get(index) {
                Some((key, _, _)) => t!(*key).to_string(),
                None if card.log_ignored => format!(
                    "{} ({})",
                    t!("conn.tip.log_delivery"),
                    t!("conn.log_delivery_ignored")
                ),
                None => t!("conn.tip.log_delivery").to_string(),
            };
            let act = act.clone();
            let id = format!("core-card-feed-{index}");
            col = col.child(floored_checkbox(
                &id,
                &label,
                MoonCheckbox::new(SharedString::from(id.clone()))
                    .label(label.clone())
                    .checked(on_now)
                    .on_change(move |v: &bool, window, cx| {
                        act(CoreAction::Feed(index, *v), window, cx)
                    }),
                cx,
            ));
        }
        col.child(
            div()
                .text_color(rgba_from(p.text_muted, 1.0))
                .child(t!("conn.card.feeds_hint").to_string()),
        )
    });

    let advanced_open = open(ADVANCED_KEY);
    let advanced = advanced_open.then(|| {
        let preset_act = act.clone();
        let preset = MoonSegmentedControl::new("core-card-preset")
            .selection(MoonSegmentSelection::Filled)
            .item_gap(0.0)
            .items(WorkspaceMembership::ALL.map(|m| {
                MoonSegmentItem::new("", preset_label(m))
                    .fit_width(cx, 0.0, f32::MAX)
                    .selected(card.preset == m)
            }))
            .on_click(move |index, _, window, cx| {
                if let Some(m) = WorkspaceMembership::ALL.get(index) {
                    preset_act(CoreAction::Preset(*m), window, cx)
                }
            })
            .render()
            .into_any_element();
        v_flex()
            .id("core-card-advanced")
            .child(row(
                "core-card-proto",
                t!("conn.card.proto").to_string(),
                None,
                Some(t!("conn.tip.proto").to_string()),
                dropdown(
                    "core-card-proto-pick",
                    card.proto
                        .map_or_else(|| "-".to_string(), |v| v.label().to_string()),
                    choice(
                        "core-card-proto",
                        TransportVersion::ALL
                            .into_iter()
                            .map(|v| (Some(v), v.label().to_string())),
                        card.proto,
                        CoreAction::Proto,
                        act,
                    ),
                    cx,
                ),
            ))
            .child(row(
                "core-card-preset-row",
                t!("conn.card.preset").to_string(),
                None,
                Some(t!("conn.tip.preset").to_string()),
                preset,
            ))
            .child(row(
                "core-card-total",
                t!("conn.card.total").to_string(),
                None,
                Some(t!("conn.tip.total").to_string()),
                dropdown(
                    "core-card-total-pick",
                    total_label(card.total),
                    choice(
                        "core-card-total",
                        TotalMode::ALL.into_iter().map(|m| (m, total_label(m))),
                        card.total,
                        CoreAction::Total,
                        act,
                    ),
                    cx,
                ),
            ))
    });

    let footer = h_flex()
        .id("core-card-foot")
        .debug_selector(|| "core-card-foot".into())
        .w_full()
        .flex_wrap()
        .gap(design::ui_px(cx, 8.0))
        .items_center()
        .pt(design::ui_px(cx, 10.0))
        .border_t_1()
        .border_color(rgba_from(p.border, 1.0))
        .when(card.active, |el| {
            el.child(
                MoonButton::new("core-card-reconnect")
                    .variant(moon_ui::MoonButtonVariant::Neutral)
                    .size(MoonButtonSize::density(cx))
                    .label(t!("conn.card.reconnect").to_string())
                    .on_click(on(act, CoreAction::Reconnect))
                    .render(),
            )
        })
        .child(
            MoonButton::new("core-card-move")
                .variant(moon_ui::MoonButtonVariant::Neutral)
                .size(MoonButtonSize::density(cx))
                .label(t!("core_move.card_button").to_string())
                .on_click(on(act, CoreAction::MoveToVps))
                .render(),
        )
        .when_some(card.compact, |el, compact| {
            // Labelled by what a press does: the mode it switches TO.
            let (label, tip) = match (compact.on, compact.supported) {
                (_, false) => (
                    if compact.on {
                        t!("conn.card.compact_off")
                    } else {
                        t!("conn.card.compact_on")
                    },
                    t!("conn.card.compact_old_build"),
                ),
                (true, true) => (t!("conn.card.compact_off"), t!("conn.card.compact_off_tip")),
                (false, true) => (t!("conn.card.compact_on"), t!("conn.card.compact_on_tip")),
            };
            el.child(
                MoonButton::new("core-card-compact")
                    .variant(moon_ui::MoonButtonVariant::Neutral)
                    .size(MoonButtonSize::density(cx))
                    .label(label.to_string())
                    .tooltip(tip.to_string())
                    .disabled(!compact.supported)
                    .on_click(on(act, CoreAction::CompactMode(!compact.on)))
                    .render(),
            )
        })
        .child(div().flex_1())
        .child(
            MoonButton::new("core-card-delete")
                .variant(MoonButtonVariant::OutlineRed)
                .size(MoonButtonSize::density(cx))
                .label(t!("conn.card.delete").to_string())
                .on_click(on(act, CoreAction::AskDelete))
                .render(),
        );

    v_flex()
        .id("core-card")
        .debug_selector(|| "core-card".into())
        .w_full()
        .min_w_0()
        .p(design::ui_px(cx, 14.0))
        .border_1()
        .border_color(rgba_from(p.border, 1.0))
        .rounded(design::r_container(cx))
        .bg(rgba_from(p.shell_high, 1.0))
        .child(header)
        .when_some(card.local.as_ref(), |el, local| {
            el.child(row(
                "core-card-local-row",
                t!("local_core.here").to_string(),
                Some(t!("local_core.here_hint").to_string()),
                None,
                local.render(act, cx),
            ))
        })
        .child(row(
            "core-card-name",
            t!("conn.card.name").to_string(),
            None,
            None,
            div()
                .w_full()
                .min_w(field_w)
                .child(
                    MoonInput::new("core-card-name-input")
                        .state(inputs.name)
                        .mono(true)
                        .small(),
                )
                .into_any_element(),
        ))
        // Keep validation under the input so typing cannot move the field from the caret.
        .child(row(
            "core-card-key-row",
            t!("conn.card.key").to_string(),
            card.key_bad.then(|| t!("conn.card.bad_key").to_string()),
            Some(t!("conn.tip.key").to_string()),
            key,
        ))
        .child(row(
            "core-card-addr-row",
            t!("conn.card.addr").to_string(),
            card.addr_note.clone(),
            Some(t!("conn.card.addr_more").to_string()),
            address,
        ))
        .child(row(
            "core-card-group",
            t!("conn.card.group").to_string(),
            None,
            Some(t!("conn.tip.group").to_string()),
            dropdown("core-card-group-pick", card.group.clone(), group_items, cx),
        ))
        .child(row(
            "core-card-bundle",
            t!("conn.card.bundle").to_string(),
            None,
            Some(t!("conn.tip.bundle").to_string()),
            div()
                .w_full()
                .min_w(field_w)
                .child(
                    MoonInput::new("core-card-bundle-input")
                        .state(inputs.bundle)
                        .mono(true)
                        .placeholder(t!("conn.bundle_ph").to_string())
                        .small(),
                )
                .into_any_element(),
        ))
        .child(row(
            "core-card-color",
            t!("conn.card.color").to_string(),
            None,
            None,
            super::super::common::swatch_picker(inputs.color).into_any_element(),
        ))
        .child(disclosure(
            FEEDS_KEY,
            t!("conn.card.feeds").to_string(),
            t!(
                "conn.card.feeds_count",
                n = card.feeds_on(),
                total = FEED_TOTAL
            )
            .to_string(),
            feeds_open,
            act,
            cx,
        ))
        .children(feeds)
        .child(disclosure(
            ADVANCED_KEY,
            t!("conn.card.advanced").to_string(),
            t!("conn.card.advanced_hint").to_string(),
            advanced_open,
            act,
            cx,
        ))
        .children(advanced)
        .child(footer)
        .when_some(
            facts
                .and_then(|f| f.status.as_ref())
                .filter(|status| status.state == moon_remote::core_new::CoreState::LoginError),
            |el, status| {
                el.child(
                    h_flex()
                        .id("core-card-login-error")
                        .debug_selector(|| "core-card-login-error".into())
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .gap(design::ui_px(cx, 10.0))
                        .items_center()
                        .mt(design::ui_px(cx, 8.0))
                        .py(design::ui_px(cx, 8.0))
                        .px(design::ui_px(cx, 10.0))
                        .rounded(design::ui_px(cx, 6.0))
                        .bg(rgba_from(p.red, 0.10))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w(design::ui_px(cx, 200.0))
                                .font_family(design::ui_font())
                                .child(
                                    div()
                                        .debug_selector(|| "core-card-login-title".into())
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgba_from(p.red, 1.0))
                                        .child(t!("core_cmds.banner.title").to_string()),
                                )
                                .child(
                                    div()
                                        .debug_selector(|| "core-card-login-reason".into())
                                        .child(
                                            t!(
                                                "core_cmds.banner.reason",
                                                reason = status.login_error
                                            )
                                            .to_string(),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .debug_selector(|| "core-card-login-retry".into())
                                .child(
                                    MoonButton::new("core-card-login-retry")
                                        .variant(MoonButtonVariant::Blue)
                                        .label(t!("core_cmds.banner.retry").to_string())
                                        .on_click(on(act, CoreAction::BannerRetry(card.uid)))
                                        .render(),
                                ),
                        ),
                )
            },
        )
        .into_any_element()
}

/// How a connection-key change stands, under the key it is about, with what can be done about it.
fn key_change_banner(uid: u64, notice: &KeyNotice, act: &CoreAct, cx: &App) -> AnyElement {
    let p = MoonPalette::active(cx);
    let color = match notice.tone {
        KeyTone::Busy => p.accent,
        KeyTone::Ok => p.green_text,
        KeyTone::Warn => p.amber,
    };
    let button = |id: &'static str, label: String, action: CoreAction, main: bool| {
        div().flex_none().debug_selector(move || id.into()).child(
            MoonButton::new(id)
                .variant(if main {
                    MoonButtonVariant::Blue
                } else {
                    MoonButtonVariant::Neutral
                })
                .size(MoonButtonSize::density(cx))
                .label(label)
                .on_click(on(act, action))
                .render(),
        )
    };
    v_flex()
        .id("core-card-key-notice")
        .debug_selector(|| "core-card-key-notice".into())
        .w_full()
        .min_w_0()
        .gap(design::ui_px(cx, 6.0))
        .py(design::ui_px(cx, 8.0))
        .px(design::ui_px(cx, 10.0))
        .rounded(design::ui_px(cx, 6.0))
        .bg(rgba_from(color, 0.10))
        .font_family(design::ui_font())
        .child(
            h_flex()
                .w_full()
                .gap(design::ui_px(cx, 8.0))
                .items_center()
                .when(notice.tone == KeyTone::Busy, |row| {
                    row.child(MoonSpinner::new())
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgba_from(color, 1.0))
                        .child(notice.title.clone()),
                ),
        )
        .when(!notice.why.is_empty(), |el| {
            el.child(div().w_full().child(notice.why.clone()))
        })
        .when(notice.to_station || notice.over, |el| {
            el.child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap(design::ui_px(cx, 8.0))
                    .when(notice.to_station, |row| {
                        row.child(button(
                            "core-card-key-station",
                            t!("key_change.to_station").to_string(),
                            CoreAction::KeyToStation(uid),
                            true,
                        ))
                    })
                    .when(notice.over, |row| {
                        row.child(button(
                            "core-card-key-dismiss",
                            t!("key_change.dismiss").to_string(),
                            CoreAction::KeyDismiss(uid),
                            false,
                        ))
                    }),
            )
        })
        .into_any_element()
}

/// The page with no cores: what to do, and the two ways to start.
pub(crate) fn cores_empty(act: &CoreAct, add: AnyElement, cx: &App) -> AnyElement {
    let p = MoonPalette::active(cx);
    v_flex()
        .id("cores-empty")
        .debug_selector(|| "cores-empty".into())
        .w_full()
        .items_center()
        .gap(design::ui_px(cx, 10.0))
        .py(design::ui_px(cx, 32.0))
        .px(design::ui_px(cx, 16.0))
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(design::ui_px(cx, 16.0))
                .child(t!("conn.empty.title").to_string()),
        )
        .child(
            div()
                .debug_selector(|| "cores-empty-body".into())
                // An explicit width the text is measured at: `w_full().max_w(..)` measured it at
                // the whole column's width and then clamped it, so a wide window cut the wrapped
                // lines off.
                .w(design::ui_px(cx, 460.0))
                .max_w_full()
                .text_center()
                .text_color(rgba_from(p.text_muted, 1.0))
                .child(t!("conn.empty.body").to_string()),
        )
        .child(
            h_flex()
                .flex_wrap()
                .justify_center()
                .gap(design::ui_px(cx, 8.0))
                .child(add)
                .child(
                    MoonButton::new("cores-empty-import")
                        .variant(moon_ui::MoonButtonVariant::Neutral)
                        .label(t!("conn.empty.import").to_string())
                        .on_click(on(act, CoreAction::Import))
                        .render(),
                ),
        )
        .into_any_element()
}

/// Height the list keeps in a narrow window, where the card sits under it, unscaled.
const NARROW_LIST_H: f32 = 240.0;
/// Share of the body the list takes beside the card, clamped to [`LIST_W_FIT`]..[`LIST_W_MAX`].
const LIST_SHARE: f32 = 0.45;
/// Width the list asks for beside the card, unscaled: the mockup's list, where a name, group,
/// chart link and address all read.
const LIST_W_FIT: f32 = 560.0;
/// Narrowest list beside the card, unscaled: the fixed columns at their caps (437 px with dot,
/// gaps and padding) and a few letters of the name.
const LIST_W_MIN: f32 = 480.0;
/// Widest list beside the card, unscaled.
const LIST_W_MAX: f32 = 640.0;
/// Gap between the list and the card, unscaled.
const SPLIT_GAP: f32 = 12.0;
/// Width of a card row's label column, unscaled: the mockup's form card.
const CARD_LABEL_W: f32 = 120.0;

/// How the list and the card share the body.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum CoresLayout {
    /// The list above the card.
    Stacked,
    /// Side by side, the list this many logical pixels wide.
    Side { list_w: f32 },
}

/// The card's narrowest width that keeps every control inside it: padding and border, a row
/// caption, the row gap, and the widest control — the key field with Paste beside it.
pub(crate) fn card_min_w(cx: &App) -> f32 {
    let paste =
        design::ui_text_width_zoomed(cx, &t!("conn.card.paste"), design::BODY_TEXT, 400.0, false)
            + 2.0 * design::ui_value(cx, design::CONTROL_TIER.control_metrics().pad_x)
            + 2.0;
    let key_row =
        design::ui_value(cx, 2.0 * 14.0 + CARD_LABEL_W + 16.0 + FIELD_W + 6.0) + 2.0 + paste;
    let size = MoonButtonSize::density(cx);
    let picker_row = design::ui_value(cx, 2.0 * 14.0 + CARD_LABEL_W + 16.0)
        + field_col_w(cx) * crate::controls::trigger_fit::design_scale(cx, size)
        + 2.0;
    key_row.max(picker_row)
}

/// Side by side when the card at its minimum fits beside the list: the list takes its share of
/// `content_w`, at least [`LIST_W_FIT`], and gives way down to [`LIST_W_MIN`] before the page
/// stacks; a window below the navigation breakpoint always stacks.
///
/// Args:
///     narrow: The window is below the navigation breakpoint.
///     content_w: The body's content width, logical pixels.
///     card_min: [`card_min_w`].
///     zoom: The UI zoom factor.
pub(crate) fn cores_layout(narrow: bool, content_w: f32, card_min: f32, zoom: f32) -> CoresLayout {
    if narrow {
        return CoresLayout::Stacked;
    }
    let wanted = (content_w * LIST_SHARE).clamp(LIST_W_FIT * zoom, LIST_W_MAX * zoom);
    let room = content_w - SPLIT_GAP * zoom - card_min;
    let list_w = wanted.min(room);
    if list_w >= LIST_W_MIN * zoom {
        CoresLayout::Side { list_w }
    } else {
        CoresLayout::Stacked
    }
}

/// Place the list and the card: side by side, each scrolling on its own, in a wide window;
/// stacked in a narrow one, the list capped so the card shows under it (the page then scrolls as a
/// whole, see `SettingsView::cores_page`).
pub(crate) fn cores_split(
    list: AnyElement,
    card: Option<AnyElement>,
    layout: CoresLayout,
    cx: &App,
) -> AnyElement {
    let gap = design::ui_px(cx, SPLIT_GAP);
    let CoresLayout::Side { list_w } = layout else {
        return v_flex()
            .w_full()
            .flex_none()
            .gap(gap)
            .child(
                div()
                    .id("cores-list-scroll")
                    .debug_selector(|| "cores-list-box".into())
                    .w_full()
                    .max_h(design::ui_px(cx, NARROW_LIST_H))
                    .overflow_y_scroll()
                    .child(list),
            )
            .children(card)
            .into_any_element();
    };
    {
        h_flex()
            .w_full()
            .flex_1()
            .min_h(px(0.0))
            .items_start()
            .gap(gap)
            .child(
                div()
                    .id("cores-list-scroll")
                    .debug_selector(|| "cores-list-box".into())
                    .flex_none()
                    .w(px(list_w))
                    .max_h_full()
                    .overflow_y_scroll()
                    .child(list),
            )
            .child(
                div()
                    .id("core-card-scroll")
                    .debug_selector(|| "core-card-box".into())
                    .flex_1()
                    .min_w_0()
                    .max_h_full()
                    .overflow_y_scroll()
                    .children(card),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
