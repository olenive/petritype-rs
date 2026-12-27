//! What a search for a binding passes over, and what a count of several
//! searches keeps so as to pass over it once.
//!
//! How many times a batch firing does its transition, and an enabling
//! degree, are counted by searching again and again
//! ([`search`](crate::search)), each time with what the searches before it
//! found set aside ([`Aside`]). Whether a token is set aside is read from
//! its position ([`Marks`]), and each arc's search goes on where a token may
//! still be found: a position whose token was set aside, or refused by the
//! arc's filter or by a guard asked of that token alone, stays passed over
//! for as long as the count goes ([`Walk`]). So a count goes through the tokens about once, and not once
//! for each firing it finds.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::amount_arcs::{CountedAmounts, Moving};
use crate::ids::PlaceId;
use crate::keys::KeyValue;

/// Tokens marked, each by its place and its position there, and how many
/// of each place.
#[derive(Debug, Clone, Default)]
pub(crate) struct Marks(Vec<(PlaceId, Marked)>);

/// The positions marked in one place.
#[derive(Debug, Clone, Default)]
pub(crate) struct Marked {
    /// Per position, as far as the last marked.
    at: Vec<bool>,
    count: usize,
}

impl Marked {
    pub(crate) fn holds(&self, at: usize) -> bool {
        self.at.get(at).copied().unwrap_or(false)
    }

    /// Marks the position `at`: false where it was marked already.
    fn mark(&mut self, at: usize) -> bool {
        if self.at.len() <= at {
            self.at.resize(at + 1, false);
        }
        let new = !std::mem::replace(&mut self.at[at], true);
        self.count += usize::from(new);
        new
    }
}

impl Marks {
    /// Marks the token at `at` of `place`: false where it was marked
    /// already.
    pub(crate) fn mark(&mut self, place: PlaceId, at: usize) -> bool {
        let index = match self.0.iter().position(|(marked, _)| *marked == place) {
            Some(index) => index,
            None => {
                self.0.push((place, Marked::default()));
                self.0.len() - 1
            }
        };
        self.0[index].1.mark(at)
    }

    /// The positions marked in `place`; `None` for none.
    pub(crate) fn of(&self, place: PlaceId) -> Option<&Marked> {
        self.0
            .iter()
            .find(|(marked, _)| *marked == place)
            .map(|(_, marked)| marked)
    }

    /// How many tokens of `place` are marked.
    pub(crate) fn count(&self, place: PlaceId) -> usize {
        self.of(place).map_or(0, |marked| marked.count)
    }
}

/// What a search passes over: tokens as if taken; room, by place, as if
/// reserved; and tokens in use to an arc that takes, as if read. Nothing,
/// by default.
#[derive(Debug, Default)]
pub(crate) struct Aside {
    /// Tokens passed over as if taken.
    pub(crate) taken: Marks,
    /// Tokens in use to an arc that takes, as if a firing read them: an
    /// arc of a number passes over them, and a reset arc waits for them.
    pub(crate) read: Marks,
    /// Room passed over as if reserved: one figure for each place.
    reserved: Vec<(PlaceId, u32)>,
    /// What the firings a count of the enabling degree found hold at
    /// quantitative places, beside those under way.
    amounts: CountedAmounts,
    /// Where each arc's searches go on, once several searches of one
    /// transition pass over this, each over all the one before it did
    /// ([`counting`](Aside::counting)); `None` for a search of its own.
    walks: Option<Walks>,
    /// In a count, by the arc, the positions of the tokens that a guard
    /// asked of the arc's token alone refused ([`refuse`](Aside::refuse)).
    refused: RefCell<HashMap<usize, Marked>>,
}

/// The tokens an [`Aside`] set aside before a batch firing's times were found,
/// and whether its searches were those of a count.
pub(crate) struct BeforeABatch {
    taken: Marks,
    counting: bool,
}

/// The walks of a count, by the arc, by its index, and the values its keys
/// are pinned to by a `same_key`, none for an arc that is the later one of
/// no pair.
type Walks = RefCell<HashMap<(usize, Vec<Option<KeyValue>>), Rc<RefCell<Walk>>>>;

impl Aside {
    /// What [`put_back`](Aside::put_back) has to restore, as a batch firing's
    /// times begin to be found.
    pub(crate) fn before_a_batch(&self) -> BeforeABatch {
        BeforeABatch {
            taken: self.taken.clone(),
            counting: self.is_counting(),
        }
    }

    /// Has the tokens of a batch firing's times set aside no more: those set
    /// aside are as they were `before`. The searches begin their walks again,
    /// since a walk passed over what is now back.
    pub(crate) fn put_back(&mut self, before: BeforeABatch) {
        self.taken = before.taken;
        self.walks = before.counting.then(Walks::default);
    }

    /// Nothing but the room `reserved`, by place.
    pub(crate) fn reserving(reserved: &[(PlaceId, u32)]) -> Aside {
        let mut aside = Aside::default();
        aside.reserve(reserved);
        aside
    }

    /// Has the searches from here on share where they go on: they are of
    /// one transition, asked with one [`Busy`](crate::deep::Busy) of a net
    /// that does not change, and between them this only grows.
    pub(crate) fn counting(&mut self) {
        self.walks.get_or_insert_default();
    }

    /// Whether the searches are those of a count, the launch's found
    /// already.
    pub(crate) fn is_counting(&self) -> bool {
        self.walks.is_some()
    }

    /// Has the later searches of a count pass over the token at `at` for the
    /// arc at `arc`, whose guard, asked of that token alone, refused it: its
    /// answer stands for them all.
    pub(crate) fn refuse(&self, arc: usize, at: usize) {
        if self.is_counting() {
            self.refused.borrow_mut().entry(arc).or_default().mark(at);
        }
    }

    /// Whether a search of the count before refused the token at `at` to the
    /// arc at `arc` ([`refuse`](Aside::refuse)).
    pub(crate) fn is_refused(&self, arc: usize, at: usize) -> bool {
        let refused = self.refused.borrow();
        refused.get(&arc).is_some_and(|marked| marked.holds(at))
    }

    /// What the firings counted hold at quantitative places.
    pub(crate) fn amounts(&self) -> &CountedAmounts {
        &self.amounts
    }

    /// Counts one more firing that moves `amounts`, at the places of its net.
    pub(crate) fn count_amounts(
        &mut self,
        places: &[crate::place::PlaceSlot],
        amounts: Moving<'_>,
    ) {
        amounts.count(places, &mut self.amounts);
    }

    /// The room passed over as if reserved, by place.
    pub(crate) fn reserved(&self) -> &[(PlaceId, u32)] {
        &self.reserved
    }

    /// Passes over the room `more`, by place, too.
    pub(crate) fn reserve(&mut self, more: &[(PlaceId, u32)]) {
        for &(place, room) in more {
            match self.reserved.iter_mut().find(|(at, _)| *at == place) {
                Some((_, reserved)) => *reserved = reserved.saturating_add(room),
                None => self.reserved.push((place, room)),
            }
        }
    }

    /// The room passed over is `reserved` again, as
    /// [`reserved`](Aside::reserved) gave it.
    pub(crate) fn restore(&mut self, reserved: Vec<(PlaceId, u32)>) {
        self.reserved = reserved;
    }

    /// Where the searches of the arc at `arc`, its keys pinned to `pinned`,
    /// go on in a count: begun by `begin` where none searched it yet. `None`
    /// for a search of its own.
    pub(crate) fn walk(
        &self,
        arc: usize,
        pinned: Vec<Option<KeyValue>>,
        begin: impl FnOnce() -> Walk,
    ) -> Option<Rc<RefCell<Walk>>> {
        let mut walks = self.walks.as_ref()?.borrow_mut();
        let walk = walks
            .entry((arc, pinned))
            .or_insert_with(|| Rc::new(RefCell::new(begin())));
        Some(Rc::clone(walk))
    }
}

/// The tokens one arc's searches look at, oldest first, by position in its
/// place, and which of them no later search of the count finds.
#[derive(Debug)]
pub(crate) struct Walk {
    /// The positions, ascending; `None` for every one of the place.
    listed: Option<Vec<usize>>,
    /// Per candidate, by its number among those looked at, the next that
    /// may still be found: itself, or a later one where it is passed over.
    /// As far as the last passed over.
    next: Vec<usize>,
}

impl Walk {
    /// A walk of the positions `listed`, or of every one for `None`.
    pub(crate) fn of(listed: Option<Vec<usize>>) -> Walk {
        Walk {
            listed,
            next: Vec::new(),
        }
    }

    /// The first candidate from the one numbered `from` on that is not
    /// passed over: its number, which may be past the last. Those passed
    /// over on the way lead there at once from now on. `looked` is told how
    /// many it went through.
    pub(crate) fn from(&mut self, from: usize, looked: impl FnOnce(usize)) -> usize {
        let mut found = from;
        let mut steps = 0;
        while let Some(&next) = self.next.get(found)
            && next != found
        {
            found = next;
            steps += 1;
        }
        let mut at = from;
        while at != found {
            at = std::mem::replace(&mut self.next[at], found);
        }
        looked(steps);
        found
    }

    /// Passes over the candidate numbered `number` from now on.
    pub(crate) fn pass(&mut self, number: usize) {
        let known = self.next.len();
        if known <= number {
            self.next.extend(known..=number);
        }
        self.next[number] = number + 1;
    }

    /// The position of the candidate numbered `number` in a place of
    /// `tokens` tokens; `None` past the last.
    pub(crate) fn position(&self, number: usize, tokens: usize) -> Option<usize> {
        match &self.listed {
            Some(listed) => listed.get(number).copied(),
            None => (number < tokens).then_some(number),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_marked_once_in_its_own_place() {
        let mut marks = Marks::default();
        let (a, b) = (PlaceId(0), PlaceId(1));
        assert!(marks.mark(a, 3) && marks.mark(a, 0) && marks.mark(b, 1));
        assert!(!marks.mark(a, 3), "marked already");
        assert_eq!((marks.count(a), marks.count(b)), (2, 1));
        assert_eq!(marks.count(PlaceId(2)), 0);
        let of_a = marks.of(a).expect("some are marked");
        assert_eq!(
            [0, 1, 3, 9].map(|at| of_a.holds(at)),
            [true, false, true, false]
        );
    }

    #[test]
    fn the_room_of_a_place_is_one_figure_and_is_given_back_whole() {
        let mut aside = Aside::reserving(&[(PlaceId(1), 2)]);
        let before = aside.reserved().to_vec();
        aside.reserve(&[(PlaceId(0), 1), (PlaceId(1), 3)]);
        assert_eq!(aside.reserved(), [(PlaceId(1), 5), (PlaceId(0), 1)]);
        aside.restore(before);
        assert_eq!(aside.reserved(), [(PlaceId(1), 2)]);
    }

    /// A walk passes over a run wherever it stands, one passed over from its
    /// end too, and goes through each candidate passed over about once.
    #[test]
    fn a_run_passed_over_is_gone_through_once() {
        let mut walk = Walk::of(None);
        for number in [4, 3, 1] {
            walk.pass(number);
        }
        let from = |walk: &mut Walk, number| walk.from(number, |_| ());
        assert_eq!(
            [0, 1, 2, 3, 4, 7].map(|n| from(&mut walk, n)),
            [0, 2, 2, 5, 5, 7]
        );
        assert_eq!([4, 5].map(|n| walk.position(n, 5)), [Some(4), None]);
        let listed = Walk::of(Some(vec![2, 6]));
        assert_eq!(
            [0, 1, 2].map(|n| listed.position(n, 9)),
            [Some(2), Some(6), None]
        );

        let mut walk = Walk::of(None);
        let mut looked = 0;
        for number in 1..=1000 {
            walk.pass(number);
            assert_eq!(walk.from(0, |_| ()), 0, "the oldest is never passed over");
            assert_eq!(walk.from(1, |steps| looked += steps), number + 1);
        }
        assert!(looked <= 2000, "{looked} looks past 1000 tokens");
    }
}
