//! Startup archive and shutdown-ownership guards.

/// Omitting the startup registration lets terminal-only archive downloads bypass the reserve.
#[test]
fn barrier_b6_terminal_registers_the_archive_disk_guard() {
    let source = include_str!("../boot.rs");
    assert!(source.contains("archive::set_disk_guard("));
    assert!(source.contains("archive::data_disk_budget,"));
}

/// Restoring the old `return (Vec::new(), true)` shutdown branch in `boot.rs:on_window_closed` must
/// fail. Detached panel windows are OS-owned children of the group window: when the LAST one closes
/// they die with the application, and a release that still finds itself in
/// `Backend::detached_panel_windows` queues a repin. That repin is indistinguishable from the user
/// closing the window by hand — it docks the panel and deletes its `DetachedSpec` — so the final
/// save persists every panel docked and the next launch opens with the detachment gone. The branch
/// that closes one of SEVERAL group windows already unregisters them for exactly this reason.
#[test]
fn the_last_group_window_unregisters_detached_panels_before_quitting() {
    let source = include_str!("../boot.rs");
    let branch = source
        .split("if last_group_window {")
        .nth(1)
        .and_then(|tail| tail.split("// Otherwise close detached charts").next())
        .expect("the shutdown branch of on_window_closed must exist");

    let quitting = branch
        .find("b.quitting = true;")
        .expect("the shutdown branch must mark the exit before any window is released");
    let taken = branch
        .find("detached::take_windows(b, |_| true)")
        .expect("the shutdown branch must unregister every detached panel window");
    let pruned = branch
        .find("detached::prune_requests(b, |_| true)")
        .expect("the shutdown branch must drop queued repin and detach requests");
    let returned = branch
        .find("return (")
        .expect("the shutdown branch must return the quit decision");

    assert!(quitting < taken && taken < pruned && pruned < returned);
    assert!(
        !branch.contains("return (Vec::new(), true)"),
        "the taken handles must be closed, not discarded"
    );
}

#[test]
fn startup_warning_reaches_only_the_first_available_group() {
    use crate::test_support::fixtures;
    use crate::window::windowing;
    use gpui::{AppContext, Bounds, Context, IntoElement, Render, Window, WindowBounds, px, size};
    use moon_ui::Root;
    struct Body;
    impl Render for Body {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            gpui::div()
        }
    }
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::startup_warning_reaches_only_the_first_available_group"
        ),
        1,
        |_, cx| {
            let mut open = |group| {
                let bounds = WindowBounds::Windowed(Bounds::new(
                    Default::default(),
                    size(px(800.), px(600.)),
                ));
                let mut options =
                    windowing::trading_window_options("Test", group, 0, bounds, None, None);
                options.show = false;
                options.focus = false;
                cx.open_window(options, |window, cx| {
                    let body = cx.new(|_| Body);
                    cx.new(|cx| windowing::frame(Root::new(body, window, cx)))
                })
                .unwrap()
            };
            let first = open("A");
            let second = open("B");
            super::show_startup_notice(vec![first, second], "settings.toml".into(), cx);
            assert_eq!(
                first
                    .update(cx, |root, _, cx| root.notification_count(cx))
                    .unwrap(),
                1
            );
            assert_eq!(
                second
                    .update(cx, |root, _, cx| root.notification_count(cx))
                    .unwrap(),
                0
            );
        },
    );
}
