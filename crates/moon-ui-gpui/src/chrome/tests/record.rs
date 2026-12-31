//! Observe a single painted frame without adding a GPUI layout node or changing an element id.

use std::{cell::RefCell, collections::HashMap};

use gpui::{
    AnyElement, App, Bounds, Div, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, VisualTestContext, Window, WindowId,
};

use crate::chrome::lite::LiteSection;
use crate::tour::TourTarget;

/// A window may contain controls with identical names on different rows.
#[derive(Default)]
pub(super) struct Row {
    pub bounds: Option<Bounds<Pixels>>,
    pub controls: Vec<(&'static str, Bounds<Pixels>)>,
    pub menu: Vec<&'static str>,
    pub sizes: usize,
    pub sells: usize,
}

/// Keep all occurrences of repeated controls. The original candles control owns two faces.
pub(super) struct Frame {
    window: WindowId,
    pub rows: HashMap<LiteSection, Row>,
    pub measurements: Vec<&'static str>,
}

thread_local! {
    /// Each isolated visual test drives GPUI on its own thread.
    static FRAME: RefCell<Option<Frame>> = const { RefCell::new(None) };
}

/// Record actual layout work separately from the visible controls that survived fitting.
pub(crate) fn measurement(sample: &'static str) {
    FRAME.with_borrow_mut(|frame| {
        if let Some(frame) = frame {
            frame.measurements.push(sample);
        }
    });
}

/// Only a frame requested by the golden test receives paint observers.
fn recording() -> bool {
    FRAME.with_borrow(Option::is_some)
}

/// A sibling or deferred popup must not leak measurements into the selected window.
fn update(window: &Window, row: LiteSection, edit: impl FnOnce(&mut Row)) {
    FRAME.with_borrow_mut(|frame| {
        if let Some(frame) = frame
            && frame.window == window.window_handle().window_id()
        {
            edit(frame.rows.entry(row).or_default());
        }
    });
}

/// Preserve actual menu order separately from the launchers still painted on the row.
enum Mark {
    Row,
    Trading {
        menu: Vec<&'static str>,
        sizes: usize,
        sells: usize,
    },
    Control(&'static str),
}

/// Forward layout, hit testing and paint to the exact element supplied by the renderer.
struct Recorded {
    child: AnyElement,
    row: LiteSection,
    mark: Mark,
}

impl IntoElement for Recorded {
    type Element = Self;

    /// Leave the observed element in its original parent.
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Recorded {
    type RequestLayoutState = ();
    type PrepaintState = ();

    /// Anonymous so the child retains its global id path.
    fn id(&self) -> Option<ElementId> {
        None
    }

    /// Keep the observer out of the inspector.
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    /// Reuse the child's layout id, including its margins and flex behavior.
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    /// A measured or prepainted face is not necessarily on screen.
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
    }

    /// Record the final placement, excluding measurements used only by the fit calculation.
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        update(window, self.row, |row| match &self.mark {
            Mark::Control(key) => row.controls.push((key, bounds)),
            Mark::Row => row.bounds = Some(bounds),
            Mark::Trading { menu, sizes, sells } => {
                row.bounds = Some(bounds);
                row.menu.clone_from(menu);
                row.sizes = *sizes;
                row.sells = *sells;
            }
        });
        self.child.paint(window, cx);
    }
}

/// Keep unrelated tests on the ordinary element path.
fn observe(child: impl IntoElement, row: LiteSection, mark: Mark) -> AnyElement {
    let child = child.into_any_element();
    if recording() {
        Recorded { child, row, mark }.into_any_element()
    } else {
        child
    }
}

/// The legacy renderer tags each managed control and two fixed targets at the tour boundary.
pub(crate) fn target(target: TourTarget, child: impl IntoElement) -> AnyElement {
    let (row, key) = match target {
        TourTarget::Lite(control) => (control.section(), control.key()),
        TourTarget::Presets => (LiteSection::Header, "header.preset"),
        TourTarget::StopLoss => (LiteSection::Toolbar, "toolbar.stop_loss"),
        TourTarget::Screener(_) => return child.into_any_element(),
    };
    observe(child, row, Mark::Control(key))
}

/// This tag has no tour target and disappears in AUTO Overview.
pub(crate) fn trade_mode(child: impl IntoElement) -> AnyElement {
    observe(
        child,
        LiteSection::Header,
        Mark::Control("header.trade_mode"),
    )
}

/// Capture both lines when the header stacks.
pub(crate) fn header(child: impl IntoElement) -> AnyElement {
    observe(child, LiteSection::Header, Mark::Row)
}

/// Count the fitted strips, not the longer lists that Lite originally requested.
pub(crate) fn trading(
    child: impl IntoElement,
    menu: Vec<&'static str>,
    sizes: usize,
    sells: usize,
) -> AnyElement {
    observe(
        child,
        LiteSection::Toolbar,
        Mark::Trading { menu, sizes, sells },
    )
}

/// Only the Detects panel has a settings band. The compact feed is a different panel.
pub(crate) fn detects(child: impl IntoElement) -> AnyElement {
    observe(child, LiteSection::Panels, Mark::Row)
}

/// The chart root lays out a measurement canvas, the visible strip and the chart body, in order.
pub(crate) fn chart(root: Div) -> Div {
    if !recording() {
        return root;
    }
    root.on_children_prepainted(|children, window, _| {
        let strip = *children.get(1).expect("chart strip");
        update(window, LiteSection::ChartStrip, |row| {
            row.bounds = Some(strip)
        });
    })
}

/// Observe GPUI measurements independently of whether a caller draws a complete row.
pub(super) fn trace(
    visual: &mut VisualTestContext,
    prepare: impl FnOnce(&mut Window, &mut App),
) -> Frame {
    visual.update(|window, app| {
        prepare(window, app);
        FRAME.set(Some(Frame {
            window: window.window_handle().window_id(),
            rows: HashMap::new(),
            measurements: Vec::new(),
        }));
        window.refresh();
        let _ = window.draw(app);
        FRAME.take().expect("recorded window")
    })
}

/// Sample a single isolated change that the platform cannot deliver by itself.
pub(in crate::chrome) fn samples(visual: &mut VisualTestContext) -> Vec<&'static str> {
    trace(visual, |_, _| {}).measurements
}

/// Draw through the same shell and collect fixed faces with existing debug selectors.
pub(super) fn capture(visual: &mut VisualTestContext) -> Frame {
    let mut frame = trace(visual, |_, _| {});
    let header = frame.rows.get_mut(&LiteSection::Header).expect("header");
    for (selector, key) in [
        ("edit-title", "header.logo"),
        ("core", "header.core"),
        ("terminal-update", "header.update"),
        ("window-controls", "header.window_buttons"),
    ] {
        if let Some(bounds) = visual.debug_bounds(selector) {
            header.controls.push((key, bounds));
        }
    }
    let trading = frame
        .rows
        .get_mut(&LiteSection::Toolbar)
        .expect("trading row");
    assert_eq!(
        !trading.menu.is_empty(),
        visual.debug_bounds("folded-launchers").is_some()
    );
    frame
}
