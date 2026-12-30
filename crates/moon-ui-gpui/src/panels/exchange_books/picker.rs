//! Keyboard navigation for the Root-owned fitted core menu.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gpui::*;
use moon_core::session::CoreId;
use moon_ui::{MoonButton, MoonContextMenuOverlay, MoonMenuItem, MoonWindowExt as _};

use super::pointer::Spot;

/// Both input methods invoke the same picker.
type Activate = dyn Fn(&ClickEvent, &mut Window, &mut App);

/// The button suppresses mouse focus. Give keyboard and pointer openings the same return target.
#[derive(IntoElement)]
pub(super) struct Trigger {
    pub button: MoonButton,
    pub pick: Rc<Activate>,
}

impl RenderOnce for Trigger {
    /// The enclosing header is keyed by venue so changing the selected core retains this handle.
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (focus, armed) = window
            .use_keyed_state("book-picker-focus", cx, |_, cx| {
                (cx.focus_handle().tab_stop(true), Rc::new(Cell::new(false)))
            })
            .read(cx)
            .clone();
        let pressed = armed.clone();
        let pick = self.pick;
        let click = pick.clone();
        let ink = moon_ui::MoonPalette::active(cx).accent;
        div()
            .id("book-picker")
            .track_focus(&focus)
            .focus_visible(move |s| s.border_1().border_color(rgb(ink)))
            // GPUI fires keyboard clicks on release. The key that accepted a menu item
            // began on the overlay and must not reopen it when focus comes back.
            .on_key_down(move |event, _, _| {
                pressed.set(
                    matches!(event.keystroke.key.as_str(), "enter" | "space") && !event.is_held,
                );
            })
            .on_click(move |event, window, cx| {
                if matches!(event, ClickEvent::Keyboard(_)) && armed.replace(false) {
                    pick(event, window, cx);
                }
            })
            .child(
                self.button
                    .tab_stop(false)
                    .on_click(move |event, window, cx| {
                        focus.focus(window, cx);
                        click(event, window, cx);
                    }),
            )
    }
}

/// Reuse the same guarded selection for keyboard and mouse activation.
type Choose = dyn Fn(CoreId, &mut App);

/// A highlight is provisional. Only activation runs the panel's normal selection callback.
struct Picker {
    rows: Vec<(CoreId, String)>,
    selected: CoreId,
    index: Cell<usize>,
    position: Point<Pixels>,
    choose: Box<Choose>,
    keys: RefCell<Option<Subscription>>,
    trigger: Option<FocusHandle>,
    owner: AnyWindowHandle,
    /// The whole window below the menu, which the menu hides from the pointer.
    beneath: Spot,
}

/// The picker a panel opened last. The overlay owns the menu and drops it on every dismissal.
pub(super) struct Opened(Weak<Picker>);

impl Opened {
    /// A frame can still hold the old menu after Root has discarded its overlay.
    pub(super) fn dismiss(&self) {
        if let Some(menu) = self.0.upgrade() {
            menu.keys.take();
        }
    }

    /// Whether the menu is still up.
    pub(super) fn is_open(&self) -> bool {
        self.0.upgrade().is_some()
    }

    /// Whether the pointer, known to be in `window`, rests on the menu.
    pub(super) fn covers(&self, window: &Window) -> bool {
        self.0
            .upgrade()
            .is_some_and(|menu| menu.owner == window.window_handle() && !menu.beneath.hit(window))
    }
}

impl Picker {
    /// Return to the same venue after cancellation or a guarded selection.
    fn finish(&self, core: Option<CoreId>, window: &mut Window, cx: &mut App) {
        self.keys.take();
        window.close_context_menu(cx);
        if let Some(core) = core {
            (self.choose)(core, cx);
        }
        if let Some(trigger) = &self.trigger {
            trigger.focus(window, cx);
        }
    }

    /// The overlay owns the only strong references. Replacement or dismissal drops the
    /// keystroke interceptor, including when a different menu replaces this one.
    fn show(self: &Rc<Self>, window: &mut Window, cx: &mut App) {
        let items: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .map(|(i, (core, name))| {
                let menu = self.clone();
                let core = *core;
                MoonMenuItem::with_key(format!("book-core-{core}"), name.clone())
                    .checked(core == self.selected)
                    .selected(i == self.index.get())
                    .on_click(move |_, window: &mut Window, cx: &mut App| {
                        menu.finish(Some(core), window, cx);
                    })
            })
            .collect();
        let (position, beneath) = (self.position, self.beneath.clone());
        let menu = move |_: &mut Window, _: &mut App| {
            div()
                .absolute()
                .inset_0()
                .child(beneath.mark())
                .child(
                    MoonContextMenuOverlay::new("exchange-books-cores")
                        .position(position)
                        .items(items.clone())
                        .open(true)
                        .fit_width(super::view::COLUMN_W, 360.)
                        .on_dismiss(|window, cx| window.close_context_menu(cx)),
                )
                .into_any_element()
        };
        if let Some(root) = window.root::<moon_ui::Root>().flatten() {
            root.update(cx, |root, cx| root.open_context_menu(menu, window, cx));
        }
    }
}

/// Focus the selected core first. Tab and arrows cycle without applying intermediate choices.
pub(super) fn open(
    rows: Vec<(CoreId, String)>,
    selected: CoreId,
    position: Point<Pixels>,
    choose: impl Fn(CoreId, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Option<Opened> {
    let index = rows.iter().position(|(id, _)| *id == selected)?;
    let owner = window.window_handle();
    let menu = Rc::new(Picker {
        rows,
        selected,
        index: Cell::new(index),
        position,
        choose: Box::new(choose),
        keys: RefCell::default(),
        trigger: window.focused(cx),
        owner,
        beneath: Spot::default(),
    });
    let weak = Rc::downgrade(&menu);
    let keys = cx.intercept_keystrokes(move |ev, window, cx| {
        if owner != window.window_handle() {
            return;
        }
        let Some(menu) = weak.upgrade() else { return };
        let key = &ev.keystroke;
        let len = menu.rows.len();
        let i = menu.index.get();
        match key.key.as_str() {
            "up" | "down" | "tab" => {
                let backwards = key.key == "up" || (key.key == "tab" && key.modifiers.shift);
                menu.index
                    .set((i + if backwards { len - 1 } else { 1 }) % len);
                menu.show(window, cx);
            }
            "escape" => menu.finish(None, window, cx),
            "enter" | "space" => menu.finish(Some(menu.rows[i].0), window, cx),
            _ => return,
        }
        window.prevent_default();
        cx.stop_propagation();
    });
    menu.keys.replace(Some(keys));
    menu.show(window, cx);
    Some(Opened(Rc::downgrade(&menu)))
}
