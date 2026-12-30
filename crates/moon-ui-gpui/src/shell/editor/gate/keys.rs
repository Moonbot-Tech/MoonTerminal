//! A held command cannot cross the editor boundary, including through a focus change.

use std::{
    borrow::Cow,
    collections::HashMap,
    time::{Duration, Instant},
};

use gpui::WindowId;

/// X11 can split a synthetic release and press across two event batches. Keep this
/// shorter than a human re-press even when the real release arrives in another window.
const SPLIT_PAIR: Duration = Duration::from_millis(30);
/// Only an unreleased key can wait through X11's initial 500 ms delay.
const FIRST_REPEAT: Duration = Duration::from_millis(600);
/// Once the 25 Hz stream starts, a short break suffices to recover from a lost release.
const REPEAT_GAP: Duration = Duration::from_millis(100);

/// A shifted symbol and the repeat after releasing Shift belong to the same press.
fn physical(key: &str) -> Cow<'_, str> {
    let key = match key {
        "~" => "`",
        "!" => "1",
        "@" => "2",
        "#" => "3",
        "$" => "4",
        "%" => "5",
        "^" => "6",
        "&" => "7",
        "*" => "8",
        "(" => "9",
        ")" => "0",
        "_" => "-",
        "+" => "=",
        "{" => "[",
        "}" => "]",
        "|" => "\\",
        ":" => ";",
        "\"" => "'",
        "<" => ",",
        ">" => ".",
        "?" => "/",
        other => other,
    };
    crate::hotkeys::layout::us_letter(key).map_or(Cow::Borrowed(key), Cow::Owned)
}

/// A lost owner can no longer vouch for a key-up. Keep the last event for X11 repeats.
struct Spent {
    owner: Option<WindowId>,
    last: Instant,
    released: bool,
    repeated: bool,
}

/// Track keys independently. A repeat with a translated key name still needs a
/// live initial press. A release may arrive in a different terminal window.
#[derive(Default)]
pub(super) struct Keys {
    pub(super) watching: bool,
    spent: HashMap<String, Spent>,
    live: HashMap<String, WindowId>,
}

impl Keys {
    /// An editor or a covered target owns this press until a new physical gesture.
    pub(super) fn spend(&mut self, owner: WindowId, key: &str, now: Instant) {
        self.watching = true;
        let key = physical(key);
        self.live.remove(key.as_ref());
        let repeated = self
            .spent
            .get(key.as_ref())
            .is_some_and(|press| press.owner == Some(owner) && !press.released);
        self.spent.insert(
            key.into_owned(),
            Spent {
                owner: Some(owner),
                last: now,
                released: false,
                repeated,
            },
        );
    }

    /// X11 can omit a synthetic release entirely when it batches a repeat with
    /// the preceding release. Other platforms explicitly identify held key-downs.
    pub(super) fn blocks(
        &mut self,
        owner: WindowId,
        key: &str,
        held: bool,
        x11: bool,
        now: Instant,
    ) -> bool {
        let key = physical(key);
        if let Some(press) = self.spent.get_mut(key.as_ref()) {
            let elapsed = now.saturating_duration_since(press.last);
            let blocked = if press.released {
                (x11 || (!held && press.owner.is_some())) && elapsed <= SPLIT_PAIR
            } else if x11 {
                let gap = if press.repeated {
                    REPEAT_GAP
                } else {
                    FIRST_REPEAT
                };
                held || press.owner.is_some() || elapsed <= gap
            } else {
                false
            };
            if blocked {
                press.last = now;
                press.released = false;
                press.repeated = true;
                return true;
            }
        }
        if held {
            return !self.live.contains_key(key.as_ref());
        }
        self.spent.remove(key.as_ref());
        self.live.insert(key.into_owned(), owner);
        false
    }

    /// Keep a consumed key through the short release/press pair of an auto-repeat.
    pub(super) fn release(&mut self, key: &str, now: Instant) {
        let key = physical(key);
        self.live.remove(key.as_ref());
        if let Some(press) = self.spent.get_mut(key.as_ref()) {
            press.last = now;
            press.released = true;
        }
    }

    /// A release in another application may never reach this window.
    pub(super) fn activation(&mut self, owner: WindowId, active: bool) {
        if !active {
            self.closed(owner);
        }
    }

    /// Once the host loses focus or closes, another application may get the release.
    /// Bound the remaining unmarked repeats even if this window never regains focus.
    pub(super) fn closed(&mut self, owner: WindowId) {
        self.live.retain(|_, host| *host != owner);
        for press in self.spent.values_mut().filter(|p| p.owner == Some(owner)) {
            press.owner = None;
        }
    }
}

#[cfg(test)]
mod tests;
