//! Flags of the interface languages and logos of operating systems, drawn beside their names: a person
//! knows both faster by sight than by reading. Never in place of the words.
//!
//! A flag keeps its own colours inside a thin border, so a white edge does not melt into a light
//! background. A system's logo is one shape in a colour of the theme. Sources and licences:
//! `assets/marks/README.md`.

use std::sync::{Arc, OnceLock};

use gpui::*;
use include_dir::{Dir, include_dir};
use moon_core::config::Language;
use moon_ui::{MoonPalette, rgba_from};

use crate::{design, media};

static EMBEDDED: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/../../assets/marks");

/// Edge a mark is rasterized at, in texture pixels: three times what it is drawn at.
const RASTER_PX: u32 = 48;
/// Edge a mark is drawn at, unscaled: the height of the text beside it.
const MARK: f32 = 14.0;

/// An operating system with a logo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum System {
    Windows,
    Linux,
    MacOs,
}

impl System {
    /// The system this terminal runs on.
    pub(crate) fn here() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(windows) {
            Self::Windows
        } else {
            Self::Linux
        }
    }

    /// Its file under `assets/marks`.
    fn file(self) -> &'static str {
        match self {
            Self::Windows => "systems/windows.svg",
            Self::Linux => "systems/linux.svg",
            Self::MacOs => "systems/apple.svg",
        }
    }
}

/// Decode the embedded `file`, in `color` alone when one is given.
fn load(file: &str, color: Option<u32>) -> Option<Arc<RenderImage>> {
    let bytes = EMBEDDED.get_file(file)?.contents();
    let mut bgra = media::rasterize_svg(bytes, RASTER_PX)
        .map_err(|error| log::warn!("mark {file}: {error}"))
        .ok()?;
    if let Some(color) = color {
        let [blue, green, red, _] = color.to_le_bytes();
        for pixel in bgra.chunks_exact_mut(4) {
            pixel[..3].copy_from_slice(&[blue, green, red]);
        }
    }
    media::render_image_bgra(RASTER_PX, RASTER_PX, bgra)
}

/// The decoded mark, read and rasterized once a process for every file and colour.
fn texture(file: String, color: Option<u32>) -> Option<Arc<RenderImage>> {
    static CACHE: OnceLock<media::TextureCache<(String, Option<u32>)>> = OnceLock::new();
    media::cached(&CACHE, (file, color), |(file, color)| load(file, *color))
}

/// The flag of the country whose variant `language`'s dictionary is written in.
pub(crate) fn flag(language: Language, cx: &App) -> impl IntoElement + use<> {
    let size = design::ui_px(cx, MARK);
    div()
        .flex_none()
        .size(size)
        .rounded_full()
        .overflow_hidden()
        .border_1()
        .border_color(rgba_from(MoonPalette::active(cx).border, 1.0))
        .children(
            texture(format!("flags/{}.svg", language.code()), None)
                .map(|texture| img(texture).size_full()),
        )
}

/// The logo of `system`, in the colour of secondary text.
pub(crate) fn system_logo(system: System, cx: &App) -> impl IntoElement + use<> {
    let size = design::ui_px(cx, MARK);
    let color = MoonPalette::active(cx).text_soft;
    div()
        .flex_none()
        .size(size)
        .children(texture(system.file().to_owned(), Some(color)).map(|t| img(t).size_full()))
}

#[cfg(test)]
mod tests;
