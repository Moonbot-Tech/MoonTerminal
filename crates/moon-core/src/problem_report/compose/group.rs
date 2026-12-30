//! Combine observations in first-seen order without adding counts across cores.

use super::{Filter, orders, plural};

/// Indexing by first appearance keeps equal-severity findings stable.
pub(super) fn bucket<K: PartialEq, V: Default>(entries: &mut Vec<(K, V)>, key: K) -> &mut V {
    let index = entries
        .iter()
        .position(|(k, _)| *k == key)
        .unwrap_or_else(|| {
            entries.push((key, V::default()));
            entries.len() - 1
        });
    &mut entries[index].1
}

/// A fact retains the exact set of cores that reported each distinct value.
#[derive(Default)]
pub(super) struct Values(Vec<(String, Vec<u64>)>);

/// Explicit ids only. Consecutive rows need not mean consecutive core numbers.
pub(super) fn ids(cores: &[u64]) -> String {
    cores
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

impl Values {
    /// Preserve the order of the first observation of each value.
    pub(super) fn add(&mut self, uid: u64, value: String) {
        bucket(&mut self.0, value).push(uid);
    }

    /// Separate windows can have identical captions when only the event count is shown.
    pub(super) fn separate(&mut self, cores: Vec<u64>, value: String) {
        self.0.push((value, cores));
    }

    /// Keep a single observation in its original column. Different values stay next to their ids.
    pub(super) fn subject(&self) -> (String, String) {
        if let [(value, cores)] = self.0.as_slice() {
            if let [uid] = cores.as_slice() {
                return (format!("Ядро {uid}"), value.clone());
            }
            return (format!("Ядра {}: ", ids(cores)), value.clone());
        }
        let groups = self
            .0
            .iter()
            .map(|(value, cores)| format!("{} ({value})", ids(cores)));
        (
            String::new(),
            format!("Ядра {}", groups.collect::<Vec<_>>().join(", ")),
        )
    }
}

/// Sort before cutting windows so inventory order cannot turn a chain into one outage.
/// A second event on the same core is another occurrence, even within ten seconds.
pub(super) fn outages<T>(
    mut rows: Vec<T>,
    start: impl Fn(&T) -> i64,
    uid: impl Fn(&T) -> u64,
) -> Vec<Vec<T>> {
    rows.sort_by_key(&start);
    let mut groups: Vec<Vec<T>> = Vec::new();
    let mut first = None;
    let mut base = 0;
    let mut occurrences = std::collections::HashMap::<u64, usize>::new();
    for row in rows {
        let at = start(&row);
        if first.is_none_or(|anchor| at.saturating_sub(anchor) > 10_000) {
            first = Some(at);
            base = groups.len();
            occurrences.clear();
        }
        let count = occurrences.entry(uid(&row)).or_default();
        let index = base + *count;
        *count += 1;
        if index == groups.len() {
            groups.push(Vec::new());
        }
        groups[index].push(row);
    }
    for group in &mut groups {
        group.sort_by_key(&uid);
    }
    groups
}

/// Take endpoints from actual observations, never from the width of the grouping window.
pub(super) fn limits<T, V: Ord + Copy>(rows: &[T], value: impl Fn(&T) -> V) -> (V, V) {
    let first = value(&rows[0]);
    rows[1..]
        .iter()
        .map(value)
        .fold((first, first), |(lo, hi), v| (lo.min(v), hi.max(v)))
}

/// Retain day boundaries and the precision of the single-event clock.
pub(super) fn clock((lo, hi): (i64, i64), click: i64) -> String {
    let start = super::moment(lo, click);
    let end = super::moment(hi, click);
    if start == end {
        start
    } else {
        format!("{start} .. {end}")
    }
}

/// Compare the displayed endpoints so measurement jitter cannot produce a range of one value.
pub(super) fn elapsed((lo, hi): (i64, i64)) -> String {
    if lo < 0 {
        return super::UNKNOWN.into();
    }
    let endpoint = |ms: i64| match ms {
        ..60_000 => super::duration(ms),
        _ if ms / 1000 % 60 == 0 => format!("{} мин", ms / 60_000),
        _ => format!("{} мин {} с", ms / 60_000, ms / 1000 % 60),
    };
    let a = endpoint(lo);
    let b = endpoint(hi);
    if a == b {
        return a;
    }
    if hi < 60_000 {
        return format!("{}–{b}", a.trim_end_matches(" с"));
    }
    if a.ends_with(" мин") && b.ends_with(" мин") {
        return format!("{}–{b}", a.trim_end_matches(" мин"));
    }
    format!("{a}–{b}")
}

/// A filter can hide a different number on each core. The report never totals those amounts.
#[derive(Default)]
pub(super) struct Filters(Vec<(Option<Filter>, Counts)>);

/// Cores with equal counts share one parenthesized figure.
type Counts = Vec<(usize, Vec<u64>)>;

/// Table explanations and findings have different single-core captions.
#[derive(Clone, Copy)]
pub(super) enum Place {
    Main,
    Other,
    Detail,
}

impl Filters {
    /// One group per reason and panel. The same row can contribute to several reasons.
    pub(super) fn add(&mut self, uid: u64, by: Option<Filter>, count: usize) {
        bucket(bucket(&mut self.0, by), count).push(uid);
    }

    /// Preserve the existing single-core wording in each section.
    pub(super) fn lines(&self, place: Place) -> impl Iterator<Item = (String, String)> + '_ {
        self.0.iter().map(move |(by, counts)| {
            let reason = by.map(orders::hidden_by);
            let by = reason
                .as_ref()
                .map_or_else(|| "фильтрами".into(), |r| format!("фильтром «{r}»"));
            if let [(n, cores)] = counts.as_slice() {
                let noun = plural(
                    *n as u64,
                    ["ордер скрыт", "ордера скрыты", "ордеров скрыты"],
                );
                if let [uid] = cores.as_slice() {
                    let text = match (place, reason) {
                        (Place::Detail, Some(r)) => format!("фильтр «{r}» скрыл {n}"),
                        (Place::Other, r) => format!(
                            "скрыто {n} ({})",
                            r.as_deref().unwrap_or("несколько фильтров")
                        ),
                        _ => format!("{n} {noun} {by}"),
                    };
                    return (format!("Ядро {uid}"), text);
                }
                return (
                    format!("Ядра {}: ", ids(cores)),
                    format!("по {n} {noun} {by}"),
                );
            }
            let parts = counts
                .iter()
                .map(|(n, cores)| {
                    let each = if cores.len() > 1 { "по " } else { "" };
                    format!("{} ({each}{n})", ids(cores))
                })
                .collect::<Vec<_>>()
                .join(", ");
            (format!("Ядра {parts}: "), format!("ордера скрыты {by}"))
        })
    }
}
