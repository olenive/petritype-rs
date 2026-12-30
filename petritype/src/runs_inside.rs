//! What a run until an instant goes by when it is asked of a net inside
//! another, on a clock that stands still (`rules/time.md` 26,
//! `rules/in-rust.md` 19): the run moves the clock of the whole tree, and
//! reaches none of the nets around its own, which the scope that lent it
//! holds. It goes by what is ahead there: whether a firing is in flight, which
//! holds the clock where it is, and the first instant at which something is
//! due, past which the run does not go; and by how far the outermost net lets
//! such a run move the clock ([`HorizonForRunsInside`]).
//!
//! A run is asked in few scopes, so a scope works none of this out. While its
//! closure runs, it leaves with the tree's clock, which every net of the tree
//! holds, the parts of the net it was opened on that say what is ahead there
//! ([`OpenScope`]), and the first run that asks reads them. What it finds
//! holds until the scope ends, since the nets around do not change meanwhile,
//! but for those the same scope lent beside the run's, the other nets of one
//! token. Those are the program's to change, and nothing else can read them,
//! so each of them tells what is ahead in it as the scope begins and as each
//! of its changes is whole.
//!
//! A scope does this only on a clock that stands still: on one that moves, such
//! a run does not go by the nets around. As the run ends, it reads the same
//! parts again to say by name what is due or in flight there ([`Thing`]). What is first due
//! in the nets of a place is kept with its tokens, once a run has asked
//! ([`Queue::ahead`](crate::place::Queue::ahead)), so that the next looks again
//! only at the nets that changed since.

use std::any::Any;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::clock::DueKind;
use crate::clock::{HorizonForRunsInside, SystemTime};
use crate::ids::{Family, FiringId, TokenId, TransitionId};
use crate::ids::{NetId, PlaceId};
use crate::kept::Wait;
use crate::net::Net;
use crate::place::{Arrival, ErasedToken, PlaceSlot, is_read};
use crate::summary::{InFlight, among_alike, deadlines, next_tries};
use crate::thread_limit::{Stand, Stands, way_to};
use crate::transition::{Flight, TransitionSlot, UnderWay};
use crate::waiting::{HolderState, WaitingHolder};

/// What is ahead in some nets of a tree, as far as a run that does nothing
/// there goes by it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Ahead {
    /// Whether a firing is in flight there.
    pub(crate) in_flight: bool,
    /// The first instant at which something is due there.
    pub(crate) due: Option<SystemTime>,
}

impl Ahead {
    /// What is ahead in these nets and in those of `other`.
    pub(crate) fn and(self, other: Ahead) -> Ahead {
        Ahead {
            in_flight: self.in_flight || other.in_flight,
            due: first_of(self.due, other.due),
        }
    }
}

fn first_of(one: Option<SystemTime>, other: Option<SystemTime>) -> Option<SystemTime> {
    match (one, other) {
        (Some(one), Some(other)) => Some(one.min(other)),
        (one, other) => one.or(other),
    }
}

/// The number the next [`Opening`] in the process is given.
static NEXT_SCOPE: AtomicU64 = AtomicU64::new(0);

/// The scope that lent a net, by its number, which no other scope has: one that
/// has ended is found nowhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LentBy {
    scope: u64,
    /// Whether the net tells what is ahead in it as it changes: the program
    /// can reach it while another net runs, since the scope lent several, or
    /// a scope around it did.
    tells: bool,
}

/// A scope about to be opened, with what it will leave for a run until an
/// instant of a net it lends ([`OpenScope`]).
#[derive(Debug)]
pub(crate) struct Opening {
    number: u64,
    around: AroundIt,
    /// What is ahead in each net lent that tells it, as it last told; empty
    /// where none does.
    told: Vec<Told>,
}

/// What a net lent beside others tells of itself and the nets inside it.
#[derive(Debug, Clone)]
struct Told {
    net: NetId,
    ahead: Ahead,
    /// What that is, by name: each firing in flight, and what is due by the
    /// first instant, past which no run moves the clock. `None` while a call of
    /// the net goes on, which tells it as it ends: a run beside it begins
    /// between two calls.
    things: Option<Vec<Thing>>,
}

/// Something in a net around a run's that the run cannot do: something due, or
/// a firing in flight.
#[derive(Debug, Clone)]
pub(crate) struct Thing {
    /// Its net: where it stands in the walk down the tree, and what names it.
    pub(crate) stands: Stands,
    pub(crate) net: Called,
    /// Its transition there, with its name.
    pub(crate) transition: TransitionId,
    pub(crate) name: String,
    pub(crate) firing: Option<FiringId>,
    /// What is due, and when; `None` for a firing in flight.
    pub(crate) due: Option<(SystemTime, DueKind)>,
    /// Whether it is the deadline of a firing between tries whose transition is
    /// switched off.
    pub(crate) switched_off: bool,
    /// The firing around that holds its net, for what waits until that lets go.
    pub(crate) held: Option<Holding>,
}

impl Thing {
    /// Where it comes among the things due: by its instant, then by its net in
    /// the walk, then as a refused advance has it.
    pub(crate) fn when(&self) -> Option<(SystemTime, &Stands, (u8, u64))> {
        let (at, kind) = self.due?;
        Some((
            at,
            &self.stands,
            among_alike(self.transition.0 as usize, kind),
        ))
    }
}

/// How the library's words call a net: by its template, or by its id.
#[derive(Debug, Clone)]
pub(crate) struct Called {
    id: NetId,
    template: Option<String>,
}

impl Called {
    fn of(net: &Net) -> Called {
        #[cfg(feature = "serde")]
        let template = net.template().map(str::to_owned);
        #[cfg(not(feature = "serde"))]
        let template = None;
        Called {
            id: net.id,
            template,
        }
    }

    pub(crate) fn name(&self) -> String {
        let id = || format!("{:?}", self.id);
        self.template.clone().unwrap_or_else(id)
    }
}

/// A firing around that holds a net something is due in.
#[derive(Debug, Clone)]
pub(crate) struct Holding {
    /// When it was reserved, then its net in the walk: holders are listed so.
    since: (SystemTime, Stands),
    net: Called,
    pub(crate) holder: WaitingHolder,
    under_way: UnderWay,
    /// When it is tried again, where it is between tries.
    pub(crate) next_try_at: Option<SystemTime>,
}

impl Holding {
    /// `flight` of `slot`, of the net `of`, which holds a net by a token it
    /// `took`, or has at a port, or else reads.
    fn of(of: &Parts<'_>, index: usize, flight: &Flight, took: bool) -> Holding {
        let slot = &of.transitions[index];
        let under_way = flight.under_way();
        Holding {
            since: (flight.reserved_at, of.stands.clone()),
            net: of.net.clone(),
            holder: WaitingHolder {
                firing: flight.id,
                transition: TransitionId::of(of.family, index),
                name: slot.name.clone(),
                path: Some(way_to(of.stands)),
                state: match took {
                    true => under_way.into(),
                    false => HolderState::Reads,
                },
                cancel_asked: flight.cancel_asked(),
            },
            under_way,
            next_try_at: flight
                .next_try_at()
                .filter(|_| slot.switched_on && !flight.cancel_asked()),
        }
    }

    /// Who holds the net, in words, and until when.
    pub(crate) fn who(&self) -> String {
        format!(
            "{} of net {:?}, {}",
            crate::error::firing_of(self.holder.firing, &self.holder.name),
            self.net.name(),
            self.under_way.until()
        )
    }

    /// The one of the two that is listed first.
    fn first(one: Option<Holding>, other: Option<Holding>) -> Option<Holding> {
        let order = |each: &Holding| (each.since.clone(), each.holder.firing.0);
        one.into_iter().chain(other).min_by_key(order)
    }
}

/// How a net is held from around: by the token that carries it, or a net it is
/// inside, and at a port of a subnet it is or is inside.
#[derive(Debug, Clone, Default)]
struct HeldBy {
    token: Option<Holding>,
    port: Option<Holding>,
}

/// The parts of a net that say what is ahead in it.
struct Parts<'a> {
    net: &'a Called,
    family: Family,
    stands: &'a Stands,
    places: &'a [PlaceSlot],
    transitions: &'a [TransitionSlot],
    waits: &'a [Option<Wait>],
    rechecks: &'a [Option<SystemTime>],
}

/// What is around the net a scope is opened on.
#[derive(Debug, Clone, Copy)]
enum AroundIt {
    /// Nothing: it is the outermost net, which lets a run of a net inside it
    /// move the clock so far.
    Nothing(HorizonForRunsInside),
    /// The net of this id is itself lent.
    Lent(NetId, LentBy),
}

/// The scopes open in a tree in which a run until an instant may be asked: kept
/// with the tree's clock.
#[derive(Debug, Default)]
pub(crate) struct OpenScopes(Mutex<Vec<OpenScope>>);

/// A scope whose closure runs, with the parts of the net it was opened on that
/// say what is ahead in it. The scope has borrowed that net, so nothing else
/// reads it meanwhile, and the scope puts them back as the closure ends.
#[derive(Debug)]
struct OpenScope {
    opening: Opening,
    /// The net it was opened on.
    net: NetId,
    family: Family,
    #[cfg(feature = "serde")]
    stamp: Stamped,
    places: Vec<PlaceSlot>,
    transitions: Vec<TransitionSlot>,
    waits: Vec<Option<Wait>>,
    rechecks: Vec<Option<SystemTime>>,
    /// The nets lent, which are the closure's, and no longer in those parts.
    lent: LentNets,
    /// What is ahead in the net, but for the nets lent, once a run has asked.
    rest: Option<Ahead>,
}

/// What a net built from a template remembers of it.
#[cfg(feature = "serde")]
struct Stamped(Option<crate::template::Stamp>);

#[cfg(feature = "serde")]
impl std::fmt::Debug for Stamped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = self.0.as_ref().map(|stamp| &stamp.name);
        f.debug_tuple("Stamped").field(&name).finish()
    }
}

impl OpenScope {
    fn is(&self, by: LentBy) -> bool {
        self.opening.number == by.scope
    }

    /// What is ahead in the net the scope was opened on and the nets inside
    /// it, but for the nets lent.
    fn rest(&mut self) -> Ahead {
        *self.rest.get_or_insert_with(|| {
            let own = own_ahead(&self.transitions, &self.waits, &self.rechecks);
            own.and(ahead_inside(&self.places, Some(self.lent)).0)
        })
    }

    /// What is ahead in the nets lent that told it, but in `but`.
    fn told(&self, but: Option<NetId>) -> Ahead {
        let told = self.opening.told.iter();
        let others = told.filter(|told| Some(told.net) != but);
        others.fold(Ahead::default(), |all, told| all.and(told.ahead))
    }

    /// How many steps lead from the net the scope was opened on to those lent.
    fn steps(&self) -> usize {
        match self.lent {
            LentNets::OfToken {
                through: Some(_), ..
            } => 2,
            _ => 1,
        }
    }

    /// What that is, by name, the clock reading `now`, and in the net the scope
    /// was opened on and the nets inside it, but for the nets lent, that net
    /// standing at `stands`: each firing in flight, and what is due by the first
    /// instant or by `now`.
    fn things(&mut self, stands: &Stands, but: Option<NetId>, now: SystemTime) -> Vec<Thing> {
        let rest = self.rest();
        let told = self.opening.told.iter();
        let told = told.filter(|told| Some(told.net) != but);
        let mut found: Vec<Thing> = told
            .filter_map(|told| told.things.clone())
            .flatten()
            .collect();
        let Some(by) = rest.named_by(now) else {
            return found;
        };
        #[cfg(feature = "serde")]
        let template = self.stamp.0.as_ref().map(|stamp| stamp.name.clone());
        #[cfg(not(feature = "serde"))]
        let template = None;
        let net = Called {
            id: self.net,
            template,
        };
        let parts = Parts {
            net: &net,
            family: self.family,
            stands,
            places: &self.places,
            transitions: &self.transitions,
            waits: &self.waits,
            rechecks: &self.rechecks,
        };
        parts.things(Some(self.lent), &HeldBy::default(), by, &mut found);
        found
    }
}

impl Ahead {
    /// The instant by which what is due is named, the clock reading `now`:
    /// `None` where there is nothing to name.
    fn named_by(self, now: SystemTime) -> Option<SystemTime> {
        (self.in_flight || self.due.is_some()).then(|| self.due.map_or(now, |due| due.max(now)))
    }
}

impl Parts<'_> {
    /// Each firing in flight in the net and in the nets inside it, but in those
    /// `but` says, and what is due there by `by`, net by net in walk order, with
    /// the firing that holds the net, `held` so, into `found`.
    fn things(&self, but: Option<LentNets>, held: &HeldBy, by: SystemTime, found: &mut Vec<Thing>) {
        let thing = |index: usize, firing, due: Option<(SystemTime, DueKind)>| {
            let slot = &self.transitions[index];
            let by_token = held.token.as_ref();
            let kind = due.map(|(_, kind)| kind);
            Thing {
                stands: self.stands.clone(),
                net: self.net.clone(),
                transition: TransitionId::of(self.family, index),
                name: slot.name.clone(),
                firing,
                due,
                switched_off: matches!(kind, Some(DueKind::Deadline(id)) if !slot.switched_on
                    && slot.flight(id).is_some_and(Flight::is_between_tries)),
                held: match kind {
                    Some(DueKind::Fire | DueKind::Try(_)) => by_token.or(held.port.as_ref()),
                    Some(DueKind::Deadline(_)) => by_token,
                    Some(DueKind::Recheck) | None => None,
                }
                .cloned(),
            }
        };
        let mut dues: Vec<(SystemTime, usize, DueKind)> =
            own_dues(self.transitions, self.waits, self.rechecks).collect();
        dues.retain(|&(at, _, _)| at <= by);
        dues.sort_by_key(|&(at, index, kind)| (at, among_alike(index, kind)));
        let firing = |kind| match kind {
            DueKind::Deadline(firing) | DueKind::Try(firing) => Some(firing),
            DueKind::Fire | DueKind::Recheck => None,
        };
        found.extend(
            dues.into_iter()
                .map(|(at, index, kind)| thing(index, firing(kind), Some((at, kind)))),
        );
        let slots = self.transitions.iter().enumerate();
        let mut flying: Vec<(usize, FiringId)> = slots
            .flat_map(|(index, slot)| {
                let flights = slot.flights.iter().filter(|flight| !flight.is_waiting());
                flights.map(move |flight| (index, flight.id))
            })
            .collect();
        flying.sort_by_key(|&(index, id)| (index, id.0));
        found.extend(
            flying
                .into_iter()
                .map(|(index, id)| thing(index, Some(id), None)),
        );
        for (index, slot) in self.places.iter().enumerate() {
            // A window's tokens are its subnet's, and found there.
            if slot.meta.window.is_some() {
                continue;
            }
            let here = PlaceId(index as u32);
            let name = &slot.meta.shared_name;
            if let Some(subnet) = &slot.subnet {
                let mut stands = self.stands.clone();
                stands.push(Stand::subnet(here, name));
                // Any firing of a transition that reaches the subnet holds it.
                let port = self.first_holding(&|index, _| {
                    let reaches = |each: &TransitionId| each.0 as usize == index;
                    subnet.through.iter().any(reaches).then_some(true)
                });
                let held = HeldBy {
                    token: held.token.clone(),
                    port: Holding::first(held.port.clone(), port),
                };
                subnet
                    .net
                    .things_within(&stands, inside_subnet(but, here), &held, by, found);
                continue;
            }
            let Some(nested) = slot.meta.nested else {
                continue;
            };
            let left_out = lent_of_place(but, here);
            let mut of_token =
                |(token, arrival): (TokenId, Arrival), value: &ErasedToken, taken: bool| {
                    let at = (here, token);
                    let by_token = match taken || is_read(value) {
                        false => None,
                        true => self.first_holding(&|_, flight| {
                            let took = flight.consumed.contains(&at);
                            (took || flight.reading.contains(&at)).then_some(took)
                        }),
                    };
                    let held = HeldBy {
                        token: Holding::first(held.token.clone(), by_token),
                        port: held.port.clone(),
                    };
                    let value: &dyn Any = &**value;
                    for (which, (net, inner)) in (nested.nets)(value).into_iter().enumerate() {
                        let stand = Stand::token((here, name), (token, arrival), (which, net));
                        let mut stands = self.stands.clone();
                        stands.push(if taken { stand.taken() } else { stand });
                        inner.things_within(&stands, None, &held, by, found);
                    }
                };
            for (at, (token, value)) in slot.tokens.iter().enumerate() {
                let arrival = slot.tokens.arrival_at(at);
                if left_out != Some(arrival) {
                    of_token((*token, arrival), value, false);
                }
            }
            for taken in &slot.taken {
                of_token((taken.token, taken.arrival), &taken.value, true);
            }
        }
    }

    /// The first of this net's own firings under way of which `took` says that
    /// it holds something, and whether by taking it.
    fn first_holding(&self, took: &dyn Fn(usize, &Flight) -> Option<bool>) -> Option<Holding> {
        let slots = self.transitions.iter().enumerate();
        let flights =
            slots.flat_map(|(index, slot)| slot.flights.iter().map(move |flight| (index, flight)));
        flights
            .filter_map(|(index, flight)| Some((index, flight, took(index, flight)?)))
            .min_by_key(|(_, flight, _)| (flight.reserved_at, flight.id.0))
            .map(|(index, flight, took)| Holding::of(self, index, flight, took))
    }
}

impl OpenScopes {
    fn each(&self) -> MutexGuard<'_, Vec<OpenScope>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How far a run of `net`, which `by` lent, may move the clock at the
    /// latest by the outermost net, and what is ahead in every net around it:
    /// `None` once a scope around has ended.
    fn around(&self, net: NetId, by: LentBy) -> Option<(HorizonForRunsInside, Ahead)> {
        let mut each = self.each();
        let (mut net, mut by) = (net, by);
        let mut all = Ahead::default();
        loop {
            let scope = each.iter_mut().find(|scope| scope.is(by))?;
            all = all.and(scope.rest()).and(scope.told(Some(net)));
            match scope.opening.around {
                AroundIt::Nothing(horizon) => return Some((horizon, all)),
                AroundIt::Lent(around, lent_by) => (net, by) = (around, lent_by),
            }
        }
    }

    /// What that is in the nets around, by name, the clock reading `now` and the
    /// net standing at `stands`; empty once a scope around has ended.
    fn things_around(
        &self,
        (net, by): (NetId, LentBy),
        stands: &Stands,
        now: SystemTime,
    ) -> Vec<Thing> {
        let mut each = self.each();
        let (mut net, mut by) = (net, by);
        let mut stands = stands.clone();
        let mut all = Vec::new();
        while let Some(scope) = each.iter_mut().find(|scope| scope.is(by)) {
            stands.truncate(stands.len().saturating_sub(scope.steps()));
            all.extend(scope.things(&stands, Some(net), now));
            let AroundIt::Lent(around, lent_by) = scope.opening.around else {
                break;
            };
            (net, by) = (around, lent_by);
        }
        all
    }

    /// Notes what is ahead in `net` now, which `by` lent and which tells it, by
    /// name too where `named`, and so in each net around it that tells it too.
    fn tell(&self, net: &Net, by: LentBy, named: bool) {
        let (mut told, mut by) = (net.told(named), by);
        let mut each = self.each();
        let mut above: Option<(Stands, SystemTime)> = None;
        while by.tells
            && let Some(scope) = each.iter_mut().find(|scope| scope.is(by))
        {
            let noted = &mut scope.opening.told;
            match noted.iter_mut().find(|was| was.net == told.net) {
                Some(was) => *was = told,
                None => noted.push(told),
            }
            let AroundIt::Lent(around, lent_by) = scope.opening.around else {
                return;
            };
            if !lent_by.tells {
                return;
            }
            let steps = scope.steps();
            let things = named.then(|| {
                let (stands, now) = above.get_or_insert_with(|| (net.clock.stands(), net.now()));
                stands.truncate(stands.len().saturating_sub(steps));
                scope.things(stands, None, *now)
            });
            told = Told {
                net: around,
                ahead: scope.told(None).and(scope.rest()),
                things,
            };
            by = lent_by;
        }
    }
}

impl Opening {
    /// Lends `nets`, all those the scope lends: what each keeps of it. Where
    /// the program can reach one while another runs, notes what is ahead in
    /// each.
    pub(crate) fn lend<'n>(&mut self, nets: impl ExactSizeIterator<Item = &'n Net>) -> LentBy {
        let around_tells = matches!(self.around, AroundIt::Lent(_, by) if by.tells);
        let tells = nets.len() > 1 || around_tells;
        if tells {
            self.told.extend(nets.map(|net| net.told(true)));
        }
        LentBy {
            scope: self.number,
            tells,
        }
    }

    /// `closure`, the scope's, run with the scope open on `net`, whose parts are
    /// left with the clock meanwhile. The nets `lent` says are the closure's,
    /// and `net` is without them. `closure` lets no panic out.
    pub(crate) fn while_open<R>(
        self,
        net: &mut Net,
        lent: LentNets,
        closure: impl FnOnce() -> R,
    ) -> R {
        let number = self.open(net, lent);
        let done = closure();
        Opening::end(number, net);
        done
    }

    /// Opens the scope on `net`, until [`end`](Opening::end): gives its number.
    fn open(self, net: &mut Net, lent: LentNets) -> u64 {
        // What a change reached was noted as it ended, so this asks nothing.
        net.note_own_changes();
        let number = self.number;
        let (id, family) = (net.id, net.family());
        let (waits, rechecks) = net.kept.instants_mut();
        let scope = OpenScope {
            waits: std::mem::take(waits),
            rechecks: std::mem::take(rechecks),
            places: std::mem::take(&mut net.places),
            transitions: std::mem::take(&mut net.transitions),
            net: id,
            family,
            #[cfg(feature = "serde")]
            stamp: Stamped(net.stamp.take()),
            opening: self,
            lent,
            rest: None,
        };
        net.clock.shared_mut().scopes.each().push(scope);
        number
    }

    /// Ends the scope of that number, opened on `net`, which gets its parts
    /// back.
    fn end(number: u64, net: &mut Net) {
        let scope = {
            let mut each = net.clock.shared_mut().scopes.each();
            let mut numbers = each.iter().map(|scope| scope.opening.number);
            let at = numbers.rposition(|each| each == number);
            each.swap_remove(at.expect("a scope is open until its closure ends"))
        };
        let (waits, rechecks) = net.kept.instants_mut();
        *waits = scope.waits;
        *rechecks = scope.rechecks;
        net.places = scope.places;
        net.transitions = scope.transitions;
        #[cfg(feature = "serde")]
        {
            net.stamp = scope.stamp.0;
        }
    }
}

/// The nets a scope lends, left out of what is ahead around them.
#[derive(Debug, Clone, Copy)]
pub(crate) enum LentNets {
    /// A subnet, taken out of its place.
    Subnet,
    /// The nets of the token that arrived so in this place, which for a
    /// window is that port of the subnet at the place beside it.
    OfToken {
        place: PlaceId,
        arrival: Arrival,
        through: Option<PlaceId>,
    },
}

/// The nets lent that `but` leaves out, as the subnet at `here` has them.
fn inside_subnet(but: Option<LentNets>, here: PlaceId) -> Option<LentNets> {
    match but {
        Some(LentNets::OfToken {
            place,
            arrival,
            through: Some(through),
        }) if through == here => Some(LentNets::OfToken {
            place,
            arrival,
            through: None,
        }),
        _ => None,
    }
}

/// When the token whose nets `but` leaves out arrived in the place `here`.
fn lent_of_place(but: Option<LentNets>, here: PlaceId) -> Option<Arrival> {
    match but {
        Some(LentNets::OfToken {
            place,
            arrival,
            through: None,
        }) if place == here => Some(arrival),
        _ => None,
    }
}

/// What is due in a net of its own, by its timed transitions as it notes them,
/// its rechecks and its firings, with the index of each one's transition.
fn own_dues<'a>(
    transitions: &'a [TransitionSlot],
    waits: &'a [Option<Wait>],
    rechecks: &'a [Option<SystemTime>],
) -> impl Iterator<Item = (SystemTime, usize, DueKind)> + 'a {
    let waits = waits.iter().enumerate();
    let fires = waits.filter_map(|(index, wait)| Some((wait.as_ref()?.due?.ok()?, index)));
    let fires = fires.map(|(at, index)| (at, index, DueKind::Fire));
    let rechecks = crate::kept::rechecks_due(transitions, rechecks)
        .map(|(at, index)| (at, index, DueKind::Recheck));
    let deadlines = deadlines(transitions, InFlight::Every)
        .map(|(at, index, firing)| (at, index, DueKind::Deadline(firing)));
    let tries = next_tries(transitions).map(|(at, index, id)| (at, index, DueKind::Try(id)));
    fires.chain(rechecks).chain(deadlines).chain(tries)
}

/// What is ahead in a net of its own: in its firings, whose transitions these
/// are, and by what it notes of its timed transitions and its rechecks.
fn own_ahead(
    transitions: &[TransitionSlot],
    waits: &[Option<Wait>],
    rechecks: &[Option<SystemTime>],
) -> Ahead {
    let mut flights = transitions.iter().flat_map(|slot| &slot.flights);
    // A firing reserved has not been launched.
    let in_flight =
        flights.any(|flight| !flight.is_between_tries() && flight.launched_at().is_some());
    let dues = own_dues(transitions, waits, rechecks);
    Ahead {
        in_flight,
        due: dues.map(|(at, ..)| at).min(),
    }
}

/// What is ahead in the nets inside a net whose places these are, but in the
/// nets `but` says; and whether that stays so until one of them changes. It
/// does not where something there reads external state, whose recheck is set
/// as it is asked, nor where a firing is under way, whose cancel may be asked
/// from elsewhere.
fn ahead_inside(places: &[PlaceSlot], but: Option<LentNets>) -> (Ahead, bool) {
    let mut ahead = Ahead::default();
    let mut stays = true;
    for (index, slot) in places.iter().enumerate() {
        // A window's tokens are its subnet's, and found there.
        if slot.meta.window.is_some() {
            continue;
        }
        let here = PlaceId(index as u32);
        if let Some(subnet) = &slot.subnet {
            // A subnet lent itself is not here.
            let (inner, inner_stays) = subnet.net.ahead_but(inside_subnet(but, here));
            ahead = ahead.and(inner);
            stays &= inner_stays;
            continue;
        }
        let Some(nested) = slot.meta.nested else {
            continue;
        };
        let of_token = |value: &ErasedToken| {
            let value: &dyn Any = &**value;
            let nets = (nested.nets)(value).into_iter();
            nets.fold((Ahead::default(), true), |(ahead, stays), (_, inner)| {
                let (inner, inner_stays) = inner.ahead_but(None);
                (ahead.and(inner), stays && inner_stays)
            })
        };
        let (inner, inner_stays) = slot.tokens.ahead(lent_of_place(but, here), &of_token);
        ahead = ahead.and(inner);
        stays &= inner_stays;
        for taken in &slot.taken {
            ahead = ahead.and(of_token(&taken.value).0);
            stays = false;
        }
    }
    (ahead, stays)
}

impl Net {
    /// A scope to be opened on this net, for a run until an instant of a net it
    /// lends. `None` where no such run goes by the nets around: on a clock that
    /// moves by itself, and in a net that no scope lent, whose nets around
    /// nothing here reaches.
    pub(crate) fn opening(&mut self) -> Option<Opening> {
        let around = match self.lent_by {
            // The scope that lent this net found the clock standing still. One
            // a closure took out of its scope may be outermost since.
            Some(by) if self.clock.is_inside() => AroundIt::Lent(self.id, by),
            _ => AroundIt::Nothing(self.clock.horizon_if_it_stands()?),
        };
        Some(Opening {
            number: NEXT_SCOPE.fetch_add(1, Ordering::Relaxed),
            around,
            told: Vec::new(),
        })
    }

    /// What is ahead in this net and every net inside it.
    fn ahead(&self) -> Ahead {
        self.ahead_but(None).0
    }

    /// The first instant at which something is due in this net or a net inside
    /// it, as they last noted it: it asks no designer's function.
    pub(crate) fn due_as_noted(&self) -> Option<SystemTime> {
        self.ahead().due
    }

    /// Everything of this net's own that is due, with the index of its
    /// transition, in the order that is told of one instant: `asks` whether
    /// functions may be asked, or else as last noted.
    pub(crate) fn own_dues_in_order(&self, asks: bool) -> Vec<(SystemTime, usize, DueKind)> {
        match asks {
            true => self.over_waits(|_| ()),
            false => self.note_own_changes(),
        }
        let mut own: Vec<_> = own_dues(
            &self.transitions,
            &self.kept.waits().each,
            &self.kept.rechecks(),
        )
        .collect();
        own.sort_by_key(|&(_, index, kind)| among_alike(index, kind));
        own
    }

    /// Tells the nets a scope lent beside this one, once a change of it is
    /// whole, what is ahead in it now ([`OpenScopes::tell`]), by name too where
    /// `named`.
    pub(crate) fn tell_ahead(&self, named: bool) {
        if let Some(by) = self.lent_by
            && by.tells
        {
            let shared = self.clock.shared();
            shared.scopes.tell(self, by, named);
        }
    }

    /// What this net tells of itself and the nets inside it, by name too where
    /// `named`.
    fn told(&self, named: bool) -> Told {
        let ahead = self.ahead();
        let things = named.then(|| {
            let mut things = Vec::new();
            if ahead != Ahead::default()
                && let Some(by) = ahead.named_by(self.now())
            {
                let stands = self.clock.stands();
                self.things_within(&stands, None, &HeldBy::default(), by, &mut things);
            }
            things
        });
        Told {
            net: self.id,
            ahead,
            things,
        }
    }

    /// [`Parts::things`] of this net, which stands at `stands`. It asks no
    /// designer's function: what is due is as last noted.
    fn things_within(
        &self,
        stands: &Stands,
        but: Option<LentNets>,
        held: &HeldBy,
        by: SystemTime,
        found: &mut Vec<Thing>,
    ) {
        self.note_own_changes();
        let parts = Parts {
            net: &Called::of(self),
            family: self.family(),
            stands,
            places: &self.places,
            transitions: &self.transitions,
            waits: &self.kept.waits().each,
            rechecks: &self.kept.rechecks(),
        };
        parts.things(but, held, by, found);
    }

    /// What a run until an instant that was asked of this net, a net that a
    /// scope lends, on a clock that stands still, goes by around it: how far the
    /// outermost net lets it move the clock, and each thing around that is due
    /// by the clock's reading or in flight. `None` of any other net.
    pub(crate) fn around_a_run(&self) -> Option<(HorizonForRunsInside, Vec<Thing>)> {
        let by = self.lent_by.filter(|_| self.clock.is_inside())?;
        let shared = self.clock.shared();
        let (horizon, ahead) = shared.scopes.around(self.id, by)?;
        let now = shared.now();
        if !ahead.in_flight && ahead.due.is_none_or(|due| due > now) {
            return Some((horizon, Vec::new()));
        }
        let stands = self.clock.stands();
        let mut things = shared.scopes.things_around((self.id, by), &stands, now);
        things.retain(|thing| thing.due.is_none_or(|(at, _)| at <= now));
        Some((horizon, things))
    }

    /// What is ahead in this net and in the nets inside it, but in those
    /// `but` says: its first instant is that [`next_due`](Net::next_due)
    /// gives, but as last noted, asking no designer's function. And whether
    /// that stays so until the net changes, as [`ahead_inside`] says.
    fn ahead_but(&self, but: Option<LentNets>) -> (Ahead, bool) {
        self.note_own_changes();
        let own = own_ahead(
            &self.transitions,
            &self.kept.waits().each,
            &self.kept.rechecks(),
        );
        let stays = !self.kept.reads_external() && self.summary().is_at_rest();
        if !self.holds_nets {
            return (own, stays);
        }
        let (inside, inside_stays) = ahead_inside(&self.places, but);
        (own.and(inside), stays && inside_stays)
    }

    /// Checks what the places of this net keep of what is first due in their
    /// tokens' nets against what is due there, and panics where they differ.
    pub(crate) fn check_first_due(&self) {
        for slot in &self.places {
            let Some(nested) = slot.meta.nested else {
                continue;
            };
            for (at, (token, value)) in slot.tokens.iter().enumerate() {
                let Some(kept) = slot.tokens.first_due_kept(slot.tokens.arrival_at(at)) else {
                    continue;
                };
                let nets = (nested.nets)(&**value).into_iter();
                let due = nets.fold(None, |due, (_, inner)| first_of(due, inner.next_due()));
                assert_eq!(
                    kept, due,
                    "the net {:?} kept what is first due in the nets of token {token}, which no \
                     longer holds",
                    self.id
                );
            }
        }
    }

    /// Moves the clock on for a run until `until` that is asked of this net,
    /// inside another, at rest (`time.md` 26): to the next thing due in this
    /// net or a net inside it, or as far as the run may, which is no later
    /// than `until`, the horizon the outermost net sets and the first instant
    /// at which something is due around this net. True where it came to
    /// something due here, which a round more does. It moves nothing while
    /// something here is due already, which the run could not do, nor while a
    /// firing is in flight anywhere in the tree.
    pub(crate) fn go_on_inside(&mut self, until: SystemTime) -> bool {
        let shared = self.clock.shared();
        let lent = self.lent_by;
        let Some((horizon, around)) = lent.and_then(|by| shared.scopes.around(self.id, by)) else {
            return false;
        };
        if around.in_flight || self.summary().flights > 0 {
            return false;
        }
        let now = shared.now();
        let Some(far) = horizon.as_far_as(until, now) else {
            return false;
        };
        let far = around.due.map_or(far, |due| due.min(far));
        // One that is due already leaves the clock where it is.
        let next = self.next_due().filter(|&due| due <= far);
        let to = next.unwrap_or(far);
        if to <= now {
            return false;
        }
        shared.go_on_to(to);
        next.is_some()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::drivers::{self, Limits, Mode};
    use crate::{Clock, Lent, NetBuilder, TakeArc, Timing};

    fn at(minutes: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + 60 * minutes)
    }

    /// A net that rings once, `minute` minutes past the start.
    fn car(minute: u64) -> Net {
        let mut b = NetBuilder::new();
        let bell = b.place::<u64>("Bell");
        b.seed(bell, [minute]);
        b.transition(
            "Ring",
            (TakeArc::new(bell).named("bell"),),
            (),
            |_: Lent<u64>| (),
        )
        .timing(Timing::after(Duration::from_secs(60 * minute)))
        .inline();
        b.build().expect("a car")
    }

    /// What is first due in the nets of each token of a place is worked out as
    /// a run until an instant first asks, and by no scope in which none does.
    #[test]
    fn a_scope_works_out_nothing_of_the_nets_around_until_a_run_asks() {
        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(at(0)));
        let place = b.place_nested::<Net>("Yard");
        b.seed(place, [car(6), car(4)]);
        let mut net = b.build().expect("a yard");
        let place = place.id();
        let (token, _) = net.tokens(place).nth(1).expect("the second car");
        let kept = |net: &Net| {
            let tokens = &net.places[place.0 as usize].tokens;
            [0, 1].map(|index| tokens.first_due_kept(tokens.arrival_at(index)))
        };

        let looked = net.nested_scope(place, token, |nets| nets[0].1.next_due());
        assert_eq!(looked.expect("a scope"), Some(at(4)));
        let fired = net.nested_scope(place, token, |nets| nets[0].1.fire(None).is_ok());
        assert!(fired.expect("a scope"));
        assert_eq!(kept(&net), [None, None]);

        let limits = Limits {
            until: Some(at(10)),
            ..Limits::default()
        };
        let ran = net.nested_scope(place, token, |nets| {
            drivers::run(nets[0].1, Mode::Sequential, limits).is_ok()
        });
        assert!(ran.expect("a scope"));
        assert_eq!(kept(&net)[0], Some(Some(at(6))));
        assert_eq!(net.now(), at(6));
    }
}
