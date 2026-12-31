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
use crate::limits::{LeftBehind, RoomReserved};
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
    /// When it was launched, on the net's clock.
    pub launched_at: SystemTime,
    /// For a [timed](crate::timing) transition, the due instant it was
    /// chosen for; `None` for an untimed one.
    pub due_at: Option<SystemTime>,
    /// For a transition with a
    /// [net-time deadline](crate::TransitionBuilder::net_time_deadline),
    /// its deadline, worked out at its launch; `None` for one that declares
    /// none.
    pub deadline_at: Option<SystemTime>,
    /// Every token it took or reads, with the arc that did it, as its
    /// [`Launched`](crate::Event::Launched) listed them: in the order its
    /// arcs were declared, and each arc's in the order it took or read
    /// them. A token read is in its place; a token taken is in none, and
    /// is read through [`Net::taken_token`].
    pub tokens: Vec<InputToken>,
    /// The room it holds in each place with a capacity it may produce
    /// into, beyond the tokens it took from there ([`Net::holding`]), in
    /// the order of its output arcs; then, for its transition function's
    /// puts in the nets of the tokens it took, in the order of its input
    /// arcs, of each arc's tokens, of the entries of its reach and of the
    /// nets each token carries. Given back as it lands or fails.
    pub room_reserved: Vec<RoomReserved>,
    /// Each arc of every token that took fewer than its filter accepted,
    /// held to them by a place's limit, as its
    /// [`Launched`](crate::Event::Launched) or
    /// [`Reserved`](crate::Event::Reserved) told them.
    pub left_behind: Vec<LeftBehind>,
    /// For a firing of a transition that
    /// [fires in batches](crate::TransitionBuilder::batch), how many times
    /// it does the transition, as its first moment told it; `None` for any
    /// other.
    pub times: Option<u64>,
    /// The number of its try in flight: 1 for its first, more for a firing
    /// that tries again ([`TransitionBuilder::tries`](crate::TransitionBuilder::tries)).
    /// `launched_at` is its first try's launch all the same.
    pub try_number: u32,
    /// Whether its cancel was asked: seen while a
    /// [`cancel_in_flight`](Net::cancel_in_flight) ends the firings before it,
    /// by an observer it tells.
    pub cancel_asked: bool,
}

/// A firing reserved, as [`Net::firings_reserved`] lists it: its tokens
/// taken and held for it, its transition function waiting for its launch.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct FiringReserved {
    /// The firing's id, as its [`Reserved`](crate::Event::Reserved) gave
    /// it.
    pub firing: FiringId,
    /// Its transition.
    pub transition: TransitionId,
    /// When it was reserved, on the net's clock.
    pub reserved_at: SystemTime,
    /// For a [timed](crate::timing) transition, the due instant it was
    /// chosen for; `None` for an untimed one.
    pub due_at: Option<SystemTime>,
    /// Every token it took or reads, with the arc that did it, as its
    /// [`Reserved`](crate::Event::Reserved) listed them, ordered as
    /// [`FiringInFlight::tokens`] is.
    pub tokens: Vec<InputToken>,
    /// The room it holds, as [`FiringInFlight::room_reserved`] tells it:
    /// reserved from its first moment, before its launch.
    pub room_reserved: Vec<RoomReserved>,
    /// Each arc of every token a place's limit held to fewer tokens than
    /// its filter accepted, as its [`Reserved`](crate::Event::Reserved)
    /// told them.
    pub left_behind: Vec<LeftBehind>,
    /// For a firing of a transition that
    /// [fires in batches](crate::TransitionBuilder::batch), how many times
    /// it does the transition, as its [`Reserved`](crate::Event::Reserved)
    /// told it; `None` for any other.
    pub times: Option<u64>,
    /// Whether its cancel was asked
    /// ([`cancel_in_flight`](Net::cancel_in_flight)), its net held by a
    /// firing or an abandoned function: it is never launched, and ends as
    /// cancelled at the first call that lands once the net is let go.
    pub cancel_asked: bool,
}

/// A token a firing in flight took, read where its place keeps it until the
/// firing lands, or fails and puts it back ([`Net::taken_token`]). It is in
/// no place meanwhile: no count, query or arc sees it.
#[derive(Clone, Copy)]
pub struct TakenToken<'a> {
    meta: &'a PlaceMeta,
    taken: &'a Taken,
    label_limit: usize,
    /// Which of the library's keys of the token a state of the net asked shows.
    shows: crate::keys::ShownNetKeys,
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

    /// Its keys, as [`Net::keys`] gives a token in its place: those its
    /// place kept beside it, taken with it, and none for a token that rested
    /// without keys; `None` for a place that declares none. A key function
    /// is asked only of a token whose net changed in the call that took it,
    /// once, as its keys are first read: one that fails there gives no keys,
    /// and is met by the call that ends the firing.
    pub fn keys(&self) -> Option<Keys> {
        if self.meta.keys.is_none() && self.shows.is_none() {
            return None;
        }
        let kept = self.meta.keys.as_ref().and_then(|keys| {
            let values = self.taken.read_keys(self.meta)?;
            Some(keys.keys_of(values))
        });
        let keys = kept.unwrap_or_default();
        if self.shows.is_none() {
            return Some(keys);
        }
        let nets = self.nested().unwrap_or_default();
        // One piece of work of the tree the nets are in.
        let _work = nets.first().map(|(_, net)| net.begin_need());
        Some(keys.with_net_keys(self.shows, self.meta, self.erased()))
    }

    /// The nets it carries, as [`Net::nested`] gives them for a token in
    /// its place: as they were at the launch, since what the firing's
    /// transition function writes into them lands with the firing. `None`
    /// for a token of a place that is not nested.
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
/// [`Net::net_held_by`] name it: its id, its transition, the net it is a
/// firing of, whether it is reserved or between tries, and whether its cancel
/// was asked. It is reserved, between tries or in flight, or
/// its function, abandoned, still keeps what it held, or a
/// [`Loan`](crate::Loan) its function was handed does, the firing over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Holder {
    /// The firing's id, in the net `net`.
    pub firing: FiringId,
    /// Its transition, in the net `net`.
    pub transition: TransitionId,
    /// The net it is a firing of: the net asked, or a net inside it.
    pub net: NetId,
    /// Whether the firing is reserved: chosen for a transition that
    /// [waits for its launch](crate::TransitionBuilder::waits_for_launch),
    /// and not launched yet.
    pub reserved: bool,
    /// Whether the firing is between tries
    /// ([`TransitionBuilder::tries`](crate::TransitionBuilder::tries)): a
    /// try failed, and the next is to come.
    pub between_tries: bool,
    /// Whether the firing's cancel was asked and it has not ended yet; false
    /// for one that has ended and whose abandoned function holds.
    pub cancel_asked: bool,
}

/// What holds back an enabled transition by priority, as its
/// [`TransitionStatus::outranked_by`](crate::TransitionStatus::outranked_by)
/// names it: the transition the [`Outranked`](crate::Outranked) refusal
/// names, and the priority it holds it back with.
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
    /// transition function has returned, or whose time is up, is listed
    /// until then.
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
    ///         (sorted.named("sorted").passing_on("parcel"),),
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
        let mut firings: Vec<FiringInFlight> = self
            .transitions
            .iter()
            .enumerate()
            .flat_map(|(index, slot)| {
                slot.flights.iter().filter_map(move |flight| {
                    if flight.is_waiting() {
                        return None;
                    }
                    Some(FiringInFlight {
                        firing: flight.id,
                        transition: TransitionId::of(self.family(), index),
                        launched_at: flight.launched_at()?,
                        due_at: flight.due_at,
                        deadline_at: flight.watch.deadline_at(),
                        tokens: tokens_of(flight),
                        room_reserved: flight.room_reserved.clone(),
                        left_behind: flight.left_behind.clone(),
                        times: flight.times,
                        try_number: flight.try_number,
                        cancel_asked: flight.cancel_asked(),
                    })
                })
            })
            .collect();
        firings.sort_unstable_by_key(|each| each.firing.0);
        firings
    }

    /// Every firing reserved, waiting for its launch
    /// ([`TransitionBuilder::waits_for_launch`](crate::TransitionBuilder::waits_for_launch)),
    /// in the order they were reserved, which is the order of their ids:
    /// each with when it was reserved and every token it took or reads, as
    /// [`firings_in_flight`](Net::firings_in_flight) lists a firing in
    /// flight. A reserved firing is in neither list once launched, and not
    /// in this one once ended. A token it took is read through
    /// [`taken_token`](Net::taken_token).
    ///
    /// ```
    /// use petritype::control::Value;
    /// use petritype::{Lent, NetBuilder, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// let out = b.place::<u32>("Out");
    /// b.seed(inbox, [7]);
    /// let approve = b
    ///     .transition("Approve", (TakeArc::new(inbox).named("inbox"),), (out.named("out").passing_on("inbox"),), |n: Lent<u32>| (n.pass_on(),))
    ///     .waits_for_launch()
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// let firing = net.fire(approve)?.expect("named");
    /// let reserved = net.firings_reserved();
    /// assert_eq!(reserved.len(), 1);
    /// assert_eq!((reserved[0].firing, reserved[0].transition), (firing.id(), approve));
    /// assert_eq!(Some(reserved[0].reserved_at), firing.reserved_at());
    /// assert!(net.firings_in_flight().is_empty());
    /// let taken = reserved[0].tokens[0];
    /// assert_eq!(net.taken_token(taken.place, taken.id).and_then(|token| token.value::<u32>()), Some(&7));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn firings_reserved(&self) -> Vec<FiringReserved> {
        let mut firings: Vec<FiringReserved> = self
            .transitions
            .iter()
            .enumerate()
            .flat_map(|(index, slot)| {
                slot.flights
                    .iter()
                    .filter(|flight| flight.is_reserved())
                    .map(move |flight| FiringReserved {
                        firing: flight.id,
                        transition: TransitionId::of(self.family(), index),
                        reserved_at: flight.reserved_at,
                        due_at: flight.due_at,
                        tokens: tokens_of(flight),
                        room_reserved: flight.room_reserved.clone(),
                        left_behind: flight.left_behind.clone(),
                        times: flight.times,
                        cancel_asked: flight.cancel_asked(),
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
            shows: (self.places[place.0 as usize].meta.shows_net_keys.as_ref())
                .map_or_else(Default::default, |shown| shown.which),
        })
    }

    /// The firings that hold the token `token` of `place`, each with its
    /// transition, the net it is a firing of and whether it is reserved, in
    /// the order [`net_held_by`](Net::net_held_by) gives them; empty when it
    /// is free. A firing reserved or in flight holds each token it reads,
    /// and a function the engine abandoned holds each token its firing read,
    /// or took and put back as it failed, until the net finds it returned
    /// ([`Event::FunctionReturned`](crate::Event::FunctionReturned)). After all
    /// these comes each firing over whose function a [`Loan`](crate::Loan) of the
    /// token was handed to that is not yet dropped (`rules/in-rust.md` 16).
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
        if let Some((subnet, port)) = self.port_of_window(place) {
            found.extend(
                subnet
                    .own_token_holders(port, token)
                    .into_iter()
                    .map(|(launched_at, holder)| (launched_at, 1, holder)),
            );
        }
        let mut holders = in_holders_order(found);
        holders.extend(self.kept_loans(place, token));
        if let Some((subnet, port)) = self.port_of_window(place) {
            holders.extend(subnet.kept_loans(port, token));
        }
        holders
    }

    /// The subnet the place at `place` is a port of, and the port there; `None` for
    /// a place of this net's own.
    pub(crate) fn port_of_window(&self, place: PlaceId) -> Option<(&Net, PlaceId)> {
        let window = self.places.get(place.0 as usize)?.meta.window?;
        let subnet = self.places[window.subnet.0 as usize].subnet.as_deref()?;
        Some((subnet.net(), window.port))
    }

    /// The firings of this net whose function was handed a loan, not yet dropped,
    /// of the token `token` of its place `place`, and that hold it no other way, in
    /// the order the net was done with their tries.
    fn kept_loans(&self, place: PlaceId, token: TokenId) -> impl Iterator<Item = Holder> + '_ {
        let held = (place, token);
        let lent = self
            .loaned
            .iter()
            .map(|each| (each.firing, each.transition));
        lent.filter(move |&(firing, _)| self.keeps_a_loan(held, firing))
            .map(|(firing, transition)| Holder {
                firing,
                transition,
                net: self.id,
                reserved: false,
                between_tries: false,
                cancel_asked: false,
            })
    }

    /// Whether what keeps `held`, a place and a token there, for `firing` of this
    /// net is a loan its function was handed and has not dropped: the firing does
    /// not read it, nor does an abandoned function of its keep it.
    pub(crate) fn keeps_a_loan(&self, held: (PlaceId, TokenId), firing: FiringId) -> bool {
        let lent =
            |each: &crate::transition::Loaned| each.firing == firing && each.held.contains(&held);
        let reads = |slot: &crate::transition::TransitionSlot| {
            let flight = slot.flight(firing);
            flight.is_some_and(|flight| flight.reading.contains(&held))
        };
        self.loaned.iter().any(lent)
            && !self.transitions.iter().any(reads)
            && self.abandoned_holding(held, firing).is_none()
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
                    .map(move |flight| (TransitionId::of(self.family(), index), flight))
            })
            .filter(|(_, flight)| flight.reading.contains(&wanted))
            .map(|(transition, flight)| {
                let holder = Holder {
                    firing: flight.id,
                    transition,
                    net: self.id,
                    reserved: flight.is_reserved(),
                    between_tries: flight.is_between_tries(),
                    cancel_asked: flight.cancel_asked(),
                };
                (flight.reserved_at, holder)
            });
        // The function of a firing that is kept, between tries, adds no holder:
        // that firing is listed already.
        let abandoned = self
            .abandoned
            .iter()
            .filter(|each| {
                each.net == self.id && each.held.contains(&wanted) && !self.keeps(each.firing)
            })
            .map(|each| {
                let holder = Holder {
                    firing: each.firing,
                    transition: each.transition,
                    net: self.id,
                    reserved: false,
                    between_tries: false,
                    cancel_asked: false,
                };
                (each.launched_at, holder)
            });
        reading.chain(abandoned).collect()
    }

    /// The firings that hold the net whose id is `net`, a net inside this
    /// one; empty when none does. Oldest launched first, by the net's
    /// clock; at the same instant, which many firings share on a clock that
    /// stands still, by the order the tree is walked across nets, this
    /// net's first and each net before the nets inside it, and by firing id
    /// within a net, as [`token_held_by`](Net::token_held_by) gives them
    /// too, where this net's firings come before its subnet's. A firing in flight
    /// holds every net a token it took or reads carries, at any depth, and
    /// a function the engine abandoned holds every net a token it keeps
    /// carries ([`token_held_by`](Net::token_held_by)) until the net finds
    /// it returned: the firings of this net, and those of the nets inside
    /// it. A net is held until then; what a transition function writes into
    /// it lands with its firing, so it reads as it was at the launch
    /// meanwhile. A subnet whose port a firing reaches is not held by it.
    pub fn net_held_by(&self, net: NetId) -> Vec<Holder> {
        let mut found = Vec::new();
        self.holders_of(net, &mut 0, &mut found);
        in_holders_order(found)
    }

    /// [`net_held_by`](Net::net_held_by)'s holders in this net, the
    /// `walked`th net met in a walk of the tree from the net asked, and in
    /// each net inside it, appended to `out` with when each was launched
    /// and where its net is in the walk.
    fn holders_of(
        &self,
        wanted: NetId,
        walked: &mut usize,
        out: &mut Vec<(SystemTime, usize, Holder)>,
    ) {
        if !self.holds_nets {
            return;
        }
        let here = *walked;
        *walked += 1;
        let carries = |tokens: &[(PlaceId, TokenId)]| self.any_carries(tokens, wanted);
        for (index, slot) in self.transitions.iter().enumerate() {
            for flight in &slot.flights {
                // One that reads a subnet whole is told as a firing at a port is
                // ([`holding_subnets`](Net::holding_subnets)), but where the abandoned
                // function of its last try keeps the subnet.
                let of_tokens =
                    |token: &&(PlaceId, TokenId)| !crate::place::is_whole_subnet(token.1);
                let reads: Vec<_> = flight.reading.iter().filter(of_tokens).copied().collect();
                if carries(&flight.consumed)
                    || carries(&reads)
                    || self.kept_beside(flight.id, wanted).is_some()
                {
                    let holder = Holder {
                        firing: flight.id,
                        transition: TransitionId::of(self.family(), index),
                        net: self.id,
                        reserved: flight.is_reserved(),
                        between_tries: flight.is_between_tries(),
                        cancel_asked: flight.cancel_asked(),
                    };
                    out.push((flight.reserved_at, here, holder));
                }
            }
        }
        for each in &self.abandoned {
            if each.net == self.id && carries(&each.held) && !self.keeps(each.firing) {
                let holder = Holder {
                    firing: each.firing,
                    transition: each.transition,
                    net: self.id,
                    reserved: false,
                    between_tries: false,
                    cancel_asked: false,
                };
                out.push((each.launched_at, here, holder));
            }
        }
        self.each_net_within(&mut |_, inner| {
            if inner.id != wanted {
                inner.holders_of(wanted, walked, out);
            }
        });
    }

    /// Whether the cancel of firing `firing` of this net's own was asked, the
    /// firing not ended.
    pub(crate) fn cancel_asked_of(&self, firing: FiringId) -> bool {
        self.transitions
            .iter()
            .find_map(|slot| slot.flight(firing))
            .is_some_and(crate::transition::Flight::cancel_asked)
    }

    /// Each firing of this net's own, and of each subnet directly inside it,
    /// whose cancel was asked and that has not ended, with its net: the firings
    /// that may hold a token of this net's, at a port too. A tree where no
    /// cancel was asked is not looked into.
    ///
    /// Hidden: for the runner crate, which reads it as an event happens.
    #[doc(hidden)]
    pub fn cancels_asked(&self) -> Vec<(NetId, FiringId)> {
        if !self.clock.shared().cancel_asked() {
            return Vec::new();
        }
        let subnets = self.places.iter().filter_map(|slot| slot.subnet.as_deref());
        std::iter::once(self)
            .chain(subnets.map(|subnet| subnet.net()))
            .flat_map(|net| {
                net.transitions
                    .iter()
                    .flat_map(|slot| &slot.flights)
                    .filter(|flight| flight.cancel_asked())
                    .map(|flight| (net.id, flight.id))
            })
            .collect()
    }

    /// Why the function of `firing` of this net was abandoned, where that
    /// function keeps `held`, a place and a token there: the firing has ended, or
    /// is between tries and reads the token too.
    pub(crate) fn abandoned_holding(
        &self,
        held: (PlaceId, TokenId),
        firing: FiringId,
    ) -> Option<crate::FailureKind> {
        self.abandoned
            .iter()
            .find(|each| each.net == self.id && each.firing == firing && each.held.contains(&held))
            .map(|each| each.kind)
    }

    /// Whether the abandoned function of the firing `firing` of this net, which is
    /// between tries, keeps a token that the firing reads and that carries the net
    /// `held`, a net inside this one: both hold that net.
    ///
    /// Hidden: for the runner crate, as [`holds_net_words`](Net::holds_net_words)
    /// is.
    #[doc(hidden)]
    pub fn holds_net_with_its_function(&self, firing: FiringId, held: NetId) -> bool {
        self.kept_beside(firing, held).is_some()
    }

    /// Why the function was abandoned that
    /// [`holds_net_with_its_function`](Net::holds_net_with_its_function) tells of.
    /// A firing kept while such a function runs is between tries, as no try
    /// launches beside it, and the function keeps, of the tokens it was handed,
    /// those the firing reads: those it took are the firing's until it ends.
    pub(crate) fn kept_beside(&self, firing: FiringId, held: NetId) -> Option<crate::FailureKind> {
        if !self.keeps(firing) {
            return None;
        }
        self.abandoned
            .iter()
            .filter(|each| each.net == self.id && each.firing == firing)
            .find(|each| self.any_carries(&each.held, held))
            .map(|each| each.kind)
    }

    /// How the firing `firing` of this net holds the net `held`, a net
    /// inside this one, in words, `of` naming this net: `firing 1 of
    /// transition "Visit" of net "Street" reads the token that carries the
    /// net, until it lands`; or what its abandoned function was handed, and that
    /// the firing reads it too where it is between tries. `None` where it does
    /// not hold it.
    ///
    /// Hidden: for the runner crate, which tells the hold beside the other
    /// reasons of a write into that net; no scope of the library's lends it.
    #[doc(hidden)]
    pub fn holds_net_words(&self, firing: FiringId, held: NetId, of: &str) -> Option<String> {
        let carried = |tokens: &[(PlaceId, TokenId)]| {
            let by = |at: &&(PlaceId, TokenId)| self.any_carries(std::slice::from_ref(at), held);
            let &(place, token) = tokens.iter().find(by)?;
            let itself = self.nets_of(place, token).iter().any(|net| net.id == held);
            let whole = crate::place::is_whole_subnet(token);
            Some(match (whole, itself) {
                (false, true) => "the token that carries the net".to_owned(),
                (false, false) => "the token that carries a net it is inside".to_owned(),
                (true, true) => format!("the whole subnet of {:?}", self.place_name(place)),
                (true, false) => {
                    let place = self.place_name(place);
                    format!("the whole subnet of {place:?}, which the net is inside")
                }
            })
        };
        let who = |transition: TransitionId| {
            crate::error::firing_of(firing, &self.transition_name(transition))
        };
        let handed = |who: &str, kind, what: &str, between_tries: bool| {
            format!(
                "the function of {who} of {of}, abandoned when its firing {}, was handed {what}, {}",
                crate::error::abandoned_how(kind),
                crate::error::kept_until(between_tries)
            )
        };
        for (index, slot) in self.transitions.iter().enumerate() {
            let Some(flight) = slot.flight(firing) else {
                continue;
            };
            let (does, what) = match carried(&flight.consumed) {
                Some(what) => ("has", what),
                None => ("reads", carried(&flight.reading)?),
            };
            let who = who(TransitionId::of(self.family(), index));
            if let Some(kind) = self.kept_beside(firing, held) {
                return Some(handed(&who, kind, &what, true));
            }
            let (stage, until) = crate::error::reads_until(flight.is_between_tries());
            return Some(format!("{who} of {of}{stage} {does} {what}, {until}"));
        }
        self.abandoned
            .iter()
            .filter(|each| each.net == self.id && each.firing == firing)
            .find_map(|each| {
                let what = carried(&each.held)?;
                Some(handed(&who(each.transition), each.kind, &what, false))
            })
    }

    /// Whether this net keeps firing `firing`: reserved, in flight or
    /// between tries.
    fn keeps(&self, firing: FiringId) -> bool {
        self.transitions
            .iter()
            .any(|slot| slot.flight(firing).is_some())
    }

    /// Whether one of `tokens`, in its place or taken, carries the net
    /// `wanted` at any depth.
    pub(crate) fn any_carries(&self, tokens: &[(PlaceId, TokenId)], wanted: NetId) -> bool {
        tokens
            .iter()
            .any(|&(place, token)| self.token_carries(place, token, wanted))
    }

    /// Whether the token `token` of `place`, in its place or taken, carries
    /// the net `wanted` at any depth.
    fn token_carries(&self, place: PlaceId, token: TokenId, wanted: NetId) -> bool {
        self.nets_of(place, token)
            .into_iter()
            .any(|inner| inner.is_or_holds(wanted))
    }

    /// The nets the token `token` of `place`, in its place or taken,
    /// carries: none for one that carries none, and for one not there.
    pub(crate) fn nets_of(&self, place: PlaceId, token: TokenId) -> Vec<&Net> {
        // A subnet that a read arc reads whole is the one net of such a token.
        if crate::place::is_whole_subnet(token) {
            return self.subnet(place).into_iter().collect();
        }
        let Some(slot) = slot_of(&self.places, place) else {
            return Vec::new();
        };
        let Some(nested) = slot.meta.nested else {
            return Vec::new();
        };
        let value = match slot.position(token) {
            Some(at) => &slot.tokens[at].1,
            None => match slot.taken.binary_search_by_key(&token, |each| each.token) {
                Ok(at) => &slot.taken[at].value,
                Err(_) => return Vec::new(),
            },
        };
        (nested.nets)(&**value)
            .into_iter()
            .map(|(_, inner)| inner)
            .collect()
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
}

/// Holders, each with when it was launched and where its net is in a walk
/// of the tree from the net asked, in the order every listing of holders
/// gives them: by launch; at the same instant, by the walk across nets;
/// then by firing id within a net.
fn in_holders_order(mut found: Vec<(SystemTime, usize, Holder)>) -> Vec<Holder> {
    found.sort_by_key(|&(launched_at, walked, holder)| (launched_at, walked, holder.firing.0));
    found.into_iter().map(|(_, _, holder)| holder).collect()
}

/// Every token `flight` took or reads, with the arc that did it, in arc
/// order, each arc's own order kept: an arc takes or reads, never both.
pub(super) fn tokens_of(flight: &crate::transition::Flight) -> Vec<InputToken> {
    let taken = flight
        .consumed
        .iter()
        .zip(&flight.arcs)
        .map(|(&(place, id), &arc)| InputToken {
            arc,
            place,
            id,
            does: Does::Take,
        });
    let read = flight
        .reading
        .iter()
        .zip(&flight.read_arcs)
        .filter(|((_, id), _)| !crate::place::is_whole_subnet(*id))
        .map(|(&(place, id), &arc)| InputToken {
            arc,
            place,
            id,
            does: Does::Read,
        });
    let mut tokens: Vec<InputToken> = taken.chain(read).collect();
    tokens.sort_by_key(|token| token.arc);
    tokens
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn holder(firing: u64, net: u64) -> Holder {
        Holder {
            firing: FiringId::new(firing),
            transition: TransitionId::new(0),
            net: NetId(net),
            reserved: false,
            between_tries: false,
            cancel_asked: false,
        }
    }

    /// Launched at the same instant, the firing of the net met first in a
    /// walk of the tree comes first, whatever the ids; and among one net's,
    /// the lower id; an earlier launch comes before both.
    #[test]
    fn holders_go_by_launch_then_walk_then_id() {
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
            .map(|each| (each.firing.get(), each.net.0))
            .collect();
        assert_eq!(ordered, [(8, 7), (3, 2), (5, 2), (1, 9)]);
    }
}
