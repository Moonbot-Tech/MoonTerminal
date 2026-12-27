//! The Profit Monitor's ⚙ settings popup and the display preferences it edits.
//!
//! Same shape as the chart's "Candles and Trades" popup: a `MoonPopover` anchored to a button in
//! the control row, contents built only while it is open, and every control stateless — it reads
//! the preference back out of the view on each render instead of holding a copy.
//!
//! The preferences live in `layout.toml` rather than in the view, so they survive a restart like
//! every other monitor choice. Each is stored as an OPTION: an absent key means "never chosen" and
//! takes the default below, which is what lets a default change later without silently overriding
//! someone who deliberately turned the feature off.

use std::collections::HashSet;

use gpui::*;
use moon_core::config::layout::WindowLayout;
use moon_ui::{
    MoonCheckbox, MoonGroupBox, MoonPalette, MoonPopover, MoonPopoverPlacement, h_flex, v_flex,
};
use rust_i18n::t;

use super::ProfitMonitorView;
use crate::design;
use crate::panels::{popup_close_button, popup_group, popup_group_inset_px, popup_title};

/// Popup CONTENT width in design units, before the group frame's own inset.
///
/// Sized for the longest localized checkbox label rather than for the control: the labels are full
/// sentences in ES, and a narrower popup wraps them into two lines each. Raised with the grouping
/// preference, whose RU and ES wordings are longer than every label that came before them.
const CONTENT_WIDTH: f32 = 300.0;

/// Display preferences of the Profit Monitor window.
///
/// Every field is a feature that can be turned off, which is the rule this window follows: nothing
/// added to it renders unconditionally.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct MonitorPrefs {
    /// Whether a row draws its exchange logo before the name.
    pub(super) exchange_icons: bool,
    /// Whether a Compact core's row carries the "Compact" badge after its name.
    pub(super) compact_badge: bool,
    /// Whether the profit cell appends the newest closed trade in parentheses.
    pub(super) last_trade: bool,
    /// Whether the table includes win rate at widths that support it.
    pub(super) win_rate: bool,
    /// Whether the table includes profit factor at widths that support it.
    pub(super) profit_factor: bool,
    /// Whether a row lights up and fades when its core closes a new trade.
    pub(super) flash: bool,
    /// Whether the by-core table splits into the saved core groups, with a subtotal each.
    pub(super) group_sections: bool,
    /// Whether an active core that closed no trade in the period still gets its zero row.
    pub(super) idle_cores: bool,
    /// Whether clicking a row's core cell filters every main-window panel to that core.
    pub(super) core_filter: bool,
    /// Whether a row leads with its core's run status, and a restart button when it is stopped.
    pub(super) core_status: bool,
    /// Whether the start/stop control for the strategy engine is shown at all.
    pub(super) trading_buttons: bool,
    /// Whether the AutoDetect on/off switch is shown at all.
    pub(super) auto_buttons: bool,
    /// Whether a group caption ALSO carries whichever of those controls are on, acting on every
    /// core the group names.
    ///
    /// A modifier rather than a control of its own: which buttons exist is decided once, above,
    /// and this says where else they appear. The alternative — one preference per control per
    /// scope — is what this replaced, and it grew a checkbox for every combination nobody asked
    /// to configure separately.
    pub(super) group_controls: bool,
    /// Whether the table HEADING also carries them, acting on every core the table commands.
    ///
    /// The same modifier one scope wider. It is its own opt-in and never implied by the others:
    /// one press there reaches the whole window. Restart is not among them — see
    /// `table::fleet_scope`.
    pub(super) header_controls: bool,
}

impl Default for MonitorPrefs {
    /// Return the defaults applied to a profile that has never opened this popup.
    ///
    /// Row decorations, grouping and the reversible core filter are on. Win rate and profit
    /// factor are opt-in to leave space for profit and names, including on upgrade. Idle cores
    /// are off because they can add hundreds of rows. Run controls and their group and header
    /// placements stay off until explicitly enabled.
    fn default() -> Self {
        Self {
            exchange_icons: true,
            // A decoration of rows already on screen, drawn only for a Compact core.
            compact_badge: true,
            last_trade: true,
            win_rate: false,
            profit_factor: false,
            flash: true,
            group_sections: true,
            idle_cores: false,
            core_filter: true,
            // Every run control is OFF by default, and for a stronger reason than `idle_cores`
            // is: they SEND COMMANDS to cores. A profit window that quietly grew a Stop button
            // after an update is a window whose next mis-click stops a fleet's trading. Someone
            // who wants them switches them on and knows they are there.
            core_status: false,
            trading_buttons: false,
            auto_buttons: false,
            group_controls: false,
            header_controls: false,
        }
    }
}

impl MonitorPrefs {
    /// Restore the preferences saved in `layout.toml`.
    ///
    /// Args:
    ///     layout: Persisted window layout.
    ///
    /// Returns:
    ///     Saved values, with each unset key taking its default.
    pub(super) fn restore(layout: &WindowLayout) -> Self {
        let mut prefs = Self::default();
        for row in &PREF_ROWS {
            if let Some(saved) = (row.saved)(layout) {
                (row.set)(&mut prefs, saved);
            }
        }
        prefs.migrate_group_trading(layout);
        prefs
    }

    /// Write a carried-over legacy preference back, so it is carried over exactly once.
    ///
    /// [`Self::migrate_group_trading`] reads a key the new model has no writer for, so without
    /// this it would re-fire on every restore and undo the first thing the user does with the
    /// carried-over control — unticking it, on a control that sends commands to cores. Persisting
    /// both bits the moment they are derived hands ownership back to the ordinary preference rows.
    ///
    /// Args:
    ///     layout: Persisted window layout to update.
    ///
    /// Returns:
    ///     Whether anything was written, so the caller can mark the layout dirty.
    pub(super) fn persist_migration(&self, layout: &mut WindowLayout) -> bool {
        if layout.profit_monitor_group_controls.is_some()
            || layout.profit_monitor_group_trading != Some(true)
        {
            return false;
        }
        layout.profit_monitor_group_controls = Some(self.group_controls);
        layout.profit_monitor_trading_buttons = Some(self.trading_buttons);
        true
    }

    /// Carry a profile written before the run controls were re-cut into control + scope.
    ///
    /// The retired `profit_monitor_group_trading` said BOTH things at once: that the trading
    /// control exists, and that group captions carry it — the old `run_slots` reserved the column
    /// for it on its own. Restoring it as the modifier alone would leave a profile that had the
    /// control only on captions with no control at all and no column to draw it in, which is a
    /// feature disappearing in an update rather than a rename.
    ///
    /// The new model cannot express "captions only", so the honest carry-over is both bits: the
    /// control the profile had, in the place it had it, plus the rows it did not ask for and can
    /// switch off in one click. Applied only while the new key is unwritten — and
    /// [`Self::persist_migration`] writes that key immediately, so this runs once per profile and
    /// can never override a choice made since.
    ///
    /// Args:
    ///     layout: Persisted window layout being restored.
    fn migrate_group_trading(&mut self, layout: &WindowLayout) {
        if layout.profit_monitor_group_controls.is_some() {
            return;
        }
        if layout.profit_monitor_group_trading == Some(true) {
            self.group_controls = true;
            self.trading_buttons = true;
        }
    }
}

/// One editable preference: its label, the field it lives in, and the key it is saved under.
///
/// Every row is DATA, not a closure. Adding another preference is one entry in [`PREF_ROWS`], and
/// the four mechanical parts — restore it, show it, set it, save it — cannot drift apart because
/// none of them is written more than once.
struct PrefRow {
    /// Element-identity suffix, unique within the popup.
    id: &'static str,
    /// Locale key of the group caption this row belongs under.
    ///
    /// Rows are shown in table order within their group, so a new preference joins an existing
    /// group simply by naming it.
    group: &'static str,
    /// Whether switching this preference OFF must also release the broadcast core filter.
    ///
    /// A per-row fact rather than a read of the whole preferences: without it, editing any
    /// unrelated checkbox while the filter feature is off would republish the empty set, and only
    /// the equality guard in `set_core_filter` would keep that from waking five panels.
    releases_cores: bool,
    /// Locale key of the visible label.
    label: &'static str,
    /// Read the current value out of the preferences.
    read: fn(&MonitorPrefs) -> bool,
    /// Apply an edited value to the preferences.
    set: fn(&mut MonitorPrefs, bool),
    /// Read this preference's saved value, or `None` when it was never chosen.
    saved: fn(&WindowLayout) -> Option<bool>,
    /// Save an edited value under this preference's own `layout.toml` key.
    ///
    /// Only the EDITED key is ever written. Stamping the others would turn "never chosen" into an
    /// explicit value for preferences nobody touched, which is what the optional storage exists to
    /// avoid — a later change of default would then silently skip them.
    store: fn(&mut WindowLayout, bool),
}

/// Caption of the group holding everything that only changes what this window draws.
const DISPLAY_GROUP: &str = "profit_monitor.settings.display";

/// Caption of the group holding what a click in this window does to the rest of the terminal.
const INTERACTION_GROUP: &str = "profit_monitor.settings.interaction";

/// Caption of the group holding the controls that COMMAND cores rather than describe them.
///
/// Its own group, not a third block of "interaction": everything above changes what this window
/// shows or which cores other panels show, while everything here sends a command to a core.
const CORE_CONTROL_GROUP: &str = "profit_monitor.settings.core_control";

/// Every preference, in the order the popup shows them.
const PREF_ROWS: [PrefRow; 14] = [
    PrefRow {
        id: "exchange-icons",
        releases_cores: false,
        group: DISPLAY_GROUP,
        label: "profit_monitor.settings.exchange_icons",
        read: |prefs| prefs.exchange_icons,
        set: |prefs, value| prefs.exchange_icons = value,
        saved: |layout| layout.profit_monitor_exchange_icons,
        store: |layout, value| layout.profit_monitor_exchange_icons = Some(value),
    },
    PrefRow {
        id: "compact-badge",
        releases_cores: false,
        group: DISPLAY_GROUP,
        label: "profit_monitor.settings.compact_badge",
        read: |prefs| prefs.compact_badge,
        set: |prefs, value| prefs.compact_badge = value,
        saved: |layout| layout.profit_monitor_compact_badge,
        store: |layout, value| layout.profit_monitor_compact_badge = Some(value),
    },
    PrefRow {
        id: "last-trade",
        releases_cores: false,
        group: DISPLAY_GROUP,
        label: "profit_monitor.settings.last_trade",
        read: |prefs| prefs.last_trade,
        set: |prefs, value| prefs.last_trade = value,
        saved: |layout| layout.profit_monitor_last_trade,
        store: |layout, value| layout.profit_monitor_last_trade = Some(value),
    },
    PrefRow {
        id: "win-rate",
        releases_cores: false,
        group: DISPLAY_GROUP,
        label: "profit_monitor.settings.win_rate",
        read: |prefs| prefs.win_rate,
        set: |prefs, value| prefs.win_rate = value,
        saved: |layout| layout.profit_monitor_win_rate,
        store: |layout, value| layout.profit_monitor_win_rate = Some(value),
    },
    PrefRow {
        id: "profit-factor",
        releases_cores: false,
        group: DISPLAY_GROUP,
        label: "profit_monitor.settings.profit_factor",
        read: |prefs| prefs.profit_factor,
        set: |prefs, value| prefs.profit_factor = value,
        saved: |layout| layout.profit_monitor_profit_factor,
        store: |layout, value| layout.profit_monitor_profit_factor = Some(value),
    },
    PrefRow {
        id: "flash",
        releases_cores: false,
        group: DISPLAY_GROUP,
        label: "profit_monitor.settings.flash",
        read: |prefs| prefs.flash,
        set: |prefs, value| prefs.flash = value,
        saved: |layout| layout.profit_monitor_flash,
        store: |layout, value| layout.profit_monitor_flash = Some(value),
    },
    PrefRow {
        id: "group-sections",
        releases_cores: false,
        group: DISPLAY_GROUP,
        label: "profit_monitor.settings.group_sections",
        read: |prefs| prefs.group_sections,
        set: |prefs, value| prefs.group_sections = value,
        saved: |layout| layout.profit_monitor_group_sections,
        store: |layout, value| layout.profit_monitor_group_sections = Some(value),
    },
    PrefRow {
        id: "idle-cores",
        releases_cores: false,
        group: DISPLAY_GROUP,
        label: "profit_monitor.settings.idle_cores",
        read: |prefs| prefs.idle_cores,
        set: |prefs, value| prefs.idle_cores = value,
        saved: |layout| layout.profit_monitor_idle_cores,
        store: |layout, value| layout.profit_monitor_idle_cores = Some(value),
    },
    PrefRow {
        id: "core-filter",
        releases_cores: true,
        group: INTERACTION_GROUP,
        label: "profit_monitor.settings.core_filter",
        read: |prefs| prefs.core_filter,
        set: |prefs, value| prefs.core_filter = value,
        saved: |layout| layout.profit_monitor_core_filter,
        store: |layout, value| layout.profit_monitor_core_filter = Some(value),
    },
    PrefRow {
        id: "core-status",
        releases_cores: false,
        group: CORE_CONTROL_GROUP,
        label: "profit_monitor.settings.core_status",
        read: |prefs| prefs.core_status,
        set: |prefs, value| prefs.core_status = value,
        saved: |layout| layout.profit_monitor_core_status,
        store: |layout, value| layout.profit_monitor_core_status = Some(value),
    },
    PrefRow {
        id: "trading-buttons",
        releases_cores: false,
        group: CORE_CONTROL_GROUP,
        label: "profit_monitor.settings.trading_buttons",
        read: |prefs| prefs.trading_buttons,
        set: |prefs, value| prefs.trading_buttons = value,
        saved: |layout| layout.profit_monitor_trading_buttons,
        store: |layout, value| layout.profit_monitor_trading_buttons = Some(value),
    },
    PrefRow {
        id: "auto-buttons",
        releases_cores: false,
        group: CORE_CONTROL_GROUP,
        label: "profit_monitor.settings.auto_buttons",
        read: |prefs| prefs.auto_buttons,
        set: |prefs, value| prefs.auto_buttons = value,
        saved: |layout| layout.profit_monitor_auto_buttons,
        store: |layout, value| layout.profit_monitor_auto_buttons = Some(value),
    },
    PrefRow {
        id: "group-controls",
        releases_cores: false,
        group: CORE_CONTROL_GROUP,
        label: "profit_monitor.settings.group_controls",
        read: |prefs| prefs.group_controls,
        set: |prefs, value| prefs.group_controls = value,
        saved: |layout| layout.profit_monitor_group_controls,
        store: |layout, value| layout.profit_monitor_group_controls = Some(value),
    },
    PrefRow {
        id: "header-controls",
        releases_cores: false,
        group: CORE_CONTROL_GROUP,
        label: "profit_monitor.settings.header_controls",
        read: |prefs| prefs.header_controls,
        set: |prefs, value| prefs.header_controls = value,
        saved: |layout| layout.profit_monitor_header_controls,
        store: |layout, value| layout.profit_monitor_header_controls = Some(value),
    },
];

impl ProfitMonitorView {
    /// Apply and persist one display preference.
    ///
    /// The body is invalidated explicitly because it is a cached sibling view: notifying only the
    /// parent would repaint the chrome around an unchanged table.
    ///
    /// Args:
    ///     row: The preference being edited; it knows both where it lives and how it is saved.
    ///     value: Its new value.
    ///     cx: View context used to persist and repaint.
    fn write_pref(&mut self, row: &PrefRow, value: bool, cx: &mut Context<Self>) {
        if (row.read)(&self.prefs) == value {
            return;
        }
        (row.set)(&mut self.prefs, value);
        // Several of these change what the profit column measures — the suffix outright, the rest
        // through which lines the table draws — so the measured width starts over.
        self.release_profit_width();
        if !self.prefs.flash {
            // Turning the highlight off must clear what is already glowing, not wait it out: the
            // repaint chain re-arms on `Arrivals::live`, so an unrendered stamp would keep ticking.
            self.flash.clear();
        }
        let store = row.store;
        // Turning the core filter off has to RELEASE what it filtered. The gesture that set it is
        // gone with the setting, so a panel left narrowed would carry a filter whose cause is no
        // longer visible anywhere. Scoped to the row that owns the filter, and to switching it OFF.
        let release_cores = row.releases_cores && !value;
        self.backend.update(cx, |backend, backend_cx| {
            store(&mut backend.layout, value);
            backend.layout_dirty = true;
            if release_cores {
                backend.set_core_filter(HashSet::new(), backend_cx);
            }
        });
        self.invalidate_content(cx);
        cx.notify();
    }

    /// Close the settings popup.
    ///
    /// The already-closed guard mirrors the candle popup's: clicking the trigger while the popup is
    /// open makes `Popover` report `false` twice, and the second report would reopen nothing while
    /// still costing a repaint.
    ///
    /// Args:
    ///     cx: View context used to repaint.
    fn close_settings(&mut self, cx: &mut Context<Self>) {
        if !self.settings_open {
            return;
        }
        self.settings_open = false;
        cx.notify();
    }

    /// Build the ⚙ popover anchored to its trigger button.
    ///
    /// Args:
    ///     trigger: Button the popover anchors to.
    ///     palette: Active MoonUI palette.
    ///     cx: View context used to read preferences and wire the toggles.
    ///
    /// Returns:
    ///     The trigger with its anchored settings popover.
    pub(super) fn settings_popover(
        &self,
        trigger: impl IntoElement,
        palette: MoonPalette,
        cx: &mut Context<Self>,
    ) -> MoonPopover {
        let view = cx.entity();
        let mut popover = MoonPopover::new("profit-monitor-settings-popover")
            // Bottom-end like the chart popups: the control row sits at the window's top edge, so
            // growing down and to the left keeps a wide popup inside a narrow monitor.
            .placement(MoonPopoverPlacement::BottomEnd)
            .content_width(f32::from(design::ui_px(cx, CONTENT_WIDTH)) + popup_group_inset_px(cx))
            .close_on_content_click(false)
            .open(self.settings_open)
            .on_open_change({
                let view = view.clone();
                move |open, _window, app| {
                    view.update(app, |this, cx| {
                        this.settings_open = open;
                        cx.notify();
                    });
                }
            })
            .trigger(trigger);
        if !self.settings_open {
            return popover;
        }
        popover = popover.content(settings_content(self.prefs, view, palette, cx));
        popover
    }
}

/// Render the popup body from the current preferences.
///
/// Args:
///     prefs: Values the checkboxes display.
///     view: Monitor entity receiving the edits.
///     palette: Active MoonUI palette.
///     cx: Application context supplying scaled geometry.
///
/// Returns:
///     A fixed title above the scrollable preference groups.
fn settings_content(
    prefs: MonitorPrefs,
    view: Entity<ProfitMonitorView>,
    palette: MoonPalette,
    cx: &App,
) -> AnyElement {
    // Chrome belongs to MoonPopover; a second surface here would double the popup's background.
    // Every title, caption, and checkbox label here is prose, so the popup flips to the UI face
    // on its own root rather than inheriting the monitor root's mono.
    v_flex()
        .id("profit-monitor-settings-popup")
        .w_full()
        .font_family(design::ui_font())
        .gap(design::ui_px(cx, 8.0))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .child(popup_title(
                    t!("profit_monitor.settings.title"),
                    palette,
                    cx,
                ))
                .child(popup_close_button("profit-monitor-settings-close", {
                    let view = view.clone();
                    move |_, _window, app: &mut App| {
                        view.update(app, |this, cx| this.close_settings(cx));
                    }
                })),
        )
        .child(PreferenceGroups { prefs, view })
        .into_any_element()
}

/// Defer sizing until the popover has a window, so the last group stays reachable.
#[derive(IntoElement)]
struct PreferenceGroups {
    prefs: MonitorPrefs,
    view: Entity<ProfitMonitorView>,
}

impl RenderOnce for PreferenceGroups {
    /// Keep the title, popover padding and window margins outside the scrolling region.
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        const AROUND_SECTIONS_H: f32 = 64.0;
        let room = window.viewport_size().height - design::ui_px(cx, AROUND_SECTIONS_H);
        v_flex()
            .id("profit-monitor-settings-groups")
            .debug_selector(|| "profit-monitor-settings-groups".into())
            .w_full()
            .max_h(room.max(px(0.0)))
            .overflow_y_scroll()
            .gap(design::ui_px(cx, 8.0))
            .children(
                [
                    ("profit-monitor-display", DISPLAY_GROUP),
                    ("profit-monitor-interaction", INTERACTION_GROUP),
                    ("profit-monitor-core-control", CORE_CONTROL_GROUP),
                ]
                .into_iter()
                .map(|(id, caption)| pref_group(id, caption, self.prefs, &self.view)),
            )
    }
}

/// Build one caption's group box from the rows of [`PREF_ROWS`] that name it.
///
/// The membership stays a property of the table — a new preference joins a group by naming it —
/// while the group itself keeps a literal id, like every other settings popup in the terminal.
///
/// Args:
///     id: Stable element identity of the group box.
///     caption: Locale key shared by the rows that belong here, and the group's own title.
///     prefs: Values the checkboxes display.
///     view: Monitor entity receiving the edits.
///
/// Returns:
///     The group box with one compact checkbox per matching row, in table order.
fn pref_group(
    id: &'static str,
    caption: &'static str,
    prefs: MonitorPrefs,
    view: &Entity<ProfitMonitorView>,
) -> MoonGroupBox {
    popup_group(id, t!(caption).to_string()).children(
        PREF_ROWS
            .iter()
            .enumerate()
            .filter(|(_, row)| row.group == caption)
            .map(|(index, row)| {
                let target = view.clone();
                MoonCheckbox::new(SharedString::from(format!(
                    "profit-monitor-pref-{}",
                    row.id
                )))
                .label(t!(row.label).to_string())
                .checked((row.read)(&prefs))
                .on_change(move |checked: &bool, _window, app| {
                    let checked = *checked;
                    target.update(app, |this, cx| {
                        this.write_pref(&PREF_ROWS[index], checked, cx)
                    });
                })
                .into_any_element()
            }),
    )
}
