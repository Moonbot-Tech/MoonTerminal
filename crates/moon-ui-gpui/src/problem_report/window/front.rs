//! Activation history for the report entry. Never infer ownership from a translated title.
use super::*;
use crate::{
    Backend,
    problem_report::covers::{ReportWindow, kind_of},
    shell::Shell,
    trade_window::TradeWindowView,
};
use std::time::Instant;

/// Both status layouts reflect the same process-wide opening and mounted phases.
pub(crate) fn is_open(cx: &App) -> bool {
    cx.try_global::<Slot>()
        .is_some_and(|slot| slot.opening || slot.handle.is_some())
}

/// Keep a single tinted report glyph per UI thread across unchanged status renders.
pub(crate) fn icon(color: u32) -> std::sync::Arc<Image> {
    thread_local! {
        static CACHE: RefCell<Option<(u32, std::sync::Arc<Image>)>> = const { RefCell::new(None) };
    }
    CACHE.with_borrow_mut(|cache| {
        if let Some((old, image)) = cache
            && *old == color
        {
            return image.clone();
        }
        let svg = include_str!("../../../../../assets/icons/message-square-warning.svg")
            .replace("currentColor", &format!("#{color:06x}"));
        let image = std::sync::Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()));
        *cache = Some((color, image.clone()));
        image
    })
}

/// Keep the preceding offered window through the activation caused by the entry click.
#[derive(Default)]
struct Active {
    last: Option<AnyWindowHandle>,
    previous: Option<AnyWindowHandle>,
    changed: Option<Instant>,
}
impl Global for Active {}

impl Active {
    /// Duplicate activation notifications must not erase the previous selection.
    fn remember(&mut self, handle: AnyWindowHandle) {
        if self.last != Some(handle) {
            self.previous = self.last.replace(handle);
            self.changed = Some(Instant::now());
        }
    }
}

/// Install once, before the first shell's root is built. Only registered public windows qualify.
pub(crate) fn track(backend: &Entity<Backend>, cx: &mut App) {
    if cx.has_global::<Active>() {
        return;
    }
    cx.set_global(Active::default());
    intercept(backend, hotkey, cx);
    let backend = backend.downgrade();
    cx.observe_new::<Root>(move |_, window, cx| {
        let Some(window) = window else { return };
        let backend = backend.clone();
        let notice = move |window: &Window, cx: &mut App| {
            if !window.is_window_active() {
                return;
            }
            let handle = window.window_handle();
            let Some(b) = backend.upgrade() else { return };
            if kind_of(b.read(cx), handle) != ReportWindow::Never {
                cx.global_mut::<Active>().remember(handle);
            }
        };
        notice(window, cx);
        cx.observe_window_activation(window, move |_, w, cx| notice(w, cx))
            .detach();
    })
    .detach();
}

/// GPUI notifies every interceptor. Respect an editor's lock even after its
/// interceptor stopped ordinary dispatch, including while a field has focus.
pub(crate) fn intercept(
    backend: &Entity<Backend>,
    open: impl Fn(&Entity<Backend>, &mut Window, &mut App) -> bool + 'static,
    cx: &mut App,
) {
    // Detached panels and tools have no shared key root. Their report shortcut must work
    // even if focus is in a table whose dispatch path was replaced by a refresh.
    let keys = backend.downgrade();
    cx.intercept_keystrokes(move |ev, window, cx| {
        let Some(backend) = keys.upgrade() else {
            return;
        };
        let b = backend.read(cx);
        if crate::shell::editor::gate::is_edited(b, window.window_handle()) {
            return;
        }
        let bindings = &b.preview.as_ref().unwrap_or(&b.config).hotkeys;
        let kind = kind_of(b, window.window_handle());
        let typing = window.is_text_input_active();
        if panel_key(kind, &ev.keystroke, bindings, typing) {
            // Stopped keystrokes may never reach the panel's capture listener.
            crate::window::detached::interrupt_books_chord(window, cx);
            if !ev.is_held {
                open(&backend, window, cx);
            }
            cx.stop_propagation();
        }
    })
    .detach();
}

/// Resolve only the report entry on hosts that have no general hotkey dispatcher.
fn panel_key(
    kind: ReportWindow,
    key: &Keystroke,
    bindings: &moon_core::config::HotkeysConfig,
    typing: bool,
) -> bool {
    if kind != ReportWindow::Panel {
        return false;
    }
    // The interceptor precedes the input's action bindings, including alternate paste and word moves.
    if typing
        && (cfg!(target_os = "macos") && key.modifiers.control && key.key == "e"
            || matches!(
                key.key.as_str(),
                "a" | "c"
                    | "v"
                    | "x"
                    | "y"
                    | "z"
                    | "insert"
                    | "delete"
                    | "backspace"
                    | "left"
                    | "right"
                    | "up"
                    | "down"
                    | "home"
                    | "end"
                    | "pageup"
                    | "pagedown"
            ))
    {
        return false;
    }
    let event = KeyDownEvent {
        keystroke: key.clone(),
        is_held: false,
        prefer_character_input: false,
    };
    crate::hotkeys::resolve(&event, bindings, typing)
        == Some(crate::hotkeys::HotkeyAction::ReportProblem)
}

/// Frozen display details for the trader only. None of these enter Press or the collector.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LocalFault {
    pub name: String,
    pub elapsed_ms: Option<u64>,
    pub retrying: bool,
}

/// Open the same report while keeping the private name outside the worker request.
pub(crate) fn report_fault(
    uid: u64,
    key: &'static str,
    detail: LocalFault,
    window: &mut Window,
    cx: &mut App,
) {
    super::open_local(
        Press {
            at: moon_core::util::time::now_unix_ms_i64(),
            pressed: Instant::now(),
            origin: Origin::CoreFault {
                uid,
                reason: Some(key.into()),
            },
            core: Some(uid),
            coin: None,
            from: Some(window.window_handle()),
        },
        Some(detail),
        window,
        cx,
    );
}

/// Copy the public facts of the entry. Names, titles and order quantities stay on the source view.
pub(crate) fn report_object(
    origin: Origin,
    core: Option<u64>,
    coin: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    super::open(
        Press {
            at: moon_core::util::time::now_unix_ms_i64(),
            pressed: Instant::now(),
            origin,
            core,
            coin,
            from: Some(window.window_handle()),
        },
        window,
        cx,
    );
}

/// Keep the actual key recipient, even when a different window was active a moment earlier.
pub(crate) fn hotkey(backend: &Entity<Backend>, window: &mut Window, cx: &mut App) -> bool {
    let source =
        super::super::facts::window_source(backend.read(cx), window.window_handle().window_id());
    // A trade view is still leased to its listener. Read its record after that lease ends.
    window.defer(cx, move |window, cx| {
        report_object(
            Origin::Hotkey {
                window: Some(source),
            },
            None,
            None,
            window,
            cx,
        );
    });
    true
}

/// Ignore the caller's own activation only during the press interval.
fn choose<T: Copy + PartialEq>(
    caller: T,
    last: Option<T>,
    previous: Option<T>,
    age: Duration,
) -> T {
    if last == Some(caller) && age <= Duration::from_millis(500) {
        previous.unwrap_or(caller)
    } else {
        last.unwrap_or(caller)
    }
}

/// Never hand an already closed window to the collector.
pub(crate) fn before_click(caller: AnyWindowHandle, cx: &App) -> AnyWindowHandle {
    let Some(active) = cx.try_global::<Active>() else {
        return caller;
    };
    let handle = choose(
        caller,
        active.last,
        active.previous,
        active.changed.map_or(Duration::MAX, |at| at.elapsed()),
    );
    if handle != caller && cx.windows().contains(&handle) {
        handle
    } else {
        caller
    }
}

/// A detached window may have disappeared while its report was being edited.
pub(super) fn fallback(cx: &App) -> Option<AnyWindowHandle> {
    cx.windows().into_iter().find(|h| {
        h.downcast::<Root>()
            .and_then(|root| root.read(cx).ok())
            .is_some_and(|root| root.view().clone().downcast::<Shell>().is_ok())
    })
}

/// A foreground deal supplies its own object instead of inheriting the main chart's identity.
pub(super) fn attach_deal(press: &mut Press, window: &Window, cx: &App) {
    // The active window is checked out of App while its callback runs.
    let root = if press.from == Some(window.window_handle()) {
        window
            .root::<Root>()
            .flatten()
            .map(|root| root.read(cx).view().clone())
    } else {
        press
            .from
            .and_then(|h| h.downcast::<Root>())
            .and_then(|root| root.read(cx).ok())
            .map(|r| r.view().clone())
    };
    let Some(view) = root.and_then(|r| r.downcast::<TradeWindowView>().ok()) else {
        return;
    };
    if let Some((trade, display)) = view.read(cx).report_object(cx) {
        press.core = Some(trade.order.uid);
        press.coin = trade.order.coin.clone();
        press.origin = Origin::Deal { trade, display };
    }
}

#[cfg(test)]
pub(crate) mod tests;
