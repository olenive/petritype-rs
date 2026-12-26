//! [`Activity`]: a pulse and an ember for every place and transition, fed by
//! a net's events and decaying on two clocks.

use std::time::Duration;

use petritype::{
    Event, FailureKind, FiringId, InputToken, Net, PlaceId, PlacedToken, Snapshot, Topology,
    TransitionId,
};
use petritype_layout::LayoutNode;

use crate::delta::{Delta, PlaceDelta, TransitionDelta};
use crate::log::{Entry, Standing, placed, taken};
use crate::settings::{ActivitySettings, Clock, halving};

/// One place's activity at one moment, as [`Activity::place`] reads it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub struct PlaceActivity {
    /// The fast level, 0 to 1.
    pub pulse: f32,
    /// The slow level, 0 to 1.
    pub ember: f32,
    /// The recent balance of tokens added against taken, from -1 (draining)
    /// to 1 (filling), moving on the ember's clock and half-life.
    pub flow: f32,
    /// The standing token count, as the model last heard it.
    pub count: usize,
}

/// One transition's activity at one moment, as [`Activity::transition`]
/// reads it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub struct TransitionActivity {
    /// The fast level, 0 to 1. Held at 1 while the transition is in flight.
    pub pulse: f32,
    /// The slow level, 0 to 1.
    pub ember: f32,
    /// 1 when the transition has just failed, decaying with the pulse's
    /// clock and half-life. A renderer draws the failed colour while it
    /// lasts.
    pub failure: f32,
    /// Whether a firing of the transition is in flight: from its first
    /// launch until its last firing in flight lands or fails.
    pub in_flight: bool,
}

/// A net's activity: for every place and transition a fast level, the
/// *pulse*, and a slow one, the *ember*, each in 0 to 1, that a *hit* raises
/// and time lowers; for every place its *flow* and standing count, and for
/// every transition its failure level and whether it is in flight.
///
/// # Feeding it
///
/// Two ways, which can be mixed:
///
/// - [`apply`](Activity::apply) takes the core's [`Event`]s, as a driver or
///   a viewer drains them, and [`apply_entry`](Activity::apply_entry) the
///   same facts as an [`EventLog`](crate::EventLog) keeps them, by the same
///   rules.
/// - The hit interface takes the same facts one by one, for anything that is
///   not a core event, such as a mirror reading wire notifications:
///   [`launched`](Activity::launched),
///   [`landed`](Activity::landed), [`failed`](Activity::failed),
///   [`taken`](Activity::taken), [`added`](Activity::added) and
///   [`mutated`](Activity::mutated) with a count, and the standing state of a node, which is no hit:
///   [`set_count`](Activity::set_count) and
///   [`set_in_flight`](Activity::set_in_flight).
///
/// [`tick`](Activity::tick) advances the wall clock. Every launch advances
/// the firings clock by one for every node, before its own hit, so a firing
/// never decays the hit it gives.
///
/// # Hits
///
/// A hit adds the layer's jump to each level and clamps at 1.
///
/// - A transition takes a hit when it launches, and a smaller one
///   when it lands, [`landing_hit`](ActivitySettings::landing_hit)
///   times each jump. In flight, its pulse is held at 1 and does not decay
///   until its last firing in flight lands or fails, so a stuck transition
///   reads as steady full brightness. A failure sets its failure level
///   to 1. A landing or a failure ends its own firing, which it names by
///   id, so that a transition with several firings in flight at once (its
///   [auto-concurrency](petritype::TransitionBuilder::auto_concurrency))
///   stays in flight until the last.
/// - A place takes a pulse hit per token taken from it and per token added
///   to it, and one ember hit per event however many tokens move, so a
///   batch flashes the pulse harder and the ember counts events. Hits come
///   from firings and outside changes alike, at the moment of the event: a
///   token leaves at the launch and lands at the landing, so a place a
///   step takes from and writes to takes two ember hits. A token a firing
///   reads gives no hit. A token changed in place, by a replace, gives its
///   place one hit and leaves the flow alone, since nothing entered or left.
///   Each token added raises its flow by
///   [`flow_gain`](ActivitySettings::flow_gain) and each taken lowers it,
///   clamped to -1 to 1.
/// - A firing of a transition that
///   [waits for its launch](petritype::TransitionBuilder::waits_for_launch)
///   takes its tokens at its reservation, its places taking their hits and
///   counts then, and the transition takes no hit and is not in flight
///   until the launch, which moves no token.
/// - A firing moves the flow once, at its landing or failure, with what its
///   launch or its reservation took and what it puts back in one balance, so a place a long
///   transition function empties and refills reads even rather than
///   draining while the function runs. Its hits and counts move at each end
///   as they happen. The hit interface's [`taken`](Activity::taken) and
///   [`added`](Activity::added) move the flow at once.
///
/// # Its account, for a record
///
/// The model keeps a running account of what it applied, a [`Delta`]: the
/// firings, whether the staleness dim was lifted, and per node its hits,
/// its balance, its count and its time in flight.
/// [`take_delta`](Activity::take_delta) hands it over and starts a fresh
/// one, which is what a [`Recorder`](crate::Recorder) bins, and
/// [`apply_delta`](Activity::apply_delta) applies one to a model under that
/// model's settings, which is how a [`Record`](crate::Record) replays. The
/// account holds one entry per node touched since it was last taken, so a
/// model nobody records stays as small as its net.
///
/// A delta keeps how much happened and loses the order it happened in. A
/// model that applies a bin's delta and then ticks by the bin's width
/// stands, at the bin's end, within one bin's decay of the live model on
/// the wall clock, since the live model decayed the bin's earlier hits for
/// part of it and the replay decays them all for the whole of it. On the
/// firings clock it stands exactly where the live model stood when the bin
/// held at most one firing and every hit in it came at or after that
/// firing's launch: the replay decays by the bin's firings before every
/// hit in it, and gives a transition its full hits and then its landing
/// hits, and a place its ember hits, one at a time as the live model did.
/// A place's pulse takes its hits at once, which is the same when the place
/// had one event in the bin or its pulse reaches 1; and a transition that
/// launches and lands within one bin replays with its pulse raised by its
/// hits rather than held at 1, which is the same at a pulse jump of 1.
///
/// # What it knows of the net
///
/// The ids and names of its places and transitions, from the [`Topology`]
/// it was built from, and nothing else: it holds no reference to the net.
/// An event naming a node it does not know is ignored, so a net whose
/// topology changed wants a new `Activity`. Its memory follows the nodes it
/// knows, whatever their ids: a model of a few nodes with large ids, read
/// from a record's grid, is as small as their number.
#[derive(Debug, Clone, PartialEq)]
pub struct Activity {
    settings: ActivitySettings,
    /// Which slot of the tables below holds each place.
    place_slots: Slots,
    /// Which slot of the tables below holds each transition.
    transition_slots: Slots,
    place_names: Vec<String>,
    transition_names: Vec<String>,
    places: Vec<PlaceActivity>,
    transitions: Vec<TransitionActivity>,
    /// How much of the staleness dim's fade is left: 1 when it is lifted,
    /// halving toward 0 while it is in force. The floor is applied on
    /// reading, so a change to it takes effect at once.
    fade: f32,
    /// Launches seen.
    firings: u64,
    /// Per transition, its firings in flight; each transition's
    /// [`in_flight`](TransitionActivity::in_flight) says whether it has any.
    flights: Vec<Flights>,
    /// What the model applied since the account was last taken. Each
    /// entry's count and in-flight state are read off the model when it is
    /// taken. `None` for a model a replay or a player folds, which nobody
    /// takes an account of.
    account: Option<Delta>,
}

/// One transition's firings in flight, and those reserved and waiting for
/// their launch, which are not in flight. A landing or a failure ends its own
/// firing, found by its id among those in flight and then among those
/// reserved, or else one of those known only by the transition, or else
/// none.
#[derive(Debug, Clone, PartialEq, Default)]
struct Flights {
    /// Each firing in flight known by its id, in the order the model heard
    /// of them, with the places of what its launch or its reservation took,
    /// held so that the flow counts the taking and the landing as one
    /// exchange: none for a taking the model did not see.
    known: Vec<(FiringId, Vec<PlaceId>)>,
    /// How many more are known only by the transition: read off a snapshot,
    /// or set by a host that knows only that the transition is in flight.
    unidentified: u64,
    /// Each firing reserved and not launched, by its id, in the order the
    /// model heard of them, with the places of what its reservation took.
    reserved: Vec<(FiringId, Vec<PlaceId>)>,
}

impl Flights {
    fn is_empty(&self) -> bool {
        self.known.is_empty() && self.unidentified == 0
    }

    /// A firing launched, with what its launch took: a firing already known
    /// takes what this launch took in place of what it held.
    fn launch(&mut self, firing: FiringId, taken: Vec<PlaceId>) {
        self.reserved.retain(|(f, _)| *f != firing);
        match self.known.iter_mut().find(|(f, _)| *f == firing) {
            Some((_, held)) => *held = taken,
            None => self.known.push((firing, taken)),
        }
    }

    /// A firing reserved, with what its reservation took, not in flight: a
    /// firing already reserved takes what this one took in place of what it
    /// held.
    fn reserve(&mut self, firing: FiringId, taken: Vec<PlaceId>) {
        match self.reserved.iter_mut().find(|(f, _)| *f == firing) {
            Some((_, held)) => *held = taken,
            None => self.reserved.push((firing, taken)),
        }
    }

    /// A firing launched that took nothing at its launch: in flight, holding
    /// what its reservation took, none for a reservation the model did not
    /// see.
    fn launch_reserved(&mut self, firing: FiringId) {
        let held = match self.reserved.iter().position(|(f, _)| *f == firing) {
            Some(at) => self.reserved.remove(at).1,
            None => Vec::new(),
        };
        self.launch(firing, held);
    }

    /// A firing ended, by the rule on [`Flights`]: the places its launch or
    /// its reservation took, none for a firing whose taking the model did
    /// not see.
    fn end(&mut self, firing: FiringId) -> Vec<PlaceId> {
        if let Some(at) = self.known.iter().position(|(f, _)| *f == firing) {
            self.known.remove(at).1
        } else if let Some(at) = self.reserved.iter().position(|(f, _)| *f == firing) {
            self.reserved.remove(at).1
        } else {
            self.unidentified = self.unidentified.saturating_sub(1);
            Vec::new()
        }
    }
}

/// Which slot of a model's tables holds each node: the ids it was given,
/// in order. A net's ids run from 0 with no gap, which is the common case
/// and finds a slot with no search.
#[derive(Debug, Clone, PartialEq)]
enum Slots {
    /// The ids `0..n`, each in the slot of its own index.
    Dense(usize),
    /// Any other ids, in order, each in the slot of its place among them.
    Sparse(Vec<u32>),
}

impl Slots {
    /// The slots of `ids`, which are in order with no repeat.
    fn of(ids: Vec<u32>) -> Slots {
        if ids
            .iter()
            .enumerate()
            .all(|(slot, &id)| id as usize == slot)
        {
            Slots::Dense(ids.len())
        } else {
            Slots::Sparse(ids)
        }
    }

    /// The slot of the node of index `index`, or `None` for one not given.
    fn slot(&self, index: u32) -> Option<usize> {
        match self {
            Slots::Dense(len) => ((index as usize) < *len).then_some(index as usize),
            Slots::Sparse(ids) => ids.binary_search(&index).ok(),
        }
    }

    /// The index of the node in `slot`.
    fn index(&self, slot: usize) -> u32 {
        match self {
            // A dense table of more than `u32::MAX` slots cannot be made:
            // its ids are `u32`s.
            Slots::Dense(_) => slot as u32,
            Slots::Sparse(ids) => ids[slot],
        }
    }
}

impl Activity {
    /// An activity for the net `topology` describes, every level at 0, every
    /// count at 0 and nothing in flight.
    ///
    /// A net's seeded tokens are setup and never reported as events, so a
    /// net in process is better built with [`from_net`](Activity::from_net),
    /// and a mirror sets each place's count with
    /// [`set_count`](Activity::set_count).
    pub fn new(topology: &Topology, settings: ActivitySettings) -> Activity {
        Activity::named(
            topology.places.iter().map(|p| (p.id, p.name.clone())),
            topology.transitions.iter().map(|t| (t.id, t.name.clone())),
            settings,
        )
    }

    /// An activity for a net known by its places' and transitions' ids and
    /// names, every level at 0, every count at 0 and nothing in flight: what
    /// [`new`](Activity::new) reads off a [`Topology`], for a feed that has
    /// none, such as a mirror of a net in another process.
    ///
    /// The model knows exactly the nodes given, in any order, and room is
    /// made for those alone, so a few nodes with large ids, or with gaps
    /// between their ids, cost no more than their number. An id given twice
    /// takes the later name. An id not given is a node the model does not
    /// know.
    pub fn named(
        places: impl IntoIterator<Item = (PlaceId, String)>,
        transitions: impl IntoIterator<Item = (TransitionId, String)>,
        settings: ActivitySettings,
    ) -> Activity {
        let (place_slots, place_names) =
            by_index(places.into_iter().map(|(id, name)| (id.index(), name)));
        let (transition_slots, transition_names) =
            by_index(transitions.into_iter().map(|(id, name)| (id.index(), name)));
        Activity {
            settings,
            place_slots,
            transition_slots,
            places: vec![PlaceActivity::default(); place_names.len()],
            transitions: vec![TransitionActivity::default(); transition_names.len()],
            flights: vec![Flights::default(); transition_names.len()],
            place_names,
            transition_names,
            fade: 1.0,
            firings: 0,
            account: Some(Delta::default()),
        }
    }

    /// The same model, keeping no account: what a replay or a player folds,
    /// which nobody takes a delta of, so that a fold does not build one up
    /// and a checkpoint does not copy it.
    pub(crate) fn without_account(mut self) -> Activity {
        self.account = None;
        self
    }

    /// An activity for `net` as it stands: its topology, each place's count,
    /// its firings in flight and its firings reserved, by their ids, every
    /// level at 0. The net is read once and not held.
    pub fn from_net(net: &Net, settings: ActivitySettings) -> Activity {
        let mut activity = Activity::new(&net.topology(), settings);
        for (place, info) in net.places() {
            activity.set_count(place, info.count);
        }
        for each in net.firings_in_flight() {
            activity.firing_in_flight(each.transition, each.firing);
        }
        for each in net.firings_reserved() {
            activity.firing_reserved(each.transition, each.firing);
        }
        activity
    }

    /// The same as [`from_net`](Activity::from_net), from a [`Snapshot`],
    /// which counts each transition's firings and names none: those in
    /// flight are known only by their transition, and those reserved are not
    /// known, since a snapshot gives no reading of them.
    ///
    /// A transition with no firing reserved has as many in flight as its
    /// firings neither landed nor failed. One with a firing reserved as well
    /// is given those launched and neither landed nor failed, at least one:
    /// fewer than it has when a firing of it was reserved and then ended
    /// with no launch, which its counts do not tell apart.
    pub fn from_snapshot(snapshot: &Snapshot, settings: ActivitySettings) -> Activity {
        let mut activity = Activity::new(&snapshot.topology(), settings);
        for (place, info) in snapshot.places() {
            activity.set_count(place, info.count);
        }
        for (transition, info) in snapshot.transitions() {
            if !info.in_flight {
                continue;
            }
            let counts = info.counts;
            let firings = if info.reserved {
                counts
                    .launched
                    .saturating_sub(counts.landed.saturating_add(counts.failed))
            } else {
                counts.unended()
            };
            activity.unidentified_in_flight(transition, firings.max(1));
        }
        activity
    }

    // ----- the feed -------------------------------------------------------

    /// Takes one of the core's events: the hits it implies, by the rules on
    /// [`Activity`].
    ///
    /// - [`Reserved`](Event::Reserved): the tokens it took are taken, as a
    ///   launch takes them, and the firing waits for its launch, the
    ///   transition taking no hit and not in flight.
    /// - [`Launched`](Event::Launched): the transition
    ///   [launches](Activity::launched), and the tokens it took are taken:
    ///   their places' hits and counts move now, and the flow waits for the
    ///   firing's end. A token it read stays where it is, with no hit. The
    ///   launch of a firing reserved takes none: its reservation took them.
    /// - [`Landed`](Event::Landed): the firing
    ///   [lands](Activity::landed), and its produced tokens are
    ///   added. The flow takes what its launch took and what landed as one
    ///   exchange, so a place the firing empties and refills stays even.
    /// - [`Failed`](Event::Failed): the firing [fails](Activity::failed),
    ///   or, [cancelled](FailureKind::Cancelled), is
    ///   [cancelled](Activity::cancelled), which is no failure; and the
    ///   tokens it put back come back with hits and counts, the flow where
    ///   it was.
    /// - [`Added`](Event::Added) and [`Removed`](Event::Removed): a token
    ///   added to or taken from the place.
    /// - [`Mutated`](Event::Mutated): a token [changed](Activity::mutated)
    ///   in the place.
    ///
    /// A landing whose launch the model did not see, such as one in
    /// flight when the model was built, moves the flow by only what it
    /// lands. A step or a fire is a launch and a landing, or a failure, with
    /// no time between.
    ///
    /// Everything else changes no level. [`Nested`](Event::Nested) is an
    /// inner net's event, which a thumbnail of that net takes, not this one;
    /// and after [`Resynced`](Event::Resynced) the counts are unknown until a caller
    /// sets them again with [`set_count`](Activity::set_count).
    pub fn apply(&mut self, event: &Event) {
        match event {
            Event::Reserved {
                firing,
                transition,
                tokens,
                ..
            } => self.on_reserved(*transition, *firing, tokens),
            Event::Launched {
                firing,
                transition,
                tokens,
                ..
            } => self.on_launched(*transition, *firing, tokens.as_deref()),
            Event::Landed {
                firing,
                transition,
                produced,
                ..
            } => self.on_landed(*transition, *firing, produced),
            Event::Failed {
                firing,
                transition,
                kind,
                put_back,
                ..
            } => self.on_failed(*transition, *firing, *kind, put_back),
            Event::Added { place, .. } => self.added(*place, 1),
            Event::Removed { place, .. } => self.taken(*place, 1),
            Event::Mutated { place, .. } => self.mutated(*place, 1),
            // `Event` is `#[non_exhaustive]`; what is left moves no token.
            _ => {}
        }
    }

    /// Takes one [`Entry`] of an [`EventLog`](crate::EventLog): an event's
    /// entry by the same rules, and the same code, as
    /// [`apply`](Activity::apply) takes the event, so a model fed the entries
    /// of a log stands where the model fed the events stood. The two entries
    /// a host adds when it corrects the model are no hit:
    /// [`Count`](Entry::Count) is [`set_count`](Activity::set_count) and
    /// [`InFlight`](Entry::InFlight) is
    /// [`set_in_flight`](Activity::set_in_flight).
    pub fn apply_entry(&mut self, entry: &Entry) {
        match entry {
            Entry::Reserved {
                firing,
                transition,
                tokens,
                ..
            } => self.on_reserved(*transition, *firing, tokens),
            Entry::Launched {
                firing,
                transition,
                tokens,
                ..
            } => self.on_launched(*transition, *firing, tokens.as_deref()),
            Entry::Landed {
                firing,
                transition,
                produced,
                ..
            } => self.on_landed(*transition, *firing, produced),
            Entry::Failed {
                firing,
                transition,
                kind,
                put_back,
                ..
            } => self.on_failed(*transition, *firing, *kind, put_back),
            Entry::Added { place, .. } => self.added(*place, 1),
            Entry::Removed { place, .. } => self.taken(*place, 1),
            Entry::Mutated { place, .. } => self.mutated(*place, 1),
            Entry::Count { place, count } => self.set_count(*place, *count),
            Entry::InFlight { transition, on } => self.set_in_flight(*transition, *on),
        }
    }

    /// A [`Reserved`](Event::Reserved): the tokens it took are taken, their
    /// hits and counts now, the flow held for the firing's end, and the
    /// firing waits for its launch, the transition not in flight.
    fn on_reserved(&mut self, transition: TransitionId, firing: FiringId, tokens: &[InputToken]) {
        let taken: Vec<PlaceId> = taken(tokens).map(|(place, _)| place).collect();
        self.change_flights(transition, |flights| flights.reserve(firing, taken.clone()));
        self.move_tokens(&taken, &[]);
    }

    /// A [`Launched`](Event::Launched): the transition launches and the
    /// tokens it took are taken, their hits and counts now, the flow held
    /// for the firing's end. With no tokens, for a firing reserved, nothing
    /// moves: the flow holds what its reservation took.
    fn on_launched(
        &mut self,
        transition: TransitionId,
        firing: FiringId,
        tokens: Option<&[InputToken]>,
    ) {
        let Some(tokens) = tokens else {
            self.launch(transition, firing, None);
            return;
        };
        let taken: Vec<PlaceId> = taken(tokens).map(|(place, _)| place).collect();
        self.launch(transition, firing, Some(taken.clone()));
        self.move_tokens(&taken, &[]);
    }

    /// A [`Landed`](Event::Landed): the firing lands and its produced
    /// tokens land, the flow taking what its launch took and what landed as
    /// one exchange.
    fn on_landed(&mut self, transition: TransitionId, firing: FiringId, produced: &[PlacedToken]) {
        let held = self.land(transition, firing);
        let produced: Vec<PlaceId> = placed(produced).map(|(place, _)| place).collect();
        self.move_tokens(&[], &produced);
        self.shift_flow(&held, &produced);
    }

    /// A [`Failed`](Event::Failed): the firing fails, or is cancelled, and
    /// the tokens it put back are back where they were, the flow where it
    /// was.
    fn on_failed(
        &mut self,
        transition: TransitionId,
        firing: FiringId,
        kind: FailureKind,
        put_back: &[PlacedToken],
    ) {
        let put_back: Vec<PlaceId> = placed(put_back).map(|(place, _)| place).collect();
        if kind == FailureKind::Cancelled {
            self.cancelled(transition, firing);
        } else {
            self.failed(transition, firing);
        }
        self.move_tokens(&[], &put_back);
    }

    /// A firing of a transition launched: the firings clock advances by
    /// one, the staleness dim is lifted, the transition takes a hit, and it
    /// is in flight, its pulse held at 1 until its last firing in flight
    /// lands or fails.
    ///
    /// `firing` pairs the launch with the landing or failure that ends it. A
    /// firing the model knows as reserved is launched from its reservation.
    pub fn launched(&mut self, transition: TransitionId, firing: FiringId) {
        self.launch(transition, firing, None);
    }

    /// A firing of a transition landed, and a hit of
    /// [`landing_hit`](ActivitySettings::landing_hit) times each jump. The
    /// firing is out of flight: the one of that id, or else one known only
    /// by the transition, or else none. With no other firing of it in
    /// flight, the transition is out of flight too, and its pulse decays
    /// again from where it was held. The staleness dim is lifted; the
    /// firings clock does not move, since the launch counted this firing.
    pub fn landed(&mut self, transition: TransitionId, firing: FiringId) {
        self.land(transition, firing);
    }

    /// A firing of a transition failed: out of flight as a landing is, its
    /// transition's failure level set to 1, and the staleness dim lifted.
    /// Its launch counted the firing, so the firings clock does not move,
    /// whether or not the model saw the launch.
    pub fn failed(&mut self, transition: TransitionId, firing: FiringId) {
        self.lift();
        self.change_flights(transition, |flights| {
            flights.end(firing);
        });
        if let Some(t) = self.transition_mut(transition) {
            t.failure = 1.0;
        }
        if let Some(e) = self.note_transition(transition) {
            e.failures = e.failures.saturating_add(1);
        }
    }

    /// A firing of a transition cancelled, by its program or by a reset:
    /// out of flight as a landing is, and the staleness dim lifted, but no
    /// failure, since nothing in the net failed; no hit either, since
    /// nothing landed.
    pub fn cancelled(&mut self, transition: TransitionId, firing: FiringId) {
        self.lift();
        self.change_flights(transition, |flights| {
            flights.end(firing);
        });
    }

    /// [`launched`](Activity::launched), holding the places of what the
    /// launch took for the firing's end: with `None`, what its reservation
    /// took, none for a reservation the model did not see.
    fn launch(&mut self, transition: TransitionId, firing: FiringId, taken: Option<Vec<PlaceId>>) {
        self.firing();
        self.change_flights(transition, |flights| match taken {
            Some(taken) => flights.launch(firing, taken),
            None => flights.launch_reserved(firing),
        });
        self.hit(transition, 1.0);
        if let Some(e) = self.note_transition(transition) {
            e.fires = e.fires.saturating_add(1);
        }
    }

    /// [`landed`](Activity::landed), giving back the places of what the
    /// firing's launch took: none for a launch the model did not see.
    fn land(&mut self, transition: TransitionId, firing: FiringId) -> Vec<PlaceId> {
        self.lift();
        let held = self
            .change_flights(transition, |flights| flights.end(firing))
            .unwrap_or_default();
        self.hit(transition, self.settings.landing_hit);
        if let Some(e) = self.note_transition(transition) {
            e.landings = e.landings.saturating_add(1);
        }
        held
    }

    /// `n` tokens were taken from a place: `n` pulse hits and one ember hit,
    /// its flow lowered by `n` times the gain, and its count by `n`, never
    /// below 0.
    pub fn taken(&mut self, place: PlaceId, n: usize) {
        self.touch(place, n, 0);
    }

    /// `n` tokens were added to a place: `n` pulse hits and one ember hit,
    /// its flow raised by `n` times the gain, and its count by `n`.
    pub fn added(&mut self, place: PlaceId, n: usize) {
        self.touch(place, 0, n);
    }

    /// `n` tokens were changed in place, by a replace:
    /// `n` pulse hits and one ember hit, and the flow and the count as they
    /// were, since nothing entered or left.
    pub fn mutated(&mut self, place: PlaceId, n: usize) {
        self.hit_place(place, n);
    }

    /// The standing count of a place, as read from the net or the wire. No
    /// hit: the base glow follows the count at once.
    pub fn set_count(&mut self, place: PlaceId, total: usize) {
        if let Some(p) = self.place_mut(place)
            && p.count != total
        {
            p.count = total;
            self.note_place(place);
        }
    }

    /// Whether a transition stands in flight, as read from the net or the
    /// wire by a host that knows the transition and not its firings. No hit;
    /// in flight, its pulse is held at 1.
    ///
    /// In flight, a transition with no firing in flight has one, known only
    /// by the transition, which the next landing or failure of it whose
    /// firing the model does not know ends; one in flight already keeps the
    /// firings it has. Out of flight, every firing of it in flight is ended,
    /// and what their launches took is no longer held for the flow; its
    /// firings reserved, which are not in flight, stay.
    pub fn set_in_flight(&mut self, transition: TransitionId, in_flight: bool) {
        self.change_flights(transition, |flights| {
            if !in_flight {
                flights.known.clear();
                flights.unidentified = 0;
            } else if flights.is_empty() {
                flights.unidentified = 1;
            }
        });
    }

    /// A firing in flight, known by its id, whose launch the model did not
    /// see: what a model or a player begins with.
    pub(crate) fn firing_in_flight(&mut self, transition: TransitionId, firing: FiringId) {
        self.change_flights(transition, |flights| {
            if !flights.known.iter().any(|(f, _)| *f == firing) {
                flights.known.push((firing, Vec::new()));
            }
        });
    }

    /// A firing reserved, known by its id, whose reservation the model did
    /// not see: what a model or a player begins with.
    pub(crate) fn firing_reserved(&mut self, transition: TransitionId, firing: FiringId) {
        self.change_flights(transition, |flights| {
            if !flights.reserved.iter().any(|(f, _)| *f == firing) {
                flights.reserved.push((firing, Vec::new()));
            }
        });
    }

    /// `n` more firings in flight known only by their transition: what a
    /// model or a player begins with.
    pub(crate) fn unidentified_in_flight(&mut self, transition: TransitionId, n: u64) {
        self.change_flights(transition, |flights| {
            flights.unidentified = flights.unidentified.saturating_add(n);
        });
    }

    /// Advances the wall clock by `dt`: every level on that clock decays,
    /// and the staleness dim fades the whole while it is in force. Each
    /// transition in flight counts `dt` in the account as time in flight.
    pub fn tick(&mut self, dt: Duration) {
        let seconds = dt.as_secs_f32();
        let ms = dt.as_secs_f64() * 1000.0;
        if ms > 0.0
            && let Some(account) = &mut self.account
        {
            for (slot, t) in self.transitions.iter().enumerate() {
                if t.in_flight {
                    let id = TransitionId::new(self.transition_slots.index(slot));
                    account.transitions.entry(id).or_default().in_flight_ms += ms;
                }
            }
        }
        self.decay(Clock::Wall, seconds);
        match self.settings.stale_half_life_secs {
            Some(half_life) if self.settings.stale_dim() => {
                self.fade *= halving(half_life, seconds);
            }
            _ => self.fade = 1.0,
        }
    }

    // ----- the account -------------------------------------------------------

    /// What the model applied since the account was last taken, handed
    /// over, and a fresh account started: the [`Delta`] a recorder bins.
    /// Each place in it carries its count as it stands now and each
    /// transition its in-flight state. A model a replay or a player folds
    /// keeps no account, and hands over an empty delta.
    pub fn take_delta(&mut self) -> Delta {
        let mut delta = self
            .account
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default();
        for (place, e) in &mut delta.places {
            if let Some(p) = self.place(*place) {
                e.count = p.count;
            }
        }
        for (transition, e) in &mut delta.transitions {
            if let Some(t) = self.transition(*transition) {
                e.in_flight = t.in_flight;
            }
        }
        delta
    }

    /// The model's standing state as a [`Delta`] with no hit: each place
    /// holding tokens with its count, and each transition in flight, as
    /// [`standing_state`](Activity::standing_state) reads them. A recorder
    /// that starts on a model already running takes it first, so that a
    /// replay of its record starts from the counts that stood. The account
    /// is left as it is.
    pub fn standing(&self) -> Delta {
        self.standing_state().to_delta()
    }

    /// The model's standing state: each place holding tokens with its
    /// count, each firing in flight, by its id or, when the model knows
    /// none, by its transition, and each firing reserved it knows. An [`EventLog`](crate::EventLog) started on
    /// a model already running takes it as its base, so that a replay of the
    /// log starts from the counts that stood.
    pub fn standing_state(&self) -> Standing {
        // The slots are in the order of their ids, so the counts are too.
        let counts = self
            .places
            .iter()
            .enumerate()
            .filter(|(_, p)| p.count > 0)
            .map(|(slot, p)| (PlaceId::new(self.place_slots.index(slot)), p.count))
            .collect();
        let mut firings = Vec::new();
        let mut reserved = Vec::new();
        let mut unidentified = Vec::new();
        for (slot, flights) in self.flights.iter().enumerate() {
            let transition = TransitionId::new(self.transition_slots.index(slot));
            firings.extend(
                flights
                    .known
                    .iter()
                    .map(|(firing, _)| (*firing, transition)),
            );
            reserved.extend(
                flights
                    .reserved
                    .iter()
                    .map(|(firing, _)| (*firing, transition)),
            );
            if flights.unidentified > 0 {
                unidentified.push((transition, flights.unidentified));
            }
        }
        Standing::of(counts, firings, reserved, unidentified)
    }

    /// Applies a [`Delta`] under this model's settings, as a replay of a
    /// record does: the firings clock moves by the delta's firings first,
    /// as the live model decayed everyone before each firing's own hit;
    /// then each transition takes its hits one at a time, a full jump per
    /// launch and then [`landing_hit`](ActivitySettings::landing_hit) of one
    /// per landing, and its failure level is set to 1 if it failed; each
    /// place takes its hits, its ember's one at a time, its balance by the
    /// [flow gain](ActivitySettings::flow_gain) and its count; each
    /// transition's in-flight state is set, and the staleness dim is lifted
    /// if the delta lifted it.
    ///
    /// The wall clock is not in a delta: a replay
    /// [ticks](Activity::tick) by the bin's width after each. The order
    /// inside the delta is lost, with the consequences on [`Activity`]. The
    /// account takes what was applied, as it does for any other feed.
    pub fn apply_delta(&mut self, delta: &Delta) {
        if delta.firings > 0 {
            self.firings = self.firings.saturating_add(u64::from(delta.firings));
            self.decay(Clock::Firings, delta.firings as f32);
            if let Some(account) = &mut self.account {
                account.firings = account.firings.saturating_add(delta.firings);
            }
        }
        let land = self.settings.landing_hit;
        for (&transition, e) in &delta.transitions {
            // One at a time, the launches before the landings, as the live
            // model gives a firing launched and landed in the bin.
            self.hit_times(transition, 1.0, e.fires);
            self.hit_times(transition, land, e.landings);
            if e.failures > 0
                && let Some(t) = self.transition_mut(transition)
            {
                t.failure = 1.0;
            }
            if let Some(a) = self.note_transition(transition) {
                a.fires = a.fires.saturating_add(e.fires);
                a.landings = a.landings.saturating_add(e.landings);
                a.failures = a.failures.saturating_add(e.failures);
            }
        }
        for (&place, e) in &delta.places {
            self.raise_place(place, e.pulse_hits, e.ember_hits);
            self.shift(place, e.balance);
            self.set_count(place, e.count);
        }
        for (&transition, e) in &delta.transitions {
            self.set_in_flight(transition, e.in_flight);
        }
        if delta.lifted {
            self.lift();
        }
    }

    // ----- reading ----------------------------------------------------------

    /// The settings the model runs by.
    pub fn settings(&self) -> &ActivitySettings {
        &self.settings
    }

    /// Replaces the settings. The levels stay where they are and move by the
    /// new values from now on.
    pub fn set_settings(&mut self, settings: ActivitySettings) {
        self.settings = settings;
    }

    /// A place's levels, flow and count, or `None` for a place the model
    /// does not know.
    pub fn place(&self, place: PlaceId) -> Option<PlaceActivity> {
        self.place_slot(place).map(|slot| self.places[slot])
    }

    /// A transition's levels, failure and in-flight state, or `None` for a
    /// transition the model does not know.
    pub fn transition(&self, transition: TransitionId) -> Option<TransitionActivity> {
        self.transition_slot(transition)
            .map(|slot| self.transitions[slot])
    }

    /// A place's base glow, from its count by the
    /// [count curve](ActivitySettings::count_curve); 0 for a place the model
    /// does not know.
    pub fn base(&self, place: PlaceId) -> f32 {
        self.place(place)
            .map_or(0.0, |p| self.settings.base(p.count))
    }

    /// The glow to draw a node with, in 0 to 1: its two levels by the
    /// [glow mode](ActivitySettings::glow), for a place no less than its
    /// [base](Activity::base), and the whole times the
    /// [freshness](Activity::freshness). 0 for a node the model does not
    /// know.
    pub fn glow(&self, node: LayoutNode) -> f32 {
        let glow = match node {
            LayoutNode::Place(id) => self.place(id).map_or(0.0, |p| {
                self.settings
                    .glow
                    .combine(p.pulse, p.ember)
                    .max(self.settings.base(p.count))
            }),
            LayoutNode::Transition(id) => self
                .transition(id)
                .map_or(0.0, |t| self.settings.glow.combine(t.pulse, t.ember)),
        };
        glow * self.freshness()
    }

    /// How far the staleness dim has left the picture, 1 when it is lifted:
    /// the factor every glow is drawn at. While the dim is in force (some
    /// layer on the firings clock) it fades on its own half-life of wall time
    /// toward the [floor](ActivitySettings::stale_floor), never below it,
    /// and comes back to 1 at the next fire, launch, landing or failure.
    /// A token added from outside does not restore it.
    pub fn freshness(&self) -> f32 {
        let floor = self.settings.stale_floor.clamp(0.0, 1.0);
        floor + (1.0 - floor) * self.fade
    }

    /// How many fires and launches the model has seen: the firings clock.
    pub fn firings(&self) -> u64 {
        self.firings
    }

    /// How many places the model knows.
    pub fn place_count(&self) -> usize {
        self.places.len()
    }

    /// How many transitions the model knows.
    pub fn transition_count(&self) -> usize {
        self.transitions.len()
    }

    /// A place's name, from the topology the model was built from.
    pub fn place_name(&self, place: PlaceId) -> Option<&str> {
        self.place_slot(place)
            .map(|slot| self.place_names[slot].as_str())
    }

    /// A transition's name, from the topology the model was built from.
    pub fn transition_name(&self, transition: TransitionId) -> Option<&str> {
        self.transition_slot(transition)
            .map(|slot| self.transition_names[slot].as_str())
    }

    /// The place with this name, for a feed that knows nodes by name.
    pub fn place_named(&self, name: &str) -> Option<PlaceId> {
        let slot = self.place_names.iter().position(|n| n == name)?;
        Some(PlaceId::new(self.place_slots.index(slot)))
    }

    /// The transition with this name, for a feed that knows nodes by name.
    pub fn transition_named(&self, name: &str) -> Option<TransitionId> {
        let slot = self.transition_names.iter().position(|n| n == name)?;
        Some(TransitionId::new(self.transition_slots.index(slot)))
    }

    // ----- inside -----------------------------------------------------------

    fn transition_mut(&mut self, transition: TransitionId) -> Option<&mut TransitionActivity> {
        let slot = self.transition_slot(transition)?;
        Some(&mut self.transitions[slot])
    }

    fn place_mut(&mut self, place: PlaceId) -> Option<&mut PlaceActivity> {
        let slot = self.place_slot(place)?;
        Some(&mut self.places[slot])
    }

    /// The slot of a place the model knows.
    fn place_slot(&self, place: PlaceId) -> Option<usize> {
        self.place_slots.slot(place.index())
    }

    /// The slot of a transition the model knows.
    fn transition_slot(&self, transition: TransitionId) -> Option<usize> {
        self.transition_slots.slot(transition.index())
    }

    /// A known place's entry in the account, made if it has none; `None`
    /// for a place the model does not know, or a model with no account.
    fn note_place(&mut self, place: PlaceId) -> Option<&mut PlaceDelta> {
        self.place_slot(place)?;
        Some(self.account.as_mut()?.places.entry(place).or_default())
    }

    /// A known transition's entry in the account, made if it has none;
    /// `None` for a transition the model does not know, or a model with no
    /// account.
    fn note_transition(&mut self, transition: TransitionId) -> Option<&mut TransitionDelta> {
        self.transition_slot(transition)?;
        Some(
            self.account
                .as_mut()?
                .transitions
                .entry(transition)
                .or_default(),
        )
    }

    /// The staleness dim lifted by an end of a firing, and the account told.
    fn lift(&mut self) {
        self.fade = 1.0;
        if let Some(account) = &mut self.account {
            account.lifted = true;
        }
    }

    /// A hit of `fraction` times each layer's jump on a transition. A pulse
    /// held in flight stays at 1.
    fn hit(&mut self, transition: TransitionId, fraction: f32) {
        self.hit_times(transition, fraction, 1);
    }

    /// `times` hits of `fraction` times each layer's jump on a transition,
    /// one after another. A pulse held in flight stays at 1.
    fn hit_times(&mut self, transition: TransitionId, fraction: f32, times: u32) {
        let (pulse, ember) = (self.settings.pulse.jump, self.settings.ember.jump);
        if let Some(t) = self.transition_mut(transition) {
            t.pulse = if t.in_flight {
                1.0
            } else {
                raise_times(t.pulse, fraction * pulse, times)
            };
            t.ember = raise_times(t.ember, fraction * ember, times);
        }
    }

    /// One launch anywhere in the net: the firings clock advances, and the
    /// staleness dim is lifted.
    fn firing(&mut self) {
        self.firings += 1;
        if let Some(account) = &mut self.account {
            account.firings = account.firings.saturating_add(1);
        }
        self.lift();
        self.decay(Clock::Firings, 1.0);
    }

    /// Every level on `clock` decays by `amount` of it: the pulse and the
    /// failure by the pulse's half-life, the ember and the flow by the
    /// ember's. A pulse held in flight does not decay.
    fn decay(&mut self, clock: Clock, amount: f32) {
        let pulse = self.settings.pulse.decay(clock, amount);
        let ember = self.settings.ember.decay(clock, amount);
        if pulse == 1.0 && ember == 1.0 {
            return;
        }
        for p in &mut self.places {
            p.pulse *= pulse;
            p.ember *= ember;
            p.flow *= ember;
        }
        for t in &mut self.transitions {
            if !t.in_flight {
                t.pulse *= pulse;
            }
            t.failure *= pulse;
            t.ember *= ember;
        }
    }

    /// Changes a transition's firings in flight and keeps its in-flight
    /// state in step: in flight while it has any, its pulse held at 1, and a
    /// change of that state noted in the account. `None` for a transition
    /// the model does not know.
    fn change_flights<R>(
        &mut self,
        transition: TransitionId,
        change: impl FnOnce(&mut Flights) -> R,
    ) -> Option<R> {
        let slot = self.transition_slot(transition)?;
        let result = change(&mut self.flights[slot]);
        let in_flight = !self.flights[slot].is_empty();
        let t = &mut self.transitions[slot];
        let changed = t.in_flight != in_flight;
        t.in_flight = in_flight;
        if in_flight {
            t.pulse = 1.0;
        }
        if changed {
            self.note_transition(transition);
        }
        Some(result)
    }

    /// Tokens leave and land with the flow left alone, one token for each
    /// place named: each place touched once, its hits and its count moving
    /// by all it lost and gained.
    fn move_tokens(&mut self, taken: &[PlaceId], added: &[PlaceId]) {
        for (place, out, into) in tally(taken, added) {
            self.hit_place(place, out + into);
            self.recount(place, out, into);
        }
    }

    /// The flow alone: each place touched takes the balance of all it lost
    /// and gained in one tally, so a place that lost a token and got one
    /// back stays where it was.
    fn shift_flow(&mut self, taken: &[PlaceId], added: &[PlaceId]) {
        for (place, out, into) in tally(taken, added) {
            self.balance(place, out, into);
        }
    }

    /// `hits` hits on a place's pulse, one per token, and one on its ember
    /// if there are any, since the ember counts events.
    fn hit_place(&mut self, place: PlaceId, hits: usize) {
        let hits = u32::try_from(hits).unwrap_or(u32::MAX);
        self.raise_place(place, hits, hits.min(1));
    }

    /// `pulse_hits` jumps on a place's pulse, all at once, and `ember_hits`
    /// on its ember, one after another as the events that gave them came,
    /// each clamped at 1, and the account told.
    fn raise_place(&mut self, place: PlaceId, pulse_hits: u32, ember_hits: u32) {
        if pulse_hits == 0 && ember_hits == 0 {
            return;
        }
        let (pulse, ember) = (self.settings.pulse.jump, self.settings.ember.jump);
        if let Some(p) = self.place_mut(place) {
            p.pulse = raise(p.pulse, pulse_hits as f32 * pulse);
            p.ember = raise_times(p.ember, ember, ember_hits);
        }
        if let Some(e) = self.note_place(place) {
            e.pulse_hits = e.pulse_hits.saturating_add(pulse_hits);
            e.ember_hits = e.ember_hits.saturating_add(ember_hits);
        }
    }

    /// A place lost `taken` tokens and gained `added`: a pulse hit for each
    /// and one ember hit, its count and its flow.
    fn touch(&mut self, place: PlaceId, taken: usize, added: usize) {
        self.hit_place(place, taken + added);
        self.recount(place, taken, added);
        self.balance(place, taken, added);
    }

    /// A place's count after it lost `taken` tokens and gained `added`,
    /// never below 0.
    fn recount(&mut self, place: PlaceId, taken: usize, added: usize) {
        if let Some(p) = self.place_mut(place) {
            let count = p.count.saturating_sub(taken).saturating_add(added);
            if count != p.count {
                p.count = count;
                self.note_place(place);
            }
        }
    }

    /// A place's flow after it lost `taken` tokens and gained `added`: the
    /// gain times the balance, clamped to -1 to 1.
    fn balance(&mut self, place: PlaceId, taken: usize, added: usize) {
        let signed = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
        self.shift(place, signed(added) - signed(taken));
    }

    /// A place's flow moved by `balance` tokens, added less taken, times the
    /// gain and clamped to -1 to 1, and the account told.
    fn shift(&mut self, place: PlaceId, balance: i64) {
        if balance == 0 {
            return;
        }
        let gain = self.settings.flow_gain;
        if let Some(p) = self.place_mut(place) {
            p.flow = (p.flow + balance as f32 * gain).clamp(-1.0, 1.0);
        }
        if let Some(e) = self.note_place(place) {
            e.balance = e.balance.saturating_add(balance);
        }
    }
}

/// The tokens of one event by place, one token for each place named: for
/// each place touched, in the order first touched, how many left it and how
/// many landed in it.
fn tally(taken: &[PlaceId], added: &[PlaceId]) -> Vec<(PlaceId, usize, usize)> {
    let mut tally: Vec<(PlaceId, usize, usize)> = Vec::new();
    let moves = taken
        .iter()
        .map(|&place| (place, 1, 0))
        .chain(added.iter().map(|&place| (place, 0, 1)));
    for (place, out, into) in moves {
        match tally.iter_mut().find(|(p, ..)| *p == place) {
            Some(entry) => {
                entry.1 += out;
                entry.2 += into;
            }
            None => tally.push((place, out, into)),
        }
    }
    tally
}

/// The slots of the nodes given by index, and their names in slot order:
/// each index once, with the last name it came with.
fn by_index(named: impl Iterator<Item = (u32, String)>) -> (Slots, Vec<String>) {
    let mut named: Vec<(u32, String)> = named.collect();
    // Stable, so that of two names for one index the later stays later.
    named.sort_by_key(|(index, _)| *index);
    let mut ids: Vec<u32> = Vec::with_capacity(named.len());
    let mut names: Vec<String> = Vec::with_capacity(named.len());
    for (index, name) in named {
        if ids.last() == Some(&index) {
            *names.last_mut().expect("a name for each id") = name;
        } else {
            ids.push(index);
            names.push(name);
        }
    }
    (Slots::of(ids), names)
}

/// A level raised by `by` and clamped to 0 to 1.
fn raise(level: f32, by: f32) -> f32 {
    (level + by).clamp(0.0, 1.0)
}

/// A level raised by `by` `times` times, one after another, each clamped:
/// the live model's arithmetic, which one raise by the sum misses in the
/// last bit. It stops once a raise changes nothing, as at 1.
fn raise_times(level: f32, by: f32, times: u32) -> f32 {
    let mut level = level;
    for _ in 0..times {
        let next = raise(level, by);
        if next == level {
            break;
        }
        level = next;
    }
    level
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;
    use std::sync::{Mutex, mpsc};

    use petritype::{
        Does, FailureKind, FiringId, Launch, Lent, NetBuilder, Outcome, TakeArc, TokenId,
    };

    use super::*;
    use crate::settings::{GlowMode, LayerSettings};

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    /// Token 0 taken from `place`.
    fn take(place: PlaceId) -> InputToken {
        InputToken {
            arc: 0,
            place,
            id: TokenId::new(0),
            does: Does::Take,
        }
    }

    /// Token 0 placed in `place`.
    fn put(place: PlaceId) -> PlacedToken {
        PlacedToken {
            arc: 0,
            place,
            id: TokenId::new(0),
        }
    }

    fn launched(transition: TransitionId, firing: u64, tokens: Vec<InputToken>) -> Event {
        Event::Launched {
            firing: FiringId::new(firing),
            transition,
            launched_at: std::time::SystemTime::UNIX_EPOCH,
            tokens: Some(tokens),
            launch_value: petritype::control::Value::None,
            due_at: None,
            deadline_at: None,
            room_reserved: Vec::new(),
            left_behind: Vec::new(),
            times: None,
            amounts: vec![],
        }
    }

    fn landed(transition: TransitionId, firing: u64, produced: Vec<PlacedToken>) -> Event {
        Event::Landed {
            firing: FiringId::new(firing),
            transition,
            produced,
            note: None,
            amounts: vec![],
        }
    }

    fn failed(transition: TransitionId, firing: u64, put_back: Vec<PlacedToken>) -> Event {
        Event::Failed {
            firing: FiringId::new(firing),
            transition,
            kind: FailureKind::TransitionFunction,
            error: "no".to_owned(),
            put_back,
            abandoned: false,
            amounts: vec![],
        }
    }

    /// `In -> Go -> Out`, and `Side -> Other -> Out`.
    fn topology() -> Topology {
        let mut b = NetBuilder::new();
        let input = b.place::<u32>("In");
        let out = b.place::<u32>("Out");
        let side = b.place::<u32>("Side");
        b.transition(
            "Go",
            (TakeArc::new(input).named("input"),),
            (out.named("out").passing_on("input"),),
            |n: Lent<u32>| (n.pass_on(),),
        );
        b.transition(
            "Other",
            (TakeArc::new(side).named("side"),),
            (out.named("out").passing_on("side"),),
            |n: Lent<u32>| (n.pass_on(),),
        );
        b.build().expect("the net builds").topology()
    }

    const IN: PlaceId = PlaceId::new(0);
    const OUT: PlaceId = PlaceId::new(1);
    const SIDE: PlaceId = PlaceId::new(2);
    const GO: TransitionId = TransitionId::new(0);
    const OTHER: TransitionId = TransitionId::new(1);

    /// The plainest firing hit, for the tests of the layers: the firings
    /// clock moves and the transition takes one full hit, its pulse not
    /// held. A launch gives the same hit and then holds the pulse at 1 in
    /// flight, which would hide what these tests look at.
    fn fire(a: &mut Activity, transition: TransitionId) {
        a.firing();
        a.hit(transition, 1.0);
    }

    fn activity(settings: ActivitySettings) -> Activity {
        Activity::new(&topology(), settings)
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_hit_raises_a_level_by_the_jump_and_clamps_at_one() {
        let mut a = activity(ActivitySettings::default());
        a.added(IN, 1);
        let p = a.place(IN).unwrap();
        assert_eq!((p.pulse, p.ember), (1.0, 0.05));
        a.added(IN, 1);
        let p = a.place(IN).unwrap();
        assert_eq!(p.pulse, 1.0, "the pulse clamps");
        assert!(close(p.ember, 0.1), "the ember climbs: {p:?}");
        let mut settings = ActivitySettings::default();
        settings.ember.jump = 0.4;
        let mut a = activity(settings);
        for _ in 0..3 {
            a.added(IN, 1);
        }
        assert_eq!(a.place(IN).unwrap().ember, 1.0, "and clamps too");
        // A smaller jump shows the add before the clamp.
        let mut settings = ActivitySettings::default();
        settings.pulse.jump = 0.4;
        let mut a = activity(settings);
        fire(&mut a, GO);
        assert!(close(a.transition(GO).unwrap().pulse, 0.4));
        fire(&mut a, GO);
        // The second firing first decays nothing (wall clock), then adds.
        assert!(close(a.transition(GO).unwrap().pulse, 0.8));
        fire(&mut a, GO);
        assert_eq!(a.transition(GO).unwrap().pulse, 1.0);
    }

    #[test]
    fn a_place_takes_one_ember_hit_per_event_and_a_pulse_hit_per_token() {
        let mut settings = ActivitySettings::default();
        settings.pulse.jump = 0.1;
        let landed = |n: usize| {
            let mut a = activity(settings.clone());
            a.apply(&landed(GO, 1, vec![put(OUT); n]));
            a.place(OUT).unwrap()
        };
        let (ten, one) = (landed(10), landed(1));
        assert_eq!(ten.ember, one.ember, "the ember counts the event");
        assert_eq!(one.ember, 0.05);
        assert!(
            close(ten.pulse, 1.0) && close(one.pulse, 0.1),
            "{ten:?} {one:?}"
        );
        assert_eq!((ten.count, one.count), (10, 1));
    }

    #[test]
    fn one_half_life_halves_a_level() {
        let mut a = activity(ActivitySettings::default());
        fire(&mut a, GO);
        a.tick(ms(300));
        let t = a.transition(GO).unwrap();
        assert!(close(t.pulse, 0.5), "{t:?}");
        assert!(close(t.ember, 0.05 * 0.5f32.powf(0.3 / 20.0)), "{t:?}");
        a.tick(ms(300));
        assert!(close(a.transition(GO).unwrap().pulse, 0.25));
        // Ticking in small steps comes to the same.
        let mut b = activity(ActivitySettings::default());
        fire(&mut b, GO);
        for _ in 0..30 {
            b.tick(ms(20));
        }
        assert!(close(b.transition(GO).unwrap().pulse, 0.25));
    }

    #[test]
    fn in_flight_holds_the_pulse_and_landing_releases_it() {
        let mut a = activity(ActivitySettings::default());
        a.launched(GO, FiringId::new(1));
        a.tick(Duration::from_secs(10));
        let t = a.transition(GO).unwrap();
        assert!(t.in_flight);
        assert_eq!(t.pulse, 1.0, "held through ten seconds");
        assert!(t.ember < 0.05, "the ember is not held");
        a.landed(GO, FiringId::new(1));
        let t = a.transition(GO).unwrap();
        assert!(!t.in_flight);
        assert_eq!(t.pulse, 1.0, "released from full");
        a.tick(ms(300));
        assert!(close(a.transition(GO).unwrap().pulse, 0.5), "and decaying");
    }

    /// `Orders -Cook-> Plates`, `Cook` with two firings in flight at most,
    /// and three orders; and what lets the first two orders' calls go:
    /// the transition function of order `n` waits until the `n`th sends, or
    /// is dropped, so that each lands where the test says.
    fn kitchen() -> (Net, TransitionId, PlaceId, PlaceId, [mpsc::Sender<()>; 2]) {
        let [(go_1, gate_1), (go_2, gate_2)] = [(); 2].map(|()| mpsc::channel::<()>());
        let gates = [gate_1, gate_2].map(Mutex::new);
        let mut b = NetBuilder::new();
        let orders = b.place::<u32>("Orders");
        let plates = b.place::<u32>("Plates");
        b.seed(orders, [1, 2, 3]);
        let mut cook = b.transition(
            "Cook",
            (TakeArc::new(orders).named("order"),),
            (plates.named("plate").passing_on("order"),),
            move |n: Lent<u32>| {
                if let Some(gate) = gates.get(*n as usize - 1) {
                    // Let go by a send, or by the sender dropped.
                    let _ = gate.lock().unwrap().recv();
                }
                (n.pass_on(),)
            },
        );
        cook.auto_concurrency(2);
        let cook = cook.id();
        let net = b.build().expect("the kitchen builds");
        (net, cook, orders.id(), plates.id(), [go_1, go_2])
    }

    /// Launches a cook, with room for both cooks' calls at once.
    fn launch_cook(net: &mut Net, cook: TransitionId) -> petritype::Firing {
        let two = Launch {
            threads: NonZeroUsize::new(2),
            wait: false,
        };
        net.fire_with(cook, two)
            .expect("a cook launches")
            .expect("named, so launched")
    }

    /// Waits for `firing` to end: how it ended.
    fn ended(net: &mut Net, firing: petritype::Firing) -> Outcome {
        let mut outcomes = net.wait(&[firing]).expect("a firing of this net");
        outcomes
            .remove(0)
            .into_outcome()
            .expect("a launched firing ends")
    }

    fn feed(a: &mut Activity, net: &mut Net) {
        for event in net.drain_events() {
            a.apply(&event);
        }
    }

    #[test]
    fn a_transition_is_in_flight_until_its_last_firing_lands_whichever_lands_first() {
        for second_lands_first in [false, true] {
            let (mut net, cook, orders, plates, [go_1, go_2]) = kitchen();
            net.record_events(true);
            let mut a = Activity::from_net(&net, ActivitySettings::default());
            let gain = a.settings().flow_gain;
            let first = launch_cook(&mut net, cook);
            let second = launch_cook(&mut net, cook);
            feed(&mut a, &mut net);
            let ((early, go_early), (late, go_late)) = if second_lands_first {
                ((second, go_2), (first, go_1))
            } else {
                ((first, go_1), (second, go_2))
            };
            go_early.send(()).expect("its function waits");
            assert!(ended(&mut net, early).landed(), "one lands");
            feed(&mut a, &mut net);
            let t = a.transition(cook).unwrap();
            assert!(t.in_flight, "a firing is still in flight");
            assert!(a.take_delta().transitions[&cook].in_flight);
            let flow = |a: &Activity, place| a.place(place).unwrap().flow;
            assert!(close(flow(&a, orders), -gain) && close(flow(&a, plates), gain));
            a.tick(Duration::from_secs(10));
            assert_eq!(a.transition(cook).unwrap().pulse, 1.0, "held");
            // The last landing takes what its own launch took, held for it
            // since: one more order out and one more plate in.
            let (out, into) = (flow(&a, orders), flow(&a, plates));
            go_late.send(()).expect("its function waits");
            assert!(ended(&mut net, late).landed(), "the other lands");
            feed(&mut a, &mut net);
            assert!(close(flow(&a, orders), out - gain), "{second_lands_first}");
            assert!(close(flow(&a, plates), into + gain));
            assert!(!a.transition(cook).unwrap().in_flight);
            assert!(!a.take_delta().transitions[&cook].in_flight);
            a.tick(ms(300));
            assert!(close(a.transition(cook).unwrap().pulse, 0.5), "released");
        }
    }

    #[test]
    fn a_firing_in_flight_before_the_model_began_ends_by_its_own_landing() {
        let (mut net, cook, _, _, [go_before, go_after]) = kitchen();
        net.record_events(true);
        let before = launch_cook(&mut net, cook);
        drop(net.drain_events());
        // Read off the net, the firing is known by its id; off a snapshot,
        // by its transition alone.
        let from_net = Activity::from_net(&net, ActivitySettings::default());
        let snapshot = net.snapshot().expect("a snapshot");
        let from_snapshot = Activity::from_snapshot(&snapshot, ActivitySettings::default());
        let after = launch_cook(&mut net, cook);
        let launch: Vec<Event> = net.drain_events().collect();
        // Both firings in flight, both known only by the transition.
        let both = Activity::from_snapshot(
            &net.snapshot().expect("a snapshot"),
            ActivitySettings::default(),
        );
        go_before.send(()).expect("its function waits");
        assert!(ended(&mut net, before).landed(), "it lands");
        let first_landing: Vec<Event> = net.drain_events().collect();
        go_after.send(()).expect("its function waits");
        assert!(ended(&mut net, after).landed(), "it lands");
        let last_landing: Vec<Event> = net.drain_events().collect();
        for (mut a, events) in [
            (from_net, [&launch[..], &first_landing, &last_landing]),
            (from_snapshot, [&launch[..], &first_landing, &last_landing]),
            (both, [&[][..], &first_landing, &last_landing]),
        ] {
            for (k, (events, in_flight)) in events.into_iter().zip([true, true, false]).enumerate()
            {
                for event in events {
                    a.apply(event);
                }
                assert_eq!(a.transition(cook).unwrap().in_flight, in_flight, "{k}");
            }
        }
    }

    #[test]
    fn an_end_takes_its_own_firing_or_else_one_known_only_by_its_transition() {
        let mut a = activity(ActivitySettings::default());
        let in_flight = |a: &Activity| a.transition(GO).unwrap().in_flight;
        a.launched(GO, FiringId::new(1));
        // A landing of a firing the model never saw launched ends no other.
        a.landed(GO, FiringId::new(7));
        assert!(in_flight(&a));
        // In flight already: a host's word adds no firing.
        a.set_in_flight(GO, true);
        a.landed(GO, FiringId::new(1));
        assert!(!in_flight(&a));
        // A host's word puts one in flight known only by the transition,
        // which an end of a firing the model does not know takes.
        a.set_in_flight(GO, true);
        a.launched(GO, FiringId::new(2));
        a.failed(GO, FiringId::new(8));
        assert!(in_flight(&a), "firing 2 is in flight");
        a.failed(GO, FiringId::new(2));
        assert!(!in_flight(&a));
        // Out of flight by a host's word, every firing is out.
        a.launched(GO, FiringId::new(3));
        a.launched(GO, FiringId::new(4));
        a.set_in_flight(GO, false);
        assert!(!in_flight(&a));
        a.landed(GO, FiringId::new(3));
        assert!(!in_flight(&a));
        assert_eq!(a.standing_state(), Standing::default());
    }

    #[test]
    fn in_flight_holds_the_pulse_and_a_failure_releases_it() {
        let mut a = activity(ActivitySettings::default());
        a.launched(GO, FiringId::new(1));
        a.tick(Duration::from_secs(1));
        a.failed(GO, FiringId::new(1));
        let t = a.transition(GO).unwrap();
        assert!(!t.in_flight);
        assert_eq!((t.pulse, t.failure), (1.0, 1.0));
        assert_eq!(a.firings(), 1, "the launch counted the firing");
        a.tick(ms(300));
        let t = a.transition(GO).unwrap();
        assert!(close(t.pulse, 0.5) && close(t.failure, 0.5), "{t:?}");
        // A failure whose launch the model did not see ends a firing
        // counted elsewhere: no firing, and no hit.
        a.failed(OTHER, FiringId::new(2));
        assert_eq!(a.firings(), 1);
        let t = a.transition(OTHER).unwrap();
        assert_eq!((t.pulse, t.failure, t.in_flight), (0.0, 1.0, false));
    }

    /// A firing cancelled, by its program or by a reset, is no failure: the
    /// transition leaves flight as at a landing, and its failure level
    /// stays where it was, by the hit interface and by the event alike.
    #[test]
    fn a_cancelled_firing_is_not_shown_as_a_failure() {
        let mut a = activity(ActivitySettings::default());
        a.launched(GO, FiringId::new(1));
        a.cancelled(GO, FiringId::new(1));
        let t = a.transition(GO).unwrap();
        assert_eq!((t.failure, t.in_flight), (0.0, false));

        let mut a = activity(ActivitySettings::default());
        a.apply(&launched(GO, 1, vec![take(IN)]));
        a.apply(&Event::Failed {
            firing: FiringId::new(1),
            transition: GO,
            kind: FailureKind::Cancelled,
            error: "the firing was cancelled before it landed".to_owned(),
            put_back: vec![put(IN)],
            abandoned: true,
            amounts: vec![],
        });
        let t = a.transition(GO).unwrap();
        assert_eq!((t.failure, t.in_flight), (0.0, false), "{t:?}");

        a.apply(&launched(GO, 2, vec![take(IN)]));
        a.apply(&Event::Failed {
            firing: FiringId::new(2),
            transition: GO,
            kind: FailureKind::TimedOut,
            error: "late".to_owned(),
            put_back: vec![put(IN)],
            abandoned: true,
            amounts: vec![],
        });
        assert_eq!(
            a.transition(GO).unwrap().failure,
            1.0,
            "running out of time is a failure"
        );
    }

    #[test]
    fn a_landing_hit_is_the_fraction_of_the_jump() {
        let mut a = activity(ActivitySettings::default());
        a.launched(GO, FiringId::new(1));
        a.landed(GO, FiringId::new(1));
        // The launch's ember hit, then half of it again.
        assert!(close(a.transition(GO).unwrap().ember, 0.05 + 0.025));
        // A landing whose launch the model never saw shows it in the
        // pulse too: a mirror that joined while the transition function
        // ran.
        a.landed(OTHER, FiringId::new(2));
        let t = a.transition(OTHER).unwrap();
        assert!(close(t.pulse, 0.5) && close(t.ember, 0.025), "{t:?}");
        assert_eq!(a.firings(), 1, "a landing is no firing");
    }

    #[test]
    fn flow_rises_with_tokens_added_falls_with_tokens_taken_and_decays_to_zero() {
        let mut a = activity(ActivitySettings::default());
        a.added(OUT, 2);
        assert!(close(a.place(OUT).unwrap().flow, 0.5));
        a.taken(IN, 1);
        assert!(close(a.place(IN).unwrap().flow, -0.25));
        a.added(OUT, 10);
        assert_eq!(a.place(OUT).unwrap().flow, 1.0, "clamped at 1");
        a.taken(IN, 10);
        assert_eq!(a.place(IN).unwrap().flow, -1.0, "and at -1");
        // On the ember's half-life: 20 s halves it, and the sign stays.
        a.tick(Duration::from_secs(20));
        assert!(close(a.place(OUT).unwrap().flow, 0.5));
        assert!(close(a.place(IN).unwrap().flow, -0.5));
        a.tick(Duration::from_secs(400));
        assert!(a.place(OUT).unwrap().flow.abs() < 1e-5);
        // A token in and one out leave the balance where it was.
        a.added(OUT, 1);
        a.taken(OUT, 1);
        assert!(a.place(OUT).unwrap().flow.abs() < 1e-5);
    }

    #[test]
    fn counts_follow_tokens_taken_and_added_and_never_go_below_zero() {
        let mut a = activity(ActivitySettings::default());
        a.set_count(IN, 3);
        assert!(close(a.base(IN), 0.875));
        a.taken(IN, 2);
        assert_eq!(a.place(IN).unwrap().count, 1);
        assert!(close(a.base(IN), 0.5));
        a.taken(IN, 5);
        assert_eq!(a.place(IN).unwrap().count, 0);
        // The glow is no less than the base, whatever the levels.
        a.set_count(OUT, 2);
        assert!(close(a.glow(LayoutNode::Place(OUT)), 0.75));
    }

    #[test]
    fn under_the_firings_clock_a_level_halves_after_its_half_life_in_firings_elsewhere() {
        let mut settings = ActivitySettings::default();
        settings.pulse.clock = Clock::Firings;
        settings.stale_half_life_secs = None;
        let mut a = activity(settings);
        fire(&mut a, GO);
        assert_eq!(a.transition(GO).unwrap().pulse, 1.0, "its own firing first");
        for _ in 0..3 {
            fire(&mut a, OTHER);
        }
        assert!(close(a.transition(GO).unwrap().pulse, 0.5));
        // While nothing fires, it holds, however long.
        a.tick(Duration::from_secs(3600));
        assert!(close(a.transition(GO).unwrap().pulse, 0.5));
        // A landing or a token added from outside is no firing.
        a.landed(OTHER, FiringId::new(1));
        a.added(IN, 1);
        assert!(close(a.transition(GO).unwrap().pulse, 0.5));
        // The ember is still on the wall clock: the hour took it.
        assert!(a.transition(GO).unwrap().ember < 1e-5);
        for n in 2..5 {
            a.launched(OTHER, FiringId::new(n));
            a.landed(OTHER, FiringId::new(n));
        }
        assert!(
            close(a.transition(GO).unwrap().pulse, 0.25),
            "launches count"
        );
    }

    #[test]
    fn the_staleness_dim_fades_the_whole_and_a_firing_restores_it() {
        let mut settings = ActivitySettings {
            stale_floor: 0.0,
            ..ActivitySettings::default()
        };
        settings.ember.clock = Clock::Firings;
        let mut a = activity(settings);
        a.set_count(OUT, 1);
        fire(&mut a, GO);
        let go = LayoutNode::Transition(GO);
        let out = LayoutNode::Place(OUT);
        a.tick(Duration::from_secs(30));
        assert!(close(a.freshness(), 0.5));
        // The pulse (wall clock) is gone; the ember (firings) holds, drawn at
        // half; the base is dimmed too.
        assert!(close(a.glow(go), 0.05 * 0.5), "{}", a.glow(go));
        assert!(close(a.glow(out), 0.5 * 0.5));
        a.tick(Duration::from_secs(30));
        assert!(close(a.freshness(), 0.25));
        fire(&mut a, OTHER);
        assert_eq!(a.freshness(), 1.0);
        assert!(close(a.glow(out), 0.5), "the pattern is back at full");
        // Each end of a firing restores it too, and an outside add does not.
        let ends: [fn(&mut Activity, TransitionId, FiringId); 2] =
            [Activity::landed, Activity::failed];
        for (n, end) in (1..).zip(ends) {
            a.tick(Duration::from_secs(30));
            end(&mut a, GO, FiringId::new(n));
            assert_eq!(a.freshness(), 1.0);
        }
        a.tick(Duration::from_secs(30));
        a.added(IN, 1);
        assert!(close(a.freshness(), 0.5));
        // Off, or with both layers on the wall clock, there is no dim.
        let mut off = activity(ActivitySettings::default());
        off.tick(Duration::from_secs(30));
        assert_eq!(off.freshness(), 1.0);
    }

    #[test]
    fn the_staleness_dim_fades_toward_its_floor_and_never_below() {
        let mut settings = ActivitySettings::default();
        settings.pulse.clock = Clock::Firings;
        let mut a = activity(settings.clone());
        fire(&mut a, GO);
        let go = LayoutNode::Transition(GO);
        a.tick(Duration::from_secs(30));
        // Half way from 1 to the default floor of a quarter.
        assert!(close(a.freshness(), 0.25 + 0.75 * 0.5));
        a.tick(Duration::from_secs(3600));
        assert!(close(a.freshness(), 0.25));
        // The stalled pulse still shows, at a quarter of its glow.
        assert!(close(a.glow(go), 0.25), "{}", a.glow(go));
        // A new floor applies at once, to the fade already made.
        settings.stale_floor = 0.5;
        a.set_settings(settings);
        assert!(close(a.freshness(), 0.5));
        fire(&mut a, OTHER);
        assert_eq!(a.freshness(), 1.0);
    }

    #[test]
    fn peak_and_sum_make_the_glow_from_a_pulse_and_an_ember() {
        let mut settings = ActivitySettings {
            pulse: LayerSettings {
                jump: 0.5,
                ..LayerSettings::PULSE
            },
            ember: LayerSettings {
                jump: 0.25,
                ..LayerSettings::EMBER
            },
            ..ActivitySettings::default()
        };
        let mut a = activity(settings.clone());
        fire(&mut a, GO);
        let go = LayoutNode::Transition(GO);
        // Pulse 0.5, ember 0.25.
        assert!(close(a.glow(go), 0.5), "peak");
        settings.glow = GlowMode::Sum;
        a.set_settings(settings);
        assert!(close(a.glow(go), 0.75), "sum");
        fire(&mut a, GO);
        // Pulse 1, ember 0.5: the sum clamps.
        assert_eq!(a.glow(go), 1.0);
    }

    #[test]
    fn unknown_nodes_are_ignored_and_names_find_ids() {
        let mut a = activity(ActivitySettings::default());
        a.launched(TransitionId::new(99), FiringId::new(1));
        a.landed(TransitionId::new(99), FiringId::new(1));
        a.added(PlaceId::new(99), 1);
        assert_eq!(a.place(PlaceId::new(99)), None);
        assert_eq!(a.glow(LayoutNode::Place(PlaceId::new(99))), 0.0);
        assert_eq!(a.place_named("Out"), Some(OUT));
        assert_eq!(a.transition_named("Other"), Some(OTHER));
        assert_eq!(a.place_named("Nope"), None);
        assert_eq!(a.place_name(IN), Some("In"));
        assert_eq!(a.transition_name(GO), Some("Go"));
        assert_eq!((a.place_count(), a.transition_count()), (3, 2));
    }

    #[test]
    fn a_model_built_from_names_is_the_one_built_from_the_topology() {
        let topology = topology();
        let named = Activity::named(
            topology.places.iter().map(|p| (p.id, p.name.clone())),
            topology.transitions.iter().map(|t| (t.id, t.name.clone())),
            ActivitySettings::default(),
        );
        assert_eq!(named, activity(ActivitySettings::default()));
        // Out of order, with a gap: each name at its id, and the gap no
        // node the model knows.
        let a = Activity::named(
            [(OUT, "Out".to_owned()), (IN, "In".to_owned())],
            [(OTHER, "Other".to_owned())],
            ActivitySettings::default(),
        );
        assert_eq!((a.place_count(), a.transition_count()), (2, 1));
        assert_eq!(a.place_named("Out"), Some(OUT));
        assert_eq!(a.transition_name(OTHER), Some("Other"));
        assert_eq!(a.transition_name(GO), None);
        assert_eq!(a.transition(GO), None);
        // An id given twice takes the later name.
        let twice = Activity::named(
            [(IN, "First".to_owned()), (IN, "Second".to_owned())],
            [],
            ActivitySettings::default(),
        );
        assert_eq!(twice.place_count(), 1);
        assert_eq!(twice.place_name(IN), Some("Second"));
    }

    #[test]
    fn a_model_of_a_few_nodes_with_large_ids_is_as_small_as_their_number() {
        // As a record's grid read back can name them.
        let far = PlaceId::new(1_000_000);
        let near = PlaceId::new(7);
        let late = TransitionId::new(3_000_000);
        let mut a = Activity::named(
            [(far, "Far".to_owned()), (near, "Near".to_owned())],
            [(late, "Late".to_owned())],
            ActivitySettings::default(),
        );
        assert_eq!((a.place_count(), a.transition_count()), (2, 1));
        assert_eq!(a.place(PlaceId::new(8)), None, "an id between is unknown");
        assert_eq!(a.place_named("Far"), Some(far));
        assert_eq!(a.transition_named("Late"), Some(late));
        // Every feed reaches them by their ids.
        a.added(far, 2);
        a.launched(late, FiringId::new(1));
        a.tick(ms(50));
        assert_eq!(a.place(far).map(|p| p.count), Some(2));
        assert!(a.transition(late).is_some_and(|t| t.in_flight));
        assert_eq!(
            a.standing_state(),
            Standing::of(
                vec![(far, 2)],
                vec![(FiringId::new(1), late)],
                vec![],
                vec![]
            )
        );
        let delta = a.take_delta();
        assert_eq!(delta.places[&far].count, 2);
        assert_eq!(delta.transitions[&late].in_flight_ms, 50.0);
        assert!(delta.transitions[&late].in_flight);
    }

    #[test]
    fn nested_and_switched_events_change_no_level() {
        let mut a = activity(ActivitySettings::default());
        let before = a.clone();
        let token = TokenId::new(0);
        let mut b = NetBuilder::new();
        let _ = b.place::<u32>("Unused");
        let nested_id = b.build().expect("an empty net").id();
        for inner in [
            launched(GO, 1, vec![take(IN)]),
            landed(GO, 1, vec![put(OUT)]),
        ] {
            a.apply(&Event::Nested {
                place: IN,
                token,
                net: String::new(),
                nested_id,
                event: Box::new(inner),
            });
        }
        a.apply(&Event::Switched {
            transition: GO,
            switched_on: false,
        });
        assert_eq!(a, before);
    }

    #[test]
    fn a_token_changed_in_place_hits_its_place_and_leaves_the_flow_alone() {
        let mut a = activity(ActivitySettings::default());
        a.set_count(IN, 2);
        a.added(IN, 1);
        a.tick(Duration::from_secs(20));
        let before = a.place(IN).unwrap();
        a.apply(&Event::Mutated {
            place: IN,
            token: TokenId::new(0),
            firing: None,
        });
        let after = a.place(IN).unwrap();
        assert_eq!(after.pulse, 1.0);
        assert!(
            close(after.ember, before.ember + 0.05),
            "{before:?} {after:?}"
        );
        assert_eq!((after.flow, after.count), (before.flow, before.count));
        assert_eq!(a.firings(), 0, "a change in place is no firing");
        assert_eq!(a.transition(GO).unwrap(), TransitionActivity::default());
        // Through the hit interface, `n` at once: one event, one ember hit.
        a.mutated(OUT, 3);
        assert_eq!(a.place(OUT).unwrap().ember, 0.05);
        assert_eq!(a.place(OUT).unwrap().flow, 0.0);
    }

    #[test]
    fn a_replace_lights_the_place_it_changed() {
        let mut b = NetBuilder::new();
        let counter = b.place::<u32>("Counter");
        b.seed(counter, [0]);
        b.exposed();
        let mut net = b.build().expect("the net builds");
        net.record_events(true);
        let mut a = Activity::from_net(&net, ActivitySettings::default());
        let (token, _) = net.tokens(counter.id()).next().expect("the counter");
        net.replace(counter, token, 1).expect("replaced");
        drain(&mut net, &mut a);
        let p = a.place(counter.id()).unwrap();
        assert_eq!((p.pulse, p.flow, p.count), (1.0, 0.0, 1));
    }

    #[test]
    fn a_failed_event_puts_back_what_it_took() {
        let failed = failed(GO, 1, vec![put(IN)]);
        let launched = launched(GO, 1, vec![take(IN)]);
        let start = || {
            let mut a = activity(ActivitySettings::default());
            a.set_count(IN, 1);
            a
        };
        // Launched: back again with a hit, the count as it was before the
        // launch and the flow never moved.
        let mut a = start();
        a.apply(&launched);
        assert_eq!(a.place(IN).unwrap().count, 0);
        a.tick(Duration::from_secs(5));
        a.apply(&failed);
        let p = a.place(IN).unwrap();
        assert_eq!((p.count, p.pulse, p.flow), (1, 1.0, 0.0));
        assert!(!a.transition(GO).unwrap().in_flight);
        // Put in flight by a resync: the launch was never seen, and the
        // count was set after it took the token, which is back now.
        let mut a = start();
        a.set_in_flight(GO, true);
        a.apply(&failed);
        let p = a.place(IN).unwrap();
        assert_eq!((p.count, p.flow), (2, 0.0));
        assert_eq!(
            a.firings(),
            0,
            "the failure ends a firing counted elsewhere"
        );
        // Its launch neither seen nor told: the same, the count set after
        // the launch took the token, which is back now.
        let mut a = start();
        a.apply(&failed);
        let p = a.place(IN).unwrap();
        assert_eq!((p.count, p.pulse, p.flow), (2, 1.0, 0.0));
        let t = a.transition(GO).unwrap();
        assert_eq!((t.failure, t.in_flight), (1.0, false));
        assert_eq!(
            a.firings(),
            0,
            "the failure ends a firing counted elsewhere"
        );
    }

    #[test]
    fn a_launch_and_its_landing_are_one_exchange_for_the_flow() {
        let mut a = activity(ActivitySettings::default());
        a.set_count(IN, 1);
        a.set_count(SIDE, 1);
        // `IN` loops, taken at the launch and written back at the
        // landing; `SIDE` only loses its token and `OUT` only gains one.
        a.apply(&launched(GO, 1, vec![take(IN), take(SIDE)]));
        for place in [IN, SIDE] {
            let p = a.place(place).unwrap();
            assert_eq!((p.count, p.pulse, p.flow), (0, 1.0, 0.0), "{p:?}");
        }
        a.tick(Duration::from_secs(5));
        a.apply(&landed(GO, 1, vec![put(IN), put(OUT)]));
        let (looped, side, out) = (
            a.place(IN).unwrap(),
            a.place(SIDE).unwrap(),
            a.place(OUT).unwrap(),
        );
        assert_eq!((looped.count, looped.pulse, looped.flow), (1, 1.0, 0.0));
        assert_eq!((side.count, side.flow), (0, -0.25), "drained at the end");
        assert!(side.pulse < 1e-3, "and not hit again: {side:?}");
        assert_eq!((out.count, out.pulse, out.flow), (1, 1.0, 0.25));
        // The take counts once: a landing whose launch the model did not
        // see moves the flow by only what it lands.
        a.apply(&landed(GO, 2, vec![put(OUT)]));
        assert_eq!(a.place(SIDE).unwrap().flow, -0.25);
    }

    #[test]
    fn the_traffic_light_launched_and_landed_keeps_its_light_even() {
        let mut light = crate::traffic_light::build_traffic_light().expect("it builds");
        light.net.record_events(true);
        let mut a = Activity::from_net(&light.net, ActivitySettings::default());
        let lamp = light.light.id();
        let firing = light
            .net
            .fire(light.change)
            .expect("Change launches")
            .expect("named, so launched");
        drain(&mut light.net, &mut a);
        let p = a.place(lamp).unwrap();
        assert_eq!((p.count, p.flow), (0, 0.0), "out, and no drain shown");
        a.tick(Duration::from_secs(1));
        assert!(ended(&mut light.net, firing).landed(), "it lands");
        drain(&mut light.net, &mut a);
        let p = a.place(lamp).unwrap();
        assert_eq!((p.count, p.pulse, p.flow), (1, 1.0, 0.0), "{p:?}");
    }

    #[test]
    fn the_account_shows_a_launch_balance_only_at_its_landing() {
        let token = TokenId::new(0);
        let mut a = activity(ActivitySettings::default());
        a.set_count(IN, 1);
        let start = a.take_delta();
        assert_eq!(
            start.places[&IN].count, 1,
            "the count set is in the account"
        );
        assert!(a.take_delta().is_empty(), "and taking it starts afresh");

        a.apply(&launched(GO, 1, vec![take(IN)]));
        let launch = a.take_delta();
        assert_eq!((launch.firings, launch.lifted), (1, true));
        assert_eq!(
            launch.places[&IN],
            PlaceDelta {
                pulse_hits: 1,
                ember_hits: 1,
                balance: 0,
                count: 0,
            },
            "the token left, and the flow waits"
        );
        let go = launch.transitions[&GO];
        assert_eq!((go.fires, go.landings, go.in_flight), (1, 0, true));

        // A long tick in flight counts its time.
        a.tick(Duration::from_secs(5));
        a.apply(&landed(GO, 1, vec![put(OUT)]));
        let land = a.take_delta();
        assert_eq!((land.firings, land.lifted), (0, true));
        assert_eq!(
            land.places[&IN],
            PlaceDelta {
                balance: -1,
                ..PlaceDelta::default()
            },
            "the launch's take, counted now"
        );
        assert_eq!(
            land.places[&OUT],
            PlaceDelta {
                pulse_hits: 1,
                ember_hits: 1,
                balance: 1,
                count: 1,
            }
        );
        let go = land.transitions[&GO];
        assert_eq!((go.fires, go.landings, go.in_flight), (0, 1, false));
        assert!((go.in_flight_ms - 5000.0).abs() < 1e-6, "{go:?}");

        // A token changed in place: a pulse hit and an ember hit, and no
        // balance.
        a.apply(&Event::Mutated {
            place: OUT,
            token,
            firing: None,
        });
        let changed = a.take_delta();
        assert_eq!(
            changed.places[&OUT],
            PlaceDelta {
                pulse_hits: 1,
                ember_hits: 1,
                balance: 0,
                count: 1,
            }
        );
        assert_eq!((changed.firings, changed.lifted), (0, false));
        assert!(changed.transitions.is_empty());

        // A tick with nothing in flight, or a count set to what stands,
        // leaves the account empty.
        a.tick(Duration::from_secs(1));
        a.set_count(OUT, 1);
        assert!(a.take_delta().is_empty());
    }

    #[test]
    fn the_standing_state_is_the_counts_and_the_flights_with_no_hit() {
        let mut a = activity(ActivitySettings::default());
        a.set_count(IN, 2);
        a.set_count(OUT, 1);
        a.launched(GO, FiringId::new(1));
        a.take_delta();
        let standing = a.standing();
        assert_eq!(standing.firings, 0);
        assert_eq!(
            standing
                .places
                .iter()
                .map(|(p, e)| (*p, *e))
                .collect::<Vec<_>>(),
            [
                (
                    IN,
                    PlaceDelta {
                        count: 2,
                        ..PlaceDelta::default()
                    }
                ),
                (
                    OUT,
                    PlaceDelta {
                        count: 1,
                        ..PlaceDelta::default()
                    }
                ),
            ]
        );
        assert_eq!(
            standing
                .transitions
                .iter()
                .map(|(t, e)| (*t, *e))
                .collect::<Vec<_>>(),
            [(
                GO,
                TransitionDelta {
                    in_flight: true,
                    ..TransitionDelta::default()
                }
            )]
        );
        assert!(a.take_delta().is_empty(), "the account is left alone");
        // Applied to a fresh model: the counts and the flight, and no level
        // but the pulse a flight holds.
        let mut fresh = activity(ActivitySettings::default());
        fresh.apply_delta(&standing);
        assert_eq!(
            fresh.place(IN).map(|p| (p.count, p.pulse, p.ember)),
            Some((2, 0.0, 0.0))
        );
        let go = fresh.transition(GO).unwrap();
        assert_eq!((go.in_flight, go.pulse, go.ember), (true, 1.0, 0.0));
        assert_eq!(fresh.firings(), 0);
    }

    #[test]
    fn a_delta_applied_reproduces_what_the_model_applied() {
        let token = TokenId::new(0);
        let events = [
            Event::Added {
                place: IN,
                token,
                firing: None,
            },
            launched(GO, 1, vec![take(IN)]),
            landed(GO, 1, vec![put(OUT), put(OUT)]),
            Event::Mutated {
                place: OUT,
                token,
                firing: None,
            },
            launched(OTHER, 2, vec![take(SIDE)]),
            landed(OTHER, 2, vec![put(OUT)]),
            launched(GO, 3, vec![take(IN)]),
            failed(GO, 3, vec![put(IN)]),
            Event::Removed {
                place: OUT,
                token,
                firing: None,
            },
        ];
        for clock in [Clock::Wall, Clock::Firings] {
            let mut settings = ActivitySettings::default();
            settings.pulse.clock = clock;
            settings.ember.clock = clock;
            let mut live = activity(settings.clone());
            live.set_count(SIDE, 1);
            let mut replay = activity(settings);
            replay.apply_delta(&live.take_delta());
            // One event a delta: the order lost is no order at all.
            for event in &events {
                live.apply(event);
                replay.apply_delta(&live.take_delta());
                for place in [IN, OUT, SIDE] {
                    assert_eq!(replay.place(place), live.place(place), "{event:?}");
                }
                for transition in [GO, OTHER] {
                    assert_eq!(
                        replay.transition(transition),
                        live.transition(transition),
                        "{event:?}"
                    );
                }
                assert_eq!(replay.firings(), live.firings());
                live.tick(ms(100));
                replay.tick(ms(100));
                live.take_delta();
                assert_eq!(replay.freshness(), live.freshness());
            }
        }
    }

    fn drain(net: &mut Net, activity: &mut Activity) {
        let events: Vec<Event> = net.drain_events().collect();
        for event in &events {
            activity.apply(event);
        }
    }

    /// Fires the net's choice and waits for it to land: its transition.
    ///
    /// # Panics
    ///
    /// When the net refuses, nothing can fire, or the transition function
    /// fails.
    fn fire_and_wait(net: &mut Net) -> TransitionId {
        let firing = net
            .fire_with(None, Launch::WAIT)
            .expect("the net can fire")
            .expect("something can fire");
        assert!(firing.outcome().is_some_and(Outcome::landed), "{firing:?}");
        firing.transition()
    }

    #[test]
    fn the_traffic_light_feeds_the_model_through_its_events() {
        let mut light = crate::traffic_light::build_traffic_light().expect("it builds");
        light.net.record_events(true);
        let mut a = Activity::from_net(&light.net, ActivitySettings::default());
        let (lamp, waiting, passed) = (light.light.id(), light.waiting.id(), light.passed.id());
        assert_eq!(a.place(lamp).unwrap().count, 1, "the seeded red");

        // Red to green: `Change` takes the light and puts the next one back.
        assert_eq!(fire_and_wait(&mut light.net), light.change, "Change fires");
        drain(&mut light.net, &mut a);
        let p = a.place(lamp).unwrap();
        assert_eq!((p.count, p.pulse, p.flow), (1, 1.0, 0.0), "{p:?}");
        assert!(
            close(p.ember, 0.1),
            "an ember hit for the token out at the launch and one for it in at the landing: {p:?}"
        );
        assert_eq!(a.transition(light.change).unwrap().pulse, 1.0);
        assert_eq!(a.firings(), 1);

        // Two cars from outside, then `Go` takes them both.
        light.net.put(light.waiting, "Taxi".to_owned());
        light.net.put(light.waiting, "Bus".to_owned());
        drain(&mut light.net, &mut a);
        assert_eq!(a.place(waiting).unwrap().count, 2);
        assert!(close(a.place(waiting).unwrap().flow, 0.5));
        a.tick(Duration::from_secs(20));
        assert_eq!(fire_and_wait(&mut light.net), light.go, "Go fires");
        drain(&mut light.net, &mut a);
        let w = a.place(waiting).unwrap();
        assert_eq!((w.count, w.pulse), (0, 1.0));
        assert!(close(w.flow, 0.25 - 0.5), "half of 0.5, less two tokens");
        assert_eq!(a.place(passed).unwrap().count, 2);
        assert!(close(a.place(passed).unwrap().flow, 0.5));
        assert_eq!(a.transition(light.go).unwrap().pulse, 1.0);
        // The light was only read: no hit.
        assert!(a.place(lamp).unwrap().pulse < 1e-5);
    }

    #[test]
    fn a_launched_firing_holds_its_transition_until_it_lands() {
        let mut b = NetBuilder::new();
        let input = b.place::<u32>("In");
        let out = b.place::<u32>("Out");
        b.seed(input, [1]);
        let go = b
            .transition(
                "Go",
                (TakeArc::new(input).named("input"),),
                (out.named("out").passing_on("input"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id();
        let mut net = b.build().expect("the net builds");
        net.record_events(true);
        let mut a = Activity::from_net(&net, ActivitySettings::default());

        let firing = net.fire(go).expect("enabled").expect("named, so launched");
        drain(&mut net, &mut a);
        assert!(a.transition(go).unwrap().in_flight);
        assert_eq!(a.place(input.id()).unwrap().count, 0, "taken at launch");
        assert_eq!(a.place(input.id()).unwrap().flow, 0.0, "the flow waits");
        assert_eq!(a.place(out.id()).unwrap().count, 0);
        // A model built mid-flight knows it too.
        assert!(
            Activity::from_net(&net, ActivitySettings::default())
                .transition(go)
                .unwrap()
                .in_flight
        );
        a.tick(Duration::from_secs(5));
        assert_eq!(a.transition(go).unwrap().pulse, 1.0);

        assert!(ended(&mut net, firing).landed(), "it lands");
        drain(&mut net, &mut a);
        let t = a.transition(go).unwrap();
        assert!(!t.in_flight);
        assert_eq!(a.place(out.id()).unwrap().count, 1, "landed at its landing");
        assert_eq!(a.place(out.id()).unwrap().pulse, 1.0);
        assert_eq!(a.place(out.id()).unwrap().flow, 0.25);
        assert_eq!(
            a.place(input.id()).unwrap().flow,
            -0.25,
            "drained once it lands"
        );
    }

    #[test]
    fn a_failing_function_fails_its_transition_on_either_path() {
        let mut b = NetBuilder::new();
        let input = b.place::<u32>("In");
        let out = b.place::<u32>("Out");
        b.seed(input, [1]);
        let jam = b
            .transition(
                "Jam",
                (TakeArc::new(input).named("input"),),
                (out.named("out"),),
                |_: Lent<u32>| -> Result<(u32,), std::fmt::Error> { Err(std::fmt::Error) },
            )
            .id();
        let mut net = b.build().expect("the net builds");
        net.record_events(true);
        let mut a = Activity::from_net(&net, ActivitySettings::default());

        // In one call: launched and waited for.
        let firing = net
            .fire_with(jam, Launch::WAIT)
            .expect("enabled")
            .expect("named, so launched");
        assert!(
            firing.outcome().and_then(Outcome::failure).is_some(),
            "the function fails"
        );
        drain(&mut net, &mut a);
        let t = a.transition(jam).unwrap();
        assert_eq!((t.failure, t.pulse, t.in_flight), (1.0, 1.0, false));
        assert_eq!(a.place(input.id()).unwrap().count, 1, "back");
        assert_eq!(a.place(input.id()).unwrap().pulse, 1.0, "and touched");

        a.tick(Duration::from_secs(600));
        // In two: launched, then waited for.
        let firing = net
            .fire(jam)
            .expect("enabled again")
            .expect("named, so launched");
        drain(&mut net, &mut a);
        assert_eq!(a.place(input.id()).unwrap().count, 0);
        assert!(
            ended(&mut net, firing).failure().is_some(),
            "it fails again"
        );
        drain(&mut net, &mut a);
        let t = a.transition(jam).unwrap();
        assert_eq!((t.failure, t.in_flight), (1.0, false));
        assert_eq!(a.place(input.id()).unwrap().count, 1, "back again");
        assert!(
            a.place(input.id()).unwrap().flow.abs() < 1e-6,
            "out and back"
        );
        assert_eq!(a.firings(), 2);
    }

    fn reserved(transition: TransitionId, firing: u64, tokens: Vec<InputToken>) -> Event {
        Event::Reserved {
            firing: FiringId::new(firing),
            transition,
            reserved_at: std::time::SystemTime::UNIX_EPOCH,
            tokens,
            due_at: None,
            room_reserved: Vec::new(),
            left_behind: Vec::new(),
            times: None,
            amounts: vec![],
        }
    }

    /// The launch of a firing reserved, which takes nothing.
    fn launched_reserved(transition: TransitionId, firing: u64) -> Event {
        Event::Launched {
            firing: FiringId::new(firing),
            transition,
            launched_at: std::time::SystemTime::UNIX_EPOCH,
            tokens: None,
            launch_value: petritype::control::Value::Bool(true),
            due_at: None,
            deadline_at: None,
            room_reserved: Vec::new(),
            left_behind: Vec::new(),
            times: None,
            amounts: vec![],
        }
    }

    /// A reservation takes its tokens, their places hit and counted then,
    /// and leaves its transition unhit and out of flight. Its launch moves
    /// no token and puts the transition in flight with its hit, and its
    /// landing is one exchange with what the reservation took.
    #[test]
    fn a_reservation_takes_its_tokens_and_its_launch_moves_none() {
        let mut a = activity(ActivitySettings::default());
        a.set_count(IN, 1);
        a.set_count(SIDE, 1);
        a.apply(&reserved(GO, 1, vec![take(IN), take(SIDE)]));
        for place in [IN, SIDE] {
            let p = a.place(place).unwrap();
            assert_eq!((p.count, p.pulse, p.flow), (0, 1.0, 0.0), "{p:?}");
        }
        let go = a.transition(GO).unwrap();
        assert_eq!(
            (go.in_flight, go.pulse, go.ember),
            (false, 0.0, 0.0),
            "not working"
        );
        assert_eq!(a.firings(), 0, "the firings clock waits for the launch");
        a.tick(Duration::from_secs(5));
        let rested = a.place(SIDE).unwrap();
        a.apply(&launched_reserved(GO, 1));
        let side = a.place(SIDE).unwrap();
        assert_eq!(
            (side.count, side.flow),
            (0, 0.0),
            "the launch moves no token"
        );
        assert!(side.pulse <= rested.pulse, "and gives no hit: {side:?}");
        let go = a.transition(GO).unwrap();
        assert_eq!((go.in_flight, go.pulse), (true, 1.0), "working");
        assert_eq!(a.firings(), 1);
        a.apply(&landed(GO, 1, vec![put(IN), put(OUT)]));
        let (looped, side, out) = (
            a.place(IN).unwrap(),
            a.place(SIDE).unwrap(),
            a.place(OUT).unwrap(),
        );
        assert_eq!((looped.count, looped.flow), (1, 0.0));
        assert_eq!(
            (side.count, side.flow),
            (0, -0.25),
            "what the reservation took"
        );
        assert_eq!((out.count, out.flow), (1, 0.25));
        assert!(!a.transition(GO).unwrap().in_flight);
        assert_eq!(
            a.standing_state(),
            Standing::of(vec![(IN, 1), (OUT, 1)], vec![], vec![], vec![])
        );
    }

    /// A reservation cancelled with no launch puts its tokens back and ends
    /// itself, with no failure, and a firing of its transition in flight,
    /// known only by the transition, stays in flight. A transition set out
    /// of flight keeps its reservations, which are not in flight.
    #[test]
    fn a_reservation_cancelled_ends_itself_and_none_in_flight() {
        let mut a = activity(ActivitySettings::default());
        a.set_count(IN, 1);
        a.set_in_flight(GO, true);
        a.apply(&reserved(GO, 2, vec![take(IN)]));
        assert_eq!(a.place(IN).unwrap().count, 0);
        a.apply(&Event::Failed {
            firing: FiringId::new(2),
            transition: GO,
            kind: FailureKind::Cancelled,
            error: "cancelled".to_owned(),
            put_back: vec![put(IN)],
            abandoned: false,
            amounts: vec![],
        });
        assert_eq!(a.place(IN).unwrap().count, 1, "its token back");
        let go = a.transition(GO).unwrap();
        assert_eq!(
            (go.in_flight, go.failure),
            (true, 0.0),
            "the firing in flight goes on"
        );
        a.apply(&reserved(GO, 3, vec![take(IN)]));
        a.set_in_flight(GO, false);
        assert_eq!(
            a.standing_state(),
            Standing::of(vec![], vec![], vec![(FiringId::new(3), GO)], vec![])
        );
    }

    /// A model of a net knows its firings reserved by their ids, and not in
    /// flight. One of a snapshot, which names no firing, counts a
    /// transition's firings in flight apart from those reserved, so that
    /// the landing of the one in flight ends its flight.
    #[test]
    fn a_net_s_reservations_are_known_and_a_snapshot_s_are_not_in_flight() {
        use petritype::control::Value;

        let (go, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let mut b = NetBuilder::new();
        let requests = b.place::<u32>("Requests");
        let approved = b.place::<u32>("Approved");
        b.seed(requests, [1, 2, 3]);
        let approve = b
            .transition(
                "Approve",
                (TakeArc::new(requests).named("request"),),
                (approved.named("approved").passing_on("request"),),
                move |n: Lent<u32>| {
                    gate.lock().unwrap().recv().expect("let go");
                    (n.pass_on(),)
                },
            )
            .auto_concurrency(2)
            .waits_for_launch()
            .id();
        let mut net = b.build().expect("the net builds");
        let first = net.fire(approve).expect("reserves").expect("named");
        let second = net.fire(approve).expect("reserves").expect("named");
        let first = net.launch(first.id(), Value::None).expect("launches");
        let settings = ActivitySettings::default();
        let from_net = Activity::from_net(&net, settings.clone());
        assert_eq!(
            from_net.standing_state(),
            Standing::of(
                vec![(requests.id(), 1)],
                vec![(first.id(), approve)],
                vec![(second.id(), approve)],
                vec![]
            )
        );
        let mut from_snapshot =
            Activity::from_snapshot(&net.snapshot().expect("a snapshot"), settings);
        assert!(from_snapshot.transition(approve).unwrap().in_flight);
        from_snapshot.apply(&landed(approve, first.id().get(), vec![]));
        assert!(
            !from_snapshot.transition(approve).unwrap().in_flight,
            "one firing in flight, the other reserved"
        );
        go.send(()).expect("the first function waits");
        assert!(ended(&mut net, first).landed());
        go.send(()).expect("the second function will wait");
        let second = net
            .launch_with(second.id(), Value::None, Launch::WAIT)
            .expect("launches");
        assert!(second.outcome().is_some_and(Outcome::landed));
    }
}
