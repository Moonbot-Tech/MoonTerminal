//! Frame lifecycle checks use a real cached GPUI child and the native stamp element.

pub(super) mod coins;

use super::{Alias, Kind, Plate, Refusal, arm, covered, map};
use gpui::{
    AnyView, AppContext, Context, Entity, IntoElement, ParentElement, Render, StyleRefinement,
    Styled, TestAppContext, Window, div, px, size,
};

/// Build the synthetic session and register the group before a dock resolves its scope.
pub(super) fn dock_backend(second: bool, cx: &mut gpui::App) -> Entity<crate::Backend> {
    let backend = crate::test_support::fixtures::backend_with_cores(1, cx);
    backend.update(cx, |b, _| {
        b.config.servers[0].name = if second { "CORE_B" } else { "CORE_A" }.into();
        b.session.reconcile(&b.config, None);
        // Match spawn_group_window while the window has no returned handle yet.
        b.opening_group_windows.insert("UNIT_01".into());
        assert!(b.group_workspace_scope("UNIT_01").contains(1));
    });
    backend
}

/// A private row extends well beyond the visible viewport.
struct Row;

impl Render for Row {
    /// Force the mask, rather than the child's own bounds, to limit the plate.
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().overflow_hidden().child(covered(
            Kind::Name(Alias::Core(7)),
            div()
                .absolute()
                .left(px(10.))
                .top(px(12.))
                .w(px(100.))
                .h(px(32.))
                .child("CORE_A"),
        ))
    }
}

/// A moving dock and an independently repainting root stamp.
struct Host(Entity<Row>, f32);

impl Render for Host {
    /// A frame without a changed dock should reuse the row's paint.
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(
                AnyView::from(self.0.clone()).cached(
                    StyleRefinement::default()
                        .absolute()
                        .left(px(self.1))
                        .w(px(70.))
                        .h(px(35.)),
                ),
            )
            .children(map::stamp(window, None))
    }
}

/// The native reader can return either painted frame. Neither the inventory theme nor
/// the latest repaint supplies the colours of an earlier accepted stamp.
#[test]
fn each_stamp_keeps_the_palette_of_its_own_frame() {
    use moon_core::config::UiThemeMode;
    use moon_ui::{MoonTheme, MoonThemeConfig};
    let mut app = TestAppContext::single();
    let host = app.open_window(size(px(400.), px(200.)), |_, cx| Host(cx.new(|_| Row), 0.));
    app.update_window(host.into(), |_, window, cx| {
        MoonTheme::install_config(MoonThemeConfig::moon_light(), cx);
        let request = arm(window, cx).unwrap();
        let numbers = request.numbers.clone();
        MoonTheme::install_config(MoonThemeConfig::moon_obsidian(), cx);
        let _ = window.draw(cx);
        let first = numbers.latest();
        MoonTheme::install_config(MoonThemeConfig::moon_graphite(), cx);
        let _ = window.draw(cx);
        let second = numbers.latest();
        assert_ne!(first, second);
        assert_eq!(numbers.theme(first), Some(UiThemeMode::Obsidian));
        assert_eq!(numbers.theme(second), Some(UiThemeMode::Graphite));
        assert_eq!(numbers.theme(0), None);
        let map = request.take_union(window, cx).unwrap();
        assert_eq!(map.frames, [first, second]);
        assert_eq!(
            numbers.theme(first),
            None,
            "a retired guard cannot certify a replay"
        );
    })
    .unwrap();
}

/// Missing refresh, using unclipped bounds or keeping only the latest draw all expose the row.
#[test]
fn refreshes_cached_rows_and_unions_their_visible_pixels() {
    let mut app = TestAppContext::single();
    let host = app.open_window(size(px(400.), px(200.)), |_, cx| Host(cx.new(|_| Row), 0.));
    app.update_window(host.into(), |_, window, cx| {
        window.set_content_zoom(0.5, cx);
        let _ = window.draw(cx);
        assert!(!map::active());
        let request = arm(window, cx).expect("arm");
        let numbers = request.numbers.clone();
        assert!(numbers.is_empty(), "arming is not proof of paint");
        let _ = window.draw(cx);
        assert!(
            !numbers.is_empty(),
            "the first paint releases the native read"
        );
        let _ = window.draw(cx);
        window
            .root::<Host>()
            .flatten()
            .expect("host")
            .update(cx, |view, _| view.1 = 100.);
        let _ = window.draw(cx);
        let map = request.take_union(window, cx).expect("complete interval");
        assert_eq!(map.frames.len(), 3);
        assert!(map.frames.windows(2).all(|pair| pair[0] != pair[1]));
        assert!(!numbers.contains(map.frames[0]));
        let first = Plate {
            kind: Kind::Name(Alias::Core(7)),
            left: 8,
            top: 10,
            right: 72,
            bottom: 37,
        };
        assert_eq!(
            map.plates,
            [
                first,
                Plate {
                    left: 108,
                    right: 172,
                    ..first
                }
            ]
        );
    })
    .expect("draw");
}

/// Reusing a prior text pass would let a new root stamp certify stale, unmasked GPU labels.
#[test]
fn retained_chart_requires_a_new_complete_pass_for_each_capture() {
    let mut app = TestAppContext::single();
    let host = app.open_window(size(px(400.), px(200.)), |_, cx| Host(cx.new(|_| Row), 0.));
    app.update_window(host.into(), |_, window, cx| {
        let id = window.window_handle().window_id();
        assert!(!map::request_chart(id));
        let capture = arm(window, cx).unwrap();
        let _ = window.draw(cx);
        assert!(map::request_chart(id));
        map::chart_frame(
            id,
            window.scale_factor(),
            std::iter::once((
                gpui::Bounds::new(gpui::point(px(100.), px(30.)), size(px(40.), px(20.))),
                Kind::Sum,
            )),
        );
        let old = capture.take_union(window, cx).unwrap();
        assert!(old.plates.iter().any(|p| p.kind == Kind::Sum));

        let next = arm(window, cx).unwrap();
        let _ = window.draw(cx);
        assert!(!next.numbers.contains(old.frames[0]));
        assert!(map::request_chart(id));
        assert!(map::request_chart(id));
        // A second canvas completed, the first one silently reused its pre-capture text.
        map::chart_frame(id, window.scale_factor(), std::iter::empty());
        assert_eq!(
            next.take_union(window, cx).unwrap_err(),
            Refusal::MissingFrame
        );
    })
    .expect("chart capture");
}

/// A deferred layer can invalidate a stamp that already painted.
struct Overlay;

impl Render for Overlay {
    /// Paint the uncertified view after the root marker.
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .children(map::stamp(window, None))
            .child(gpui::deferred(super::guarded_layer(div().size_full())))
    }
}

/// Neither an unfinished canvas nor an unwrapped popup can return a certified union.
#[test]
fn late_paint_failures_poison_the_interval() {
    let mut app = TestAppContext::single();
    let overlay = app.open_window(size(px(400.), px(200.)), |_, _| Overlay);
    app.update_window(overlay.into(), |_, window, cx| {
        let capture = arm(window, cx).expect("arm overlay");
        let _ = window.draw(cx);
        assert_eq!(
            capture.take_union(window, cx).unwrap_err(),
            Refusal::UnwrappedLayer
        );
    })
    .expect("draw overlay");
    let host = app.open_window(size(px(400.), px(200.)), |_, cx| Host(cx.new(|_| Row), 0.));
    app.update_window(host.into(), |_, window, cx| {
        let capture = arm(window, cx).expect("arm canvas");
        let _ = window.draw(cx);
        map::refuse(window.window_handle().window_id(), Refusal::MissingFrame);
        let _ = window.draw(cx);
        assert_eq!(
            capture.take_union(window, cx).unwrap_err(),
            Refusal::MissingFrame
        );
    })
    .expect("draw canvas");
}

/// Reject a resize even when the changed viewport did not have time to repaint.
#[test]
fn rejects_a_different_client_size() {
    let mut app = TestAppContext::single();
    let host = app.open_window(size(px(400.), px(200.)), |_, cx| Host(cx.new(|_| Row), 0.));
    let capture = app
        .update_window(host.into(), |_, window, cx| {
            let request = arm(window, cx).expect("arm");
            let _ = window.draw(cx);
            request
        })
        .expect("draw");
    app.simulate_window_resize(host.into(), size(px(500.), px(200.)));
    app.update_window(host.into(), |_, window, cx| {
        assert_eq!(
            capture.take_union(window, cx).unwrap_err(),
            Refusal::SizeChanged
        );
    })
    .expect("resize");
}

/// A new arm must not inherit certificates from a dropped or incomplete capture.
#[test]
fn refuses_missing_intermediate_or_rescaled_frames() {
    let mut app = TestAppContext::single();
    let host = app.open_window(size(px(400.), px(200.)), |_, cx| Host(cx.new(|_| Row), 0.));
    app.update_window(host.into(), |_, window, cx| {
        let request = arm(window, cx).expect("arm");
        assert!(matches!(arm(window, cx), Err(Refusal::Busy)));
        assert_eq!(
            request.take_union(window, cx).unwrap_err(),
            Refusal::MissingFrame
        );
        let request = arm(window, cx).expect("arm");
        let _ = window.draw(cx);
        let _unpainted = map::stamp(window, None);
        let _ = window.draw(cx);
        assert_eq!(
            request.take_union(window, cx).unwrap_err(),
            Refusal::MissingFrame
        );
        let request = arm(window, cx).expect("arm");
        let _ = window.draw(cx);
        window.set_content_zoom(1.5, cx);
        let _ = window.draw(cx);
        window.set_content_zoom(1., cx);
        assert_eq!(
            request.take_union(window, cx).unwrap_err(),
            Refusal::ScaleChanged
        );
        let request = arm(window, cx).expect("arm");
        let _ = window.draw(cx);
        let _ = map::stamp(window, Some(Refusal::UnwrappedLayer));
        let _ = window.draw(cx);
        assert_eq!(
            request.take_union(window, cx).unwrap_err(),
            Refusal::UnwrappedLayer
        );
    })
    .expect("draw");
}
