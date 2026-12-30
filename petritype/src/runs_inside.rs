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
//! A scope does this only where such a run could move a clock: on one that
//! stands still, and that the outermost net lets one move. What is first due
//! in the nets of a place is kept with its tokens, once a run has asked
//! ([`Queue::ahead`](crate::place::Queue::ahead)), so that the next looks again
//! only at the nets that changed since.

use std::any::Any;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::clock::{HorizonForRunsInside, SystemTime};
use crate::ids::{NetId, PlaceId};
use crate::kept::Wait;
use crate::net::Net;
use crate::place::{Arrival, ErasedToken, PlaceSlot};
use crate::summary::{InFlight, deadlines, next_tries};
use crate::transition::TransitionSlot;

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
    told: Vec<(NetId, Ahead)>,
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
    places: Vec<PlaceSlot>,
    transitions: Vec<TransitionSlot>,
    waits: Vec<Option<Wait>>,
    rechecks: Vec<Option<SystemTime>>,
    /// The nets lent, which are the closure's, and no longer in those parts.
    lent: LentNets,
    /// What is ahead in the net, but for the nets lent, once a run has asked.
    rest: Option<Ahead>,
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
        let others = told.filter(|(id, _)| Some(*id) != but);
        others.fold(Ahead::default(), |all, (_, each)| all.and(*each))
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

    /// Notes that `ahead` is what is ahead in `net` now, which `by` lent and
    /// which tells it, and so in each net around it that tells it too.
    fn tell(&self, net: NetId, by: LentBy, ahead: Ahead) {
        let mut each = self.each();
        let (mut net, mut by, mut ahead) = (net, by, ahead);
        while by.tells
            && let Some(scope) = each.iter_mut().find(|scope| scope.is(by))
        {
            match scope.opening.told.iter_mut().find(|(id, _)| *id == net) {
                Some((_, was)) => *was = ahead,
                None => scope.opening.told.push((net, ahead)),
            }
            let AroundIt::Lent(around, lent_by) = scope.opening.around else {
                return;
            };
            if lent_by.tells {
                ahead = scope.told(None).and(scope.rest());
            }
            (net, by) = (around, lent_by);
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
            self.told.extend(nets.map(|net| (net.id, net.ahead())));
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
        let (waits, rechecks) = net.kept.instants_mut();
        let scope = OpenScope {
            waits: std::mem::take(waits),
            rechecks: std::mem::take(rechecks),
            places: std::mem::take(&mut net.places),
            transitions: std::mem::take(&mut net.transitions),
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
    let wait = waits.iter().filter_map(|wait| wait.as_ref()?.due?.ok());
    let recheck = crate::kept::rechecks_due(transitions, rechecks).map(|(at, _)| at);
    let deadline = deadlines(transitions, InFlight::Every).map(|(at, _, _)| at);
    let tried = next_tries(transitions).map(|(at, _, _)| at);
    Ahead {
        in_flight,
        due: wait.chain(recheck).chain(deadline).chain(tried).min(),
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
            let inside = match but {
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
            };
            let (inner, inner_stays) = subnet.net.ahead_but(inside);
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
        let left_out = match but {
            Some(LentNets::OfToken {
                place,
                arrival,
                through: None,
            }) if place == here => Some(arrival),
            _ => None,
        };
        let (inner, inner_stays) = slot.tokens.ahead(left_out, &of_token);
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
    /// lends. `None` where no such run moves a clock: on one that moves by
    /// itself, where the outermost net lets none move it, and in a net that no
    /// scope lent, whose nets around nothing here reaches.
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

    /// Tells the nets a scope lent beside this one, once a change of it is
    /// whole, what is ahead in it now ([`OpenScopes::tell`]).
    pub(crate) fn tell_ahead(&self) {
        if let Some(by) = self.lent_by
            && by.tells
        {
            let ahead = self.ahead();
            self.clock.shared().scopes.tell(self.id, by, ahead);
        }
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
