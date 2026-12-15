//! Arcs that share a place: two or more input arcs of one transition on
//! one place, each taking tokens of its own (DESIGN §4.4).
//!
//! # Which arcs may
//!
//! The arcs that take a number of tokens: [`TakeArc`](crate::TakeArc)s,
//! with filters and [lists](crate::TakeArc::list_of) or not, in any mix. Two
//! oxygen radicals taken from one place by two take arcs make one molecule,
//! and the transition is enabled only while the place holds two; from a
//! ballroom, one arc filtered by role takes a lady and another a gentleman,
//! enabled only while the ballroom holds one of each, and the two never
//! take the same token. An [`InhibitorArc`](crate::InhibitorArc) takes no
//! token and chooses none, so it may share a place with any arc, and is no
//! shared arc here.
//!
//! Every other kind beside another arc on its place is refused when the
//! net is built ([`check`], [`BuildError::ArcCannotSharePlace`]): a read
//! arc lends the body a token where it lies, a survey arc lends every
//! token, and a reset arc takes every token, each a token another arc of
//! the same firing may take. An arc a
//! [`Guard::same_key`](crate::Guard::same_key) names is refused on a
//! shared place as well.
//!
//! # Which tokens
//!
//! The [search](crate::search) chooses them: a token an earlier arc chose
//! is not a candidate for a later one, and when a later arc finds none the
//! search goes back and tries the earlier arc's next candidate. Of an
//! electrician who is also a supervisor and one who is not, a take filtered
//! to electricians and then one filtered to supervisors are enabled
//! together, the first taking the second token.

use std::collections::HashMap;

use crate::error::BuildError;
use crate::ids::PlaceId;
use crate::place::PlaceSlot;
use crate::transition::TransitionSlot;

/// The input arcs of a transition whose place another of its input arcs
/// reads, in arc order, inhibitor arcs left out on both sides: what
/// [`TransitionSlot::shared`] holds. Empty when every arc that chooses
/// tokens reads a place of its own.
pub(crate) fn shared_arcs(inputs: &[(PlaceId, crate::arc::ArcKind)]) -> Vec<usize> {
    let mut arcs_on: HashMap<PlaceId, usize> = HashMap::with_capacity(inputs.len());
    for (place, _) in inputs.iter().filter(|(_, kind)| !kind.inhibits()) {
        *arcs_on.entry(*place).or_default() += 1;
    }
    inputs
        .iter()
        .enumerate()
        .filter(|(_, (place, kind))| !kind.inhibits() && arcs_on[place] > 1)
        .map(|(arc, _)| arc)
        .collect()
}

/// Refuses a transition that reads one place through two or more arcs of
/// which one cannot share it: [`BuildError::ArcCannotSharePlace`] for the
/// first place in arc order that a second arc reads, naming the first
/// kind there that is not a take arc.
pub(crate) fn check(transition: &TransitionSlot, places: &[PlaceSlot]) -> Result<(), BuildError> {
    for &arc in &transition.shared {
        let (place, _) = transition.inputs[arc];
        if let Some(&(_, kind)) = transition
            .inputs
            .iter()
            .find(|(other, kind)| *other == place && !kind.inhibits() && !kind.takes_a_number())
        {
            return Err(BuildError::ArcCannotSharePlace {
                transition: transition.name.clone(),
                place: places[place.0 as usize].meta.name.clone(),
                kind,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arc::{ArcKind, Count, Does};
    use crate::deep::Busy;
    use crate::ids::TokenId;
    use crate::search::{Chosen, search_setting_aside};
    use crate::test_support::Waiting;
    use crate::{Filter, Lent, NamedArc, Net, NetBuilder, PlaceRef, TakeArc};

    #[derive(Debug, Clone, PartialEq)]
    struct Dancer {
        name: &'static str,
        role: &'static str,
    }

    fn dancer(name: &'static str, role: &'static str) -> Dancer {
        Dancer { name, role }
    }

    fn role(role: &str) -> Filter {
        Filter::equal("role", role)
    }

    /// A ballroom of dancers keyed by role, and a transition `Pair` that
    /// takes through `arcs`.
    fn ballroom(
        seed: &[Dancer],
        arcs: impl FnOnce(PlaceRef<Dancer>) -> (NamedArc<TakeArc<Dancer>>, NamedArc<TakeArc<Dancer>>),
    ) -> (Net, PlaceRef<Dancer>) {
        let mut b = NetBuilder::new();
        let hall = b.place::<Dancer>("Ballroom");
        let floor = b.place::<(Dancer, Dancer)>("Floor");
        b.key(hall, "role", |d: &Dancer| d.role);
        b.seed(hall, seed.iter().cloned());
        b.transition(
            "Pair",
            arcs(hall),
            (floor.named("floor"),),
            |a: Lent<Dancer>, c: Lent<Dancer>| (((*a).clone(), (*c).clone()),),
        );
        (b.build().unwrap(), hall)
    }

    #[test]
    fn the_shared_arcs_are_those_on_a_place_another_arc_reads() {
        let (a, c, d) = (PlaceId(0), PlaceId(1), PlaceId(2));
        let take = ArcKind {
            does: Does::Take,
            count: Count::One,
        };
        assert!(shared_arcs(&[(a, take), (c, take)]).is_empty());
        assert_eq!(
            shared_arcs(&[(a, take), (c, take), (a, take), (d, take), (c, take)]),
            [0, 1, 2, 4]
        );
    }

    /// Each arc chooses past the tokens the arcs before it chose, through
    /// the index or by reading on, and the index stays right as the tokens
    /// leave from the middle and come back to the front.
    #[test]
    fn a_shared_choice_skips_what_an_earlier_arc_chose_and_the_index_follows() {
        // Every dancer has a role: a filter that accepts any of them, and
        // is not answered by the index.
        let any = Filter::present("role");
        let seed = [
            dancer("Ada", "lady"),
            dancer("Ben", "gentleman"),
            dancer("Cleo", "lady"),
            dancer("Dan", "gentleman"),
        ];
        let (mut net, hall) = ballroom(&seed, |hall| {
            (
                TakeArc::new(hall).filter(role("lady")).named("hall"),
                TakeArc::new(hall).filter(any.clone()).named("hall_2"),
            )
        });
        let ids: Vec<TokenId> = net.tokens(hall.id()).map(|(id, _)| id).collect();
        assert_eq!(
            found(&net),
            Some(vec![Chosen::One(0, ids[0]), Chosen::One(1, ids[1])]),
            "the first lady, then the first dancer she leaves"
        );
        net.step_one().unwrap();
        net.index_agrees().unwrap();
        assert_eq!(
            found(&net),
            Some(vec![Chosen::One(0, ids[2]), Chosen::One(1, ids[3])])
        );
        net.step_one().unwrap();
        net.index_agrees().unwrap();
        assert_eq!(net.count(hall.id()), 0);
        assert_eq!(found(&net), None);
    }

    /// The binding the search finds for the net's first transition.
    fn found(net: &Net) -> Option<Vec<Chosen>> {
        search_setting_aside(
            &net.places,
            &net.params,
            &net.index,
            &net.transitions[0],
            Busy::enabling(),
            (&[], &[]),
        )
    }

    /// Of an electrician who is also a supervisor, and older, and one who
    /// is not, a take filtered to electricians and then one filtered to
    /// supervisors are enabled: the first arc gives up the older for the
    /// second, where a greedy choice would leave the transition waiting.
    #[test]
    fn a_later_arc_that_finds_nothing_sends_the_search_back() {
        let mut b = NetBuilder::new();
        let crew = b.place::<(&'static str, bool)>("Crew");
        let team = b.place::<(&'static str, &'static str)>("Team");
        b.key(crew, "electrician", |_: &(&'static str, bool)| true);
        b.key(crew, "supervisor", |worker: &(&'static str, bool)| worker.1);
        b.seed(crew, [("Ada", true), ("Ben", false)]);
        let wire = b
            .transition(
                "Wire",
                (
                    TakeArc::new(crew)
                        .filter(Filter::equal("electrician", true))
                        .named("electrician"),
                    TakeArc::new(crew)
                        .filter(Filter::equal("supervisor", true))
                        .named("supervisor"),
                ),
                (team.named("team"),),
                |electrician: Lent<(&'static str, bool)>,
                 supervisor: Lent<(&'static str, bool)>| {
                    ((electrician.0, supervisor.0),)
                },
            )
            .id();
        let mut net = b.build().unwrap();
        let ids: Vec<TokenId> = net.tokens(crew.id()).map(|(id, _)| id).collect();
        assert_eq!(
            found(&net),
            Some(vec![Chosen::One(1, ids[1]), Chosen::One(0, ids[0])])
        );
        net.fire_and_wait(wire).unwrap();
        let (token, _) = net.tokens(team.id()).next().unwrap();
        assert_eq!(net.token(team.id(), token), Some(&("Ben", "Ada")));
        net.index_agrees().unwrap();
    }
}
