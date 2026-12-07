//! Round fitted thresholds without excluding observed values.

/// Smart rounding for a suggested bound: three significant digits based on magnitude,
/// OUTWARD (`up=false` rounds a lower bound down; `up=true` rounds an upper bound up), so
/// the rounded range does not exclude any selected trades.
pub fn round_bound(v: f64, up: bool) -> f64 {
    if v == 0.0 || !v.is_finite() {
        return v;
    }
    let mag = v.abs().log10().floor() as i32;
    // A grid index `r` maps back as `r / 10^k` (or `r * 10^k`) with an EXACT power of ten, which
    // lands on the double nearest the decimal; `r * 0.001` drifts a ULP and can cross `v` itself.
    let pow = 10f64.powi((mag - 2).abs());
    // Below ~1e-306 the power overflows; the raw value is the only bound that cannot cross itself.
    if !pow.is_finite() {
        return v;
    }
    let at = |r: f64| if mag < 2 { r / pow } else { r * pow };
    let q = if mag < 2 { v * pow } else { v / pow };
    if at(q.round()) == v {
        return v;
    }
    let mut r = if up { q.ceil() } else { q.floor() };
    // `q` carries its own rounding error, so its ceil/floor can still land one step inside `v`.
    if up && at(r) < v {
        r += 1.0;
    } else if !up && at(r) > v {
        r -= 1.0;
    }
    at(r)
}

/// Round `(from, to)` outward to three significant digits, but keep the RAW pair when doing so
/// would push both bounds past the observed range `[lo, hi]` and turn the pair into a no-op
/// filter. Shared by single-field and joint threshold suggestions.
#[doc(hidden)]
pub fn round_pair_outward(from: f64, to: f64, lo: f64, hi: f64) -> (f64, f64) {
    let (rf, rt) = (round_bound(from, false), round_bound(to, true));
    if rf > lo || rt < hi {
        (rf, rt)
    } else {
        (from, to)
    }
}

#[cfg(test)]
mod tests;
