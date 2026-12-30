//! Keep a held gesture and its real release in the coordinate system of its press.

use std::{cell::Cell, rc::Rc};

use gpui::{App, Entity, MouseButton, NavigationDirection, WindowId};

use super::Look;
use crate::Backend;

/// A workspace shares one look with its other windows and with observers outside any window.
/// While pressed, a new choice stays in the backend until the owning window releases it.
#[derive(Default)]
pub(crate) struct Hold {
    pressed: Cell<Option<(WindowId, u8)>>,
    shown: Cell<Look>,
    waiting: Cell<bool>,
}

/// A chord ends only after all of its buttons are up.
fn button_bit(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 1,
        MouseButton::Right => 2,
        MouseButton::Middle => 4,
        MouseButton::Navigate(NavigationDirection::Back) => 8,
        MouseButton::Navigate(NavigationDirection::Forward) => 16,
    }
}

impl Hold {
    /// Keep a newer request reversible while a gesture is still in progress.
    pub(super) fn resolve(&self, requested: Look) -> Look {
        if self.pressed.get().is_some() {
            self.waiting.set(requested != self.shown.get());
            return self.shown.get();
        }
        self.shown.set(requested);
        requested
    }

    /// The press belongs to its actual host, even if a different host gets a move first.
    pub(crate) fn press(&self, id: WindowId, button: MouseButton) {
        let buttons = self
            .pressed
            .get()
            .filter(|(owner, _)| *owner == id)
            .map_or(0, |(_, buttons)| buttons);
        self.pressed.set(Some((id, buttons | button_bit(button))));
    }

    /// A mouse-up still has to bubble to the order, figure or divider before the zoom can change.
    /// No notification is sent for an ordinary release.
    pub(crate) fn release(
        self: &Rc<Self>,
        id: WindowId,
        button: Option<MouseButton>,
        backend: &Entity<Backend>,
        cx: &mut App,
    ) {
        let Some((owner, buttons)) = self.pressed.get() else {
            return;
        };
        if owner != id || buttons == 0 {
            return;
        }
        let remaining = button.map_or(0, |button| buttons & !button_bit(button));
        if remaining != 0 {
            self.pressed.set(Some((id, remaining)));
            return;
        }
        if !self.waiting.get() {
            self.pressed.set(None);
            return;
        }
        // The release handler itself can still ask the backend for chart colours.
        self.pressed.set(Some((id, 0)));
        let hold = self.clone();
        let backend = backend.downgrade();
        cx.defer(move |cx| {
            if hold.pressed.get() == Some((id, 0)) {
                hold.pressed.set(None);
                if hold.waiting.replace(false) {
                    let _ = backend.update(cx, |_, cx| cx.notify());
                }
            }
        });
    }

    /// A closed host cannot receive a release. Return whether the surviving windows
    /// should apply a pending look, even if a detached view is retained for repinning.
    pub(crate) fn closed(&self, id: WindowId) -> bool {
        if self.pressed.get().is_some_and(|(owner, _)| owner == id) {
            self.pressed.set(None);
            return self.waiting.replace(false);
        }
        false
    }
}
