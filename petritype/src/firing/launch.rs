//! The launch of a firing, [`launch`](Net::launch): the transition marked
//! in flight and the inputs taken out of their places, all of them or none.

use std::sync::Arc;

use crate::arc::{Count, Does};
use crate::encapsulated::{Hold, Mark, mark};
use crate::erased::ErasedInput;
use crate::error::{NetError, ThreadUnavailable};
use crate::event::{Event, InputToken};
use crate::ids::{FiringId, PlaceId, TokenId, TransitionId};
use crate::index::{KeyIndex, KeyValues};
use crate::net::{Net, slot_of};
use crate::param::{ParamSlot, param_slot};
use crate::place::{Arrival, ErasedToken, PlaceSlot, Taken, Window};
use crate::search::{Chosen, Found};
use crate::transition::{ArgSource, Flight, FlightMark, TransitionSlot};

use super::{Arg, BodyWatch, End, Firing, Holding, Launched, Seat};

/// Why an input place is never empty once the launch starts, for an arc
/// that [requires presence](crate::ArcKind::requires_presence): being
/// enabled is what was checked. A reset or a survey arc with no least
/// never asks.
const NON_EMPTY: &str = "an enabled transition's input places all hold a token";

/// Why the launch finds a binding: the enabling check asked the same search
/// of the same marking, and filters and guards give the same answer for the
/// same tokens.
const MATCHING: &str = "an enabled transition has a binding: its filters and its guard give \
                        the same answer for the same tokens";

/// What the launch hands [`Net::launch_now`]: the body's arguments, what
/// the firing took and read, its hold on the nets it handed its body, and
/// what [`take`] gathered.
struct Launch {
    args: Vec<Arg>,
    took: Took,
    hold: Option<Arc<Hold>>,
}

/// What [`take`] gathers, token by token in arc order.
#[derive(Default)]
struct Took {
    /// Whether anything observes the net, so that `tokens` is gathered.
    observed: bool,
    /// Every token taken or read, with its arc: what the
    /// [`Launched`](Event::Launched) lists, gathered only for a net that
    /// something observes.
    tokens: Vec<InputToken>,
    /// Each token taken, and where it was.
    consumed: Vec<(PlaceId, TokenId)>,
    /// Beside `consumed`, the arc that took each one.
    arcs: Vec<usize>,
    /// Beside `consumed`, the firing's hold on each one.
    taken: Vec<Holding>,
    /// The firing's share of each token it reads.
    reads: Vec<ErasedToken>,
    /// Beside `reads`, each token read, and where it is.
    reading: Vec<(PlaceId, TokenId)>,
    /// Beside `reading`, the arc that reads each one.
    read_arcs: Vec<usize>,
}

impl Net {
    // ----- launching ------------------------------------------------------

    /// Launches a firing and hands back the firing with its body in hand,
    /// for this crate's unit tests, which run the body and land it
    /// themselves. It refuses as a named [`fire`](Net::fire) does, but for
    /// the capacity in threads, which it does not count. Public until step
    /// 7 of stage 3, when the protocol runner moved to `fire`.
    #[cfg(test)]
    #[must_use = "a Launched that is dropped instead of landed fails: the net puts its tokens \
                  back at its next call that changes it"]
    pub(crate) fn launch(&mut self, transition: TransitionId) -> Result<Launched, NetError> {
        self.sweep_firings();
        let priority = self.may_fire(transition)?;
        Ok(self.launch_now(transition, priority)?)
    }

    /// [`launch`](Net::launch) for a driver's step, the body's seat found:
    /// its worker, or the driver's thread for an inline transition, and the
    /// priority the step launches at. The driver refuses a run while a
    /// function the engine abandoned runs before it launches, so this does
    /// not ask again, and the step chose among what was firable when it
    /// started, so this does not ask whether it is outranked.
    pub(crate) fn launch_on(
        &mut self,
        transition: TransitionId,
        seat: Seat,
        priority: f64,
    ) -> Result<Launched, NetError> {
        self.sweep_firings();
        let index = transition.0 as usize;
        if index >= self.transitions.len() {
            return Err(NetError::UnknownTransition { transition });
        }
        self.begin_need();
        if !self.kept_enabled(index) {
            return Err(self.not_enabled(transition));
        }
        if !self.kept_can_launch(index) {
            return Err(self.cannot_launch(transition));
        }
        Ok(self.launch_seated(transition, seat, priority))
    }

    // ----- the launch, written once ---------------------------------------

    /// The launch, with the transition already known to be able to launch:
    /// the firing gets the net's next id, and its
    /// [`Launched`](Event::Launched) is logged.
    ///
    /// The launch runs code of the net's own: a key function, a `Clone` of
    /// a token or a parameter, [`Nested::nets_mut`](crate::Nested::nets_mut).
    /// It takes all its tokens or none: every one of those calls is made
    /// before the first token moves (since 0.4.0; until then a token taken
    /// before the panic went with the unwind), so should one panic, every
    /// token is where it was, with its id, and the transition is not in
    /// flight (since 2026-11-28; until then it was left in flight for
    /// good) when the panic goes on: it is put in flight once its tokens
    /// are taken. Nothing is counted. The transition is
    /// enabled again when its places say so.
    ///
    /// Every arc that takes passes over the tokens firings in flight are
    /// reading, and every arc that takes or reads passes over a token whose
    /// carried net has a firing in flight, as the check whether it can
    /// launch did, which let a reset arc go only with none of the tokens it
    /// takes so held.
    ///
    /// `priority` is the one worked out from its binding when it was found
    /// able to launch, which the firing keeps while it is in flight.
    #[cfg(test)]
    pub(crate) fn launch_now(
        &mut self,
        transition: TransitionId,
        priority: f64,
    ) -> Result<Launched, ThreadUnavailable> {
        let seat = self.seat_for(transition)?;
        Ok(self.launch_seated(transition, seat, priority))
    }

    /// Sets what starts the thread each launch of this net hands a body to
    /// that is not [inline](crate::TransitionBuilder::inline) (since
    /// 2026-12-06): `start` runs the work it is handed on a new thread and
    /// returns, or returns the error that says why no thread could be had,
    /// and the launch is then refused, [`NetError::ThreadUnavailable`],
    /// before it takes anything. A net is built with the library's own,
    /// which names its threads `petritype body`.
    ///
    /// It holds for this net's own launches, in `fire`, `step`, a press,
    /// the deep steps and the sequential driver, and not for a net inside
    /// it, which has its own, nor for the concurrent driver, whose workers
    /// are its own. A net rebuilt, restored or duplicated has the
    /// library's.
    ///
    /// Not part of the public interface (since 2026-12-07): it exists so
    /// that the refusal can be tested, in this crate's unit tests and in
    /// any build inside this repository's workspace, whose
    /// `.cargo/config.toml` sets `--cfg petritype_workspace`. A program that
    /// uses the crate shapes its threads with
    /// [`Mode::ConcurrentWith`](crate::drivers::Mode::ConcurrentWith)'s
    /// `threads` and [`per_thread`](crate::TransitionBuilder::per_thread)
    /// alone.
    #[cfg(any(test, petritype_workspace))]
    pub fn set_thread_starter(
        &mut self,
        start: fn(Box<dyn FnOnce() + Send>) -> std::io::Result<()>,
    ) {
        self.thread_starter = start;
    }

    /// Where the body of a firing of `transition` will run: here, for an
    /// inline transition, else on a thread the net's thread starter
    /// (`Net::set_thread_starter`, for the tests) starts now for it, which
    /// waits for its job. Asked before anything moves.
    ///
    /// # Errors
    ///
    /// [`ThreadUnavailable`] when no thread can be started, and in a
    /// browser, which has no threads, always.
    pub(crate) fn seat_for(&self, transition: TransitionId) -> Result<Seat, ThreadUnavailable> {
        let slot = &self.transitions[transition.0 as usize];
        if slot.inline {
            return Ok(Seat::Inline);
        }
        Seat::own_thread(self.thread_starter).map_err(|error| ThreadUnavailable {
            transition,
            name: slot.name.clone(),
            reason: error.to_string(),
            path: Vec::new(),
        })
    }

    /// [`launch_now`](Net::launch_now), the body's seat found: its own
    /// thread, the caller's, or a driver's worker.
    pub(crate) fn launch_seated(
        &mut self,
        transition: TransitionId,
        seat: Seat,
        priority: f64,
    ) -> Launched {
        let index = transition.0 as usize;
        debug_assert!(
            self.transitions[index].room() > 0,
            "an enabled transition has fewer firings in flight than its auto-concurrency"
        );
        // Its time counts from here.
        let watch = Arc::new(BodyWatch::new(
            self.next_firing,
            self.transitions[index].limit(),
        ));
        watch.set_wake(self.wake.clone());
        let Launch { args, took, hold } = self.launch_inputs(index, &watch);
        let Took {
            observed: _,
            tokens,
            consumed,
            arcs,
            taken,
            reads,
            reading,
            read_arcs,
        } = took;
        let id = self.next_firing;
        self.next_firing = FiringId(id.0 + 1);
        // In flight until it lands or fails, which counts against the
        // transition's auto-concurrency; the net keeps what it took, to put
        // back should it fail or be dropped, and what it reads, for a
        // refusal to name it by.
        let mark = Arc::new(FlightMark);
        let end = Arc::new(End::default());
        // What the launch reaches: the places it took from and read, and the
        // transition's own room.
        for &(place, _) in consumed.iter().chain(&reading) {
            self.touch(place);
        }
        self.mark_transition(transition);
        let shares = reads.iter().map(Arc::clone).collect();
        // One time for the launch: what the net keeps of it, and what its
        // event tells.
        let launched_at = crate::clock::SystemTime::now();
        let slot = &mut self.transitions[index];
        slot.flights.push(Flight {
            id,
            mark: Arc::downgrade(&mark),
            consumed,
            arcs,
            reading,
            read_arcs,
            launched_at,
            shares,
            watch: Arc::clone(&watch),
            priority,
            end: Arc::clone(&end),
        });
        slot.counts.launched += 1;
        let body = Arc::clone(&slot.body);
        // Told once the firing is in flight and its tokens taken: an
        // observer reads the net as the launch left it.
        self.emit(|| Event::Launched {
            firing: id,
            transition,
            launched_at,
            tokens,
        });
        Launched {
            net: self.id,
            transition,
            id,
            taken,
            reads,
            body,
            args,
            hold,
            seat,
            watch,
            end,
            mark,
        }
    }

    /// Launches `transition`, known able to launch, its body on `seat`, and
    /// starts the body at once: on its thread, or here for an inline
    /// transition. Its result waits with the net once it has returned, for
    /// a call to land ([`land_returned`](Net::land_returned)). The firing
    /// as the program is handed it.
    pub(crate) fn launch_started(
        &mut self,
        transition: TransitionId,
        seat: Seat,
        priority: f64,
    ) -> Firing {
        let launched = self.launch_seated(transition, seat, priority);
        self.start(launched)
    }

    /// Starts the body of `launched`, which this net launched: its result
    /// waits with the net once it has returned.
    pub(crate) fn start(&self, launched: Launched) -> Firing {
        let end = Arc::clone(&launched.end);
        let firing = Firing::own(
            self.id,
            launched.id(),
            launched.transition(),
            Arc::clone(&end),
        );
        end.mind();
        launched.start(move |completed| end.home(completed));
        firing
    }

    /// The launch's work for [`launch_now`](Net::launch_now): the inputs
    /// taken and read, and the arguments packed. Nothing of the net's own
    /// code runs after the firing is packed.
    ///
    /// In three passes, so that it takes all its tokens or none: [`binding`]
    /// reads the net, running every key function and `Clone` the launch
    /// needs, and changes nothing but the share counts of the tokens it
    /// reads; [`mark_taken`] runs `nets_mut` on the tokens to be taken
    /// where they lie, which moves none of them; and [`take`] moves the
    /// tokens, running none of the net's own code.
    fn launch_inputs(&mut self, index: usize, watch: &Arc<BodyWatch>) -> Launch {
        // Every arc's tokens, as the net keeps them chosen for a launch.
        let found = self.kept_launch(index).expect(MATCHING);
        let mut took = Took {
            observed: self.observed(),
            ..Took::default()
        };
        // The mark of this firing, made when it first lends its body a
        // token's net, and held until the firing ends (DESIGN §6.9).
        // A panic before the firing is packed drops it, and every net it
        // marked is held by nothing again.
        let mut hold = None;
        // Field by field, so that the input places can be emptied while the
        // arc list and the parameter values are read out of the net beside
        // them.
        let Net {
            places,
            transitions,
            params,
            index: key_index,
            ..
        } = &mut *self;
        let transition = &transitions[index];
        let bound = binding(places, params, transition, found);
        mark_taken(places, transition, &bound, &mut hold, watch);
        // Every piece of the net's own code has run: from here on, nothing
        // can panic before the firing is packed.
        let args = take(places, key_index, bound, &mut took);
        Launch { args, took, hold }
    }
}

/// One argument of a firing, as [`binding`] decided it before anything moved:
/// the token each consuming arc takes, where it stands, and its keys as
/// they are; a share of each token a read arc reads; or an argument that is
/// ready already.
enum Bound {
    /// An argument in hand: a parameter's clone.
    Ready(ErasedInput<'static>),
    /// The body's own firing, made when the body is called.
    Firing,
    /// A take: the token `token`, at `at` in `place`, with its keys.
    Take {
        arc: usize,
        place: PlaceId,
        at: usize,
        token: TokenId,
        keys: Option<KeyValues>,
    },
    /// A reset arc or a weighted take: the tokens of `place` at `at`, in
    /// queue order, each with its keys: every token a reset arc's filter
    /// accepts, or a weighted take's count of them.
    TakeMany {
        arc: usize,
        place: PlaceId,
        at: Vec<usize>,
        keys: Vec<Option<KeyValues>>,
    },
    /// A read or a survey arc: a share of each token it chose, oldest
    /// first, with its id, which stays in `place`. `one` for an arc of one
    /// token, which hands its body that token rather than a list.
    Read {
        arc: usize,
        place: PlaceId,
        tokens: Vec<(TokenId, ErasedToken)>,
        one: bool,
    },
}

/// The launch's first pass: one argument per input, in declaration order,
/// decided while nothing moves. It reads the net and changes nothing, and
/// runs every key function and `Clone` the launch needs (the keys of every
/// token a consuming arc will take, a parameter's), so that a panic of any of them leaves every token where it
/// was. [`take`] then moves them.
///
/// No argument it produces borrows the net, which is what lets a
/// [`Firing`] be `Send` and outlive the call that made it. A
/// [`ReadArc`](crate::ReadArc) or a [`SurveyArc`](crate::SurveyArc) leaves
/// its tokens in their place and takes a share of each
/// ([`Bound::Read`]), which the firing holds until it lands: the token is
/// being read meanwhile.
///
/// An arc with a filter chooses its token with the key index
/// ([`first_match`]): the first in queue order its filter accepts, which is
/// wherever it is. A [`TakeArc`](crate::TakeArc) with one takes it out of
/// the middle of the place, as one without takes the front, and every other
/// token stays where it is. Every arc takes what `found` chose, the binding
/// a launch would take as the net keeps it, before any arc has moved a
/// thing, and every position is the token's in the marking as it stands:
/// [`take`] counts past the tokens taken before it from the same place
/// (DESIGN §8.3).
///
/// A [`ResetArc`](crate::ResetArc) takes every token, which for an empty
/// place is nothing: an empty argument, nothing in `consumed`.
///
/// That binding passes over the tokens in use ([`Busy`](crate::deep::Busy)):
/// a take arc chose the first token that is neither being read nor
/// carrying a net with a firing in flight, and a read arc the first that is
/// not carrying one. A reset arc takes every token its filter accepts,
/// since its transition could launch only with none of them so held.
///
/// A [`Param<T>`](crate::Param) argument is a clone of the net's current
/// value, taken here (DESIGN §10): the body may run for a long time
/// somewhere else, and a [`set_param`](Net::set_param) meanwhile must not
/// change what it is working with. A parameter takes nothing, so it is not
/// in `consumed` and puts nothing in an event.
///
/// The transition's `args` are the tuple order (one entry per argument,
/// saying which input arc or which parameter fills it), because its
/// `inputs` are the arcs alone.
fn binding(
    places: &[PlaceSlot],
    params: &[ParamSlot],
    transition: &TransitionSlot,
    found: Found,
) -> Vec<Bound> {
    let mut bound = Vec::with_capacity(transition.args.len());

    for source in &transition.args {
        let arc = match *source {
            ArgSource::Arc(arc) => arc,
            ArgSource::Param { ref name, .. } => {
                let slot = param_slot(params, name)
                    .expect("build refuses a net whose declared parameter has no value");
                bound.push(Bound::Ready(ErasedInput::Token(slot.clone_value())));
                continue;
            }
            ArgSource::Firing => {
                bound.push(Bound::Firing);
                continue;
            }
        };
        let (place, kind) = transition.inputs[arc];
        let chosen = &found[arc];
        // The one token an arc of one token chose, and where it stands.
        let one = || match *chosen {
            Chosen::One(at, token) => (at, token),
            _ => unreachable!("an arc of one token chose one"),
        };
        // The holder's slot: a window's is its port's.
        let slot = || slot_of(places, place).expect(NON_EMPTY);
        match (kind.does, kind.count) {
            (Does::Take, Count::Number(1)) => {
                let slot = slot();
                let (at, chosen) = one();
                let (token, value) = slot.tokens.get(at).expect(NON_EMPTY);
                debug_assert_eq!(chosen, *token, "a chosen token is where it was chosen");
                let keys = KeyIndex::before(&slot.meta, &**value);
                bound.push(Bound::Take {
                    arc,
                    place,
                    at,
                    token: *token,
                    keys,
                });
            }
            // A reset arc with no least is one its place cannot hold back,
            // so an empty place gives it an empty list through the same
            // code.
            (Does::Take, count) => {
                let slot = slot();
                let at = chosen.positions();
                debug_assert!(
                    !matches!(count, Count::Number(n) if at.len() != n as usize),
                    "{MATCHING}"
                );
                let mut keys = Vec::with_capacity(at.len());
                for &at in &at {
                    let (_, value) = &slot.tokens[at];
                    keys.push(KeyIndex::before(&slot.meta, &**value));
                }
                bound.push(Bound::TakeMany {
                    arc,
                    place,
                    at,
                    keys,
                });
            }
            // A read arc moves nothing and is told of in no event: the
            // firing takes a share of each token it chose, which stays in
            // its place, being read, until the firing lands.
            (Does::Read, count) => {
                let slot = slot();
                let tokens = chosen
                    .positions()
                    .into_iter()
                    .map(|at| {
                        let (token, value) = slot.tokens.get(at).expect(NON_EMPTY);
                        (*token, Arc::clone(value))
                    })
                    .collect();
                bound.push(Bound::Read {
                    arc,
                    place,
                    tokens,
                    one: count == Count::Number(1),
                });
            }
            (Does::Inhibit, _) => unreachable!("an inhibitor arc fills no argument of the body"),
        }
    }

    bound
}

/// The launch's second pass, for the tokens the consuming arcs will take
/// from a [nested](crate::NetBuilder::place_nested) place: each one's nets
/// marked as held by this firing through its arc while it lies in its
/// place. [`Nested::nets_mut`](crate::Nested::nets_mut) runs here, the last
/// of the net's own code before [`take`] moves a token, so a panic of it
/// leaves every token where it was.
///
/// Nothing is lifted from a token taken: every call that writes into an
/// inner net lifts what it logged before it returns, so no inner log holds
/// anything when a firing launches.
fn mark_taken(
    places: &mut [PlaceSlot],
    transition: &TransitionSlot,
    bound: &[Bound],
    hold: &mut Option<Arc<Hold>>,
    watch: &Arc<BodyWatch>,
) {
    for step in bound {
        let (arc, place, taken) = match step {
            Bound::Take { arc, place, at, .. } => (*arc, *place, std::slice::from_ref(at)),
            Bound::TakeMany { arc, place, at, .. } => (*arc, *place, &at[..]),
            Bound::Ready(_) | Bound::Firing | Bound::Read { .. } => continue,
        };
        let slot = slot_mut(places, place);
        let Some(nested) = slot.meta.nested else {
            continue;
        };
        for &at in taken {
            let (_, value) = slot.tokens.get_mut(at).expect(NON_EMPTY);
            // The body reaches the token's nets by this arc once it is
            // taken, until the firing ends.
            mark(
                nested,
                value,
                &Mark::by_arc(hold, &transition.reaches, arc, watch),
            );
        }
    }
}

/// The slot that holds a place's tokens, mutably: its own, or a window's
/// port's in the subnet. The mutable [`slot_of`].
fn slot_mut(places: &mut [PlaceSlot], place: PlaceId) -> &mut PlaceSlot {
    let at = place.0 as usize;
    match places[at].meta.window {
        None => &mut places[at],
        Some(window) => resolve_port(places, window).0,
    }
}

/// The launch's last pass: the tokens [`binding`] chose, taken out of their
/// places' queues in arc order, each leaving the key index with the keys
/// `binding` read, so that none of the net's own code runs here and every
/// token is taken once the first is. The arguments come out in declaration
/// order, and what `took` gathers in arc order. A position `binding` gave
/// is the token's before anything moved, so a take counts past the tokens
/// taken ahead of it from the same place.
///
/// Each place keeps what was taken from it ([`PlaceSlot::keep_taken`]):
/// its share of the token, the firing holding another.
fn take(
    places: &mut [PlaceSlot],
    index: &mut KeyIndex,
    bound: Vec<Bound>,
    took: &mut Took,
) -> Vec<Arg> {
    // Where each take found its token, for the takes after it: a token
    // taken from in front of another, out of the same place, moves that
    // one forward by one. Only takes of a number share a place, so a reset
    // arc never meets a place another arc has touched.
    let mut removed: Vec<(PlaceId, usize)> = Vec::new();
    bound
        .into_iter()
        .map(|step| match step {
            Bound::Ready(arg) => Arg::Ready(arg),
            Bound::Firing => Arg::Firing,
            Bound::Take {
                arc,
                place,
                at,
                token,
                keys,
            } => {
                let ahead = removed
                    .iter()
                    .filter(|&&(from, there)| from == place && there < at)
                    .count();
                removed.push((place, at));
                let (slot, index, here) = resolve_mut(places, index, place);
                let (chosen, value, arrival) = slot.tokens.remove(at - ahead).expect(NON_EMPTY);
                debug_assert_eq!(chosen, token, "a token is where it was bound");
                let holding = keep(slot, index, here, (token, arrival), value, keys);
                took.took(arc, place, token, holding);
                Arg::Take
            }
            Bound::TakeMany {
                arc,
                place,
                at,
                keys,
            } => {
                let (slot, index, here) = resolve_mut(places, index, place);
                let count = at.len();
                for (at, keys) in at.into_iter().zip(keys) {
                    let ahead = removed
                        .iter()
                        .filter(|&&(from, there)| from == place && there < at)
                        .count();
                    removed.push((place, at));
                    let (token, value, arrival) = slot.tokens.remove(at - ahead).expect(NON_EMPTY);
                    let holding = keep(slot, index, here, (token, arrival), value, keys);
                    took.took(arc, place, token, holding);
                }
                Arg::TakeMany(count)
            }
            Bound::Read {
                arc,
                place,
                tokens,
                one,
            } => {
                let count = tokens.len();
                for (token, share) in tokens {
                    if took.observed {
                        took.tokens.push(InputToken {
                            arc,
                            place,
                            id: token,
                            does: Does::Read,
                        });
                    }
                    took.reading.push((place, token));
                    took.read_arcs.push(arc);
                    took.reads.push(share);
                }
                if one { Arg::Read } else { Arg::ReadMany(count) }
            }
        })
        .collect()
}

impl Took {
    /// One token taken by the input arc `arc` out of `place`, and the
    /// firing's hold on it.
    fn took(&mut self, arc: usize, place: PlaceId, token: TokenId, holding: Holding) {
        if self.observed {
            self.tokens.push(InputToken {
                arc,
                place,
                id: token,
                does: Does::Take,
            });
        }
        self.consumed.push((place, token));
        self.arcs.push(arc);
        self.taken.push(holding);
    }
}

/// One token out of its place's queue and into the place's keeping, out of
/// the key index: the firing's hold on it, a share of what the place keeps.
/// A token that carries nets is kept so too: its body reads the nets and
/// its writes into them land with the firing, so nothing moves before.
fn keep(
    slot: &mut PlaceSlot,
    index: &mut KeyIndex,
    here: PlaceId,
    (token, arrival): (TokenId, Arrival),
    value: ErasedToken,
    keys: Option<KeyValues>,
) -> Holding {
    index.left(&slot.meta, here, arrival, keys.clone());
    let carried = slot.meta.nested.is_some();
    slot.keep_taken(Taken {
        token,
        arrival,
        value: Arc::clone(&value),
        keys,
    });
    Holding { value, carried }
}

/// The slot that holds a place's tokens, the key index that holds their
/// entries, and the place's id there: the place's own and this net's index,
/// or, for a window, its port's slot, index and id in the subnet.
///
/// The mutable half of [`slot_of`], over the places and the index alone, as
/// [`consume`] needs them.
#[inline]
fn resolve_mut<'a>(
    places: &'a mut [PlaceSlot],
    index: &'a mut KeyIndex,
    place: PlaceId,
) -> (&'a mut PlaceSlot, &'a mut KeyIndex, PlaceId) {
    let at = place.0 as usize;
    match places[at].meta.window {
        None => (&mut places[at], index, place),
        Some(window) => resolve_port(places, window),
    }
}

/// [`resolve_mut`]'s other branch, for a window, kept out of line.
#[cold]
fn resolve_port(
    places: &mut [PlaceSlot],
    window: Window,
) -> (&mut PlaceSlot, &mut KeyIndex, PlaceId) {
    let subnet = &mut places[window.subnet.0 as usize]
        .subnet
        .as_deref_mut()
        .expect("a window's subnet place holds its subnet")
        .net;
    (
        &mut subnet.places[window.port.0 as usize],
        &mut subnet.index,
        window.port,
    )
}

/// A firing launched with its body in hand, for this crate's tests: what
/// `launch`, [`Launched::run`] and [`Launched::start`] do that `fire`
/// does within one call.
#[cfg(test)]
mod tests {
    use std::io;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use std::thread::{self, ThreadId};
    use std::time::Duration;

    use crate::firing::{Completed, Launched};
    use crate::test_support::Waiting;
    use crate::{Lent, Net, NetBuilder, Param, TakeArc, ThreadUnavailable};

    fn no_thread(_: Box<dyn FnOnce() + Send>) -> io::Result<()> {
        Err(io::Error::other("no threads here"))
    }

    /// A `Launched` and a `Completed` are `Send`, whatever the transition,
    /// since `start` hands the `Completed` over from the body's thread: the
    /// body is `Send + Sync` and the inputs in flight are owned tokens.
    /// Checked when this compiles.
    #[test]
    fn a_launched_and_a_completed_can_cross_threads() {
        const fn assert_send<T: Send>() {}
        assert_send::<Launched>();
        assert_send::<Completed>();
    }

    /// `Launched::run` and `Launched::start` run a body where the net
    /// would: on a thread of its own, or on the caller's for an inline
    /// transition, `start` then running it within the call.
    #[test]
    fn a_firing_run_by_hand_runs_on_another_thread_unless_inline() {
        for inline in [false, true] {
            let seen: Arc<Mutex<Vec<ThreadId>>> = Arc::default();
            let saw = Arc::clone(&seen);
            let mut b = NetBuilder::new();
            let inbox = b.place::<u32>("Inbox");
            let out = b.place::<u32>("Out");
            b.seed(inbox, [1, 2]);
            let mut work = b.transition(
                "Work",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out"),),
                move |n: Lent<u32>| {
                    saw.lock().unwrap().push(thread::current().id());
                    (n.pass_on(),)
                },
            );
            if inline {
                work.inline();
            }
            let work = work.id();
            let mut net = b.build().expect("one transition");

            let firing = net.launch(work).unwrap();
            net.land(firing.run()).unwrap();

            let (done, came) = mpsc::channel();
            net.launch(work).unwrap().start(move |completed| {
                done.send(completed).unwrap();
            });
            if inline {
                assert!(
                    came.try_recv().is_ok(),
                    "an inline body runs within `start`"
                );
            } else {
                net.land(came.recv().unwrap()).unwrap();
            }
            let seen = seen.lock().unwrap();
            assert_eq!(seen.len(), 2, "inline {inline}: each body ran");
            let here = thread::current().id();
            assert!(
                seen.iter().all(|id| (*id == here) == inline),
                "inline {inline}: {seen:?}"
            );
        }
    }

    /// The clone of a parameter a body gets is taken at the launch: here
    /// the parameter changes between the launch and the body's run, which
    /// keeps the value it was launched with; the next launch sees the new.
    #[test]
    fn the_clone_a_body_gets_is_taken_at_launch() {
        #[derive(Clone, Debug)]
        struct ApiToken(String);

        let mut b = NetBuilder::new();
        let urls = b.place::<String>("Urls");
        let pages = b.place::<String>("Pages");
        b.seed(urls, [String::from("a"), String::from("b")]);
        b.param("api_token", ApiToken(String::from("first")));
        let fetch = b
            .transition(
                "Fetch",
                (
                    TakeArc::new(urls).named("urls"),
                    Param::<ApiToken>::named("api_token"),
                ),
                (pages.named("pages"),),
                |url: Lent<String>, token: ApiToken| (format!("{url}/{}", token.0),),
            )
            .id();
        let mut net = b.build().expect("a well-formed net");
        let pages_of = |net: &Net| -> Vec<String> {
            net.tokens(pages.id())
                .map(|(_, page)| page.downcast_ref::<String>().unwrap().clone())
                .collect()
        };

        let firing = net.launch(fetch).expect("enabled");
        net.set_param("api_token", ApiToken(String::from("second")))
            .expect("registered");
        net.land(firing.run()).expect("in flight");
        assert_eq!(
            pages_of(&net),
            ["a/first"],
            "the firing kept the value it was launched with"
        );

        net.step_one().expect("a working body");
        assert_eq!(pages_of(&net), ["a/first", "b/second"]);
    }

    /// The real-time limit counts from the launch: a firing held before it
    /// runs is using its time, and one whose time is up before it runs is
    /// not started.
    #[test]
    fn a_firing_held_before_it_runs_is_using_its_time() {
        let limit = Duration::from_millis(20);
        let started = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&started);
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [7]);
        let work = b
            .transition(
                "Work",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out"),),
                move |n: Lent<u32>| {
                    flag.store(true, Ordering::SeqCst);
                    (n.pass_on(),)
                },
            )
            .real_time_limit(limit)
            .id();
        let mut net = b.build().expect("one transition");

        let firing = net.launch(work).unwrap();
        assert!(firing.watch.time_left() > Duration::ZERO);
        // The test holds the firing while its limit passes: nothing else
        // runs it meanwhile, so the sleep only lets the time go by.
        thread::sleep(limit * 2);
        assert_eq!(firing.watch.time_left(), Duration::ZERO);
        let completed = firing.run();
        assert!(!completed.succeeded());
        assert!(
            !started.load(Ordering::SeqCst),
            "its time was up: not started"
        );
        let failed = match crate::NetError::from(net.land(completed).expect_err("out of time")) {
            crate::NetError::FiringFailed(failed) => failed,
            other => panic!("{other}"),
        };
        assert_eq!(
            failed
                .error
                .downcast_ref::<crate::TimedOut>()
                .map(|out| out.limit),
            Some(limit)
        );
        assert!(
            net.abandoned().is_empty(),
            "nothing ran, so nothing runs on"
        );
        assert_eq!(net.count(inbox.id()), 1);
    }

    /// Where no thread can be had for a body that is not inline, the launch
    /// is refused before it takes anything: no token moves, no firing is
    /// made, no id is spent and nothing is logged or counted.
    #[test]
    fn without_a_thread_a_launch_takes_nothing_and_spends_no_id() {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [7]);
        let away = b
            .transition(
                "Away",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id();
        let here = b
            .transition(
                "Here",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .inline()
            .id();
        let mut net = b.build().unwrap();
        net.set_thread_starter(no_thread);
        let (counts, next, version) = (net.counts(), net.next_firing_id(), net.state_counter());

        let refused = net.launch_now(away, 0.0).expect_err("no thread");
        assert_eq!(
            (
                refused.transition,
                refused.name.as_str(),
                refused.reason.as_str()
            ),
            (away, "Away", "no threads here")
        );
        assert_eq!(net.count(inbox.id()), 1, "the token stayed");
        assert!(net.in_flight().is_empty());
        assert_eq!(
            (net.counts(), net.next_firing_id()),
            (counts, next),
            "nothing counted, no id spent"
        );
        assert_eq!(net.state_counter(), version, "nothing logged");
        assert!(matches!(
            crate::NetError::from(refused.clone()),
            crate::NetError::ThreadUnavailable(ThreadUnavailable { .. })
        ));

        // An inline transition needs no thread.
        let firing = net.launch_now(here, 0.0).expect("inline");
        net.land(firing.run()).unwrap();
        assert_eq!(net.count(out.id()), 1);
    }
}
