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
//! Which transitions wait for one another so is worked out as the net is built
//! ([`TransitionSlot::apart`]): a net without such an arc looks no further.

use std::fmt;

use crate::clock::SystemTime;
use crate::error::{Piece, firing_of, own_words};
use crate::ids::{FiringId, NetId, PlaceId, TransitionId};
use crate::net::Net;
use crate::place::PlaceSlot;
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
}

impl Net {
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
    /// of the two reads whole and that the other changes at its ports.
    pub(crate) fn is_kept_from_a_subnet(&self, index: usize) -> bool {
        self.keeps_from_a_subnet(index, true).is_some()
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
        for &place in &slot.apart {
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
                        });
                    }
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
        let reads = does.is_some() && subnet.whole.contains(&own);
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
                state: match reads {
                    true => kept.under_way.into(),
                    false => HolderState::Reads,
                },
                cancel_asked: kept.cancel_asked,
            },
            holder_does: does.filter(|_| reads),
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
            under_way: inside.under_way,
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
