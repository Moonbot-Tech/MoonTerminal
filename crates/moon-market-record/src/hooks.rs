//! Optional host callbacks for recorder diagnostics and resource observations.

use std::sync::OnceLock;

/// Host services a recorder can use when it runs inside an application.
#[derive(Clone, Copy, Default)]
pub struct Hooks {
    /// Current memory diagnostic, if the host offers one.
    pub memory_now: Option<fn() -> String>,
    /// Latest total CPU sample, if the host publishes it.
    pub system_cpu_pct: Option<fn() -> f32>,
    /// Whether tape diagnostics are enabled. Absent switches are off.
    pub tape_diagnostics: Option<fn() -> bool>,
    /// Append a timestamped diagnostic line using the host's log location.
    pub stamped_line: Option<fn(&str, &str)>,
}

static HOOKS: OnceLock<Hooks> = OnceLock::new();

/// Publish the first set of host callbacks for the process.
pub fn install(hooks: Hooks) -> bool {
    HOOKS.set(hooks).is_ok()
}

/// Return the available callbacks without installing a default over a future host.
pub fn current() -> Hooks {
    HOOKS.get().copied().unwrap_or_default()
}
