//! Persisted panel placement, exchange book choices and header ticker selection.

use std::collections::BTreeMap;

use super::*;

/// Mini chart asset, independent of the selected core and its market spelling.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum MiniCoin {
    #[default]
    Btc,
    Eth,
}

impl MiniCoin {
    /// The catalog symbol is also the short label shown in the dock.
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Btc => "BTC",
            Self::Eth => "ETH",
        }
    }
}

/// Stable venue identity across core replacements, renames and localization.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct VenueKey {
    /// Platform ordinal and DEX discriminator separated by a colon.
    pub exchange: String,
    /// Spot and derivatives books never share a preference.
    pub spot: bool,
}

/// Wire captions that cannot be reconstructed from a platform code and a DEX hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookVenueCaption {
    pub key: VenueKey,
    pub caption: crate::venue::caption::WireCaption,
}

/// The order retains absent venues. An explicit all-off choice lists every known key in `off`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BookVenues {
    pub order: Vec<VenueKey>,
    pub off: Vec<VenueKey>,
    pub captions: Vec<BookVenueCaption>,
}

impl BookVenues {
    /// Remember first sighting so a later disconnect cannot change an entry's position.
    pub fn discover(&mut self, keys: impl IntoIterator<Item = VenueKey>) -> bool {
        let before = self.order.len();
        for key in keys {
            if !self.order.contains(&key) {
                self.order.push(key);
            }
        }
        before != self.order.len()
    }
}

/// The core a trader picked in one exchange book column.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookCore {
    pub venue: VenueKey,
    // wire-id-exempt: terminal-issued, never a core id — see `config::wire_id`.
    pub core_uid: u64,
}

/// "Strategies" window panels: widths, their ownership, and the Versions collapsed state.
/// Width values are clamped by the window when applied.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct StrategiesPanels {
    pub tree_w: f32,
    pub versions_w: f32,
    pub sections_w: f32,
    /// Whether a splitter drag made the stored widths user-owned.
    ///
    /// `false` (also what a layout serialized before this field deserializes to) means the
    /// widths are responsive defaults recomputed from the window each frame; the first drag
    /// sets it and the stored widths are never recomputed again.
    pub widths_user_set: bool,
    pub versions_collapsed: bool,
}

impl Default for StrategiesPanels {
    /// Return a first-run panel layout whose tree and section widths remain responsive until drag.
    fn default() -> Self {
        Self {
            tree_w: 418.0,
            versions_w: 166.0,
            sections_w: 264.0,
            widths_user_set: false,
            // By default, the versions column is collapsed into a strip with a counter.
            versions_collapsed: true,
        }
    }
}

/// Group-window geometry plus legacy egui compatibility state (map key = group name).
#[derive(Clone, Serialize, Deserialize)]
pub struct GroupLayout {
    /// Outer window position (physical desktop pixels).
    pub x: i32,
    pub y: i32,
    /// Inner size (physical pixels).
    pub w: u32,
    pub h: u32,
    #[serde(default)]
    pub maximized: bool,
    /// macOS fullscreen state (WindowBounds::Fullscreen). Separate from `maximized`:
    /// the green macOS button produces Fullscreen rather than Maximized, and it must be
    /// restored using its own variant or the window will open normally.
    #[serde(default)]
    pub fullscreen: bool,
    #[serde(default)]
    /// Legacy egui dock-collapsed state.
    pub collapsed: bool,
    /// Legacy egui active dock-tab index.
    #[serde(default)]
    pub tab: u8,
    /// Legacy expanded-dock height (egui points). 0 = unspecified → default.
    #[serde(default)]
    pub dock_h: f32,
    /// Legacy egui order sorting: 0=by creation, 1=Sell first, 2=Buy first.
    #[serde(default)]
    pub orders_primary: u8,
    /// Legacy egui time sorting for orders: newest first.
    #[serde(default = "def_true")]
    pub orders_newest_first: bool,
    /// Legacy egui "current market only" order filter.
    #[serde(default)]
    pub orders_only_current: bool,
    /// Legacy egui order-kind filter: 0=all, 1=real, 2=emulated.
    #[serde(default)]
    pub orders_kind: u8,
    /// Window display UUID (`PlatformDisplay::uuid`) as a string. On macOS, window coordinates
    /// are display-relative, so x/y cannot restore the display; only the UUID can.
    /// Point-containment detection remains the fallback for old layouts without this field.
    #[serde(default)]
    pub display_uuid: Option<String>,
}

/// Visible-column masks of the Tuning strategy list, ONE PER AXIS.
///
/// The list stands beside a different tool in each mode, so it is asked a different question in
/// each: "By coin" wants the strategy's coin-list counts, the other two want the width those
/// columns take. Named fields rather than an array — the axes are an enum, and an index would
/// silently re-point every saved mask the day their order changes.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct StratColsByMode {
    pub filter: u16,
    pub coins: u16,
    pub time: u16,
    /// The "Entry/Exit" axis. Added after the key shipped, so a file saved before it has no
    /// value here: `None` is "never chosen" and the UI substitutes the axis default, while a
    /// saved `Some(0)` is the deliberate all-hidden mask the other three slots also allow.
    pub ticks: Option<u16>,
    /// The "Backtest" axis, absent the same way in a file saved before it.
    pub backtest: Option<u16>,
}

impl Default for StratColsByMode {
    /// Zero is a legitimate mask ("no toggleable column"), so the absent-key default cannot be
    /// `0` — the UI substitutes its own defaults when the whole key is missing instead.
    fn default() -> Self {
        Self {
            filter: 0,
            coins: 0,
            time: 0,
            ticks: None,
            backtest: None,
        }
    }
}

/// Remembered split placement for a panel: which split (by anchor neighbors), which index, which
/// side, and which slot sizes it occupied, so it can return to THE SAME position and retain its
/// previous proportions (important for splits with 3+ panels).
#[derive(Clone, Serialize, Deserialize)]
pub struct DockSplitSlot {
    /// All split neighbors (except the panel itself), used as anchors to find the correct split on
    /// return; any one present in the dock is sufficient. Stored in canonical split order.
    #[serde(default)]
    pub siblings: Vec<String>,
    /// Panels in the NEIGHBORING slot (beside which the panel stood). That slot may have been a nested
    /// split (column), so it is wrapped as a whole when recreating the split. Empty → use siblings.
    #[serde(default)]
    pub slot_panels: Vec<String>,
    /// Panel index in the split at detach time, used to insert it back in the same position
    /// (clamped to the number of slots). Important for splits with 3+ panels.
    #[serde(default)]
    pub index: usize,
    /// Panel side relative to its neighbor in a COLLAPSED split (2 panels): 0=Left, 1=Right,
    /// 2=Top, 3=Bottom (matches `moon_ui::DockSplitPlacement`).
    pub placement: u8,
    /// Pixel size of the PANEL slot along the split axis at detach time. 0.0 = flex (no fixed size).
    #[serde(default)]
    pub size: f32,
    /// Pixel size of the NEIGHBOR slot along the split axis (for a collapsed split). 0.0 = flex.
    #[serde(default)]
    pub sibling_size: f32,
}

/// The coin tab's control bar in the Screener, as its "Remember selection" switch keeps it.
///
/// The words are OPAQUE stable keys owned by the Screener in `moon-ui-gpui`, which drops the ones
/// it does not have. A field of the wrong type costs only itself, and one an earlier build stored
/// for a filter that is gone (`figures`, `approach`) costs nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScreenerSelection {
    /// Uids of the ticked cores; empty for every core. A core that is not there now keeps its place:
    /// the list says what the trader ticked, not what is connected.
    // wire-id-exempt: terminal-issued, never a core id — see `config::wire_id`.
    #[serde(deserialize_with = "de_lenient_or_default")]
    pub cores: Vec<u64>,
    /// The ticked market kinds; empty for every kind.
    #[serde(deserialize_with = "de_lenient_or_default")]
    pub types: Vec<String>,
    /// The ticked Listed answers; empty for every answer.
    #[serde(deserialize_with = "de_lenient_or_default")]
    pub listed: Vec<String>,
    /// The Market box, a trailing space (exact ticker) included.
    #[serde(deserialize_with = "de_lenient_or_default")]
    pub coin: String,
    /// The least 24-hour volume as the trader typed it before [`ScreenerVolumes`]. An empty text is
    /// "no floor"; `None` is the floor the window ships with.
    #[serde(deserialize_with = "de_lenient")]
    pub vol: Option<String>,
}

/// The Screener's Levels tab: what its grid shows and how.
///
/// The words are OPAQUE stable keys owned by the tab in `moon-ui-gpui`, which reads one it does not
/// have as "not chosen". `None` everywhere is the tab as shipped, and a field of the wrong type
/// costs only itself.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScreenerLevels {
    /// The one exchange shown, as `trade_sounds::exchange_key` spells it; `None` for all. One that
    /// is not connected now stays chosen.
    #[serde(deserialize_with = "de_lenient")]
    pub exchange: Option<String>,
    #[serde(deserialize_with = "de_lenient")]
    pub timeframe: Option<String>,
    #[serde(deserialize_with = "de_lenient")]
    pub sort: Option<String>,
    /// The event coins are picked by; `None` for coins with any line.
    #[serde(deserialize_with = "de_lenient")]
    pub event: Option<String>,
    /// The least 24-hour turnover of any exchange, USD, from before [`Self::volumes`]. Read only.
    #[serde(deserialize_with = "de_lenient")]
    pub min_volume: Option<f64>,
    /// How many of the most volatile coins the tab chooses from, zero for all; `None` for the number
    /// the tab ships with.
    #[serde(deserialize_with = "de_lenient")]
    pub most_volatile: Option<u32>,
    /// Columns by rows, as the tab spells it.
    #[serde(deserialize_with = "de_lenient")]
    pub grid: Option<String>,
    /// Whether a cell draws turnover bars.
    #[serde(deserialize_with = "de_lenient")]
    pub volume_bars: Option<bool>,
    /// Whether a cell blinks its frame when a ranking brings another coin into it; `None` for the
    /// shipped "yes".
    #[serde(deserialize_with = "de_lenient")]
    pub arrival_flash: Option<bool>,
    /// The opacity of the auto figures in a cell; `None` for the shipped one. Which they are is in
    /// `WindowLayout::auto_figures`.
    #[serde(deserialize_with = "de_lenient")]
    pub figures_opacity: Option<f32>,
    /// The least 24-hour volumes by exchange, which rule the coin table too. `None` until the trader
    /// edits one: each tab then goes by its own older number, [`Self::min_volume`] here and
    /// [`ScreenerSelection::vol`] there, which has no say any more once this is set.
    #[serde(deserialize_with = "de_lenient")]
    pub volumes: Option<ScreenerVolumes>,
}

/// The least 24-hour volume a coin of each exchange needs to be shown by the Screener, on every tab.
///
/// One number for all the exchanges, and the numbers of those that differ from it: an exchange not
/// named here, never connected or connected for the first time, goes by the common one. A closed lock
/// means that there are none that differ.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScreenerVolumes {
    /// Zero for no floor.
    #[serde(deserialize_with = "de_lenient_or_default")]
    common: f64,
    /// Whether each exchange may have a number of its own; closed as shipped.
    #[serde(deserialize_with = "de_lenient_or_default")]
    unlocked: bool,
    /// The exchange whose number was set last under the open lock: the one everybody gets when the
    /// lock closes. `None` while none was, which leaves the common number.
    #[serde(deserialize_with = "de_lenient")]
    touched: Option<String>,
    /// By `trade_sounds::exchange_key`, and by a key of the Screener's for the exchanges without a name.
    #[serde(deserialize_with = "de_lenient_or_default")]
    own: BTreeMap<String, f64>,
}

impl ScreenerVolumes {
    /// One number for every exchange, the lock closed.
    pub fn starting(common: f64) -> Self {
        Self {
            common: usable_volume(common),
            ..Self::default()
        }
    }

    /// Whether each exchange may have a number of its own.
    pub fn unlocked(&self) -> bool {
        self.unlocked
    }

    /// The number of an exchange, zero for no floor.
    pub fn floor(&self, exchange: &str) -> f64 {
        usable_volume(*self.own.get(exchange).unwrap_or(&self.common))
    }

    /// The number of every exchange that has none of its own, zero for no floor.
    pub fn common(&self) -> f64 {
        usable_volume(self.common)
    }

    /// The number closing the lock gives to every exchange.
    pub fn floor_when_locked(&self) -> f64 {
        self.touched
            .as_deref()
            .map_or(self.common(), |exchange| self.floor(exchange))
    }

    /// The exchanges with a number of their own.
    pub fn named(&self) -> impl Iterator<Item = &str> {
        self.own.keys().map(String::as_str)
    }

    /// Set the number of an exchange. Under a closed lock it becomes everybody's, that of an exchange
    /// which is away included.
    pub fn set_floor(&mut self, exchange: &str, floor: f64) {
        if self.unlocked {
            self.touched = Some(exchange.to_string());
            self.own.insert(exchange.to_string(), usable_volume(floor));
        } else {
            *self = Self::starting(floor);
        }
    }

    /// Open the lock, which changes no number, or close it over the number set last.
    pub fn set_unlocked(&mut self, unlocked: bool) {
        if !unlocked {
            *self = Self::starting(self.floor_when_locked());
        }
        self.unlocked = unlocked;
    }
}

/// `volume` as a floor: anything a layout file may hold that is none counts as no floor.
fn usable_volume(volume: f64) -> f64 {
    match volume.is_finite() && volume > 0.0 {
        true => volume,
        false => 0.0,
    }
}

/// The Screener's coin table: the chart of the chosen coin and its news beside it, and which click on a
/// name opens a coin.
///
/// `None` everywhere is the tab as shipped, and a field of the wrong type costs only itself. Sizes are
/// in design units.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScreenerCoins {
    /// Whether the chart is shown; `None` for the shipped "yes".
    #[serde(deserialize_with = "de_lenient")]
    pub preview: Option<bool>,
    #[serde(deserialize_with = "de_lenient")]
    pub preview_width: Option<f32>,
    /// Four charts at once instead of one.
    #[serde(deserialize_with = "de_lenient")]
    pub four: Option<bool>,
    /// The one chart's timeframe, spelled as in [`ScreenerLevels::timeframe`].
    #[serde(deserialize_with = "de_lenient")]
    pub timeframe: Option<String>,
    /// The timeframes of the four charts, row by row, each spelled the same way; `None` for the
    /// shipped ones.
    #[serde(deserialize_with = "de_lenient")]
    pub four_timeframes: Option<Vec<String>>,
    /// Whether the line under the charts is shown, with the correlation with Bitcoin and the turnover
    /// of the last minute; `None` for the shipped "yes".
    #[serde(deserialize_with = "de_lenient")]
    pub stats: Option<bool>,
    /// Whether a coin's name in the table opens it with a double click, one click only choosing the coin;
    /// `None` for the shipped "no": one click opens.
    #[serde(deserialize_with = "de_lenient")]
    pub name_by_double: Option<bool>,
    /// Whether the news under the table are shown; `None` for the shipped "yes".
    #[serde(deserialize_with = "de_lenient")]
    pub news: Option<bool>,
    #[serde(deserialize_with = "de_lenient")]
    pub news_height: Option<f32>,
    /// The coin the trader chose last.
    #[serde(deserialize_with = "de_lenient")]
    pub coin: Option<ScreenerCoin>,
}

/// A market of an exchange, whichever core carries it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenerCoin {
    /// As `trade_sounds::exchange_key` spells it.
    pub exchange: String,
    /// The core's canonical name.
    pub market: String,
}

/// Header price-ticker source selection. The core is stored by stable server `uid`
/// (survives configuration reordering), and the market by the core's canonical name.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeaderTicker {
    // wire-id-exempt: terminal-issued, never a core id — see `config::wire_id`.
    pub core_uid: u64,
    pub market: String,
}
