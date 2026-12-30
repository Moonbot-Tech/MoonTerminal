//! A caption identifies the pixels only while the whole subject still matches.
use super::{Identity, NoPicture};
use moon_core::feed::ExchangeId;

/// A reportable window that paints a real stamp without having to assemble all three hosts.
struct Client;

impl gpui::Render for Client {
    /// The deferred stamp must see the palette of this root, not the global installation.
    fn render(
        &mut self,
        w: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _};
        gpui::div()
            .size_full()
            .children(crate::problem_report::covers::FrameNumbers::test_stamp(w))
    }
}

/// Pictures of the draft, a live panel of the same group and a separate tool must each
/// keep their own colours. A retake after cancelling the draft returns to the live look.
#[test]
fn picture_colours_follow_the_captured_window() {
    use crate::{
        design::window_look::Look, problem_report::work::tests::pending_preset,
        shell::editor::gate, test_support::fixtures,
    };
    use gpui::{AppContext as _, VisualTestContext, px, size};
    use moon_core::config::{
        UiThemeMode, WorkspaceMode,
        presets::{PresetMode, Sections},
    };
    use moon_ui::Root;

    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::picture_colours_follow_the_captured_window"
        ),
        || {
            fixtures::on_visual_stack(|| {
                const GROUP: &str = "UNIT_01";
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend_with_cores(1, cx));
                let mut client = |workspace| {
                    app.open_window(size(px(1200.), px(720.)), |w, cx| {
                        if workspace {
                            crate::design::window_look::bind(&backend, GROUP, w, cx);
                        }
                        let view = cx.new(|_| Client);
                        crate::window::windowing::frame(Root::new(view, w, cx))
                    })
                };
                let owner = client(true);
                let panel = client(true);
                let tool = client(false);
                // Opening the scene takes the gate before publishing the draft.
                let mut view = VisualTestContext::from_window(owner.into(), &app);
                view.update(|w, cx| gate::begin(&backend, w, cx, None));
                backend.update(&mut app, |b, cx| {
                    let mode = WorkspaceMode::Classic;
                    b.layout.workspace_mode_by_group.insert(GROUP.into(), mode);
                    b.config.ui_theme_mode = UiThemeMode::Dark;
                    b.group_windows.insert(GROUP.into(), owner);
                    b.detached_panel_windows
                        .insert((GROUP.into(), "Orders".into()), panel);
                    b.analytics_window = Some(tool);
                    b.window_looks
                        .entry(GROUP.into())
                        .or_default()
                        .set(mode, Look::new(Some(UiThemeMode::Graphite), Some(1.25)));
                    let draft = pending_preset(
                        GROUP,
                        Sections::from([(
                            "look".into(),
                            serde_json::json!({"theme":"obsidian","scale":200}),
                        )]),
                    );
                    b.presets.drafts.open.insert(
                        GROUP.into(),
                        (draft.preset().id.clone(), PresetMode::Manual),
                    );
                    b.presets.drafts.put(draft);
                    cx.notify();
                });
                let inventory =
                    || app.update(|cx| super::inventory(&backend, Some(owner.into()), cx).0);
                let capture = |pictures: &[super::Candidate]| {
                    app.update(|cx| {
                        [owner, panel, tool].map(|window| {
                            let candidate = pictures
                                .iter()
                                .find(|candidate| candidate.handle == window.into())
                                .expect("registered client");
                            candidate
                                .handle
                                .update(cx, |_, w, cx| {
                                    let _ = w.draw(cx);
                                    let guard = crate::problem_report::covers::arm(w, cx).unwrap();
                                    let _ = w.draw(cx);
                                    let id = guard.numbers.latest();
                                    let mode = guard.numbers.theme(id).expect("painted theme");
                                    assert!(guard.take_union(w, cx).unwrap().frames.contains(&id));
                                    mode
                                })
                                .unwrap()
                        })
                    })
                };
                let at_press = inventory();
                assert_eq!(
                    capture(&at_press),
                    [
                        UiThemeMode::Obsidian,
                        UiThemeMode::Graphite,
                        UiThemeMode::Dark
                    ]
                );
                view.update(|w, cx| gate::end(&backend, w, cx));
                let live = [
                    UiThemeMode::Graphite,
                    UiThemeMode::Graphite,
                    UiThemeMode::Dark,
                ];
                assert_eq!(
                    capture(&at_press),
                    live,
                    "the owner changed after inventory"
                );
                assert_eq!(capture(&inventory()), live, "a retake must agree");
            });
        },
    );
}

/// Same display coin, different quote, core, pane or DEX must all invalidate a capture.
#[test]
fn identity_compares_more_than_the_display_coin() {
    let subject = |core, market: &str, copy, dex: &str| Identity {
        chart: Some(((core, market.to_owned()), Some(copy))),
        pressed: None,
        trade: None,
        venue: Some(ExchangeId::with_dex(13, dex)),
    };
    let press = subject(1, "XALPHAUSD", 1, "A");
    assert_eq!(press.verify(&press), Ok(()));
    for changed in [
        subject(2, "XALPHAUSD", 1, "A"),
        subject(1, "XALPHAEUR", 1, "A"),
        subject(1, "XALPHAUSD", 2, "A"),
        subject(1, "XALPHAUSD", 1, "B"),
        Identity::default(),
    ] {
        assert_eq!(press.verify(&changed), Err(NoPicture::Stale));
    }
}

/// A click on a second pane must not change the first pane used for the guard comparison.
#[gpui::test]
fn inactive_press_tracks_both_panes(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext;
    let panel = cx.new(|_| ());
    let target = ((2, "XBRAVO".to_owned()), Some(2));
    let mut live = Identity {
        chart: Some(((1, "XALPHA".to_owned()), Some(1))),
        pressed: Some(super::PressedPane {
            target: target.clone(),
            pane: Some(panel.entity_id()),
            venue: None,
        }),
        ..Default::default()
    };
    let press = live.clone();
    assert_eq!(press.subject(), Some(target));
    assert_eq!(press.verify(&live), Ok(()));
    live.chart = None;
    assert_eq!(press.verify(&live), Err(NoPicture::Stale));
    live = press.clone();
    // The pane was recycled for a different market. The original market no longer resolves.
    live.pressed.as_mut().unwrap().pane = None;
    assert_eq!(press.verify(&live), Err(NoPicture::Stale));
    assert_eq!(live.verify(&live), Err(NoPicture::Stale));
}
