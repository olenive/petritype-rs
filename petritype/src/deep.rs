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
//! every token of its place, waits for it. An arc that only passes its
//! tokens on takes it all the same
//! ([`moves`](TransitionSlot::moves)): the functions inside run on, nothing
//! lands or fails in its nets until the firing that has it lets go
//! ([`Net::lands_along`]), and the driver finds the way anew where the token
//! then is. A firable transition that waits so on any arc that needs its
//! token free, one that takes or reads, holds the nets of its binding's
//! tokens still ([`NetHeld`](crate::NetHeld)): they launch nothing until it
//! has been offered to the selector, is no longer firable or waits only for
//! firings reserved or between tries. A token a firing reads is passed over
//! the other way: its nets launch nothing while it is held.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use crate::error::{KeyRefused, PathStep};
use crate::event::Event;
use crate::firing::FunctionWatch;
use crate::ids::{FiringId, NetId, PlaceId, TokenId, TransitionId};
use crate::nested::{At, Member, Stepping};
use crate::net::Net;
use crate::observe::{Lifted, Panic, resume};
use crate::place::{PlaceSlot, exclusive, is_read};
use crate::thread_limit::{Stand, Stands};
use crate::transition::{Flight, TransitionSlot, UnderWay};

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

/// Whether what is in flight in the net a way leads to lands there now
/// ([`Net::lands_along`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Along {
    /// It does: each token on the way is in its place, held by nothing.
    Lands,
    /// Not until the firing that took or reads a token on the way, or its
    /// abandoned function, lets go of it (`nets-inside-nets.md` 20).
    Held,
    /// The way leads there no more: a token on it has moved, or has left the
    /// tree.
    Astray,
}

impl Level {
    /// The level to the net `net`, whose id is `id`, of the token `token` in
    /// `place`.
    pub(crate) fn of_token(place: PlaceId, token: TokenId, net: String, id: NetId) -> Level {
        Level {
            step: PathStep::Token { place, token, net },
            id,
        }
    }

    /// An event of the net this leads to, as the net around tells it: under
    /// the subnet's place, or the place and the id the token has there.
    pub(crate) fn wrap(&self, event: Event) -> Event {
        let (nested_id, event) = (self.id, Box::new(event));
        match &self.step {
            PathStep::Subnet { place } => Event::Subnet {
                place: *place,
                nested_id,
                event,
            },
            PathStep::Token { place, token, net } => Event::Nested {
                place: *place,
                token: *token,
                net: net.clone(),
                nested_id,
                event,
            },
        }
    }

    /// What [`Net::leave_scope`] asks of a level a scope went down: the way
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

/// Keeps `refused`, a key's failure told after what `first` keeps:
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

/// A firing in flight, reserved or between tries inside a net, as
/// [`Net::first_in_flight_deep`] and [`Net::first_waiting_deep`] find it:
/// the way down to its net, that net's id and its name in a message, its
/// transition, and the firing itself, its transition's first so found, with
/// which of the three it is and whether its cancel was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FiringInside {
    pub(crate) path: Vec<PathStep>,
    pub(crate) net: NetId,
    pub(crate) net_name: String,
    pub(crate) transition: TransitionId,
    pub(crate) name: String,
    pub(crate) firing: FiringId,
    pub(crate) under_way: UnderWay,
    pub(crate) cancel_asked: bool,
}

/// What makes a token in its place *busy* for an arc, which passes it over
/// as if it were not there, by the question the search is asked.
///
/// For whether a transition is enabled ([`enabling`](Busy::enabling))
/// nothing is busy: a token being read, or one whose nets have a firing in
/// flight or reserved, is in its place. For whether it can launch now, and
/// for the binding a launch takes ([`launching`](Busy::launching)), an arc
/// that takes passes over a token being read ([`is_read`]), choosing the
/// oldest free token instead; an arc that takes or reads, but one that only
/// passes its tokens on ([`TransitionSlot::moves`]), passes over a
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
    /// The first input arc, by index, that passes over nothing, nor does any
    /// after it; `usize::MAX` where every arc passes over what it does
    /// ([`free_up_to`](Busy::free_up_to)).
    counting_from: usize,
}

impl Busy {
    /// For whether a transition is enabled: every token is in its place.
    pub(crate) fn enabling() -> Busy {
        Busy {
            reads: false,
            nets: false,
            reserved: false,
            counting_from: usize::MAX,
        }
    }

    /// For whether a transition can launch now, and for the binding a
    /// launch takes.
    pub(crate) fn launching() -> Busy {
        Busy {
            reads: true,
            nets: true,
            reserved: true,
            counting_from: usize::MAX,
        }
    }

    /// [`launching`](Busy::launching) for the input arcs up to the one at
    /// `arc`, and [`enabling`](Busy::enabling) for those after it and for
    /// the amounts the transition would take: whether the first arcs could
    /// each have free tokens, were nothing else in the way.
    pub(crate) fn free_up_to(arc: usize) -> Busy {
        Busy {
            counting_from: arc + 1,
            ..Busy::launching()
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
            counting_from: usize::MAX,
        }
    }

    /// Whether what firings read is passed over: an amount that is being read
    /// then holds back a take that leaves less, and else the take fits, as a
    /// token being read is in its place.
    pub(crate) fn passes_over_reads(self) -> bool {
        self.reads && self.counting_from == usize::MAX
    }

    /// This, for the input arc at `arc` of `transition` on the place `slot`
    /// holds the tokens of: `None`, so that every token may be chosen, for
    /// an inhibitor arc, for one that counts the tokens in use
    /// ([`free_up_to`](Busy::free_up_to)), and when the arc passes over nothing there. A place
    /// that holds no nets is never asked about firings in flight or
    /// reserved, nor is one an arc moves such tokens from
    /// ([`TransitionSlot::moves`]).
    pub(crate) fn for_arc(
        self,
        transition: &TransitionSlot,
        arc: usize,
        slot: Option<&PlaceSlot>,
    ) -> Option<Busy> {
        let (_, kind) = transition.inputs[arc];
        if kind.inhibits() || arc >= self.counting_from {
            return None;
        }
        let reads = self.reads && kind.consumes();
        let nets = self.nets
            && slot.is_some_and(|slot| slot.meta.nested.is_some())
            && !transition.moves(arc);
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
            counting_from: usize::MAX,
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
    /// that waits, reserved or between tries: in this net the first
    /// transition, in declaration order, with one, else the first such in a
    /// net inside it, in walk order. A net with none in its tree, as its
    /// kept summary says, is not walked.
    pub(crate) fn first_waiting_deep(&self) -> Option<FiringInside> {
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
                Some((index, slot.flights.iter().find(|flight| found(flight))?))
            });
        if let Some((index, flight)) = own {
            return Some(FiringInside {
                path: Vec::new(),
                net: self.id,
                net_name: self.display_name(),
                transition: TransitionId::of(self.family(), index),
                name: self.transitions[index].name.clone(),
                firing: flight.id,
                under_way: flight.under_way(),
                cancel_asked: flight.cancel_asked(),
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
    ///
    /// It is a part of the call under way, or one of its own
    /// ([`one_call`](Net::one_call)), and `f` a part of it.
    pub(crate) fn within_member<R>(
        &mut self,
        member: &Member,
        f: impl FnOnce(&mut Net, Level) -> R,
    ) -> Option<R> {
        self.one_call(|_| false, |net| net.in_member(member, f))
    }

    /// [`within_member`](Net::within_member), within its call.
    fn in_member<R>(&mut self, member: &Member, f: impl FnOnce(&mut Net, Level) -> R) -> Option<R> {
        let place = PlaceId(member.place as u32);
        let wake = self.wake_to_lend();
        let At::Token { token, .. } = member.at else {
            let slot = &mut self.places[member.place];
            let place_name = std::sync::Arc::clone(&slot.meta.shared_name);
            let subnet = &mut slot.subnet.as_deref_mut()?.net;
            if subnet.id != member.id {
                return None;
            }
            let level = Level {
                step: PathStep::Subnet { place },
                id: member.id,
            };
            subnet
                .clock
                .stands_under(&self.clock, Stand::subnet(place, &place_name));
            subnet.set_lent(self.observation.lend(|| level.step.clone()));
            subnet.wake_lent = wake;
            let result = catch_unwind(AssertUnwindSafe(|| subnet.joined(|net| f(net, level))));
            subnet.set_lent(None);
            subnet.wake_lent = None;
            let lifted = subnet.take_lifted();
            self.lift_subnet(place, member.id, lifted);
            return Some(result.unwrap_or_else(|panic| resume_unwind(panic)));
        };
        let slot = &mut self.places[member.place];
        let nested = slot.meta.nested?;
        let at = slot.position(token)?;
        let arrival = slot.tokens.arrival_at(at);
        let place_name = std::sync::Arc::clone(&slot.meta.shared_name);
        let (name, result, lifted) = {
            // A token a firing reads is passed over: its nets do not run
            // while the reader holds them.
            let value = exclusive(slot.tokens.value_mut(at))?;
            let (which, (name, inner)) = (nested.nets_mut)(value)
                .into_iter()
                .enumerate()
                .find(|(_, (_, inner))| inner.id == member.id)?;
            let name = name.to_owned();
            let stand = Stand::token((place, &place_name), (token, arrival), (which, &name));
            inner.clock.stands_under(&self.clock, stand);
            let level = Level {
                step: PathStep::Token {
                    place,
                    token,
                    net: name.clone(),
                },
                id: member.id,
            };
            inner.set_lent(self.observation.lend(|| level.step.clone()));
            inner.wake_lent = wake;
            let result = catch_unwind(AssertUnwindSafe(|| inner.joined(|net| f(net, level))));
            inner.set_lent(None);
            inner.wake_lent = None;
            (name, result, inner.take_lifted())
        };
        let told = self.lift_token(place, token, name, member.id, lifted);
        let result = result.unwrap_or_else(|panic| resume_unwind(panic));
        resume(told);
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
        self.one_call(|_| false, |net| net.down(way, way, f))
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
        let wake = self.wake_to_lend();
        match level.step {
            PathStep::Subnet { place } => {
                let Some(slot) = self.places.get_mut(place.0 as usize) else {
                    return Err(f);
                };
                let stand = Stand::subnet(place, &slot.meta.shared_name);
                let subnet = slot.subnet.as_deref_mut().map(|subnet| &mut subnet.net);
                let Some(subnet) = subnet.filter(|subnet| subnet.id == level.id) else {
                    return Err(f);
                };
                subnet.clock.stands_under(&self.clock, stand);
                subnet.set_lent(self.observation.lend(|| level.step.clone()));
                subnet.wake_lent = wake;
                let result = catch_unwind(AssertUnwindSafe(|| {
                    subnet.joined(|net| net.down(way, rest, f))
                }));
                subnet.set_lent(None);
                subnet.wake_lent = None;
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
                let arrival = slot.tokens.arrival_at(at);
                let place_name = std::sync::Arc::clone(&slot.meta.shared_name);
                let (name, result, lifted) = {
                    // A token a firing reads is not reached: its nets do not
                    // run while the reader holds them.
                    let Some(value) = exclusive(slot.tokens.value_mut(at)) else {
                        return Err(f);
                    };
                    let Some((which, (name, inner))) = (nested.nets_mut)(value)
                        .into_iter()
                        .enumerate()
                        .find(|(_, (_, inner))| inner.id == level.id)
                    else {
                        return Err(f);
                    };
                    let name = name.to_owned();
                    let stand =
                        Stand::token((place, &place_name), (token, arrival), (which, &name));
                    inner.clock.stands_under(&self.clock, stand);
                    inner.set_lent(self.observation.lend(|| level.step.clone()));
                    inner.wake_lent = wake;
                    let result = catch_unwind(AssertUnwindSafe(|| {
                        inner.joined(|net| net.down(way, rest, f))
                    }));
                    inner.set_lent(None);
                    inner.wake_lent = None;
                    if matches!(result, Ok(Err(_))) {
                        return result.unwrap_or_else(|panic| resume_unwind(panic));
                    }
                    (name, result, inner.take_lifted())
                };
                let told = self.lift_token(place, token, name, level.id, lifted);
                let result = result.unwrap_or_else(|panic| resume_unwind(panic));
                resume(told);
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

    /// Where the net that `path` leads down to from this one stands in the walk
    /// down the tree, as far as the path leads. A token on it that a firing has
    /// taken comes after those still in its place.
    pub(crate) fn stands_along(&self, path: &[PathStep]) -> Stands {
        let mut stands = self.clock.stands_now();
        let mut at = Some(self);
        for step in path {
            let Some(net) = at else {
                break;
            };
            stands.extend(net.stand_of(step));
            at = net.step_into(step);
        }
        stands
    }

    /// One step down from this net, as [`stands_along`](Net::stands_along)
    /// has it.
    pub(crate) fn stand_of(&self, step: &PathStep) -> Option<Stand> {
        let slot = crate::net::slot_of(&self.places, step.place())?;
        let named = (step.place(), &slot.meta.shared_name);
        let PathStep::Token { token, net, .. } = step else {
            return Some(Stand::subnet(named.0, named.1));
        };
        let which = |value: &crate::place::ErasedToken| {
            let nets = (slot.meta.nested?.nets)(&**value);
            nets.iter().position(|(name, _)| name == net)
        };
        if let Some(at) = slot.position(*token) {
            let arrival = slot.tokens.arrival_at(at);
            let which = which(&slot.tokens[at].1)?;
            return Some(Stand::token(named, (*token, arrival), (which, net)));
        }
        let taken = slot.taken.iter().find(|taken| taken.token == *token)?;
        let which = which(&taken.value)?;
        Some(Stand::token(named, (*token, taken.arrival), (which, net)).taken())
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
                    .position(*token)
                    .map(|at| &slot.tokens[at].1)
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

    /// Whether what is in flight in the net `way` leads down to from this one
    /// lands there now, a look at each level of the way and no further. A
    /// subnet held at a port alone lands what is in flight in it.
    pub(crate) fn lands_along(&self, way: &[Level]) -> Along {
        let mut at = self;
        let mut held = false;
        for level in way {
            if let PathStep::Token { place, token, .. } = &level.step {
                let slot = crate::net::slot_of(&at.places, *place);
                held |= slot.is_some_and(|slot| {
                    slot.position(*token)
                        .is_none_or(|at| is_read(&slot.tokens[at].1))
                });
            }
            match at.step_into(&level.step).filter(|net| net.id == level.id) {
                Some(net) => at = net,
                None => return Along::Astray,
            }
        }
        if held { Along::Held } else { Along::Lands }
    }

    /// Whether nothing lands or fails now in the net `id`, inside this one at
    /// any depth, since a firing has a token that carries it, or an abandoned
    /// function keeps one (`nets-inside-nets.md` 20).
    ///
    /// Hidden: for the runner crate, whose timer waits for no limit there.
    #[doc(hidden)]
    pub fn lands_nothing_in(&self, id: NetId) -> bool {
        self.find_way_in_hold(id)
            .is_some_and(|way| self.lands_along(&way) == Along::Held)
    }

    /// The functions here and in every net inside, at any depth, that may
    /// keep a token of an ended firing: each the engine abandoned, and each
    /// whose thread is not done with a firing that failed.
    pub(crate) fn may_keep_tokens(&self, found: &mut Vec<std::sync::Arc<FunctionWatch>>) {
        found.extend(self.abandoned.iter().map(|each| each.watch.clone()));
        found.extend(self.unreleased.iter().map(|each| each.watch.clone()));
        self.each_net_within(&mut |_, inner| inner.may_keep_tokens(found));
    }

    /// The way down to the net whose id is `id`, at any depth, passive
    /// places included: where a completion lands whose way no longer leads
    /// to its net, because a firing or the program moved the token it rides
    /// in. `None` when the net is in no place of the tree any more.
    pub(crate) fn find_way(&self, id: NetId) -> Option<Way> {
        let mut way = Vec::new();
        self.find_into(id, false, &mut way).then_some(way)
    }

    /// [`find_way`](Net::find_way), through the tokens in a firing's hold
    /// too.
    pub(crate) fn find_way_in_hold(&self, id: NetId) -> Option<Way> {
        let mut way = Vec::new();
        self.find_into(id, true, &mut way).then_some(way)
    }

    /// [`find_way`](Net::find_way), from this net, `way` being the way to
    /// it, through the tokens firings took with `in_hold`: true, with `way`
    /// leading to the net, when it is found.
    fn find_into(&self, id: NetId, in_hold: bool, way: &mut Way) -> bool {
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
                if subnet.net.id == id || subnet.net.find_into(id, in_hold, way) {
                    return true;
                }
                way.pop();
                continue;
            }
            let Some(nested) = slot.meta.nested else {
                continue;
            };
            let held = slot.taken.iter().filter(|_| in_hold);
            let tokens = slot.tokens.iter().map(|(token, value)| (token, value));
            for (token, value) in tokens.chain(held.map(|taken| (&taken.token, &taken.value))) {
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
                    if inner.id == id || inner.find_into(id, in_hold, way) {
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
        let level = Level {
            step: PathStep::Subnet { place },
            id: nested_id,
        };
        self.lift_in(lifted, &level);
    }

    /// What one of a token's nets had to tell, lifted into this net, each
    /// event as an [`Event::Nested`] under the place and the id the token
    /// has. If the net changed, the token's keys are noted first, to be
    /// worked out again as the call ends: a key may read the nets it carries
    /// (`rules/nets-and-tokens.md` 9), and so may an observer told of the
    /// events. Gives the first panic of an observer told, to go on after it.
    pub(crate) fn lift_token(
        &mut self,
        place: PlaceId,
        token: TokenId,
        name: String,
        nested_id: NetId,
        mut lifted: Lifted,
    ) -> Option<Panic> {
        if lifted.changed() {
            // A guard, a filter or a key may read the token's nets.
            self.touch(place);
            let level = Level::of_token(place, token, name, nested_id);
            // Its turn is after what the first change in there reached
            // further in.
            let turn = self.join_due(&level, lifted.take_due());
            self.keys_changed_in_turn(place, token, Some(turn));
            let ((), panicked) = self.keeping_panics(|net| net.lift_in(lifted, &level));
            return panicked;
        }
        None
    }
}
