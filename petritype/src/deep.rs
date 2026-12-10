//! Deep concurrent firing: how the concurrent driver reaches the nets inside
//! a net, launches their firings beside the outer net's, and lands each one
//! where it was launched (DESIGN §13, since 0.4.0).
//!
//! The driver keeps, for each firing it hands to a worker, the *way* down
//! to the net that launched it: one [`Level`] per net on the way, each the
//! [`PathStep`] a failure's path names it by and the net's own id, which
//! tells apart two nets of one name in one token. A completion lands by its
//! way, and what each net on the way logged is lifted into the net around
//! it on the way back up, as a deep step lifts it.
//!
//! The nets on such a way are reached here directly, as a deep step reaches
//! them, and not through [`Net::nested_scope`] or [`Net::subnet_scope`]:
//! their firings are their own moves, which the rules on encapsulated nets do not
//! stand in the way of (DESIGN §6.9).
//!
//! A token whose nets have a firing of the driver in flight, at any depth,
//! is *busy* ([`Busy`]) until every one of them has landed: a take or a
//! read arc passes it over, and a reset arc, which takes
//! every token of its place, waits for it, so that the way stays good and
//! the nets in flight are never handed to a body or held by a reader. A
//! firable transition that waits so on any arc that needs its token free,
//! one that takes or reads, holds the nets of its binding's tokens still
//! ([`NetHeld`](crate::NetHeld)): they launch nothing until it has been
//! offered to the selector. A token a firing reads is passed over the
//! other way: its nets launch nothing while it is held.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use crate::arc::ArcKind;
use crate::error::PathStep;
use crate::event::Event;
use crate::ids::{NetId, PlaceId, TokenId, TransitionId};
use crate::nested::{At, Member, Stepping};
use crate::net::Net;
use crate::observe::Lifted;
use crate::place::{PlaceSlot, exclusive, is_read};

/// One level of the way down to a net inside another: the step a path
/// names it by, and the net's own id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Level {
    /// The place, and for a token's net the token and the net's name.
    pub(crate) step: PathStep,
    /// The id of the net this step leads to.
    pub(crate) id: NetId,
}

/// The way down from the net a driver runs to one of the nets inside it,
/// outer to inner; empty for the net itself.
pub(crate) type Way = Vec<Level>;

/// A way taken apart into the two lists a failure carries:
/// [`FiringFailed::path`](crate::FiringFailed::path) and
/// [`FiringFailed::nested_ids`](crate::FiringFailed::nested_ids).
pub(crate) fn split(way: &[Level]) -> (Vec<PathStep>, Vec<NetId>) {
    way.iter()
        .map(|level| (level.step.clone(), level.id))
        .unzip()
}

/// A firing in flight inside a net, as [`Net::first_in_flight_deep`] finds
/// it: the way down to its net, that net's id, and its transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InFlightInside {
    pub(crate) path: Vec<PathStep>,
    pub(crate) net: NetId,
    pub(crate) transition: TransitionId,
    pub(crate) name: String,
}

/// What makes a token in its place *busy* for an arc, which passes it over
/// as if it were not there, by the question the search is asked.
///
/// For whether a transition is enabled ([`enabling`](Busy::enabling))
/// nothing is busy: a token being read, or one whose nets have a firing in
/// flight, is in its place. For whether it can launch now, and for the
/// binding a launch takes ([`launching`](Busy::launching)), an arc that
/// takes passes over a token being read ([`is_read`]), choosing the oldest
/// free token instead, and an arc that takes or reads passes over a token
/// that carries a net with a firing in flight, at any depth, whoever
/// launched it (since round 7a of stage 2; until then only the concurrent
/// driver's own firings counted, and only there). A reset arc
/// ([`ArcKind::takes_every`]) waits until no token it would take is busy
/// ([`any_in`](Busy::any_in)). The concurrent driver holds still the nets
/// of a firable transition that waits for nets in flight on an arc that
/// needs its token free, one that takes or reads
/// ([`Holds`], [`nets`](Busy::nets)). An inhibitor arc counts every
/// token, busy or not.
///
/// The firings in flight in a carried net are looked for only on a place
/// that holds nets, one walk of the carried nets per token asked about.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Busy {
    /// Whether an arc that takes passes over a token being read.
    reads: bool,
    /// Whether an arc that takes or reads passes over a token whose nets
    /// have a firing in flight.
    nets: bool,
}

impl Busy {
    /// For whether a transition is enabled: every token is in its place.
    pub(crate) fn enabling() -> Busy {
        Busy {
            reads: false,
            nets: false,
        }
    }

    /// For whether a transition can launch now, and for the binding a
    /// launch takes.
    pub(crate) fn launching() -> Busy {
        Busy {
            reads: true,
            nets: true,
        }
    }

    /// The tokens whose nets have a firing in flight alone: what a firable
    /// transition that the concurrent driver holds nets still for waits
    /// for.
    pub(crate) fn nets() -> Busy {
        Busy {
            reads: false,
            nets: true,
        }
    }

    /// This, for an arc of `kind` on the place `slot` holds the tokens of:
    /// `None`, so that every token may be chosen, for an inhibitor arc, and
    /// when the arc passes over nothing there. A place that holds no nets
    /// is never asked about firings in flight.
    pub(crate) fn for_arc(self, kind: ArcKind, slot: Option<&PlaceSlot>) -> Option<Busy> {
        if kind.inhibits() {
            return None;
        }
        let reads = self.reads && kind.consumes();
        let nets = self.nets && slot.is_some_and(|slot| slot.meta.nested.is_some());
        (reads || nets).then_some(Busy { reads, nets })
    }

    /// Whether the token at `at` of `slot` is busy: being read, for an arc
    /// that passes over such tokens, or carrying a net with a firing in
    /// flight, at any depth.
    pub(crate) fn holds(self, slot: &PlaceSlot, at: usize) -> bool {
        let Some((_, value)) = slot.tokens.get(at) else {
            return false;
        };
        if self.reads && is_read(value) {
            return true;
        }
        let (true, Some(nested)) = (self.nets, slot.meta.nested) else {
            return false;
        };
        let value: &dyn Any = &**value;
        (nested.nets)(value)
            .iter()
            .any(|(_, net)| net.has_in_flight_deep())
    }

    /// Whether `busy`, already given for its arc, holds any token of
    /// `slot`: what holds a reset arc back.
    pub(crate) fn any_in(busy: Option<Busy>, slot: &PlaceSlot) -> bool {
        busy.is_some_and(|busy| (0..slot.tokens.len()).any(|at| busy.holds(slot, at)))
    }
}

/// One net's round, as a pass of the concurrent driver takes it: the
/// members of its inner-first places, then its ring, from where the cursor
/// says, the net's own turn among them. The outer-first members are asked
/// for afresh once the ring has gone ([`Net::outer_first`]), since the net's
/// own turn may have moved the tokens they ride in.
pub(crate) struct Round {
    /// The nets in the inner-first places, in walk order.
    pub(crate) inner_first: Vec<Member>,
    /// The ring: the take-turns members after the cursor, the net's own
    /// turn, then the rest.
    pub(crate) ring: Vec<Turn>,
}

/// One turn of a [`Round`]'s ring.
pub(crate) enum Turn {
    /// The net's own: a launch sweep of its transitions.
    Own,
    /// A take-turns member's: a round of that net.
    Member(Member),
}

impl Net {
    /// This net's [`Round`] as it stands, the ring in the order a deep step
    /// takes it ([`Stepping`]).
    pub(crate) fn round(&self) -> Round {
        let members = self.members();
        let ring: Vec<Member> = members
            .iter()
            .copied()
            .filter(|member| member.stepping == Stepping::TakeTurns)
            .collect();
        let start = self.ring_start(&ring);
        let mut turns: Vec<Turn> = ring[start..].iter().copied().map(Turn::Member).collect();
        turns.push(Turn::Own);
        turns.extend(ring[..start].iter().copied().map(Turn::Member));
        Round {
            inner_first: members
                .into_iter()
                .filter(|member| member.stepping == Stepping::InnerFirst)
                .collect(),
            ring: turns,
        }
    }

    /// The members of this net's outer-first places, in walk order, as they
    /// stand.
    pub(crate) fn outer_first(&self) -> Vec<Member> {
        self.members()
            .into_iter()
            .filter(|member| member.stepping == Stepping::OuterFirst)
            .collect()
    }

    /// Whether a transition of this net is in flight, whoever launched it.
    pub(crate) fn has_in_flight(&self) -> bool {
        self.transitions.iter().any(|slot| slot.in_flight())
    }

    /// Whether a transition of this net, or of a net inside it at any
    /// depth, is in flight, whoever launched it: what makes a token that
    /// carries this net busy ([`Busy`]). A net that holds no nets is asked
    /// about its own transitions alone.
    pub(crate) fn has_in_flight_deep(&self) -> bool {
        self.summary().in_flight
    }

    /// The first transition in flight in this net, or else in a net inside
    /// it, in walk order, at any depth: the way down to its net, empty for
    /// this one, that net's id, and the transition with its name.
    pub(crate) fn first_in_flight_deep(&self) -> Option<InFlightInside> {
        if let Some(index) = self.transitions.iter().position(|slot| slot.in_flight()) {
            return Some(InFlightInside {
                path: Vec::new(),
                net: self.id,
                transition: TransitionId(index as u32),
                name: self.transitions[index].name.clone(),
            });
        }
        if !self.holds_nets {
            return None;
        }
        for (index, slot) in self.places.iter().enumerate() {
            // A window's tokens are its subnet's, and found there.
            if slot.meta.window.is_some() {
                continue;
            }
            let place = PlaceId(index as u32);
            if let Some(subnet) = &slot.subnet {
                if let Some(mut found) = subnet.net.first_in_flight_deep() {
                    found.path.insert(0, PathStep::Subnet { place });
                    return Some(found);
                }
                continue;
            }
            let Some(nested) = slot.meta.nested else {
                continue;
            };
            for (token, value) in &slot.tokens {
                let value: &dyn Any = &**value;
                for (name, inner) in (nested.nets)(value) {
                    if let Some(mut found) = inner.first_in_flight_deep() {
                        let step = PathStep::Token {
                            place,
                            token: *token,
                            net: name.to_owned(),
                        };
                        found.path.insert(0, step);
                        return Some(found);
                    }
                }
            }
        }
        None
    }

    /// Calls `f` with the net a member names, mutably, and the level that
    /// leads to it, lent what this net lends it to observe it with; then
    /// lifts what that net had to tell into this net, as a deep step lifts a
    /// member's firing (DESIGN §6.6, rule 1), and, if it changed, indexes
    /// its token again. On a panic of `f` too, and then the panic goes on.
    ///
    /// The member is found by its token's id and its own id, wherever the
    /// token stands now: `None`, with `f` not called, when the token or the
    /// net is no longer there, or a firing reads the token.
    pub(crate) fn within_member<R>(
        &mut self,
        member: &Member,
        f: impl FnOnce(&mut Net, Level) -> R,
    ) -> Option<R> {
        let place = PlaceId(member.place as u32);
        let At::Token { token, .. } = member.at else {
            let subnet = &mut self.places[member.place].subnet.as_deref_mut()?.net;
            if subnet.id != member.id {
                return None;
            }
            let level = Level {
                step: PathStep::Subnet { place },
                id: member.id,
            };
            subnet.set_lent(self.observation.lend(|| level.step.clone()));
            let result = catch_unwind(AssertUnwindSafe(|| f(&mut *subnet, level)));
            subnet.set_lent(None);
            let lifted = subnet.take_lifted();
            self.lift_subnet(place, member.id, lifted);
            return Some(result.unwrap_or_else(|panic| resume_unwind(panic)));
        };
        let slot = &mut self.places[member.place];
        let nested = slot.meta.nested?;
        let at = slot.position(token)?;
        let (name, result, lifted) = {
            // A token a firing reads is passed over: its nets do not run
            // while the reader holds them.
            let value = exclusive(slot.tokens.value_mut(at))?;
            let (name, inner) = (nested.nets_mut)(value)
                .into_iter()
                .find(|(_, inner)| inner.id == member.id)?;
            let name = name.to_owned();
            let level = Level {
                step: PathStep::Token {
                    place,
                    token,
                    net: name.clone(),
                },
                id: member.id,
            };
            inner.set_lent(self.observation.lend(|| level.step.clone()));
            let result = catch_unwind(AssertUnwindSafe(|| f(&mut *inner, level)));
            inner.set_lent(None);
            (name, result, inner.take_lifted())
        };
        self.lift_token(place, token, at, &name, member.id, lifted);
        Some(result.unwrap_or_else(|panic| resume_unwind(panic)))
    }

    /// Calls `f` with the net at the end of `way`, mutably, and `way`
    /// itself, each net on the way lent what the one around it lends; then,
    /// level by level on the way back up, lifts what each net had to tell
    /// into the net around it and indexes the token it rides in again, as
    /// [`within_member`](Net::within_member) does for one level. On a panic
    /// of `f` too, and then the panic goes on.
    ///
    /// Each level is found by its place, its token's id and its net's id.
    /// `Err(f)`, with `f` not called and nothing lifted, when the way no
    /// longer leads to that net, or a firing reads a token on it.
    pub(crate) fn within_way<R, F>(&mut self, way: &[Level], f: F) -> Result<R, F>
    where
        F: FnOnce(&mut Net, &[Level]) -> R,
    {
        self.down(way, way, f)
    }

    /// [`within_way`](Net::within_way), with `rest` the part of `way` still
    /// to go from this net.
    fn down<R, F>(&mut self, way: &[Level], rest: &[Level], f: F) -> Result<R, F>
    where
        F: FnOnce(&mut Net, &[Level]) -> R,
    {
        let Some((level, rest)) = rest.split_first() else {
            return Ok(f(self, way));
        };
        match level.step {
            PathStep::Subnet { place } => {
                let Some(subnet) = self
                    .places
                    .get_mut(place.0 as usize)
                    .and_then(|slot| slot.subnet.as_deref_mut())
                    .map(|subnet| &mut subnet.net)
                    .filter(|subnet| subnet.id == level.id)
                else {
                    return Err(f);
                };
                subnet.set_lent(self.observation.lend(|| level.step.clone()));
                let result = catch_unwind(AssertUnwindSafe(|| subnet.down(way, rest, f)));
                subnet.set_lent(None);
                if matches!(result, Ok(Err(_))) {
                    return result.unwrap_or_else(|panic| resume_unwind(panic));
                }
                let lifted = subnet.take_lifted();
                self.lift_subnet(place, level.id, lifted);
                result.unwrap_or_else(|panic| resume_unwind(panic))
            }
            PathStep::Token { place, token, .. } => {
                let Some(slot) = self.places.get_mut(place.0 as usize) else {
                    return Err(f);
                };
                let (Some(nested), Some(at)) = (slot.meta.nested, slot.position(token)) else {
                    return Err(f);
                };
                let (name, result, lifted) = {
                    // A token a firing reads is not reached: its nets do not
                    // run while the reader holds them.
                    let Some(value) = exclusive(slot.tokens.value_mut(at)) else {
                        return Err(f);
                    };
                    let Some((name, inner)) = (nested.nets_mut)(value)
                        .into_iter()
                        .find(|(_, inner)| inner.id == level.id)
                    else {
                        return Err(f);
                    };
                    let name = name.to_owned();
                    inner.set_lent(self.observation.lend(|| level.step.clone()));
                    let result = catch_unwind(AssertUnwindSafe(|| inner.down(way, rest, f)));
                    inner.set_lent(None);
                    if matches!(result, Ok(Err(_))) {
                        return result.unwrap_or_else(|panic| resume_unwind(panic));
                    }
                    (name, result, inner.take_lifted())
                };
                self.lift_token(place, token, at, &name, level.id, lifted);
                result.unwrap_or_else(|panic| resume_unwind(panic))
            }
        }
    }

    /// The way down to the net whose id is `id`, at any depth, passive
    /// places included: where a completion lands whose way no longer leads
    /// to its net, because the program moved the token it rides in between
    /// two rounds. `None` when the net is in no place of the tree any more.
    pub(crate) fn find_way(&self, id: NetId) -> Option<Way> {
        let mut way = Vec::new();
        self.find_into(id, &mut way).then_some(way)
    }

    /// [`find_way`](Net::find_way), from this net, `way` being the way to
    /// it: true, with `way` leading to the net, when it is found.
    fn find_into(&self, id: NetId, way: &mut Way) -> bool {
        for (index, slot) in self.places.iter().enumerate() {
            // A window's tokens are its subnet's, and found there.
            if slot.meta.window.is_some() {
                continue;
            }
            let place = PlaceId(index as u32);
            if let Some(subnet) = &slot.subnet {
                way.push(Level {
                    step: PathStep::Subnet { place },
                    id: subnet.net.id,
                });
                if subnet.net.id == id || subnet.net.find_into(id, way) {
                    return true;
                }
                way.pop();
                continue;
            }
            let Some(nested) = slot.meta.nested else {
                continue;
            };
            for (token, value) in &slot.tokens {
                let value: &dyn Any = &**value;
                for (name, inner) in (nested.nets)(value) {
                    way.push(Level {
                        step: PathStep::Token {
                            place,
                            token: *token,
                            net: name.to_owned(),
                        },
                        id: inner.id,
                    });
                    if inner.id == id || inner.find_into(id, way) {
                        return true;
                    }
                    way.pop();
                }
            }
        }
        false
    }

    /// What a subnet had to tell, lifted into this net, each event as an
    /// [`Event::Subnet`].
    pub(crate) fn lift_subnet(&mut self, place: PlaceId, nested_id: NetId, lifted: Lifted) {
        self.lift_ports(place);
        if lifted.changed() {
            self.kept.forget_summary();
        }
        self.lift_in(lifted, |event| Event::Subnet {
            place,
            nested_id,
            event: Box::new(event),
        });
    }

    /// What one of a token's nets had to tell, lifted into this net, each
    /// event as an [`Event::Nested`] under the place and the id the token
    /// has, and then, if the net changed, the token indexed again: a key
    /// may read the nets it carries (DESIGN §8.3). The events go first, so
    /// that a key function that panics loses none of them.
    fn lift_token(
        &mut self,
        place: PlaceId,
        token: TokenId,
        at: usize,
        name: &str,
        nested_id: NetId,
        lifted: Lifted,
    ) {
        if !lifted.changed() {
            return;
        }
        // A guard, a filter or a key may read the token's nets.
        self.touch(place);
        // An observer that panics as they are told does so once the token
        // is indexed again.
        let ((), panicked) = self.keeping_panics(|net| {
            net.lift_in(lifted, |event| Event::Nested {
                place,
                token,
                net: name.to_owned(),
                nested_id,
                event: Box::new(event),
            });
        });
        let slot = &self.places[place.0 as usize];
        if slot.meta.keys.is_some() {
            self.index.forget(
                &slot.meta,
                place,
                slot.tokens.arrival_at(at),
                &*slot.tokens[at].1,
            );
        }
        if let Some(panic) = panicked {
            resume_unwind(panic);
        }
    }
}
