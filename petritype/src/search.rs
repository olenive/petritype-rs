//! The search for a binding: the tokens one firing of a transition takes,
//! reads or changes (the literature's binding).
//!
//! A transition is enabled exactly when a binding exists: a choice of
//! tokens for every input arc that the arcs' filters and the guard accept.
//! The inhibitor arcs are checked first and hand nothing. Then the arcs are
//! tried in declaration order, each arc's candidates oldest first, and the
//! first whole choice that passes is the binding, so that runs repeat:
//!
//! - an arc of one token: the tokens its filter accepts, oldest first;
//! - an arc with a weight n: its sets of n such tokens in order of age,
//!   the n oldest first, then the next set in lexicographic order of
//!   arrival;
//! - an arc of all: one candidate, every token its filter keeps (or what
//!   its filter over all returns), which must meet its least.
//!
//! Arcs that share a place (only arcs that take a number may) never choose
//! one token twice: a token an earlier arc chose is not a candidate for a
//! later one, and when a later arc finds none the search goes back and
//! tries the earlier arc's next candidate. Of a `same_key`, the arc
//! declared later is looked up through the key index by the value of the
//! earlier arc's token. There is no cap on the search.
//!
//! What a designer's guard names decides when it is asked, and the binding
//! found is the one a search of every whole choice would find first: a
//! guard that names parameters alone is asked once, before any arc
//! chooses; any other is asked as soon as the last arc it names has
//! chosen. Arcs that no shared place, no `same_key` and no one guard tie
//! together choose apart, and an arc tied to none, with no guard asking
//! of it, takes its first candidate, through the index where it can be
//! asked.
//!
//! Busy tokens ([`Busy`]) are passed over, as if they were not in their
//! place, and a reset arc waits while one of the tokens it would take is
//! busy. Only when the search asks whether the transition can launch now
//! is anything busy: a token being read, for an arc that takes, so that a
//! taker passes over it for the oldest free token; and a token whose nets
//! have a firing in flight, for an arc that takes or reads. For whether
//! the transition is enabled every token is in its place.
//!
//! The check whether a transition can launch and the launch itself both
//! ask [`search`] the same question of the same marking, so a launch fires
//! the binding the check found.
//!
//! The enabling degree asks it again and again ([`search_setting_aside`]),
//! each time with the tokens the bindings found before it would take set
//! aside, as if already taken: what further launches would find.

use std::any::Any;

use crate::arc::Count;
use crate::deep::Busy;
use crate::filter::resolve;
use crate::guard::{Asked, AskedInput};
use crate::ids::{PlaceId, TokenId};
use crate::index::{KeyIndex, all_resolved, busy_match, first_free_resolved, free_matches};
use crate::keys::keys_or_none;
use crate::net::slot_of;
use crate::param::{ParamSlot, param_slot};
use crate::place::PlaceSlot;
use crate::sealed::GuardInput;
use crate::transition::TransitionSlot;

/// What one input arc chose, by position in its place's queue (its port's,
/// for a window) as the marking stands before anything moves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Chosen {
    /// An inhibitor arc, which chooses nothing.
    Nothing,
    /// One token.
    One(usize, TokenId),
    /// A list of tokens, oldest first: an arc with a weight, or of all.
    Many(Vec<(usize, TokenId)>),
}

impl Chosen {
    /// The positions chosen, oldest first.
    pub(crate) fn positions(&self) -> Vec<usize> {
        match self {
            Chosen::Nothing => Vec::new(),
            Chosen::One(at, _) => vec![*at],
            Chosen::Many(list) => list.iter().map(|&(at, _)| at).collect(),
        }
    }

    fn holds(&self, position: usize) -> bool {
        match self {
            Chosen::Nothing => false,
            Chosen::One(at, _) => *at == position,
            Chosen::Many(list) => list.iter().any(|&(at, _)| at == position),
        }
    }
}

/// A binding: what each input arc chose, in arc order, an inhibitor arc's
/// [`Chosen::Nothing`] included.
pub(crate) type Found = Vec<Chosen>;

/// One `same_key` as the search uses it, its arcs found by name when the
/// net was built: the later arc `arc` is looked up by the value the earlier
/// arc `from` has for `from_key`, which its own `key` must equal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pin {
    /// The later arc of the pair, by its index among the input arcs.
    pub(crate) arc: usize,
    /// Its key.
    pub(crate) key: String,
    /// The earlier arc.
    pub(crate) from: usize,
    /// Its key.
    pub(crate) from_key: String,
}

/// The binding the transition fires with now, or `None` when it has
/// none. See the module docs.
///
/// Nothing here is asked about the switch or a firing in flight: the
/// caller asks those first.
pub(crate) fn search(
    places: &[PlaceSlot],
    params: &[ParamSlot],
    index: &KeyIndex,
    transition: &TransitionSlot,
    busy: Busy,
) -> Option<Found> {
    search_setting_aside(places, params, index, transition, busy, &[])
}

/// [`search`] with the tokens at `aside`, each a place and a position in
/// it, passed over as if they had left their places: the binding a launch
/// would find once the firings that chose those tokens had taken them. An
/// inhibitor arc does not count them either.
pub(crate) fn search_setting_aside(
    places: &[PlaceSlot],
    params: &[ParamSlot],
    index: &KeyIndex,
    transition: &TransitionSlot,
    busy: Busy,
    aside: &[(PlaceId, usize)],
) -> Option<Found> {
    let search = Search {
        places,
        params,
        index,
        transition,
        busy,
        aside,
    };
    search.run()
}

/// The search's inputs, together.
struct Search<'s> {
    places: &'s [PlaceSlot],
    params: &'s [ParamSlot],
    index: &'s KeyIndex,
    transition: &'s TransitionSlot,
    busy: Busy,
    /// Tokens passed over as if taken: see [`search_setting_aside`].
    aside: &'s [(PlaceId, usize)],
}

impl Search<'_> {
    fn run(&self) -> Option<Found> {
        let transition = self.transition;
        let arcs = transition.inputs.len();
        // The inhibitor arcs first: each counts every token there is that
        // its filter accepts, busy or not, and needs fewer than its count.
        for (arc, &(place, kind)) in transition.inputs.iter().enumerate() {
            if !kind.inhibits() {
                continue;
            }
            let needed = match kind.count {
                Count::Number(count) => count as usize,
                Count::All { at_least } => at_least as usize,
            };
            let filter = transition.filters[arc].as_ref();
            let found = free_matches(
                self.places,
                self.params,
                self.index,
                place,
                filter,
                None,
                &self.aside_in(place),
                needed,
            );
            if found.len() >= needed {
                return None;
            }
        }
        // A reset arc takes every token its filter accepts, so it waits
        // while one of them is busy.
        for (arc, &(place, kind)) in transition.inputs.iter().enumerate() {
            if kind.takes_every()
                && busy_match(
                    self.places,
                    self.params,
                    self.index,
                    place,
                    transition.filters[arc].as_ref(),
                    self.busy.for_arc(kind, slot_of(self.places, place)),
                )
            {
                return None;
            }
        }

        let mut chosen: Vec<Option<Chosen>> = vec![None; arcs];
        for (arc, &(_, kind)) in transition.inputs.iter().enumerate() {
            if kind.inhibits() {
                chosen[arc] = Some(Chosen::Nothing);
            }
        }
        // A guard that names parameters alone is asked once, before any
        // arc chooses.
        for asked in &transition.asked {
            if asked.arcs().next().is_none() && !self.passes(asked, &chosen) {
                return None;
            }
        }
        for group in self.groups() {
            // Each guard that names an arc of the group, by the place in
            // the group of the last arc it names: it is asked as soon as
            // that arc has chosen.
            let mut asked_at: Vec<Vec<&Asked>> = vec![Vec::new(); group.len()];
            for asked in &transition.asked {
                let at = asked
                    .arcs()
                    .filter_map(|arc| group.iter().position(|&member| member == arc))
                    .max();
                if let Some(at) = at {
                    asked_at[at].push(asked);
                }
            }
            // An arc that nothing ties to another and no guard asks of has
            // the same candidates whatever the others chose: its first is
            // its choice, through the index where it can be asked.
            if let [arc] = group[..]
                && asked_at[0].is_empty()
            {
                chosen[arc] = Some(self.candidates(arc, &chosen, true).next()?);
                continue;
            }
            if !self.dfs(&group, 0, &mut chosen, &asked_at) {
                return None;
            }
        }
        Some(
            chosen
                .into_iter()
                .map(|chosen| chosen.expect("the search chose for every arc"))
                .collect(),
        )
    }

    /// The arcs that choose tokens, in groups whose choices bear on no
    /// other group's: two arcs on one place, two arcs a `same_key` pairs
    /// and the arcs one designer's guard names are in one group. The groups
    /// in the order of their first arcs, each in declaration order, which
    /// puts the earlier arc of every `same_key` before the later one its
    /// token decides. Every other arc is a group of its own.
    fn groups(&self) -> Vec<Vec<usize>> {
        let transition = self.transition;
        let order: Vec<usize> = (0..transition.inputs.len())
            .filter(|&arc| !transition.inputs[arc].1.inhibits())
            .collect();
        // Each arc's group, by the first arc of it found; merged as ties
        // are read.
        let mut group: Vec<usize> = (0..transition.inputs.len()).collect();
        fn root(group: &mut [usize], mut arc: usize) -> usize {
            while group[arc] != arc {
                group[arc] = group[group[arc]];
                arc = group[arc];
            }
            arc
        }
        let mut join = |a: usize, b: usize| {
            let (a, b) = (root(&mut group, a), root(&mut group, b));
            group[a.max(b)] = a.min(b);
        };
        for &a in &transition.shared {
            for &b in &transition.shared {
                if a < b && transition.inputs[a].0 == transition.inputs[b].0 {
                    join(a, b);
                }
            }
        }
        for pin in &transition.pins {
            join(pin.arc, pin.from);
        }
        for asked in &transition.asked {
            let mut arcs = asked.arcs();
            if let Some(first) = arcs.next() {
                arcs.for_each(|arc| join(first, arc));
            }
        }
        let mut groups: Vec<(usize, Vec<usize>)> = Vec::new();
        for &arc in &order {
            let at = root(&mut group, arc);
            match groups.iter_mut().find(|(root, _)| *root == at) {
                Some((_, members)) => members.push(arc),
                None => groups.push((at, vec![arc])),
            }
        }
        groups.into_iter().map(|(_, members)| members).collect()
    }

    /// Tries `group[depth..]` in turn, each arc's candidates oldest first,
    /// and asks each guard of `asked_at` at the depth of the last arc it
    /// names once that arc has chosen: true with the first choice every
    /// guard passes in `chosen`.
    fn dfs(
        &self,
        group: &[usize],
        depth: usize,
        chosen: &mut [Option<Chosen>],
        asked_at: &[Vec<&Asked>],
    ) -> bool {
        let Some(&arc) = group.get(depth) else {
            return true;
        };
        for candidate in self.candidates(arc, chosen, false) {
            chosen[arc] = Some(candidate);
            if asked_at[depth]
                .iter()
                .all(|asked| self.passes(asked, chosen))
                && self.dfs(group, depth + 1, chosen, asked_at)
            {
                return true;
            }
        }
        chosen[arc] = None;
        false
    }

    /// The candidates of one arc, given what the arcs before it chose:
    /// the first alone with `first`, else every one in the search's order.
    fn candidates(&self, arc: usize, chosen: &[Option<Chosen>], first: bool) -> Candidates {
        let transition = self.transition;
        let (place, kind) = transition.inputs[arc];
        let filter = transition.filters[arc].as_ref();
        let Some(slot) = slot_of(self.places, place) else {
            return Candidates::none();
        };
        let busy = self.busy.for_arc(kind, Some(slot));
        let aside = self.aside_in(place);
        let n = match kind.count {
            Count::All { at_least } => {
                // A reset arc waited above for busy tokens; a survey arc
                // passes them over here.
                let all = free_matches(
                    self.places,
                    self.params,
                    self.index,
                    place,
                    filter,
                    busy,
                    &aside,
                    usize::MAX,
                );
                if all.len() < at_least as usize {
                    return Candidates::none();
                }
                return Candidates::list(vec![Chosen::Many(all)]);
            }
            Count::Number(n) => n as usize,
        };
        let mut resolved = resolve(filter, self.params);
        // The later arc of a `same_key` equals the earlier arc's value.
        for pin in transition.pins.iter().filter(|pin| pin.arc == arc) {
            let Some(Some(Chosen::One(at, _))) = chosen.get(pin.from) else {
                return Candidates::none();
            };
            let Some(from) = slot_of(self.places, transition.inputs[pin.from].0) else {
                return Candidates::none();
            };
            let value = keys_or_none(from, &*from.tokens[*at].1)
                .get(&pin.from_key)
                .cloned();
            resolved.pin(&pin.key, value);
        }
        // The positions arcs before it chose on the same place.
        let taken: Vec<&Chosen> = chosen
            .iter()
            .enumerate()
            .filter(|&(other, _)| other != arc && transition.inputs[other].0 == place)
            .filter_map(|(_, chosen)| chosen.as_ref())
            .collect();
        if first && n == 1 && taken.is_empty() && aside.is_empty() {
            return Candidates::list(
                first_free_resolved(self.places, self.index, place, &resolved, busy)
                    .map(|(at, token)| Chosen::One(at, token))
                    .into_iter()
                    .collect(),
            );
        }
        let free = all_resolved(self.places, self.index, place, &resolved).filter(|&(at, _)| {
            !taken.iter().any(|chosen| chosen.holds(at))
                && !aside.contains(&at)
                && busy.is_none_or(|busy| !busy.holds(slot, at))
        });
        if n == 1 {
            let free = free.map(|(at, token)| Chosen::One(at, token));
            return Candidates::list(if first {
                free.take(1).collect()
            } else {
                free.collect()
            });
        }
        let free: Vec<(usize, TokenId)> = if first {
            free.take(n).collect()
        } else {
            free.collect()
        };
        Candidates::sets(free, n)
    }

    /// The positions set aside in `place`.
    fn aside_in(&self, place: PlaceId) -> Vec<usize> {
        self.aside
            .iter()
            .filter(|&&(at_place, _)| at_place == place)
            .map(|&(_, at)| at)
            .collect()
    }

    /// Whether a designer's guard passes what the arcs it names chose and
    /// the parameters it names as they stand.
    fn passes(&self, asked: &Asked, chosen: &[Option<Chosen>]) -> bool {
        let inputs = handed(
            self.places,
            self.params,
            self.transition,
            &asked.inputs,
            |arc| chosen[arc].as_ref(),
        );
        asked.function.passes(&inputs)
    }
}

/// What a designer's function of a transition's inputs is handed, one per
/// name it asks for, `asked`: each arc's tokens as `chosen` says the arc
/// chose them, and each parameter's value as it stands. A guard's, asked
/// as the search goes, and a priority's, asked of a binding found.
pub(crate) fn handed<'a, 'c>(
    places: &'a [PlaceSlot],
    params: &'a [ParamSlot],
    transition: &TransitionSlot,
    asked: &[AskedInput],
    chosen: impl Fn(usize) -> Option<&'c Chosen>,
) -> Vec<GuardInput<'a>> {
    let token = |arc: usize, at: usize| -> &'a dyn Any {
        let slot = slot_of(places, transition.inputs[arc].0)
            .expect("a chosen token's place is in the net");
        &*slot.tokens[at].1
    };
    asked
        .iter()
        .map(|input| match input {
            AskedInput::Arc(arc) => match chosen(*arc) {
                Some(Chosen::One(at, _)) => GuardInput::One(token(*arc, *at)),
                Some(Chosen::Many(list)) => {
                    GuardInput::Many(list.iter().map(|&(at, _)| token(*arc, at)).collect())
                }
                _ => unreachable!("a function is asked once every arc it names chose"),
            },
            AskedInput::Param(name) => GuardInput::One(
                &*param_slot(params, name)
                    .expect("the build checked the net has the parameter")
                    .value,
            ),
        })
        .collect()
}

/// The candidates of one arc, in the search's order: a list, or the sets
/// of `n` of a list of tokens in lexicographic order of arrival, made one
/// at a time, since there may be very many.
struct Candidates {
    list: std::vec::IntoIter<Chosen>,
    sets: Option<Sets>,
}

/// The sets of `n` positions of `tokens`, in lexicographic order.
struct Sets {
    tokens: Vec<(usize, TokenId)>,
    /// The next set, by index into `tokens`; `None` once every set was
    /// made.
    next: Option<Vec<usize>>,
}

impl Candidates {
    fn none() -> Candidates {
        Candidates::list(Vec::new())
    }

    fn list(list: Vec<Chosen>) -> Candidates {
        Candidates {
            list: list.into_iter(),
            sets: None,
        }
    }

    fn sets(tokens: Vec<(usize, TokenId)>, n: usize) -> Candidates {
        let next = (tokens.len() >= n).then(|| (0..n).collect());
        Candidates {
            list: Vec::new().into_iter(),
            sets: Some(Sets { tokens, next }),
        }
    }
}

impl Iterator for Candidates {
    type Item = Chosen;

    fn next(&mut self) -> Option<Chosen> {
        let Some(sets) = &mut self.sets else {
            return self.list.next();
        };
        let set = sets.next.take()?;
        let chosen = Chosen::Many(set.iter().map(|&at| sets.tokens[at]).collect());
        // The next set: the last index that can move on does, and those
        // after it follow it.
        let (len, n) = (sets.tokens.len(), set.len());
        let mut next = set;
        if let Some(i) = (0..n).rev().find(|&i| next[i] < len - n + i) {
            next[i] += 1;
            for j in i + 1..n {
                next[j] = next[j - 1] + 1;
            }
            sets.next = Some(next);
        }
        Some(chosen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(n: u64) -> (usize, TokenId) {
        (n as usize, TokenId(n))
    }

    #[test]
    fn the_sets_of_a_weight_come_in_lexicographic_order_of_arrival() {
        let sets: Vec<Vec<usize>> = Candidates::sets((0..4).map(token).collect(), 2)
            .map(|chosen| chosen.positions())
            .collect();
        assert_eq!(
            sets,
            [[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3]],
            "the two oldest first"
        );
        assert_eq!(Candidates::sets((0..1).map(token).collect(), 2).count(), 0);
        assert_eq!(Candidates::sets((0..3).map(token).collect(), 3).count(), 1);
    }
}
