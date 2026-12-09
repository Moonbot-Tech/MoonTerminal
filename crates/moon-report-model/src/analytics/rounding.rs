//! Shared finite rounding for report metrics and formatting.

/// Round to `decimals`, returning `None` when the input or rounded result is non-finite.
///
/// `v * scale` overflows to infinity for magnitudes above `f64::MAX / scale`, so a finite input
/// can leave the rounding non-finite. Any zero result is canonicalized to positive `0.0`, ensuring
/// that formatting cannot expose a negative zero after a small negative value rounds to zero.
pub fn round_to(v: f64, decimals: usize) -> Option<f64> {
    if !v.is_finite() {
        return None;
    }
    let scale = 10f64.powi(decimals as i32);
    let rounded = (v * scale).round() / scale;
    if !rounded.is_finite() {
        return None;
    }
    // Canonical zero: any small negative rounds to -0.0, which `format!` prints WITH a minus —
    // the exact misreading this module exists to remove.
    Some(if rounded == 0.0 { 0.0 } else { rounded })
}
