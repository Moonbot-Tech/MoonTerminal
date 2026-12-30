//! Chart appearance theme (background/grid/crosshair) in a separate portable
//! `theme.toml` file in the config directory. Copying the file transfers the appearance.
//! Stored as a pair of `[dark]`/`[light]` sets (like
//! `orders.toml`), so the file is self-contained and portable regardless of the recipient's
//! selected UI mode. Colors are specified in sRGB (like the palette/UI inputs); shaders
//! convert them to linear values (see [[srgb-shader-colors]]).
//!
//! A third table, `[obsidian]`, belongs to the Obsidian interface theme alone: its panels are
//! near-black, and the dark set's grey chart ground reads as a lighter box inside them. Which
//! table an interface mode draws is decided in ONE place, [`ChartColorSet::for_mode`]. Order
//! styles, line styles and badges are NOT part of this split — they keep their two sets, and
//! Obsidian draws the dark one there.

use serde::{Deserialize, Serialize};

use super::paths;
use super::schema::UiThemeMode;
use crate::palette;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, remote = "Self")]
/// Persisted sRGB chart appearance, including trade-tick colours.
pub struct ChartTheme {
    // --- Chart: background and grid ---
    /// Chart background (sRGB).
    pub bg: [u8; 3],
    /// Grid-line color (sRGB).
    pub grid: [u8; 3],
    /// Grid visibility, 0..1 (0 = hidden).
    pub grid_alpha: f32,
    /// Persisted photo-background opacity, 0..1; inactive while photo backgrounds are disabled.
    pub background_opacity: f32,
    /// Font-size adjustment for order-line labels AND the chart cursor (pixels, +/- from base 11.5).
    /// Slider in Settings/Interface. Does NOT affect axis labels or the corner ticker.
    pub label_font_delta: f32,

    // --- Chart: crosshair ---
    /// Crosshair color (sRGB).
    pub cross: [u8; 3],
    /// Crosshair-line opacity, 0..1.
    pub cross_alpha: f32,
    /// Crosshair-line half-thickness, in pixels.
    pub cross_thickness: f32,

    // --- Candles ---
    /// Rising-candle color (close ≥ open), sRGB. Default = [`crate::palette::CANDLE_UP`].
    pub candle_up: [u8; 3],
    /// Falling-candle color, sRGB. Default = [`crate::palette::CANDLE_DOWN`].
    pub candle_down: [u8; 3],
    /// Neutral candle color in the trade zone ("Neutral color in zone" checkbox), sRGB.
    pub candle_neutral: [u8; 3],
    /// Candle-body fill opacity, 0..1 (outlines/wicks are drawn more opaquely).
    pub candle_fill_alpha: f32,

    // --- Volumes ---
    // The volume bars themselves — the bottom band and the horizontal profile alike — draw in the
    // candle colours above, by decision: one pair for candles and volumes. Only the profile's
    // backdrop is its own colour, and only since palette generation 3: before that it borrowed
    // the order book's `book_bg`, and a reader who wanted the two apart had no way to get it.
    /// Backdrop of the horizontal-volume zone, sRGB. The bottom band has no backdrop of its own:
    /// it sits straight on the chart background, so this is the profile's alone.
    pub hvol_bg: [u8; 3],

    // --- Trade ticks ---
    // Per-backend shader literals are now uniforms shared by all three backends.
    /// Buy trade-tick colour, sRGB.
    pub tick_buy: [u8; 3],
    /// Sell trade-tick colour, sRGB.
    pub tick_sell: [u8; 3],
    /// Liquidation trade-tick colour, sRGB.
    pub tick_liq: [u8; 3],

    // --- Price lines ---
    // Colour and width used to live as literals in the shaders (one copy per backend). They are
    // uniforms now, so all three backends read the same numbers from here.
    /// Last-price line colour, sRGB.
    pub price_line: [u8; 3],
    /// Last-price line opacity, 0..1.
    pub price_line_alpha: f32,
    /// Mark-price line colour, sRGB.
    pub mark_line: [u8; 3],
    /// Mark-price line opacity, 0..1.
    pub mark_line_alpha: f32,
    /// Thickness of BOTH price lines, in LOGICAL pixels. The device scale is applied once, where
    /// the uniform is built.
    pub price_line_px: f32,

    // The trade-mark sizes and the bottom-volume band moved to
    // `super::layout::ChartGraphicsCfg`, edited from the chart's palette popup. They describe a
    // chart TAB rather than a colour scheme, so two tabs on one theme can now differ.
    // `super::theme_legacy` carries an existing user's values across.

    // --- Order book ---
    /// Order-book background BETWEEN the best bid/ask (spread gap), sRGB.
    pub book_bg: [u8; 3],
    /// Background of the ask half of the book (above the best ask), sRGB.
    pub book_bg_ask: [u8; 3],
    /// Background of the bid half of the book (below the best bid), sRGB.
    pub book_bg_bid: [u8; 3],
    /// Bid-side (buy) color, sRGB.
    pub book_bid: [u8; 3],
    /// Ask-side (sell) color, sRGB.
    pub book_ask: [u8; 3],
    /// Bid level-line colour, sRGB; absent follows the wall at 1.25 brightness.
    pub book_level_bid: Option<[u8; 3]>,
    /// Ask level-line colour, sRGB; absent follows the wall at 1.25 brightness.
    pub book_level_ask: Option<[u8; 3]>,
    /// Brightness/opacity of individual order-book level lines, 0..1.
    pub book_level_alpha: f32,
    /// Thickness of individual order-book level lines, in physical pixels.
    pub book_level_width: f32,

    // --- Chart labels ---
    /// Color of positive values in labels (profit %, bid depth), sRGB.
    pub label_positive: [u8; 3],
    /// Color of negative values in labels (loss %, ask depth), sRGB.
    pub label_negative: [u8; 3],
    /// Neutral-label color, sRGB.
    pub label_neutral: [u8; 3],
    /// Price/time axis-label color, sRGB.
    pub axis_label: [u8; 3],
    /// Corner core/market caption color, sRGB.
    pub caption_label: [u8; 3],
    /// Neutral cursor/readout text color, sRGB.
    pub readout_label: [u8; 3],
    /// Alpha of the opaque cursor/readout backing.
    pub readout_bg_alpha: f32,
    /// Alpha of the light corner-caption backing (core name/ticker).
    pub readout_soft_bg_alpha: f32,
    /// Alpha of order-line label backings. Semi-opaque: appears solid, but when labels overlap,
    /// the higher-priority label covers the lower one (which shows through → "slides under" rather than disappearing).
    pub line_label_bg_alpha: f32,
    /// Alpha of the readout-backing border.
    pub readout_border_alpha: f32,
    /// Readout-border thickness, in pixels. 0 = no border.
    pub readout_border_px: f32,

    // Order-line styles (colors/thicknesses/markers) live in a separate orders.toml
    // (see config::orders::OrdersStyle) and are not duplicated in the theme.

    // --- Chart engine bootstrap ---
    /// Initial chart-engine palette seed (sRGB); the active `MoonPalette` replaces it before rendering.
    pub panel_bg: [u8; 3],
}

impl Serialize for ChartTheme {
    /// Keep the same table shape for disk and clipboard.
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, serializer)
    }
}

impl<'de> Deserialize<'de> for ChartTheme {
    /// A non-finite value takes the absent field's default so a loaded palette equals itself.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut theme = Self::deserialize(d)?;
        let defaults = Self::default();
        macro_rules! repair {
            ($($field:ident),+ $(,)?) => {
                $(if !theme.$field.is_finite() {
                    theme.$field = defaults.$field;
                })+
            };
        }
        repair!(
            grid_alpha,
            background_opacity,
            label_font_delta,
            cross_alpha,
            cross_thickness,
            candle_fill_alpha,
            price_line_alpha,
            mark_line_alpha,
            price_line_px,
            book_level_alpha,
            book_level_width,
            readout_bg_alpha,
            readout_soft_bg_alpha,
            line_label_bg_alpha,
            readout_border_alpha,
            readout_border_px,
        );
        Ok(theme)
    }
}

impl Default for ChartTheme {
    /// Preserves dark colour defaults for new themes and missing persisted fields.
    fn default() -> Self {
        Self {
            bg: [30, 30, 30],
            grid: [40, 40, 40],
            grid_alpha: 1.0,
            background_opacity: 0.18,
            label_font_delta: -1.5,
            cross: [128, 128, 128],
            cross_alpha: 0.5,
            cross_thickness: 1.0,
            // Desaturated candle tones shared with the light set; neutral is gray. Deliberately
            // NOT the trade-cross colors any more: a saturated pair made the chart, the bottom
            // volume band (which reads these two fields) and the order book compete at once.
            candle_up: palette::CANDLE_UP,
            candle_down: palette::CANDLE_DOWN,
            candle_neutral: [128, 128, 128],
            candle_fill_alpha: 0.85,
            // `book_bg`, which the profile used to borrow, so a fresh install draws it exactly as
            // the version before the field existed.
            hvol_bg: [30, 30, 30],
            // Preserved colour defaults from the former shader literals.
            tick_buy: [47, 168, 92],
            tick_sell: [255, 142, 90],
            tick_liq: [255, 255, 0],
            // The five numbers below reproduce the literals the shaders used to carry, so a fresh
            // install renders byte-identically to the version before they became configurable:
            // last was vec4(0.82, 0.60, 0.36, 0.82), mark was vec4(0.42, 0.72, 1.00, 0.78), and
            // the line half-width was a fixed 0.85 px (hence 1.7 full width).
            price_line: [209, 153, 92],
            price_line_alpha: 0.82,
            mark_line: [107, 184, 255],
            mark_line_alpha: 0.78,
            price_line_px: 1.7,
            book_bg: [30, 30, 30],
            // The two halves of the order book are lightly tinted by side; the spread gap
            // between the best bid/ask remains the neutral book_bg.
            book_bg_ask: [42, 30, 27],
            book_bg_bid: [30, 36, 26],
            // The depth wall is drawn at a fixed alpha of 1.0 by the book shaders, so its weight
            // is set here, in the colour: each side is its candle tone composited at ~55% over
            // `book_bg`, strong enough to read as depth without out-shouting the candles.
            book_bid: [28, 100, 64],
            book_ask: [140, 46, 46],
            book_level_bid: None,
            book_level_ask: None,
            book_level_alpha: 0.5,
            book_level_width: 1.5,
            label_positive: palette::GREEN,
            label_negative: palette::RED,
            label_neutral: [211, 211, 211],
            axis_label: [211, 211, 211],
            caption_label: [211, 211, 211],
            readout_label: [211, 211, 211],
            readout_bg_alpha: 0.96,
            readout_soft_bg_alpha: 0.20,
            line_label_bg_alpha: 0.85,
            readout_border_alpha: 0.0,
            readout_border_px: 0.0,
            panel_bg: [24, 25, 27],
        }
    }
}

impl ChartTheme {
    /// Resolve a side's level colour to normalized sRGB RGBA for GPU upload.
    ///
    /// `bid` selects the buy side. Automatic colours retain the former shader's floating-point
    /// operation order, without rounding through RGB bytes; alpha remains in `book_level_alpha`.
    pub fn resolved_book_level(&self, bid: bool) -> [f32; 4] {
        let (explicit, wall) = if bid {
            (self.book_level_bid, self.book_bid)
        } else {
            (self.book_level_ask, self.book_ask)
        };
        let rgb = match explicit {
            Some(rgb) => rgb.map(|v| v as f32 / 255.0),
            None => wall.map(|v| (v as f32 / 255.0 * 1.25).min(1.0)),
        };
        [rgb[0], rgb[1], rgb[2], 1.0]
    }

    /// Default light set: dark default plus Moonbot light overrides.
    fn default_light() -> Self {
        let mut t = Self::default();
        t.apply_light_defaults();
        t
    }

    /// Default set of the Obsidian interface theme: the dark default on a near-black ground.
    ///
    /// Only the SURFACES move — the chart ground, the grid drawn on it, the two backdrops that sat
    /// on the same grey, the order-book halves and the engine's bootstrap panel colour. Candles,
    /// lines, ticks, walls and every label keep the dark values, which were chosen to carry on a
    /// dark ground.
    ///
    /// Also what serde substitutes for an ABSENT `[obsidian]` table, so a `theme.toml` written
    /// before the table existed loads as if it had always carried these values.
    ///
    /// Caveat, shared with the light set: a table that IS present but names only some keys takes
    /// the rest from [`ChartTheme::default`], the DARK values, not from here. "Copy" and every
    /// save write whole tables, so only a hand-made file reaches that.
    pub fn default_obsidian() -> Self {
        Self {
            bg: [8, 9, 11],
            grid: [22, 24, 28],
            // Equal to `book_bg`, as in the other two sets: the profile's backdrop and the spread
            // gap were one colour before they were split, and a fresh set keeps them together.
            hvol_bg: [8, 9, 11],
            book_bg: [8, 9, 11],
            book_bg_ask: [28, 13, 12],
            book_bg_bid: [10, 24, 16],
            panel_bg: [13, 15, 18],
            ..Self::default()
        }
    }

    /// Moonbot light defaults. Background/grid use values from the light MoonUI palette
    /// (chart_bg 0xFFFFFF / row_line 0xECEFF2). The renderer used to override them from the
    /// palette on the fly; now they are simply editable defaults in the light set.
    fn apply_light_defaults(&mut self) {
        self.bg = [255, 255, 255];
        self.grid = [236, 239, 242];
        self.cross = [128, 128, 128];
        // Same desaturated pair as the dark set: these two tones were chosen to carry on either
        // background, so the light theme no longer needs a saturated primary of its own.
        self.candle_up = palette::CANDLE_UP;
        self.candle_down = palette::CANDLE_DOWN;
        self.candle_neutral = [150, 150, 150];
        self.candle_fill_alpha = 0.85;
        self.hvol_bg = [255, 255, 255];
        // Only the colours are overridden: the dark tan and light blue both wash out on white.
        // The sizes and opacities read the same in either mode, so they are deliberately absent.
        //
        // The bottom-volume opacity and scale colour USED to be overridden here as well. They live
        // on `ChartGraphicsCfg` now, which is per chart TAB and therefore has no notion of a theme
        // mode, so that pair no longer switches with the mode. A light-mode user who never tuned
        // them lands on the dark numbers once and can set them back from the chart's palette popup;
        // `theme_legacy` carries the values of anyone who DID tune them.
        //
        // Caveat, and it predates these fields: this runs only from `default_light`, so a user
        // whose `theme.toml` already has a `[light]` table gets the DARK value for any key that
        // table does not mention (serde fills a missing key from `ChartTheme::default`). Deleting
        // `theme.toml` or the `[light]` table restores these.
        self.price_line = [166, 110, 46];
        self.mark_line = [26, 115, 190];
        // Only sell and liquidation need darker colours on white; buy is already readable.
        self.tick_buy = [47, 168, 92];
        self.tick_sell = [230, 110, 50];
        self.tick_liq = [181, 137, 0];
        self.book_bg = [255, 255, 255];
        self.book_bg_ask = [255, 244, 242];
        self.book_bg_bid = [243, 250, 242];
        // Each candle tone composited at ~60% over white. Not paler: automatic colours brighten a
        // level line to `min(rgb * 1.25, 1)`, and a paler wall clamps those stripes into the
        // background until the individual levels stop reading at all.
        self.book_bid = [118, 197, 157];
        self.book_ask = [240, 137, 137];
        self.book_level_bid = None;
        self.book_level_ask = None;
        self.book_level_alpha = 0.5;
        self.book_level_width = 1.5;
        self.label_positive = [0, 128, 0];
        self.label_negative = [255, 0, 0];
        self.label_neutral = [0, 0, 0];
        self.axis_label = [0, 0, 0];
        self.caption_label = [0, 0, 0];
        self.readout_label = [0, 0, 0];
        self.readout_bg_alpha = 0.96;
        self.readout_soft_bg_alpha = 0.20;
        self.line_label_bg_alpha = 0.85;
        self.readout_border_alpha = 0.0;
        self.readout_border_px = 0.0;
    }
}

/// Palette generation [`ChartThemeSet::default`] currently ships.
///
/// Bumped together with an appended entry in [`RETIRED_DARK`] / [`RETIRED_LIGHT`] whenever a
/// shipped default colour is retired — or, as generation 3 did, whenever a field splits off
/// another one and must INHERIT its value (see [`retire_theme`]). A file below this number is
/// carried across once and stamped; a file at or above it is never touched again.
const CURRENT_PALETTE_REV: u32 = 3;

/// The generation that gave the horizontal-volume backdrop its own colour. A file below it has
/// no `hvol_bg` key, and the value serde substituted for it is the SHIPPED default rather than
/// the `book_bg` the user was actually looking at.
///
/// Known limit, accepted: a file stamped 3 that an OLDER build then re-saved (a downgrade, a
/// colour changed there, an upgrade back) has lost the key but kept the stamp, so the next load
/// here lands the backdrop on the shipped default with no repair. Telling that file from a
/// current one would need the field to carry "absent" (an `Option` on a colour), and the cost is
/// a cosmetic reset on a path nobody supports — the picker puts it right in one click.
const HVOL_BG_SPLIT_REV: u32 = 3;

/// The palette generation of a `theme.toml` written BEFORE that field existed.
///
/// Deliberately NOT [`CURRENT_PALETTE_REV`], and for the same reason
/// [`super::schema::default_version`] is not `SCHEMA_VERSION`: this is what serde substitutes for
/// an ABSENT key, and every file missing it predates the marker and therefore still holds the
/// retired colours. `ChartThemeSet::default` — a fresh install, which ships the current palette —
/// stamps the current rev instead.
fn absent_palette_rev() -> u32 {
    0
}

/// One generation of retired default colours for ONE theme set.
///
/// Only the values this file has STOPPED shipping live here, and they are frozen literals on
/// purpose: dark `candle_up` happens to equal [`palette::GREEN`] and dark `candle_down`
/// [`palette::ORANGE`] today, but a retired value must not follow a token that moves later. The
/// REPLACEMENT is never stored — it is read from the live `Default`, so one pass carries a
/// two-generation-old file all the way to the current colour.
struct RetiredColors {
    candle_up: [u8; 3],
    candle_down: [u8; 3],
    book_bid: [u8; 3],
    book_ask: [u8; 3],
}

/// Dark-set defaults this file no longer ships, oldest generation first. APPEND-ONLY: a later
/// palette change adds an entry whose values are today's defaults.
const RETIRED_DARK: &[RetiredColors] = &[
    RetiredColors {
        candle_up: [47, 168, 92],
        candle_down: [255, 142, 90],
        book_bid: [75, 86, 48],
        book_ask: [170, 73, 39],
    },
    // Generation 1: the desaturated teal/coral pair and a ~40% book wall, retired as too dim.
    RetiredColors {
        candle_up: [38, 166, 154],
        candle_down: [239, 83, 80],
        book_bid: [33, 84, 80],
        book_ask: [114, 51, 50],
    },
];

/// Light-set defaults this file no longer ships. See [`RETIRED_DARK`].
const RETIRED_LIGHT: &[RetiredColors] = &[
    RetiredColors {
        candle_up: [0, 128, 0],
        candle_down: [255, 0, 0],
        book_bid: [0, 128, 0],
        book_ask: [255, 0, 0],
    },
    // Generation 1: the same teal/coral pair over a ~35% book wall, retired as too dim.
    RetiredColors {
        candle_up: [38, 166, 154],
        candle_down: [239, 83, 80],
        book_bid: [179, 224, 220],
        book_ask: [249, 195, 194],
    },
];

/// Replace every colour in `theme` that still equals a retired default with the current one.
///
/// Compared and swapped PER FIELD, never per struct: dark `label_positive` carries the same bytes
/// as the retired dark `candle_up`, and a struct-wide comparison would migrate a field nobody
/// retired. A value the user chose — anything not byte-identical to a retired default — is left
/// exactly as it was.
///
/// The retirement loop is idempotent: no current default equals any retired value, so a second
/// pass changes nothing. The generation-3 step below is NOT — it copies `book_bg` into `hvol_bg`,
/// which is what the profile drew before the field existed, and a second pass would overwrite a
/// backdrop the user has chosen since. Every caller therefore runs this only on a file whose
/// generation is below the current one (or on a flat file, which predates every generation), and
/// stamps it afterwards.
///
/// Args:
///     theme: The set read off disk, mutated in place.
///     fresh: The current defaults for this same theme mode, the source of every replacement.
///     retired: Every generation of defaults this mode has stopped shipping.
///     from_rev: The generation the file sits at, which decides whether the split applies.
///
/// Returns:
///     Whether any field changed, which is what decides if the file is written back.
fn retire_theme(
    theme: &mut ChartTheme,
    fresh: &ChartTheme,
    retired: &[RetiredColors],
    from_rev: u32,
) -> bool {
    let mut changed = false;
    let mut swap = |slot: &mut [u8; 3], old: [u8; 3], new: [u8; 3]| {
        if *slot == old {
            *slot = new;
            changed = true;
        }
    };
    for gen in retired {
        swap(&mut theme.candle_up, gen.candle_up, fresh.candle_up);
        swap(&mut theme.candle_down, gen.candle_down, fresh.candle_down);
        swap(&mut theme.book_bid, gen.book_bid, fresh.book_bid);
        swap(&mut theme.book_ask, gen.book_ask, fresh.book_ask);
    }
    if from_rev < HVOL_BG_SPLIT_REV && theme.hvol_bg != theme.book_bg {
        theme.hvol_bg = theme.book_bg;
        changed = true;
    }
    changed
}

/// Which of the chart colour tables in `theme.toml` an interface mode draws.
///
/// The chart is the one per-mode colour table with THREE entries; orders, lines and badges keep
/// two and are still chosen by [`UiThemeMode::is_light`]. A bool cannot name the third table, so
/// everything that shows or edits chart colours asks [`Self::for_mode`] instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChartColorSet {
    /// The `[dark]` table: Dark, Graphite and the experimental dark mode.
    Dark,
    /// The `[light]` table: Light and the experimental light mode.
    Light,
    /// The `[obsidian]` table: the Obsidian interface theme and nothing else.
    Obsidian,
}

impl ChartColorSet {
    /// The table `mode` draws.
    ///
    /// Spelled as an exhaustive match on purpose: a seventh interface mode must not compile until
    /// someone decides which chart table it draws, rather than land on dark by falling through.
    ///
    /// Args:
    ///     mode: Interface theme the user chose.
    ///
    /// Returns:
    ///     `Obsidian` for [`UiThemeMode::Obsidian`] only, `Light` for the two light modes, `Dark`
    ///     for the rest.
    pub const fn for_mode(mode: UiThemeMode) -> Self {
        match mode {
            UiThemeMode::Light | UiThemeMode::LightExperimental => Self::Light,
            UiThemeMode::Obsidian => Self::Obsidian,
            UiThemeMode::Dark | UiThemeMode::Graphite | UiThemeMode::DarkExperimental => Self::Dark,
        }
    }
}

impl From<UiThemeMode> for ChartColorSet {
    /// Same mapping as [`ChartColorSet::for_mode`].
    fn from(mode: UiThemeMode) -> Self {
        Self::for_mode(mode)
    }
}

/// Chart theme SEPARATELY per chart colour set (per theme, like [`super::OrdersStyleSet`], but
/// with a third entry). Stored in one `theme.toml` with `[dark]`/`[light]`/`[obsidian]` tables;
/// `ui_theme_mode` selects the active one through [`ChartColorSet::for_mode`].
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ChartThemeSet {
    /// Which palette generation this file's colours belong to; see [`CURRENT_PALETTE_REV`].
    ///
    /// Declared FIRST because it must serialise before the tables — TOML takes every key after
    /// a table header as belonging to that table. Not user-facing and absent from Settings: it
    /// records what the app already did, it is not a choice anyone makes.
    ///
    /// It describes the `dark` and `light` tables ONLY. `obsidian` was born after every retired
    /// colour and after the `hvol_bg` split, so no generation ever has anything to carry across
    /// in it.
    #[serde(default = "absent_palette_rev")]
    pub palette_rev: u32,
    pub dark: ChartTheme,
    pub light: ChartTheme,
    /// The Obsidian interface theme's own table.
    ///
    /// An ABSENT table loads as [`ChartTheme::default_obsidian`] and is NOT a reason to rewrite
    /// the file: a `theme.toml` from before the table existed stays byte-for-byte as the user
    /// left it until the set is saved for some other reason, and only then gains the table.
    #[serde(default = "ChartTheme::default_obsidian")]
    pub obsidian: ChartTheme,
}

impl Default for ChartThemeSet {
    fn default() -> Self {
        Self {
            palette_rev: CURRENT_PALETTE_REV,
            dark: ChartTheme::default(),
            light: ChartTheme::default_light(),
            obsidian: ChartTheme::default_obsidian(),
        }
    }
}

/// Whether `text` is a `theme.toml` in the TABLE shape rather than the legacy flat one.
///
/// The one discriminator for that question: [`ChartThemeSet::resolve`] and
/// [`super::theme_legacy`] must never disagree about which shape a file is in, so both call this.
/// `[obsidian` is listed with the other two so a hand-made file carrying only that table is read
/// as a set and keeps it, instead of being taken for a flat theme and rewritten without it. No
/// flat file can contain any of the three markers — it has no tables at all.
pub(super) fn has_set_tables(text: &str) -> bool {
    text.contains("[dark") || text.contains("[light") || text.contains("[obsidian")
}

impl ChartThemeSet {
    /// Carry both sets off an older palette generation onto the current defaults, ONCE.
    ///
    /// Gated on [`Self::palette_rev`], not on the colour values alone. A value gate would be
    /// repeatable, which would make every retired colour impossible to KEEP: the Settings pickers
    /// and the supported Moonbot import both write these four fields
    /// (`super::moonbot_import::apply`), and Moonbot's own `CandleGreen` is byte-identical to a
    /// retired light default. The stamp is what lets a user deliberately choose an old colour and
    /// still have it there after a restart.
    ///
    /// See [`retire_theme`] for the per-field rule.
    ///
    /// The `obsidian` table is left alone on purpose: it never shipped a colour that was later
    /// retired, and it was created with its own `hvol_bg`, so neither step has anything to do
    /// there — and running the `hvol_bg` inheritance over it would erase a backdrop the user set.
    ///
    /// Returns:
    ///     Whether anything changed, which is what decides if `theme.toml` is written back.
    fn retire_old_defaults(&mut self) -> bool {
        if self.palette_rev >= CURRENT_PALETTE_REV {
            return false;
        }
        let from_rev = self.palette_rev;
        retire_theme(
            &mut self.dark,
            &ChartTheme::default(),
            RETIRED_DARK,
            from_rev,
        );
        retire_theme(
            &mut self.light,
            &ChartTheme::default_light(),
            RETIRED_LIGHT,
            from_rev,
        );
        // Stamped even when no colour moved: the file has now been SEEN by this generation, and
        // without the stamp a user who had already customised all four would be re-examined, and
        // re-written, on every single launch.
        self.palette_rev = CURRENT_PALETTE_REV;
        true
    }

    /// The table for one chart colour set.
    ///
    /// The accessor for anything that SHOWS or EDITS chart colours: it is the only one that can
    /// reach the `obsidian` table.
    pub fn for_set(&self, set: ChartColorSet) -> &ChartTheme {
        match set {
            ChartColorSet::Dark => &self.dark,
            ChartColorSet::Light => &self.light,
            ChartColorSet::Obsidian => &self.obsidian,
        }
    }

    /// Mutable counterpart of [`Self::for_set`].
    pub fn for_set_mut(&mut self, set: ChartColorSet) -> &mut ChartTheme {
        match set {
            ChartColorSet::Dark => &mut self.dark,
            ChartColorSet::Light => &mut self.light,
            ChartColorSet::Obsidian => &mut self.obsidian,
        }
    }

    /// The table the interface `mode` draws; see [`ChartColorSet::for_mode`].
    pub fn for_mode(&self, mode: UiThemeMode) -> &ChartTheme {
        self.for_set(ChartColorSet::for_mode(mode))
    }

    /// Mutable counterpart of [`Self::for_mode`].
    pub fn for_mode_mut(&mut self, mode: UiThemeMode) -> &mut ChartTheme {
        self.for_set_mut(ChartColorSet::for_mode(mode))
    }

    /// The `light` or `dark` table by a bare light/dark answer: `light=true` → light, otherwise
    /// dark.
    ///
    /// NOT the way to pick what a chart draws — a bool cannot name `obsidian`, so under the
    /// Obsidian theme this hands back the dark table the user is not looking at. It stays for
    /// callers that genuinely know only light/dark: the Moonbot import, whose source has exactly
    /// those two styles. Everything else goes through [`Self::for_mode`] or [`Self::for_set`].
    pub fn get(&self, light: bool) -> &ChartTheme {
        if light { &self.light } else { &self.dark }
    }

    /// Mutable counterpart of [`Self::get`], with the same restriction.
    pub fn get_mut(&mut self, light: bool) -> &mut ChartTheme {
        if light {
            &mut self.light
        } else {
            &mut self.dark
        }
    }

    /// Reads `theme.toml`. The new format uses `[dark]`/`[light]`/`[obsidian]` tables. An OLD
    /// flat `ChartTheme` (effectively a dark theme; light mode overrode it with defaults) becomes
    /// `dark`, while `light` and `obsidian` take their defaults; the file is immediately saved
    /// again. Missing files receive defaults; unreadable or malformed originals are never replaced.
    pub fn load() -> Self {
        let path = paths::theme_path();
        let Ok(text) = super::toml_io::read_config_text(&path, "theme.toml") else {
            return Self::default();
        };
        let (set, write_back) = match Self::resolve(text.as_deref()) {
            Ok(resolved) => resolved,
            Err(error) => {
                super::toml_io::preserve_unreadable_config(&path);
                log::warn!(
                    "theme.toml parse failed ({error}); preserving the original until restart"
                );
                return Self::default();
            }
        };
        if write_back {
            let _ = set.save();
        }
        set
    }

    /// The whole load DECISION, over the file's TEXT rather than the file.
    ///
    /// Split out purely so it can be exercised, exactly as
    /// [`super::theme_legacy::read_legacy_from`] was: [`Self::load`] reads
    /// [`paths::theme_path`] and [`Self::save`] writes it, so a test of the branch behaviour
    /// through `load` would read and then OVERWRITE the developer's own `theme.toml`. Everything
    /// worth asserting lives here; `load` is left holding nothing but the two file operations.
    ///
    /// Args:
    ///     text: The file's contents, or `None` only when it is absent.
    ///
    /// Returns:
    ///     The set to install, and whether it must be written back. The flag is what keeps a
    ///     marker-shaped file that neither moved generation nor needed reshaping from being
    ///     rewritten on every launch.
    fn resolve(text: Option<&str>) -> anyhow::Result<(Self, bool)> {
        let Some(text) = text else {
            return Ok((Self::default(), true));
        };
        if has_set_tables(text) {
            let mut set: Self = super::parse_toml(text)?;
            // This branch never re-saved before, so it still writes only when the palette
            // generation actually moved. An already-migrated or fully custom file costs no write.
            // That includes a file with no `[obsidian]` table: serde has already filled it with
            // the default above, and an absent table is deliberately NOT a reason to write.
            let moved = set.retire_old_defaults();
            return Ok((set, moved));
        }
        // Migrate only a successfully parsed legacy flat theme.
        let mut flat: ChartTheme = super::parse_toml(text)?;
        // Scoped to the flat side deliberately: `light` below is built fresh from the current
        // defaults and cannot hold a retired byte, and a flat file predates the marker by
        // construction, so there is no generation to gate on either.
        retire_theme(
            &mut flat,
            &ChartTheme::default(),
            RETIRED_DARK,
            absent_palette_rev(),
        );
        let set = Self {
            palette_rev: CURRENT_PALETTE_REV,
            dark: flat,
            light: ChartTheme::default_light(),
            // A flat file predates the table, so there is nothing of the user's to keep here.
            obsidian: ChartTheme::default_obsidian(),
        };
        Ok((set, true))
    }

    /// Writes theme.toml (open, human-readable TOML that can be shared).
    pub fn save(&self) -> anyhow::Result<()> {
        super::toml_io::save(&paths::theme_path(), self, "theme.toml")
    }

    /// Text in theme.toml format for "Copy" in Settings (= file contents).
    pub fn to_share_string(&self) -> Option<String> {
        toml::to_string_pretty(self).ok()
    }

    /// Parses theme.toml text (clipboard paste / file contents). Validates using distinctive
    /// theme keys; serde ignores unknown fields and would silently produce the default for a
    /// foreign file. An old flat `ChartTheme` (effectively dark) replaces `dark` in `current`
    /// (as in the load migration). A table the text does not carry — `[obsidian]` in every paste
    /// made before that table existed — keeps the value `current` holds. `None` means the text is
    /// not a chart theme.
    pub fn parse_share(text: &str, current: &Self) -> Option<Self> {
        const KEYS: [&str; 4] = ["bg", "cross", "book_bid", "panel_bg"];
        let v: toml::Value = toml::from_str(text).ok()?;
        let table_has = |name: &str| {
            v.get(name)
                .and_then(|x| x.as_table())
                .is_some_and(|t| KEYS.iter().any(|k| t.contains_key(*k)))
        };
        let sent_dark = table_has("dark");
        let sent_light = table_has("light");
        let sent_obsidian = table_has("obsidian");
        if sent_dark || sent_light || sent_obsidian {
            let mut set: Self = toml::from_str(text).ok()?;
            // The condition above is an OR, so ONE table is enough to land here. serde fills the
            // others from the SHIPPED defaults rather than from the user's live theme, which
            // silently discards the sides they never sent — the exact loss the flat branch below
            // was written to avoid. Restore them the same way. (Pre-dates the palette work; the
            // "Copy" button always emits every table, so only a hand-made paste — or one copied
            // by a build older than the `[obsidian]` table — reaches it.)
            if !sent_dark {
                set.dark = current.dark.clone();
            }
            if !sent_light {
                set.light = current.light.clone();
            }
            if !sent_obsidian {
                set.obsidian = current.obsidian.clone();
            }
            // Carried across on the PASTED file's own generation — a paste is "load this file",
            // and `load` would do it on the next launch anyway. Only the sides actually sent are
            // touched: a side taken from `current` has already been through its own carry-over and
            // may legitimately hold a retired colour the user chose afterwards.
            let pasted_rev = set.palette_rev;
            if pasted_rev < CURRENT_PALETTE_REV {
                if sent_dark {
                    retire_theme(
                        &mut set.dark,
                        &ChartTheme::default(),
                        RETIRED_DARK,
                        pasted_rev,
                    );
                }
                if sent_light {
                    retire_theme(
                        &mut set.light,
                        &ChartTheme::default_light(),
                        RETIRED_LIGHT,
                        pasted_rev,
                    );
                }
            }
            // The generation the PASTED side now sits at: carried up to the current one just
            // above, or already past it when the file came from a newer build.
            let sent_rev = pasted_rev.max(CURRENT_PALETTE_REV);
            // `obsidian` takes no part in this: the generation describes `dark` and `light` only
            // (see the field), so whether that table was sent changes nothing below.
            set.palette_rev = match (sent_dark, sent_light) {
                (true, true) => sent_rev,
                // Neither generation-bearing side came from the paste — an `[obsidian]`-only
                // text. Both live sides are exactly what they were, and so is their generation.
                (false, false) => current.palette_rev,
                // MIXED set: one side from the paste, one from the live theme, and they may sit at
                // DIFFERENT generations. `palette_rev` describes the whole set, so it has to be the
                // OLDER of the two — the set is only as migrated as its least migrated half.
                // Stamping the pasted side's generation over an older live side would tell a future
                // build that the live side needs nothing, and it would keep its stale colours
                // forever, which is the one failure this marker exists to prevent.
                _ => sent_rev.min(current.palette_rev),
            };
            return Some(set);
        }
        if v.as_table()
            .is_some_and(|t| KEYS.iter().any(|k| t.contains_key(*k)))
        {
            let mut flat: ChartTheme = toml::from_str(text).ok()?;
            // ONLY the pasted dark side, which is why this does not go through
            // `retire_old_defaults`. `current.light` is the user's own live theme, which this
            // branch promises to preserve untouched; carrying it across here would let a paste of
            // an unrelated flat DARK theme rewrite a light colour the user never sent — and it may
            // legitimately hold a retired colour the user chose after their own migration ran.
            retire_theme(
                &mut flat,
                &ChartTheme::default(),
                RETIRED_DARK,
                absent_palette_rev(),
            );
            return Some(Self {
                palette_rev: CURRENT_PALETTE_REV,
                dark: flat,
                light: current.light.clone(),
                // A flat theme is one dark table: the user's Obsidian colours were never sent.
                obsidian: current.obsidian.clone(),
            });
        }
        None
    }
}

#[cfg(test)]
mod tests;
