//! The ONE "apply to other tabs" mechanism, shared by every chart popup that has the button.
//!
//! Each popup used to carry its own copy of the same walk — apply to Main, apply to every Add,
//! Custom and detached stack, write each one's `charts.json` spec — differing only in WHICH values
//! travelled. The values are already expressible as [`StackSetting`], which knows both how to reach
//! a stack and how to write itself to a spec, so a press is fully described by [`ApplyAll`]: the
//! values, the optional X scale that rides along with the candle popup's, WHICH kinds of tab it
//! addresses, and whether it sets those kinds' DEFAULTS or just writes their tabs.
//!
//! # Setting a default
//!
//! The press used to do two things at once: copy the values into every tab in the group AND
//! overwrite the one global default. That fusion is why the main chart needed a rule of its own —
//! it follows the default live, so overwriting the default changed Main as surely as editing it,
//! and a press from anywhere else had to freeze Main first to stop it.
//!
//! Split apart, both halves get simpler. A press does one of three things ([`ApplyMode`]):
//!
//! - **sets the default** for the kinds it names — which also CLEARS the override of every tab of
//!   those kinds, open or closed, so they follow the new default rather than each keeping a frozen
//!   copy of it. A later change of that default reaches them again; copying, which is what the old
//!   press did, was a one-way ticket.
//! - **resets the default** of those kinds to the set the terminal ships, clearing the same
//!   overrides — the only way back to a shipped set once a default has been stored over it, and
//!   the reason it is a press rather than a per-tab button: the value it removes is per KIND.
//! - **writes the values** into the tabs of those kinds as their own overrides. This is what the ⚙
//!   layout popup does, because its values have no default to set: they are per-tab only.
//!
//! # Reaching the other windows
//!
//! A group's tab strip owns only its own stacks. Defaults are global, so clearing overrides has to
//! reach every group window — done by [`ClearDefaults`], which the pressing strip leaves on Backend
//! and every strip drains, its own included. Detached windows cannot walk the group at all, so
//! their press travels the other way, as [`ApplyAllRequest`] for their group's strip to perform.

use gpui::*;
use moon_core::config::ChartTabKind;

use super::common::{GlobalSlot, LayoutPopupSnapshot, StackSetting, set_stack_setting};
use crate::persistence::chart_persist::{ChartTabSpec, StackOrientation};
use moon_core::config::ChartBucket;

/// Which of the tab kinds a press addresses.
///
/// A set rather than one kind: the reader who wants the main chart and the windows to agree says so
/// with two ticks, and the popup that offers the ticks is the same one for every setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct KindTargets([bool; ChartTabKind::ALL.len()]);

impl KindTargets {
    /// The set holding just this kind — what a press starts as, its own kind ticked.
    pub(crate) fn only(kind: ChartTabKind) -> Self {
        let mut out = Self::default();
        out.set(kind, true);
        out
    }

    pub(crate) fn has(self, kind: ChartTabKind) -> bool {
        self.0[Self::index(kind)]
    }

    pub(crate) fn set(&mut self, kind: ChartTabKind, on: bool) {
        self.0[Self::index(kind)] = on;
    }

    /// Whether the press addresses anything at all. An empty set is a press that does nothing, and
    /// the popup disables its button rather than performing one.
    pub(crate) fn any(self) -> bool {
        self.0.iter().any(|on| *on)
    }

    /// Stable slot of a kind in the target set, and in the counts beside it.
    pub(crate) fn index(kind: ChartTabKind) -> usize {
        match kind {
            ChartTabKind::Main => 0,
            ChartTabKind::AddTo => 1,
            ChartTabKind::Compare => 2,
            ChartTabKind::Trade => 3,
        }
    }
}

/// What a press does with the values it carries.
///
/// Only a setting that HAS a default can be addressed by the two default modes, which
/// [`StackSetting::global_slot`] answers — so a press cannot name a default and a value that
/// disagree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ApplyMode {
    /// Write the values into the tabs of the targeted kinds, as their own overrides.
    Tabs,
    /// Store the values as those kinds' defaults, dropping the overrides that hid them.
    SetDefault,
    /// Put those kinds' defaults back to the shipped set, dropping the same overrides.
    ///
    /// Carries the SLOTS rather than riding on the press's values, which it would only read the
    /// slots out of: a reset lands on what the terminal ships, so a value it carried could only be
    /// noise — and the whole caption configuration is over six kilobytes, copied on every render of
    /// the row that offers the button.
    ResetDefault(Vec<GlobalSlot>),
}

/// One press: what to write, where it lands, and what it does there.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ApplyAll {
    /// Values the press carries, applied in this order.
    pub values: Vec<StackSetting>,
    /// Window X scale copied along with the values, and stored per group for new charts. Only the
    /// candle popup sends one; `None` leaves every target's scale alone.
    pub x_ppm: Option<f32>,
    /// Which kinds of tab the press addresses.
    pub targets: KindTargets,
    /// What the press does with its values.
    pub mode: ApplyMode,
}

/// A detached window's press, queued through Backend for its group's tab strip to perform.
///
/// Detached hosts own one panel and no group stacks, so they cannot walk the targets themselves.
pub(crate) struct ApplyAllRequest {
    /// Group whose tab strip must perform the walk.
    pub group: String,
    pub apply: ApplyAll,
}

/// How many default-setting presses the queue remembers.
///
/// Far above what any sequence of presses produces — the drain that can queue several at once
/// handles one detached window's popups — and bounded because a window that has not observed
/// Backend in that long has bigger problems than a stale override.
const CLEAR_QUEUE_KEEP: usize = 64;

/// A default-setting press, for every group window to drop the matching overrides from its stacks.
///
/// Defaults are global while stacks are not: the pressing strip can clear its own tabs and every
/// stored spec, but a live stack in another window holds its override in memory and would keep
/// drawing it — and re-persist it on its next write. This is what tells that window.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ClearDefaults {
    /// Kinds whose tabs must drop their override.
    pub targets: KindTargets,
    /// Settings to drop. Only these: a caption default must not clear anyone's candles.
    pub slots: Vec<GlobalSlot>,
}

/// Clear one setting on a spec, and report whether the spec actually held it.
fn clear_spec_slot(slot: GlobalSlot, spec: &mut ChartTabSpec) -> bool {
    match slot {
        GlobalSlot::CandleView => spec.candle_view.take().is_some(),
        GlobalSlot::Graphics => spec.chart_graphics.take().is_some(),
        GlobalSlot::Labels => spec.chart_labels.take().is_some(),
    }
}

/// Whether a spec holds its own value for this setting.
fn spec_holds_slot(slot: GlobalSlot, spec: &ChartTabSpec) -> bool {
    match slot {
        GlobalSlot::CandleView => spec.candle_view.is_some(),
        GlobalSlot::Graphics => spec.chart_graphics.is_some(),
        GlobalSlot::Labels => spec.chart_labels.is_some(),
    }
}

/// The kind a STORED tab is, from what its spec records.
///
/// The live stack is the authority for a tab that is open — it knows the lock that was just clicked
/// — and this is for the ones that are not: a closed tab whose override would otherwise outlive the
/// default it is supposed to follow and come back on the next launch.
pub(crate) fn spec_kind(spec: &ChartTabSpec) -> ChartTabKind {
    ChartTabKind::of(spec.detached.is_some(), spec.compare_anchor.is_some())
}

/// The settings the press can set a default for, in its own order.
fn pressed_slots(values: &[StackSetting]) -> Vec<GlobalSlot> {
    values.iter().filter_map(|v| v.global_slot()).collect()
}

impl super::ChartTabs {
    /// Perform one press: see [`ApplyAll`].
    pub(super) fn apply_all(&mut self, apply: ApplyAll, cx: &mut Context<Self>) {
        if !apply.targets.any() {
            return;
        }
        for other in self.peer_strips(cx) {
            other.update(cx, |peer, cx| {
                if apply.mode == ApplyMode::Tabs {
                    peer.write_into_kinds(apply.clone(), cx);
                } else {
                    peer.apply_x_ppm(&apply, cx);
                    if apply.mode == ApplyMode::SetDefault {
                        let mut local = apply.clone();
                        local.x_ppm = None;
                        local.values.retain(|v| v.global_slot().is_none());
                        if !local.values.is_empty() {
                            peer.write_into_kinds(local, cx);
                        }
                    }
                }
                cx.notify();
            });
        }
        match apply.mode {
            ApplyMode::SetDefault | ApplyMode::ResetDefault(_) => self.set_kind_defaults(apply, cx),
            ApplyMode::Tabs => self.write_into_kinds(apply, cx),
        }
        cx.notify();
    }

    /// Store the pressed values as the targeted kinds' defaults — or put those defaults back to the
    /// shipped set — and drop the overrides that hid them either way.
    ///
    /// One path for both because everything AFTER the layout write is the same act: a stored
    /// override outlives whichever way the default moved, and a window that never heard about the
    /// press keeps drawing the value it holds. Splitting them would have duplicated that, and the
    /// copy left behind is where the next half-fix lives.
    fn set_kind_defaults(&mut self, apply: ApplyAll, cx: &mut Context<Self>) {
        let slots = match &apply.mode {
            ApplyMode::ResetDefault(slots) => slots.clone(),
            _ => pressed_slots(&apply.values),
        };
        if slots.is_empty() {
            // Nothing storable, but the candle popup's X scale still travels: it has no default of
            // its own and rides along with the press.
            self.apply_x_ppm(&apply, cx);
            return;
        }
        let reset = matches!(apply.mode, ApplyMode::ResetDefault(_));
        let targets = apply.targets;
        self.backend.update(cx, |b, bcx| {
            let mut moved = false;
            match reset {
                true => {
                    // In `RESET_ORDER`, which puts Main first for the reason stated there.
                    for kind in ChartTabKind::RESET_ORDER
                        .into_iter()
                        .filter(|k| targets.has(*k))
                    {
                        for slot in &slots {
                            moved |= slot.reset_default(&mut b.layout, kind);
                        }
                    }
                }
                false => {
                    for kind in ChartTabKind::ALL.into_iter().filter(|k| targets.has(*k)) {
                        for value in &apply.values {
                            if let Some(slot) = value.global_slot() {
                                moved |= slot.write_default(&mut b.layout, kind, value.clone());
                            }
                        }
                    }
                }
            }
            // Every stored tab of a targeted kind, in EVERY group: an override that outlived this
            // press would come back on the next launch, ahead of the default just set.
            let mut specs_changed = false;
            for spec in b.chart_specs.iter_mut() {
                if !targets.has(spec_kind(spec)) {
                    continue;
                }
                for slot in &slots {
                    specs_changed |= clear_spec_slot(*slot, spec);
                }
            }
            super::blocks::clear_views(b, targets, &slots, bcx);
            if moved {
                b.layout_dirty = true;
            }
            if specs_changed {
                b.chart_specs_dirty = true;
            }
            // Broadcast even when nothing moved in the file: another window's LIVE stack can still
            // be holding an override of its own, and dropping that is the point of the press.
            b.chart_defaults_rev = b.chart_defaults_rev.wrapping_add(1);
            let rev = b.chart_defaults_rev;
            b.chart_defaults_clear
                .push_back((rev, ClearDefaults { targets, slots }));
            while b.chart_defaults_clear.len() > CLEAR_QUEUE_KEEP {
                b.chart_defaults_clear.pop_front();
            }
            // Charts in other group windows follow these defaults and are not walked here; every
            // chart panel observes Backend, and this is what makes them re-read.
            bcx.notify();
        });
        // Including this strip's own stacks, through the same path every other window takes.
        self.drain_default_clears(cx);
        // A pressed value with no default of its own — the graphics popup's two order-book
        // checkboxes — is written into the addressed tabs instead, as a tab-only press would. A
        // reset carries none: it puts DEFAULTS back, and those two have no default to put back.
        if !reset {
            let tab_values: Vec<StackSetting> = apply
                .values
                .iter()
                .filter(|v| v.global_slot().is_none())
                .cloned()
                .collect();
            if !tab_values.is_empty() {
                self.write_into_kinds(
                    ApplyAll {
                        values: tab_values,
                        x_ppm: None,
                        targets,
                        mode: ApplyMode::Tabs,
                    },
                    cx,
                );
            }
        }
        // A reset carries no scale to begin with — `x_ppm` is what the popup SHOWS, and a press
        // that removes stored values has nothing to spread — so this is a no-op for one.
        self.apply_x_ppm(&apply, cx);
    }

    /// Write the pressed values into the tabs of the targeted kinds, as their own overrides.
    fn write_into_kinds(&mut self, apply: ApplyAll, cx: &mut Context<Self>) {
        self.write_tab_values(
            true,
            |_, kind| apply.targets.has(kind).then_some(apply.values.as_slice()),
            cx,
        );
        self.apply_x_ppm(&apply, cx);
    }

    /// Share the popup's runtime and spec updates. Presets restrict the walk to the
    /// strip, even for comparisons that can also live in detached windows.
    pub(super) fn write_tab_values<V: AsRef<[StackSetting]>>(
        &mut self,
        include_detached: bool,
        values_for: impl Fn(bool, ChartTabKind) -> Option<V>,
        cx: &mut Context<Self>,
    ) {
        if let Some(requested) = values_for(true, self.main.read(cx).default_kind()) {
            // Filtered per TARGET, not once for the press: a value can mean something on one
            // addressed tab and nothing on the next, and writing it where it means nothing leaves a
            // setting in the spec that the tab's own popup does not show and cannot clear.
            let mut values = applicable(requested.as_ref(), true, false);
            // And by a fact `applies_to` cannot see: Main draws its cap only while its detect
            // switch is on. Judged AFTER this press — a press from Main carries the switch itself
            // — so a cap never lands on a Main whose popup would then hide it.
            let main_detects = values
                .iter()
                .find_map(|v| match v {
                    StackSetting::MainDetects(on) => Some(*on),
                    _ => None,
                })
                .unwrap_or_else(|| self.main.read(cx).main_detects_on());
            if !main_detects {
                values.retain(|v| !matches!(v, StackSetting::MaxCharts(..)));
            }
            self.main.update(cx, |s, c| {
                for v in &values {
                    set_stack_setting!(s, c, v.clone());
                }
            });
            if include_detached {
                self.remember_values(&self.host, 0, None, &values, cx);
            }
            self.upsert_spec(cx, 0, &ChartBucket::Shared, |s| {
                for v in &values {
                    v.clone().write_spec(s);
                }
            });
        }
        let stacks = if include_detached {
            self.group_stacks(cx)
        } else {
            self.add.iter().chain(&self.custom).cloned().collect()
        };
        for (num, bucket, stack) in stacks {
            let Some(requested) = values_for(false, stack.read(cx).default_kind()) else {
                continue;
            };
            let origin = self.setting_origin(num, &bucket, &stack, cx);
            let values = applicable(
                requested.as_ref(),
                false,
                self.is_custom_tab(&origin, num, &bucket, cx),
            );
            stack.update(cx, |s, c| {
                for v in &values {
                    set_stack_setting!(s, c, v.clone());
                }
            });
            if include_detached {
                self.remember_values(&origin, num, Some(&stack), &values, cx);
            }
            super::common::upsert_spec(
                &self.backend,
                &self.group,
                &origin,
                num,
                &bucket,
                cx,
                move |s| {
                    for v in &values {
                        v.clone().write_spec(s);
                    }
                },
            );
        }
    }

    /// A window held for another strip must be addressed by the actual stack.
    fn setting_origin(
        &self,
        num: u32,
        bucket: &ChartBucket,
        stack: &Entity<super::AddChartStack>,
        cx: &App,
    ) -> String {
        if stack.read(cx).detached {
            stack.read(cx).origin_host.clone()
        } else {
            self.stack_origin(num, bucket, cx).to_owned()
        }
    }

    /// Keep a block's view in sync when the press came from another strip.
    fn remember_values(
        &self,
        origin: &str,
        num: u32,
        stack: Option<&Entity<super::AddChartStack>>,
        values: &[StackSetting],
        cx: &mut Context<Self>,
    ) {
        if super::blocks::chart(self.backend.read(cx), &self.group, origin).is_none() {
            return;
        }
        let current = self.view_for_stack(stack, cx);
        self.backend.update(cx, |b, c| {
            for value in values {
                super::blocks::remember_setting(b, &self.group, origin, num, &current, value, c);
            }
        });
    }

    /// Copy the candle popup's X scale, when it sent one, to the targeted stacks and the stored
    /// per-group value new charts inherit.
    fn apply_x_ppm(&mut self, apply: &ApplyAll, cx: &mut Context<Self>) {
        let Some(ppm) = apply.x_ppm else {
            return;
        };
        let targets = apply.targets;
        if targets.has(self.main.read(cx).default_kind()) {
            self.main.update(cx, |s, c| s.apply_x_ppm(ppm, c));
        }
        for (num, bucket, stack) in self.add.iter().chain(&self.custom).chain(&self.detached) {
            if targets.has(stack.read(cx).default_kind()) {
                stack.update(cx, |s, c| s.set_x_ppm(Some(ppm), true, c));
                if stack.read(cx).detached {
                    let origin = stack.read(cx).origin_host.clone();
                    super::common::upsert_spec(
                        &self.backend,
                        &self.group,
                        &origin,
                        *num,
                        bucket,
                        cx,
                        |s| s.x_ppm = Some(ppm),
                    );
                }
            }
        }
        if !targets.has(ChartTabKind::Main) {
            return;
        }
        let group = self.group.clone();
        self.backend.update(cx, |b, _| {
            // Store the scale for THIS group and every known group window so their new charts
            // inherit it. Live windows of other groups update their own charts separately.
            b.layout.chart_x_ppm_by_group.insert(group, ppm);
            let groups: Vec<String> = b.layout.groups.keys().cloned().collect();
            for g in groups {
                b.layout.chart_x_ppm_by_group.insert(g, ppm);
            }
            b.layout_dirty = true;
        });
    }

    /// Drop the overrides a default-setting press cleared, from THIS strip's own stacks.
    ///
    /// Called from the backend observer in every group window, the pressing one included: a stack
    /// holds its override in memory, and a window that never heard about the press would go on
    /// drawing it and write it back on its next persist.
    pub(super) fn drain_default_clears(&mut self, cx: &mut Context<Self>) {
        let seen = self.last_defaults_rev;
        let pending: Vec<ClearDefaults> = {
            let b = self.backend.read(cx);
            if b.chart_defaults_rev == seen {
                // The common case by a wide margin: this runs from the backend observer, so it is
                // on every notification of every group window.
                return;
            }
            b.chart_defaults_clear
                .iter()
                .filter(|(rev, _)| *rev > seen)
                .map(|(_, clear)| clear.clone())
                .collect()
        };
        self.last_defaults_rev = self.backend.read(cx).chart_defaults_rev;
        for clear in pending {
            self.apply_one_clear(&clear, cx);
        }
        cx.notify();
    }

    /// Apply one default-setting press to this strip's own stacks and their specs.
    fn apply_one_clear(&mut self, clear: &ClearDefaults, cx: &mut Context<Self>) {
        // The LIVE stack is the authority on what a tab is: the anchor lock is not persisted for
        // every kind of tab, so the spec pass — which reads the stored kind — can both miss a
        // locked tab and clear one it should not have. Both are repaired here.
        let main_kind = self.main.read(cx).default_kind();
        let main_held: Vec<(GlobalSlot, StackSetting)> = clear
            .slots
            .iter()
            .filter_map(|slot| slot.main_value(self.main.read(cx)).map(|v| (*slot, v)))
            .collect();
        if !main_held.is_empty() {
            match clear.targets.has(main_kind) {
                true => {
                    self.main.update(cx, |s, c| {
                        for (slot, _) in &main_held {
                            slot.clear_on_main(s, c);
                        }
                    });
                    // Main's stored override too, or it returns on the next launch ahead of the
                    // default this press just set.
                    self.upsert_spec(cx, 0, &ChartBucket::Shared, move |s| {
                        for (slot, _) in &main_held {
                            clear_spec_slot(*slot, s);
                        }
                    });
                }
                // Not addressed, but the spec pass may have cleared it by a stale stored kind:
                // write back what the live stack still holds.
                false => self.upsert_spec(cx, 0, &ChartBucket::Shared, move |s| {
                    for (_, value) in main_held {
                        value.write_spec(s);
                    }
                }),
            }
        }
        for (num, bucket, stack) in self.group_stacks(cx) {
            let kind = stack.read(cx).default_kind();
            let held: Vec<(GlobalSlot, StackSetting)> = clear
                .slots
                .iter()
                .filter_map(|slot| slot.stack_value(stack.read(cx)).map(|v| (*slot, v)))
                .collect();
            if held.is_empty() {
                // Nothing to drop, and nothing to write back. Skipping keeps the press from
                // CREATING a spec for a tab that never had one.
                continue;
            }
            let origin = self.setting_origin(num, &bucket, &stack, cx);
            match clear.targets.has(kind) {
                true => {
                    stack.update(cx, |s, c| {
                        for (slot, _) in &held {
                            slot.clear_on_stack(s, c);
                        }
                    });
                    super::common::upsert_spec(
                        &self.backend,
                        &self.group,
                        &origin,
                        num,
                        &bucket,
                        cx,
                        move |s| {
                            for (slot, _) in &held {
                                clear_spec_slot(*slot, s);
                            }
                        },
                    );
                }
                false => super::common::upsert_spec(
                    &self.backend,
                    &self.group,
                    &origin,
                    num,
                    &bucket,
                    cx,
                    move |s| {
                        for (_, value) in held {
                            value.write_spec(s);
                        }
                    },
                ),
            }
        }
    }

    /// Whether `(num, bucket)` is a CUSTOM tab — a set of markets its owner picked.
    ///
    /// Asked of both the strip and the spec: a custom tab torn off into a window has left
    /// `self.custom` for `self.detached`, where nothing distinguishes it from an ordinary
    /// AddToChart window except the market list its spec still carries.
    fn is_custom_tab(&self, origin: &str, num: u32, bucket: &ChartBucket, cx: &App) -> bool {
        if self.custom.iter().any(|(n, b, _)| *n == num && b == bucket) {
            return true;
        }
        self.backend
            .read(cx)
            .chart_specs
            .iter()
            .any(|s| s.matches(&self.group, origin, num, bucket) && s.custom_coins.is_some())
    }

    /// This group's stacks, wherever they live: Add tabs, custom tabs, detached windows.
    fn group_stacks(&self, _cx: &App) -> Vec<(u32, ChartBucket, Entity<super::AddChartStack>)> {
        self.add
            .iter()
            .chain(self.custom.iter())
            .chain(self.detached.iter())
            .map(|(n, b, p)| (*n, b.clone(), p.clone()))
            .collect()
    }
}

/// The values of a press that mean something on a tab described by these two facts.
///
/// One line, called at every target, so a setting that does not belong on a tab reaches neither its
/// stack nor its spec — see [`StackSetting::applies_to`] for why the popup's own visibility check
/// is not enough on its own.
fn applicable(values: &[StackSetting], is_main: bool, is_custom: bool) -> Vec<StackSetting> {
    values
        .iter()
        .filter(|v| v.applies_to(is_main, is_custom))
        .cloned()
        .collect()
}

/// How many stored tabs of each kind a press would overwrite, for the popup to state.
///
/// Counted from the SPECS rather than the open tabs: a tab with no override of its own follows the
/// default already and is not overwritten by a press that changes it, while a closed tab that holds
/// one is — and is exactly the surprise worth naming before the press. Free-standing because the
/// detached windows ask it too, and they own no group bookkeeping.
pub(super) fn override_counts(
    specs: &[ChartTabSpec],
    values: &[StackSetting],
) -> [usize; ChartTabKind::ALL.len()] {
    let slots = pressed_slots(values);
    // The trade window's slot stays at zero by construction: it owns no tab and therefore no spec
    // that could hold an override — it is absent from `ChartTabKind::TAB_KINDS`.
    let mut out = [0usize; ChartTabKind::ALL.len()];
    for spec in specs {
        if slots.iter().any(|slot| spec_holds_slot(*slot, spec)) {
            out[KindTargets::index(spec_kind(spec))] += 1;
        }
    }
    out
}

/// Build the ⚙ layout popup's value set from the source tab's settings.
///
/// The snapshot already carries every resolved layout value the popup shows; the ones that are not
/// in it — both mode heights, the price scale, and the detect cap — come from the source's fields,
/// because the popup edits those in text fields whose uncommitted contents are the source of truth.
///
/// Args:
///     snap: The source tab's resolved layout settings.
///     height_fit: Fit-mode slot extent, or `None` for the default.
///     height_scroll: Scroll-mode slot extent, or `None` for the default.
///     scale: Price scale, or `None` for Auto.
///     orientation: Source orientation, unresolved: `None` copies "no orientation named".
///     max_charts: Detect cap the press carries: `None` copies "follow the built-in default",
///         `Some(0)` copies "uncapped", any other number copies that cap.
///
/// Returns:
///     The values a ⧉ press on the layout popup copies, in application order. The caller keeps only
///     the ones its own tab actually has, through `LayoutPopupHost::applicable_here`.
pub(super) fn layout_values(
    snap: &LayoutPopupSnapshot,
    height_fit: Option<u16>,
    height_scroll: Option<u16>,
    scale: Option<f32>,
    orientation: Option<StackOrientation>,
    max_charts: Option<u16>,
    grid: (Option<u8>, Option<bool>, Option<u16>),
) -> Vec<StackSetting> {
    vec![
        StackSetting::Layout(Some(snap.mode), height_fit, height_scroll),
        StackSetting::Scale(scale),
        StackSetting::AutoPin(snap.auto_pin),
        StackSetting::Orientation(orientation),
        StackSetting::PriceAxis(snap.price_axis_pos),
        StackSetting::TimeAxis(snap.time_axis),
        StackSetting::LineLabels(snap.line_labels),
        StackSetting::CursorLabels(snap.cursor_labels),
        StackSetting::ArrivalFlash(snap.arrival_flash),
        StackSetting::ArrivalFrame(snap.arrival_core_color, snap.arrival_hold),
        StackSetting::MaxCharts(max_charts, snap.max_charts_evict),
        StackSetting::Grid(grid.0, grid.1, grid.2),
        StackSetting::MainDetects(snap.main_detects),
    ]
}

#[cfg(test)]
mod tests;
