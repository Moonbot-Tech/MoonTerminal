//! Compare the outgoing attachment stack with the image sprites submitted for painting.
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

/// Keep original image dimensions on the tiles without uploading any pixels.
struct Atlas;

impl PlatformAtlas for Atlas {
    /// Only image tiles belong to the thumbnails, even if a label contains emoji.
    fn get_or_insert_with<'a>(
        &self,
        key: &AtlasKey,
        build: &mut dyn FnMut() -> anyhow::Result<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> anyhow::Result<Option<AtlasTile>> {
        Ok(build()?.map(|(size, _)| AtlasTile {
            texture_id: AtlasTextureId {
                index: 0,
                kind: key.texture_kind(),
            },
            tile_id: TileId(u32::from(matches!(key, AtlasKey::Image(_)))),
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
        images.retain(|sprite| sprite.tile.tile_id.0 == 1);
        images.sort_by(|a, b| a.bounds.top().0.total_cmp(&b.bounds.top().0));
        Ok(())
    }

    /// Supply the geometry-only atlas to this window.
    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        Arc::new(Atlas)
    }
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
