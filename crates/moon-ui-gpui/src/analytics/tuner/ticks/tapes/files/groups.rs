//! What is asked of the user about files that do not say it all: their exchange and the clock their
//! moments are on. Files that lack the same and are guessed the same are asked about once.

use moon_core::market::share::{Answer, Better, Found, Said};

#[cfg(test)]
mod tests;

/// One thing that is asked.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Pick<T> {
    /// What it stands at; `None` until the user says.
    pub(super) is: Option<T>,
    /// What was guessed.
    pub(super) guess: Option<T>,
}

impl<T: Clone + PartialEq> Pick<T> {
    /// What there is to ask of what a file says: nothing when it is known.
    fn of(said: &Said<T>) -> Option<Self> {
        let guess = match said {
            Said::Known(_) => return None,
            Said::Guess(guess) => Some(guess.clone()),
            Said::Unknown => None,
        };
        Some(Self {
            is: guess.clone(),
            guess,
        })
    }

    /// Whether it stands at a guess.
    pub(super) fn is_guess(&self) -> bool {
        self.is.is_some() && self.is == self.guess
    }
}

/// Files that are asked about together.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Group {
    /// Their places in the look.
    pub(super) items: Vec<usize>,
    /// `None` where the files say it.
    pub(super) exchange: Option<Pick<String>>,
    pub(super) clock: Option<Pick<i32>>,
}

/// The files that leave something to ask, in groups of alike ones, in the order they came.
pub(super) fn groups<'a>(found: impl Iterator<Item = (usize, &'a Found)>) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    for (item, found) in found {
        let (exchange, clock) = (Pick::of(&found.exchange), Pick::of(&found.clock));
        if exchange.is_none() && clock.is_none() {
            continue;
        }
        match out
            .iter_mut()
            .find(|of| of.exchange == exchange && of.clock == clock)
        {
            Some(group) => group.items.push(item),
            None => out.push(Group {
                items: vec![item],
                exchange,
                clock,
            }),
        }
    }
    out
}

/// The user's word on every readable file, those that say it all with none.
pub(super) fn answers(items: impl Iterator<Item = usize>, groups: &[Group]) -> Vec<Answer> {
    let of = |item: usize| groups.iter().find(|group| group.items.contains(&item));
    items
        .map(|item| {
            let group = of(item);
            Answer {
                item,
                exchange: group.and_then(|group| group.exchange.as_ref()?.is.clone()),
                clock: group.and_then(|group| group.clock.as_ref()?.is),
            }
        })
        .collect()
}

/// Take what fits better for some of a group's files. When it is not all of them they become a group
/// of their own: the others stand where they fit.
pub(super) fn take(groups: &mut Vec<Group>, at: usize, items: &[usize], better: &Better) {
    let Some(group) = groups.get_mut(at) else {
        return;
    };
    let mut fits = group.clone();
    match better {
        Better::Clock(minutes) => {
            if let Some(clock) = &mut fits.clock {
                clock.is = Some(*minutes);
            }
        }
        Better::Exchange(exchange) => {
            if let Some(pick) = &mut fits.exchange {
                pick.is = Some(exchange.clone());
            }
        }
    }
    fits.items.retain(|item| items.contains(item));
    group.items.retain(|item| !items.contains(item));
    if group.items.is_empty() {
        *group = fits;
    } else {
        groups.insert(at + 1, fits);
    }
}
