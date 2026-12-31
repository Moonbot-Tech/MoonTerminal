//! Bind long-lived shell inputs to one mounted control, even inside a repeated strip.

use gpui::{
    App, Entity, EntityId, Global, InteractiveElement, IntoElement, KeyBinding, NoAction,
    ParentElement, SharedString, Styled, Window, div,
};
use moon_core::config::presets::sections::bars::{BarId, PlaceId};
use moon_ui::MoonInputState;

use crate::{Backend, chrome::controls::ControlHost, controls::TradeMetric, shell::Shell};

/// Keep owned identifiers only. The measuring row may be gone when the element is mounted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Address {
    key: SharedString,
    control: SharedString,
    row: BarId,
    place: PlaceId,
    count: Option<usize>,
}

impl Address {
    /// Repeated chart strips have the same item address but different host keys.
    pub(super) fn of(host: &ControlHost<'_>, control: &str) -> Self {
        Self {
            key: host.key(),
            control: control.to_owned().into(),
            row: host.row.clone(),
            place: PlaceId(host.place.to_owned()),
            count: host.count,
        }
    }
}

/// The frame's trigger identity and position in the stored list, before availability and fitting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TradePlace {
    address: Address,
    pub(crate) mount: EntityId,
    index: usize,
}

impl TradePlace {
    /// Two chart strips can display the same place. Only the matching host owns the input.
    pub(crate) fn key(&self) -> &SharedString {
        &self.address.key
    }

    /// Identify the trigger in its owner's fitted list before the widgets are mounted.
    pub(crate) fn id(&self) -> &PlaceId {
        &self.address.place
    }

    /// Header and toolbar are keyed by the shell. A chart or panel can replay independently.
    pub(crate) fn cached_mount(&self) -> Option<EntityId> {
        matches!(self.address.row, BarId::Chart | BarId::Panel(_)).then_some(self.mount)
    }

    /// A move, a return to native fit or a shorter strip may precede the next paint.
    pub(crate) fn current(&self, b: &Backend, group: &str, slot: Option<usize>) -> bool {
        let rows = b.bars(group);
        !rows.is_native(&self.address.row)
            && rows
                .row(&self.address.row)
                .get(self.index)
                .is_some_and(|item| {
                    item.place() == &self.address.place
                        && item.key() == self.address.control.as_ref()
                        && item.shown()
                        && slot.is_none_or(|ix| {
                            // A size strip can scroll through all six cells. A changed count
                            // invalidates its old interval before the next mount.
                            if item.key()
                                == moon_core::config::presets::sections::bars::controls::SIZES
                            {
                                item.count() == self.address.count
                                    && ix < moon_core::config::ORDER_SIZE_KEYS
                            } else {
                                item.count().is_some_and(|count| ix < count)
                            }
                        })
                })
    }

    /// A native or moved cell can lose access before the next paint, even if its own
    /// placement did not change. Check the same grant on click, scroll and text input.
    pub(crate) fn accepts_cell(
        place: Option<&Self>,
        b: &Backend,
        group: &str,
        index: usize,
        sell: bool,
    ) -> bool {
        use crate::hotkeys::HotkeyAction;
        let action = if sell {
            HotkeyAction::SellPreset(index)
        } else {
            HotkeyAction::OrderSize(index)
        };
        Self::matches(place, b, group, Some(index)) && !b.hotkey_silenced(group, action)
    }

    /// Native triggers have no placement watch. An edit to a different row leaves them live.
    pub(crate) fn matches(
        place: Option<&Self>,
        b: &Backend,
        group: &str,
        slot: Option<usize>,
    ) -> bool {
        match place {
            Some(p) => p.current(b, group, slot),
            None => b.bars(group).is_native(&BarId::Trading),
        }
    }
}

/// A programmatic or inherited edit has exactly one native strip.
#[derive(Clone)]
pub(crate) struct PresetCell {
    pub(crate) index: usize,
    pub(crate) place: Option<TradePlace>,
    /// A native strip can scroll to F6 even with three cells. Only a change to
    /// the configured count can remove that editor, never a width contraction.
    pub(crate) native_sizes: Option<usize>,
}

impl From<usize> for PresetCell {
    /// Native shortcuts already name the single unmodified strip.
    fn from(index: usize) -> Self {
        Self {
            index,
            place: None,
            native_sizes: None,
        }
    }
}

/// Keep Escape on the same input and shell route as an inline preset outside a popup.
pub(crate) struct PresetField;
impl Global for PresetField {}

impl PresetField {
    const CONTEXT: &str = "TradePresetField";

    /// Register once per application, even if several group windows share the keymap.
    /// The input's own deeper bindings still run before this excludes More's Cancel action.
    pub(crate) fn install(cx: &mut App) {
        if !cx.has_global::<Self>() {
            cx.bind_keys([KeyBinding::new("escape", NoAction {}, Some(Self::CONTEXT))]);
            cx.set_global(Self);
        }
    }

    /// Only the mounted input has this context, never a neighbouring popup or the menu itself.
    pub(in crate::controls) fn wrap(input: impl IntoElement) -> impl IntoElement {
        div().size_full().key_context(Self::CONTEXT).child(input)
    }
}

/// Only a painted placement may borrow the shell's field or dismiss its own editor.
#[derive(Clone)]
pub(in crate::controls) struct EditorHost {
    pub(in crate::controls) shell: Option<Entity<Shell>>,
    pub(in crate::controls) place: Option<TradePlace>,
}

impl From<Entity<Shell>> for EditorHost {
    /// The inherited toolbar has a single trigger of each kind.
    fn from(shell: Entity<Shell>) -> Self {
        Self {
            shell: Some(shell),
            place: None,
        }
    }
}

impl EditorHost {
    /// GPUI retains the watch across replay, then releases it on the first frame without
    /// this trigger. A late release from a previous mount cannot dismiss a replacement.
    pub(super) fn mounted(
        shell: Option<&Entity<Shell>>,
        address: Address,
        backend: &Entity<Backend>,
        group: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let index = backend
            .read(cx)
            .bars(group)
            .position(&address.row, address.place.as_str());
        let place = index.map(|index| {
            let weak = shell.map(Entity::downgrade);
            let watch = window.use_keyed_state((address.key.clone(), index), cx, move |w, cx| {
                let mount = cx.entity_id();
                if let Some(weak) = weak {
                    cx.on_release_in(w, move |_: &mut (), w, app| {
                        let _ = weak.update(app, |s, cx| s.release_trade_place(mount, w, cx));
                    })
                    .detach();
                }
            });
            TradePlace {
                address,
                mount: watch.entity_id(),
                index,
            }
        });
        Self {
            shell: shell.filter(|_| place.is_some()).cloned(),
            place,
        }
    }

    /// Replace a cell only on the segment that received the double-click.
    pub(super) fn inline(&self, sell: bool, cx: &App) -> Option<(usize, Entity<MoonInputState>)> {
        self.shell
            .as_ref()?
            .read(cx)
            .trade_input(sell, self.place.as_ref())
    }

    /// A metric's contents are built after the shell's render lease ends.
    pub(super) fn popup(&self, metric: TradeMetric, cx: &mut App) -> Option<gpui::AnyElement> {
        let shell = self.shell.as_ref()?;
        if !shell.read(cx).shows_metric(metric, self.place.as_ref()) {
            return None;
        }
        shell.update(cx, |s, cx| {
            s.open_metric_content(moon_ui::MoonPalette::active(cx), cx)
        })
    }

    /// Keep the native seed and validation path for both size and sell slots.
    pub(in crate::controls) fn edit(
        &self,
        index: usize,
        sell: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(shell) = &self.shell {
            let cell = PresetCell {
                place: self.place.clone(),
                ..index.into()
            };
            shell.update(cx, |s, cx| s.open_preset_edit(cell, sell, window, cx));
        }
    }
}
