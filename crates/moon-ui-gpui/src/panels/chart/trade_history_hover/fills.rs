//! Chronological fill selection for the single-trade card.

/// An observed close or a run of omitted closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Row {
    Fill(usize),
    More(usize),
}

/// Keep both endpoints and every member of the hovered arrow, even beyond the detail cap.
/// Spend spare places on the earliest closes and count each hidden interval independently.
pub(super) fn visible_rows(n: usize, hot: &[u32], cap: usize) -> Vec<Row> {
    if n <= cap {
        return (0..n).map(Row::Fill).collect();
    }
    let mut kept = vec![0, n - 1];
    kept.extend(hot.iter().map(|&i| i as usize).filter(|&i| i < n));
    kept.sort_unstable();
    kept.dedup();
    let mut rows = Vec::new();
    let mut spare = cap.saturating_sub(kept.len());
    let mut next = 0;
    for i in kept {
        while next < i && spare > 0 {
            rows.push(Row::Fill(next));
            next += 1;
            spare -= 1;
        }
        if i > next {
            rows.push(Row::More(i - next));
        }
        rows.push(Row::Fill(i));
        next = i + 1;
    }
    rows
}

#[cfg(test)]
mod tests;
