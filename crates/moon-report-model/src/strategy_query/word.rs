//! Compile wildcards once per query. Plain words keep the substring fast path.

use super::fold;
use unicode_casefold::UnicodeCaseFold;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Word {
    Literal(String),
    Mask(Vec<Atom>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Atom {
    Char(char),
    One { in_tag: bool },
    Many { in_tag: bool },
}

impl Word {
    /// Only escape mask metacharacters. A backslash before ordinary text stays literal.
    pub(super) fn parse(text: &str) -> Self {
        let folded = fold(text);
        if !folded.contains(['*', '?', '\\']) {
            return Self::Literal(folded);
        }
        let mut chars = folded.chars().peekable();
        let mut atoms = Vec::new();
        let mut in_tag = false;
        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    let escaped = chars.next_if(|c| matches!(c, '*' | '?' | '\\'));
                    atoms.push(Atom::Char(escaped.unwrap_or('\\')));
                }
                '?' => atoms.push(Atom::One { in_tag }),
                '*' if matches!(atoms.last(), Some(Atom::Many { .. })) => continue,
                '*' => atoms.push(Atom::Many { in_tag }),
                _ => {
                    if matches!(c, '[' | ']') {
                        in_tag = c == '[';
                    }
                    atoms.push(Atom::Char(c));
                }
            }
        }
        // A trailing star can always match the empty suffix in a substring search.
        if atoms.len() > 1 && matches!(atoms.last(), Some(Atom::Many { .. })) {
            atoms.pop();
        }
        match atoms
            .iter()
            .map(|atom| match atom {
                Atom::Char(c) => Some(*c),
                _ => None,
            })
            .collect::<Option<String>>()
        {
            Some(text) => Self::Literal(text),
            None => Self::Mask(atoms),
        }
    }

    /// The unmodified name keeps a single character such as ß one position wide for '?'.
    pub(super) fn matches<'a>(&self, name: &str, folded: impl FnOnce() -> &'a str) -> bool {
        match self {
            Self::Literal(text) => folded().contains(text),
            Self::Mask(atoms) => matches_mask(atoms, name),
        }
    }
}

/// Track reachable pattern positions at each character boundary. Position zero stays
/// reachable for substring search. Multiple stars never cause recursive backtracking.
fn matches_mask(atoms: &[Atom], name: &str) -> bool {
    if matches!(atoms, [Atom::Many { .. }]) {
        return true;
    }
    let mut states = vec![false; 2 * (atoms.len() + 1)];
    let (mut active, mut next) = states.split_at_mut(atoms.len() + 1);
    for c in name.chars() {
        active[0] = true;
        next.fill(false);
        for (i, atom) in atoms.iter().enumerate() {
            if !active[i] {
                continue;
            }
            match *atom {
                Atom::Char(_) => {
                    // A literal may consume several folded letters for one input character.
                    let mut end = i;
                    if c.case_fold().all(|letter| {
                        let same = atoms.get(end) == Some(&Atom::Char(letter));
                        end += 1;
                        same
                    }) {
                        next[end] = true;
                    }
                }
                Atom::One { in_tag } => {
                    next[i + 1] |= !in_tag || !matches!(c, '[' | ']');
                }
                Atom::Many { in_tag } => {
                    active[i + 1] = true;
                    next[i] |= !in_tag || !matches!(c, '[' | ']');
                }
            }
        }
        if next[atoms.len()] {
            return true;
        }
        std::mem::swap(&mut active, &mut next);
    }
    false
}
