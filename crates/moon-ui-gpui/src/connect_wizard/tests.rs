//! Wizard sizing, install choices and their lifetime across attempts.

use gpui::{
    Bounds, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels, Render,
    Styled, Window, div, point, px, size,
};
use moon_core::config::UiThemeMode;
use moon_ui::{MoonTheme, h_flex};

use super::{DEFAULT_SIZE, opening_bounds};
use crate::design;

/// Render the wizard's actual forms without opening an SSH connection or installing anything.
struct InstallProbe {
    wizard: gpui::Entity<super::ConnectWizardView>,
    branch: super::Branch,
}

impl Render for InstallProbe {
    /// Keep the real scroll column and its padding even when the fields extend below the fold.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use super::{Branch, render};
        let screen = self.wizard.update(cx, |wizard, cx| match self.branch {
            Branch::Local => render::Screen::new("Local").child(wizard.available_local_option(cx)),
            Branch::Move => wizard.move_screen(cx),
            Branch::NewCore => wizard.new_core_screen(window, cx),
            _ => unreachable!(),
        });
        let main = render::screen_body(screen.title, screen.sub, screen.body, false, cx);
        render::frame(
            main,
            screen.left,
            screen.right,
            Vec::new(),
            0,
            f32::from(window.viewport_size().width),
            cx,
        )
    }
}

/// A wrapped or clipped version label could hide the distinction between release and test builds.
#[test]
fn core_version_rows_fit_every_install_at_minimum_width() {
    use super::{Branch, ConnectWizardView, MIN_SIZE};
    use crate::test_support::fixtures::{backend, in_own_data_dir, visual_app};
    use gpui::AppContext as _;

    in_own_data_dir(
        concat!(
            module_path!(),
            "::core_version_rows_fit_every_install_at_minimum_width"
        ),
        || {
            let mut cx = visual_app();
            let backend = cx.update(|app| backend(Vec::new(), app));
            for branch in [Branch::NewCore, Branch::Move, Branch::Local] {
                let handle = cx.open_window(size(px(MIN_SIZE.0), px(MIN_SIZE.1)), |window, cx| {
                    let wizard = cx.new(|cx| {
                        let mut wizard = ConnectWizardView::new(backend.clone(), window, cx);
                        wizard.choice = branch;
                        wizard.move_uid = Some(1);
                        wizard.move_at_server = true;
                        wizard
                    });
                    InstallProbe { wizard, branch }
                });
                let mut visual = gpui::VisualTestContext::from_window(handle.into(), &cx);
                for theme in [
                    UiThemeMode::Light,
                    UiThemeMode::Dark,
                    UiThemeMode::Graphite,
                    UiThemeMode::Obsidian,
                    UiThemeMode::LightExperimental,
                    UiThemeMode::DarkExperimental,
                ] {
                    cx.update(|app| {
                        MoonTheme::install_config(
                            crate::startup::moon_theme_config_for_presentation(theme, 1.0),
                            app,
                        )
                    });
                    for language in moon_core::config::Language::ALL {
                        let _locale = crate::test_locale::force(language.code());
                        visual.update(|window, app| {
                            window.refresh();
                            let _ = window.draw(app);
                        });
                        let mut bounds = |id| {
                            visual
                                .debug_bounds(id)
                                .unwrap_or_else(|| panic!("{language:?}/{branch:?}: missing {id}"))
                        };
                        let stable = bounds("cw-stable:label");
                        let test = bounds("cw-test:label");
                        let above = if branch == Branch::Local {
                            bounds("cw-local-demo:label")
                        } else {
                            bounds("cw-port")
                        };
                        assert!(
                            above.bottom() <= stable.origin.y && stable.bottom() <= test.origin.y
                        );
                        for (circle, label) in [
                            (bounds("cw-stable:box"), stable),
                            (bounds("cw-test:box"), test),
                        ] {
                            // MoonUI's three radio tiers have exactly 4 px more line height than diameter at 1x.
                            assert_eq!(
                                label.size.height,
                                circle.size.height + px(4.0),
                                "{language:?}/{branch:?}: wrapped label"
                            );
                            assert!(circle.right() < label.origin.x && label.size.width > px(0.0));
                            assert!(
                                circle.origin.x >= px(22.0)
                                    && label.right() <= px(MIN_SIZE.0 - 22.0)
                            );
                            if branch == Branch::Local {
                                let card = bounds("moon-selectable-card:cw-opt-local");
                                assert!(inside(circle, card) && inside(label, card));
                            }
                        }
                        match branch {
                            Branch::Move => {
                                assert!(test.bottom() <= bounds("cw-move-egress").origin.y)
                            }
                            Branch::NewCore => {
                                assert!(test.bottom() <= bounds("cw-probe-note").origin.y)
                            }
                            _ => {}
                        }
                    }
                }
                visual.update(|window, _| window.remove_window());
            }
        },
    );
}

/// A new install must never inherit a test download, but going back to edit the same form must.
#[test]
fn core_version_follows_only_the_current_attempt() {
    use super::{Branch, ConnectWizardView};
    use crate::backend::core_new::{NewJob, NewPhase};
    use crate::test_support::fixtures::{backend, in_own_data_dir, visual_app};
    use gpui::AppContext as _;
    use moon_remote::core_move::CoreVersion;

    in_own_data_dir(
        concat!(
            module_path!(),
            "::core_version_follows_only_the_current_attempt"
        ),
        || {
            let _locale = crate::test_locale::force("en");
            let mut cx = visual_app();
            let backend = cx.update(|app| backend(Vec::new(), app));
            let handle = cx.open_window(size(px(DEFAULT_SIZE.0), px(1000.0)), |window, cx| {
                let wizard = cx.new(|cx| ConnectWizardView::new(backend.clone(), window, cx));
                InstallProbe {
                    wizard,
                    branch: Branch::NewCore,
                }
            });
            let mut visual = gpui::VisualTestContext::from_window(handle.into(), &cx);
            let stable = "https://api.moonbot.pro/files/linux/MoonBot.zip";
            let test = "https://api.moonbot.pro/files/latest-linux-test.php";
            let wizard = handle
                .update(&mut cx, |probe, _, _| probe.wizard.clone())
                .expect("wizard");
            let package = |cx: &gpui::TestAppContext| {
                cx.update(|app| wizard.read(app).version.linux_package())
            };
            assert_eq!(package(&cx), stable);
            for finish in [false, true] {
                visual.update(|window, app| {
                    window.refresh();
                    let _ = window.draw(app);
                });
                let at = visual
                    .debug_bounds("cw-test:label")
                    .expect("test option")
                    .center();
                visual.simulate_click(at, gpui::Modifiers::none());
                assert_eq!(package(&cx), test);
                wizard.update(&mut cx, |view, cx| {
                    view.branch = Some(Branch::NewCore);
                    view.back_to_start(cx);
                    view.choose(Branch::NewCore);
                    assert_eq!(view.version.linux_package(), test);
                    if finish {
                        backend.update(cx, |b, _| {
                            b.core_new = Some(NewJob::fixture(NewPhase::Done))
                        });
                        view.back_to_start(cx);
                    } else {
                        view.choose(Branch::Local);
                        assert_eq!(view.version.linux_package(), stable);
                        view.choose(Branch::NewCore);
                    }
                });
                assert_eq!(package(&cx), stable);
            }
            wizard.update(&mut cx, |view, cx| {
                // A move or a login request can displace an unfinished host-key review.
                let review = NewPhase::Review(moon_remote::setup::HostKey {
                    target: moon_remote::ssh::Target {
                        host: "203.0.113.7".into(),
                        port: 22,
                    },
                    fingerprint: "fixture".into(),
                    changed: false,
                });
                let mut job = NewJob::fixture(review);
                job.version = CoreVersion::Test;
                backend.update(cx, |b, _| {
                    b.core_new = Some(job);
                    b.core_moves.stage_review(7, CoreVersion::Test);
                    b.wizard_move_request = Some(7);
                });
                view.take_move_request(cx);
                view.version = CoreVersion::Stable;
                backend.update(cx, |b, _| b.wizard_move_request = Some(7));
                view.take_move_request(cx);
                assert_eq!(view.version.linux_package(), test);
                view.leave_move(7, true, cx);
                assert_eq!(view.version.linux_package(), test);
                view.leave_move(7, false, cx);
                assert_eq!(view.version.linux_package(), stable);
                view.back_to_start(cx);
                view.choose(Branch::NewCore);
                assert_eq!(view.install_version(cx).linux_package(), test);
                view.back_to_start(cx);
                assert_eq!(view.version.linux_package(), test);

                let failed = || NewPhase::Failed {
                    reason: "fixture".into(),
                };
                let mut checked = NewJob::fixture(NewPhase::Checked {
                    check: Default::default(),
                });
                checked.version = CoreVersion::Test;
                backend.update(cx, |b, _| b.core_new = Some(checked));
                view.choose(Branch::Local);
                view.branch = Some(Branch::NewCore);
                view.back_to_start(cx);
                assert_eq!(
                    view.version.linux_package(),
                    stable,
                    "server draft leaked into the local card"
                );
                view.choose(Branch::NewCore);
                for (phase, local, expected) in [
                    (failed(), false, test),
                    (failed(), true, test),
                    (NewPhase::Removed, true, stable),
                    (NewPhase::Removed, false, stable),
                    (NewPhase::Done, true, stable),
                    (NewPhase::Done, false, stable),
                ] {
                    let mut job = NewJob::fixture(phase);
                    job.local = local;
                    job.version = CoreVersion::Test;
                    backend.update(cx, |b, _| b.core_new = Some(job));
                    view.choose(if local {
                        Branch::Local
                    } else {
                        Branch::NewCore
                    });
                    view.branch = Some(view.choice);
                    view.version = CoreVersion::default();
                    view.back_to_start(cx);
                    assert_eq!(view.version.linux_package(), expected);
                }
                #[cfg(windows)]
                {
                    let (job, commands) = NewJob::local_review(CoreVersion::Test);
                    backend.update(cx, |b, _| b.core_new = Some(job));
                    // A local service check can finish after the server card was selected.
                    view.choose(Branch::NewCore);
                    view.branch = Some(Branch::Local);
                    view.local_demo = true;
                    view.back_to_start(cx);
                    assert_eq!(view.choice, Branch::Local);
                    assert!(!view.local_demo);
                    assert_eq!(view.version.linux_package(), test);
                    assert!(matches!(
                        commands.try_recv(),
                        Err(std::sync::mpsc::TryRecvError::Disconnected)
                    ));
                }

                use crate::backend::core_move::{FailOutcome, MovePhase};
                for phase in [
                    MovePhase::Failed {
                        reason: "fixture".into(),
                        outcome: FailOutcome::NewLeft {
                            dir: "mbcore".into(),
                        },
                    },
                    MovePhase::Cancelled("stopped".into()),
                ] {
                    for retry in [false, true] {
                        backend.update(cx, |b, _| {
                            b.core_moves.stage_review(7, CoreVersion::Test).phase = phase.clone();
                            b.wizard_move_request = Some(7);
                        });
                        view.take_move_request(cx);
                        view.version = CoreVersion::Stable;
                        view.leave_move(7, retry, cx);
                        assert_eq!(view.version.linux_package(), test);
                        assert_eq!(view.move_at_server, retry);
                        view.back_to_start(cx);
                        backend.update(cx, |b, _| b.wizard_move_request = Some(7));
                        view.take_move_request(cx);
                        assert_eq!(view.version.linux_package(), test);
                        backend.update(cx, |b, _| b.wizard_move_request = Some(8));
                        view.take_move_request(cx);
                        assert_eq!(view.version.linux_package(), stable);
                    }
                }
            });
            visual.update(|window, _| window.remove_window());
        },
    );
}

/// Drive the actual radio and request builders. Only the worker launches are replaced.
#[test]
fn core_version_reaches_the_install_requests() {
    use super::{Branch, ConnectWizardView, DEFAULT_SIZE, EulaAcceptance};
    use crate::backend::core_move::MovePhase;
    use crate::backend::core_new::{NewJob, NewPhase};
    use crate::test_support::fixtures::{backend, in_own_data_dir, visual_app};
    use gpui::AppContext as _;
    use moon_remote::core_move::CoreVersion;
    use moon_remote::setup::HostKey;

    in_own_data_dir(
        concat!(
            module_path!(),
            "::core_version_reaches_the_install_requests"
        ),
        || {
            let _locale = crate::test_locale::force("en");
            let mut cx = visual_app();
            cx.update(moon_ui::init);
            for branch in [Branch::Move, Branch::NewCore, Branch::Local] {
                let backend = cx.update(|app| backend(Vec::new(), app));
                let handle = cx.open_window(size(px(DEFAULT_SIZE.0), px(1000.0)), |window, cx| {
                    let wizard = cx.new(|cx| {
                        let mut view = ConnectWizardView::new(backend.clone(), window, cx);
                        view.choose(branch);
                        view.branch = Some(branch);
                        view.eula = Some(EulaAcceptance {
                            version: "fixture".into(),
                            accepted_at_ms: 1,
                        });
                        if branch == Branch::Move {
                            view.move_uid = Some(7);
                            view.move_at_server = true;
                        }
                        view
                    });
                    InstallProbe { wizard, branch }
                });
                let mut visual = gpui::VisualTestContext::from_window(handle.into(), &cx);
                let wizard = handle
                    .update(&mut cx, |probe, _, _| probe.wizard.clone())
                    .expect("wizard");
                #[cfg(windows)]
                let stale = (branch == Branch::Local).then(|| {
                    wizard.update(&mut cx, |view, cx| {
                        let (job, commands) = NewJob::local_review(CoreVersion::Stable);
                        backend.update(cx, |b, _| {
                            b.core_new = Some(job);
                            b.wizard_move_request = Some(7);
                        });
                        view.take_move_request(cx);
                        view.back_to_start(cx);
                        view.choose(Branch::Local);
                        view.local_demo = true;
                        commands
                    })
                });
                visual.update(|window, app| {
                    window.refresh();
                    let _ = window.draw(app);
                });
                let at = visual
                    .debug_bounds("cw-test:label")
                    .expect("test radio")
                    .center();
                visual.simulate_click(at, gpui::Modifiers::none());
                visual.update(|window, app| {
                    wizard.update(app, |view, cx| {
                        assert_eq!(view.version, CoreVersion::Test);
                        view.server.fill_provider(window, cx);
                        match branch {
                            Branch::Move => {
                                let (target, version) = view.move_probe(cx).expect("move probe");
                                assert_eq!(version, CoreVersion::Test);
                                let phase = backend.update(cx, |b, _| {
                                    b.core_moves.stage_review(7, version).phase.clone()
                                });
                                let MovePhase::Review(HostKey {
                                    target: reviewed,
                                    fingerprint,
                                    ..
                                }) = phase
                                else {
                                    panic!("move review")
                                };
                                assert_eq!(reviewed.addr(), target.addr());
                                // The job owns the review even if another form changed the current pick.
                                view.version = CoreVersion::Stable;
                                view.server.fingerprint_ok = true;
                                let form = view
                                    .move_start(7, reviewed, fingerprint, window, cx)
                                    .expect("move form");
                                assert_eq!(form.version, CoreVersion::Test, "move_start package");
                            }
                            Branch::NewCore => {
                                let mut host = None;
                                view.probe(
                                    |b, target, _, _| {
                                        host = Some(target);
                                        b.core_new = Some(NewJob::fixture(NewPhase::Probing));
                                    },
                                    cx,
                                );
                                backend.update(cx, |b, _| {
                                    let job = b.core_new.as_mut().expect("server probe");
                                    assert_eq!(job.version, CoreVersion::Test);
                                    job.phase = NewPhase::Review(HostKey {
                                        target: host.expect("host"),
                                        fingerprint: "fixture".into(),
                                        changed: false,
                                    });
                                });
                                let Some(NewPhase::Review(HostKey {
                                    target,
                                    fingerprint,
                                    ..
                                })) = view.job_phase(cx)
                                else {
                                    panic!("server review")
                                };
                                view.version = CoreVersion::Stable;
                                view.server.fingerprint_ok = true;
                                let form = view
                                    .check_server(target, fingerprint, window, cx)
                                    .expect("server form");
                                assert_eq!(form.version, CoreVersion::Test);
                            }
                            Branch::Local => {
                                let mut sent = None;
                                view.install_here(
                                    |b, demo, version, _| {
                                        assert!(
                                            b.core_new.is_none(),
                                            "old recovery job still owns the card"
                                        );
                                        sent = Some((demo, version));
                                    },
                                    cx,
                                );
                                assert_eq!(sent, Some((true, CoreVersion::Test)));
                                #[cfg(windows)]
                                assert!(matches!(
                                    stale.as_ref().expect("old worker").try_recv(),
                                    Err(std::sync::mpsc::TryRecvError::Disconnected)
                                ));
                            }
                            _ => unreachable!(),
                        }
                    })
                });
                visual.update(|window, _| window.remove_window());
            }
        },
    );
}

/// An existing service must neither substitute for a fresh package nor trigger a second install
/// without the user's choice. Exercise both answers with an inert worker channel.
#[cfg(windows)]
#[test]
fn core_version_recovery_waits_for_an_explicit_choice() {
    use super::{Branch, ConnectWizardView, MIN_SIZE};
    use crate::backend::core_new::{NewCommand, NewJob, NewPhase};
    use crate::test_support::fixtures::{backend, in_own_data_dir, visual_app};
    use gpui::AppContext as _;
    use moon_remote::core_move::CoreVersion;

    in_own_data_dir(
        concat!(
            module_path!(),
            "::core_version_recovery_waits_for_an_explicit_choice"
        ),
        || {
            let mut cx = visual_app();
            cx.update(moon_ui::init);
            let backend = cx.update(|app| backend(Vec::new(), app));
            for language in moon_core::config::Language::ALL {
                // Mouse down can redraw the buttons. Keep the same label widths through mouse up.
                let _locale = crate::test_locale::force(language.code());
                for version in [CoreVersion::Stable, CoreVersion::Test] {
                    for resume in [true, false] {
                        let (job, commands) = NewJob::local_review(version);
                        backend.update(&mut cx, |b, _| b.core_new = Some(job));
                        let handle =
                            cx.open_window(size(px(MIN_SIZE.0), px(MIN_SIZE.1)), |window, cx| {
                                let wizard = cx
                                    .new(|cx| ConnectWizardView::new(backend.clone(), window, cx));
                                InstallProbe {
                                    wizard,
                                    branch: Branch::NewCore,
                                }
                            });
                        let mut visual = gpui::VisualTestContext::from_window(handle.into(), &cx);
                        visual.update(|window, app| {
                            window.refresh();
                            let _ = window.draw(app);
                        });
                        let existing = visual.debug_bounds("cw-resume-local").expect("resume");
                        let fresh = visual.debug_bounds("cw-separate-local").expect("fresh");
                        let content = work_area(22.0, 0.0, MIN_SIZE.0 - 44.0, MIN_SIZE.1);
                        assert!(
                            inside(existing, content) && inside(fresh, content),
                            "{language:?}"
                        );
                        assert!(
                            existing.right() <= fresh.origin.x
                                || existing.bottom() <= fresh.origin.y
                        );
                        let target = if resume { existing } else { fresh };
                        assert!(matches!(
                            commands.try_recv(),
                            Err(std::sync::mpsc::TryRecvError::Empty)
                        ));
                        visual.simulate_click(target.center(), gpui::Modifiers::none());
                        assert!(
                            matches!(commands.try_recv(), Ok(NewCommand::LocalChoice { resume: picked }) if picked == resume),
                            "{language:?} {version:?} resume={resume} existing={existing:?} fresh={fresh:?}"
                        );
                        visual.update(|_, cx| {
                            let phase =
                                &backend.read(cx).core_new.as_ref().expect("local job").phase;
                            assert!(matches!(
                                (resume, phase),
                                (true, NewPhase::Starting) | (false, NewPhase::Installing)
                            ));
                        });
                        visual.update(|window, _| window.remove_window());
                    }
                }
            }
        },
    );
}

/// A work area with its top-left corner at `(x, y)`.
fn work_area(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds {
        origin: point(px(x), px(y)),
        size: size(px(w), px(h)),
    }
}

/// Whether `inner` lies wholly inside `outer`.
fn inside(inner: Bounds<Pixels>, outer: Bounds<Pixels>) -> bool {
    inner.origin.x >= outer.origin.x
        && inner.origin.y >= outer.origin.y
        && inner.right() <= outer.right()
        && inner.bottom() <= outer.bottom()
}

/// A normal work area gets a proportional window, including on a monitor left of the primary.
#[test]
fn wizard_window_scales_with_the_visible_desktop() {
    for (height, expected) in [(960.0, 780.0), (1120.0, 840.0)] {
        let work = work_area(-1440.0, 40.0, 1440.0, height);
        let opened = opening_bounds(Some(work), 1.0);
        assert_eq!(opened.size, size(px(1080.0), px(expected)));
        assert_eq!(opened.center(), work.center());
    }
}

/// A large desktop caps the form, while an unknown display keeps the design fallback.
#[test]
fn wizard_window_caps_a_large_display_and_keeps_the_unknown_display_fallback() {
    let second = work_area(2560.0, 0.0, 2560.0, 1392.0);
    let opened = opening_bounds(Some(second), 1.0);
    assert_eq!(opened.size, size(px(1200.0), px(960.0)));
    assert_eq!(opened.center(), second.center());
    assert_eq!(
        opening_bounds(None, 1.0).size,
        size(px(DEFAULT_SIZE.0), px(DEFAULT_SIZE.1))
    );
}

/// Content zoom raises the minimum without scaling the desktop or covering the taskbar.
#[test]
fn wizard_window_respects_zoom_and_taskbar_insets() {
    let laptop = work_area(0.0, 0.0, 1366.0, 720.0);
    let opened = opening_bounds(Some(laptop), 1.0);
    assert_eq!(opened.size, size(px(1025.0), px(720.0)));
    assert!(inside(opened, laptop), "{opened:?}");

    let zoomed = opening_bounds(Some(laptop), 1.5);
    assert_eq!(zoomed.size, size(px(1350.0), px(720.0)));
    assert!(inside(zoomed, laptop), "{zoomed:?}");

    let side_taskbar = work_area(62.0, 0.0, 1304.0, 768.0);
    let opened = opening_bounds(Some(side_taskbar), 1.5);
    assert!(inside(opened, side_taskbar));
    assert_eq!(opened.center(), side_taskbar.center());
}

/// A fixed cap would hide the rail at double zoom or shrink the translated start page.
#[test]
fn wizard_window_scales_the_start_page_and_cap_with_content_zoom() {
    let large = work_area(0.0, 0.0, 3840.0, 2080.0);
    for (zoom, width, height) in [(1.5, 1800.0, 1440.0), (2.0, 2400.0, 1560.0)] {
        let opened = opening_bounds(Some(large), zoom);
        assert_eq!(opened.size, size(px(width), px(height)));
        assert_eq!(opened.center(), large.center());
    }
}

/// A tiny desktop still needs the wizard's title bar and footer to remain reachable.
#[test]
fn wizard_window_fits_even_when_the_minimum_exceeds_the_display() {
    let tiny = work_area(0.0, 0.0, 320.0, 240.0);
    assert_eq!(opening_bounds(Some(tiny), 1.0), tiny);
}

const LINK: &str = "Paste the key";

/// A link beside nothing else, and the same words as the line it stands in would draw them.
struct LinkProbe;

impl Render for LinkProbe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let words = div()
            .debug_selector(|| "words".into())
            .font_family(design::ui_font())
            .font_weight(FontWeight::MEDIUM)
            .text_size(design::t_body(cx))
            .child(LINK);
        let link = div()
            .debug_selector(|| "link".into())
            .child(super::render::link("probe", LINK, cx));
        div()
            .child(h_flex().child(words))
            .child(h_flex().child(link))
    }
}

/// Regression target: a link larger than its line or in another face, at any text size.
#[gpui::test]
fn a_link_is_as_wide_as_the_same_words_in_its_line(cx: &mut gpui::TestAppContext) {
    for zoom in [0.8, 1.0, 1.5] {
        cx.update(|app| {
            let theme = UiThemeMode::Dark;
            let config = crate::startup::moon_theme_config_for_presentation(theme, zoom);
            MoonTheme::install_config(config, app);
        });
        let handle = cx.open_window(size(px(600.0), px(200.0)), |_, _| LinkProbe);
        let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
        for _ in 0..3 {
            visual.update(|window, app| {
                let _ = window.draw(app);
            });
        }
        let width = |visual: &mut gpui::VisualTestContext, selector: &'static str| {
            f32::from(visual.debug_bounds(selector).expect(selector).size.width)
        };
        let (words, link) = (width(&mut visual, "words"), width(&mut visual, "link"));
        assert!((words - link).abs() <= 1.0, "{zoom}: {words} and {link}");
    }
}
