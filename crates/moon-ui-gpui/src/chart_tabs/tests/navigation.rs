//! Exercise the real key resolver, focus dispatch and a controlled MoonUI popover without
//! connecting a session or submitting chart commands.

use gpui::{
    AppContext, Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    Render, Styled, VisualTestContext, Window, div, px, size,
};
use moon_core::config::{ChartBucket, HotkeysConfig, KeySlot};
use moon_ui::{MoonButton, MoonPopover};

use super::super::{Tab, TabStep, strip::hand_off_focus};
use crate::hotkeys::{HotkeyAction, resolve};
use crate::test_support::fixtures;

/// Keep the Main chart's focus handle alive while a different stack replaces it in the scene.
struct Probe {
    panel: FocusHandle,
    body: FocusHandle,
    main: FocusHandle,
    sibling: FocusHandle,
    active: Tab,
    keys: HotkeysConfig,
    settings: bool,
}

/// A strip with two forward steps and no wrap.
fn tabs() -> impl DoubleEndedIterator<Item = Tab> {
    [
        Tab::Main,
        Tab::Add(1, ChartBucket::Shared),
        Tab::Custom(100_001, ChartBucket::Shared),
    ]
    .into_iter()
}

impl Render for Probe {
    /// Mount the same body and settings focus paths that survive a strip step.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let Some(HotkeyAction::StepChartTab { forward }) =
                    resolve(event, &this.keys, false)
                else {
                    return;
                };
                let step = TabStep {
                    host: "ChartTabs".into(),
                    window: window.window_handle(),
                    forward,
                };
                if let Some(tab) = step.target(window.window_handle(), true, tabs(), &this.active) {
                    hand_off_focus(&this.body, &this.panel, this.settings, window, cx);
                    this.settings = false;
                    this.active = tab;
                    cx.notify();
                }
            }))
            .child(div().track_focus(&self.sibling))
            .child(
                div()
                    .track_focus(&self.panel)
                    .child(
                        MoonPopover::new("tab-settings")
                            .open(self.settings)
                            .on_open_change(|_, _, _| {})
                            .trigger(MoonButton::new("gear"))
                            .content(div().w(px(100.)).h(px(50.))),
                    )
                    .child(div().track_focus(&self.body).children(
                        (self.active == Tab::Main).then(|| div().track_focus(&self.main)),
                    )),
            )
    }
}

/// Render through a deferred popover focus change and the frame that follows it.
fn draw(visual: &mut VisualTestContext) {
    for _ in 0..2 {
        visual.update(|window, cx| {
            window.refresh();
            let _ = window.draw(cx);
        });
    }
}

/// A missing focus hand-off leaves the second key with no dispatch path. A blanket hand-off
/// instead takes the keyboard from a sibling editor. Cover the popover's deferred restore too.
#[test]
fn chart_tab_keys_reach_the_next_frame_and_respect_other_focus() {
    fixtures::on_visual_stack(|| {
        let mut app = fixtures::visual_app();
        let other = app.open_window(size(px(180.), px(100.)), |_, _| gpui::Empty);
        let mut probe = None;
        let window = app.open_window(size(px(480.), px(320.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut keys = HotkeysConfig::default();
                keys.set_key(KeySlot::PreviousChartTab, "alt-left".into());
                keys.set_key(KeySlot::NextChartTab, "alt-right".into());
                Probe {
                    panel: cx.focus_handle(),
                    body: cx.focus_handle(),
                    main: cx.focus_handle(),
                    sibling: cx.focus_handle(),
                    active: Tab::Main,
                    keys,
                    settings: false,
                }
            });
            probe = Some(view.clone());
            moon_ui::Root::new(view, window, cx)
        });
        let probe = probe.unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), &app);
        draw(&mut visual);
        let step = TabStep {
            host: "ChartTabs".into(),
            window: window.into(),
            forward: true,
        };
        assert_eq!(step.target(other.into(), true, tabs(), &Tab::Main), None);
        assert_eq!(step.target(window.into(), false, tabs(), &Tab::Main), None);
        // A book that vanishes under a stationary mouse must not silently turn the next
        // placement into a market entry against Main. A second key is not a new mouse hit.
        let mut guard = crate::hotkeys::ChartPointerGuard::default();
        let main = || Some((7, "XALPHA".to_owned()));
        guard.switched(window.into(), false);
        assert_eq!(guard.fallback(window.into(), main()), main());
        guard.switched(window.into(), true);
        let first = guard.waiting(window.into()).unwrap();
        guard.switched(window.into(), false);
        let second = guard.waiting(window.into()).unwrap();
        guard.moved(window.into(), first);
        guard.moved(other.into(), second);
        assert_eq!(guard.fallback(window.into(), main()), None);
        assert_eq!(guard.fallback(other.into(), main()), main());
        guard.switched(other.into(), true);
        assert_eq!(guard.fallback(window.into(), main()), None);
        guard.moved(window.into(), second);
        assert_eq!(guard.fallback(window.into(), main()), main());
        assert_eq!(guard.fallback(other.into(), main()), None);
        guard.clear(other.window_id());
        assert_eq!(guard.fallback(other.into(), main()), main());
        for settings in [false, true] {
            visual.update(|window, cx| {
                probe.update(cx, |p, cx| {
                    p.active = Tab::Main;
                    p.settings = settings;
                    window.focus(&p.main, cx);
                    cx.notify();
                });
            });
            draw(&mut visual);
            visual.simulate_keystrokes("alt-left");
            draw(&mut visual);
            visual.update(|_, cx| assert_eq!(probe.read(cx).settings, settings, "at the edge"));
            for expected in [
                Tab::Add(1, ChartBucket::Shared),
                Tab::Custom(100_001, ChartBucket::Shared),
            ] {
                visual.simulate_keystrokes("alt-right");
                draw(&mut visual);
                visual.update(|window, cx| {
                    let p = probe.read(cx);
                    assert_eq!(p.active, expected, "settings initially open: {settings}");
                    assert!(!p.settings);
                    assert!(p.body.is_focused(window));
                });
            }
        }
        visual.update(|window, cx| window.focus(&probe.read(cx).sibling.clone(), cx));
        visual.simulate_keystrokes("alt-left");
        draw(&mut visual);
        visual.update(|window, cx| {
            let p = probe.read(cx);
            assert_eq!(p.active, Tab::Add(1, ChartBucket::Shared));
            assert!(p.sibling.is_focused(window));
        });
    });
}
