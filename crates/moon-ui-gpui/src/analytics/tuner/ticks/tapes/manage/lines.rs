//! The rows of the table of the sets: what each says, under which other one it stands, and their
//! order.

use std::cmp::Ordering;
use std::collections::HashMap;

use super::super::sets::Chosen;

/// One set as the table tells it. What is `None` is not known, or is nothing to such a set.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Line {
    pub(super) of: Chosen,
    pub(super) name: String,
    /// Whether it is a condition, which holds nothing.
    pub(super) is_rule: bool,
    /// The collection it was cut out of.
    pub(super) from: Option<i64>,
    pub(super) coins: Option<usize>,
    pub(super) stretches: Option<usize>,
    pub(super) held_ms: Option<i64>,
    pub(super) bytes: Option<i64>,
    pub(super) freed: Option<i64>,
    /// Of how many of its tapes in the period every candle is there, of how many it is known.
    pub(super) fives: Option<(usize, usize)>,
    /// How deep it stands under the one it was cut out of.
    pub(super) level: usize,
}

/// The columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Col {
    Name,
    Coins,
    Stretches,
    Held,
    Bytes,
    Freed,
    Fives,
}

impl Col {
    pub(super) const ALL: [Self; 7] = [
        Self::Name,
        Self::Coins,
        Self::Stretches,
        Self::Held,
        Self::Bytes,
        Self::Freed,
        Self::Fives,
    ];

    /// What is left of them where there is no room.
    pub(super) const FEW: [Self; 3] = [Self::Name, Self::Bytes, Self::Freed];

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Coins => "coins",
            Self::Stretches => "stretches",
            Self::Held => "held",
            Self::Bytes => "bytes",
            Self::Freed => "freed",
            Self::Fives => "fives",
        }
    }

    pub(super) fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|col| col.key() == key)
    }
}

/// One before the other by a column; a set that has nothing to say there comes last either way.
fn compare(a: &Line, b: &Line, (col, ascending): (Col, bool)) -> Ordering {
    let by_name = || a.name.to_lowercase().cmp(&b.name.to_lowercase());
    let turned = |order: Ordering| if ascending { order } else { order.reverse() };
    let number = |line: &Line| -> Option<f64> {
        match col {
            Col::Name => None,
            Col::Coins => line.coins.map(|n| n as f64),
            Col::Stretches => line.stretches.map(|n| n as f64),
            Col::Held => line.held_ms.map(|ms| ms as f64),
            Col::Bytes => line.bytes.map(|bytes| bytes as f64),
            Col::Freed => line.freed.map(|bytes| bytes as f64),
            Col::Fives => line.fives.map(|(n, of)| n as f64 / of.max(1) as f64),
        }
    };
    if col == Col::Name {
        return turned(by_name());
    }
    match (number(a), number(b)) {
        (Some(a), Some(b)) => turned(a.total_cmp(&b)),
        (a, b) => b.is_some().cmp(&a.is_some()),
    }
    .then_with(by_name)
}

/// The lines in their order: "All" and "All+" first, then the sets as sorted, each one that was cut
/// out of another right under it. A search keeps the sets whose name has it and nothing else; one whose
/// source it leaves out stands by itself.
pub(super) fn laid(lines: Vec<Line>, sort: (Col, bool), search: &str) -> Vec<Line> {
    let search = search.trim().to_lowercase();
    let is_set = |line: &Line| matches!(line.of, Chosen::Set(_));
    let (mut sets, mut out): (Vec<Line>, Vec<Line>) = lines.into_iter().partition(is_set);
    if !search.is_empty() {
        out.clear();
        sets.retain(|line| line.name.to_lowercase().contains(&search));
    }
    sets.sort_by(|a, b| compare(a, b, sort));
    let mut under: HashMap<Option<i64>, Vec<Line>> = HashMap::new();
    let there: Vec<Chosen> = sets.iter().map(|line| line.of).collect();
    for line in sets {
        let from = line.from.filter(|&id| there.contains(&Chosen::Set(id)));
        under.entry(from).or_default().push(line);
    }
    let mut next: Vec<(Line, usize)> = Vec::new();
    let push = |next: &mut Vec<(Line, usize)>, of: Option<Vec<Line>>, level: usize| {
        next.extend(of.into_iter().flatten().rev().map(|line| (line, level)));
    };
    push(&mut next, under.remove(&None), 0);
    while let Some((line, level)) = next.pop() {
        if let Chosen::Set(id) = line.of {
            push(&mut next, under.remove(&Some(id)), level + 1);
        }
        out.push(Line { level, ..line });
    }
    out
}

#[cfg(test)]
mod tests;
