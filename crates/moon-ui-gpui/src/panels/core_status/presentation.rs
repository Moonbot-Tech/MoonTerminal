//! Shared connection and metric presentation rules for both Core Status modes.

use moon_core::feed::{ConnStatus, CoreUpdateStage, Diagnosis, UpdateTarget};
use moon_core::session::core_update::{
    AddressedUpdate, CoreUpdateOutcome, CoreUpdatePhase, UnverifiedReason, UpdateFailure,
};
use moon_ui::MoonPalette;
use rust_i18n::t;

pub(super) use crate::display_text::plural_key;

use super::model::{ApiKeyState, GroupVersion};
use crate::backend::core_warn::LatencySeverity;
use crate::conn_diag::fault_short;

/// Visual metadata shared by Flat and By IP connection rows.
pub(super) struct ConnectionPresentation {
    /// Localized lifecycle label, including stage or failure details.
    pub(super) label: String,
}

/// Resolve one connection state into its shared lifecycle label.
///
/// The verdict, when there is one, REPLACES the raw payload the two in-progress states used to
/// interpolate. Those payloads are built in `moon-core`, which cannot localize: `Stage` carried an
/// English phrase such as "connected, init..." and `Failed` carried MoonProto's own error text, and
/// both reached the screen untranslated. The verdict is the same fact, classified and worded here.
///
/// Args:
///     status: Latest core connection state.
///     diag: The verdict for this core, when `moon_core::feed::diagnose` returned one.
///
/// Returns:
///     A consistent label for either Core Status presentation.
pub(super) fn connection_presentation(
    status: &ConnStatus,
    diag: Option<&Diagnosis>,
) -> ConnectionPresentation {
    let label = match (status, diag) {
        (ConnStatus::Ready, _) => t!("conn.status.ready").to_string(),
        (ConnStatus::Failed(_), Some(d)) => {
            t!("conn.status.failed", err = fault_short(&d.class)).to_string()
        }
        (_, Some(d)) => t!("conn.status.stage", stage = fault_short(&d.class)).to_string(),
        (ConnStatus::Connecting, None) => t!("conn.status.connecting").to_string(),
        // No verdict behind an in-progress or failed state: there is nothing classified to show,
        // so fall back to the coarse phase rather than to the untranslatable payload.
        (ConnStatus::Stage(_), None) => t!("conn.status.connecting").to_string(),
        (ConnStatus::Failed(_), None) => t!("conn.status.failed", err = "-").to_string(),
        (ConnStatus::Disconnected, None) => t!("conn.status.disconnected").to_string(),
    };
    ConnectionPresentation { label }
}

/// Classify one connection state for the Flat status-cell colour.
///
/// `Connecting` and `Stage` are `Warning` rather than `Critical` deliberately: they are
/// recoverable phases a reconnect passes through before `Ready`. Painting them red would turn a
/// transient state into an alarm and teach the reader to ignore the colour. `Failed` and
/// `Disconnected` are the states that require the alarm treatment.
///
/// Args:
///     status: Latest core connection state.
///
/// Returns:
///     `Normal` when ready, `Warning` while connecting, `Critical` once it has failed or dropped.
pub(super) fn status_level(status: &ConnStatus) -> LoadLevel {
    match status {
        ConnStatus::Ready => LoadLevel::Normal,
        ConnStatus::Connecting | ConnStatus::Stage(_) => LoadLevel::Warning,
        ConnStatus::Failed(_) | ConnStatus::Disconnected => LoadLevel::Critical,
    }
}

/// Return the localized connection label for reuse outside the Core Status panel.
///
/// Args:
///     status: Latest core connection state.
///     diag: The verdict for this core, when one was derived.
///
/// Returns:
///     The same lifecycle label rendered by the Core Status status column.
pub(crate) fn connection_status_text(status: &ConnStatus, diag: Option<&Diagnosis>) -> String {
    connection_presentation(status, diag).label
}

/// Format an optional integer percentage.
///
/// Args:
///     value: Integer percentage from MoonProto.
///
/// Returns:
///     Percentage text or an ASCII unavailable marker.
pub(super) fn percent(value: Option<u8>) -> String {
    value
        .map(|value| format!("{value}%"))
        .unwrap_or_else(|| "-".to_string())
}

/// Format optional per-process or machine memory.
///
/// Args:
///     value: Decimal megabytes from MoonProto.
///
/// Returns:
///     Localized memory text or an ASCII unavailable marker.
pub(super) fn memory_u16(value: Option<u16>) -> String {
    value
        .map(|value| format!("{} {}", value, t!("core_status.mb")))
        .unwrap_or_else(|| "-".to_string())
}

/// Format an optional client↔core round-trip time in milliseconds, e.g. `142 ms`.
///
/// Args:
///     value: Round-trip time from `Event::KernelHealth`.
///
/// Returns:
///     Localized latency text or an ASCII unavailable marker.
pub(super) fn ping(value: Option<u32>) -> String {
    value
        .map(|value| format!("{} {}", value, t!("core_status.ms")))
        .unwrap_or_else(|| "-".to_string())
}

/// Format one core's API-key state for its column.
///
/// A bare number: the unit lives in the column heading, so a column of counts reads as a column
/// instead of repeating "дн" on every row. The infinity glyph lives here, not in the dictionaries,
/// because `locales/README.md` keeps glyphs out of translated values.
///
/// Args:
///     state: The key's state as classified for this frame.
///
/// Returns:
///     Column text for the key's remaining lifetime.
pub(super) fn api_expiry_text(state: ApiKeyState) -> String {
    match state {
        ApiKeyState::Unknown => "-".to_string(),
        ApiKeyState::Perpetual => "\u{221e}".to_string(),
        ApiKeyState::Days(days) if days < 0 => t!("core_status.api_expired").to_string(),
        ApiKeyState::Days(days) => days.to_string(),
    }
}

/// Hover text for an API-key cell whose glyph does not explain itself.
///
/// Only [`ApiKeyState::Perpetual`] earns one. Its cell prints `∞`, and that glyph is the single
/// most opaque thing in the table: under a heading that says "days" it could as easily read as
/// "unknown", "not measured" or "very many" as the thing it means. Every other state prints a
/// number, a dash or a word that already says what it is, and a hover repeating the visible text
/// is noise on every row.
///
/// Args:
///     state: The key's state as classified for this frame.
///
/// Returns:
///     The phrase behind the infinity glyph, or `None` for a cell that needs no explaining.
pub(super) fn api_expiry_tooltip(state: ApiKeyState) -> Option<String> {
    match state {
        ApiKeyState::Perpetual => Some(t!("core_status.api_perpetual").to_string()),
        ApiKeyState::Unknown | ApiKeyState::Days(_) => None,
    }
}

/// Format one core's remaining API request quota for its column.
///
/// A bare number for the same reason as [`api_expiry_text`]: the unit belongs to the heading. `-`
/// covers both a core whose exchange publishes no quota at all and a HyperLiquid core that has not
/// answered yet — the protocol does not separate those, so neither may this.
///
/// Args:
///     quota: Remaining requests, when the core published a number.
///
/// Returns:
///     Column text for the remaining quota.
pub(super) fn api_quota_text(quota: Option<u64>) -> String {
    match quota {
        Some(left) => left.to_string(),
        None => "-".to_string(),
    }
}

/// Colour for the API-quota cell.
///
/// Args:
///     quota: Remaining requests, when the core published a number.
///     warn: Whether the engine currently warns about this quota.
///
/// Returns:
///     Yellow while the engine warns, else no colour — and always `Normal` when there is no number,
///     so a stale flag on a core that stopped publishing cannot paint an absence as a problem.
pub(super) fn api_quota_level(quota: Option<u64>, warn: bool) -> LoadLevel {
    if quota.is_some() && warn {
        LoadLevel::Warning
    } else {
        LoadLevel::Normal
    }
}

/// The dotted build number and the letter that sits beside it, already split.
///
/// The column paints [`Self::number`] in one slot and [`Self::tag`] in the next, so a letter
/// cannot shove the digits sideways. Hovers still name the joined string through [`version_text`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BuildParts {
    /// Dotted number, the group's ellipsis, or the panel's ASCII unavailable marker.
    pub(super) number: String,
    /// Trimmed letter. Absent for a missing number, a release, an older core, and a blank letter.
    pub(super) tag: Option<String>,
}

/// Number and letter joined the way a build caption prints them.
///
/// An empty tag is omitted. [`build_parts`] already drops a blank letter, and the three
/// captions that used to format this themselves (the version bar, the server card, and the
/// Updates newest label) share this one function so a letter cannot appear in one and not
/// the others.
///
/// Args:
///     parts: Split build. The unknown bucket's number is the dash.
///
/// Returns:
///     `7.71`, or `7.71 R3` when a letter is present.
pub(super) fn build_label(parts: &BuildParts) -> String {
    match &parts.tag {
        Some(tag) if !tag.is_empty() => format!("{} {tag}", parts.number),
        _ => parts.number.clone(),
    }
}

/// Split one core's reported build into the number slot and the optional letter tag.
///
/// The dotted number comes from [`moon_core::util::fmt::core_build`]. The letter is the same
/// trim [`moon_core::util::fmt::core_build_named`] applies before it joins the two for a hover:
/// `None`, `Some("")` and a whitespace-only letter are all "no tag", and a missing number stays
/// the dash with the letter dropped. This does not re-derive the dotted form.
///
/// Args:
///     version: The build this core reported, when it reported one.
///     suffix: The letter reported with that build.
///
/// Returns:
///     The number text and, when the core reported a real letter, that letter.
pub(super) fn build_parts(version: Option<u32>, suffix: Option<&str>) -> BuildParts {
    let Some(version) = version else {
        return BuildParts {
            number: "-".to_string(),
            tag: None,
        };
    };
    let trimmed = suffix.unwrap_or("").trim();
    BuildParts {
        number: moon_core::util::fmt::core_build(version),
        tag: (!trimmed.is_empty()).then(|| trimmed.to_string()),
    }
}

/// Grouping identity for one reported build: the number and the trimmed letter tag.
///
/// Args:
///     version: Reported build number.
///     suffix: Letter reported with that build.
///
/// Returns:
///     The number and the tag [`build_parts`] would paint beside it. A blank suffix and a
///     missing suffix both yield `None`.
pub(super) fn build_key(version: u32, suffix: Option<&str>) -> (u32, Option<String>) {
    (version, build_parts(Some(version), suffix).tag)
}

/// Split a server row's rolled-up build the same way [`build_parts`] splits one core.
///
/// `Mixed` is an ellipsis rather than a number or a dash: it carries exactly one instruction to the
/// user — expand the group — and neither a number nor a blank would. The glyph lives here rather
/// than in the dictionaries, per `locales/README.md`, the same reason `∞` lives in
/// [`api_expiry_text`]. A mixed or absent group has no letter to agree on, so it gets no tag.
///
/// Args:
///     version: The group's agreement state.
///
/// Returns:
///     The agreed number plus its letter when every core agreed on one, otherwise the ellipsis
///     or the unavailable marker and no tag.
pub(super) fn group_build_parts(version: &GroupVersion) -> BuildParts {
    match version {
        GroupVersion::Uniform { number, suffix } => build_parts(Some(*number), suffix.as_deref()),
        GroupVersion::Mixed => BuildParts {
            number: "\u{2026}".to_string(),
            tag: None,
        },
        GroupVersion::Absent => BuildParts {
            number: "-".to_string(),
            tag: None,
        },
    }
}

/// Format one core's reported MoonBot build as the single string a hover names.
///
/// No noun — that lives in the column heading, exactly as [`api_expiry_text`] drops its unit;
/// the fault tooltip spells out "MoonBot %{server}" because that one is
/// a sentence and a column is not. The column itself does not paint this string: it paints
/// [`build_parts`], so the digits stay put and the letter is a tag.
///
/// The number ITSELF is dotted, through [`moon_core::util::fmt::core_build_named`]: the wire
/// payload is a flat `u32`, but the product names its builds `7.69` and `7.70`, so printing the
/// raw `769` makes the reader convert. That convention is the formatter's to state and is
/// documented there — do not re-derive it here. The terminal's own `vX.Y.Z` release version is
/// real SemVer and a different fact entirely.
///
/// Args:
///     version: The build this core reported, when it reported one.
///     suffix: The letter reported with that build. `None` and an empty letter both print the
///         bare number; a non-empty letter is appended. A missing number stays the dash, and
///         the letter is ignored.
///
/// Returns:
///     Dotted build text, with a letter when one was reported, or the panel's ASCII
///     unavailable marker.
pub(super) fn version_text(version: Option<u32>, suffix: Option<&str>) -> String {
    version
        .map(|version| moon_core::util::fmt::core_build_named(version, suffix))
        .unwrap_or_else(|| "-".to_string())
}

/// Colour for an API-key cell.
///
/// The WARNING decision is the engine's — it owns the user's day threshold — so this reads that
/// decision instead of re-deriving one from its own day literals. A second set of steps here would
/// let the number stay grey under a lit warning triangle the moment the threshold is not the
/// default, the exact disagreement `lat_level` exists to prevent for the ping axes.
///
/// The panel-side `notice` band IS a second set of day steps, and that is legitimate rather than a
/// repeat of the same mistake: `warn` is tested BEFORE `notice` and returns `Warning`
/// unconditionally, so the banned failure mode (`warn` true but the colour stays grey) is
/// unreachable no matter what the two horizons are — the notice branch is never even reached while
/// `warn` holds. That is a stronger guarantee than widening the notice horizon to match the
/// configured one would have bought, and it needs neither the configured horizon nor a
/// shared-surface widening to hold.
///
/// Args:
///     state: The key's state as classified for this frame.
///     warn: Whether the engine currently warns about this key.
///     notice: Whether the key is inside the purely visual notice horizon.
///
/// Returns:
///     Red once the key is past its date, yellow while the engine warns, blue inside the notice
///     horizon, else no colour. Always `Normal` when there is no day count to speak of — an unknown
///     fact must never render as a problem, whatever either flag claims.
pub(super) fn api_expiry_level(state: ApiKeyState, warn: bool, notice: bool) -> LoadLevel {
    if state.is_expired() {
        return LoadLevel::Critical;
    }
    if state.days().is_none() {
        return LoadLevel::Normal;
    }
    if warn {
        LoadLevel::Warning
    } else if notice {
        LoadLevel::Notice
    } else {
        LoadLevel::Normal
    }
}

/// Map the engine's latency severity (already computed against the core's baseline and the axis
/// thresholds) to the shared load level for colouring. The engine is the single source of truth, so
/// the row colour and the ping/exch warning always agree — a core whose high ping IS its normal (the
/// 20/60/200 ms case) stays `Normal`.
pub(super) fn lat_level(sev: LatencySeverity) -> LoadLevel {
    match sev {
        LatencySeverity::Normal => LoadLevel::Normal,
        LatencySeverity::Warning => LoadLevel::Warning,
        LatencySeverity::Critical => LoadLevel::Critical,
    }
}

/// Colour level for the core-ping cell.
///
/// The engine severity stays the source of the colour, and a sustained ping warning lifts it to
/// at least [`LoadLevel::Warning`] so the cell cannot stay quiet while `ping_warn` is set. A
/// critical severity is never lowered.
///
/// Args:
///     warn: Whether this core has a sustained above-baseline client-to-core ping.
///     sev: The engine's latency severity for that same ping.
///
/// Returns:
///     The load level the ping cell is drawn in.
pub(super) fn ping_cell_level(warn: bool, sev: LatencySeverity) -> LoadLevel {
    let level = lat_level(sev);
    if warn {
        level.max(LoadLevel::Warning)
    } else {
        level
    }
}

/// Format machine CPU load with the machine's logical-core count, e.g. `34% (16 core)`.
///
/// Args:
///     system_cpu: Whole-machine CPU percentage.
///     cores: Logical CPU count of the machine, appended in parentheses when known.
///
/// Returns:
///     Localized CPU line; the core count is dropped when it has not arrived yet.
pub(super) fn cpu_load(system_cpu: Option<u8>, cores: Option<u8>) -> String {
    match cores {
        Some(cores) => t!(
            "core_status.cpu_load",
            value = percent(system_cpu),
            n = cores
        )
        .to_string(),
        None => percent(system_cpu),
    }
}

/// Format free-memory percent and the machine's TOTAL RAM in gigabytes, e.g. `12% free (2 GB)`.
///
/// MoonProto never reports total RAM, so it is reconstructed as `process RAM sum + free physical`
/// and rounded UP to the next whole gigabyte, because real RAM is always a whole number of
/// gigabytes. The parenthetical is that reconstructed total; the percentage is free of it.
///
/// Args:
///     process_mem_mb: Sum of per-process resident memory on the machine, decimal MB.
///     free_mb: Free physical memory on the machine, decimal MB.
///
/// Returns:
///     Localized "free% (total GB)" line, or an ASCII marker until free memory has arrived.
pub(super) fn memory_free(process_mem_mb: Option<u64>, free_mb: Option<u16>) -> String {
    let Some(free_mb) = free_mb else {
        return "-".to_string();
    };
    let free_mb = u64::from(free_mb);
    let total_mb = process_mem_mb.unwrap_or(0) + free_mb;
    let total_gb = total_mb.div_ceil(1024).max(1);
    let pct = (free_mb as f64 / (total_gb as f64 * 1024.0) * 100.0).round() as u64;
    t!("core_status.mem_free", pct = pct, gb = total_gb).to_string()
}

/// CPU percentage from which a cell stops reading as normal.
///
/// These four constants are the panel's absolute DISPLAY thresholds. They are deliberately not
/// settings (nothing here is user-tunable) and deliberately not the engine's episode thresholds
/// (`backend::core_warn`): the engine decides when to OPEN A WARNING — a sustained, trend-based
/// judgement that plays a sound and writes an episode — while these decide when a NUMBER stops
/// looking like its 55 neighbours. A fleet's cores idle at 0-5 %, so 10 % is the outlier an
/// operator is scanning for, and a display threshold set at the engine's 70 % would mark nothing
/// on a healthy fleet and leave the table exactly as flat as it was.
///
/// The consequence is intended: a cell can be yellow with no warning triangle beside it. That
/// state already existed for the 70-89 % band and `server_view::metric_cell` documents the two
/// signals as distinct — colour says where this number is now, the triangle says the engine has an
/// open episode.
const CPU_WARN_PCT: u8 = 10;

/// CPU percentage from which a cell reads as an alarm. See [`CPU_WARN_PCT`].
const CPU_ALARM_PCT: u8 = 25;

/// Operational load state of a core along one axis (CPU load or free memory).
///
/// Ordered `Normal < Notice < Warning < Critical`, so severities combine with `max`. Exposed for
/// reuse: today it colors the metric numbers and drives the warnings sort; later it can drive core
/// badges and a tab indicator without recomputing the thresholds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum LoadLevel {
    /// Comfortable headroom.
    Normal,
    /// Purely visual "look at this" mark: colour only, no episode, no sound.
    Notice,
    /// Getting tight.
    Warning,
    /// Near exhaustion.
    Critical,
}

/// Classify CPU load, where a higher percentage is worse.
///
/// Args:
///     percent: CPU percentage, process or whole-machine.
///
/// Returns:
///     `Warning` from [`CPU_WARN_PCT`], `Critical` from [`CPU_ALARM_PCT`], else `Normal`
///     (including unknown — an absent reading is never a problem claim).
pub(super) fn cpu_level(percent: Option<u8>) -> LoadLevel {
    match percent {
        Some(percent) if percent >= CPU_ALARM_PCT => LoadLevel::Critical,
        Some(percent) if percent >= CPU_WARN_PCT => LoadLevel::Warning,
        _ => LoadLevel::Normal,
    }
}

/// Free physical memory, in MB, below which a cell stops reading as normal. See [`CPU_WARN_PCT`]
/// for why these are display thresholds rather than settings or engine thresholds.
const FREE_MEM_WARN_MB: u16 = 300;

/// Free physical memory, in MB, below which a cell reads as an alarm. See [`FREE_MEM_WARN_MB`].
const FREE_MEM_ALARM_MB: u16 = 150;

/// Classify free memory, where less free memory is worse.
///
/// ABSOLUTE megabytes, not a share of a reconstructed total. The share was the wrong quantity for
/// this decision twice over: it needed [`memory_free`]'s reconstruction (process RAM sum + free
/// physical), which is an ESTIMATE of a number MoonProto never reports, so the colour inherited
/// that estimate's error; and what actually kills a core is running out of megabytes, which a
/// percentage of a bigger machine hides. 300 MB free reads the same on a 4 GB box and a 64 GB one,
/// and on both it is the number that matters.
///
/// [`memory_free`] keeps the reconstruction for its TEXT — "12% free (2 GB)" is still the right
/// thing to READ; it is only the classification that stops depending on it.
///
/// Args:
///     free_mb: Free physical memory on the machine, decimal MB.
///
/// Returns:
///     `Warning` below [`FREE_MEM_WARN_MB`], `Critical` below [`FREE_MEM_ALARM_MB`], else
///     `Normal` — including unknown, because an absent reading is never a problem claim.
pub(super) fn free_mem_level(free_mb: Option<u16>) -> LoadLevel {
    match free_mb {
        Some(free_mb) if free_mb < FREE_MEM_ALARM_MB => LoadLevel::Critical,
        Some(free_mb) if free_mb < FREE_MEM_WARN_MB => LoadLevel::Warning,
        _ => LoadLevel::Normal,
    }
}

/// Text color for a load level: soft text when normal, then yellow, then red.
///
/// Args:
///     level: Classified load state.
///     palette: Active Moon palette.
///
/// Returns:
///     A palette color the metric number is drawn in.
pub(super) fn level_color(level: LoadLevel, palette: MoonPalette) -> u32 {
    match level {
        LoadLevel::Normal => palette.text_soft,
        LoadLevel::Notice => notice_color(palette),
        LoadLevel::Warning => palette.yellow,
        LoadLevel::Critical => palette.red,
    }
}

/// The panel's colour-only "look at this" mark, shared by the API notice band and the
/// behind-the-fleet build. NOT a triangle: a triangle means an engine episode.
///
/// BLUE, deliberately, and NOT amber. Amber already carries one meaning throughout this panel --
/// something is wrong RIGHT NOW -- across five call sites: the dock-tab warning badge (`mod.rs`),
/// the `Degraded` connectivity dot and the dropout triangle (`server_view.rs`), a core still
/// starting (`StartupCell::Progress`), and the sustained-warning triangle in [`metric_cell`]. A
/// notice is the opposite claim: no episode, no sound, nothing broken yet. Painting it amber too
/// would leave those two meanings separated only by the presence of a small glyph, and a user
/// scanning 56 rows reads hue long before icon-presence.
///
/// It also keeps the tiers apart in the LIGHT theme, where amber (`0xB97824`) and yellow
/// (`0xB8860B`) are near-identical ochres -- roughly 9 degrees apart in hue at the same lightness
/// -- so an amber notice beside a yellow alert would have been effectively one colour there. Blue
/// separates cleanly in both themes.
///
/// The resulting ramp reads as one scale: blue = worth knowing, yellow + triangle = the engine is
/// alerting, red = already expired.
pub(super) fn notice_color(p: MoonPalette) -> u32 {
    p.blue
}

/// Amber used by the Flat MoonBot and API cells, and by the same two facts on a server card.
///
/// This is a local choice for those cells. [`notice_color`] and [`version_color`] stay blue
/// everywhere else: amber there still means something is wrong right now.
///
/// Args:
///     p: Active Moon palette.
///
/// Returns:
///     The palette amber.
pub(super) fn card_attention_color(p: MoonPalette) -> u32 {
    p.amber
}

/// Colour for a reported-build cell: [`notice_color`] when this build is behind the fleet's
/// newest, `text_soft` for a build that is current, `text_muted` for absence or disagreement.
///
/// `behind` can only be true where a build was actually reported, so the notice colour can
/// never paint an absence -- but the order here makes that structural rather than merely true
/// today.
///
/// Args:
///     behind: Whether this cell's build is behind the fleet's newest running or prepared build.
///     reported: Whether there is a build to show at all.
///     p: Active Moon palette.
///
/// Returns:
///     The notice colour when behind, soft text when current, muted text for absence or
///     disagreement.
pub(super) fn version_color(behind: bool, reported: bool, p: MoonPalette) -> u32 {
    if behind {
        notice_color(p)
    } else if reported {
        p.text_soft
    } else {
        p.text_muted
    }
}

/// Hover text for a per-core reported build that is behind the fleet's newest basis.
///
/// Args:
///     have: This core's own reported build, when it has one.
///     suffix: The letter reported with `have`. The newest build stays a bare number.
///     newest: The newest running or prepared build across the fleet.
///     prepared: This core's own prepared release, when reported.
///     fleet_prepared: Highest confirmed prepared release anywhere in the fleet.
///
/// Returns:
///     Localized hover text naming this build and the relevant prepared or running release.
pub(super) fn version_behind_tooltip(
    have: Option<u32>,
    suffix: Option<&str>,
    newest: u32,
    prepared: Option<u32>,
    fleet_prepared: Option<u32>,
) -> String {
    let own_prepared = prepared
        .filter(|prepared| *prepared > 0 && have.is_some_and(|running| *prepared > running));
    if let Some(prepared) = own_prepared {
        return t!(
            "core_status.version_prepared",
            prepared = moon_core::util::fmt::core_build(prepared),
            have = version_text(have, suffix)
        )
        .to_string();
    }
    if let Some(prepared) = fleet_prepared
        .filter(|prepared| *prepared > 0 && have.is_some_and(|running| *prepared > running))
    {
        return t!(
            "core_status.version_behind_prepared",
            have = version_text(have, suffix),
            newest = moon_core::util::fmt::core_build(prepared)
        )
        .to_string();
    }
    t!(
        "core_status.version_behind",
        have = version_text(have, suffix),
        newest = moon_core::util::fmt::core_build(newest)
    )
    .to_string()
}

/// Small `Copy` visual for one update-queue state: a glyph and the load level to color it. Its
/// hover is [`update_tooltip`], which carries what a fixed key cannot: an addressed update's
/// stage, the core's own failure text and the build reached.
///
/// The moon-core -> UI localization boundary the module doc describes: `moon-core` hands back a
/// typed [`CoreUpdatePhase`], never a `String`, and this is the one place that
/// turns it into something to paint. The glyph lives here rather than in the dictionaries, per
/// `locales/README.md` -- the same reason `∞` lives in [`api_expiry_text`].
#[derive(Debug, Clone, Copy)]
pub(super) struct UpdateBadge {
    pub(super) glyph: &'static str,
    pub(super) level: LoadLevel,
}

/// Locale key for one failed attempt, by the reason it failed.
fn update_failure_locale_key(failure: &UpdateFailure) -> &'static str {
    match failure {
        UpdateFailure::NotSent => "core_update.phase.failed.not_sent",
        UpdateFailure::NeverDropped => "core_update.phase.failed.never_dropped",
        UpdateFailure::NotReady => "core_update.phase.failed.not_ready",
        UpdateFailure::Timeout => "core_update.phase.failed.timeout",
        UpdateFailure::Gone => "core_update.phase.failed.gone",
        UpdateFailure::Abandoned => "core_update.phase.failed.abandoned",
        UpdateFailure::Rejected => "core_update.phase.failed.rejected",
        UpdateFailure::CoreError(_) => "core_update.phase.failed.core_error",
        UpdateFailure::VersionNotFound { .. } => "core_update.phase.failed.version_not_found_bare",
        UpdateFailure::AlreadyOnRelease { .. } => "core_update.phase.failed.already_on_release",
        UpdateFailure::ReleaseNotPrepared { .. } => "core_update.phase.failed.release_not_prepared",
        UpdateFailure::WrongRelease { .. } => "core_update.phase.failed.wrong_release",
    }
}

/// Locale key for one unverified attempt, by the reason the build could not be confirmed.
///
/// History rows only: no attempt is closed unverified since the update queue stopped respawning
/// the client to read the build.
fn unverified_locale_key(reason: UnverifiedReason) -> &'static str {
    match reason {
        UnverifiedReason::RespawnUnavailable => "core_update.phase.unverified.unavailable",
        UnverifiedReason::RespawnTimedOut => "core_update.phase.unverified.timeout",
    }
}

/// Badge for one core's own update-queue phase.
///
/// Args:
///     phase: This core's tracked phase, or `None` when it has never been enqueued.
///
/// Returns:
///     `None` for a core the queue has never touched; otherwise the badge for its current phase.
pub(super) fn update_badge(phase: Option<&CoreUpdatePhase>) -> Option<UpdateBadge> {
    let phase = phase?;
    match phase {
        CoreUpdatePhase::Queued { held: false, .. } => Some(UpdateBadge {
            glyph: "\u{2026}", // …
            level: LoadLevel::Normal,
        }),
        CoreUpdatePhase::Queued { held: true, .. } => Some(UpdateBadge {
            glyph: "\u{2016}", // ‖
            level: LoadLevel::Warning,
        }),
        CoreUpdatePhase::Sent { .. } => Some(UpdateBadge {
            glyph: "\u{2191}", // ↑
            level: LoadLevel::Notice,
        }),
        CoreUpdatePhase::Waiting { .. } => Some(UpdateBadge {
            glyph: "\u{21bb}", // ↻
            level: LoadLevel::Notice,
        }),
        CoreUpdatePhase::Done(CoreUpdateOutcome::Succeeded { .. }) => Some(UpdateBadge {
            glyph: "\u{2713}", // ✓
            level: LoadLevel::Normal,
        }),
        // NO badge. "The build did not move" is the one outcome that says nothing about the core
        // as it stands now, and this badge sits permanently beside the build number -- so on a
        // fleet where most cores are already current, a campaign would leave a column of `=`
        // marks that carry no instruction and read as clutter.
        //
        // Nothing is lost: the attempt, its target and this exact outcome are a row in the
        // Updates list, which is where a record of what already happened belongs. The marks that
        // survive all still carry an instruction -- in flight, went somewhere, or needs you.
        CoreUpdatePhase::Done(CoreUpdateOutcome::Unchanged { .. }) => None,
        // `?`, not `!`: this is not a failure, only a build the terminal could not confirm. It
        // keeps its badge where `Unchanged` loses one, because "needs you" is exactly what it
        // says: the core came back and the version beside it is unconfirmed.
        CoreUpdatePhase::Done(CoreUpdateOutcome::Unverified(_)) => Some(UpdateBadge {
            glyph: "?",
            level: LoadLevel::Warning,
        }),
        CoreUpdatePhase::Done(CoreUpdateOutcome::Failed(_)) => Some(UpdateBadge {
            glyph: "!",
            level: LoadLevel::Critical,
        }),
    }
}

/// Full localized hover text for one core's own update-queue phase.
///
/// Args:
///     phase: This core's tracked phase.
///     target: Attempt target when retained by the history record; `Done` has no target itself.
///
/// Returns:
///     The phrase naming that phase: an addressed update's stage while it is sent, the build
///     reached on success, and the core's own text when it failed the update.
pub(super) fn update_tooltip(phase: &CoreUpdatePhase, target: Option<&UpdateTarget>) -> String {
    match phase {
        CoreUpdatePhase::Queued { held: false, .. } => t!("core_update.phase.queued").to_string(),
        CoreUpdatePhase::Queued { held: true, .. } => t!("core_update.phase.held").to_string(),
        CoreUpdatePhase::Sent { addressed, .. } => sent_text(addressed.as_ref()),
        CoreUpdatePhase::Waiting { .. } => t!("core_update.phase.waiting").to_string(),
        CoreUpdatePhase::Done(CoreUpdateOutcome::Succeeded { to, to_suffix, .. }) => t!(
            "core_update.phase.updated_to",
            version = version_text(Some(*to), to_suffix.as_deref())
        )
        .to_string(),
        CoreUpdatePhase::Done(CoreUpdateOutcome::Unchanged {
            to_suffix: Some(got),
            ..
        }) if target
            .and_then(UpdateTarget::expected_suffix)
            .is_some_and(|expected| !got.trim().eq_ignore_ascii_case(expected.trim())) =>
        {
            let expected = target
                .and_then(UpdateTarget::expected_suffix)
                .unwrap_or_default()
                .trim();
            let got = if got.trim().is_empty() {
                t!("core_update.target.release").to_string()
            } else {
                got.trim().to_string()
            };
            t!(
                "core_update.phase.other_build",
                got = got,
                expected = expected
            )
            .to_string()
        }
        CoreUpdatePhase::Done(CoreUpdateOutcome::Unchanged { .. }) => {
            t!("core_update.phase.unchanged").to_string()
        }
        CoreUpdatePhase::Done(CoreUpdateOutcome::Unverified(reason)) => {
            t!(unverified_locale_key(*reason)).to_string()
        }
        CoreUpdatePhase::Done(CoreUpdateOutcome::Failed(UpdateFailure::CoreError(text)))
            if !text.trim().is_empty() =>
        {
            t!(
                "core_update.phase.failed.core_error_text",
                error = text.trim()
            )
            .to_string()
        }
        CoreUpdatePhase::Done(CoreUpdateOutcome::Failed(failure)) => failure_text(failure, target),
    }
}

/// Text for one failed attempt; the release-by-number failures name their versions, and a
/// build the MoonBot server lacks names that build.
///
/// Args:
///     failure: Why the attempt failed.
///     target: Attempt target when the caller has it.
///
/// Returns:
///     The localized phrase.
fn failure_text(failure: &UpdateFailure, target: Option<&UpdateTarget>) -> String {
    let build = |v: u32| moon_core::util::fmt::core_build(v);
    match (failure, target) {
        (UpdateFailure::VersionNotFound { name }, _) if !name.trim().is_empty() => t!(
            "core_update.phase.failed.version_not_found",
            name = name.as_str()
        )
        .to_string(),
        (UpdateFailure::AlreadyOnRelease { wanted, running }, _) => t!(
            "core_update.phase.failed.already_on_release",
            running = build(*running),
            wanted = build(*wanted)
        )
        .to_string(),
        (UpdateFailure::ReleaseNotPrepared { wanted, prepared }, _) => {
            let prepared =
                prepared.map_or_else(|| t!("core_update.phase.prepared_none").to_string(), build);
            t!(
                "core_update.phase.failed.release_not_prepared",
                wanted = build(*wanted),
                prepared = prepared
            )
            .to_string()
        }
        (UpdateFailure::WrongRelease { wanted, landed }, _) => t!(
            "core_update.phase.failed.wrong_release",
            landed = build(*landed),
            wanted = build(*wanted)
        )
        .to_string(),
        _ => t!(update_failure_locale_key(failure)).to_string(),
    }
}

/// Text for a sent update: the latest stage an addressed request (MoonBot 7.73 N6+) reported,
/// or plain "sent" for the coordinated command, which reports none.
///
/// A ready package is shown only until the core moves on to preparing: the stage is the core's
/// current state, the ready package one answer that came before it.
///
/// Args:
///     addressed: What the core reported for the request; `None` for the coordinated command.
///
/// Returns:
///     The localized phrase.
pub(super) fn sent_text(addressed: Option<&AddressedUpdate>) -> String {
    let Some(addressed) = addressed else {
        return t!("core_update.phase.sent").to_string();
    };
    let key = match addressed.stage {
        Some(CoreUpdateStage::Preparing) => "core_update.stage.preparing",
        Some(CoreUpdateStage::Closing) => "core_update.stage.closing",
        _ if addressed.package_ready => "core_update.stage.package_ready",
        Some(CoreUpdateStage::Downloading) => "core_update.stage.downloading",
        // `Failed` closes the attempt before it is ever recorded here.
        Some(CoreUpdateStage::Failed) | None => "core_update.stage.requested",
    };
    t!(key).to_string()
}

#[cfg(test)]
mod tests;
