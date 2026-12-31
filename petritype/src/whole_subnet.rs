//! A subnet that a read arc reads whole (`rules/nets-inside-nets.md` 5): an arc made
//! from a subnet place's handle, `ReadArc::new(hold)`.
//!
//! - **What the arc finds.** The subnet, as the one token of a place of nets
//!   ([`PlaceSlot::as_read`](crate::place::PlaceSlot::as_read)), so that it is searched
//!   for, filtered, lent and held still for a waiting transition as a token that
//!   carries a net is. The token is among no net's places, and only an arc finds it.
//! - **What the firing holds.** From outside, the subnet, as a firing with an arc on
//!   one of its ports does ([`Subnet::through`]). Besides, it holds a share of the
//!   subnet, as of any token it reads, and nothing changes a net that is shared: so
//!   nothing there launches, lands or fails meanwhile, at any depth.
//! - **What it waits for.** A firing in flight in the subnet, as for a token that carries a
//!   net ([`Busy`](crate::deep::Busy)); and a firing of this net that takes from a port of
//!   the subnet or puts into one. Such a firing waits in the same way for each that
//!   reads the subnet ([`Net::subnet_in_use`]). Firings that read the subnet, or only
//!   read at a port, go on beside one another.
//!
//! - **An abandoned function that reads on.** It holds a share of the subnet until it has
//!   returned, as of a token it was handed, and so does a loan that the program keeps
//!   ([`KeptBy`]). The subnet stays held then, though the firing has ended, and what the
//!   firing took from a port of it goes back there as the last share is let go of, since
//!   nothing changes what the function borrows ([`Net::put_back_what_waits`]).
//!
//! Which transitions wait for one another so is worked out as the net is built
//! ([`TransitionSlot::apart`]): a net without such an arc looks no further.

use std::fmt;

use crate::clock::SystemTime;
use crate::error::{Piece, abandoned_how, firing_of, kept_until, once_let_go, own_words};
use crate::event::FailureKind;
use crate::ids::{FiringId, NetId, PlaceId, TokenId, TransitionId};
use crate::net::Net;
use crate::place::{PlaceSlot, whole_subnet};
use crate::transition::{TransitionSlot, UnderWay};
use crate::waiting::{HolderState, WaitingHolder};

/// What a transition does with the ports of a subnet that changes it
/// ([`SubnetInUse`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PortUse {
    /// It takes from a port, or from several.
    Takes,
    /// It puts into one, or into several.
    Puts,
    /// It does both.
    TakesAndPuts,
}

impl fmt::Display for PortUse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PortUse::Takes => "takes from",
            PortUse::Puts => "puts into",
            PortUse::TakesAndPuts => "takes from and puts into",
        })
    }
}

/// What keeps a subnet that a firing read whole once the firing, or a try of it, has ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum KeptBy {
    /// Its function, abandoned for this reason, until it returns.
    Function(FailureKind),
    /// A [`ReadLoan`](crate::ReadLoan) that its async function was handed, until it is
    /// dropped.
    Loan,
    /// Its thread, which has not let go of what it was handed: its function never began,
    /// or its return is on its way.
    Thread,
}

/// Why a subnet that an abandoned function reads stays held.
const KEPT_WHY: &str = "a firing that ran out of time, passed its deadline or was cancelled keeps \
                        the subnet it read in use while its function, abandoned, has not returned";

impl KeptBy {
    /// Who keeps `what`, the whole subnet, in words, and until when; and, for a function, why
    /// it stays held and once what it is free. `firing` names the firing, and `between_tries`
    /// says that it reads the subnet too.
    fn said(self, firing: &str, what: &str, between_tries: bool) -> (String, Option<&'static str>) {
        match self {
            KeptBy::Function(kind) => (
                format!(
                    "the function of {firing}, abandoned when its firing {}, was handed {what}, {}",
                    abandoned_how(kind),
                    kept_until(between_tries)
                ),
                Some(once_let_go(true, between_tries)),
            ),
            KeptBy::Loan => (
                format!("a loan that {firing} was handed keeps {what}, until it is dropped"),
                None,
            ),
            KeptBy::Thread => (
                format!("{firing} has ended, and its thread keeps {what}, until it lets go of it"),
                None,
            ),
        }
    }
}

/// The refusal of a write, a load or a scope for what keeps the subnet of the place called
/// `place` once the firing `firing` has ended or is `between_tries`
/// ([`NetError::SubnetHeld`](crate::NetError::SubnetHeld)).
pub(crate) fn kept_words(kept: KeptBy, firing: &str, place: &str, between_tries: bool) -> String {
    let (who, once) = kept.said(
        firing,
        &format!("the whole subnet of {place:?}"),
        between_tries,
    );
    let Some(once) = once else {
        return who;
    };
    let reads = match between_tries {
        true => format!(", and {WHY}"),
        false => String::new(),
    };
    format!("{who}{reads}, and {KEPT_WHY}. Make the change once {once}")
}

impl crate::NetError {
    /// The words of a [`SubnetHeld`](crate::NetError::SubnetHeld) for what keeps a subnet
    /// once the firing that read it, or a try of it, has ended, with when the change can be
    /// made; `None` for any other. Hidden: for the runner crate.
    #[doc(hidden)]
    pub fn kept_subnet_words(&self) -> Option<String> {
        match self {
            crate::NetError::SubnetHeld {
                place,
                name,
                firing,
                between_tries,
                kept: Some(kept),
                ..
            } => Some(kept_words(
                *kept,
                &firing_of(*firing, name),
                place,
                *between_tries,
            )),
            _ => None,
        }
    }
}

/// A transition that is enabled and cannot launch now, since it waits for a subnet that a
/// [`ReadArc`](crate::ReadArc) reads whole: it reads it so, and a firing is in flight
/// there, at any depth, or another firing that takes from a port of it or puts into one
/// is under way; or it does that itself, and another firing reads the subnet. Nothing
/// changed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SubnetInUse {
    /// The transition asked to launch or fire.
    pub transition: TransitionId,
    /// Its name.
    pub name: String,
    /// The subnet place.
    pub place: PlaceId,
    /// Its name.
    pub place_name: String,
    /// What the transition would do at the ports of the subnet, where it waits for a
    /// firing that reads it; `None` where it would read the subnet itself.
    pub would: Option<PortUse>,
    /// The firing it waits for, with the way down to its net from the net asked.
    pub holder: WaitingHolder,
    /// What that firing does at the ports of the subnet, where it is why the transition
    /// waits; `None` for one in flight in the subnet and for one that reads it.
    pub holder_does: Option<PortUse>,
    /// What keeps the subnet where that firing, or a try of it, has ended; `None` for a
    /// firing under way that no such thing is beside.
    pub kept: Option<KeptBy>,
    /// The net the firing is in and, where that is a net inside the subnet, the
    /// subnet, each by its id and its name; `None` for a firing of the net asked.
    pub(crate) inside: Option<InsideSubnet>,
    /// How that firing is under way, one that reads the subnet too, whose
    /// [`state`](WaitingHolder::state) says that it does.
    pub(crate) under_way: UnderWay,
}

/// A net in a refusal: its id, and its name.
type Named = (NetId, String);

/// Where a firing in flight in a subnet is: its net, and the subnet where that is
/// another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InsideSubnet {
    pub(crate) net: Named,
    pub(crate) subnet: Option<Named>,
}

/// Why a transition waits for a subnet.
const WHY: &str = "a firing reads a subnet only while no other changes it, so that what it read \
                   is still true when it lands";

impl std::error::Error for SubnetInUse {}

impl fmt::Display for SubnetInUse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&own_words(&self.pieces()))
    }
}

impl SubnetInUse {
    /// The message, each net it names apart, for a caller that names nets its own way.
    pub(crate) fn pieces(&self) -> Vec<Piece> {
        let does = match self.would {
            Some(does) => format!("{does} a port of the subnet"),
            None => "reads the whole subnet".to_owned(),
        };
        let (name, place) = (&self.name, &self.place_name);
        let mut pieces = vec![Piece::text(format!(
            "transition {name:?}, which {does} of {place:?}, waits: "
        ))];
        let holder = &self.holder;
        if let Some(inside) = &self.inside {
            let named = |(id, name): &Named| Piece::named(Some(*id), name);
            pieces.push(Piece::text(format!(
                "a firing of transition {:?} is in flight in ",
                holder.name
            )));
            pieces.push(named(&inside.net));
            if let Some(subnet) = &inside.subnet {
                pieces.extend([Piece::text(", a net inside "), named(subnet)]);
            }
            let until = UnderWay::InFlight.until();
            pieces.push(Piece::text(format!(
                ", {until}, and {WHY}. Fire it again once that firing has landed"
            )));
            return pieces;
        }
        let under_way = self.under_way;
        if let Some(kept) = self.kept {
            let firing = firing_of(holder.firing, &holder.name);
            let between_tries = under_way == UnderWay::BetweenTries;
            let (who, once) = kept.said(&firing, "the whole subnet", between_tries);
            pieces.push(Piece::text(match once {
                Some(once) => format!("{who}, and {KEPT_WHY}. Fire it again once {once}"),
                None => who,
            }));
            return pieces;
        }
        let how = match under_way {
            UnderWay::InFlight => String::new(),
            _ => format!(", {},", under_way.stage()),
        };
        let what = match self.holder_does {
            Some(does) => format!("{does} a port of it"),
            None => "reads it".to_owned(),
        };
        let once = match under_way {
            UnderWay::InFlight => "that firing has landed",
            UnderWay::Reserved => "that firing has landed or has been cancelled",
            UnderWay::BetweenTries => "that firing has ended",
        };
        pieces.push(Piece::text(format!(
            "{}{how} {what}, {}, and {WHY}. Fire it again once {once}",
            firing_of(holder.firing, &holder.name),
            under_way.until()
        )));
        pieces
    }
}

/// A firing under way that keeps a transition from a subnet, or what is left of one.
struct Keeps {
    since: SystemTime,
    place: PlaceId,
    firing: FiringId,
    transition: usize,
    under_way: UnderWay,
    cancel_asked: bool,
    kept: Option<KeptBy>,
}

/// What keeps a subnet read whole beside the firings under way that read it, or once they
/// have ended ([`Net::keepers`]).
pub(crate) struct Keeper {
    pub(crate) since: SystemTime,
    pub(crate) firing: FiringId,
    pub(crate) transition: TransitionId,
    pub(crate) by: KeptBy,
}

impl Net {
    /// Each subnet that `transition` reads whole, by its place and its id. Hidden: for the
    /// runner crate, which tells what an abandoned function keeps.
    #[doc(hidden)]
    pub fn subnets_read_whole(&self, transition: TransitionId) -> Vec<(PlaceId, NetId)> {
        let places = (0..self.places.len()).map(|at| PlaceId(at as u32));
        places
            .filter(|&place| self.reads_whole(TransitionId::new(transition.0), place))
            .filter_map(|place| Some((place, self.subnet(place)?.id())))
            .collect()
    }

    /// Whether `transition` reads the subnet of `place` whole.
    pub(crate) fn reads_whole(&self, transition: TransitionId, place: PlaceId) -> bool {
        let subnet = self.places[place.0 as usize].subnet.as_deref();
        subnet.is_some_and(|subnet| subnet.whole.contains(&transition))
    }

    /// Whether a firing reads the subnet of `place` whole, or what is left of one does.
    pub(crate) fn is_read_whole(&self, place: PlaceId) -> bool {
        let slot = self.places.get(place.0 as usize);
        let subnet = slot.and_then(|slot| slot.subnet.as_deref());
        subnet.is_some_and(crate::place::Subnet::is_shared)
    }

    /// Whether a firing under way keeps the transition at `index` from a subnet that one
    /// of the two reads whole and that the other changes at its ports, or what is left of a
    /// firing that read it does ([`Keeper`]).
    pub(crate) fn is_kept_from_a_subnet(&self, index: usize) -> bool {
        !self.transitions[index].apart.is_empty() && self.keeps_from_a_subnet(index, true).is_some()
    }

    /// What keeps the subnet of `place` once a firing of this net that read it whole, or a
    /// try of one, has ended: each function abandoned, each loan not yet dropped and each
    /// thread not yet done, in that order.
    pub(crate) fn keepers(&self, place: PlaceId) -> Vec<Keeper> {
        let wanted = (place, whole_subnet(place));
        let functions = self.abandoned.iter().filter(|each| each.net == self.id);
        let functions = functions
            .filter(|each| each.held.contains(&wanted))
            .map(|each| Keeper {
                since: each.launched_at,
                firing: each.firing,
                transition: each.transition,
                by: KeptBy::Function(each.kind),
            });
        let loans = self
            .loaned
            .iter()
            .filter(|each| each.held.contains(&wanted));
        let loans = loans.map(|each| (&each.watch, each.firing, each.transition, KeptBy::Loan));
        let threads = self
            .unreleased
            .iter()
            .filter(|each| each.held.contains(&wanted));
        let threads =
            threads.map(|each| (&each.watch, each.firing, each.transition, KeptBy::Thread));
        let others = loans
            .chain(threads)
            .map(|(watch, firing, transition, by)| Keeper {
                since: watch.launched_at().unwrap_or_else(|| self.now()),
                firing,
                transition: TransitionId::of(self.family(), transition.0 as usize),
                by,
            });
        functions.chain(others).collect()
    }

    /// Why the function of the last try of `firing`, which is under way, was abandoned, where
    /// that keeps the subnet of `place` beside the firing.
    pub(crate) fn kept_beside_a_reader(&self, firing: FiringId, place: PlaceId) -> Option<KeptBy> {
        let mut keepers = self.keepers(place).into_iter();
        keepers
            .find(|each| each.firing == firing)
            .map(|each| each.by)
    }

    /// Whether a launched firing does so, one between tries among them, and not one that
    /// is reserved: what a hold that the transition has goes on for
    /// ([`holding_nets`](Net::holding_nets)).
    pub(crate) fn is_kept_past_reservations_from_a_subnet(&self, index: usize) -> bool {
        self.keeps_from_a_subnet(index, false).is_some()
    }

    /// The first firing that keeps the transition at `index` from a subnet, in the order
    /// holders are listed ([`net_held_by`](Net::net_held_by)); without `reserved`, those
    /// that wait for their launch are passed over.
    fn keeps_from_a_subnet(&self, index: usize, reserved: bool) -> Option<Keeps> {
        let slot = &self.transitions[index];
        let own = TransitionId::new(index as u32);
        let mut first: Option<Keeps> = None;
        for &place in &*slot.apart {
            let subnet = self.places[place.0 as usize].subnet.as_deref()?;
            let reads = subnet.whole.contains(&own);
            let changes = subnet.changed_by.contains(&own);
            let of_changes = subnet.changed_by.iter().filter(|_| reads);
            let of_reads = subnet.whole.iter().filter(|_| changes);
            for other in of_changes.chain(of_reads) {
                for flight in &self.transitions[other.0 as usize].flights {
                    let under_way = flight.under_way();
                    if !reserved && under_way == UnderWay::Reserved {
                        continue;
                    }
                    let order = (flight.reserved_at, flight.id.0);
                    if first
                        .as_ref()
                        .is_none_or(|first| order < (first.since, first.firing.0))
                    {
                        first = Some(Keeps {
                            since: flight.reserved_at,
                            place,
                            firing: flight.id,
                            transition: other.0 as usize,
                            under_way,
                            cancel_asked: flight.cancel_asked(),
                            kept: None,
                        });
                    }
                }
            }
            // Only one that changes the subnet waits for what is left of its readers.
            if !changes || !subnet.is_shared() {
                continue;
            }
            for each in self.keepers(place) {
                let slot = &self.transitions[each.transition.0 as usize];
                let flight = slot.flight(each.firing);
                let since = flight.map_or(each.since, |flight| flight.reserved_at);
                let order = (since, each.firing.0);
                // A firing between tries is met with the function of its last try.
                if first
                    .as_ref()
                    .is_none_or(|first| order <= (first.since, first.firing.0))
                {
                    first = Some(Keeps {
                        since,
                        place,
                        firing: each.firing,
                        transition: each.transition.0 as usize,
                        under_way: flight.map_or(UnderWay::InFlight, |flight| flight.under_way()),
                        cancel_asked: flight.is_some_and(|flight| flight.cancel_asked()),
                        kept: Some(each.by),
                    });
                }
            }
        }
        first
    }

    /// Whether the transition at `index` never has two firings under way together, since
    /// it reads a subnet whole and changes it at its ports.
    pub(crate) fn fires_one_at_a_time(&self, index: usize) -> bool {
        let own = TransitionId::new(index as u32);
        self.transitions[index].apart.iter().any(|place| {
            let subnet = self.places[place.0 as usize].subnet.as_deref();
            subnet.is_some_and(|each| each.whole.contains(&own) && each.changed_by.contains(&own))
        })
    }

    /// What keeps `transition` from a subnet ([`is_kept_from_a_subnet`]), as a refusal and
    /// what the net waits for tell it. `None` where nothing does.
    ///
    /// [`is_kept_from_a_subnet`]: Net::is_kept_from_a_subnet
    pub(crate) fn subnet_in_use(&self, transition: TransitionId) -> Option<SubnetInUse> {
        let index = transition.0 as usize;
        let kept = self.keeps_from_a_subnet(index, true)?;
        // A transition that reads the subnet waits for one that changes it, and any other
        // for one that reads it.
        let subnet = self.places[kept.place.0 as usize].subnet.as_deref()?;
        let does = self.port_use(kept.transition, kept.place);
        let own = TransitionId::new(index as u32);
        let reads = does.is_some() && subnet.whole.contains(&own) && kept.kept.is_none();
        Some(SubnetInUse {
            transition,
            name: self.transition_name(transition),
            place: kept.place,
            place_name: self.place_name(kept.place),
            would: self.port_use(index, kept.place).filter(|_| !reads),
            holder: WaitingHolder {
                firing: kept.firing,
                transition: TransitionId::of(self.family(), kept.transition),
                name: self.transitions[kept.transition].name.clone(),
                path: Some(Vec::new()),
                state: match (reads, kept.kept) {
                    (true, _) => kept.under_way.into(),
                    (false, Some(_)) => HolderState::Keeps,
                    (false, None) => HolderState::Reads,
                },
                cancel_asked: kept.cancel_asked,
            },
            holder_does: does.filter(|_| reads),
            kept: kept.kept,
            inside: None,
            under_way: kept.under_way,
        })
    }

    /// `transition`, which reads the subnet of `place` whole, waits for `inside`, a firing in
    /// flight there, whose way begins at that place; `subnet` is the subnet, by its id
    /// and its name.
    pub(crate) fn waits_for_work_in_a_subnet(
        &self,
        transition: TransitionId,
        place: PlaceId,
        inside: crate::deep::FiringInside,
        subnet: (NetId, String),
    ) -> SubnetInUse {
        SubnetInUse {
            transition,
            name: self.transition_name(transition),
            place,
            place_name: self.place_name(place),
            would: None,
            inside: Some(InsideSubnet {
                subnet: (inside.net != subnet.0).then_some(subnet),
                net: (inside.net, inside.net_name),
            }),
            holder: WaitingHolder {
                firing: inside.firing,
                transition: inside.transition,
                name: inside.name,
                path: Some(inside.path),
                state: HolderState::InFlight,
                cancel_asked: inside.cancel_asked,
            },
            holder_does: None,
            kept: None,
            under_way: inside.under_way,
        }
    }

    /// Puts back `token`, which a firing that has ended took from `place`: at once, or, at a
    /// port of a subnet that a function, a thread or a loan of the firing still reads whole,
    /// once nothing does ([`put_back_what_waits`](Net::put_back_what_waits)).
    pub(crate) fn put_back_or_wait(&mut self, place: PlaceId, token: TokenId) {
        if let Some(window) = self.places[place.0 as usize].meta.window {
            let subnet = self.places[window.subnet.0 as usize].subnet.as_deref_mut();
            if let Some(subnet) = subnet.filter(|subnet| subnet.is_shared()) {
                subnet.goes_back.push((place, token));
                return;
            }
        }
        self.put_back_taken(place, token);
    }

    /// Puts back what firings that have ended took from the ports of the subnets that
    /// nothing reads whole any more.
    pub(crate) fn put_back_what_waits(&mut self) {
        for at in 0..self.places.len() {
            let subnet = self.places[at].subnet.as_deref_mut();
            let Some(subnet) = subnet.filter(|subnet| !subnet.is_shared()) else {
                continue;
            };
            for (place, token) in std::mem::take(&mut subnet.goes_back) {
                self.put_back_taken(place, token);
            }
        }
    }

    /// What the transition at `index` does with the ports of the subnet of `place` that
    /// changes the subnet; `None` where it does nothing of the kind.
    fn port_use(&self, index: usize, place: PlaceId) -> Option<PortUse> {
        port_use(&self.transitions[index], &self.places, place)
    }
}

/// [`Net::port_use`], as the net is built.
pub(crate) fn port_use(
    slot: &TransitionSlot,
    places: &[PlaceSlot],
    place: PlaceId,
) -> Option<PortUse> {
    let there = |at: &PlaceId| {
        let window = places[at.0 as usize].meta.window;
        window.is_some_and(|window| window.subnet == place)
    };
    let of_amounts = |does| slot.amount_arcs(does).any(|arc| there(&arc.place));
    let mut inputs = slot.inputs.iter();
    let takes = inputs.any(|(at, kind)| kind.consumes() && there(at))
        || of_amounts(crate::amount_arcs::AmountArcDoes::Take);
    let puts = slot.outputs.iter().any(there) || of_amounts(crate::amount_arcs::AmountArcDoes::Put);
    match (takes, puts) {
        (true, true) => Some(PortUse::TakesAndPuts),
        (true, false) => Some(PortUse::Takes),
        (false, true) => Some(PortUse::Puts),
        (false, false) => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier};
    use std::time::{Duration, SystemTime};

    use super::KeptBy;
    use crate::{
        Clock, HolderState, Lent, ManualTime, Net, NetBuilder, ReadArc, TakeArc, Timing, TokenUse,
    };

    const MINUTE: Duration = Duration::from_secs(60);

    /// No firing launches while a function is abandoned, and a run fails, so what `Load`
    /// waits for is asked here directly.
    #[test]
    fn a_wait_names_the_function_and_the_firing_between_tries_that_reads_the_subnet() {
        let mut b = NetBuilder::new();
        let hatch = b.place::<u32>("Hatch");
        b.port(hatch);
        let hold = b.build().unwrap();
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let hand = ManualTime::new(start);
        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(start).rate(0.0).source(hand.clone()));
        let hold = b.subnet_place("Hold", hold);
        let hatch = b.port_of::<u32>(hold, "Hatch");
        let lorry = b.place::<u32>("Lorry");
        b.seed(lorry, [1]);
        let (began, gate) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
        let (begins, waits) = (Arc::clone(&began), Arc::clone(&gate));
        let sail = b
            .transition(
                "Sail",
                (ReadArc::new(hold).named("hold"),),
                (),
                move |_: &Net| {
                    begins.wait();
                    waits.wait();
                },
            )
            .real_time_limit(MINUTE)
            .tries(2)
            .wait_between_tries(Timing::after(MINUTE))
            .id();
        let load = b
            .transition(
                "Load",
                (TakeArc::new(lorry).named("crate"),),
                (hatch.named("hatch").passing_on("crate"),),
                |one: Lent<u32>| (one.pass_on(),),
            )
            .id();
        let mut net = b.build().unwrap();
        net.fire(sail).unwrap();
        began.wait();
        hand.move_on(MINUTE);
        net.catch_up().unwrap();
        let kept = net.subnet_in_use(load).expect("Load waits");
        assert_eq!(
            kept.kept,
            Some(KeptBy::Function(crate::FailureKind::TimedOut))
        );
        assert_eq!(kept.holder.state, HolderState::Keeps);
        let words = kept.to_string();
        assert!(
            words.contains(
                "was handed the whole subnet, until it returns, and the firing, between tries, \
                 reads it, until it lands, fails for good or is cancelled, and a firing that ran \
                 out of time"
            ),
            "{words}"
        );
        assert!(
            words.ends_with(
                "Fire it again once the function has returned and that firing has ended"
            ),
            "{words}"
        );
        let held = net.token_in_use(load).expect("a subnet in use");
        let waiting = net.free_token(&net, &[], load.0 as usize, held);
        assert_eq!(
            (waiting.token_use, waiting.words),
            (TokenUse::Change, words)
        );
        gate.wait();
    }
}
