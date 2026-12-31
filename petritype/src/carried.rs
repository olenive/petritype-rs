//! What a transition function is lent of a net that a token it took
//! carries: a [`CarriedNet`], to read, and to change at the places its arc
//! reaches. The writes are kept on the firing and land with it, all or
//! nothing, so a firing that fails leaves the net as it was.
//!
//! ```
//! use petritype::{Launch, Lent, Net, NetBuilder, Reach, TakeArc};
//!
//! // A garage with a bay at its port, and one car waiting outside.
//! let mut b = NetBuilder::new();
//! let bay = b.place::<String>("Bay");
//! b.port(bay);
//! let garage = b.build()?;
//!
//! let mut b = NetBuilder::new();
//! let street = b.place::<String>("Street");
//! let garages = b.place_nested::<Net>("Garages");
//! let parked = b.place_nested::<Net>("Parked");
//! b.seed(street, ["a car".to_owned()]);
//! b.seed(garages, [garage]);
//! b.transition(
//!     "Park",
//!     (
//!         TakeArc::new(street).named("car"),
//!         TakeArc::new(garages)
//!             .reaching([Reach::new("Bay").passing_on("car")])
//!             .named("garage"),
//!     ),
//!     (parked.named("garage").passing_on("garage"),),
//!     |car: Lent<String>, garage: Lent<Net>| {
//!         let bay = garage.place_ref::<String>("Bay").expect("a garage has a bay");
//!         garage.net().put_lent(bay, car)?;
//!         Ok::<_, petritype::NetError>((garage.pass_on(),))
//!     },
//! );
//! let mut net = b.build()?;
//! net.fire_with(None, Launch::WAIT)?;
//! let (token, _) = net.tokens(parked.id()).next().expect("the garage is parked");
//! let inside = &net.nested(parked.id(), token).expect("a nested place")[0].1;
//! let bay = inside.place_named("Bay").expect("a garage has a bay");
//! assert_eq!(inside.count(bay), 1, "the car is in the bay");
//! assert_eq!(net.count(street.id()), 0);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use std::any::Any;
use std::ops::Deref;
use std::sync::Arc;

use crate::encapsulated::{Hold, PUT, REMOVE};
use crate::error::{EncapsulatedRefusal, NetError};
use crate::ids::{PlaceId, PlaceRef, TokenId};
use crate::index::KeyValues;
use crate::lent::{Lent, Ticket};
use crate::net::Net;
use crate::outside::{Leaving, TokenWrite, Writer};
use crate::place::ErasedToken;

/// A net a token carries, lent to the transition function that took the
/// token: what [`Lent::nets`] and [`Lent::net`] hand it.
///
/// It reads as the net does, through `Deref`: its places, tokens, keys and
/// snapshots, as they were when the firing was launched. A carried net
/// fires on its own turn, never in a function's: nothing here fires, steps,
/// launches or lands it, sets its parameters or other knobs, or loads a
/// marking into it, and it cannot be swapped for another net.
///
/// A function changes only the places its arc
/// [reaches](crate::TakeArc::reaching), at a port of an encapsulated net or
/// anywhere in a net its definition declares
/// [exposed](crate::NetBuilder::exposed): [`put`](CarriedNet::put) a new
/// token, [`remove`](CarriedNet::remove) one, or move in a token the firing
/// took, [`put_lent`](CarriedNet::put_lent), each where and as many as the
/// reach allows: a token moved in only where the reach passes on its arc,
/// and a new one only where it does not. Each write is kept on the firing
/// and checked with its outputs, and they land together, in the order the
/// function wrote, or none does; the keys of what it puts are worked out as
/// it is put. The function does not see its own writes: the net reads as it
/// was. A write the net refuses fails the firing's try, whatever the function
/// makes of the `Err` that tells it, and another follows where tries are
/// left.
pub struct CarriedNet<'a> {
    net: &'a Net,
    /// The ticket of the token that carries the net, and the net's place
    /// among the token's nets.
    at: (Ticket, usize),
}

/// Why a net a function is lent has a hold.
const HELD: &str = "a net a firing lends is marked with the firing's hold";

/// One write a transition function made into a net it reaches, as its
/// firing keeps it.
#[derive(Debug)]
pub(crate) struct Write {
    /// Which net: the position of the token that carries it among those
    /// the firing took, and its position among the token's nets.
    pub(crate) at: (usize, usize),
    /// The place written.
    pub(crate) place: PlaceId,
    /// What was written.
    pub(crate) act: Act,
    /// The key values of a token put or moved in, as it was written; `None`
    /// at a place without keys, and for a removal.
    pub(crate) keys: Option<KeyValues>,
}

/// What a [`Write`] does.
#[derive(Debug)]
pub(crate) enum Act {
    /// A new token, put in.
    Put(ErasedToken),
    /// A token of the net, removed.
    Remove(TokenId),
    /// A token the firing took, moved in.
    Move(Ticket),
}

impl<'a> CarriedNet<'a> {
    /// The net at `at`, lent.
    pub(crate) fn new(net: &'a Net, at: (Ticket, usize)) -> Self {
        CarriedNet { net, at }
    }

    /// The firing's hold, which the net is marked with while the firing is
    /// under way.
    fn hold(&self) -> Arc<Hold> {
        self.net.holder().expect(HELD)
    }

    /// Where the write goes, as the firing's records name it, with the keys
    /// of what it brings in.
    fn record(&self, hold: &Hold, place: PlaceId, act: Act, keys: Option<KeyValues>) {
        hold.write(Write {
            at: (self.at.0.token, self.at.1),
            place,
            act,
            keys,
        });
    }

    /// The checks every write makes first, each told alone: the firing has
    /// not been abandoned ([`NetError::FiringAbandoned`]), and the place is
    /// this net's. A place of a net inside this one, named by its own handle
    /// or by this net's window onto it, is refused as
    /// [`EncapsulatedRefusal::Deeper`], since an arc's reach names ports of
    /// the net it hands over alone, and a place of any other net as
    /// [`NetError::NoSuchPlace`]. A refusal fails the firing.
    fn may_write<T>(
        &self,
        hold: &Hold,
        place: PlaceRef<T>,
        act: &'static str,
    ) -> Result<(), NetError> {
        // The net that holds the place's tokens, and the place there: a
        // window's are its subnet's.
        let held_in = this_or_inside(self.net, &|net| net.takes.has(place.net()))
            .map(|net| net.holder_of(place.id()));
        // A transition function the engine abandoned writes nothing, the
        // place it names looked up only to name it.
        let at = held_in.map_or(place.id(), |(_, at)| at);
        hold.refuse_if_abandoned(act, at, || match held_in {
            Some((net, at)) => (net.place_name(at), net.id(), net.display_name()),
            None => (
                format!("{:?}", place.id()),
                place.net(),
                format!("{:?}", place.net()),
            ),
        })?;
        if held_in.is_none_or(|(net, _)| net.id() != self.net.id()) {
            return Err(match held_in {
                Some((inner, at)) => hold.refuse_write(
                    inner.id(),
                    inner.shut(&inner.place_name(at), act, EncapsulatedRefusal::Deeper),
                ),
                None => {
                    hold.refuse_write(self.net.id(), NetError::NoSuchPlace { place: place.id() })
                }
            });
        }
        Ok(())
    }

    /// Refuses the write `act` at `place`, which gives the token `given` or
    /// takes `leaving` out, for every reason that holds, the function's
    /// earlier writes there counted ([`Net::judge_write`]); else the key
    /// values of the token given, for the landing to index it by. The
    /// refusal is kept on the hold, and fails the firing's try.
    fn admit(
        &self,
        hold: &Hold,
        (place, act): (PlaceId, &'static str),
        given: Option<&dyn Any>,
        leaving: Leaving,
    ) -> Result<Option<KeyValues>, NetError> {
        let write = TokenWrite {
            place,
            act,
            found: crate::command::ERASED,
            unread: 0,
            leaving,
        };
        let writer = Writer::Function {
            hold,
            arc: self.net.held_by_arc().expect(HELD).1,
            at: (self.at.0.token, self.at.1),
        };
        let (mut keys, reasons) = self.net.judge_write(write, given.as_slice(), writer);
        NetError::first_of(reasons).map_err(|refused| hold.refuse_write(self.net.id(), refused))?;
        let meta = &self.net.places[place.0 as usize].meta;
        if meta.capacity.is_some() || meta.minimum > 0 {
            hold.note_limited();
        }
        Ok(keys.pop().flatten())
    }

    /// Puts `token` into `place` as the firing lands, with every other output
    /// and write of the firing.
    ///
    /// # Errors
    ///
    /// [`NetError::FiringAbandoned`] for a function whose firing the engine
    /// abandoned, [`NetError::NoSuchPlace`] for a place of another net, and
    /// [`NetError::EncapsulatedNet`] for one of a net inside this one, each
    /// told alone; else every reason that holds, the first telling the
    /// others
    /// ([the reasons of a refused write](NetError#the-reasons-of-a-refused-write)):
    /// - [`NetError::KeyRefused`] for each key that cannot be read, its
    ///   function panicking or giving a number that is not finite;
    ///   [`NetError::NetsShareName`]; [`NetError::ReachWithoutMost`] for a
    ///   token whose nets the net's own arcs reach with no most at a place
    ///   with a capacity;
    /// - [`NetError::EncapsulatedNet`] for a place that is no port of an
    ///   encapsulated net, and for one the transition function's arc does
    ///   not reach, or else [`NetError::BeyondReach`] for a put beyond the
    ///   most the reach declares there, its earlier puts counted, or
    ///   [`NetError::ReachWithoutMost`] for a place with a capacity where it
    ///   declares no most;
    /// - [`NetError::PlaceFull`] for a place this and the function's earlier
    ///   writes would take over its [capacity](crate::NetBuilder::capacity);
    /// - [`NetError::InFlight`] for each firing reserved, in flight or
    ///   between tries in a net from another clock that the token carries,
    ///   as [`Net::put`] refuses it.
    ///
    /// The refusal, with all it tells, is one failure of the firing's try,
    /// whatever the function makes of it, and the firing keeps the first. A
    /// new token put where the reach passes on fails the firing as it lands
    /// ([`ReachRefused`](crate::ReachRefused)).
    pub fn put<T: Send + Sync + 'static>(
        &self,
        place: PlaceRef<T>,
        token: T,
    ) -> Result<(), NetError> {
        let hold = self.hold();
        self.may_write(&hold, place, PUT)?;
        let keys = self.admit(&hold, (place.id(), PUT), Some(&token), Leaving::None)?;
        self.record(&hold, place.id(), Act::Put(Arc::new(token)), keys);
        Ok(())
    }

    /// Removes `token` from `place` as the firing lands, and lends the
    /// transition function what it removes, to read, and to clone what it
    /// keeps of it: until then the token is in the net, where the function
    /// still sees it.
    ///
    /// # Errors
    ///
    /// As [`put`](CarriedNet::put), but for what a token given meets:
    /// - [`NetError::EncapsulatedNet`] as there, and
    ///   [`NetError::RemovalBeyondReach`] where the reach states no removal
    ///   there, or for a removal beyond the most it states there, the
    ///   function's earlier removals counted;
    /// - [`NetError::NoSuchToken`] for a token the place does not hold, or
    ///   [`NetError::RemovedAlready`] for one this function removed already;
    /// - [`NetError::BeingRead`] for each firing of the carried net that
    ///   reads the token, and [`NetError::InFlight`] for each reserved, in
    ///   flight or between tries in a net the token carries, at any depth,
    ///   as [`Net::remove`] refuses it.
    ///
    /// A function that removes fewer than the reach's least there, or other
    /// than its exact number, fails its firing as it lands
    /// ([`ReachRefused`](crate::ReachRefused)). A removal is judged against
    /// the place's [minimum](crate::NetBuilder::minimum) as the firing
    /// lands, on the whole of the function's writes there: where they would
    /// leave fewer tokens present than before and fewer than the minimum,
    /// the firing fails then, as
    /// [`FailureKind::Unplaced`](crate::FailureKind::Unplaced), with
    /// [`NetError::BelowMinimum`] naming the net. So a function that
    /// removes puts others there before it returns.
    pub fn remove<T: 'static>(
        &self,
        place: PlaceRef<T>,
        token: TokenId,
    ) -> Result<&'a T, NetError> {
        let hold = self.hold();
        self.may_write(&hold, place, REMOVE)?;
        self.admit(&hold, (place.id(), REMOVE), None, Leaving::One(token))?;
        self.record(&hold, place.id(), Act::Remove(token), None);
        let removed = self.net.token::<T>(place.id(), token);
        Ok(removed.expect("the place holds the token, as checked"))
    }

    /// Moves `token`, a token the firing took, into `place` as the firing
    /// lands: passed on there, as [`Lent::pass_on`] passes a token on to an
    /// output. It takes an id of this net, since ids are per net; a token
    /// that is a net keeps its own [`NetId`](crate::NetId), and a token that
    /// carries nets takes them along with what the transition function
    /// wrote into them. If the firing fails, nothing moves.
    ///
    /// # Errors
    ///
    /// As [`put`](CarriedNet::put), but for [`NetError::InFlight`]: a
    /// token the firing took goes by this net's clock already. The loan is
    /// spent either way, and a refusal fails the firing's try, which puts the
    /// token back. A token moved where the reach does not pass on its arc
    /// fails the firing as it lands
    /// ([`ReachRefused`](crate::ReachRefused)).
    pub fn put_lent<T: Send + Sync + 'static>(
        &self,
        place: PlaceRef<T>,
        token: Lent<'_, T>,
    ) -> Result<(), NetError> {
        let hold = self.hold();
        self.may_write(&hold, place, PUT)?;
        let keys = self.admit(&hold, (place.id(), PUT), Some(&*token), Leaving::None)?;
        self.record(&hold, place.id(), Act::Move(token.ticket()), keys);
        Ok(())
    }
}

impl Deref for CarriedNet<'_> {
    type Target = Net;

    fn deref(&self) -> &Net {
        self.net
    }
}

impl std::fmt::Debug for CarriedNet<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CarriedNet")
            .field("net", &self.net.id())
            .finish_non_exhaustive()
    }
}

/// The first net that `is` it inside `net`, at any depth: a subnet, or a net
/// a token carries.
fn inside<'n>(net: &'n Net, is: &impl Fn(&Net) -> bool) -> Option<&'n Net> {
    net.places.iter().find_map(|slot| {
        // A window's tokens are its subnet's, and found there.
        if slot.meta.window.is_some() {
            return None;
        }
        if let Some(subnet) = &slot.subnet {
            return this_or_inside(subnet.net(), is);
        }
        let nested = slot.meta.nested?;
        slot.tokens.iter().find_map(|(_, value)| {
            let value: &dyn Any = &**value;
            (nested.nets)(value)
                .into_iter()
                .find_map(|(_, inner)| this_or_inside(inner, is))
        })
    })
}

/// `net` itself where it `is` it, or the first that is [`inside`] it.
fn this_or_inside<'n>(net: &'n Net, is: &impl Fn(&Net) -> bool) -> Option<&'n Net> {
    if is(net) { Some(net) } else { inside(net, is) }
}

#[cfg(test)]
mod tests {
    use crate::test_support::Waiting;
    use crate::{EncapsulatedRefusal, Lent, Net, NetBuilder, NetError, TakeArc};

    /// A transition function writes only at the net its arc hands it: a
    /// place of a net inside that one, here a subnet's port, encapsulated
    /// or exposed, is refused as [`EncapsulatedRefusal::Deeper`], naming
    /// the inner net's place, and the firing fails with the garage and its
    /// bay as they were.
    #[test]
    fn a_write_into_a_net_inside_the_one_lent_is_refused_as_deeper() {
        for exposed in [false, true] {
            write_into_a_bay(exposed);
        }
    }

    /// A write into the dock of a bay, `exposed` or not, inside the garage a
    /// transition function holds, refused.
    fn write_into_a_bay(exposed: bool) {
        let mut bay = NetBuilder::new();
        let dock = bay.place::<String>("Dock");
        bay.port(dock);
        if exposed {
            bay.exposed();
        }
        let mut garage = NetBuilder::new();
        let bay = garage.subnet_place("Bay", bay.build().expect("a bay"));
        garage.exposed();
        let garage = garage.build().expect("a garage");

        let mut b = NetBuilder::new();
        let garages = b.place_nested::<Net>("Garages");
        b.seed(garages, [garage]);
        b.transition(
            "Park Deeper",
            (TakeArc::new(garages).reaching(["Bay"]).named("garage"),),
            (garages.named("garage").passing_on("garage"),),
            move |garage: Lent<Net>| -> Result<_, NetError> {
                let inner = garage.subnet(bay.id()).expect("the bay");
                let dock = inner.place_ref::<String>("Dock").expect("a dock");
                garage.net().put(dock, "a car".to_owned())?;
                Ok((garage.pass_on(),))
            },
        );
        let mut net = b.build().expect("the net builds");
        let failed = net.step_one().expect_err("the write is refused");
        let NetError::FiringFailed(failed) = failed else {
            panic!("the firing fails: {failed}");
        };
        let refusal = failed
            .error
            .downcast_ref::<NetError>()
            .expect("the refusal is the firing's error");
        assert!(
            matches!(
                refusal,
                NetError::EncapsulatedNet { place: Some(place), why: EncapsulatedRefusal::Deeper, .. }
                    if place == "Dock"
            ),
            "exposed {exposed}: {refusal}"
        );
        let (token, _) = net.tokens(garages.id()).next().expect("the garage is back");
        let inner = net.nested(garages.id(), token).expect("a nested place")[0].1;
        let dock = inner
            .subnet(bay.id())
            .and_then(|bay| bay.place_named("Dock").map(|dock| bay.count(dock)));
        assert_eq!(
            dock,
            Some(0),
            "exposed {exposed}: nothing landed in the dock"
        );
    }
}
