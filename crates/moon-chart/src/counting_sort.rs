//! Stable counting sort for trades grouped by price tick or screen coordinate.

/// Scatter indices into `0..buckets` in input order within each bucket.
///
/// The caller bounds the key range and supplies at most `u32::MAX` indices. Both buffers
/// are reused and `ends` retains each bucket's exclusive end for sorting ties independently.
pub(crate) fn scatter(
    input: impl ExactSizeIterator<Item = u32> + Clone,
    output: &mut Vec<u32>,
    ends: &mut Vec<u32>,
    buckets: usize,
    key: impl Fn(u32) -> usize,
) {
    ends.clear();
    ends.resize(buckets, 0);
    for k in input.clone() {
        ends[key(k)] += 1;
    }
    let mut sum = 0u32;
    for slot in &mut *ends {
        let n = *slot;
        *slot = sum;
        sum += n;
    }
    output.clear();
    output.resize(input.len(), 0);
    for k in input {
        let at = &mut ends[key(k)];
        output[*at as usize] = k;
        *at += 1;
    }
}
