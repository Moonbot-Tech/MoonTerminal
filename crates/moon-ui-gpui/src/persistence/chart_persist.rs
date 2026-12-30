//! Chart-tab persistence, based on the idea in `detached.rs` but using a dedicated schema. Each tab
//! is keyed by group, host, number, and [`ChartBucket`]. Its `charts.json` specification can store scale
//! and layout settings, display overrides, custom-tab composition and comparison state, plus window
//! geometry when detached. The file lives at `paths::charts_path()` under the configuration directory.
//!
//! At startup, ordinary detached AddToChart tabs reopen empty at their saved geometry and display
//! only the branded logo until `ChartTabs::ingest` populates them by number and bucket. Custom tabs
//! restore their explicit `custom_coins` immediately. Live camera position is not persisted; newly
//! ingested markets begin in live-follow, while the schema restores only its explicit scale settings.

use moon_core::config::{ChartBucket, ServerConfig, paths};
use moon_core::session::CoreId;
use serde::{Deserialize, Serialize};

pub use moon_core::config::layout::GeomRect as WinGeom;

/// Per-tab chart-stack layout mode:
/// - `Fit`: slot extent zero stretches charts to share the window; an extent of at least 20 enables
///   COMPRESS, using fixed slots without scrolling and shrinking on overflow.
/// - `Scroll`: uses a fixed slot extent and scrolls along the stack orientation.
///
/// Fit and Scroll retain separate values in `layout_height_fit` and `layout_height_scroll`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum StackLayoutMode {
    Fit,
    Scroll,
}

/// Per-tab chart-stack orientation. `Vertical` stacks charts from top to bottom and is the default;
/// `Horizontal` places them left to right. In horizontal mode, the layout popup's slot-height field
/// represents slot width, applying the same FIT, COMPRESS, and SCROLL rules along the X axis.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum StackOrientation {
    Vertical,
    Horizontal,
}

impl StackOrientation {
    /// Returns whether the orientation is horizontal. A missing specification value means Vertical.
    pub fn is_horizontal(self) -> bool {
        matches!(self, StackOrientation::Horizontal)
    }
}

/// Where a market action button — `Cancel Buy`, `Panic Sell` — was drawn in the chart area.
///
/// LEGACY, and read exactly once: the buttons are captions now, placed like everything else the
/// chart prints, and `startup::action_buttons_migration` turns whatever a tab stored here into
/// caption rows and clears the key. Nothing writes it again; the type survives so that one pass can
/// still read a profile written before the move.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum ChartBtnPos {
    Hide,
    Left,
    Center,
    #[default]
    Right,
}

/// Per-tab price-axis position relative to the chart and order book. `Left` places the gutter left
/// of the plot and is the historical default. `Right` places it to the right beyond the order book,
/// so the axis does not separate the plot from the book. `Hide` removes the axis and returns its
/// space to the plot. A missing specification value means `Left`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum PriceAxisPos {
    Hide,
    #[default]
    Left,
    Right,
}

/// Persistent state for one chart tab. `num == 0` identifies Main; `num >= 1` identifies numbered
/// AddToChart or custom tabs.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct ChartTabSpec {
    /// The legacy list omits the address. Copies carry it in a separate envelope.
    #[serde(skip, default = "first_host")]
    pub host: String,
    #[serde(skip)]
    pub tab: String,
    pub group: String,
    pub num: u32,
    /// Legacy key from `charts.json` before named bundles. Some(core) denotes a split core and None
    /// a shared tab. It remains readable for compatibility; new records write `bucket` and leave
    /// `core` as None.
    #[serde(default)]
    pub core: Option<CoreId>,
    /// Canonical tab key for a dedicated core, shared group, or named bundle. Older files omit it,
    /// in which case [`ChartTabSpec::bucket`] derives it from `core`.
    #[serde(default)]
    pub bucket: Option<ChartBucket>,
    #[serde(default)]
    pub scale: Option<f32>,
    /// Some means the tab is detached into a window with this geometry; None keeps it in the tab strip.
    #[serde(default)]
    pub detached: Option<WinGeom>,
    /// Stack layout mode for this tab. None defaults to Fit.
    #[serde(default)]
    pub layout_mode: Option<StackLayoutMode>,
    /// Fit-mode slot extent in pixels: height for Vertical and width for Horizontal. Zero stretches
    /// charts for normal Fit; at least 20 enables COMPRESS with fixed slots and no scrolling. None
    /// defaults to zero.
    #[serde(default)]
    pub layout_height_fit: Option<u16>,
    /// Scroll-mode slot extent in pixels: height for Vertical and width for Horizontal. None selects
    /// the default.
    #[serde(default)]
    pub layout_height_scroll: Option<u16>,
    /// Whether this tab's charts show the order book. None defaults to enabled. When disabled, the
    /// book and its label are not rendered; Stage 2 also avoids subscribing to book data unless
    /// another window requests it.
    #[serde(default)]
    pub orderbook_enabled: Option<bool>,
    /// The liquidations switch a spec written BEFORE it moved into `chart_graphics` still
    /// carries, or `None` once the startup carry-over (`startup::lines_migration`) has consumed it.
    /// Written back only while carried, so a save before the carry-over keeps it for the next
    /// launch's pass and the save after it leaves the old key behind for good.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub liquidations_enabled: Option<bool>,
    /// Whether a hidden order book still leaves an order zone — the marked strip on the right —
    /// when zones are separate; off together with the book, the tab takes no order gesture at all.
    /// None defaults to enabled per window/tab, like `orderbook_enabled`.
    #[serde(default)]
    pub show_zone: Option<bool>,
    /// Whether placing an order automatically pins its chart. None defaults to disabled per window/tab.
    #[serde(default)]
    pub auto_pin: Option<bool>,
    /// Per-window/tab stack orientation. None defaults to Vertical.
    #[serde(default)]
    pub layout_orientation: Option<StackOrientation>,
    /// Screen divider: how many columns this tab lays its charts out in. None or 1 is the single
    /// column every stack was before the setting existed.
    #[serde(default)]
    pub layout_columns: Option<u8>,
    /// Whether the divider is exact. None works up to it as the charts stop fitting.
    #[serde(default)]
    pub layout_columns_exact: Option<bool>,
    /// Smallest slot the divider works to in FIT-stretch, which names no slot size of its own.
    #[serde(default)]
    pub layout_min_slot: Option<u16>,
    /// Whether a chart arriving in this tab's stack flashes its accent border. None defaults to
    /// enabled, which is what every file written before this field existed says.
    #[serde(default)]
    pub arrival_flash: Option<bool>,
    /// Whether the arrival border takes the core's Settings colour. None defaults to the theme
    /// accent, so a file written before this field existed keeps the accent stroke.
    #[serde(default)]
    pub arrival_core_color: Option<bool>,
    /// Whether the arrival border stays on after its pulses. None defaults to ending with them.
    #[serde(default)]
    pub arrival_hold: Option<bool>,
    /// Cap on how many detect charts this tab's stack shows at once. None means the tab named no
    /// cap of its own and takes the built-in default, so a file written before this field existed
    /// is capped rather than unbounded. ZERO alone means no cap, and is what a reader writes — or
    /// types into the popup's field — to opt out.
    #[serde(default)]
    pub max_charts: Option<u16>,
    /// What a detect does once the cap is reached: replace the stalest chart when true, or go
    /// unshown when false. None takes the built-in default, which replaces the stalest chart.
    #[serde(default)]
    pub max_charts_evict: Option<bool>,
    /// MAIN only: whether every detect the group's Detects feed would show also opens its chart in
    /// Main's own stack, behind the chart on screen rather than in place of it. None is off — Main
    /// was opened by hand alone before this setting existed, and an upgrade must not start opening
    /// charts nobody asked for. Ignored on every numbered tab.
    #[serde(default)]
    pub main_detects: Option<bool>,
    /// LEGACY position of `Cancel Buy`, read once by the migration that made it a caption and then
    /// cleared. Not written any more — see [`ChartBtnPos`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel_buy_pos: Option<ChartBtnPos>,
    /// LEGACY position of `Panic Sell`, on the same terms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panic_sell_pos: Option<ChartBtnPos>,
    /// Explicit `(core, market)` list for a custom multi-market tab created through search. Some
    /// classifies the specification as custom, causing startup to restore exactly these charts
    /// instead of waiting for detect ingest like an ordinary AddToChart tab. None is a regular tab.
    #[serde(default)]
    pub custom_coins: Option<Vec<(CoreId, String)>>,
    /// Editable custom-tab name from the settings popup. None uses the localized default Set N label.
    #[serde(default)]
    pub custom_label: Option<String>,
    /// Comparison-mode `(core, market)` anchor whose chart leads the price scale, shows the lock,
    /// and sits on the left. None disables comparison. Used only by horizontal, usually custom, tabs.
    #[serde(default)]
    pub compare_anchor: Option<(CoreId, String)>,
    /// Whether comparison peers use book-only broom mode, hiding the plot and price axis while
    /// leaving the order book visible.
    #[serde(default)]
    pub compare_orderbook_only: bool,
    /// Per-window/tab price-axis position. None defaults to Left.
    #[serde(default)]
    pub price_axis_pos: Option<PriceAxisPos>,
    /// Whether to show the time axis, including bottom labels and their gutter. None defaults to
    /// enabled per window/tab. When disabled, labels are omitted and the plot uses the full height.
    #[serde(default)]
    pub time_axis_visible: Option<bool>,
    /// Whether to show order-line labels. None defaults to enabled per window/tab.
    #[serde(default)]
    pub line_labels: Option<bool>,
    /// Whether to show crosshair cursor-readout labels. None defaults to enabled per window/tab.
    #[serde(default)]
    pub cursor_labels: Option<bool>,
    /// Per-window/tab candle and trade display settings such as timeframe, mode, and zone from the
    /// candle popup. None inherits the global `layout.candle_view` default.
    #[serde(default)]
    pub candle_view: Option<moon_core::market::CandleViewCfg>,
    /// Per-window/tab chart-drawing settings from the palette popup: trade-arrow size, connector
    /// thickness, closed-trade visibility, the closed order's sell line, trade-mark size, and the
    /// bottom-volume band. None inherits the global `layout.chart_graphics` default, which is what
    /// every file written before this field existed does.
    #[serde(default)]
    ///
    /// A `Some` written before the trade-mark and bottom-volume settings moved onto this struct
    /// carried only the original five values; `startup::graphics_migration` back-filled the other
    /// six once, from the user's old `theme.toml`.
    pub chart_graphics: Option<moon_core::config::ChartGraphicsCfg>,
    /// Per-window/tab chart captions from the labels popup: which figures the chart prints beside
    /// its plot, in which corner and style. None inherits the global `layout.chart_labels` default,
    /// which is what every file written before this field existed does.
    ///
    /// Read LENIENTLY, like `layout.toml` reads its own copy: this file holds every chart tab and
    /// [`load_all`] discards ALL of them on a parse error, so one unreadable caption — a field name
    /// from a newer build, a hand-edited spelling — would cost the user their whole chart layout.
    /// Dropping the captions of one tab costs that tab its captions and nothing else.
    #[serde(default, deserialize_with = "de_lenient_labels")]
    pub chart_labels: Option<moon_core::config::ChartLabelsCfg>,
    /// Detached-window time-axis X scale in pixels per millisecond, synchronized there with
    /// Shift+middle-click. None inherits the group scale or the built-in chart default.
    #[serde(default)]
    pub x_ppm: Option<f32>,
}

impl ChartTabSpec {
    /// Creates a group/number/bucket specification with schema defaults: optional fields are None
    /// and comparison book-only mode is false. [`upsert`] uses this to avoid duplicating the long
    /// field literal across persistence paths.
    pub fn new(group: String, num: u32, bucket: ChartBucket) -> Self {
        Self {
            group,
            host: first_host(),
            num,
            bucket: Some(bucket),
            ..Self::default()
        }
    }

    /// Returns the canonical tab key from `bucket`, or derives it from legacy `core`: Some(core)
    /// becomes Core and None becomes Shared.
    pub fn bucket(&self) -> ChartBucket {
        self.bucket.clone().unwrap_or(match self.core {
            Some(id) => ChartBucket::Core(id),
            None => ChartBucket::Shared,
        })
    }

    /// Returns whether this specification matches a group, host, number, and bucket key. This centralizes
    /// the predicate used by `chart_specs.iter().find(...)` calls.
    pub fn matches(&self, group: &str, host: &str, num: u32, bucket: &ChartBucket) -> bool {
        self.group == group && self.host == host && self.num == num && self.bucket() == *bucket
    }
}

/// Finds a group/host/number/bucket specification and applies `f`, or creates one with
/// [`ChartTabSpec::new`] before applying `f`. This is the shared upsert for `ChartTabs` and
/// `DetachedChartHost` persistence paths. The caller sets Backend's `chart_specs_dirty` flag.
pub fn upsert(
    specs: &mut Vec<ChartTabSpec>,
    group: &str,
    host: &str,
    num: u32,
    bucket: &ChartBucket,
    f: impl FnOnce(&mut ChartTabSpec),
) {
    if let Some(s) = specs
        .iter_mut()
        .find(|s| s.matches(group, host, num, bucket))
    {
        f(s);
    } else {
        let mut s = ChartTabSpec::new(group.to_string(), num, bucket.clone());
        s.host = host.to_owned();
        f(&mut s);
        specs.push(s);
    }
}

/// Remaps legacy positional CoreIds in `Core(n)` or `core = n` to stable UIDs. This runs exactly
/// once while upgrading a configuration older than `COREID_UID_VERSION`, as indicated by
/// `AppConfig::chart_core_remap_needed`, while server order in `servers.enc` still matches the order
/// used to write `charts.json`. Before v11, `n` was a one-based position in the server list, so it
/// maps to `servers[n - 1].uid`. Out-of-range IDs from orphaned tabs remain unchanged; no live core
/// has that ID, so the tab remains empty.
///
/// Schema versioning provides one-shot safety. Do not call this again on an already remapped file,
/// because a stable UID would be misinterpreted as a position and rebound incorrectly.
pub fn remap_core_ids(specs: &mut [ChartTabSpec], servers: &[ServerConfig]) {
    let pos_to_uid = |n: CoreId| -> Option<CoreId> {
        // Map the old one-based positional ID to the server occupying that position.
        n.checked_sub(1)
            .and_then(|i| servers.get(i as usize))
            .map(|s| s.uid)
    };
    let mut remapped = 0usize;
    for spec in specs.iter_mut() {
        if let Some(ChartBucket::Core(n)) = spec.bucket
            && let Some(uid) = pos_to_uid(n)
        {
            spec.bucket = Some(ChartBucket::Core(uid));
            remapped += 1;
        }
        if let Some(n) = spec.core
            && let Some(uid) = pos_to_uid(n)
        {
            spec.core = Some(uid);
            remapped += 1;
        }
    }
    log::info!(
        "charts.json: ремап позиционных CoreId → uid ({remapped} вкладок, {} серверов)",
        servers.len()
    );
}

/// Highest core uid any saved chart tab still references.
///
/// Feeds the durable uid high-water mark. Every one of these fields keys a tab, a custom coin
/// list or a comparison anchor by core, so reissuing a uid a saved tab still names would
/// silently reopen the deleted core's chart state against the new core.
///
/// A file written before `COREID_UID_VERSION` holds POSITIONAL ids rather than uids. They are
/// folded in regardless: the floor is monotonic, so these small legacy values can only cause a
/// conservative skip of a few uid numbers before the file is remapped.
pub fn max_core_uid(specs: &[ChartTabSpec]) -> Option<u64> {
    specs
        .iter()
        .flat_map(|s| {
            let bucket = match s.bucket {
                Some(ChartBucket::Core(core)) => Some(core),
                _ => None,
            };
            let coins = s.custom_coins.iter().flatten().map(|(core, _)| *core);
            s.core
                .into_iter()
                .chain(bucket)
                .chain(s.compare_anchor.iter().map(|(core, _)| *core))
                .chain(coins)
        })
        .max()
}

/// Read one tab's captions without letting them reject the file, and repair what they state.
///
/// The salvaging half is `moon_core`'s shared helper — the same one the `display_uuid` field above
/// uses, and the same one `layout.toml` reads its own copy of this configuration with. Only the
/// repair is added here, for the reason that file states: a value read but not sanitized would
/// differ from the stored one on every comparison downstream.
fn de_lenient_labels<'de, D>(d: D) -> Result<Option<moon_core::config::ChartLabelsCfg>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let mut cfg = moon_core::config::layout::de_lenient::<D, moon_core::config::ChartLabelsCfg>(d)?;
    if let Some(cfg) = cfg.as_mut() {
        cfg.sanitize();
    }
    Ok(cfg)
}

/// The bare panel is the only one older releases understand.
pub(crate) const FIRST_HOST: &str = moon_core::config::presets::ids::BlockKind::Chart.panel_name();

/// Default address for records without a host.
fn first_host() -> String {
    FIRST_HOST.to_owned()
}

/// Missing and explicitly empty files behave like an empty current snapshot.
impl Default for HostFile {
    fn default() -> Self {
        Self {
            version: 1,
            charts: Vec::new(),
        }
    }
}

/// The copy file owns its version independently of the preset journal.
#[derive(Deserialize, Serialize)]
struct HostFile {
    version: u32,
    charts: Vec<HostSpec>,
}

/// Flatten the shared payload so there is only one definition of all display settings.
#[derive(Deserialize, Serialize)]
struct HostSpec {
    host: String,
    tab: String,
    #[serde(flatten)]
    spec: ChartTabSpec,
}

/// Empty files carry no tabs. Every other read uses the common seal on I/O or parse failure.
fn read_tabs<T: Default + serde::de::DeserializeOwned>(path: &std::path::Path, label: &str) -> T {
    if path.metadata().is_ok_and(|m| m.is_file() && m.len() == 0) {
        return T::default();
    }
    moon_core::config::load_json(path, label)
}

/// Migrations, uid accounting and cleanup see exactly one list.
pub fn load_all() -> Vec<ChartTabSpec> {
    load_with_predecessors(None, None)
}

/// During a read-only start a covered file has a frozen predecessor. An empty predecessor
/// means that file did not exist before the transaction. Uncovered stores still come from disk.
pub(super) fn load_with_predecessors(
    primary: Option<&str>,
    hosts: Option<&str>,
) -> Vec<ChartTabSpec> {
    use moon_core::config::presets::ids::{BlockKind, is_copy, kind_of};
    let mut list: Vec<ChartTabSpec> = match primary {
        Some(text) => serde_json::from_str(text).unwrap_or_default(),
        None => read_tabs(&paths::charts_path(), "charts.json"),
    };
    let path = paths::chart_hosts_path();
    let file: HostFile = match hosts {
        Some(text) => serde_json::from_str(text).unwrap_or_default(),
        None => read_tabs(&path, "chart_hosts.json"),
    };
    if file.version != 1
        || file
            .charts
            .iter()
            .any(|entry| !is_copy(&entry.host) || kind_of(&entry.host) != Some(BlockKind::Chart))
    {
        moon_core::config::preserve_unreadable_config(&path);
        log::warn!("Unsupported chart host file, preserving the original");
        return list;
    }
    list.extend(file.charts.into_iter().map(|entry| ChartTabSpec {
        host: entry.host,
        tab: entry.tab,
        ..entry.spec
    }));
    list
}

/// Keep the two write outcomes independent so an unreadable copy cannot erase ordinary tabs.
fn save_tabs(path: &std::path::Path, label: &str, tabs: &impl Serialize) -> bool {
    if moon_core::config::is_sealed(path) {
        return false;
    }
    match serde_json::to_string_pretty(tabs) {
        Ok(s) => match moon_core::config::write_file_atomic(path, s.as_bytes(), label) {
            Ok(()) => true,
            Err(error) => {
                log::warn!("{label} write failed: {error}");
                false
            }
        },
        Err(error) => {
            log::warn!("{label} serialization failed: {error}");
            false
        }
    }
}

/// Preserve legacy bytes and avoid creating an empty companion on a single-host profile.
/// A migration may set its completion flag only after both writes have succeeded.
pub fn save_all(list: &[ChartTabSpec]) -> bool {
    // Startup migrations run outside the serial lane. Never turn a held install into
    // an apparent external chart edit while its rollback images are still active.
    !super::preset_commit::unresolved()
        && save_writable(list)
        && !moon_core::config::is_sealed(&paths::charts_path())
        && !moon_core::config::is_sealed(&paths::chart_hosts_path())
}

/// Staging and normal persistence use the same host and tab envelope.
fn host_file(copies: Vec<&ChartTabSpec>) -> HostFile {
    HostFile {
        version: 1,
        charts: copies
            .into_iter()
            .map(|s| HostSpec {
                host: s.host.clone(),
                tab: s.tab.clone(),
                spec: s.clone(),
            })
            .collect(),
    }
}

/// Encode copied sets before staging, without introducing an empty companion file.
pub(super) fn commit_files(
    list: &[ChartTabSpec],
    desktop: bool,
) -> serde_json::Result<(Option<String>, Option<String>)> {
    let (first, copies): (Vec<_>, Vec<_>) = list.iter().partition(|s| s.host == FIRST_HOST);
    Ok((
        (desktop || !first.is_empty())
            .then(|| serde_json::to_string_pretty(&first))
            .transpose()?,
        (desktop || !copies.is_empty())
            .then(|| serde_json::to_string_pretty(&host_file(copies)))
            .transpose()?,
    ))
}

/// Validate staged chart bytes before replacing either live chart store on restart.
pub(super) fn valid_commit_file(text: &str, copies: bool) -> bool {
    use moon_core::config::presets::ids::{BlockKind, is_copy, kind_of};
    if copies {
        serde_json::from_str::<HostFile>(text).is_ok_and(|f| {
            f.version == 1
                && f.charts
                    .iter()
                    .all(|c| is_copy(&c.host) && kind_of(&c.host) == Some(BlockKind::Chart))
        })
    } else {
        serde_json::from_str::<Vec<ChartTabSpec>>(text).is_ok()
    }
}

/// Autosave retries only failed writes to writable files. Migration requires both files.
pub(super) fn save_writable(list: &[ChartTabSpec]) -> bool {
    let (first, copies): (Vec<_>, Vec<_>) = list.iter().partition(|s| s.host == FIRST_HOST);
    let primary = moon_core::config::is_sealed(&paths::charts_path())
        || save_tabs(&paths::charts_path(), "charts.json", &first);
    let path = paths::chart_hosts_path();
    if moon_core::config::is_sealed(&path)
        || (copies.is_empty() && matches!(path.try_exists(), Ok(false)))
    {
        return primary;
    }
    let file = host_file(copies);
    save_tabs(&path, "chart_hosts.json", &file) && primary
}

#[cfg(test)]
mod tests;
