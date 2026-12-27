//! Embedded-asset loaders: coin, exchange and UI icon textures, and sound playback.

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use gpui::RenderImage;
use image::{Frame, ImageBuffer, Rgba};

pub(crate) mod coin_icons;
pub(crate) mod exchange_logos;
pub(crate) mod icons;
pub(crate) mod sound;

/// Locate one `assets/<name>` directory: under the working directory first, then beside the
/// executable.
///
/// Every asset loader here ships its set embedded with `include_dir` and lets a file on disk take
/// priority, so a deployed installation can add or replace one without a rebuild. This is that
/// override rule, in one place — it used to be copied verbatim into three loaders, which meant the
/// beside-the-executable fallback had three definitions that could drift apart.
///
/// Args:
///     name: Directory name under `assets`, such as `"coins"`.
///
/// Returns:
///     The first existing directory, or the relative path when neither exists — callers treat a
///     failed read as "no override" and fall back to the embedded copy.
pub(crate) fn asset_dir(name: &str) -> PathBuf {
    let relative = PathBuf::from("assets").join(name);
    if relative.is_dir() {
        return relative;
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let beside_exe = dir.join("assets").join(name);
        if beside_exe.is_dir() {
            return beside_exe;
        }
    }
    relative
}

/// Negative results are unbounded by user input, so only the most recent 1,024 stay cached.
const MISS_CAP: usize = 1_024;

/// Decoded hits for real assets, plus a bounded LRU of symbols known to have no usable image.
pub(crate) struct TextureEntries<K> {
    hits: HashMap<K, Arc<RenderImage>>,
    misses: VecDeque<K>,
}

impl<K> Default for TextureEntries<K> {
    /// Create an empty cache without requiring the key type to implement `Default`.
    fn default() -> Self {
        Self {
            hits: HashMap::new(),
            misses: VecDeque::new(),
        }
    }
}

/// A process-wide texture cache. Hits live for the process; misses are bounded by [`MISS_CAP`].
pub(crate) type TextureCache<K> = Mutex<TextureEntries<K>>;

/// Return a cached texture, decoding it once on the first miss.
///
/// The decode runs OUTSIDE the lock. Holding a process-global mutex across a disk read and an image
/// decode blocks every other caller behind it, and these callers are render passes — that is a
/// stall on the frame loop, not a slow lookup. Two threads racing the same miss both decode and
/// then agree, which is the cheaper trade. A cache hit never expires; a negative hit moves to the
/// back of the miss LRU, and inserting past [`MISS_CAP`] evicts only the oldest negative result.
///
/// Args:
///     cache: The caller's own `OnceLock` cache slot.
///     key: Normalized cache key.
///     load: Decoder, run at most once per key in the common case.
///
/// Returns:
///     The cached texture, or `None` when the key has no usable image.
pub(crate) fn cached<K: Eq + Hash>(
    cache: &OnceLock<TextureCache<K>>,
    key: K,
    load: impl FnOnce(&K) -> Option<Arc<RenderImage>>,
) -> Option<Arc<RenderImage>> {
    let cache = cache.get_or_init(Default::default);
    // A poisoned lock means some other caller panicked mid-insert; the map itself is still a valid
    // cache, and refusing to draw an icon over it would be the worse answer.
    let lock = || {
        cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    };
    {
        let mut entries = lock();
        if let Some(hit) = entries.hits.get(&key) {
            return Some(hit.clone());
        }
        if let Some(position) = entries.misses.iter().position(|miss| *miss == key) {
            let recent = entries.misses.remove(position).unwrap();
            entries.misses.push_back(recent);
            return None;
        }
    }
    let texture = load(&key);
    let mut entries = lock();
    if let Some(texture) = texture {
        entries.misses.retain(|miss| *miss != key);
        entries.hits.insert(key, texture.clone());
        Some(texture)
    } else {
        entries.misses.retain(|miss| *miss != key);
        entries.misses.push_back(key);
        while entries.misses.len() > MISS_CAP {
            entries.misses.pop_front();
        }
        None
    }
}

/// Wrap straight-alpha BGRA bytes as the single-frame image GPUI's `img()` draws.
///
/// GPUI takes BGRA, not RGBA. Every loader here converts to it, so the layout contract lives in one
/// place rather than being restated wherever an image is decoded.
///
/// Args:
///     width: Image width in pixels.
///     height: Image height in pixels.
///     bgra: `width * height * 4` bytes of straight-alpha BGRA.
///
/// Returns:
///     The image, or `None` when the buffer does not match the dimensions.
pub(crate) fn render_image_bgra(
    width: u32,
    height: u32,
    bgra: Vec<u8>,
) -> Option<Arc<RenderImage>> {
    let buffer = ImageBuffer::<Rgba<u8>, Vec<u8>>::from_raw(width, height, bgra)?;
    Some(Arc::new(RenderImage::new(vec![Frame::new(buffer)])))
}

/// Rasterize an SVG into a square of `px` pixels in the layout [`render_image_bgra`] expects.
///
/// The longest edge is fitted and the rest CENTRED: the shipped files are square, but a replacement
/// dropped beside the executable need not be, and scaling one axis to fill would distort a mark while
/// anchoring it top-left would hang it off centre in its row.
///
/// Args:
///     bytes: The SVG.
///     px: Edge of the square, in texture pixels.
///
/// Returns:
///     Straight-alpha BGRA bytes, or why there are none.
pub(crate) fn rasterize_svg(bytes: &[u8], px: u32) -> Result<Vec<u8>, String> {
    let tree = resvg::usvg::Tree::from_data(bytes, &resvg::usvg::Options::default())
        .map_err(|error| format!("unparsable SVG: {error}"))?;
    let size = tree.size();
    let longest = size.width().max(size.height());
    let mut pixmap = resvg::tiny_skia::Pixmap::new(px, px)
        .filter(|_| longest > 0.0)
        .ok_or("an empty picture")?;
    let scale = px as f32 / longest;
    let offset_x = (px as f32 - size.width() * scale) * 0.5;
    let offset_y = (px as f32 - size.height() * scale) * 0.5;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_translate(offset_x, offset_y).pre_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    // resvg paints premultiplied RGBA; GPUI takes straight-alpha BGRA, the same layout the PNG
    // loaders produce. Demultiplying here rather than in the renderer keeps one convention.
    let mut bgra = Vec::with_capacity((px * px * 4) as usize);
    for pixel in pixmap.pixels() {
        let color = pixel.demultiply();
        bgra.extend_from_slice(&[color.blue(), color.green(), color.red(), color.alpha()]);
    }
    Ok(bgra)
}

/// Only a failed read falls back to the embedded bytes. A corrupt override stays unreadable.
fn load_png(dir: PathBuf, file: &str, embedded: &include_dir::Dir<'_>) -> Option<Arc<RenderImage>> {
    match std::fs::read(dir.join(file)) {
        Ok(bytes) => render_image_from_png(&bytes),
        Err(_) => render_image_from_png(embedded.get_file(file)?.contents()),
    }
}

/// Decode a PNG into the layout [`render_image_bgra`] expects.
///
/// Args:
///     bytes: Encoded PNG.
///
/// Returns:
///     The decoded image, or `None` when the bytes are not a readable image.
pub(crate) fn render_image_from_png(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    let mut image = image::load_from_memory(bytes).ok()?.to_rgba8();
    for pixel in image.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    let (width, height) = image.dimensions();
    render_image_bgra(width, height, image.into_raw())
}

#[cfg(test)]
mod tests;
