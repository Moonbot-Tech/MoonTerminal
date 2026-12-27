//! Which script to run and every knob it accepts.
//!
//! The trading script requires its complete target on the command line. Performance
//! settings can come from the environment and fall back to defaults.

use std::time::Duration;

const DEFAULT_MARKET: &str = "BTCUSDT";
const DEFAULT_MOUSE_HZ: f64 = 5000.0;
const DEFAULT_STORM: Duration = Duration::from_millis(5000);
const STATIC_TEXT_LABELS: usize = 10_000;
/// Default length of the arrival-flash window. The same 5000 ms the idle floor measures over, so
/// the two phases are compared over equal windows and one cannot be quieter merely for being
/// shorter.
const DEFAULT_FLASH: Duration = Duration::from_millis(5000);

/// The scenario a run executes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Script {
    ChartSmoke,
    OrderCancelLag { core: u64, uid: u64 },
}

/// Everything a run needs beyond the live app: which market, how hard to storm, and the opt-in
/// order-path parameters.
#[derive(Clone, Debug)]
pub(crate) struct Config {
    pub(super) script: Script,
    pub(super) market: String,
    pub(super) storm: Duration,
    pub(super) mouse_hz: f64,
    pub(super) text_labels: usize,
    /// How long the arrival-flash stage keeps every live chart flashing.
    pub(super) flash: Duration,
    pub(super) order_cancel_max_display_lag_ms: f64,
}

/// Whether this process was launched to run a script rather than to be used.
///
/// A cheaper question than [`Config::from_args`] answers, asked by surfaces that must stay OFF the
/// network during a measured run: a table that opened a socket under FireTest would break the
/// no-network invariant the run asserts and add its own traffic to what is being measured. Read
/// once, because the command line cannot change afterwards.
pub(crate) fn scripted() -> bool {
    static SCRIPTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SCRIPTED.get_or_init(|| std::env::args().any(|arg| arg == "--debug-script"))
}

impl Config {
    /// Parse `--debug-script <name>` out of the process arguments and read the environment knobs.
    ///
    /// Returns `Ok(None)` for a normal app launch with no `--debug-script`, and an error only for
    /// a malformed or unknown script name.
    pub(crate) fn from_args<I>(args: I) -> anyhow::Result<Option<Self>>
    where
        I: IntoIterator<Item = String>,
    {
        let mut args = args.into_iter();
        let mut script = None;
        let mut test_market = None;
        while let Some(arg) = args.next() {
            if arg != "--debug-script" {
                continue;
            }
            anyhow::ensure!(script.is_none(), "only one --debug-script may be selected");
            let Some(value) = args.next() else {
                anyhow::bail!("--debug-script requires a script name");
            };
            script = Some(match value.as_str() {
                "chart-smoke" => Script::ChartSmoke,
                "order-cancel-lag" => {
                    let Some(core) = args
                        .next()
                        .and_then(|v| v.parse().ok())
                        .filter(|id| *id != 0)
                    else {
                        anyhow::bail!(
                            "order-cancel-lag requires a test core ID, market and test BUY UID"
                        );
                    };
                    test_market = Some(
                        args.next()
                            .filter(|market| !market.trim().is_empty() && !market.starts_with('-'))
                            .ok_or_else(|| anyhow::anyhow!("missing test market"))?,
                    );
                    let Some(uid) = args
                        .next()
                        .and_then(|v| v.parse().ok())
                        .filter(|id| *id != 0)
                    else {
                        anyhow::bail!("missing or invalid test BUY UID");
                    };
                    Script::OrderCancelLag { core, uid }
                }
                other => anyhow::bail!("unknown --debug-script {other:?}"),
            });
        }

        let Some(script) = script else {
            return Ok(None);
        };
        let market = test_market
            .or_else(|| std::env::var("MOON_FIRETEST_MARKET").ok())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                moon_core::fixture::active()
                    .map_or(DEFAULT_MARKET, |fixture| fixture.market())
                    .to_string()
            });
        let mouse_hz = std::env::var("MOON_FIRETEST_MOUSE_HZ")
            .ok()
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v >= 100.0)
            .unwrap_or(DEFAULT_MOUSE_HZ);
        let storm = std::env::var("MOON_FIRETEST_STORM_MS")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .map(Duration::from_millis)
            .filter(|v| *v >= Duration::from_millis(1000))
            .unwrap_or(DEFAULT_STORM);
        let flash = std::env::var("MOON_FIRETEST_FLASH_MS")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .map(Duration::from_millis)
            .filter(|v| *v >= Duration::from_millis(1000))
            .unwrap_or(DEFAULT_FLASH);
        let text_labels = std::env::var("MOON_FIRETEST_TEXT_LABELS")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(STATIC_TEXT_LABELS);
        let order_cancel_max_display_lag_ms =
            std::env::var("MOON_FIRETEST_ORDER_CANCEL_MAX_DISPLAY_MS")
                .ok()
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(750.0);
        Ok(Some(Self {
            script,
            market,
            storm,
            mouse_hz,
            text_labels,
            flash,
            order_cancel_max_display_lag_ms,
        }))
    }

    /// Whether this run is the narrow order-only script rather than the full perf run.
    pub(super) fn is_order_cancel_script(&self) -> bool {
        matches!(self.script, Script::OrderCancelLag { .. })
    }
}
