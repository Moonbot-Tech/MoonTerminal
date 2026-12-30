//! Replay a stationary part of the shell while a sibling scrolls.

use std::cell::Cell;
use std::rc::{Rc, Weak};

use crate::chrome::terminal_chrome::HeaderPreset;
use gpui::*;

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

/// A reveal blinks and a tour measures its target on every frame.
pub(super) fn steady_controls(
    lite: &crate::chrome::lite::LiteView,
    window: &Window,
    cx: &App,
) -> Option<(u64, usize, usize)> {
    use crate::chrome::lite::{LiteControl, reveal_in};
    if reveal_in(window.window_handle(), cx).is_some()
        || crate::tour::hold_in(window.window_handle(), cx).is_some()
    {
        return None;
    }
    let shown = LiteControl::ALL
        .into_iter()
        .filter(|control| lite.shows(*control))
        .fold(0, |mask, control| mask | control.bit());
    Some((shown, lite.size_buttons(), lite.sell_buttons()))
}

/// Keep the instrument identity even when two tickers display the same price.
#[derive(PartialEq)]
struct Rate {
    core: u64,
    market: String,
    label: moon_core::market::MarketLabel,
    quote: Option<moon_core::market::MarketTickerReadout>,
}

/// The header reads market data and time between backend notifications.
#[derive(PartialEq)]
pub(super) struct Header {
    clock: (i64, Option<String>),
    ticker: Option<Rate>,
    mode: moon_core::config::WorkspaceMode,
    preset: HeaderPreset,
    quiet: bool,
    expert: bool,
    update: crate::update::UpdateState,
    account: Option<Account>,
    no_cores: bool,
    room: Option<f32>,
}

/// Inputs only present when the header addresses a single account.
#[derive(PartialEq)]
struct Account {
    core: u64,
    name: Option<String>,
    ready: bool,
    balance: Option<(moon_core::session::BalanceState, f64, f64)>,
    emulator: Option<bool>,
    market: Option<moon_core::venue::market::CoreMarket>,
    base: Option<String>,
    picker: bool,
    deployers: bool,
    strategies: Option<(u64, u64)>,
    manual: (bool, u64),
    unresolved: bool,
    named: bool,
    slots: Option<[moon_core::config::StratSlot; moon_core::config::MANUAL_STRAT_SLOTS]>,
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

    /// Compare the facts behind a closed header. Keep popovers and their focus
    /// transitions on the regular path, including the first frame after dismissal.
    pub(super) fn header_inputs(
        &self,
        ticker: Option<&(u64, String)>,
        preset: HeaderPreset,
        cx: &App,
    ) -> Option<Header> {
        if self.header_workspace_mode_open
            || self.header_core_selector_open
            || self.header_market_open
            || self.core_settings_open
            || self.quiet_settings_open
            || self.lite_settings_open
            || self.strat_slot_menu.is_some()
            || self.strat_slots_open
            || self.ticker_popup_open
        {
            return None;
        }
        let b = self.backend.read(cx);
        let source = b.session.market_source();
        let scoped = b.scoped_trade_core(&self.group);
        let mode = b.workspace_mode(&self.group);
        let cores = || {
            b.group_cores(&self.group)
                .into_iter()
                .filter(|(id, _)| b.core_displayed_in_group(&self.group, *id))
        };
        let account = scoped.map(|core| {
            let data = b.session.store().core(core);
            Account {
                core,
                name: cores().find(|(id, _)| *id == core).map(|(_, name)| name),
                ready: data.is_some_and(|d| d.status == moon_core::feed::ConnStatus::Ready),
                balance: data.map(|d| {
                    (
                        d.balance_state(),
                        d.assets.global.free_usdt,
                        d.assets.global.total_usdt,
                    )
                }),
                emulator: data
                    .and_then(|d| d.client_settings.as_ref())
                    .map(|s| s.emu_mode),
                market: b.session.core_market(core).cloned(),
                base: b.session.core_base(core).map(str::to_owned),
                picker: crate::chrome::market_badge::picker_available(
                    Some(core),
                    &self.backend,
                    cx,
                ),
                deployers: b.session.core_deployer_choices(core).is_some(),
                strategies: data.map(|d| (d.strategies_rev, d.schema_rev)),
                manual: b.manual_strat_state(core),
                unresolved: b.manual_strat_unresolved(core).is_some(),
                named: b.selected_manual_strategy_name(core).is_some(),
                slots: b.strat_slots(core),
            }
        });
        Some(Header {
            clock: (
                moon_core::util::time::now_unix_ms_i64().div_euclid(1000),
                b.header_clock_zone().map(str::to_owned),
            ),
            ticker: ticker.map(|(id, market)| Rate {
                core: *id,
                market: market.clone(),
                label: source.market_label(*id, market),
                quote: source.market_ticker(*id, market),
            }),
            mode,
            preset,
            quiet: b.quiet_sleeping(),
            expert: b.core_settings_expert(),
            update: self.updater.read(cx).state(),
            account,
            no_cores: mode == moon_core::config::WorkspaceMode::Classic && cores().next().is_none(),
            room: self.header_strat_room(),
        })
    }
}
