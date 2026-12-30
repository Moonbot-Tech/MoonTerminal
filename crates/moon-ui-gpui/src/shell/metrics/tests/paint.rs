//! Check the final paint independently of the resolved target or the button's internal flags.

use super::*;
use crate::Backend;
use crate::chrome::lite::{self, LiteControl};
use gpui::{
    AppContext, AtlasKey, AtlasTile, Context, DevicePixels, Entity, HeadlessAppContext,
    IntoElement, NoopTextSystem, ParentElement, PlatformAtlas, PlatformHeadlessRenderer, Quad,
    Render, Scene, Size, Window,
};
use moon_core::feed::ClientSettingsEdit as Edit;
use moon_ui::{Root, h_flex};
use std::{borrow::Cow, cell::RefCell, rc::Rc, sync::Arc};

/// Glyphs and icons are irrelevant to fill and border comparisons.
struct NoAtlas;

impl PlatformAtlas for NoAtlas {
    /// Omit every sprite from the captured scene.
    fn get_or_insert_with<'a>(
        &self,
        _: &AtlasKey,
        _: &mut dyn FnMut() -> anyhow::Result<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> anyhow::Result<Option<AtlasTile>> {
        Ok(None)
    }

    /// No persistent tiles.
    fn remove(&self, _: &AtlasKey) {}
}

/// Keep only painted quads, after MoonUI has applied all disabled and selected styles.
struct Paint(Rc<RefCell<Vec<Quad>>>);

impl PlatformHeadlessRenderer for Paint {
    /// Record the scene at the same boundary used to take a screenshot.
    fn render_scene_to_image(
        &mut self,
        scene: &Scene,
        size: Size<DevicePixels>,
    ) -> anyhow::Result<image::RgbaImage> {
        self.render_scene(scene, size)?;
        Ok(image::RgbaImage::default())
    }

    /// Discard earlier frames.
    fn render_scene(&mut self, scene: &Scene, _: Size<DevicePixels>) -> anyhow::Result<()> {
        self.0.borrow_mut().clone_from(&scene.quads);
        Ok(())
    }

    /// No text rasterization is needed.
    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        Arc::new(NoAtlas)
    }
}

/// Render a fresh frame after each state transition using the production Light theme.
fn scene(
    test: &str,
    check: impl FnOnce(&mut HeadlessAppContext, Entity<Backend>, &RefCell<Vec<Quad>>) + Send + 'static,
) {
    fixtures::in_own_data_dir(test, || {
        fixtures::on_visual_stack(move || {
            crate::test_locale::warm();
            let output = Rc::new(RefCell::new(Vec::new()));
            let quads = output.clone();
            let mut app = HeadlessAppContext::with_platform(
                Arc::new(NoopTextSystem),
                Arc::new(()),
                move || Some(Box::new(Paint(quads.clone()))),
            );
            let backend = app.update(|cx| {
                moon_ui::init(cx);
                moon_ui::MoonTheme::install_config(
                    crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.),
                    cx,
                );
                backend(cx)
            });
            check(&mut app, backend, &output);
        });
    });
}

/// Exercise the same public painter a detached chart uses, with no shell in either phase.
struct Detached {
    backend: Entity<Backend>,
    sells: bool,
}

impl Render for Detached {
    /// Isolate the TP button's fill in the scene test and include the strip in the gesture test.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.backend.read(cx).bars(GROUP);
        let mut row = h_flex();
        for item in rows.row(&BarId::Chart) {
            if item.key() == TP || self.sells && item.key() == controls::SELLS {
                let host = ControlHost {
                    window: window.window_handle(),
                    group: GROUP,
                    row: &BarId::Chart,
                    host: "detached",
                    place: item.place().as_str(),
                    count: item.count(),
                    tab: None,
                };
                let drawn = draw(
                    item.key(),
                    host,
                    &self.backend,
                    None,
                    MoonPalette::active(cx),
                    cx,
                );
                row = row.child(drawn.expect("detached control").mount(false).unwrap());
            }
        }
        row
    }
}

/// Both controls have valid placements, so the absence of a shell is the only editor gate.
fn moved() -> BarsSection {
    let mut rows = bars::derive(&|k| k == TP, 1, 2);
    for (index, id) in ["trading.take_profit", "trading.sell_buttons"]
        .into_iter()
        .enumerate()
    {
        place(
            &mut rows,
            Source::Move(PlaceId(id.into())),
            BarId::Chart,
            index,
        );
    }
    rows
}

/// Changing only the active exit must change TP's rendered fill, even at the same TP value.
#[test]
fn detached_tp_shows_the_active_exit_without_a_popup() {
    scene(
        concat!(
            module_path!(),
            "::detached_tp_shows_the_active_exit_without_a_popup"
        ),
        |app, backend, quads| {
            app.update(|cx| {
                backend.update(cx, |b, cx| {
                    assert!(b.install_bars(GROUP, PresetMode::Manual, Some(moved()), cx));
                })
            });
            let window = app
                .open_window(size(px(320.), px(80.)), |w, cx| {
                    let face = cx.new(|_| Detached {
                        backend: backend.clone(),
                        sells: false,
                    });
                    cx.new(|cx| Root::new(face, w, cx).bordered(false))
                })
                .unwrap();
            let mut paint = |edit| {
                app.update_window(window.into(), |_, w, cx| {
                    backend.update(cx, |b, _| {
                        assert!(b.edit_group_exit(GROUP, edit));
                    });
                    w.refresh();
                    let _ = w.draw(cx);
                    w.render_to_image().unwrap();
                })
                .unwrap();
                let fills: Vec<_> = quads.take().into_iter().map(|q| q.background).collect();
                assert!(!fills.is_empty());
                fills
            };
            let fixed = paint(Edit::SelectFixedSellSlot(2));
            let active = paint(Edit::EngageMainTakeProfit);
            assert_ne!(active, fixed, "TP and S2 both paint as inactive");
            assert_eq!(paint(Edit::SelectFixedSellSlot(2)), fixed);
        },
    );
}

/// A shell-free host can still select and adjust S2. TP must not steal it on a click.
#[test]
fn detached_sell_selection_and_wheel_work_without_editors() {
    run(
        concat!(
            module_path!(),
            "::detached_sell_selection_and_wheel_work_without_editors"
        ),
        |t, _| {
            install(t, &moved());
            t.backend.update(&mut t.cx, |b, _| {
                assert!(b.edit_group_exit(GROUP, Edit::SetFixedSellPct { slot: 2, pct: 3. }));
                assert!(b.edit_group_exit(GROUP, Edit::EngageMainTakeProfit));
            });
            let handle = t.cx.open_window(size(px(720.), px(250.)), |w, cx| {
                let face = cx.new(|_| Detached {
                    backend: t.backend.clone(),
                    sells: true,
                });
                Root::new(face, w, cx)
            });
            let mut v = VisualTestContext::from_window(handle.into(), &t.cx);
            v.simulate_frame();
            let strip = bounds(&mut v, "toolbar-sell-caption");
            let at = point(strip.right() - px(12.), strip.center().y);
            double_click(t, &mut v, at);
            v.simulate_frame();
            let exit = || {
                t.backend
                    .read_with(&t.cx, |b, _| b.write_aligned_group_exit(GROUP))
            };
            assert_eq!(exit().fixed_sell_slot, Some(2));
            step(&mut v, at);
            assert_eq!(exit().fixed_sell_pcts[1], 3.5);
            let tp = bounds(&mut v, "toolbar-tp");
            v.simulate_click(tp.center(), Modifiers::none());
            v.simulate_frame();
            assert!(v.debug_bounds("toolbar-tp-popover:popup").is_none());
            assert_eq!(exit().fixed_sell_slot, Some(2));
            t.with_shell(|s, _, _| assert!(s.sell_edit.is_none() && s.open_metric_popup.is_none()));
        },
    );
}

/// An injected reveal mask must keep a moved control in its current host.
#[test]
fn a_reveal_shows_a_missing_control_but_does_not_duplicate_a_moved_one() {
    run(
        concat!(
            module_path!(),
            "::a_reveal_shows_a_missing_control_but_does_not_duplicate_a_moved_one"
        ),
        |t, v| {
            let mut rows = bars::derive(&|_| false, 2, 0);
            place(
                &mut rows,
                Source::Move(PlaceId("trading.stop_loss".into())),
                BarId::Trading,
                0,
            );
            install(t, &rows);
            assert!(v.debug_bounds("toolbar-tp").is_none());
            v.update(|w, cx| {
                lite::start_reveal_mask(
                    LiteControl::TakeProfit.bit() | LiteControl::SellButtons.bit(),
                    w.window_handle(),
                    cx,
                )
            });
            t.settle();
            let tp = bounds(v, "toolbar-tp");
            let sells = bounds(v, "toolbar-sell-caption");
            assert!(tp.right() <= sells.left());
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.bars(GROUP).effective.rows.clone()),
                rows
            );
            v.update(|w, cx| lite::start_reveal_mask(0, w.window_handle(), cx));
            t.settle();
            assert!(v.debug_bounds("toolbar-tp").is_none());
            assert!(v.debug_bounds("toolbar-sell-caption").is_none());
            install(t, &moved());
            v.update(|w, cx| {
                lite::start_reveal_mask(LiteControl::TakeProfit.bit(), w.window_handle(), cx)
            });
            t.settle();
            assert!(v.debug_bounds("trade-place:trading.take_profit").is_none());
        },
    );
}

/// The trigger must actually paint the ring even when its popup has never been opened.
#[test]
fn a_folded_reveal_lights_the_closed_more_trigger() {
    folded_reveal(
        concat!(
            module_path!(),
            "::a_folded_reveal_lights_the_closed_more_trigger"
        ),
        BarId::Trading,
    );
}

/// An injected header reveal must highlight More when its target is in the closed menu.
#[test]
fn a_folded_clock_lights_the_header_more_trigger() {
    folded_reveal(
        concat!(
            module_path!(),
            "::a_folded_clock_lights_the_header_more_trigger"
        ),
        BarId::Header,
    );
}

/// Check the actual two-pixel flash ring on a button of exactly the More width.
fn folded_reveal(test: &str, row: BarId) {
    scene(test, move |app, backend, quads| {
        let header = row == BarId::Header;
        let target = if header {
            LiteControl::Clock
        } else {
            LiteControl::Live
        };
        let mut rows = bars::derive(&|k| k == target.key(), 2, 0);
        for _ in 0..10 {
            place(
                &mut rows,
                Source::Duplicate(PlaceId("trading.stop_loss".into())),
                row.clone(),
                if header { 3 } else { 0 },
            );
        }
        app.update(|cx| {
            backend.update(cx, |b, cx| {
                assert!(b.install_bars(GROUP, PresetMode::Manual, Some(rows), cx));
            });
            crate::persistence::dock_persist::register_panels(cx, backend.clone(), 0.);
        });
        let handle = app
            .open_window(size(px(680.), px(800.)), |w, cx| {
                let view = cx.new(|cx| {
                    crate::shell::Shell::new(
                        backend.clone(),
                        GROUP.into(),
                        None,
                        0.,
                        Default::default(),
                        w,
                        cx,
                    )
                });
                cx.new(|cx| Root::new(view, w, cx).bordered(false))
            })
            .unwrap();
        let mut ring = |reveal| {
            app.update_window(handle.into(), |_, w, cx| {
                if reveal {
                    lite::start_reveal_mask(target.bit(), w.window_handle(), cx);
                }
                w.refresh();
                let _ = w.draw(cx);
                w.render_to_image().unwrap();
                let scale = w.scale_factor();
                let pad = crate::design::ui_value(cx, 3.);
                let more = crate::design::glyph_btn_w(cx);
                let inset = crate::design::ui_value(cx, crate::design::HEADER_PAD_X);
                let edge = f32::from(w.viewport_size().width) - inset + pad;
                quads.take().iter().any(|q| {
                    q.border_widths.left.0 == 2. * scale
                        && (q.bounds.size.width.0 / scale - (more + 2. * pad)).abs() <= 1.
                        && if header {
                            q.bounds.origin.y.0 / scale < 2. * crate::design::header_height(cx)
                        } else {
                            (q.bounds.right().0 / scale - edge).abs() <= 1.
                        }
                })
            })
            .unwrap()
        };
        assert!(!ring(false));
        assert!(
            ring(true),
            "nothing points at the folded {target:?} control"
        );
    });
}

/// A custom caption can be identical in both directions. Check the actual hovered
/// quads of the same command face used inline, behind More and in button panels.
#[test]
fn hover_keeps_the_pressed_edge_on_the_shared_row_face() {
    use moon_core::config::{
        KeySlot,
        presets::{
            actions::ButtonAction,
            library::{Button, OwnBlock},
        },
    };
    scene(
        concat!(
            module_path!(),
            "::hover_keeps_the_pressed_edge_on_the_shared_row_face"
        ),
        |app, backend, quads| {
            let id = app.update(|cx| {
                backend.update(cx, |b, cx| {
                    *b.session.store_mut() = fixtures::core_store(2, 0, 0, 0, 0);
                    let link = Arc::make_mut(&mut b.presets.library)
                        .add(OwnBlock::Button(Button {
                            label: Some("Exit".into()),
                            action: Some(ButtonAction::Key(KeySlot::OrderSize(1))),
                            ..Default::default()
                        }))
                        .unwrap();
                    let mut rows = bars::derive(&|_| false, 2, 0);
                    let id = place(&mut rows, Source::Button(link), BarId::Trading, 0);
                    assert!(b.install_bars(GROUP, PresetMode::Manual, Some(rows), cx));
                    id
                })
            });
            let handle = app
                .open_window(size(px(520.), px(90.)), |w, cx| {
                    let face = cx.new(|_| RowCommand(backend.clone(), id));
                    cx.new(|cx| Root::new(face, w, cx).bordered(false))
                })
                .unwrap();
            app.update(|cx| {
                backend.update(cx, |b, _| {
                    b.group_windows.insert(GROUP.into(), handle);
                })
            });
            let mut edge = |slot| {
                app.update_window(handle.into(), |_, w, cx| {
                    backend.update(cx, |b, _| b.set_order_size_sel(GROUP, slot));
                    w.refresh();
                    let _ = w.draw(cx);
                    w.simulate_mouse_move(point(px(10.), px(10.)), cx);
                    w.refresh();
                    let _ = w.draw(cx);
                    w.render_to_image().unwrap();
                    let scale = w.scale_factor();
                    quads
                        .take()
                        .iter()
                        .filter(|q| q.border_color.a > 0. && q.bounds.size.width.0 > 30. * scale)
                        .map(|q| q.border_widths.top.0 / scale)
                        .fold(0., f32::max)
                })
                .unwrap()
            };
            assert_eq!(edge(0), 1.);
            assert_eq!(edge(1), 2.);
            assert_eq!(edge(0), 1.);
        },
    );
}

/// Keep unrelated borders out of the paint sample.
struct RowCommand(Entity<Backend>, PlaceId);

impl Render for RowCommand {
    /// Mount the production command and its ordinary input bindings.
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let host = ControlHost {
            window: w.window_handle(),
            group: GROUP,
            row: &BarId::Trading,
            host: "trading",
            place: self.1.as_str(),
            count: None,
            tab: None,
        };
        h_flex().child(
            draw(
                bars::OWN_BUTTON,
                host,
                &self.0,
                None,
                MoonPalette::active(cx),
                cx,
            )
            .unwrap()
            .mount(false)
            .unwrap(),
        )
    }
}
