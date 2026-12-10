//! What a reader is told of the firings in flight, so that it draws them
//! without working anything out itself: each firing with its launch and its
//! tokens, a token a firing took read where the net keeps it, the firings
//! that hold a token or a net, and what outranks a transition.

use std::any::Any;

use crate::arc::Does;
use crate::clock::SystemTime;
use crate::event::InputToken;
use crate::ids::{FiringId, NetId, PlaceId, TokenId, TransitionId};
use crate::keys::Keys;
use crate::net::{Net, slot_of, truncate_label};
use crate::place::{PlaceMeta, Taken};
use crate::style::Style;

/// A firing in flight, as [`Net::firings_in_flight`] lists it: launched,
/// and not yet landed or failed.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct FiringInFlight {
    /// The firing's id, as its [`Launched`](crate::Event::Launched) gave it.
    pub firing: FiringId,
    /// Its transition.
    pub transition: TransitionId,
    /// When it was launched, by the wall clock.
    pub launched_at: SystemTime,
    /// Every token it took or reads, with the arc that did it, as its
    /// [`Launched`](crate::Event::Launched) listed them: in the order its
    /// arcs were declared, and each arc's in the order it took or read
    /// them. A token read is in its place; a token taken is in none, and
    /// is read through [`Net::taken_token`].
    pub tokens: Vec<InputToken>,
}

/// A token a firing in flight took, read where its place keeps it until the
/// firing lands, or fails and puts it back ([`Net::taken_token`]). It is in
/// no place meanwhile: no count, query or arc sees it.
#[derive(Clone, Copy)]
pub struct TakenToken<'a> {
    meta: &'a PlaceMeta,
    taken: &'a Taken,
    label_limit: usize,
}

impl<'a> TakenToken<'a> {
    /// Its value, downcast to `T`; `None` for another type.
    pub fn value<T: 'static>(&self) -> Option<&'a T> {
        self.taken.value.downcast_ref::<T>()
    }

    /// Its value rendered with its type's `Debug`, untruncated, as
    /// [`Net::debug`] renders a token in its place.
    pub fn debug(&self) -> String {
        (self.meta.debug)(self.erased())
    }

    /// Its label, as [`Net::label`] gives a token in its place.
    pub fn label(&self) -> String {
        truncate_label(self.debug(), self.label_limit)
    }

    /// What it looks like, as [`Net::style`] says of a token in its place;
    /// `None` when its place has no style function.
    pub fn style(&self) -> Option<Style> {
        let style = self.meta.style.as_ref()?;
        Some(style(self.erased()))
    }

    /// Its keys, as [`Net::keys`] gives a token in its place, as they were
    /// read when it was taken, which asks no key function; `None` for a
    /// place that declares none.
    pub fn keys(&self) -> Option<Keys> {
        let keys = self.meta.keys.as_ref()?;
        Some(match &self.taken.keys {
            Some(values) => keys.keys_of(values),
            None => keys.keys(self.erased()),
        })
    }

    /// The nets it carries, as [`Net::nested`] gives them for a token in
    /// its place: as they were at the launch, since what the firing's body
    /// writes into them lands with the firing. `None` for a token of a
    /// place that is not nested.
    pub fn nested(&self) -> Option<Vec<(&'a str, &'a Net)>> {
        let nested = self.meta.nested?;
        let value: &'a (dyn Any + Send + Sync) = &*self.taken.value;
        Some((nested.nets)(value))
    }

    fn erased(&self) -> &'a dyn Any {
        &*self.taken.value
    }
}

impl std::fmt::Debug for TakenToken<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TakenToken")
            .field("token", &self.taken.token)
            .field("place", &self.meta.name)
            .finish_non_exhaustive()
    }
}

/// A firing that holds a token or a net, as [`Net::token_held_by`] and
/// [`Net::net_held_by`] name it: its id, its transition, and the net it is
/// a firing of. It is in flight, or its function, abandoned, still keeps
/// what it held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Holder {
    /// The firing's id, in the net `net`.
    pub firing: FiringId,
    /// Its transition, in the net `net`.
    pub transition: TransitionId,
    /// The net it is a firing of: the net asked, or a net inside it.
    pub net: NetId,
}

/// What holds back an enabled transition by priority, as
/// [`Net::outranked_by`] names it: the transition the
/// [`Outranked`](crate::Outranked) refusal names, and the priority it holds
/// it back with.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Outranker {
    /// The transition of higher priority: the first firable one in
    /// declaration order at the highest priority there is, or, where none
    /// is firable, the transition of the earliest firing in flight at it.
    pub transition: TransitionId,
    /// That priority, a finite number.
    pub priority: f64,
    /// The firing in flight that outranks, when what outranks is a firing
    /// and not a firable transition.
    pub firing: Option<FiringId>,
}

impl Net {
    /// Every firing in flight, in the order of the firings' ids: what lets a
    /// reader that joins at any moment draw each one, with when it was
    /// launched and every token it took or reads, and what lets a program
    /// that drains the net's events itself tell which of the firings it saw
    /// launched are still in flight.
    ///
    /// A firing is in flight from its launch until a call of the net lands
    /// it or fails it, as [`in_flight`](Net::in_flight) says: one whose
    /// body has returned, or whose time is up, is listed until then.
    ///
    /// ```
    /// use petritype::{Does, Lent, NetBuilder, ReadArc, TakeArc};
    /// # use std::sync::{Arc, Barrier};
    /// # let gate = Arc::new(Barrier::new(2));
    /// # let held = Arc::clone(&gate);
    ///
    /// let mut b = NetBuilder::new();
    /// let parcels = b.place::<u32>("Parcels");
    /// let rates = b.place::<f64>("Rates");
    /// let sorted = b.place::<u32>("Sorted");
    /// b.seed(parcels, [7]);
    /// b.seed(rates, [1.5]);
    /// let sort = b
    ///     .transition(
    ///         "Sort",
    ///         (TakeArc::new(parcels).named("parcel"), ReadArc::new(rates).named("rate")),
    ///         (sorted.named("sorted"),),
    ///         move |parcel: Lent<u32>, _rate: &f64| {
    ///             held.wait();
    ///             (parcel.pass_on(),)
    ///         },
    ///     )
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// let firing = net.fire(sort)?.expect("named");
    /// let in_flight = net.firings_in_flight();
    /// assert_eq!(in_flight.len(), 1);
    /// assert_eq!(in_flight[0].firing, firing.id());
    /// let does: Vec<Does> = in_flight[0].tokens.iter().map(|token| token.does).collect();
    /// assert_eq!(does, [Does::Take, Does::Read]);
    /// let taken = in_flight[0].tokens[0];
    /// let parcel = net.taken_token(taken.place, taken.id).expect("taken");
    /// assert_eq!(parcel.value::<u32>(), Some(&7));
    /// # gate.wait();
    /// # net.wait(&[firing])?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn firings_in_flight(&self) -> Vec<FiringInFlight> {
        let mut firings: Vec<FiringInFlight> =
            self.transitions
                .iter()
                .enumerate()
                .flat_map(|(index, slot)| {
                    slot.flights.iter().map(move |flight| {
                        let taken =
                            flight
                                .consumed
                                .iter()
                                .zip(&flight.arcs)
                                .map(|(&(place, id), &arc)| InputToken {
                                    arc,
                                    place,
                                    id,
                                    does: Does::Take,
                                });
                        let read = flight.reading.iter().zip(&flight.read_arcs).map(
                            |(&(place, id), &arc)| InputToken {
                                arc,
                                place,
                                id,
                                does: Does::Read,
                            },
                        );
                        let mut tokens: Vec<InputToken> = taken.chain(read).collect();
                        // Arc order, each arc's own order kept: an arc takes or
                        // reads, never both.
                        tokens.sort_by_key(|token| token.arc);
                        FiringInFlight {
                            firing: flight.id,
                            transition: TransitionId(index as u32),
                            launched_at: flight.launched_at,
                            tokens,
                        }
                    })
                })
                .collect();
        firings.sort_unstable_by_key(|each| each.firing.0);
        firings
    }

    /// A token a firing in flight took from `place`, by the id its
    /// [`Launched`](crate::Event::Launched) and
    /// [`firings_in_flight`](Net::firings_in_flight) give it: its value, its
    /// label, its keys and the nets it carries, read where the place keeps
    /// it until the firing lands or puts it back. `None` for a token no
    /// firing in flight took from that place, one in the place among them.
    /// A port's place here reads the port's tokens, as every reading does.
    pub fn taken_token(&self, place: PlaceId, token: TokenId) -> Option<TakenToken<'_>> {
        let slot = slot_of(&self.places, place)?;
        let at = slot
            .taken
            .binary_search_by_key(&token, |each| each.token)
            .ok()?;
        Some(TakenToken {
            meta: &slot.meta,
            taken: &slot.taken[at],
            label_limit: self.label_limit,
        })
    }

    /// The firings that hold the token `token` of `place`, each with its
    /// transition and the net it is a firing of, in the order
    /// [`net_held_by`](Net::net_held_by) gives them; empty when it is free.
    /// A firing in flight holds each token it reads, and a function the
    /// engine abandoned holds each token its firing read, or took and put
    /// back as it failed, until the net finds it returned
    /// ([`Event::FunctionReturned`](crate::Event::FunctionReturned)).
    /// Readers share a token, so there may be several. A token a firing
    /// took is in no place, and is listed by
    /// [`firings_in_flight`](Net::firings_in_flight).
    ///
    /// A port's token is held from both sides: asked here of the place
    /// this net has for a port of one of its subnet places, it names this
    /// net's firings and the subnet's. Asked of the subnet, it names the
    /// subnet's alone, since a net does not see the net around it.
    pub fn token_held_by(&self, place: PlaceId, token: TokenId) -> Vec<Holder> {
        let mut found: Vec<(SystemTime, usize, Holder)> = self
            .own_token_holders(place, token)
            .into_iter()
            .map(|(launched_at, holder)| (launched_at, 0, holder))
            .collect();
        let window = self
            .places
            .get(place.0 as usize)
            .and_then(|slot| slot.meta.window);
        if let Some(window) = window
            && let Some(subnet) = self
                .places
                .get(window.subnet.0 as usize)
                .and_then(|slot| slot.subnet.as_deref())
        {
            found.extend(
                subnet
                    .net
                    .own_token_holders(window.port, token)
                    .into_iter()
                    .map(|(launched_at, holder)| (launched_at, 1, holder)),
            );
        }
        in_holders_order(found)
    }

    /// The firings of this net that hold the token `token` of its place
    /// `place`, each with when it was launched: those in flight that read
    /// it, and the abandoned functions that keep it.
    fn own_token_holders(&self, place: PlaceId, token: TokenId) -> Vec<(SystemTime, Holder)> {
        let wanted = (place, token);
        let reading = self
            .transitions
            .iter()
            .enumerate()
            .flat_map(|(index, slot)| {
                slot.flights
                    .iter()
                    .map(move |flight| (TransitionId(index as u32), flight))
            })
            .filter(|(_, flight)| flight.reading.contains(&wanted))
            .map(|(transition, flight)| {
                let holder = Holder {
                    firing: flight.id,
                    transition,
                    net: self.id,
                };
                (flight.launched_at, holder)
            });
        let abandoned = self
            .abandoned
            .iter()
            .filter(|each| each.net == self.id && each.held.contains(&wanted))
            .map(|each| {
                let holder = Holder {
                    firing: each.firing,
                    transition: each.transition,
                    net: self.id,
                };
                (each.launched_at, holder)
            });
        reading.chain(abandoned).collect()
    }

    /// The firings that hold the net whose id is `net`, a net inside this
    /// one; empty when none does. Oldest launched first; at the same
    /// moment, the firings of the net nearer this one first, and then by
    /// firing id, as [`token_held_by`](Net::token_held_by) gives them too,
    /// where this net's firings come before its subnet's. A firing in flight
    /// holds every net a token it took or reads carries, at any depth, and
    /// a function the engine abandoned holds every net a token it keeps
    /// carries ([`token_held_by`](Net::token_held_by)) until the net finds
    /// it returned: the firings of this net, and those of the nets inside
    /// it. A net is held until then; what a body writes into it lands with
    /// its firing, so it reads as it was at the launch meanwhile. A subnet
    /// whose port a firing reaches is not held by it.
    pub fn net_held_by(&self, net: NetId) -> Vec<Holder> {
        let mut found = Vec::new();
        self.holders_of(net, 0, &mut found);
        in_holders_order(found)
    }

    /// [`net_held_by`](Net::net_held_by)'s holders in this net, `depth`
    /// levels inside the net asked, and in each net inside it, appended to
    /// `out` with when each was launched and its depth.
    fn holders_of(&self, wanted: NetId, depth: usize, out: &mut Vec<(SystemTime, usize, Holder)>) {
        if !self.holds_nets {
            return;
        }
        let carries = |tokens: &[(PlaceId, TokenId)]| {
            tokens
                .iter()
                .any(|&(place, token)| self.token_carries(place, token, wanted))
        };
        for (index, slot) in self.transitions.iter().enumerate() {
            for flight in &slot.flights {
                if carries(&flight.consumed) || carries(&flight.reading) {
                    let holder = Holder {
                        firing: flight.id,
                        transition: TransitionId(index as u32),
                        net: self.id,
                    };
                    out.push((flight.launched_at, depth, holder));
                }
            }
        }
        for each in &self.abandoned {
            if each.net == self.id && carries(&each.held) {
                let holder = Holder {
                    firing: each.firing,
                    transition: each.transition,
                    net: self.id,
                };
                out.push((each.launched_at, depth, holder));
            }
        }
        self.each_net_within(&mut |_, inner| {
            if inner.id != wanted {
                inner.holders_of(wanted, depth + 1, out);
            }
        });
    }

    /// Whether the token `token` of `place`, in its place or taken, carries
    /// the net `wanted` at any depth.
    fn token_carries(&self, place: PlaceId, token: TokenId, wanted: NetId) -> bool {
        let Some(slot) = slot_of(&self.places, place) else {
            return false;
        };
        let Some(nested) = slot.meta.nested else {
            return false;
        };
        let value = match slot.position(token) {
            Some(at) => &slot.tokens[at].1,
            None => match slot.taken.binary_search_by_key(&token, |each| each.token) {
                Ok(at) => &slot.taken[at].value,
                Err(_) => return false,
            },
        };
        (nested.nets)(&**value)
            .into_iter()
            .any(|(_, inner)| inner.is_or_holds(wanted))
    }

    /// Whether this net is `wanted`, or carries it at any depth.
    fn is_or_holds(&self, wanted: NetId) -> bool {
        if self.id == wanted {
            return true;
        }
        let mut found = false;
        self.each_net_within(&mut |_, inner| {
            found = found || inner.is_or_holds(wanted);
        });
        found
    }

    /// What holds `transition` back by priority, as the
    /// [`Outranked`](crate::Outranked) refusal names it: `None` for a
    /// transition that is not enabled, that is firable, or whose priority
    /// function failed ([`priority_failed`](Net::priority_failed)), and for
    /// an unknown id. Read from what the net keeps, as
    /// [`standing`](Net::standing) reads it, which gives it for every
    /// transition at once.
    pub fn outranked_by(&self, transition: TransitionId) -> Option<Outranker> {
        let index = transition.0 as usize;
        if index >= self.transitions.len() {
            return None;
        }
        self.standing()[index].outranked_by
    }

    /// Whether the priority function of `transition` failed when the net
    /// asked it of the binding a launch would take: it answered what is not
    /// a finite number, or panicked. Such a transition is not firable,
    /// holds nothing back and is outranked by nothing. False for an unknown
    /// id. Read from what the net keeps, as [`standing`](Net::standing)
    /// reads it.
    pub fn priority_failed(&self, transition: TransitionId) -> bool {
        let index = transition.0 as usize;
        index < self.transitions.len() && self.standing()[index].priority_failed
    }
}

/// Holders, each with when it was launched and how many nets inside the net
/// asked its net is, in the order every listing of holders gives them: by
/// launch; at the same moment, the firing of the net nearer the net asked
/// first; then by firing id.
fn in_holders_order(mut found: Vec<(SystemTime, usize, Holder)>) -> Vec<Holder> {
    found.sort_by_key(|&(launched_at, depth, holder)| (launched_at, depth, holder.firing.0));
    found.into_iter().map(|(_, _, holder)| holder).collect()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn holder(firing: u64, net: u64) -> Holder {
        Holder {
            firing: FiringId(firing),
            transition: TransitionId(0),
            net: NetId(net),
        }
    }

    /// Launched at the same moment, the firing of the nearer net comes
    /// first, whatever the ids; and among one net's, the lower id; an
    /// earlier launch comes before both.
    #[test]
    fn holders_go_by_launch_then_nearness_then_id() {
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_791_020_102);
        let earlier = at - Duration::from_millis(1);
        let found = vec![
            (at, 1, holder(1, 9)),
            (at, 0, holder(5, 2)),
            (at, 0, holder(3, 2)),
            (earlier, 2, holder(8, 7)),
        ];
        let ordered: Vec<(u64, u64)> = in_holders_order(found)
            .into_iter()
            .map(|each| (each.firing.0, each.net.0))
            .collect();
        assert_eq!(ordered, [(8, 7), (3, 2), (5, 2), (1, 9)]);
    }
}
