//! How the standard binding functions share the tokens of a place among
//! the arcs of all they decide (`rules/enabling.md` 22): each arc takes the
//! oldest of its candidates, and a token goes to one arc.
//!
//! Each arc's candidates are read once, oldest first, from where the last
//! look stopped: a token given stays given, so none passed over is looked
//! at again, and sharing n tokens takes about n looks and not one of every
//! candidate for each token given.

/// An arc of all that shares tokens, among those the function decides, in
/// declaration order.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sharer {
    /// The first of the arcs that is on its place: two arcs with the same
    /// one share the place's tokens.
    pub(crate) place: usize,
    /// How many candidates it has.
    pub(crate) candidates: usize,
    /// The fewest tokens it takes.
    pub(crate) least: usize,
    /// The most it takes: its own, `usize::MAX` for none.
    pub(crate) most: usize,
}

/// The tokens given so far, by the place's [`Sharer::place`] and position.
#[derive(Debug, Clone)]
struct Given(Vec<Vec<bool>>);

impl Given {
    fn holds(&self, place: usize, position: usize) -> bool {
        self.0[place].get(position).copied().unwrap_or(false)
    }

    fn give(&mut self, place: usize, position: usize) {
        let given = &mut self.0[place];
        if given.len() <= position {
            given.resize(position + 1, false);
        }
        given[position] = true;
    }
}

/// What each arc of `arcs` takes, by position in its place, as "even
/// shares" gives it: each first gets its least, in turn, then each that can
/// take more gets one token more in turn, until none can. `None` where an
/// arc cannot have its least.
///
/// `candidate(arc, n)` is the position of the arc's `n`th candidate, the
/// oldest first; `fits(arc, taking)` is the most that fits an arc beside
/// what the arcs take so far, `None` for no bound.
pub(crate) fn even_shares(
    arcs: &[Sharer],
    candidate: impl Fn(usize, usize) -> usize,
    fits: impl Fn(usize, &[usize]) -> Option<usize>,
) -> Option<Vec<Vec<usize>>> {
    let mut given = Given(vec![Vec::new(); arcs.len()]);
    // Where each arc's next look starts.
    let mut looks = vec![0; arcs.len()];
    let mut next = |at: usize, given: &mut Given| -> Option<usize> {
        let Sharer {
            place, candidates, ..
        } = arcs[at];
        while looks[at] < candidates {
            let position = candidate(at, looks[at]);
            looks[at] += 1;
            if !given.holds(place, position) {
                given.give(place, position);
                return Some(position);
            }
        }
        None
    };
    let mut shares: Vec<Vec<usize>> = Vec::with_capacity(arcs.len());
    for (at, arc) in arcs.iter().enumerate() {
        shares.push(
            (0..arc.least)
                .map(|_| next(at, &mut given))
                .collect::<Option<_>>()?,
        );
    }
    let mut taking: Vec<usize> = arcs.iter().map(|arc| arc.least).collect();
    for (at, arc) in arcs.iter().enumerate() {
        if fits(at, &taking).is_some_and(|bound| bound < arc.least) {
            return None;
        }
    }
    let mut moved = true;
    while moved {
        moved = false;
        for at in 0..arcs.len() {
            let bound = fits(at, &taking).unwrap_or(usize::MAX);
            if taking[at] >= bound.min(arcs[at].most) {
                continue;
            }
            if let Some(position) = next(at, &mut given) {
                shares[at].push(position);
                taking[at] += 1;
                moved = true;
            }
        }
    }
    Some(shares)
}

/// What each arc of `arcs` takes, by position in its place, in declaration
/// order: each as much as fits, no more than its own most,
/// leaving each later one its least of the candidates they share. `None`
/// where an arc cannot have its least. `candidate` and `fits` are as for
/// [`even_shares`], a later arc counting at its least.
pub(crate) fn declaration_order(
    arcs: &[Sharer],
    candidate: impl Fn(usize, usize) -> usize,
    fits: impl Fn(usize, &[usize]) -> Option<usize>,
) -> Option<Vec<Vec<usize>>> {
    let mut given = Given(vec![Vec::new(); arcs.len()]);
    let mut taking: Vec<usize> = arcs.iter().map(|arc| arc.least).collect();
    let mut shares = Vec::with_capacity(arcs.len());
    for (at, arc) in arcs.iter().enumerate() {
        let mut free: Vec<usize> = (0..arc.candidates)
            .map(|n| candidate(at, n))
            .filter(|&position| !given.holds(arc.place, position))
            .collect();
        let bound = fits(at, &taking).unwrap_or(usize::MAX);
        let count = free.len().min(bound).min(arc.most);
        if count < arc.least {
            return None;
        }
        let shared = arcs[at + 1..].iter().any(|later| later.place == arc.place);
        let leaves =
            |count: usize| !shared || leaves_leasts(arcs, at, &free[..count], &candidate, &given);
        let count = most_that_leaves(arc.least, count, leaves)?;
        free.truncate(count);
        for &position in &free {
            given.give(arc.place, position);
        }
        taking[at] = count;
        shares.push(free);
    }
    Some(shares)
}

/// The most, from `least` to `most`, that `leaves` the later arcs their
/// leasts, or `None` where not even `least` does. Where one number does, so
/// does each smaller, so it is found by halving: with more tokens left to
/// it, a later arc takes none it did not take before but for one left
/// besides, so each arc after it is left at least what it was.
fn most_that_leaves(least: usize, most: usize, leaves: impl Fn(usize) -> bool) -> Option<usize> {
    if leaves(most) {
        return Some(most);
    }
    if least == most || !leaves(least) {
        return None;
    }
    // `low` leaves them, `high` does not.
    let (mut low, mut high) = (least, most);
    while high - low > 1 {
        let middle = low + (high - low) / 2;
        if leaves(middle) {
            low = middle;
        } else {
            high = middle;
        }
    }
    Some(low)
}

/// Whether, once the arc at `at` takes `taking` beside what is `given`,
/// each later one can still take its least of its candidates, the oldest
/// first, one after another.
fn leaves_leasts(
    arcs: &[Sharer],
    at: usize,
    taking: &[usize],
    candidate: &impl Fn(usize, usize) -> usize,
    given: &Given,
) -> bool {
    let mut given = given.clone();
    for &position in taking {
        given.give(arcs[at].place, position);
    }
    arcs.iter().enumerate().skip(at + 1).all(|(later, arc)| {
        let free: Vec<usize> = (0..arc.candidates)
            .map(|n| candidate(later, n))
            .filter(|&position| !given.holds(arc.place, position))
            .take(arc.least)
            .collect();
        for &position in &free {
            given.give(arc.place, position);
        }
        free.len() == arc.least
    })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// Two arcs on one place of `tokens` tokens, `b` with the least given,
    /// each accepting every one.
    fn two(tokens: usize, least: usize) -> [Sharer; 2] {
        [0, least].map(|least| Sharer {
            place: 0,
            candidates: tokens,
            least,
            most: usize::MAX,
        })
    }

    /// How many candidates sharing `tokens` tokens looks at, and what the
    /// two arcs take.
    fn looks(
        tokens: usize,
        share: impl Fn(&dyn Fn(usize, usize) -> usize) -> Option<Vec<Vec<usize>>>,
    ) -> (usize, Vec<usize>) {
        let looks = Cell::new(0);
        let shares = share(&|_, n| {
            looks.set(looks.get() + 1);
            n
        });
        let shares = shares.expect("each arc has its least");
        let taken: Vec<usize> = shares.iter().map(Vec::len).collect();
        assert_eq!(taken.iter().sum::<usize>(), tokens, "every token is given");
        (looks.get(), taken)
    }

    /// Twice the tokens take not much more than twice the looks, whichever
    /// way they are shared, a least the first arc must leave included.
    #[test]
    fn twice_the_tokens_take_about_twice_the_looks() {
        // The later arc's least: none, or a share of the tokens.
        for shares in [None, Some(8), Some(2)] {
            let least = |tokens: usize| shares.map_or(0, |shares| tokens / shares);
            let even = |tokens: usize| {
                looks(tokens, |candidate| {
                    even_shares(&two(tokens, least(tokens)), candidate, |_, _| None)
                })
            };
            let in_order = |tokens: usize| {
                looks(tokens, |candidate| {
                    declaration_order(&two(tokens, least(tokens)), candidate, |_, _| None)
                })
            };
            for tokens in [800, 1600, 3200] {
                let (once, taken) = even(tokens);
                // What the least leaves goes to each in turn.
                let least = least(tokens);
                let more = (tokens - least) / 2;
                assert_eq!(taken, [more, least + more]);
                let (twice, _) = even(2 * tokens);
                assert!(twice <= 5 * once / 2, "even shares: {once}, then {twice}");
                assert!(once <= 4 * tokens, "even shares: {once} for {tokens}");
                let (once, taken) = in_order(tokens);
                assert_eq!(taken, [tokens - least, least]);
                let (twice, _) = in_order(2 * tokens);
                assert!(twice <= 5 * once / 2, "in order: {once}, then {twice}");
            }
        }
    }

    /// The most that leaves the later arcs their leasts, found by halving,
    /// is the one found by trying each number down from the most.
    #[test]
    fn the_most_found_by_halving_is_the_most_there_is() {
        for least in 0..6 {
            for most in least..9 {
                for limit in 0..10 {
                    let leaves = |count: usize| count < limit;
                    let tried = (least..=most).rev().find(|&count| leaves(count));
                    let context = format!("{least} to {most}, below {limit}");
                    assert_eq!(most_that_leaves(least, most, leaves), tried, "{context}");
                }
            }
        }
    }
}
