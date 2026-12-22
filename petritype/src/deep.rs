//! Deep concurrent firing: how the concurrent driver reaches the nets inside
//! a net, launches their firings beside the outer net's, and lands each one
//! where it was launched (DESIGN §13).
//!
//! The driver keeps, for each firing it hands to a worker, the *way* down
//! to the net that launched it: one [`Level`] per net on the way, each the
//! [`PathStep`] a failure's path names it by and the net's own id, which
//! stays the same while the token moves. A completion lands by its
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
//! the nets in flight are never handed to a transition function or held by
//! a reader. A firable transition that waits so on any arc that needs its
//! token free, one that takes or reads, holds the nets of its binding's
//! tokens still ([`NetHeld`](crate::NetHeld)): they launch nothing until it
//! has been offered to the selector, is no longer firable or waits only for
//! firings reserved. A token a firing reads is passed over the other way:
//! its nets launch nothing while it is held.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use crate::error::{KeyRefused, PathStep};
use crate::event::Event;
use crate::ids::{FiringId, NetId, PlaceId, TokenId, TransitionId};
use crate::nested::{At, Member, Stepping};
use crate::net::Net;
use crate::observe::{Lifted, Panic};
use crate::place::{PlaceSlot, exclusive, is_read};
use crate::transition::{Flight, TransitionSlot};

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

impl Level {
    /// What [`Net::leave_level`] asks of a level a call went down: the way
    /// to the net a key's failure leads down from, where that is this
    /// level's net.
    pub(crate) fn way_to(self) -> impl FnOnce(NetId) -> Option<Way> {
        move |root| (root == self.id).then(|| vec![self])
    }
}

/// `panic`, caught on the way out of the nets `into` leads to from the net
/// `outer`: a key's failure ([`KeyRefused`]) that leads down from one of
/// them has the way put in front of its own; any other panic is as it was.
pub(crate) fn one_level_out(
    panic: Panic,
    into: impl FnOnce(NetId) -> Option<Way>,
    outer: NetId,
) -> Panic {
    match panic.downcast::<KeyRefused>() {
        Ok(refused) => match into(refused.root()) {
            Some(way) => Box::new(refused.along(&way, outer)),
            None => refused,
        },
        Err(panic) => panic,
    }
}

/// Keeps `refused`, a key's failure further out than what `first` keeps:
/// the first kept goes on, a key's failure first with this one beside it
/// ([`KeyRefused::also`]); any other first with this one logged.
pub(crate) fn keep_key(first: &mut Option<Panic>, refused: KeyRefused) {
    match first {
        None => *first = Some(Box::new(refused)),
        Some(kept) => match kept.downcast_mut::<KeyRefused>() {
            Some(inner) => inner.beside(refused),
            None => logged_beside(&refused),
        },
    }
}

/// Keeps `later`, a panic met after what `first` keeps: a key's failure as
/// [`keep_key`] keeps it; any other only where nothing is kept, an
/// observer's being logged as it is met.
pub(crate) fn keep_panic(first: &mut Option<Panic>, later: Panic) {
    match later.downcast::<KeyRefused>() {
        Ok(refused) => keep_key(first, *refused),
        Err(later) => {
            first.get_or_insert(later);
        }
    }
}

/// Logs a key's failure that goes on with no call: the call that made the
/// change failed of its own, and that goes on.
pub(crate) fn logged_beside(refused: &KeyRefused) {
    log::warn!(
        "the keys of a token whose net changed could not be worked out again, beside a \
         failure of the call that changed it, which goes on: {refused}"
    );
}

/// A way taken apart into the two lists a failure carries:
/// [`FiringFailed::path`](crate::FiringFailed::path) and
/// [`FiringFailed::nested_ids`](crate::FiringFailed::nested_ids).
pub(crate) fn split(way: &[Level]) -> (Vec<PathStep>, Vec<NetId>) {
    way.iter()
        .map(|level| (level.step.clone(), level.id))
        .unzip()
}

/// A firing in flight or reserved inside a net, as
/// [`Net::first_in_flight_deep`] and [`Net::first_reserved_deep`] find it:
/// the way down to its net, that net's id and its name in a message, its
/// transition, and the firing itself, its transition's first so found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FiringInside {
    pub(crate) path: Vec<PathStep>,
    pub(crate) net: NetId,
    pub(crate) net_name: String,
    pub(crate) transition: TransitionId,
    pub(crate) name: String,
    pub(crate) firing: FiringId,
}

/// What makes a token in its place *busy* for an arc, which passes it over
/// as if it were not there, by the question the search is asked.
///
/// For whether a transition is enabled ([`enabling`](Busy::enabling))
/// nothing is busy: a token being read, or one whose nets have a firing in
/// flight or reserved, is in its place. For whether it can launch now, and
/// for the binding a launch takes ([`launching`](Busy::launching)), an arc
/// that takes passes over a token being read ([`is_read`]), choosing the
/// oldest free token instead; an arc that takes or reads passes over a
/// token that carries a net with a firing in flight, at any depth, whoever
/// launched it; and an arc that takes, unless every token it takes is passed
/// on ([`TransitionSlot::whole`]) or it cancels what is reserved
/// ([`TransitionSlot::cancels_reserved`]), passes over one that carries a net
/// with a firing reserved, at any depth, so that the reservation is never
/// taken out of the tree. A reset arc
/// ([`ArcKind::takes_every`](crate::arc::ArcKind::takes_every)) waits until no token it
/// would take is busy ([`any_in`](Busy::any_in)). The concurrent driver holds
/// still the nets of a firable transition that waits for nets in flight on an
/// arc that needs its token free, one that takes or reads ([`Holds`],
/// [`nets`](Busy::nets)); a reservation holds nothing still. An inhibitor arc
/// counts every token, busy or not.
///
/// What is in flight or reserved in a carried net is read from that net's
/// kept summary, only on a place that holds nets, one look per net a token
/// asked about carries.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Busy {
    /// Whether an arc that takes passes over a token being read.
    reads: bool,
    /// Whether an arc that takes or reads passes over a token whose nets
    /// have a firing in flight.
    nets: bool,
    /// Whether it also passes over a token whose nets have a firing
    /// reserved: for an arc that takes and does not pass on every token it
    /// takes.
    reserved: bool,
}

impl Busy {
    /// For whether a transition is enabled: every token is in its place.
    pub(crate) fn enabling() -> Busy {
        Busy {
            reads: false,
            nets: false,
            reserved: false,
        }
    }

    /// For whether a transition can launch now, and for the binding a
    /// launch takes.
    pub(crate) fn launching() -> Busy {
        Busy {
            reads: true,
            nets: true,
            reserved: true,
        }
    }

    /// The tokens whose nets have a firing in flight alone: what a firable
    /// transition that the concurrent driver holds nets still for waits
    /// for. A reservation holds nothing still.
    pub(crate) fn nets() -> Busy {
        Busy {
            reads: false,
            nets: true,
            reserved: false,
        }
    }

    /// Whether it passes over no token: the search that counts every token
    /// in its place, busy or not, for whether a transition is enabled.
    pub(crate) fn counts_every_token(self) -> bool {
        !self.reads && !self.nets && !self.reserved
    }

    /// This, for the input arc at `arc` of `transition` on the place `slot`
    /// holds the tokens of: `None`, so that every token may be chosen, for
    /// an inhibitor arc, and when the arc passes over nothing there. A place
    /// that holds no nets is never asked about firings in flight or
    /// reserved.
    pub(crate) fn for_arc(
        self,
        transition: &TransitionSlot,
        arc: usize,
        slot: Option<&PlaceSlot>,
    ) -> Option<Busy> {
        let (_, kind) = transition.inputs[arc];
        if kind.inhibits() {
            return None;
        }
        let reads = self.reads && kind.consumes();
        let nets = self.nets && slot.is_some_and(|slot| slot.meta.nested.is_some());
        // An arc whose tokens are all passed on, or that cancels what is
        // reserved, is not held back by a reservation.
        let through = transition.whole.get(arc).copied().unwrap_or(false)
            || transition
                .cancels_reserved
                .get(arc)
                .copied()
                .unwrap_or(false);
        let reserved = nets && self.reserved && kind.consumes() && !through;
        (reads || nets).then_some(Busy {
            reads,
            nets,
            reserved,
        })
    }

    /// Whether the token at `at` of `slot` is busy: being read, for an arc
    /// that passes over such tokens, or carrying a net with a firing in
    /// flight, at any depth, or one reserved, for an arc that passes over
    /// those.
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
            .any(|(_, net)| net.is_busy_carried(self.reserved))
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
    /// depth, is in flight, whoever launched it, or, with `reserved`, has a
    /// firing reserved or between tries: what makes a token that carries
    /// this net busy ([`Busy`]). Read from the net's kept summary.
    pub(crate) fn is_busy_carried(&self, reserved: bool) -> bool {
        let summary = self.summary();
        summary.in_flight || (reserved && summary.waiting() > 0)
    }

    /// The first transition in flight in this net, or else in a net inside
    /// it, in walk order, at any depth: the way down to its net, empty for
    /// this one, that net's id, and the transition with its name.
    pub(crate) fn first_in_flight_deep(&self) -> Option<FiringInside> {
        self.first_deep(&|flight: &Flight| !flight.is_waiting())
    }

    /// [`first_in_flight_deep`](Net::first_in_flight_deep) for a firing
    /// reserved: in this net the first transition, in declaration order,
    /// with a firing reserved, else the first such in a net inside it, in
    /// walk order. A net with nothing reserved in its tree, as its kept
    /// summary says, is not walked.
    pub(crate) fn first_reserved_deep(&self) -> Option<FiringInside> {
        if self.summary().waiting() == 0 {
            return None;
        }
        self.first_deep(&|flight: &Flight| flight.is_waiting())
    }

    /// The first transition, in declaration order, with a firing `found`
    /// picks, in this net or else in a net inside it, in walk order, at any
    /// depth, with its first such firing, in the order it keeps them.
    fn first_deep(&self, found: &dyn Fn(&Flight) -> bool) -> Option<FiringInside> {
        let own = self
            .transitions
            .iter()
            .enumerate()
            .find_map(|(index, slot)| {
                Some((index, slot.flights.iter().find(|flight| found(flight))?.id))
            });
        if let Some((index, firing)) = own {
            return Some(FiringInside {
                path: Vec::new(),
                net: self.id,
                net_name: self.display_name(),
                transition: TransitionId::of(self.id, index),
                name: self.transitions[index].name.clone(),
                firing,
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
                if let Some(mut inside) = subnet.net.first_deep(found) {
                    inside.path.insert(0, PathStep::Subnet { place });
                    return Some(inside);
                }
                continue;
            }
            let Some(nested) = slot.meta.nested else {
                continue;
            };
            for (token, value) in &slot.tokens {
                let value: &dyn Any = &**value;
                for (name, inner) in (nested.nets)(value) {
                    if let Some(mut inside) = inner.first_deep(found) {
                        let step = PathStep::Token {
                            place,
                            token: *token,
                            net: name.to_owned(),
                        };
                        inside.path.insert(0, step);
                        return Some(inside);
                    }
                }
            }
        }
        None
    }

    /// Calls `f` with the net a member names, mutably, and the level that
    /// leads to it, lent what this net lends it to observe it with; then
    /// lifts what that net had to tell into this net, as a deep step lifts a
    /// member's firing, and, if it changed, indexes its token again. On a
    /// panic of `f` too, and then the panic goes on.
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
            let into = level.clone();
            let result = catch_unwind(AssertUnwindSafe(|| f(&mut *subnet, level)));
            subnet.set_lent(None);
            let lifted = subnet.take_lifted();
            self.lift_subnet(place, member.id, lifted);
            return Some(self.leave_level(result, None, |_| false, into.way_to()));
        };
        let slot = &mut self.places[member.place];
        let nested = slot.meta.nested?;
        let at = slot.position(token)?;
        let (name, result, lifted, into) = {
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
            let into = level.clone();
            let result = catch_unwind(AssertUnwindSafe(|| f(&mut *inner, level)));
            inner.set_lent(None);
            (name, result, inner.take_lifted(), into)
        };
        let (keyed, told) = self.lift_token(place, token, at, &name, member.id, lifted);
        let result = self.leave_level(result, keyed, |_| false, into.way_to());
        if let Some(panic) = told {
            resume_unwind(panic);
        }
        Some(result)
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
                self.leave_level(result, None, |_| false, level.clone().way_to())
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
                let (keyed, told) = self.lift_token(place, token, at, &name, level.id, lifted);
                let result = self.leave_level(result, keyed, |_| false, level.clone().way_to());
                if let Some(panic) = told {
                    resume_unwind(panic);
                }
                result
            }
        }
    }

    /// The names a refusal words `path` with, a way down from this net:
    /// the place it leaves this net by, the net it leads to and, for a way
    /// of more than one step, the net its first step leads to. `None` for
    /// an empty way, and for one that no longer leads to a net, which the
    /// refusal then words by its ids.
    pub(crate) fn way_names(&self, path: &[PathStep]) -> Option<Box<crate::error::CarrierNames>> {
        let first = path.first()?;
        let place = self.place_name(first.place());
        let mut at: &Net = self;
        let mut carrier = None;
        for step in path {
            at = at.step_into(step)?;
            if carrier.is_none() {
                carrier = Some((at.id(), at.display_name()));
            }
        }
        Some(Box::new(crate::error::CarrierNames::new(
            place,
            (at.id(), at.display_name()),
            carrier.filter(|_| path.len() > 1),
        )))
    }

    /// The net one step of a way leads to from this net: a subnet place's
    /// subnet, or the net of that name a token carries, at rest or taken by
    /// a firing.
    pub(crate) fn step_into(&self, step: &PathStep) -> Option<&Net> {
        match step {
            PathStep::Subnet { place } => self
                .places
                .get(place.0 as usize)?
                .subnet
                .as_deref()
                .map(|subnet| &subnet.net),
            PathStep::Token { place, token, net } => {
                let slot = crate::net::slot_of(&self.places, *place)?;
                let nested = slot.meta.nested?;
                let value = slot
                    .tokens
                    .iter()
                    .find(|(id, _)| id == token)
                    .map(|(_, value)| value)
                    .or_else(|| {
                        slot.taken
                            .iter()
                            .find(|taken| taken.token == *token)
                            .map(|taken| &taken.value)
                    })?;
                let value: &dyn Any = &**value;
                (nested.nets)(value)
                    .into_iter()
                    .find(|(name, _)| name == net)
                    .map(|(_, inner)| inner)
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
    /// has, and then, if the net changed, the token's keys worked out again:
    /// a key may read the nets it carries (`rules/nets-and-tokens.md` 9). The
    /// events go first, so that a key that fails loses none of them. Gives
    /// the key's failure, for [`leave_level`](Net::leave_level), and the first
    /// panic of an observer told, to go on after it.
    pub(crate) fn lift_token(
        &mut self,
        place: PlaceId,
        token: TokenId,
        at: usize,
        name: &str,
        nested_id: NetId,
        lifted: Lifted,
    ) -> (Option<KeyRefused>, Option<Panic>) {
        if !lifted.changed() {
            return (None, None);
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
        let keyed = crate::index::rework_keys(
            &mut self.places[place.0 as usize],
            &mut self.index,
            self.id,
            place,
            at,
        );
        (keyed, panicked)
    }

    /// Leaves one level of a change of the nets inside this net, once what
    /// they had to tell is lifted (`rules/nets-and-tokens.md` 12): `result`,
    /// what the call that changed them came to, and `keyed`, the failure of
    /// a key of the token that carries them, worked out again, its way
    /// leading down from this net. `into` gives the way from this net to
    /// the net a key's failure that `result` panicked with leads down from,
    /// by that net's id, for one that came from the nets this level
    /// reached.
    ///
    /// Where a run listens, `keyed` is told to it, which ends the run as a
    /// failed firing does ([`crate::drivers`]), and the call goes on. Else
    /// a key's failure that came from inside goes on, its way put one level
    /// further out, with `keyed` beside it; or `keyed` goes on, as the
    /// payload of a panic, once the change is whole; but where the call
    /// failed of its own, a panic or a result `failed` says is its error,
    /// that goes on, and `keyed` is logged.
    pub(crate) fn leave_level<R>(
        &self,
        result: std::thread::Result<R>,
        keyed: Option<KeyRefused>,
        failed: impl FnOnce(&R) -> bool,
        into: impl FnOnce(NetId) -> Option<Way>,
    ) -> R {
        let keyed = keyed.filter(|refused| !self.tell_listeners_key(refused));
        match result {
            Ok(result) => {
                if let Some(refused) = keyed {
                    if failed(&result) {
                        logged_beside(&refused);
                    } else {
                        resume_unwind(Box::new(refused));
                    }
                }
                result
            }
            Err(panic) => {
                let mut first = Some(one_level_out(panic, into, self.id));
                if let Some(refused) = keyed {
                    keep_key(&mut first, refused);
                }
                resume_unwind(first.expect("the panic, kept"))
            }
        }
    }
}
