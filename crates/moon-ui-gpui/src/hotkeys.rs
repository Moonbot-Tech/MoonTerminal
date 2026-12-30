//! Shared hotkey recognition and backend action execution for group windows, detached chart
//! windows, and the trade window — which routes only the window-local scale and super-zoom slots
//! through its own filter. Key matching previously lived in scattered `pressed()` checks under
//! `Shell::on_hotkey`, leaving some configured bindings inactive and detached chart windows with
//! no handling. The shared flow is now:
//!
//! - [`resolve`] maps a key-down event plus configuration to a semantic [`HotkeyAction`], comparing
//!   only `modifiers` and `key` rather than full `Keystroke` equality;
//! - [`apply`] executes shared backend actions against the caller-supplied active core and chart
//!   market. Actions requiring caller-level context return `false`: scale belongs to the calling
//!   window; cursor placement and cancellation follow the globally tracked hovered chart;
//!   switching and active-chart closing are group-local; reset and close-all are application-global.
//!
//! Configured shortcuts use GPUI's `Keystroke::parse` syntax. Shipped keyboard defaults are
//! Moonbot's own keys, read off its Hotkeys page — mostly `alt-`, with `ctrl-` where Moonbot uses it
//! and for the Terminal's own drawing tools, which Moonbot has no equivalent of. The literal
//! modifier is used on both Windows and macOS, as Moonbot does; bindings that need no modifier keep
//! their bare function-key or Delete forms.

mod aim;
pub(crate) mod cancel_hold;
pub(crate) mod fig_target;
pub(crate) mod layout;
pub mod meta;
#[cfg(test)]
mod tests;

pub(crate) use aim::{ExitScope, WindowTarget, aimed_target, refuse_several_charts};

use std::time::Instant;

use gpui::{
    App, Context, Entity, FocusHandle, Focusable, KeyDownEvent, Keystroke, KeystrokeEvent,
    Modifiers, ModifiersChangedEvent, Window,
};
use moon_app::manual_trading::{BuyCancelReport, ManualOrderTerms, PanicPress};
use moon_core::config::{
    GestureSlot, HotkeysConfig, KeySlot, MouseGestureBinding, Placement, SHIFT_PERCENT,
    SPLIT_ORDER_PARTS,
};
use moon_core::feed::ClientSettingsEdit;
use moon_core::figures::FigureTool;
use moon_core::session::CoreId;
use moon_ui::{MoonHotkeyCapture, MoonHotkeyModifierWatch, MoonInputState};

use crate::Backend;
use crate::shell::own_button::Origin;

/// Wake just the owning shell to install the next frame's mouse listener.
pub(crate) struct ChartHoverLost(pub(crate) gpui::AnyWindowHandle);

impl gpui::EventEmitter<ChartHoverLost> for Backend {}

/// Between a keyboard switch under the pointer and the next hit test, the old chart has
/// disappeared but the new book has no price yet. An ordinary fallback could turn an intended
/// limit into a market order, possibly on the hidden Main chart.
#[derive(Default)]
pub(crate) struct ChartPointerGuard {
    /// One group regaining the pointer must not re-enable a different group's fallback.
    pending: std::collections::HashMap<gpui::WindowId, u64>,
    generation: u64,
}

impl ChartPointerGuard {
    /// Each additional step before the next mouse hit invalidates the preceding frame's hook.
    pub(crate) fn switched(&mut self, window: gpui::AnyWindowHandle, lost_hover: bool) {
        if lost_hover || self.waiting(window).is_some() {
            self.generation = self.generation.wrapping_add(1);
            self.pending.insert(window.window_id(), self.generation);
        }
    }

    /// The frame showing the replacement chart installs the matching mouse listener.
    pub(crate) fn waiting(&self, window: gpui::AnyWindowHandle) -> Option<u64> {
        self.pending.get(&window.window_id()).copied()
    }

    /// GPUI can deliver a move to the old frame before drawing the new one. It has no price
    /// for the new book, so only a hit in the replacement frame can restore the fallback.
    pub(crate) fn moved(&mut self, window: gpui::AnyWindowHandle, generation: u64) {
        if self.waiting(window) == Some(generation) {
            self.clear(window.window_id());
        }
    }

    /// A closed window can no longer deliver its last outstanding pointer event.
    pub(crate) fn clear(&mut self, id: gpui::WindowId) {
        self.pending.remove(&id);
    }

    /// Preserve the normal fallback in other windows and after movement outside the book.
    pub(crate) fn fallback(
        &self,
        window: gpui::AnyWindowHandle,
        target: Option<(CoreId, String)>,
    ) -> Option<(CoreId, String)> {
        target.filter(|_| self.waiting(window).is_none())
    }
}

/// What a hotkey dispatch knows about the key that produced it.
///
/// Was a bare `repeat: bool`. The cancel route now needs two more facts the bool threw away:
/// WHICH key it was, so the held-state probe can ask the OS about that physical key, and which
/// WINDOW it arrived in, so a hold knows where it was taken. A pointer-driven dispatch carries
/// neither and uses `POINTER`.
#[derive(Clone, Debug)]
pub(crate) struct HotkeyPress {
    pub repeat: bool,
    pub key: Option<Keystroke>,
}

impl HotkeyPress {
    /// A real key press or auto-repeat.
    pub(crate) fn key(keystroke: &Keystroke, is_held: bool) -> Self {
        Self {
            repeat: is_held,
            key: Some(keystroke.clone()),
        }
    }

    /// A dispatch with no keystroke behind it — a mouse gesture or a modifier route.
    pub(crate) const POINTER: Self = Self {
        repeat: false,
        key: None,
    };
}

/// Semantic hotkey action independent of its configured key binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyAction {
    /// Select one of the current window group's order-size presets.
    OrderSize(usize),
    /// Select one of the current window group's fixed-sell slots, making that preset the effective
    /// take profit instead of the main TP setting.
    SellPreset(usize),
    /// Select the indexed manual strategy in the active core's header picker and enable manual
    /// strategy mode, matching a click on that picker item.
    ManualStrategy(usize),
    /// Cancel pending buy orders for the active chart's market.
    CancelBuy,
    /// Cancel all pending buy orders for the active core across every market.
    CancelAllBuys,
    /// Cancel all pending buy orders on every connected core — Moonbot's "Cancel buys in all
    /// bots". Reads no group, target or active core, so it acts the same from every window that
    /// routes trading keys — group windows, Auto Overview and detached charts.
    CancelAllBuysAllCores,
    /// Toggle panic sell for the active chart's market.
    PanicSell,
    /// Immediately close the active chart market's position with a market sell.
    PanicSellOne,
    /// Join sell orders for the active chart's market using its current position side.
    JoinSells,
    /// Set (`on`) or clear the click immunity of every placed order of the active chart's market,
    /// both sides, so the core's bulk moves by a click leave them where they stand.
    ClickImmunity { on: bool },
    /// Shift the active market's orders of one side by a percent, as Moonbot's ±1% does.
    ///
    /// `sell = false` addresses the buy phase, `sell = true` the sell phase; the core selects the
    /// orders by their own status. `up` chooses the sign.
    ShiftOrder {
        /// Address sell-phase orders when true, or buy-phase orders when false.
        sell: bool,
        /// Move up when true, down when false.
        up: bool,
    },
    /// Toggle the Sells-to-zone drawing mode — Moonbot's "sells to rectangle".
    ///
    /// The key draws rather than sends: it arms the Zone tool, and every pair of Ctrl+clicks then
    /// names the prices one band of sells is spread across, after which that band disappears
    /// instead of joining the chart's figures. The mode stays on until this key, Escape, or a tool
    /// pick ends it. Spreading an existing Zone or Rect is the right-click entry on that figure.
    SellsToRect,
    /// Split a sell order for the active chart's market into `parts`.
    ///
    /// The count comes from the binding that matched: plain Split Order always splits into
    /// [`SPLIT_ORDER_PARTS`], as Moonbot does, while `Split N` uses the configured `split_parts`.
    SplitOrder { parts: i32 },
    /// New Long: a limit at the pointer's price while the pointer is in a chart's order-book zone,
    /// and Moonbot's own New Long — one crossing limit, priced through the spread, on the pane under
    /// the pointer, or the caller's market with the pointer on no pane — anywhere else.
    ///
    /// The caller routes this through [`new_long`], because only the chart under the pointer can
    /// tell whether the pointer is in its book and map the pane-relative Y coordinate to a price.
    NewLong,
    /// The short twin of [`Self::NewLong`], routed the same way.
    NewShort,
    /// Select or toggle a drawing tool in the global figure state.
    FigTool(FigureTool),
    /// Cycle to the next drawing tool and keep drawing mode enabled.
    SwitchFigure,
    /// Switch the group window's active fullscreen Main chart to the next chart.
    ///
    /// The group-window caller routes this through its revision mechanism; detached chart windows
    /// do not handle it.
    SwitchCharts,
    /// Move one tab on the docked strip of the group that received the press.
    StepChartTab { forward: bool },
    /// Delete the figure under the pointer; with none there, cancel the entry order under it; with
    /// no order either, delete the selected figure ([`fig_target::press_fig_delete`]).
    FigDelete,
    /// Delete the LAST figure drawn on the chart the pointer rests on — Moonbot's Ctrl+Z.
    ///
    /// Addressed by the POINTER and by nothing else, like the manual-order keys: [`pre_dispatch`]
    /// gives the hovered PANE the key and keeps it there even when that pane has nothing to delete,
    /// and with the pointer on no chart the action goes unhandled rather than falling back to a
    /// chart the user is not looking at — this one deletes, and an armed figure's deletion travels
    /// to the core. Not an undo stack in either terminal: nothing brings the figure back, and a
    /// move or an edit is not what it reverts.
    FigUndo,
    /// Toggle the selected figure's chart alert.
    FigAlert,
    /// Close the group window's active Main chart with the built-in plain Escape binding.
    ///
    /// Matching Moonbot, Escape closes the chart without disabling drawing mode. The group-window
    /// caller executes this action; detached chart windows leave it unhandled.
    CloseActiveChart,
    /// Reset every application window to an on-screen position with built-in Ctrl+Shift+F10.
    ///
    /// The caller executes this because it requires application-wide window access.
    ResetWindows,
    /// Cancel the entry order under the cursor for the built-in unmodified Tab/Delete binding.
    ///
    /// The caller routes this through `Backend::hovered_chart`. With no hovered entry the action
    /// remains unhandled, allowing Tab focus navigation. A held key's per-order dedupe lives on
    /// the hold, not on `order_hover`.
    CancelHoveredOrder,
    /// Close every group's Main-stack charts with the built-in Shift+Escape binding.
    ///
    /// The caller increments a global revision observed by every `ChartTabs` instance.
    CloseAllCharts,
    /// Step the active chart's Y scale UP a preset through the calling window — a wider price
    /// band, which is zooming OUT. Moonbot's own reading of "+": see `controls::step_scale`.
    ScalePlus,
    /// Step the active chart's Y scale DOWN a preset — a tighter band, zooming IN.
    ScaleMinus,
    /// Step the calling window's time axis inward with the 0.6-second super-zoom floor.
    SuperZoomIn,
    /// Step the calling window's time axis outward with the 0.6-second super-zoom floor.
    SuperZoomOut,
    /// Moonbot's Ctrl+Right, "Center chart", on EVERY chart: drop the manual Y view, put the last
    /// price at the centre and return to the live edge, scales untouched.
    ///
    /// The caller increments a global revision observed by every `ChartTabs` instance — global
    /// because Moonbot's key hits all charts, and because the toolbar's Live flag the return
    /// re-raises is application-wide already.
    CenterChart,
    /// Toggle the toolbar Live/Pause flag (`Backend::follow`), which every live chart applies
    /// through `ChartEngine::set_follow`. Space by default; a focused text field still types one.
    ToggleLive,
    /// Copy an image of the active chart to the system clipboard - Moonbot's "make shot".
    ///
    /// The caller executes this because it needs the OS window behind the chart and the
    /// clipboard, neither of which [`apply`] is handed. See
    /// [`crate::panels::chart::shot`] for which chart is chosen, which rectangle is read and how
    /// it reaches the clipboard.
    ChartShot,
    /// Report from the window receiving the press, without a trading target.
    ReportProblem,
}

/// What the dispatcher actually compares a keystroke by: its modifiers and its key, nothing else.
///
/// The two halves of a configured binding's identity, and the ONE definition of it. Every collision
/// question in the app — the settings page's clash captions, the core pull's "already bound
/// elsewhere" gate — is "do these two configured strings name the same press", and answering it by
/// comparing the STRINGS is wrong in ways nobody spots by reading: `Keystroke::parse` is
/// case-insensitive, accepts the modifiers in any order, and takes `cmd`, `super` and `win` as one
/// modifier. `hotkeys.toml` is a plain file the user may hand-edit or paste into, so `Ctrl-F10` and
/// `shift-ctrl-Z` are spellings that really arrive; and a file written by an older build carries
/// `ctrl-alt-shift-cmd-k` where this one now writes `ctrl-alt-win-shift-k` for the same press. Same
/// press, several strings, and a literal compare calls them free of each other.
///
/// The two producers themselves were the worst of it and no longer disagree:
/// `moonbot_import::shortcut::to_gpui_keystroke` was aligned with `Keystroke::unparse` on
/// 2026-09-10. What remains is every file written before that, and every file written by hand.
pub type BindingId = (Modifiers, String);

/// A configured binding string as a keystroke, or `None` for one that binds nothing.
///
/// The one statement of "unbound" in the app: empty, whitespace, or a spelling the parser rejects.
/// All three mean the same thing to every caller — a slot holding one fires on no press, takes a key
/// from nobody and loses one to nobody — and it used to be written out separately in [`pressed`], in
/// [`binding_id`] and in the settings page.
pub fn parse_binding(raw: &str) -> Option<Keystroke> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    Keystroke::parse(raw).ok()
}

/// The identity of a CONFIGURED binding string, or `None` for one that can never fire.
///
/// This is the string-vs-string sibling of [`pressed`], and deliberately does NOT carry its
/// physical-letter fallback: that one exists because a LAYOUT decides what the platform calls the
/// key the user physically struck, and both sides here are spellings their author chose, on no
/// layout in particular.
pub fn binding_id(raw: &str) -> Option<BindingId> {
    let k = parse_binding(raw)?;
    Some((k.modifiers, k.key))
}

/// Whether two configured binding strings name the same press.
///
/// Two strings that cannot fire are not "the same binding": an unbound slot does not collide with
/// another unbound slot, and reporting that would put a clash caption on every empty row.
pub fn same_binding(a: &str, b: &str) -> bool {
    match (binding_id(a), binding_id(b)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// Return whether an event matches a configured GPUI keystroke string.
///
/// Empty or invalid strings do not match. Comparison uses only `modifiers` and `key`: Windows
/// events also carry `key_char`, while a parsed `Keystroke` does not, so full equality previously
/// prevented Ctrl-plus-letter bindings from matching.
///
/// A letter is compared against the PHYSICAL key as well as the name the platform gave it, so a
/// binding does not die when the keyboard layout changes — see [`layout::us_letter`]. That half is
/// why this cannot be [`binding_id`] on both sides: an event's `key` is what the layout produced,
/// not what the author typed into the settings page.
fn pressed(raw: &str, event: &Keystroke) -> bool {
    let Some(k) = parse_binding(raw) else {
        return false;
    };
    k.modifiers == event.modifiers
        && (k.key == event.key
            || layout::us_letter(&event.key).is_some_and(|physical| k.key == physical))
}

/// Give the window root its focus back when nothing at all holds it.
///
/// GPUI dispatches a key event down the path of the FOCUSED node, and with the window blurred
/// `Window::focus_node_id_in_rendered_frame` falls back to the dispatch tree's bare ROOT node — a
/// path carrying no element listeners. Every window root's `on_key_down` is then skipped and EVERY
/// hotkey dies silently, with nothing anywhere to say so, until the user happens to click something
/// focusable. Two paths in the UI stack leave the window in exactly that state and neither hands
/// the focus on: `MoonPopover` blurs when it closes with no previous holder to restore, and GPUI
/// blurs when the focused handle's owner is dropped (`App::release_dropped_focus_handles`).
///
/// Measured 2026-08-26: after an order was cancelled through a popover menu, four consecutive
/// New Long presses logged `window focus=NONE, dispatch depth=0` and did nothing whatever; one
/// click restored both the focus and the hotkey. Repaired HERE rather than in the fork, per the
/// project's rule about editing MoonUI, and from `render` because that is the first thing to run
/// after the frame that dropped the focus.
///
/// Acts only when NOTHING holds focus, so it can never take it from a field being typed in. That
/// bound is also its limit, and worth knowing: a focus handle whose OWNER outlives the element —
/// a popup's input parked in a permanent field of its host — still resolves, so the window reads as
/// focused while the dispatch path has already collapsed, and this cannot tell. GPUI exposes no way
/// to ask whether a focus id is in the rendered frame. Such a case has to be prevented where it is
/// created, by whoever stops rendering a focused element; see
/// [`crate::controls::coin_search::release_focus`].
pub fn restore_root_focus(root: &FocusHandle, window: &mut Window, cx: &mut App) {
    if window.focused(cx).is_none() {
        window.focus(root, cx);
    }
}

/// Take the keyboard off `field`, and only off that field.
///
/// The one primitive behind every "this input is done" in the app: blur when it is the holder, do
/// nothing when it is not. Both halves matter. A field that keeps the focus after the user has
/// visibly moved on eats the editing shortcuts outright — Ctrl+Z is Undo inside a text field and
/// Ctrl+X is Cut, both ordinary keys to bind an action to — and a field that stops being rendered
/// while still focused is worse, because [`restore_root_focus`] cannot repair THAT one: the handle
/// belongs to a permanent member of its host, so it still resolves and the window reads as focused
/// while the dispatch path has already collapsed. The conditional half is what keeps a caller from
/// reaching across the window and emptying the caret out of an unrelated field — some exits are not
/// clicks on the field at all.
///
/// Blur rather than focus something else: each window root re-takes an unheld focus on its next
/// frame, so this states the one thing that is true here and lets the window decide where it goes.
///
/// Args:
///     field: The input being released.
///     window: The window whose focus is being released.
///     cx: Application context used to read the field's handle.
pub fn release_field_focus(field: &Entity<MoonInputState>, window: &mut Window, cx: &App) {
    let held = window
        .focused(cx)
        .is_some_and(|focused| focused == field.read(cx).focus_handle(cx));
    if held {
        window.blur();
    }
}

/// Note a keystroke at the app's interceptor, which sees it whatever the focus is doing.
///
/// The one measurement [`trace_key_arrived`] cannot make. GPUI dispatches a key event down the path
/// of the FOCUSED node; when the focus id no longer resolves to a node in the rendered frame it
/// falls back to the dispatch tree's ROOT node, whose path holds no element listeners — so every
/// window-root handler is skipped and the press leaves no trace anywhere. `context_stack` is the
/// tell: a real path is several contexts deep, a collapsed one is empty.
///
/// The event's own `action` is deliberately NOT reported: `dispatch_keystroke_interceptors` builds
/// the event with `action: None` unconditionally, because interceptors run BEFORE action matching.
/// Logging it would print a constant "nothing claimed this key" next to keys an action then eats.
pub fn trace_key_intercepted(ev: &KeystrokeEvent, window: &Window, cx: &App) {
    log::debug!(
        target: HOTKEYS_TRACE,
        "input-trace: key {} intercepted: window focus={}, dispatch depth={}",
        ev.keystroke,
        if window.focused(cx).is_some() {
            "set"
        } else {
            "NONE"
        },
        ev.context_stack.len()
    );
}

/// Note that a key reached the window root at all, before anything can consume it.
///
/// Called from every window's CAPTURE-phase listener, which is the only place that sees a press
/// unconditionally: an action binding or a focused field takes the event before the bubble-phase
/// hotkey listener runs, and from there a swallowed key and an unbound one look identical — both
/// are silence. Pairing this line with [`resolve`]'s tells them apart, which is the whole reason
/// the `log.hotkeys` switch exists.
pub fn trace_key_arrived(ev: &KeyDownEvent) {
    log::debug!(
        "input-trace: key {} reached the window root{}",
        ev.keystroke,
        if ev.is_held { " (auto-repeat)" } else { "" }
    );
}

/// Whether this press is one the focused text field itself consumes.
///
/// The question the typing gate turns on, and it is narrower than "is anything focused". A field
/// only takes a press the platform turned into TEXT, and the character travels its own way there —
/// `WM_CHAR` on Windows, the input context on macOS — so the two never negotiate: resolving a
/// binding for such a press runs the action AND costs the character, because the window then
/// reports the key handled and `translate_accelerator` skips the `TranslateMessage` that would
/// have produced it. Typing a coin name into the search box armed a drawing tool and swallowed the
/// letter; that is the whole bug.
///
/// `key_char` is the test, because it is the platform's own answer to "did this press produce a
/// character" — layout, dead keys and IME included, which no list of key names could track. Tab is
/// named on top of it for Windows, which reports no character for Tab where macOS reports `\t`;
/// both hand it to the form. Enter is the same split and is deliberately left alone: macOS calls it
/// a character, Windows does not, and no shipped binding sits on it either way.
///
/// The modifier cut is the deliberate half. Ctrl, Alt or Cmd usually means no character at all —
/// Windows drops control characters and routes an Alt press as `WM_SYSKEYDOWN`, which reaches no
/// input handler — but not always: macOS reports a character for Option combinations, and Windows
/// does for AltGr, which arrives as control plus alt. Those presses are still left to their
/// bindings, because most of the shipped keymap is `alt-` (`moon_core::config::HotkeysConfig`) and
/// giving Option back to the field would take the trading keys away on the very platform where
/// Option is how you press them. A binding wins there; a user who needs the character rebinds.
///
/// What stays alive mid-word follows from the same test rather than from a list: Escape, the
/// function keys — which is where the order-size and sell-preset defaults live — and every
/// modified binding. None of them takes anything from the field. Caps Lock and lone modifiers
/// never arrive as a press at all and are gated where they are recognised, in
/// [`resolve_modifiers`].
///
/// Split out from [`resolve`] so the rule can be unit-tested without a `Window`.
///
/// Args:
///     keystroke: The press as delivered to the window.
///
/// Returns:
///     Whether the field, rather than a binding, is what this press is for.
fn belongs_to_the_field(keystroke: &Keystroke) -> bool {
    let modifiers = keystroke.modifiers;
    if modifiers.control || modifiers.alt || modifiers.platform {
        return false;
    }
    keystroke.key_char.is_some() || keystroke.key == "tab"
}

/// Whether a binding is a single unmodified letter or digit — the class Moonbot refuses outright.
///
/// The danger is not a field: [`belongs_to_the_field`] already keeps a press out of the bindings
/// while one is focused. It is the press that was MEANT for a field that is not focused — the eye
/// on the coin search, the caret on the chart — where a bare `g` on Panic Sell closes a position
/// as typing. Moonbot forbids the binding; here it is allowed and the row says so, in amber, so
/// the user who wants it takes it knowingly (`settings::hotkeys::clash::bare_key`).
///
/// Shift is not a modifier for this purpose: a shifted letter is a capital, typed as easily, but
/// Moonbot allows it and the user asked for the same line. Space, punctuation and the keypad's
/// `+`/`-` are not letters or digits and stay out of it — Moonbot's own Shift Buy defaults sit
/// on the keypad.
///
/// Args:
///     keystroke: The binding as parsed from the configuration.
///
/// Returns:
///     `true` for an unmodified single ASCII letter or digit.
pub fn is_bare_alnum(keystroke: &Keystroke) -> bool {
    let modifiers = keystroke.modifiers;
    if modifiers.control || modifiers.alt || modifiers.platform || modifiers.shift {
        return false;
    }
    let mut chars = keystroke.key.chars();
    matches!((chars.next(), chars.next()), (Some(c), None) if c.is_ascii_alphanumeric())
}

/// Resolve a key-down event to the action bound to it.
///
/// `typing` withholds every binding the focused field consumes, and it is a parameter for the same
/// reason [`resolve_modifiers`] takes one: the policy belongs to this module, not to each window
/// that calls it. A third window root cannot inherit the resolver and miss the rule — the
/// signature asks for the answer.
///
/// Args:
///     ev: The press as delivered to the window root.
///     hk: The window's effective hotkey configuration.
///     typing: Whether the focused element is taking typed text right now.
///
/// Returns:
///     The bound action, or `None` when nothing is bound or the press is the field's.
pub fn resolve(ev: &KeyDownEvent, hk: &HotkeysConfig, typing: bool) -> Option<HotkeyAction> {
    if typing && belongs_to_the_field(&ev.keystroke) {
        // Its own line, and the reason this is logged rather than silently dropped: `log.hotkeys`
        // already separates a key that reached the root from one that matched no binding, and a
        // suppressed press otherwise looks exactly like an unbound one. The report that comes back
        // is "my hotkey stopped working", with nothing to tell the two apart.
        log::debug!(
            "input-trace: key {} belongs to the focused text field",
            ev.keystroke
        );
        return None;
    }
    let action = resolve_binding(&ev.keystroke, hk);
    match &action {
        Some(action) => log::debug!("input-trace: key {} resolved to {action:?}", ev.keystroke),
        // Reaching here means the key was NOT eaten upstream — it simply matches no binding. Worth
        // a line of its own: it is the difference between "fix your shortcut" and "something else
        // owns this key", and the two have nothing in common but the symptom.
        None => log::debug!("input-trace: key {} matches no binding", ev.keystroke),
    }
    action
}

/// Answer [`resolve`]'s question for a keystroke seen before the window root gets it.
///
/// Writes no trace line: the root resolves the same press again and reports it there.
pub(crate) fn resolve_ahead(
    stroke: &Keystroke,
    hk: &HotkeysConfig,
    typing: bool,
) -> Option<HotkeyAction> {
    if typing && belongs_to_the_field(stroke) {
        return None;
    }
    resolve_binding(stroke, hk)
}

/// Resolve a modifiers-changed event to the action bound to Caps Lock or to a lone modifier.
///
/// Neither key reaches an application as a key press: both platforms report them as a change of
/// modifier state, so `resolve` alone can never see them and a binding on Alt or Caps Lock would be
/// dead however it was recorded. [`MoonHotkeyModifierWatch`] turns the event stream back into a
/// press — Caps Lock on its state flip, a lone modifier on the release that follows nothing else —
/// and this reads that press against the same bindings as every other key.
///
/// `typing` suppresses the binding while the focused element is taking text: Caps Lock is a
/// perfectly ordinary key to press mid-word, and running a market order instead of shifting the
/// case is the one failure this feature can cause. The watch is still fed, so it stays in step with
/// the keyboard and the first press after the field is left is read correctly.
///
/// Args:
///     watch: Per-window watch state; one press spans several events, so it cannot be local.
///     ev: The modifiers-changed event as delivered to the window root.
///     hk: The window's effective hotkey configuration.
///     typing: Whether the focused element is taking typed text right now.
///
/// Returns:
///     The bound action, or `None` when the event is not a press or nothing is bound to it.
pub fn resolve_modifiers(
    watch: &mut MoonHotkeyModifierWatch,
    ev: &ModifiersChangedEvent,
    hk: &HotkeysConfig,
    typing: bool,
) -> Option<HotkeyAction> {
    match watch.modifiers_changed(ev.modifiers, ev.capslock, !typing) {
        MoonHotkeyCapture::Commit(keystroke) => {
            resolve_binding(&keystroke, hk).filter(|action| *action != HotkeyAction::ReportProblem)
        }
        _ => None,
    }
}

impl HotkeyAction {
    /// Whether a held key's repeats must NOT re-run this action.
    ///
    /// The line is what one repeat COSTS. Everything that creates, multiplies or closes something
    /// pays per press and nothing downstream deduplicates it — moonproto gives these commands no
    /// unique key — so a key left held would queue one order, one split or one market sell per OS
    /// repeat. A TOGGLE is worse than useless repeated: it flaps at the repeat rate, and a figure
    /// alert flaps on the wire, upserting and deleting a core-side object tens of times a second.
    /// Cycling through the drawing tools at that rate is the same kind of nonsense.
    ///
    /// The order SHIFTS used to be the exception — a held key nudged a line by one price step and
    /// the per-order `move_order` behind it was coalesced last-writer-wins by moonproto. They moved
    /// to a bulk percent command, which is sent with no unique key and coalesced nowhere, so a held
    /// key would now compound a ±1% move on the whole market tens of times a second.
    ///
    /// The chart shot is here for a different reason than the rest: it costs nothing REMOTE, but
    /// one press is a desktop `BitBlt` over the chart slot, a PNG encode and a seizure of clipboard
    /// ownership. A
    /// held key would do that tens of times a second and leave the clipboard thrashing.
    ///
    /// Cancel buys on ALL cores is the one cancel held back: a repeat does not move on to anything
    /// new, it re-sends one command per market of every online core, tens of times a second.
    ///
    /// The ones still repeating: cancels — a repeat sweeps on to the next entry order under the
    /// pointer, and the hold's per-order dedupe refuses to resend for a line it already addressed —
    /// and the presets (setting a value twice sets it once).
    fn suppress_on_repeat(self) -> bool {
        matches!(
            self,
            Self::SplitOrder { .. }
                | Self::ShiftOrder { .. }
                | Self::SellsToRect
                | Self::NewLong
                | Self::NewShort
                | Self::JoinSells
                | Self::ClickImmunity { .. }
                | Self::PanicSell
                | Self::PanicSellOne
                // One press already reaches every market of every core; a held key would only
                // repeat that fan-out at the system rate.
                | Self::CancelAllBuysAllCores
                | Self::FigAlert
                // A held key repeats at the system rate, and each repeat would take another
                // figure: unlike `FigDelete`, which runs out after the one selected figure, this
                // one walks backwards through the whole chart until the finger comes off.
                | Self::FigUndo
                | Self::FigTool(_)
                | Self::SwitchFigure
                | Self::StepChartTab { .. }
                | Self::ChartShot
                | Self::ReportProblem
                | Self::ToggleLive
                // One press closes one thing: the press that closed a coin list is spent there, and
                // its repeats would go on to the chart, then to the next one that took its place.
                | Self::CloseActiveChart
        )
    }
}

/// A tooltip advertises a configured shortcut only if no earlier binding owns the chord.
pub(crate) fn report_shortcut(keys: &HotkeysConfig) -> Option<Keystroke> {
    parse_binding(&keys.report_problem)
        .filter(|key| resolve_binding(key, keys) == Some(HotkeyAction::ReportProblem))
}

/// Resolve a key-down event to the first matching configured or built-in action.
///
/// Branch order defines collision precedence: configured figure actions; built-in Shift+Escape,
/// Escape, reset, and Tab/Delete; configured scale actions and the chart shot; order-size and
/// fixed-sell presets; active-market and active-core trading actions; configured `switch_charts`;
/// then manual strategies; cancel buys on all cores, then the report fallback. Returns `None` when no
/// binding matches.
pub(crate) fn resolve_binding(event: &Keystroke, hk: &HotkeysConfig) -> Option<HotkeyAction> {
    DISPATCH.iter().find_map(|step| match step {
        Step::Slot(slot) => pressed(hk.key(*slot), event).then(|| action_of(*slot, hk)),
        Step::Builtin(builtin) => builtin
            .strokes
            .iter()
            .any(|raw| pressed(raw, event))
            .then_some(builtin.action),
    })
}

/// One step of [`DISPATCH`]: a configurable slot, or a binding the user cannot edit.
#[derive(Clone, Copy)]
pub enum Step {
    Slot(KeySlot),
    Builtin(Builtin),
}

/// A built-in binding: the keystrokes it answers, the action, and the locale key naming it on the
/// settings page.
#[derive(Clone, Copy)]
pub struct Builtin {
    pub strokes: &'static [&'static str],
    pub action: HotkeyAction,
    pub name: &'static str,
}

const fn builtin(
    strokes: &'static [&'static str],
    action: HotkeyAction,
    name: &'static str,
) -> Step {
    Step::Builtin(Builtin {
        strokes,
        action,
        name,
    })
}

/// The order a keystroke is tested against the bindings — the ONE list that says which of two
/// holders of a key fires.
///
/// [`resolve_binding`] returns on the first match, so every later holder of the same keystroke is
/// dead; the settings page's clash captions read this same list to say so, which is why it is data
/// and not a chain of `if`s. The order is deliberate and worth keeping in view:
///
/// - the drawing layer is tested FIRST, which is the whole reason the figure slots can take a
///   built-in key away and everything below them cannot;
/// - the built-ins sit next: below the figure slots, above everything else. Shift+Escape before
///   plain Escape is only a reading aid — [`pressed`] matches modifiers exactly, so neither can
///   answer the other's press. Exactly, and that is one deliberate narrowing against the `if`
///   chain this replaced: that chain never looked at the Fn modifier, so Fn+Shift+Escape closed
///   every chart; now it is nobody's press, the same rule every configurable slot has always had.
///   Only the macOS backend sets the bit (`moon-gpui-windows` hardcodes it false), so this is a
///   Mac-only change to one built-in, made on purpose rather than carried as an exception;
/// - the window-local Y scale and the chart shot sit ABOVE the preset arrays: those are
///   user-editable, and a Moonbot import can move one onto any key at all;
/// - the trading actions and the manual-strategy presets close the list, all but three: the two
///   click-immunity commands and cancel buys on ALL cores sit after the presets, the cancel last,
///   so it loses every collision.
pub const DISPATCH: &[Step] = &[
    Step::Slot(KeySlot::DrawHline),
    Step::Slot(KeySlot::DrawHorizontalRay),
    Step::Slot(KeySlot::DrawSegment),
    Step::Slot(KeySlot::DrawTriangle),
    Step::Slot(KeySlot::DrawChannel),
    Step::Slot(KeySlot::SwitchFigure),
    Step::Slot(KeySlot::FigDelete),
    Step::Slot(KeySlot::FigAlert),
    Step::Slot(KeySlot::FigUndo),
    builtin(
        &["shift-escape"],
        HotkeyAction::CloseAllCharts,
        "hotkeys.clash.builtin.close_all",
    ),
    builtin(
        &["escape"],
        HotkeyAction::CloseActiveChart,
        "hotkeys.clash.builtin.esc_close",
    ),
    builtin(
        &["ctrl-shift-f10"],
        HotkeyAction::ResetWindows,
        "hotkeys.clash.builtin.reset_windows",
    ),
    builtin(
        &["tab", "delete"],
        HotkeyAction::CancelHoveredOrder,
        "hotkeys.clash.builtin.cancel_hover",
    ),
    Step::Slot(KeySlot::ScalePlus),
    Step::Slot(KeySlot::ScaleMinus),
    Step::Slot(KeySlot::SuperZoomIn),
    Step::Slot(KeySlot::SuperZoomOut),
    Step::Slot(KeySlot::CenterChart),
    Step::Slot(KeySlot::ToggleLive),
    Step::Slot(KeySlot::ChartShot),
    Step::Slot(KeySlot::OrderSize(0)),
    Step::Slot(KeySlot::OrderSize(1)),
    Step::Slot(KeySlot::OrderSize(2)),
    Step::Slot(KeySlot::OrderSize(3)),
    Step::Slot(KeySlot::OrderSize(4)),
    Step::Slot(KeySlot::OrderSize(5)),
    Step::Slot(KeySlot::SellPreset(0)),
    Step::Slot(KeySlot::SellPreset(1)),
    Step::Slot(KeySlot::SellPreset(2)),
    Step::Slot(KeySlot::SellPreset(3)),
    Step::Slot(KeySlot::SellPreset(4)),
    Step::Slot(KeySlot::SellPreset(5)),
    Step::Slot(KeySlot::CancelBuy),
    Step::Slot(KeySlot::CancelAllBuys),
    Step::Slot(KeySlot::PanicSell),
    Step::Slot(KeySlot::PanicSellOne),
    Step::Slot(KeySlot::JoinSells),
    Step::Slot(KeySlot::SplitOrder),
    Step::Slot(KeySlot::SplitOrderX),
    Step::Slot(KeySlot::SellsToRect),
    Step::Slot(KeySlot::NewLong),
    Step::Slot(KeySlot::NewShort),
    Step::Slot(KeySlot::ShiftBuyUp),
    Step::Slot(KeySlot::ShiftBuyDown),
    Step::Slot(KeySlot::ShiftSellUp),
    Step::Slot(KeySlot::ShiftSellDown),
    Step::Slot(KeySlot::SwitchCharts),
    Step::Slot(KeySlot::PreviousChartTab),
    Step::Slot(KeySlot::NextChartTab),
    Step::Slot(KeySlot::ManualStrategy(0)),
    Step::Slot(KeySlot::ManualStrategy(1)),
    Step::Slot(KeySlot::ManualStrategy(2)),
    Step::Slot(KeySlot::ManualStrategy(3)),
    Step::Slot(KeySlot::ManualStrategy(4)),
    Step::Slot(KeySlot::ManualStrategy(5)),
    Step::Slot(KeySlot::ManualStrategy(6)),
    Step::Slot(KeySlot::ManualStrategy(7)),
    Step::Slot(KeySlot::ManualStrategy(8)),
    Step::Slot(KeySlot::ManualStrategy(9)),
    Step::Slot(KeySlot::ImmuneAll),
    Step::Slot(KeySlot::ImmuneClear),
    // Last trading slot: the widest action there is, and nothing guards a keystroke from landing on
    // it twice — the Moonbot import writes keys with no clash check. On a shared key every other
    // action wins, so a collision costs the fan-out rather than silently replacing, say, the
    // Panic Sell the import put there.
    Step::Slot(KeySlot::CancelAllBuysAllCores),
    // An earlier binding in an existing file wins even with a different spelling.
    Step::Slot(KeySlot::ReportProblem),
];

/// Every configurable slot in [`DISPATCH`], in its order — for the tests that hold the list to
/// the config's own slot list.
#[cfg(test)]
pub(crate) fn slots_in_dispatch_order() -> impl Iterator<Item = KeySlot> {
    DISPATCH.iter().filter_map(|step| match step {
        Step::Slot(slot) => Some(*slot),
        Step::Builtin(_) => None,
    })
}

/// The action one slot performs.
///
/// Total over the slots, so a gesture bound to a slot (`hotkeys.toml` `[action_clicks]`) and a key
/// bound to it resolve to the same action through the same table. Split Order splits into a fixed
/// three, as Moonbot does; Split Order X into the configured count, which is why the config comes
/// along. Both split slots resolve to the SAME action, which `pre_dispatch` offers to the hovered
/// order before any market-level split.
pub fn action_of(slot: KeySlot, hk: &HotkeysConfig) -> HotkeyAction {
    use HotkeyAction as A;
    match slot {
        KeySlot::OrderSize(i) => A::OrderSize(i),
        KeySlot::SellPreset(i) => A::SellPreset(i),
        KeySlot::ManualStrategy(i) => A::ManualStrategy(i),
        KeySlot::CancelBuy => A::CancelBuy,
        KeySlot::PanicSell => A::PanicSell,
        KeySlot::PanicSellOne => A::PanicSellOne,
        KeySlot::CancelAllBuys => A::CancelAllBuys,
        KeySlot::CancelAllBuysAllCores => A::CancelAllBuysAllCores,
        KeySlot::JoinSells => A::JoinSells,
        KeySlot::ImmuneAll => A::ClickImmunity { on: true },
        KeySlot::ImmuneClear => A::ClickImmunity { on: false },
        KeySlot::SwitchCharts => A::SwitchCharts,
        KeySlot::PreviousChartTab => A::StepChartTab { forward: false },
        KeySlot::NextChartTab => A::StepChartTab { forward: true },
        KeySlot::NewLong => A::NewLong,
        KeySlot::NewShort => A::NewShort,
        KeySlot::SplitOrder => A::SplitOrder {
            parts: SPLIT_ORDER_PARTS,
        },
        KeySlot::SplitOrderX => A::SplitOrder {
            parts: hk.split_n_parts(),
        },
        KeySlot::SellsToRect => A::SellsToRect,
        KeySlot::ShiftBuyUp => A::ShiftOrder {
            sell: false,
            up: true,
        },
        KeySlot::ShiftBuyDown => A::ShiftOrder {
            sell: false,
            up: false,
        },
        KeySlot::ShiftSellUp => A::ShiftOrder {
            sell: true,
            up: true,
        },
        KeySlot::ShiftSellDown => A::ShiftOrder {
            sell: true,
            up: false,
        },
        KeySlot::ScalePlus => A::ScalePlus,
        KeySlot::ScaleMinus => A::ScaleMinus,
        KeySlot::SuperZoomIn => A::SuperZoomIn,
        KeySlot::SuperZoomOut => A::SuperZoomOut,
        KeySlot::CenterChart => A::CenterChart,
        KeySlot::ToggleLive => A::ToggleLive,
        KeySlot::SwitchFigure => A::SwitchFigure,
        KeySlot::ChartShot => A::ChartShot,
        KeySlot::ReportProblem => A::ReportProblem,
        KeySlot::DrawHline => A::FigTool(FigureTool::HLine),
        KeySlot::DrawHorizontalRay => A::FigTool(FigureTool::HorizontalRay),
        KeySlot::DrawSegment => A::FigTool(FigureTool::Segment),
        KeySlot::DrawTriangle => A::FigTool(FigureTool::Triangle),
        KeySlot::DrawChannel => A::FigTool(FigureTool::Channel),
        KeySlot::FigDelete => A::FigDelete,
        KeySlot::FigAlert => A::FigAlert,
        KeySlot::FigUndo => A::FigUndo,
    }
}

/// Rewrite a recorded keystroke onto the physical key, so the settings file is layout-independent.
///
/// A key recorded under a Cyrillic layout arrives named `"ф"`; stored as such it would work only in
/// that layout, and the file could not be shared with anyone using another one. Recording is where
/// this belongs: matching accepts both forms anyway, and the user sees the Latin letter they
/// physically pressed.
pub fn recorded_keystroke(mut keystroke: Keystroke) -> Keystroke {
    if let Some(physical) = layout::us_letter(&keystroke.key) {
        keystroke.key = physical;
    }
    keystroke
}

/// Cancel the order under the cursor through `Backend::hovered_chart`.
///
/// This is shared by the built-in Tab/Delete route and [`fig_delete_or_cancel`]'s fallback when no
/// figure is aimed at. The default `fig_delete = Delete` resolves before the built-in branch and
/// would otherwise shadow hovered-order cancellation. Returns `false` when no hovered chart or
/// order exists, allowing the key event to continue propagating. Arms the cancel hold here — the
/// single shared entry. A Del that goes on to delete the selected figure (no order was under the
/// pointer) does not start a sweep because [`fig_delete_or_cancel`]'s `Selected` branch clears
/// that hold with `cancel_hold.clear()`.
pub fn cancel_hovered_order(
    backend: &Entity<Backend>,
    press: &HotkeyPress,
    window: &Window,
    cx: &mut App,
) -> bool {
    if crate::shell::editor::gate::blocked(backend, window, cx) {
        return true;
    }
    let kind = backend.update(cx, |b, _| {
        let hold_key = press
            .key
            .as_ref()
            .and_then(|k| cancel_hold::HoldKey::from_key_name(&k.key));
        b.cancel_hold.press(
            hold_key,
            window.window_handle(),
            press.repeat,
            Instant::now(),
        )
    });
    with_hovered_chart(backend, cx, |panel, pcx| {
        panel.cancel_hovered_order(kind, pcx)
    })
}

/// Run the `fig_delete` key in the order `fig_target::press_fig_delete` fixes (#971).
///
/// The figure under the cursor on the hovered chart is deleted and the entry cancel never runs —
/// the factory Delete is also the built-in cancel key, and a Delete aimed at a drawing must not
/// cancel the buy under it. Else [`cancel_hovered_order`] runs exactly as the built-in Tab/Delete;
/// only when it found no order is the selected figure on this chart deleted.
///
/// Returns whether the press was consumed.
pub fn fig_delete_or_cancel(
    backend: &Entity<Backend>,
    press: &HotkeyPress,
    window: &Window,
    cx: &mut App,
) -> bool {
    if crate::shell::editor::gate::blocked(backend, window, cx) {
        return true;
    }
    use fig_target::FigDeleteTarget;
    let chart = hovered_chart(backend, cx);
    let hovered = chart
        .as_ref()
        .and_then(|chart| chart.read(cx).hovered_figure_key(cx));
    let b = backend.read(cx);
    let selected = b.fig_selected.clone();
    let protected = crate::shell::editor::gate::selected_figure_edited(b);
    if protected && hovered == selected {
        return true;
    }
    // A different drawing or a real order under the cursor still takes priority.
    // Spend a protected fallback even where the other chart would ignore it.
    let selected_in_reach = protected
        || match (&chart, &selected) {
            (Some(chart), Some((core, market, _))) => chart.read(cx).shows_market(*core, market),
            _ => true,
        };
    fig_target::press_fig_delete(
        hovered,
        selected,
        selected_in_reach,
        cx,
        |target, cx| match target {
            FigDeleteTarget::Hovered((core, market, id)) => {
                if let Some(chart) = chart {
                    chart.update(cx, |panel, pcx| {
                        panel.delete_pointed_figure(core, &market, id, pcx)
                    });
                }
            }
            // Only a figure this terminal drew, as the hovered branch and the delete gesture: a
            // shared or `from_server` figure (a plain click can select one) is deleted only through
            // the right-click menu's named item. The press is spent either way.
            //
            // The cancel ran first and found no order, but it armed the cancel hold: dropped here,
            // so a held key that just deleted a figure never turns into an order sweep.
            FigDeleteTarget::Selected((core, market, id)) => backend.update(cx, |b, bcx| {
                b.cancel_hold.clear();
                if !protected && b.figures.borrow().is_local(core, &market, id) {
                    b.remove_figure(core, &market, id);
                    bcx.notify();
                }
            }),
        },
        |cx| cancel_hovered_order(backend, press, window, cx),
    )
}

/// Clear the cancel hold when its key is released.
///
/// Best-effort ONLY. GPUI's keystroke interceptor never sees a key-up, and a key-up reaches only
/// the focus-routed element listeners this calls — which the window root can miss entirely. The
/// hold's real safety is `CancelHold::poll`, which asks the OS whether the key is physically
/// down; this merely releases it sooner when the event does arrive.
pub(crate) fn release_cancel_key(backend: &Entity<Backend>, keystroke: &Keystroke, cx: &mut App) {
    let Some(key) = cancel_hold::HoldKey::from_key_name(&keystroke.key) else {
        return;
    };
    backend.update(cx, |b, _| b.cancel_hold.release(key));
}

/// Log target for the manual-order trace that this module contributes to.
///
/// Stated instead of taken from `module_path!()`: the trace belongs to the chart's
/// `log.chart_input` diagnostic channel, and this router sits outside the subtree that channel
/// matches. Built FROM the filter's own constant rather than beside it — a second spelling of the
/// prefix is exactly how this channel came to be inert in the first place, and
/// `panels::chart::trade::tests` holds the constant against the real `module_path!()`.
const CHART_TRADE_TRACE: &str = moon_core::diagnostics::CHART_INPUT_TARGET;

/// This module's own channel, stated for the one trace that fires from `startup::boot` — the app
/// interceptor is registered there and would otherwise log outside `log.hotkeys` entirely.
const HOTKEYS_TRACE: &str = moon_core::diagnostics::HOTKEYS_TARGET;

/// New Long / New Short: a limit at the pointer's price while the pointer is in a chart's
/// order-book zone or on a row of the Exchange books panel, and Moonbot's own New Long —
/// [`market_entry`] — anywhere else.
///
/// The Exchange books panel under the pointer owns the press whole. On a price row of a column
/// that takes orders it places what a click on that row places, on that column's core and market;
/// anywhere else on the panel it sends nothing and says why. It never hands the press on to the
/// Main chart (`panels::place_in_hovered_book`).
///
/// Shared by every window's `on_hotkey`. The pointer decides, not focus: the chart it rests on owns
/// the pane-Y-to-price conversion whichever window holds the keyboard. Only a pointer OUTSIDE the
/// book hands the press on to the market entry. A placement the chart refuses — no order size, a
/// core this window may not trade — stays refused, and says why in
/// [`crate::panels::ChartPanel::place_order_at_cursor`]: turning a refused limit into a buy through
/// the spread would spend money on an order the trader did not aim.
///
/// The market entry buys the market under the pointer too — the pane the pointer rests on, in
/// whichever window — authorised by that chart's own workspace group, exactly as a placement in
/// its book would be. Only with the pointer on no pane that names a market (on no chart, or on a
/// chart's strip outside every pane) does it fall back to `fallback`, the keyboard window's market,
/// authorised by `group`, that window's workspace group. A window of several charts has no such
/// market: the press is refused and says why. One rule for both halves, so the key
/// never buys one market while the pointer shows another.
///
/// A button is itself the click target. It can only request a market entry on its marked
/// pane. A stale face returns false so its caller can show the refusal and repaint.
pub(crate) fn new_long<'a>(
    backend: &Entity<Backend>,
    short: bool,
    origin: impl Into<Origin<'a, WindowTarget>>,
    group: &str,
    window: &Window,
    cx: &mut App,
) -> bool {
    let fallback = match origin.into() {
        Origin::Key(target) => target,
        Origin::Button(activation) => {
            return backend.update(cx, |b, bcx| {
                if !activation.current(b, bcx) {
                    return false;
                }
                let target = activation.mark().map(|mark| mark.market.clone());
                market_entry(b, bcx, target, Some(group), short);
                true
            });
        }
    };
    if crate::panels::place_in_hovered_book(backend, short, window, cx) {
        return true;
    }
    let mut target = fallback;
    let mut workspace_group = Some(group.to_string());
    if let Some(chart) = hovered_chart(backend, cx) {
        let (owns, aim) = {
            let panel = chart.read(cx);
            (panel.cursor_owns_new_long(), panel.market_entry_aim())
        };
        if owns {
            return chart.update(cx, |panel, pcx| panel.place_order_at_cursor(short, pcx));
        }
        if let Some((aimed, aimed_group)) = aim {
            target = WindowTarget::Market(aimed);
            workspace_group = aimed_group;
        }
    }
    if target == WindowTarget::SeveralCharts {
        aim::say_several_charts(cx);
        return true;
    }
    let target = target.market();
    log::debug!(
        target: CHART_TRADE_TRACE,
        "new-{} key: the pointer is in no order book, market entry on {target:?}",
        if short { "short" } else { "long" }
    );
    backend.update(cx, |b, bcx| {
        market_entry(b, bcx, target, workspace_group.as_deref(), short)
    });
    true
}

/// The chart under the pointer, whichever window holds it, or `None` when there is none.
///
/// One lookup for every cursor-addressed action. Placement needs the handle itself, to tell "no
/// chart" from "the chart refused" and trace the difference; the rest go through
/// [`with_hovered_chart`]. Both read it HERE so that a future refinement — a stale weak handle
/// dropped, hover resolved differently — cannot send cancel and placement to different charts.
fn hovered_chart(backend: &Entity<Backend>, cx: &App) -> Option<Entity<crate::panels::ChartPanel>> {
    backend
        .read(cx)
        .hovered_chart
        .clone()
        .and_then(|w| w.upgrade())
}

/// Whether the pointer rests on a chart at all — the scope of the Tab repeat rule in `boot.rs`.
///
/// Over a chart Tab is the cancel key and a held one is a sweep across order lines, not a walk
/// through the controls; anywhere else a held Tab keeps its ordinary auto-repeat navigation.
pub fn chart_hovered(backend: &Entity<Backend>, cx: &App) -> bool {
    hovered_chart(backend, cx).is_some()
}

/// Run `f` against the globally hovered chart panel, if there is one.
///
/// `false` means no chart is hovered, which leaves the key event free to keep propagating.
fn with_hovered_chart(
    backend: &Entity<Backend>,
    cx: &mut App,
    f: impl FnOnce(&mut crate::panels::ChartPanel, &mut Context<crate::panels::ChartPanel>) -> bool,
) -> bool {
    match hovered_chart(backend, cx) {
        Some(chart) => chart.update(cx, f),
        None => false,
    }
}

/// Apply the policies that belong to the action itself, before a window's own routing.
///
/// Every window's `on_hotkey` calls this once, ahead of its own match, so a third window inherits
/// both rules instead of restating them. The trade window routes no cursor-addressed or
/// order-creating action and filters to its own actions before this would run, so it deliberately
/// does not call it. `true` means the event is spent and the caller stops.
///
/// - **Auto-repeat**: a held key repeats at the system rate. That is harmless for a toggle and
///   multiplies anything that creates orders, so a repeat of such an action is consumed and does
///   nothing — consumed rather than merely ignored, or the repeats of a bound key would sail on to
///   whatever else that key means in the window.
/// - **Cursor-addressed target**: a hotkey has no click, so the order the pointer rests on is the
///   one the user means, the rule the built-in Tab/Delete cancellation already follows. Split needs
///   it; with nothing hovered it falls through to [`apply`]'s market-level split, which the core
///   performs only when the market has exactly one active sell order.
///
/// Escape's own rule lives in [`escape_leaves_sells_zone`], which the same callers run first.
/// A button shares the edit gate but supplies its own address even for Split.
pub(crate) fn pre_dispatch<'a>(
    action: HotkeyAction,
    origin: impl Into<Origin<'a, bool>>,
    backend: &Entity<Backend>,
    window: &Window,
    cx: &mut App,
) -> bool {
    if crate::shell::editor::gate::spends(action, backend, window, cx) {
        return true;
    }
    let Origin::Key(is_held) = origin.into() else {
        return false;
    };
    if is_held && action.suppress_on_repeat() {
        return true;
    }
    match action {
        HotkeyAction::SplitOrder { .. }
            if chart_hovered(backend, cx)
                && crate::panels::ExchangeBooksPanel::over_fixed_book(backend, window, cx) =>
        {
            false
        }
        HotkeyAction::SplitOrder { parts } => with_hovered_chart(backend, cx, |panel, pcx| {
            panel.split_hovered_order(parts, pcx)
        }),
        // The chart under the pointer owns the figures the user has been drawing, whichever window
        // holds the keyboard.
        HotkeyAction::FigUndo => match hovered_chart(backend, cx) {
            // Consumed whether or not anything was deleted, which is where this parts company with
            // the split above: falling through from a chart that has nothing drawn would send a
            // DESTRUCTIVE key on to the calling window's active chart — a different chart, off to
            // the side, that the user is not looking at. `FigAlert` refuses on the same grounds.
            Some(chart) => {
                // `target_at_cursor` and NOT `active_target`: a panel holds several PANES, and the
                // one the pointer is in is the chart the user means. `active_target` answers the
                // panel's own active pane, so over a stack it would delete the newest figure of a
                // NEIGHBOURING coin — and send that coin's alert delete to the core.
                if let Some((core, market)) = chart.read(cx).target_at_cursor() {
                    backend.update(cx, |b, bcx| {
                        if b.undo_last_figure(core, &market) {
                            bcx.notify();
                        }
                    });
                }
                true
            }
            // The pointer is on no chart at all, so there is no chart this means. Unhandled, like
            // every other cursor-addressed action with nothing under the cursor.
            None => false,
        },
        _ => false,
    }
}

/// Perform a slot's action for a press on a chart, exactly as a key press would.
///
/// The click half of a keyboard slot (`hotkeys.toml` `[action_clicks]`) resolves to the same
/// [`HotkeyAction`] as the key, and it must take the same road: [`pre_dispatch`] first — the
/// cursor-addressed policies, split on the hovered order, figure undo on the hovered chart — then
/// the WINDOW's own dispatch, which is where the scale, the chart switch, the shot and the
/// placement of a manual order are routed. Reached through the window's root view rather than by
/// a second copy of that routing. Every window's root is `moon_ui::Root`, which carries the real
/// view as an `AnyView`. A separate preset dock uses its current owner's Shell with the physical
/// window of the gesture, so pointer bindings, shots and chart commands keep their own target.
///
/// Called DEFERRED from the chart's mouse handler (`Window::defer`), never inline: the handler
/// runs with the panel leased, and both `pre_dispatch` and the shell's routing reach for the
/// hovered chart — which is that very panel — through `Entity::update`. Inline, the second lease
/// would panic; deferred, the press is consumed at once and the action runs when the lease is
/// released, still within the same event's turn.
///
/// Returns:
///     Whether a window routed the action. `false` for a window whose root wraps neither host —
///     the diagnostics debug window is the one that draws a chart, and it routes no key press
///     either, so a click there answers exactly as a key does: nothing, with a warning.
///
/// `clicked` is the pane the press landed on. A group window's routing finds it on its own — the
/// hovered chart is the clicked one — but a detached window's key routing acts on the WINDOW's
/// market, which for a multi-coin window is the anchor or nothing; a click names its pane instead.
pub fn dispatch_from_chart(
    action: HotkeyAction,
    clicked: Option<(CoreId, String)>,
    backend: &Entity<Backend>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    if crate::window::preset_window::retired(backend.read(cx), window.window_handle()) {
        return true;
    }
    if pre_dispatch(action, false, backend, window, cx) {
        return true;
    }
    // Not `Root::read`: that one panics on a window whose root is something else, and a warning
    // is the right answer to a window nobody expected a chart in.
    let inner = window
        .root::<moon_ui::Root>()
        .flatten()
        .map(|root| root.read(cx).view().clone());
    let routed = inner.and_then(|inner| match inner.downcast::<crate::shell::Shell>() {
        Ok(shell) => {
            // A click is never an auto-repeat, so the cursor-addressed cancel always sends.
            Some(shell.update(cx, |shell, scx| {
                shell.dispatch_hotkey(action, HotkeyPress::POINTER, window, scx)
            }))
        }
        Err(other) => match other.downcast::<crate::window::preset_window::PresetHost>() {
            Ok(host) => Some(host.update(cx, |host, cx| host.dispatch(action, window, cx))),
            Err(other) => other
                .downcast::<crate::chart_tabs::DetachedChartHost>()
                .ok()
                .map(|host| {
                    host.update(cx, |host, hcx| {
                        host.dispatch_hotkey_at(
                            action,
                            clicked.into(),
                            HotkeyPress::POINTER,
                            window,
                            hcx,
                        )
                    })
                }),
        },
    });
    routed.unwrap_or_else(|| {
        log::warn!("a chart click resolved to {action:?}, but its window has no hotkey routing");
        false
    })
}

/// Let Escape leave the Sells-to-zone mode, or put the cut tool down, before anything else acts on
/// it. What is said of the mode below holds for the tool.
///
/// Matched on the RAW key rather than on a resolved action: the mode's own posture is Ctrl held
/// down, and `resolve` only reads Escape as "close the chart" when no modifier is present — so
/// Ctrl+Escape, which is what a hand still on the modifier actually presses, would otherwise reach
/// nothing at all. A mode entered by a key needs a way out that is not the same key.
///
/// Consumes the press when it disarms, so the SECOND Escape closes the chart exactly as before.
/// Every window calls this ahead of its own routing, which is why it takes the event and not an
/// action.
///
/// The one exception is the trade window (`trade_window::on_key`): it is an Escape-handling root
/// that does NOT call this, and has not since before the window grew a hotkey route at all.
/// `sells_zone_arm` is Backend-wide state, so the mode can be armed from a live chart and still be
/// armed while a trade window holds the keyboard. Escape pressed there closes the window (or its
/// ⚙ popup) and leaves the mode armed, so the trained "Escape cancels the mode" does not hold in
/// that one window. This is a KNOWN GAP, not a design: do not take this paragraph as permission
/// to leave it. The callers that DO run it are `Shell::on_hotkey`, `DetachedChartHost::on_hotkey`
/// and, ahead of both while a coin list is open, `controls::coin_search::dismissible`.
pub fn escape_leaves_sells_zone(
    ev: &KeyDownEvent,
    backend: &Entity<Backend>,
    cx: &mut App,
) -> bool {
    if ev.keystroke.key != "escape" {
        return false;
    }
    backend.update(cx, |b, bcx| {
        let left = b.end_tool_modes();
        if left {
            bcx.notify();
        }
        left
    })
}

/// A silencing group blocks arming a hidden drawing tool but always allows disarming.
///
/// The picker is the only place that shows an armed tool or Sells-to-zone and the only way out of
/// either with the mouse, and the next Ctrl+clicks would act under a mode the operator cannot
/// see — the same rule as hidden F/S slots and manual strategies. A key that turns a mode OFF (the
/// active tool's own key, a second Sells-to-zone press) still works: a mode armed before Lite hid
/// the picker must keep a way out.
fn lite_silences_drawing(b: &Backend, group: &str, action: HotkeyAction) -> bool {
    let turns_off = match action {
        HotkeyAction::FigTool(tool) => {
            let over = b.sells_zone_armed() || b.cut_armed();
            b.fig_draw_mode && b.fig_tool == tool && !over
        }
        HotkeyAction::SellsToRect => b.sells_zone_armed(),
        _ => false,
    };
    !turns_off && Backend::hotkey_silenced(&b.layout, group, action)
}

/// Keys can resolve a pointer market independently of the window's whole-core address.
pub(crate) struct KeyAim {
    pub target: Option<(CoreId, String)>,
    pub active_core: Option<CoreId>,
}

/// Execute a shared backend action against the caller's trading context.
///
/// A button owns its visible shortcut and must still match its painted target. Keys keep
/// the pointer aim and the hidden-control policy. `group` owns size and exit hotkeys. `true`
/// means the action was handled and the caller should stop key propagation; for command-sending
/// actions it does not guarantee remote success. Actions that require caller-level window,
/// hovered-chart, group-revision, or application context return `false` for caller routing.
pub(crate) fn apply(
    action: HotkeyAction,
    b: &mut Backend,
    bcx: &mut Context<Backend>,
    group: &str,
    origin: Origin<'_, KeyAim>,
) -> bool {
    use HotkeyAction as A;
    let (target, active_core, button) = match origin {
        Origin::Key(aim) => (aim.target, aim.active_core, None),
        Origin::Button(activation) => {
            if !activation.current(b, bcx) {
                return false;
            }
            (
                activation.mark().map(|mark| mark.market.clone()),
                activation.core(),
                Some(activation),
            )
        }
    };
    let key = button.is_none();
    #[cfg(test)]
    if action.addresses_market()
        && let Some(target) = &target
    {
        AIMED.with_borrow_mut(|aimed| aimed.push((action, target.clone())));
    }
    match action {
        // In silencing groups a hidden drawing picker consumes an arming key and does
        // nothing; see `lite_silences_drawing`.
        A::FigTool(_) | A::SwitchFigure | A::SellsToRect
            if key && lite_silences_drawing(b, group, action) =>
        {
            true
        }
        A::FigTool(tool) => {
            // The armed mode ends first, so the toggle below tests the user's OWN tool: the mode
            // leaves `Channel` selected, and testing that instead would make the Zone binding turn
            // drawing off rather than select the Zone.
            // The cut tool stood over whatever was selected, so its key takes the tool in hand.
            let over = b.cut_armed();
            b.end_tool_modes();
            // Repeating the active tool disables drawing; another tool selects it and enables drawing.
            if b.fig_draw_mode && b.fig_tool == tool && !over {
                b.fig_draw_mode = false;
            } else {
                b.select_fig_tool(tool);
            }
            bcx.notify();
            true
        }
        A::SwitchFigure => {
            // The key always cycles. A pressed custom button also offers a way out of
            // drawing when the picker is hidden. The temporary sell zone and the cut tool are
            // separate tools, so the cycle starts from the tool they stood over.
            let stop = button.is_some_and(|face| face.pressed);
            b.end_tool_modes();
            if stop {
                b.fig_draw_mode = false;
            } else {
                b.select_fig_tool(b.next_fig_tool());
            }
            bcx.notify();
            true
        }
        A::FigAlert => {
            // Consumed whenever a figure is selected, even if arming was refused — a tool the core
            // has no type for, or a figure shared across cores, refuses the toggle, and letting the
            // key fall through would be a surprise rather than a refusal. With NO selection the key
            // is not ours, exactly as `FigDelete` leaves it.
            if b.fig_selected.is_none() {
                false
            } else {
                if b.toggle_selected_figure_alert() {
                    bcx.notify();
                }
                true
            }
        }
        // Aimed at the cursor first, which `apply` has no view of: the caller routes it through
        // `fig_delete_or_cancel`.
        A::FigDelete => false,
        // A silenced key must not propagate to another binding.
        A::OrderSize(_) if key && Backend::hotkey_silenced(&b.layout, group, action) => true,
        A::OrderSize(i) => {
            b.set_order_size_sel(group, i);
            b.order_size_rev = b.order_size_rev.wrapping_add(1);
            bcx.notify();
            true
        }
        // Auto Overview draws no manual-strategy cluster (`chrome::terminal_chrome::header`), so
        // the hotkey has nothing to report back through: `active_core` there is the group's
        // FALLBACK core, and firing this would enable MS on that one server with
        // no switch, no pill and no summary on screen to say it happened — and the next order
        // would go out under it. Refusing lets the key propagate, exactly like the no-core arm.
        A::ManualStrategy(_) if b.is_auto_overview_scope(group) => false,
        // Manual-strategy keys only enable or switch, so the hidden cluster has no exit key.
        A::ManualStrategy(_) if Backend::hotkey_silenced(&b.layout, group, action) => true,
        // Clippy's suggested collapsible_match rewrite does not compile: folding
        // the inner `if` into this match leaves `Some(_)` uncovered because the
        // previous `ManualStrategy` arm is a guard.
        #[allow(clippy::collapsible_match)]
        A::ManualStrategy(i) => match active_core {
            Some(core) => {
                if crate::controls::select_manual_strategy(b, core, i) {
                    b.order_size_rev = b.order_size_rev.wrapping_add(1);
                    bcx.notify();
                    true
                } else {
                    false
                }
            }
            None => false,
        },
        // Lite: the sell-preset twin of the size gate above.
        A::SellPreset(_) if key && Backend::hotkey_silenced(&b.layout, group, action) => true,
        A::SellPreset(i) => {
            if b.edit_group_exit(group, ClientSettingsEdit::SelectFixedSellSlot(i + 1)) {
                b.order_size_rev = b.order_size_rev.wrapping_add(1);
                bcx.notify();
                true
            } else {
                false
            }
        }
        A::CancelBuy => match target {
            Some((core, market)) => {
                if b.cancel_buy_orders(core, &market) == 0 && !key {
                    warn_send_failure(bcx);
                }
                true
            }
            None => false,
        },
        A::CancelAllBuys => match active_core {
            Some(core) => {
                let report = b.cancel_all_buys_for_core(core);
                if !key {
                    show_cancellation_failures(report, bcx);
                }
                true
            }
            None => false,
        },
        // Consumed even with no core online: the key is ours, and the summary line in the log
        // says that nothing went out.
        A::CancelAllBuysAllCores => {
            let report = b.cancel_all_buys_all_cores();
            if !key {
                show_cancellation_failures(report, bcx);
            }
            true
        }
        // The market guard is shared. Only a placed button follows a moving chart mark.
        A::PanicSell => match target {
            Some((core, market)) => {
                let result = match button {
                    None => b.panic_sell_hotkey(core, market),
                    Some(activation) => activation.panic_press(b, core, market),
                };
                match result {
                    PanicPress::Accepted => bcx.notify(),
                    PanicPress::Refused if !key => warn_send_failure(bcx),
                    PanicPress::Absorbed | PanicPress::Refused => {}
                }
                // Consumed rather than merely ignored, same as `pre_dispatch`: the key is ours
                // even when the press itself was absorbed, and must not fall through.
                true
            }
            None => false,
        },
        A::PanicSellOne => match target {
            Some((core, market)) => {
                if let Err(error) = b.session.market_sell_position(core, market) {
                    log::warn!("hotkey market sell position failed: {error}");
                    warn_send_failure(bcx);
                }
                true
            }
            None => false,
        },
        A::JoinSells => match target {
            Some((core, market)) => {
                let Some(short) = b.manual().join_side(core, &market) else {
                    warn_in_active_window(
                        bcx,
                        rust_i18n::t!("errors.join_side", market = market).to_string(),
                    );
                    return true;
                };
                if let Err(error) = b.session.join_sells(core, market, short) {
                    log::warn!("hotkey join sells failed: {error}");
                    if !key {
                        warn_send_failure(bcx);
                    }
                }
                true
            }
            None => false,
        },
        A::ClickImmunity { on } => match target {
            Some((core, market)) => {
                let target = moon_core::feed::ImmunityTarget::Market(market);
                if let Err(error) = b.session.set_click_immunity(core, target, on) {
                    log::warn!("hotkey click immunity failed: {error}");
                }
                true
            }
            None => false,
        },
        A::SplitOrder { parts } => match target {
            Some((core, market)) => {
                if let Err(error) = b.session.split_order_for_market(core, market, parts) {
                    log::warn!("hotkey split order failed: {error}");
                    if !key {
                        warn_send_failure(bcx);
                    }
                }
                true
            }
            None => false,
        },
        A::ShiftOrder { sell, up } => match target {
            Some((core, market)) => match shift_orders(b, core, &market, sell, up) {
                Ok(handled) => handled,
                Err(error) => {
                    log::warn!("hotkey shift orders failed: {error}");
                    if !key {
                        warn_send_failure(bcx);
                    }
                    true
                }
            },
            None => false,
        },

        // Arms the draw; it sends nothing by itself, so it needs no target. The band is placed on
        // the chart that is clicked, and THAT chart's market is the one the command addresses.
        A::SellsToRect => {
            b.toggle_sells_zone_arm();
            bcx.notify();
            true
        }
        // Caller-routed actions have mixed scope: scale is window-specific; cursor placement,
        // cancellation and the figure undo use `Backend::hovered_chart`; switching and active-chart
        // closing are group-local; reset and close-all are application-global; and the chart shot
        // needs the OS window plus the clipboard, neither of which reaches this function.
        A::ScalePlus
        | A::ScaleMinus
        | A::SuperZoomIn
        | A::SuperZoomOut
        | A::CenterChart
        | A::ToggleLive
        | A::NewLong
        | A::NewShort
        | A::FigUndo
        | A::SwitchCharts
        | A::StepChartTab { .. }
        | A::ResetWindows
        | A::CancelHoveredOrder
        | A::CloseAllCharts
        | A::CloseActiveChart
        | A::ChartShot
        | A::ReportProblem => false,
    }
}

/// Resolve book placements in page order, preserving limit and pending priority.
/// A market entry requires an exact modifier so Alt+Shift cannot take a move or X-scale sync.
pub(crate) fn book_placement(
    hotkeys: &HotkeysConfig,
    modifiers: Modifiers,
    matches: impl Fn(MouseGestureBinding) -> bool,
) -> Option<Placement> {
    let intent = GestureSlot::OWN.into_iter().find_map(|slot| {
        let placement = slot.placement()?;
        matches(hotkeys.gesture(slot)).then_some(placement)
    })?;
    if matches!(intent, Placement::Market { .. })
        && ![
            Modifiers::default(),
            Modifiers::control(),
            Modifiers::alt(),
            Modifiers::shift(),
        ]
        .contains(&modifiers)
    {
        return None;
    }
    Some(intent)
}

/// How far through the touch Moonbot's New Long prices its order on a futures market: 0.3%.
///
/// Quoted from `TCryptoPumpTool.ActionNewLongExecute` in GitHub #1398, together with
/// [`MARKET_ENTRY_SPOT_FACTOR`]. The margin is what turns a limit into a market entry: it has to
/// cross the book by enough to fill against a quote that may be a couple of seconds old.
pub(crate) const MARKET_ENTRY_FUTURES_FACTOR: f64 = 1.003;

/// The same margin on a spot market: 2%.
pub(crate) const MARKET_ENTRY_SPOT_FACTOR: f64 = 1.02;

/// The limit price of a market entry, as Moonbot's New Long computes it.
///
/// A long crosses at `max(ask, last) * factor` and a short at `min(bid, last) / factor`: the worse
/// of the touch and the last trade for the trader, moved further through the book by the margin,
/// so the order fills now rather than resting.
///
/// The touch is REQUIRED; the last trade is optional. Without the touch there is nothing to cross:
/// a long priced off the last trade alone may rest below the ask, and the order's exits would be
/// measured from that invented price — `manual_expected_fill` returns its input unchanged when the
/// quote has no side to compare with, so a 1% stop on a spot long would sit above the market and
/// trigger at once. Moonbot sends nothing in the same case for a short (`min(0, last) = 0`).
///
/// Args:
///     short: Position side.
///     futures: Whether the market is a derivative, which picks the margin.
///     touch: The best ask for a long, the best bid for a short.
///     last: The last trade price.
///
/// Returns:
///     The limit price, or `None` when neither input is a usable price.
pub(crate) fn market_entry_price(
    short: bool,
    futures: bool,
    touch: Option<f64>,
    last: Option<f64>,
) -> Option<f64> {
    let live = |p: &f64| p.is_finite() && *p > 0.0;
    let touch = touch.filter(live)?;
    let reference = match last.filter(live) {
        Some(last) if short => touch.min(last),
        Some(last) => touch.max(last),
        None => touch,
    };
    let factor = if futures {
        MARKET_ENTRY_FUTURES_FACTOR
    } else {
        MARKET_ENTRY_SPOT_FACTOR
    };
    Some(if short {
        reference / factor
    } else {
        reference * factor
    })
}

/// Send one immediate manual order with the stop the trader sees — the one send step every manual
/// entry shares, the chart's placement click and the New Long key's market entry alike.
///
/// The visible stop is queued before the order because it attaches to whatever order appears next
/// in this market; a send that fails takes it back, or it would land on somebody else's next order.
/// Only a stop THIS call queued is cancelled: the queue keeps one entry per order, and popping one
/// that was never pushed would take an earlier order's stop instead.
///
/// Args:
///     b: Backend holding the session and the manual-trading state.
///     core: Core the order goes to.
///     market: Market it is placed on.
///     price: Limit price.
///     short: Position side.
///     terms: Size, strategy and exits resolved for this order by `Backend::manual_order_terms`.
///
/// Returns:
///     The session's answer: `Ok` means queued for the core, not filled.
pub(crate) fn send_manual_limit(
    b: &mut Backend,
    core: CoreId,
    market: &str,
    price: f64,
    short: bool,
    terms: &ManualOrderTerms,
) -> anyhow::Result<()> {
    let queued_stop = b.queue_visible_stop(core, market, price, short, terms.exit);
    b.session.place_order(
        core,
        market.to_string(),
        short,
        price,
        terms.size_base,
        terms.strategy_id,
        terms.exit,
        terms.planned_sell.unwrap_or(0.0),
        terms.sync_exit,
        queued_stop,
    )
}

/// Resolve terms at the crossing price with no size override. Both market hotkeys and book
/// gestures use the toolbar selection, including its conversion into the market's collateral.
pub(crate) fn market_entry_terms<T>(
    short: bool,
    futures: bool,
    touch: Option<f64>,
    last: Option<f64>,
    resolve: impl FnOnce(f64, bool, Option<f64>) -> T,
) -> Option<(f64, T)> {
    let price = market_entry_price(short, futures, touch, last)?;
    Some((price, resolve(price, short, None)))
}

/// Place Moonbot's New Long / New Short on the target of a market gesture or hotkey (#1398).
///
/// The gesture supplies the clicked pane and the key uses [`new_long`]'s aim. Neither sets a price:
/// [`market_entry_price`] reads the core's quote and the last trade. Size, strategy and exits come
/// from `Backend::manual_order_terms`, the same resolution a chart click uses, and the send is
/// [`send_manual_limit`], the same step. A core `workspace_group` may not trade is refused, as the
/// chart's own placement refuses it (`ChartPanel::place_order_at_pos`).
///
/// Every way this press can send nothing is put on screen as well as in the log. A key gives no
/// visual feedback of its own, and a silent refusal is what the issue's traders read as "the
/// hotkey does not work".
///
/// Return the crossing price only after enqueue.
pub(crate) fn market_entry(
    b: &mut Backend,
    cx: &mut Context<Backend>,
    target: Option<(CoreId, String)>,
    workspace_group: Option<&str>,
    short: bool,
) -> Option<f64> {
    let side = if short { "short" } else { "long" };
    let Some((core, market)) = target else {
        log::warn!("market entry {side}: no active chart market, nothing sent");
        warn_in_active_window(
            cx,
            rust_i18n::t!("hotkeys.market_entry.no_market").to_string(),
        );
        return None;
    };
    if !b.workspace_action_allows_core(workspace_group, core) {
        log::warn!(
            "market entry {side}: {} market={market} is outside this window's workspace, \
             nothing sent",
            moon_core::feed::core_label(core)
        );
        warn_in_active_window(
            cx,
            rust_i18n::t!("hotkeys.market_entry.not_in_workspace", market = market).to_string(),
        );
        return None;
    }
    let kind = b
        .session
        .core_venues()
        .get(&core)
        .and_then(|venue| venue.resolved())
        .map(|venue| venue.kind);
    let futures = match kind {
        Some(moon_core::venue::MarketKind::Spot) => false,
        Some(moon_core::venue::MarketKind::Futures | moon_core::venue::MarketKind::Quarterly) => {
            true
        }
        // The margin differs almost sevenfold between the two, so guessing is not an option: a
        // spot margin on a futures market crosses 2% deep, a futures one on spot may not fill.
        None => {
            log::warn!(
                "market entry {side}: {} market={market} has no known market type yet, \
                 nothing sent",
                moon_core::feed::core_label(core)
            );
            warn_in_active_window(
                cx,
                rust_i18n::t!("hotkeys.market_entry.no_venue", market = market).to_string(),
            );
            return None;
        }
    };
    let source = b.session.market_source();
    let touch = source.touch_price(core, &market, !short);
    let last = source.latest_price(core, &market).ok().map(f64::from);
    let Some((price, terms)) =
        market_entry_terms(short, futures, touch, last, |price, short, size| {
            b.manual_order_terms(core, &market, price, short, size)
        })
    else {
        log::warn!(
            "market entry {side}: {} market={market} has no {} in the core's quote, \
             nothing sent",
            moon_core::feed::core_label(core),
            if short { "bid" } else { "ask" }
        );
        warn_in_active_window(
            cx,
            rust_i18n::t!("hotkeys.market_entry.no_price", market = market).to_string(),
        );
        return None;
    };
    let terms = match terms {
        Ok(terms) => terms,
        // Already in the trader's words: the same refusal a chart click shows.
        Err((kind, reason)) => {
            log::warn!(
                "market entry {side} refused: {} market={market} reason={kind}",
                moon_core::feed::core_label(core)
            );
            warn_in_active_window(cx, reason);
            return None;
        }
    };
    match send_manual_limit(b, core, &market, price, short, &terms) {
        Ok(()) => {
            log::info!(
                "market entry: {} market={market} side={side} price={price:.8} touch={touch:?} \
                 last={last:?} futures={futures} size={} usd={:?}",
                moon_core::feed::core_label(core),
                terms.size_base,
                terms.size_usd,
            );
            Some(price)
        }
        Err(error) => {
            log::warn!(
                "market entry failed: {} market={market} price={price:.8}: {error:#}",
                moon_core::feed::core_label(core)
            );
            warn_in_active_window(
                cx,
                rust_i18n::t!("hotkeys.market_entry.failed", market = market).to_string(),
            );
            None
        }
    }
}

#[cfg(test)]
thread_local! {
    /// The toasts of this test: MoonUI does not give the text of a notification back.
    pub(crate) static WARNED: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// The market commands [`apply`] addressed to a core in this test.
    pub(crate) static AIMED: std::cell::RefCell<Vec<(HotkeyAction, (CoreId, String))>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The receiving channel can close before the connection badge changes.
fn warn_send_failure(cx: &mut App) {
    warn_in_active_window(cx, rust_i18n::t!("core_expert.svc_not_sent").to_string());
}

/// Never call a rejected batch empty or imply that accepted markets were skipped.
fn show_cancellation_failures(report: BuyCancelReport, cx: &mut App) {
    match (report.accepted, report.attempted) {
        (0, 0) => warn_in_active_window(cx, rust_i18n::t!("own_button.no_orders").to_string()),
        (0, _) => warn_send_failure(cx),
        (accepted, total) if accepted < total => warn_in_active_window(
            cx,
            rust_i18n::t!(
                "own_button.partial_cancel",
                accepted = accepted,
                total = total
            )
            .to_string(),
        ),
        _ => {}
    }
}

/// Show a warning toast in the window that holds the input — the one the key was pressed or the
/// chart clicked in. The one copy of this step: the market-entry refusals and the chart's
/// placement refusal both come through here.
///
/// Deferred, because the callers run inside an entity update (the backend's, the chart panel's)
/// whose window may be mid-update too.
pub(crate) fn warn_in_active_window(cx: &mut App, text: String) {
    #[cfg(test)]
    WARNED.with_borrow_mut(|said| said.push(text.clone()));
    let Some(handle) = cx.active_window() else {
        return;
    };
    cx.defer(move |app| {
        let _ = handle.update(app, |_, window, app| {
            use moon_ui::MoonWindowExt as _;
            window.push_notification(moon_ui::MoonNotification::warning(text), app);
        });
    });
}

/// Spread the market's sell orders across a price band, as Moonbot's "sells to rectangle" does.
///
/// `a` and `z` are the band's two prices in the order they were drawn or stored; ordering them is
/// [`moon_core::session::Session::sells_to_zone`]'s job. ONE command goes out, carrying only the
/// market and the two prices. The core selects one side and spreads its exits. The moved orders
/// come back through the ordinary order stream.
///
/// Shared by both ways to name a band — a band drawn in Ctrl+S mode, whose figure is never
/// stored, and the right-click entry on a Zone or Rect that is.
pub(crate) fn sells_to_zone(b: &mut Backend, core: CoreId, market: &str, a: f64, z: f64) {
    // Refuse a band no thinner than one price STEP of this market — the authoritative number, not a
    // constant picked here: below it every sell rounds onto the same level, which is the opposite of
    // spreading them. An unknown step falls back to demanding two distinct prices. Logged, like the
    // other refusals, because the ways this key can legitimately do nothing — no band, a flat one,
    // no sell order, a core that is not connected — are otherwise indistinguishable from a command
    // that went out, and this one moves live money.
    let thin = match b.session.market_source().price_step(core, market) {
        Some(step) => (a - z).abs() < step,
        None => a == z,
    };
    if thin || !(a.is_finite() && z.is_finite()) || a <= 0.0 || z <= 0.0 {
        log::warn!(
            "sells to zone: {} market={market} zone {a:.8}..{z:.8} is thinner than one price step or out of range, nothing sent",
            moon_core::feed::core_label(core)
        );
        return;
    }
    // Logged AFTER the send, so the line means "this left the terminal" rather than "this was about
    // to": in a mode that draws band after band, an overstating log is the only record anyone has.
    match b.session.sells_to_zone(core, market.to_string(), a, z) {
        Ok(()) => log::info!(
            "sells to zone: {} market={market} zone={:.8}..{:.8}",
            moon_core::feed::core_label(core),
            a.min(z),
            a.max(z),
        ),
        Err(error) => log::warn!("sells to zone failed: {error}"),
    }
}

/// Shift the active market's orders of one side by [`SHIFT_PERCENT`], as Moonbot's ±1% does.
///
/// One command per press, not one per order: the core selects the orders by their own phase and
/// does the arithmetic, which is both what Moonbot's action means and the only way the two sides
/// stay consistent — the previous local loop replaced each order individually by one price STEP,
/// a different action wearing the same name.
///
/// That hands the selection to the core, and it does not draw the same line the chart's own drag
/// does: a partially filled entry is still in its buy phase and moves here, while dragging its line
/// refuses it. The core's phase is the authoritative answer, and matching Moonbot is the point.
fn shift_orders(
    b: &mut Backend,
    core: CoreId,
    market: &str,
    sell: bool,
    up: bool,
) -> anyhow::Result<bool> {
    if let Err(phase) = shift_phase(b, core, market, sell) {
        log::warn!(
            "hotkey shift orders: {} market={market} has no order in {phase}, nothing sent",
            moon_core::feed::core_label(core),
        );
        return Ok(false);
    }
    let percent = if up { SHIFT_PERCENT } else { -SHIFT_PERCENT };
    log::info!(
        "hotkey shift orders: {} market={market} side={} percent={percent:+}",
        moon_core::feed::core_label(core),
        if sell { "sell" } else { "buy" },
    );
    b.session
        .shift_orders_percent(core, market.to_string(), sell, percent)?;
    Ok(true)
}

/// Check the core's lifecycle phase for the key and the button. A Buy line alone
/// outlives the entry, and the core silently drops a move without any candidates.
pub(crate) fn shift_phase(
    b: &Backend,
    core: CoreId,
    market: &str,
    sell: bool,
) -> Result<(), &'static str> {
    let phase = if sell { "SellSet" } else { "BuySet" };
    b.session
        .store()
        .core(core)
        .is_some_and(|data| {
            data.orders
                .iter()
                .any(|order| order.market == market && order.status == phase)
        })
        .then_some(())
        .ok_or(phase)
}
