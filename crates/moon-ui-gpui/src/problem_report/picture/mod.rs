//! Only covered pixels survive the capture. Caption changes never touch the original surface.
use super::{
    covers::{Alias, CoverMap, Kind},
    model::Picture,
};
use image::{ImageEncoder, Rgb, RgbImage, codecs::png::PngEncoder};
use moon_core::config::UiThemeMode;
use moon_core::problem_report::{clean::MaskHistory, compose::CleanWords};
use rust_i18n::t;

/// Resolve translations on the UI thread, before the worker can see another language.
pub(super) struct Labels {
    core: String,
    strategy: String,
    short_strategy: String,
    group: String,
    preset: String,
    unknown: String,
    more: String,
}

impl Labels {
    /// Only numeric public identifiers are substituted after capture.
    pub(super) fn new(locale: &str) -> Self {
        Self {
            core: t!("problem_report.core", locale = locale, uid = "")
                .trim_end()
                .to_owned(),
            strategy: t!("problem_report.picture.strategy", locale = locale).into_owned(),
            short_strategy: t!("problem_report.picture.short_strategy", locale = locale)
                .into_owned(),
            group: t!("problem_report.picture.group", locale = locale).into_owned(),
            preset: t!("problem_report.picture.preset", locale = locale).into_owned(),
            unknown: t!("problem_report.picture.unknown", locale = locale).into_owned(),
            more: format!("… ({})", t!("problem_report.picture.more", locale = locale)),
        }
    }

    /// Shorten only the word, preserving the report's complete strategy number.
    fn alias(&self, alias: Alias, masks: &MaskHistory) -> impl Iterator<Item = String> {
        let mut shorter = None;
        let full = match alias {
            Alias::Core(id) => format!("{} {id}", self.core),
            Alias::Strategy(core, id) => {
                let number = masks
                    .strategy_number(Some(core), id)
                    .map_or_else(|| "?".to_owned(), |n| n.to_string());
                shorter = Some([format!("{} {number}", self.short_strategy), number.clone()]);
                format!("{} {number}", self.strategy)
            }
            Alias::Group => self.group.clone(),
            Alias::Preset => self.preset.clone(),
        };
        std::iter::once(full).chain(shorter.into_iter().flatten())
    }
}

/// Public facts of the pictured window, frozen independently of the report's opening window.
pub struct Strip {
    pub core: Option<u64>,
    pub exchange: Option<String>,
    pub taken_ms: i64,
    pub theme: UiThemeMode,
    pub(super) labels: Labels,
}

/// Opaque screenshot colours. An alias can carry ink, a sum or free text never does.
#[derive(Clone, Copy)]
struct Colors {
    name: [u8; 3],
    muted: [u8; 3],
    paper: [u8; 3],
    line: [u8; 3],
    ink: [u8; 3],
    quiet: [u8; 3],
}

impl Strip {
    /// Use the captured theme even if the user switches it while editing the description.
    fn colors(&self) -> Colors {
        match self.theme {
            UiThemeMode::Graphite => Colors {
                name: [75, 80, 87],
                muted: [107, 114, 123],
                paper: [70, 75, 82],
                line: [86, 91, 98],
                ink: [241, 238, 232],
                quiet: [194, 190, 182],
            },
            UiThemeMode::Obsidian => Colors {
                name: [23, 26, 31],
                muted: [58, 63, 71],
                paper: [23, 26, 31],
                line: [37, 41, 47],
                ink: [236, 232, 224],
                quiet: [168, 161, 150],
            },
            UiThemeMode::Dark | UiThemeMode::DarkExperimental => Colors {
                name: [38, 41, 47],
                muted: [74, 80, 90],
                paper: [34, 37, 43],
                line: [47, 51, 56],
                ink: [232, 228, 220],
                quiet: [168, 161, 150],
            },
            UiThemeMode::Light | UiThemeMode::LightExperimental => Colors {
                name: [238, 242, 246],
                muted: [195, 204, 213],
                paper: [255, 255, 255],
                line: [213, 219, 225],
                ink: [23, 32, 42],
                quiet: [95, 107, 120],
            },
        }
    }

    /// Keep day and time on the same UTC clock, including after a midnight retake.
    fn metadata(&self, version: &str) -> Option<String> {
        let (date, time) = moon_core::applog::split_unix_ms(self.taken_ms);
        let day = date.get(8..10)?;
        let month = date.get(5..7)?;
        let year = date.get(..4)?;
        let clock = time.get(..8)?;
        let mut prefix = String::new();
        if let Some(core) = self.core {
            let exchange = self.exchange.as_deref().unwrap_or(&self.labels.unknown);
            prefix = format!("{} {core} · {exchange} · ", self.labels.core);
        }
        Some(format!(
            "{prefix}{day}.{month}.{year} {clock} UTC · {version}"
        ))
    }
}

/// Native clipping is unnecessary because the tile is copied only within the given space.
#[cfg(any(windows, target_os = "macos"))]
fn text(s: &str, px: u32, bg: [u8; 3], ink: [u8; 3], semibold: bool) -> Option<RgbImage> {
    crate::panels::chart::shot::report_text(s, px, bg, ink, semibold).ok()
}

/// Unsupported platforms never produce a bitmap.
#[cfg(not(any(windows, target_os = "macos")))]
fn text(_: &str, _: u32, _: [u8; 3], _: [u8; 3], _: bool) -> Option<RgbImage> {
    None
}

/// Immutable covered body, reusable across edits.
pub(super) struct Body {
    image: RgbImage,
    scale: f32,
    strip: Strip,
}

impl Body {
    /// Reject mismatched geometry. Even a clipped row gets an opaque plate,
    /// but only paint ink if a normal-sized label fits its visible bounds.
    pub(super) fn cover(
        mut image: RgbImage,
        map: CoverMap,
        strip: Strip,
        masks: &MaskHistory,
    ) -> Option<Self> {
        if image.dimensions() != (map.width, map.height)
            || map.frames.is_empty()
            || !map.scale.is_finite()
            || map.scale <= 0.
        {
            return None;
        }
        let colors = strip.colors();
        for p in map.plates {
            if p.right > map.width
                || p.bottom > map.height
                || p.left >= p.right
                || p.top >= p.bottom
            {
                return None;
            }
            let fill = match p.kind {
                Kind::Name(_) => colors.name,
                Kind::Whole | Kind::Sum => colors.muted,
            };
            let w = p.right - p.left;
            let h = p.bottom - p.top;
            for y in p.top..p.bottom {
                for x in p.left..p.right {
                    image.put_pixel(x, y, Rgb(fill));
                }
            }
            if let Kind::Name(alias) = p.kind {
                let px = (12. * map.scale).round().max(1.) as u32;
                if let Some(tile) = strip
                    .labels
                    .alias(alias, masks)
                    .filter_map(|label| text(&label, px, fill, colors.ink, false))
                    .find(|tile| tile.width() <= w && tile.height() <= h)
                {
                    image::imageops::replace(
                        &mut image,
                        &tile,
                        (p.left + (w - tile.width()) / 2).into(),
                        (p.top + (h - tile.height()) / 2).into(),
                    );
                }
            }
        }
        Some(Self {
            image,
            scale: map.scale,
            strip,
        })
    }

    /// Assemble the visible and file forms from the same RGB bytes.
    pub(super) fn caption(&self, words: Option<&CleanWords>) -> Option<Picture> {
        let width = self.image.width();
        let size = |n: f32| (n * self.scale).round().max(1.) as u32;
        let colors = self.strip.colors();
        let pad = size(20.);
        let available = width.checked_sub(2 * pad)?;
        let version = option_env!("MOONTERMINAL_RELEASE_BASE").unwrap_or(env!("CARGO_PKG_VERSION"));
        let meta = self.strip.metadata(version)?;
        let mut px = size(17.);
        let mut info = text(&meta, px, colors.paper, colors.quiet, false)?;
        while info.width() > available && px > 7 {
            px -= 1;
            info = text(&meta, px, colors.paper, colors.quiet, false)?;
        }
        if info.width() > available {
            return None;
        }
        let mut word_px = size(22.);
        let lines = loop {
            let paint = |line: &str| text(line, word_px, colors.paper, colors.ink, true);
            if let Some(lines) = wrap(
                words.map_or("", CleanWords::text),
                available,
                &self.strip.labels.more,
                |s| Some(paint(s)?.width()),
            ) {
                break lines
                    .iter()
                    .map(|line| paint(line))
                    .collect::<Option<Vec<_>>>()?;
            }
            if word_px <= 7 {
                return None;
            }
            word_px -= 1;
        };
        let rule = size(1.);
        let gap = if lines.is_empty() { 0 } else { size(2.) };
        let line_h = |line: &RgbImage| size(28.).max(line.height());
        let info_h = size(24.).max(info.height());
        let height = self.image.height()
            + rule
            + size(12.)
            + lines.iter().map(line_h).sum::<u32>()
            + gap
            + info_h
            + size(13.);
        let mut composed = RgbImage::from_pixel(width, height, Rgb(colors.paper));
        let pixels: &mut [u8] = composed.as_mut();
        pixels[..self.image.as_raw().len()].copy_from_slice(self.image.as_raw());
        for y in self.image.height()..self.image.height() + rule {
            for x in 0..width {
                composed.put_pixel(x, y, Rgb(colors.line));
            }
        }
        let mut y = self.image.height() + rule + size(12.);
        for line in lines {
            let h = line_h(&line);
            image::imageops::replace(
                &mut composed,
                &line,
                pad.into(),
                (y + (h - line.height()) / 2).into(),
            );
            y += h;
        }
        image::imageops::replace(
            &mut composed,
            &info,
            pad.into(),
            (y + gap + (info_h - info.height()) / 2).into(),
        );
        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(
                composed.as_raw(),
                width,
                height,
                image::ExtendedColorType::Rgb8,
            )
            .ok()?;
        let shown = crate::media::render_image_from_png(&png)?;
        Some(Picture {
            taken_at: self.strip.taken_ms,
            shown,
            png: png.into(),
        })
    }
}

/// Reserve space for the full-report cue before fitting a truncated second line.
fn wrap(
    words: &str,
    width: u32,
    more: &str,
    measure: impl Fn(&str) -> Option<u32>,
) -> Option<Vec<String>> {
    let flat = words.split_whitespace().collect::<Vec<_>>().join(" ");
    let shortened = flat.chars().count() > 210;
    let mut rest: &str = if shortened {
        &flat[..flat.char_indices().nth(180)?.0]
    } else {
        &flat
    };
    let mut lines = Vec::new();
    for line in 0..2 {
        if rest.is_empty() && !shortened {
            break;
        }
        let full = if shortened {
            format!("{rest}{more}")
        } else {
            rest.to_owned()
        };
        if measure(&full)? <= width {
            lines.push(full);
            break;
        }
        let suffix = if line == 1 { more } else { "" };
        let ends: Vec<_> = rest
            .char_indices()
            .map(|(i, ch)| i + ch.len_utf8())
            .collect();
        let (mut lo, mut hi) = (0, ends.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            if measure(&format!("{}{suffix}", &rest[..ends[mid]]))? <= width {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        if line == 1 && lo == 0 && measure(more)? <= width {
            lines.push(more.into());
            break;
        }
        let mut n = *ends.get(lo.checked_sub(1)?)?;
        if line == 0
            && n < rest.len()
            && let Some(boundary) = rest[..n].rfind(' ')
        {
            n = boundary;
        }
        lines.push(format!("{}{suffix}", rest[..n].trim_end()));
        rest = rest[n..].trim_start();
    }
    Some(lines)
}

#[cfg(test)]
mod tests;
