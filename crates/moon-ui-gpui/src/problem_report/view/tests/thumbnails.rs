//! Inspect report attachment geometry and waiting button ink at the GPUI paint boundary.
use super::{Language, Offer, Picture, Shot, fixture};
use gpui::{
    App, AppContext as _, AtlasKey, AtlasTextureId, AtlasTile, Bounds, DevicePixels,
    HeadlessAppContext, NoopTextSystem, Pixels, PlatformAtlas, PlatformHeadlessRenderer,
    PolychromeSprite, Scene, Size, TileId, Window, px, size,
};
use std::{borrow::Cow, cell::RefCell, rc::Rc, sync::Arc};

/// Child layout in device pixels, including the final text file card.
struct Boxes(Vec<Bounds<gpui::ScaledPixels>>);

impl gpui::Global for Boxes {}

/// Observe the clickable boxes independently of their images' intrinsic sizes.
pub(in crate::problem_report::view) fn record_boxes(
    boxes: Vec<Bounds<Pixels>>,
    window: &mut Window,
    cx: &mut App,
) {
    cx.set_global(Boxes(
        boxes
            .iter()
            .map(|b| b.scale(window.scale_factor()))
            .collect(),
    ));
}

/// Preserve glyph ids and image bounds, reserving zero for SVG geometry.
struct Atlas;

impl PlatformAtlas for Atlas {
    /// Icons need only their bounds and tint, even without an asset source.
    fn get_or_insert_with<'a>(
        &self,
        key: &AtlasKey,
        build: &mut dyn FnMut() -> anyhow::Result<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> anyhow::Result<Option<AtlasTile>> {
        let (tile, size) = match key {
            AtlasKey::Svg(svg) => (0, svg.size),
            AtlasKey::Image(_) => (u32::MAX, build()?.expect("image pixels").0),
            AtlasKey::Glyph(g) => {
                let Some((size, _)) = build()? else {
                    return Ok(None);
                };
                (g.glyph_id.0, size)
            }
        };
        Ok(Some(AtlasTile {
            texture_id: AtlasTextureId {
                index: 0,
                kind: key.texture_kind(),
            },
            tile_id: TileId(tile),
            padding: 0,
            bounds: Bounds::new(Default::default(), size),
        }))
    }

    /// This atlas retains no tiles.
    fn remove(&self, _: &AtlasKey) {}
}

/// Collect the final paint bounds and clipping masks in place of a GPU.
struct Images(Rc<RefCell<Vec<PolychromeSprite>>>);

impl PlatformHeadlessRenderer for Images {
    /// A screenshot requests the completed scene after layout and paint.
    fn render_scene_to_image(
        &mut self,
        scene: &Scene,
        size: Size<DevicePixels>,
    ) -> anyhow::Result<image::RgbaImage> {
        self.render_scene(scene, size)?;
        Ok(image::RgbaImage::default())
    }

    /// Draw order may differ from inclusion order after atlas batching.
    fn render_scene(&mut self, scene: &Scene, _: Size<DevicePixels>) -> anyhow::Result<()> {
        let mut images = self.0.borrow_mut();
        images.clone_from(&scene.polychrome_sprites);
        images.retain(|sprite| sprite.tile.tile_id.0 == u32::MAX);
        images.sort_by(|a, b| a.bounds.top().0.total_cmp(&b.bounds.top().0));
        Ok(())
    }

    /// Supply the geometry-only atlas to this window.
    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        Arc::new(Atlas)
    }
}

/// Record both the label and the surface beneath it after the widget applies opacity.
#[derive(Default)]
struct ButtonPaint {
    quads: Vec<gpui::Quad>,
    ink: Vec<gpui::MonochromeSprite>,
}

/// Inspect only the final frame, after layout and focus handling.
struct Buttons(Rc<RefCell<ButtonPaint>>);

impl PlatformHeadlessRenderer for Buttons {
    /// A snapshot is requested only to inspect the submitted scene.
    fn render_scene_to_image(
        &mut self,
        scene: &Scene,
        size: Size<DevicePixels>,
    ) -> anyhow::Result<image::RgbaImage> {
        self.render_scene(scene, size)?;
        Ok(image::RgbaImage::default())
    }

    /// Keep the button's fill and the foreground of each run.
    fn render_scene(&mut self, scene: &Scene, _: Size<DevicePixels>) -> anyhow::Result<()> {
        let mut frame = self.0.borrow_mut();
        frame.quads.clone_from(&scene.quads);
        frame.ink.clone_from(&scene.monochrome_sprites);
        Ok(())
    }

    /// Use the same geometry as the attachment probe.
    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        Arc::new(Atlas)
    }
}

/// Disabled and loading styles both fade paint. Measure the actual composite on the footer.
#[test]
fn waiting_button_contrast() {
    use super::{MoonPalette, MoonTheme, UiThemeMode};
    use rust_i18n::t;
    crate::test_locale::warm();
    let _locale = crate::test_locale::force("ru");
    let text = Arc::new(crate::problem_report::covers::ProbeText::default());
    let paint = Rc::new(RefCell::new(ButtonPaint::default()));
    let output = paint.clone();
    let mut app = HeadlessAppContext::with_platform(text.clone(), Arc::new(()), move || {
        Some(Box::new(Buttons(output.clone())))
    });
    app.update(moon_ui::init);
    let mut least = f64::MAX;
    for mode in [UiThemeMode::Light, UiThemeMode::Dark] {
        let panel = app.update(|cx| {
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(mode, 1.),
                cx,
            );
            gpui::rgb(MoonPalette::active(cx).panel_head)
        });
        let handle = app
            .open_window(size(px(800.), px(750.)), |w, cx| {
                let report = cx.new(|cx| fixture("wait", w, cx));
                cx.new(|cx| crate::window::windowing::frame(moon_ui::Root::new(report, w, cx)))
            })
            .unwrap();
        app.update_window(handle.into(), |_, w, cx| {
            let _ = w.draw(cx);
            w.render_to_image().unwrap();
            w.remove_window();
        })
        .unwrap();
        let frame = paint.take();
        let run = |label: &str| {
            frame
                .ink
                .iter()
                .find(|s| text.starts_run(s.tile.tile_id, label))
                .unwrap_or_else(|| panic!("missing {label}"))
        };
        let caption = run(&t!("problem_report.wait"));
        let count = run(&t!("problem_report.progress", done = 1, total = 2));
        let button = frame
            .quads
            .iter()
            .filter(|q| {
                q.bounds.contains(&caption.bounds.center())
                    && q.bounds.contains(&count.bounds.center())
            })
            .filter(|q| q.background.as_solid().is_some_and(|c| c.a > 0.))
            .min_by(|a, b| a.bounds.size.width.0.total_cmp(&b.bounds.size.width.0))
            .unwrap();
        assert!(button.bounds.size.width.0 < 600.);
        let fill = panel.blend(button.background.as_solid().unwrap().to_rgb());
        let spinner = frame
            .ink
            .iter()
            .find(|s| s.tile.tile_id.0 == 0 && button.bounds.contains(&s.bounds.center()))
            .expect("spinner");
        let rgb = |c: gpui::Rgba| [c.r, c.g, c.b].map(|v| (v * 255.).round() as u8);
        for glyph in [caption, count, spinner] {
            let ink = fill.blend(glyph.color.to_rgb());
            let ratio = crate::contrast::contrast_ratio(rgb(ink), rgb(fill));
            eprintln!(
                "{mode:?} ink={:?} fill={:?} ratio={ratio:.2}",
                rgb(ink),
                rgb(fill)
            );
            least = least.min(ratio);
        }
    }
    assert!(least >= 4.5, "waiting button contrast {least}");
}

/// A block-sized image can grow past its row and cover the next picture or the file card.
#[test]
fn preview_paints_whole_pictures() {
    let sizes = [(2091, 1399), (360, 90), (200, 200), (150, 100), (665, 790)];
    let offers: Vec<_> = sizes
        .into_iter()
        .enumerate()
        .map(|(i, (w, h))| Offer {
            shot: Shot(i as u64),
            title: format!("UNIT_{i}"),
            retake: None,
            picture: Ok(Some(Picture {
                taken_at: 1234,
                shown: crate::media::render_image_bgra(w, h, vec![255; (w * h * 4) as usize])
                    .expect("image"),
                png: Arc::from([1]),
            })),
        })
        .collect();
    let images = Rc::new(RefCell::new(Vec::new()));
    let output = images.clone();
    let mut app =
        HeadlessAppContext::with_platform(Arc::new(NoopTextSystem), Arc::new(()), move || {
            Some(Box::new(Images(output.clone())))
        });
    app.update(moon_ui::init);
    for language in Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        for (width, height) in [(2560., 164.), (620., 104.)] {
            let handle = app
                .open_window(size(px(width), px(1440.)), |w, cx| {
                    let report = cx.new(|cx| {
                        let report = fixture("team", w, cx);
                        {
                            let draft = &mut report.session.borrow_mut().draft;
                            draft.offers = offers.clone();
                            draft.included = offers.iter().map(|o| o.shot).collect();
                        }
                        report
                    });
                    cx.new(|cx| crate::window::windowing::frame(moon_ui::Root::new(report, w, cx)))
                })
                .expect("report window");
            let (scale, Boxes(boxes)) = app
                .update_window(handle.into(), |_, w, cx| {
                    let _ = w.draw(cx);
                    w.render_to_image().expect("record painted sprites");
                    w.remove_window();
                    (w.scale_factor(), cx.remove_global::<Boxes>())
                })
                .expect("report frame");
            let sprites = images.take();
            assert_eq!(sprites.len(), sizes.len());
            assert_eq!(boxes.len(), sizes.len() + 1);
            for ((pair, sprite), (w, h)) in boxes.windows(2).zip(sprites).zip(sizes) {
                let area = pair[0];
                let ink = sprite.bounds;
                assert_eq!(area.size.height.0, height * scale);
                assert_eq!(pair[1].top().0 - area.bottom().0, 6. * scale);
                assert_eq!(ink.intersect(&area), ink, "{width}: {ink:?} in {area:?}");
                assert_eq!(ink.intersect(&sprite.content_mask.bounds), ink);
                let fit = (area.size.width.0 / w as f32).min(area.size.height.0 / h as f32);
                // GPUI snaps the two edges independently to whole device pixels.
                assert!((ink.size.width.0 - w as f32 * fit).abs() <= 1.);
                assert!((ink.size.height.0 - h as f32 * fit).abs() <= 1.);
            }
        }
    }
}
