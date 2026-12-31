//! A controlled header popup has one owner even if the same button occurs in several strips.
//! GPUI keeps the mount alive only while that instance is present in the painted element path.

use std::{cell::RefCell, collections::HashMap};

use gpui::{
    AnyElement, App, Bounds, Context, Entity, EntityId, Pixels, SharedString, WeakEntity, Window,
};
use moon_core::{config::presets::sections::bars::BarId, session::CoreId};
use moon_ui::MoonPalette;

use super::Shell;
use crate::chrome::controls::PopupAnchor;

/// A manual strategy's settings and its slot menu are mutually exclusive.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Popup {
    Core,
    Market,
    Gear,
    Strategy,
    Quiet,
    Ticker,
}

/// Only an actually mounted face owns this entity. Its host may replay a cached panel
/// even while the parent shell is already painting new settings.
struct Mount {
    anchor: RefCell<PopupAnchor>,
    row: BarId,
}

/// Each kind already has a single set of editors in the shell. Track their owners separately.
#[derive(Default)]
pub(in crate::shell) struct Places {
    active: HashMap<Popup, WeakEntity<Mount>>,
    /// Keep a shortcut's temporary trigger mounted until its own settings draft closes.
    pub(in crate::shell) pin_gear: bool,
    /// The first mounted copy consumes the chart or coin menu's request.
    pub(in crate::shell) focus_blacklist: bool,
    /// Exact height of an unchanged cached row, including any mandatory continuation.
    pub(in crate::shell) lines: usize,
}

impl Places {
    /// The focused popup may paint outside its parent, as with the ticker search layer.
    pub(in crate::shell) fn in_menu(&self, keys: &[SharedString], cx: &App) -> bool {
        self.active
            .values()
            .filter_map(WeakEntity::upgrade)
            .any(|mount| keys.contains(&mount.read(cx).anchor.borrow().key))
    }

    /// Only a ticker on the header itself can use the original header's popup inset.
    pub(in crate::shell) fn ticker(&self, cx: &App) -> Option<(Bounds<Pixels>, bool)> {
        let mount = self.active.get(&Popup::Ticker)?.upgrade()?;
        let trigger = mount.read(cx);
        Some((
            trigger.anchor.borrow().bounds.get()?,
            trigger.row == BarId::Header,
        ))
    }

    /// Only dock panels cache their contents independently of the shell. Its header and
    /// toolbar are keyed regions whose notifications feed directly back to the shell.
    pub(in crate::shell) fn repaint_active(&self, cx: &mut Context<Shell>) {
        for mount in self.active.values().filter_map(WeakEntity::upgrade) {
            if !matches!(mount.read(cx).row, BarId::Header | BarId::Trading) {
                App::notify(cx, mount.entity_id());
            }
        }
    }

    /// A mounted gear can still be waiting for its core configuration to seed the editor.
    pub(in crate::shell) fn needs_gear(&self) -> bool {
        self.focus_blacklist && !self.active.contains_key(&Popup::Gear)
    }

    /// A delayed dismissal from a previous incarnation must not close the new one.
    fn owns(&self, kind: Popup, id: EntityId) -> bool {
        self.active
            .get(&kind)
            .is_some_and(|owner| owner.entity_id() == id)
    }
}

/// A preview or detached group can still show a face without access to the shell's editors.
#[derive(Clone, Default)]
pub(crate) struct Place {
    owner: Option<(Entity<Shell>, Popup, WeakEntity<Mount>)>,
    detached: bool,
}

/// Only the active copy receives the body of an open popup.
#[derive(Default)]
pub(crate) struct State {
    pub open: bool,
    pub content: Option<AnyElement>,
    pub menu: Option<(CoreId, usize)>,
}

impl Place {
    /// Run after the row is measured and its shell lease has ended. A discarded variant cannot
    /// take ownership from the face that actually made it onto the row.
    pub(crate) fn mount(
        owner: Option<Entity<Shell>>,
        kind: Popup,
        anchor: PopupAnchor,
        row: BarId,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut App,
    ) -> (Self, State) {
        let Some(owner) = owner else {
            return (
                Self {
                    owner: None,
                    detached: true,
                },
                State::default(),
            );
        };
        let handle = window.window_handle();
        let key = SharedString::from(format!("{}:{kind:?}:{}", anchor.key, owner.entity_id()));
        // Keyed state already notifies its host. The header region itself belongs to Shell,
        // so subscribing the trigger to that same Shell would cause a notification cycle.
        let mounted = window.use_keyed_state(key, cx, |_, cx| {
            let weak = owner.downgrade();
            let id = cx.entity_id();
            cx.on_release(move |_: &mut Mount, app| {
                app.defer(move |app| {
                    let Some(owner) = weak.upgrade() else { return };
                    if owner.read(app).header_places.owns(kind, id) {
                        let _ = handle.update(app, |_, window, cx| {
                            owner.update(cx, |s, cx| {
                                if s.header_places.owns(kind, id) {
                                    s.header_places.active.remove(&kind);
                                    s.retire_header_popup(kind, window, cx);
                                }
                            });
                        });
                    }
                });
            })
            .detach();
            Mount {
                anchor: RefCell::new(anchor.clone()),
                row,
            }
        });
        let previous = mounted.read(cx).anchor.replace(anchor.clone()).bounds.get();
        let state = owner.update(cx, |s, cx| {
            if !s.header_popup_open(kind) {
                s.header_places.active.remove(&kind);
                return State::default();
            }
            // An action can open settings without a click. In that case the first visible
            // trigger claims the request. Never transfer an existing request between copies.
            let active = s
                .header_places
                .active
                .entry(kind)
                .or_insert_with(|| mounted.downgrade());
            if active.entity_id() != mounted.entity_id() {
                return State::default();
            }
            if kind == Popup::Ticker {
                let weak = cx.weak_entity();
                window.on_next_frame(move |_, cx| {
                    if anchor.bounds.get() != previous {
                        let _ = weak.update(cx, |_, cx| cx.notify());
                    }
                });
            }
            State {
                open: match kind {
                    Popup::Strategy => s.strat_slots_open,
                    _ => true,
                },
                menu: s.strat_slot_menu,
                content: match kind {
                    Popup::Gear => Some(s.core_settings_popup_content(p, window, cx)),
                    Popup::Quiet => Some(s.quiet_settings_content(p, cx)),
                    _ => None,
                },
            }
        });
        (
            Self {
                owner: Some((owner, kind, mounted.downgrade())),
                detached: false,
            },
            state,
        )
    }

    /// A preview has its own click shield and retains the original enabled appearance.
    pub(crate) fn disabled(&self) -> bool {
        self.detached
    }

    /// The trigger of a slot can vanish inside a strategy that stays mounted.
    pub(crate) fn retire(&self, window: &mut Window, cx: &mut App) {
        if let Some((_, kind, _)) = &self.owner {
            self.update(false, cx, |s, cx| s.retire_header_popup(*kind, window, cx));
        }
    }

    /// Only callbacks that construct actual menu items need the underlying entity.
    pub(crate) fn shell(&self) -> Option<&Entity<Shell>> {
        self.owner.as_ref().map(|(shell, _, _)| shell)
    }

    /// Let the existing shell actions seed, commit or discard their own editors as before.
    pub(crate) fn update(
        &self,
        opening: bool,
        cx: &mut App,
        change: impl FnOnce(&mut Shell, &mut Context<Shell>),
    ) {
        let Some((owner, kind, mount)) = &self.owner else {
            return;
        };
        if mount.upgrade().is_none() {
            return;
        }
        owner.update(cx, |s, cx| {
            if opening {
                s.header_places.active.insert(*kind, mount.clone());
            } else if !s.header_places.owns(*kind, mount.entity_id()) {
                return;
            }
            change(s, cx);
            gpui::App::notify(cx, mount.entity_id());
            if !s.header_popup_open(*kind) {
                s.header_places.active.remove(kind);
            }
        });
    }
}

impl Shell {
    /// The original flags remain the authority for Escape, preset changes and external requests.
    fn header_popup_open(&self, kind: Popup) -> bool {
        match kind {
            Popup::Core => self.header_core_selector_open,
            Popup::Market => self.header_market_open,
            Popup::Gear => self.core_settings_open,
            Popup::Quiet => self.quiet_settings_open,
            Popup::Strategy => self.strat_slots_open || self.strat_slot_menu.is_some(),
            Popup::Ticker => self.ticker_popup_open,
        }
    }

    /// Removal has no MoonPopover close event. Settle the same editors that a dismissal would.
    fn retire_header_popup(&mut self, kind: Popup, window: &mut Window, cx: &mut Context<Self>) {
        if !self.header_popup_open(kind) {
            return;
        }
        match kind {
            Popup::Core => self.set_header_core_selector_open(false, cx),
            Popup::Market => self.set_header_market_open(false, cx),
            Popup::Gear => self.set_core_settings_open(false, window, cx),
            Popup::Quiet => self.set_quiet_settings_open(false, window, cx),
            Popup::Strategy => {
                self.set_strat_slots_open(false);
                cx.notify();
            }
            Popup::Ticker => {
                self.close_ticker_popup(cx);
                crate::hotkeys::release_field_focus(&self.ticker_input, window, cx);
            }
        }
        if matches!(kind, Popup::Gear | Popup::Quiet | Popup::Strategy) {
            window.blur();
        }
    }
}
