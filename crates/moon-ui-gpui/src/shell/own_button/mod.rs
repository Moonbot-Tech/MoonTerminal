//! Labels, target validation and dispatch shared by every user-defined button.

pub(crate) mod action;
mod run;
mod slots;
mod state;

pub(crate) use slots::VisibleSlots;
pub(crate) use state::{Activation, ButtonState, CoinLabels};

use crate::Backend;
use gpui::{App, Entity, Window};
use moon_core::config::presets::library::Button;

/// Recheck the live library entry and dispatch the face from its registered window.
/// A deleted entry has no current button, so its caller must discard the callback.
pub(crate) fn run(
    button: &Button,
    activation: Activation,
    backend: &Entity<Backend>,
    window: &mut Window,
    cx: &mut App,
) {
    if button != &activation.button || !run::dispatch(&activation, backend, window, cx) {
        let current = ButtonState::resolve(button, &activation.group, backend.read(cx));
        activation.refused(current.activation.as_ref(), current.reason, cx);
    }
    window.refresh();
}

/// At each step a key supplies its own context (repeat, aim, or window fallback).
/// A button carries the same activation through every step and never gets a key fallback.
#[derive(Clone, Copy)]
pub(crate) enum Origin<'a, K = ()> {
    Key(K),
    Button(&'a Activation),
}

impl<K> From<K> for Origin<'_, K> {
    /// Existing pointer gestures follow the key route, including its scope and hover checks.
    fn from(key: K) -> Self {
        Self::Key(key)
    }
}

impl<'a, K> Origin<'a, K> {
    /// Never even look up a key's target when a rendered button supplied an address.
    pub(crate) fn map_key<T>(self, read: impl FnOnce(K) -> T) -> Origin<'a, T> {
        match self {
            Self::Key(key) => Origin::Key(read(key)),
            Self::Button(activation) => Origin::Button(activation),
        }
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(in crate::shell) use tests::rows;
