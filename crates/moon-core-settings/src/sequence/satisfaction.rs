//! Masked edit satisfaction and echo rejection comparisons.

use super::{QueuedOp, SharedConfig, core_config_from_proto, fav_markets_has};

/// Whether the core's snapshot already carries everything this write would set IN THE AREAS IT
/// NAMES.
///
/// Restricted to the areas the entry names, like the confirmation that shares its comparison: the
/// rest of its projection is the surface's own copy, frozen when it seeded, and a field that
/// drifted there says nothing about whether THIS edit still has work to do. Comparing it made an OK
/// that changed nothing send the whole snapshot whenever anything else on the core had moved since.
///
/// The marked-market half asks the same question of the LIST — by membership, for the reason
/// [`super::fav_met`] states — so a star pressed onto a state the core already holds sends nothing.
pub(super) fn edit_satisfied(config: &SharedConfig, op: &QueuedOp) -> bool {
    let actual = core_config_from_proto(config);
    match op {
        QueuedOp::Config { config, touched } => touched.agrees_within(config.as_ref(), &actual),
        QueuedOp::Fav { market, on } => fav_markets_has(&actual.fav_markets, market) == *on,
    }
}
