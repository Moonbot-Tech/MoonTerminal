//! Replay a stationary part of the shell while a sibling scrolls.

use std::cell::Cell;
use std::rc::{Rc, Weak};

use crate::chrome::{
    controls::{ControlHost, Facts, HeaderInputs, RowControls},
    lite::LiteView,
    terminal_chrome::HeaderPreset,
};
use gpui::*;
use moon_core::config::presets::sections::bars::{BarId, controls};

/// Frame-local content can contain arena elements. Only the enclosing element owns
/// it, so even a cache hit cannot leave an element in a long-lived entity.
type Content = Cell<Option<Builder>>;

/// Build the region, including any deferred fitting, only when GPUI needs it.
type Builder = Box<dyn FnOnce(&mut Window, &mut App) -> AnyElement>;

/// Window-local presentation inputs that can change without altering a row's data.
/// GPUI also checks bounds and inherited text style before replay.
#[derive(PartialEq)]
struct Presentation {
    scale: f32,
    zoom: f32,
    rem: Pixels,
    viewport: Size<Pixels>,
    active: bool,
    maximized: bool,
    fullscreen: bool,
    focus: Option<WeakFocusHandle>,
    locale: String,
    theme: moon_ui::MoonThemeTokens,
}

/// One stable GPUI identity per region and window, including on an input change.
/// Replacing the entity would reset scroll handles and popover focus under it.
struct Region<K> {
    inputs: Option<K>,
    content: Weak<Content>,
}

impl<K: 'static> Render for Region<K> {
    /// GPUI calls this on a miss, including a refresh or a dirty descendant.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let build = self
            .content
            .upgrade()
            .and_then(|frame| frame.take())
            .expect("mounted shell region");
        build(window, cx)
    }
}

/// Keep the current frame's content available through both layout and prepaint.
/// A cached view can request it in either phase. The child owns all geometry.
struct Frame {
    view: AnyElement,
    _content: Rc<Content>,
}

impl IntoElement for Frame {
    type Element = Self;

    /// Preserve the original flex slot.
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Frame {
    type RequestLayoutState = ();
    type PrepaintState = ();

    /// The view supplies the identity.
    fn id(&self) -> Option<ElementId> {
        None
    }

    /// The frame adds no interactive surface.
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    /// Let the view request its own layout without another flex container.
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.view.request_layout(window, cx), ())
    }

    /// Forward prepaint so GPUI can restore the recorded hitboxes.
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.view.prepaint(window, cx);
    }

    /// Forward paint and input registration to the same view.
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.view.paint(window, cx);
    }
}

/// The shell sometimes needs a region's fit before deciding where to place
/// popovers. A stable key lets it use the previous fit until GPUI requests a draw.
pub(super) struct Slot {
    view: AnyView,
    content: Rc<Content>,
    pub(super) stable: bool,
}

impl Slot {
    /// Preserve the live identity on a miss. Skipping the cache for one frame
    /// discards its recording without scheduling an extra draw.
    pub(super) fn show(
        self,
        style: StyleRefinement,
        build: impl FnOnce(&mut Window, &mut App) -> AnyElement + 'static,
    ) -> AnyElement {
        self.content.set(Some(Box::new(build)));
        Frame {
            view: if self.stable {
                self.view.cached(style)
            } else {
                self.view
            }
            .into_any_element(),
            _content: self.content,
        }
        .into_any_element()
    }
}

/// None keeps transient controls (editors, menus and highlights) live.
pub(super) fn region<K: PartialEq + 'static>(
    id: &'static str,
    inputs: Option<K>,
    window: &mut Window,
    cx: &mut App,
) -> Slot {
    let content = Rc::new(Cell::new(None));
    // Replayed paint skips cover recording. Discard its key until ordinary layout resumes.
    let inputs = inputs
        .filter(|_| !cx.has_active_drag() && !crate::problem_report::covers::active())
        .map(|key| {
            (
                key,
                Presentation {
                    scale: window.scale_factor(),
                    zoom: window.content_zoom(),
                    rem: window.rem_size(),
                    viewport: window.viewport_size(),
                    active: window.is_window_active(),
                    maximized: window.is_maximized(),
                    fullscreen: window.is_fullscreen(),
                    focus: window.focused(cx).map(|handle| handle.downgrade()),
                    locale: rust_i18n::locale().to_string(),
                    theme: moon_ui::MoonTheme::active_tokens(cx),
                },
            )
        });
    let view = window.use_keyed_state(id, cx, |_, _| Region {
        inputs: None,
        content: Weak::new(),
    });
    let stable = view.update(cx, |region, _| {
        let stable = inputs.is_some() && region.inputs == inputs;
        region.inputs = inputs;
        region.content = Rc::downgrade(&content);
        stable
    });

    Slot {
        view: AnyView::from(view),
        content,
        stable,
    }
}

/// A new roster has its own identity, even after the former allocation is freed.
pub(super) struct Snapshot<T>(pub(super) Rc<T>);

impl<T> PartialEq for Snapshot<T> {
    /// Compare the memo's published version without walking every row again.
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// Cache the complete order by revision. A reveal blinks and a tour measures every frame.
pub(super) fn steady_controls(
    lite: &crate::chrome::lite::LiteView,
    window: &Window,
    cx: &App,
) -> Option<u64> {
    use crate::chrome::lite::reveal_in;
    if reveal_in(window.window_handle(), cx).is_some()
        || crate::tour::hold_in(window.window_handle(), cx).is_some()
    {
        return None;
    }
    Some(lite.revision())
}

/// The shell supplies transient presentation alongside the native control facts.
#[derive(PartialEq)]
pub(super) struct Header {
    inputs: HeaderInputs,
    preset: HeaderPreset,
    room: Option<f32>,
}

impl super::Shell {
    /// The gate rebuilds its pointer marks on every paint. Replaying a recording
    /// would skip the marks and could also keep controls from a previous draft.
    /// This decision is local to the owning window and never requests a frame.
    pub(super) fn can_replay_regions(&self, window: &Window, cx: &App) -> bool {
        self.editing.is_none()
            && !super::editor::gate::is_edited(self.backend.read(cx), window.window_handle())
    }

    /// Measure, draw and key the same label, including an unsaved rename or Undo.
    pub(super) fn header_preset(&self, cx: &App) -> HeaderPreset {
        let b = self.backend.read(cx);
        let draft = self.editing.as_ref().map(|editor| editor.read(cx));
        HeaderPreset {
            name: draft.map_or_else(
                || super::lite_popup::active_name(b, &self.group),
                |e| e.name.clone(),
            ),
            highlight: b.presets.highlight_picker,
            draft_private: draft.map(|e| super::editor::session::name_editable(e, b)),
        }
    }

    /// A controlled popover may be attached to a header control in any host.
    fn header_overlay_open(&self) -> bool {
        self.header_workspace_mode_open
            || self.header_core_selector_open
            || self.header_market_open
            || self.core_settings_open
            || self.quiet_settings_open
            || self.preset_picker_open
            || self.strat_slot_menu.is_some()
            || self.strat_slots_open
            || self.ticker_popup_open
    }

    /// The focused editor and its open state are not part of a closed face's redraw key.
    fn visiting_editor_open(&self) -> bool {
        self.header_overlay_open()
            || self.open_metric_popup.is_some()
            || self.size_edit.is_some()
            || self.sell_edit.is_some()
    }

    /// Compare the facts behind a closed header. Keep popovers and their focus
    /// transitions on the regular path, including the first frame after dismissal.
    pub(super) fn header_inputs(
        &self,
        ticker: Option<&(u64, String)>,
        preset: HeaderPreset,
        cx: &App,
    ) -> Option<Header> {
        if self.header_overlay_open() {
            return None;
        }
        Some(Header {
            inputs: HeaderInputs::read(&self.group, &self.backend, ticker, cx),
            preset,
            room: self.header_strat_room(),
        })
    }

    /// The native key already covers all controls of the row's owner in one read.
    /// One visible trading visitor covers its entire owner. The own-sizes switch can be
    /// hidden independently, so its availability must still be checked in either order.
    pub(super) fn foreign_facts(
        &self,
        row: BarId,
        lite: &LiteView,
        window: &Window,
        cx: &App,
    ) -> Option<Vec<Facts>> {
        // Native rows are compared item for item when the layout changes.
        if lite.is_native(&row) {
            return Some(Vec::new());
        }
        let mut inputs = Vec::new();
        let visitors = RowControls::default();
        let mut trading = false;
        let mut own_trade = false;
        for item in lite.row(&row) {
            let owner = controls::home(item.key());
            if !item.shown() || owner.as_ref() == Some(&row) {
                continue;
            }
            if item.key() == controls::OWN_TRADE {
                if own_trade {
                    continue;
                }
                own_trade = true;
            } else if trading && owner == Some(BarId::Trading) {
                continue;
            }
            if self.visiting_editor_open() {
                return None;
            }
            let host = ControlHost {
                window: window.window_handle(),
                group: &self.group,
                row: &row,
                host: row.as_str(),
                place: item.place().as_str(),
                count: item.count(),
                tab: None,
            };
            let value = visitors.facts(item.key(), &host, &self.backend, cx)?;
            if matches!(value, Facts::Trading(_)) {
                if trading {
                    continue;
                }
                trading = true;
            }
            inputs.push(value);
        }
        Some(inputs)
    }
}
