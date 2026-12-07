//! Stable diagnostic targets used by the model and its callers.

/// Explicit `target:` of the tuner Entry/Exit axis' lines — its load and its per-deal tape
/// fetch — raised to `info` by the application's default log filter. A stable target keeps these
/// lines visible when their source module moves.
pub const TICKS_AXIS_TARGET: &str = "moonterminal::analytics::tuner::ticks";
