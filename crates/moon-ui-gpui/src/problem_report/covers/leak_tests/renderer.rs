//! Preserve the complete shaped string on each glyph, including unchanged prefixes.

use anyhow::Result;
use gpui::{
    AtlasKey, AtlasTextureId, AtlasTile, Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun,
    GlyphId, LineLayout, NoopTextSystem, Pixels, PlatformAtlas, PlatformHeadlessRenderer,
    PlatformTextSystem, RenderGlyphParams, Scene, Size, TextRenderingMode, TileId, point, size,
};
use std::{
    borrow::Cow,
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Mutex},
};

/// One visible sprite after GPUI's final content mask.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub(super) struct Glyph {
    pub text: Arc<str>,
    pub index: usize,
    pub color: [u32; 4],
    pub edges: [u32; 4],
}

/// Each glyph id identifies its source run and byte position, even for repeated digits.
#[derive(Default)]
pub(crate) struct Text(Mutex<Vec<(Arc<str>, usize)>>);

impl Text {
    /// Identify the first painted glyph of an exact run, excluding reserved image tiles.
    pub(crate) fn starts_run(&self, tile: TileId, label: &str) -> bool {
        tile.0.checked_sub(1).is_some_and(|id| {
            self.0
                .lock()
                .expect("glyph registry")
                .get(id as usize)
                .is_some_and(|(text, offset)| *offset == 0 && text.as_ref() == label)
        })
    }
}

impl PlatformTextSystem for Text {
    /// Deterministic metrics do not need installed fonts.
    fn add_fonts(&self, _: Vec<Cow<'static, [u8]>>) -> Result<()> {
        Ok(())
    }
    /// Make the text independent of the host font catalogue.
    fn all_font_names(&self) -> Vec<String> {
        Vec::new()
    }
    /// Use a single test font for every family.
    fn font_id(&self, font: &Font) -> Result<FontId> {
        NoopTextSystem.font_id(font)
    }
    /// Keep GPUI's test line metrics.
    fn font_metrics(&self, font: FontId) -> FontMetrics {
        NoopTextSystem.font_metrics(font)
    }
    /// Reuse GPUI's deterministic typographic ink box.
    fn typographic_bounds(&self, font: FontId, glyph: GlyphId) -> Result<Bounds<f32>> {
        NoopTextSystem.typographic_bounds(font, glyph)
    }
    /// Use identical advances for both data sets.
    fn advance(&self, _: FontId, _: GlyphId) -> Result<Size<f32>> {
        Ok(size(600., 0.))
    }
    /// Preserve character identity for individual measurements.
    fn glyph_for_char(&self, _: FontId, ch: char) -> Option<GlyphId> {
        Some(GlyphId(ch as u32))
    }
    /// Give each character nonzero physical ink above and below its baseline.
    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        let em = f32::from(params.font_size) * params.scale_factor;
        let width = DevicePixels((em * 0.6).ceil() as i32);
        let height = DevicePixels(em.ceil() as i32);
        Ok(Bounds::new(
            point(DevicePixels(0), DevicePixels(-(em * 0.8).round() as i32)),
            size(width, height),
        ))
    }
    /// The recorder consumes only geometry.
    fn rasterize_glyph(
        &self,
        _: &RenderGlyphParams,
        bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        Ok((bounds.size, Vec::new()))
    }
    /// Keep the entire private string attached to every painted character.
    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        let mut layout = NoopTextSystem.layout_line(text, font_size, runs);
        // Noop copies the signed font descent. Shaped lines on DirectWrite and CoreText
        // use the positive distance below the baseline when centering ink in a line.
        layout.descent = layout.descent.abs();
        let text: Arc<str> = text.into();
        let mut ids = self.0.lock().expect("glyph registry");
        for glyph in layout.runs.iter_mut().flat_map(|run| &mut run.glyphs) {
            ids.push((text.clone(), glyph.index));
            glyph.id = GlyphId(ids.len() as u32);
            glyph.is_emoji = false;
        }
        layout
    }
    /// Send all glyphs through the same sprite path.
    fn recommended_rendering_mode(&self, _: FontId, _: Pixels) -> TextRenderingMode {
        TextRenderingMode::Grayscale
    }
}

/// Tile zero is reserved for icons and images.
struct Atlas;

impl PlatformAtlas for Atlas {
    /// Pass the glyph id through to the scene and keep the raster size returned by GPUI.
    fn get_or_insert_with<'a>(
        &self,
        key: &AtlasKey,
        build: &mut dyn FnMut() -> Result<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> Result<Option<AtlasTile>> {
        let id = match key {
            AtlasKey::Glyph(g) => g.glyph_id.0,
            AtlasKey::Svg(_) | AtlasKey::Image(_) => 0,
        };
        Ok(build()?.map(|(size, _)| AtlasTile {
            texture_id: AtlasTextureId {
                index: 0,
                kind: key.texture_kind(),
            },
            tile_id: TileId(id),
            padding: 0,
            bounds: Bounds::new(Default::default(), size),
        }))
    }
    /// Tiles carry no cached pixels.
    fn remove(&self, _: &AtlasKey) {}
}

/// Read the finished scene, independently of the wrapper's layout and prepaint state.
pub(super) struct Recorder {
    pub text: Arc<Text>,
    pub glyphs: Rc<RefCell<Vec<Glyph>>>,
}

impl PlatformHeadlessRenderer for Recorder {
    /// Trigger recording via HeadlessAppContext's screenshot path.
    fn render_scene_to_image(
        &mut self,
        scene: &Scene,
        size: Size<DevicePixels>,
    ) -> Result<image::RgbaImage> {
        self.render_scene(scene, size)?;
        Ok(image::RgbaImage::default())
    }
    /// Capture only the nonempty intersection of a sprite and its actual device-pixel mask.
    fn render_scene(&mut self, scene: &Scene, _: Size<DevicePixels>) -> Result<()> {
        super::own_style::record(scene);
        let mut out = self.glyphs.borrow_mut();
        out.clear();
        let ids = self.text.0.lock().expect("glyph registry");
        for sprite in &scene.monochrome_sprites {
            let id = sprite.tile.tile_id.0;
            if id == 0 {
                continue;
            }
            let ink = sprite.bounds.intersect(&sprite.content_mask.bounds);
            if ink.size.width.0 <= 0. || ink.size.height.0 <= 0. {
                continue;
            }
            let (text, index) = &ids[id as usize - 1];
            let color = sprite.color;
            out.push(Glyph {
                text: text.clone(),
                index: *index,
                color: [color.h, color.s, color.l, color.a].map(f32::to_bits),
                edges: [
                    ink.left().0.floor() as u32,
                    ink.top().0.floor() as u32,
                    ink.right().0.ceil() as u32,
                    ink.bottom().0.ceil() as u32,
                ],
            });
        }
        Ok(())
    }
    /// Supply the glyph-preserving atlas to the test window.
    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        Arc::new(Atlas)
    }
}
