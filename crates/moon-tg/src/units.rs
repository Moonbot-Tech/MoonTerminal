//! Sizes in the user's language: the terminal's Storage tab and the station's status share them.

use crate::t;

const KIB: f64 = 1024.0;

/// Bytes in kilobytes (whole), megabytes (one decimal) or gigabytes (two decimals), each rounded
/// to the nearest; binary units, as the operating system counts them.
///
/// A figure that rounds up to 1024 of its unit prints as one of the next unit (`1.0 MB`, never
/// `1024 KB`), as the number shortener in `moon_core::util::fmt` carries `999.6 k` to `1 m`.
pub fn size_text(bytes: u64) -> String {
    let b = bytes as f64;
    if reads_in_gigabytes(bytes) {
        t!(
            "common.size_gb",
            value = format!("{:.2}", b / KIB / KIB / KIB)
        )
        .to_string()
    } else if b >= KIB * KIB || rounds_to_1024(b / KIB, 0) {
        t!("common.size_mb", value = format!("{:.1}", b / KIB / KIB)).to_string()
    } else {
        t!("common.size_kb", value = format!("{:.0}", b / KIB)).to_string()
    }
}

/// Whether [`size_text`] states `bytes` in gigabytes: one GiB or more, or a megabyte figure that
/// rounds up to 1024. Shared with the chat status, which prints gigabytes at its own precision.
pub(crate) fn reads_in_gigabytes(bytes: u64) -> bool {
    let b = bytes as f64;
    b >= KIB * KIB * KIB || rounds_to_1024(b / KIB / KIB, 1)
}

/// Whether `value` printed with `decimals` places reads 1024 or more.
fn rounds_to_1024(value: f64, decimals: usize) -> bool {
    format!("{value:.decimals$}")
        .parse::<f64>()
        .is_ok_and(|v| v >= KIB)
}

#[cfg(test)]
mod tests;
