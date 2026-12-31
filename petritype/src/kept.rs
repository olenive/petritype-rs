//! What a net keeps between calls: per transition, the answer it last worked
//! out, worked out again only once a change that can reach it has marked it.
//!
//! An answer is whether the transition can launch and with which binding,
//! the binding that makes it enabled where that differs, the priority of
//! that binding and the enabling degree. Each is worked out when first
//! needed, by a choice or a reading, and kept until a change marks it:
//!
//! - a token arriving in, leaving or changing in a place, taken or read by
//!   a firing or free again, or a net it carries changing at any depth,
//!   marks the transitions with an arc of any kind on that place
//!   ([`Net::touch`]); through a window, the transitions on its port in the
//!   subnet too, and the subnet tells the net around of its own changes to
//!   its ports as it is lifted ([`Net::lift_ports`]);
//! - in a place with a capacity, room reserved or given back, or a token
//!   out with a firing let go of, marks them too, and the transitions that
//!   produce into it are among them; room a firing of a net around reserves
//!   in this net, which no change of this net tells, is compared at every
//!   choice and reading ([`Net::forget_held`]);
//! - a parameter set marks the transitions whose guard, filter, priority or
//!   binding function names it;
//! - a binding function reads the level of the places it is handed one of,
//!   an output arc's place without a capacity among them: a change of its
//!   tokens marks it, and so does a firing that took from it and lands,
//!   which lets go of its tokens out; through a window, the readers on its
//!   port in the subnet too, and the subnet tells the net around of its
//!   own such landings at its ports as it is lifted;
//! - a switch, a launch and the end of a firing mark their own transition;
//! - a marking loaded, a net rebuilt, restored or duplicated starts with
//!   everything marked.
//!
//! An answer is one working-out, in stages that share its notes of what
//! each filter, filter over all and guard answered ([`Notes`]): the search
//! for a launch among the free tokens; only where it finds none, the
//! search that counts tokens in use, which asks only about tokens in use
//! and the choices that hold one; and, each when first needed, the priority, the enabling degree,
//! which carries on from the launch binding, and what a place's limit holds
//! it back by. No stage asks what an earlier one asked, so a designer's
//! function is asked once of the same tokens, and its one answer stands.
//! The notes go with the answer. A filter is asked once of a token in a
//! piece of work, whichever transitions carry it: what it answered is read
//! beside the notes ([`filter_answers`](crate::filter_answers)). So is a
//! guard, a priority function or a binding function, of the same tokens,
//! parameters and levels ([`shared_answers`](crate::shared_answers)),
//! whatever dropped the answer it was noted for since.
//!
//! An answer of a transition that reads external state holds for the piece
//! of work it was asked in ([`Work`](crate::clock::Work)): a call into the
//! net's tree begins one, and every call it makes joins it; a fire, a
//! step, a round of a run and a reading are each one. What a guard, filter,
//! binding or priority function fails with holds for its piece of work
//! alone, whatever its transition declares ([`Raised`]). What the calls
//! before it answered stands in the notes, at whichever stage it failed: a
//! search for bindings that failed is made again from them
//! ([`Answer::failed`]), so the next piece of work asks again the call that
//! failed alone, but of a transition that reads external state, which it
//! asks afresh. One that fails as the enabling degree is counted, a
//! binding found, fails nothing: it stops the count, kept with the firings
//! counted before it for its piece of work ([`Stopped`]).
//!
//! Whether a firing holds the net, beyond that room, the thread limit, the
//! refusal while an abandoned function runs and the selector's turn are
//! not part of an answer: each is read at every choice.
//!
//! A reading takes `&self`, so the answers sit behind a lock: a reading that
//! works an answer out stores it there, and no designer's function is ever
//! called while the lock is held, so a function that panics leaves nothing
//! half-stored and the lock unpoisoned.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::aside::Aside;
use crate::clock::SystemTime;
use crate::completion::Completion;
use crate::deep::Busy;
use crate::error::{NotEnabledReason, SelectionFailed, SelectionFault};
use crate::filter_answers::FilterAnswers;
use crate::guard::AskedInput;
use crate::ids::{PlaceId, TokenId, TransitionId};
use crate::net::Net;
use crate::priority::PriorityInfo;
use crate::search::{Found, Notes, amounts_handed, handed, question, search_setting_aside};
use crate::shared_answers::SharedAnswers;
use crate::timing::Timing;
use crate::transition::TransitionSlot;

/// One transition's answer, as far as it has been worked out: one
/// working-out, made in stages that each carry on from what the stages
/// before asked ([`Notes`]). The search for a launch among the free tokens
/// comes first; only where it finds none, the search that counts the
/// tokens in use, which asks only about them; the priority, the
/// enabling degree and what a place's limit holds it back by, each when
/// first needed.
///
/// Kept small, since it is moved whole as it is worked out, kept and
/// dropped: what is large and often absent, the notes and a reason it is
/// held back, is boxed.
#[derive(Debug, Clone)]
pub(crate) struct Answer {
    /// The binding a launch would take now, when it can launch.
    pub(crate) launch: Option<Found>,
    /// The binding that makes it enabled, every token counted whether busy
    /// or not: worked out with the answer when it cannot launch, and when
    /// first asked when it can (`None` until then). `None` with no launch
    /// binding where the search for its bindings failed: they are not
    /// known ([`Answer::failed`]).
    pub(crate) enabling: Option<Option<Found>>,
    /// The priority of the launch binding, else of the enabling one, `None`
    /// inside for a transition with neither: `None` until first asked.
    pub(crate) priority: Option<Option<f64>>,
    /// Its enabling degree, `None` until first asked: where a designer's
    /// function failed as it was counted, the firings counted before the
    /// failure ([`Stopped`]).
    pub(crate) degree: Option<u32>,
    /// Where a designer's function failed as the enabling degree was
    /// counted, what it failed with ([`Stopped`]), `None` otherwise.
    pub(crate) stopped: Option<Box<Stopped>>,
    /// What a place's limit holds it back by, where it is not enabled for
    /// that alone ([`Net::why_held_back`]): `None` until first asked.
    pub(crate) held_back: Option<Option<Box<NotEnabledReason>>>,
    /// What its filters, filters over all and guards answered as it was
    /// worked out, which every later stage reads: `None` where they said
    /// nothing, as where it has none ([`boxed`]).
    pub(crate) notes: Option<Box<Notes>>,
    /// For a transition that reads external state with a
    /// `recheck_every`, when it is next due to be asked, on the net's
    /// clock: the next piece of work after it asks again.
    pub(crate) until: Option<SystemTime>,
    /// For a transition that reads external state, the piece of work it
    /// was worked out in, the only one it holds for
    /// ([`Work`](crate::clock::Work)); for one whose filter read a key
    /// of the library's that holds for a piece of work alone
    /// ([`Notes::of_this_work`]); and for one whose search for bindings
    /// failed, whatever it declares ([`Answer::failed`]).
    pub(crate) work: Option<u64>,
    /// What its designer's functions failed with as parts of it were
    /// worked out in the piece of work under way ([`Raised`]), `None`
    /// where none did.
    pub(crate) raised: Option<Box<Raised>>,
}

/// What a transition's designer's functions failed with in one piece of
/// work, by the part of its answer each was asked for: failed again there
/// without asking, and asked again in the next, where what answered before
/// it stands ([`Notes`]). A guard, filter, key or binding function that
/// failed as its bindings were searched for leaves them unknown, so every
/// part fails there. One that failed as what a place's limit holds it back
/// by was worked out fails that part alone, for whoever asks why, and no
/// choice, which had its answer before; and a priority function that failed
/// fails the priority alone. One that stops the count of its enabling
/// degree is no part of this ([`Stopped`]).
#[derive(Debug, Clone)]
pub(crate) struct Raised {
    /// The piece of work they failed in.
    work: u64,
    /// Each part, and what it failed with.
    parts: Vec<(Part, Fault)>,
}

/// A count of the enabling degree that a guard, filter, key or binding
/// function stopped by failing as a later firing was searched for, a
/// binding having been found (`rules/enabling.md` 7): the transition is
/// enabled, its degree the firings counted before the failure, and the
/// failure is told beside it, never raised from the count. It holds for
/// the piece of work it was met in; the next counts again, asking the call
/// that failed alone, what answered before it standing ([`Notes`]).
#[derive(Debug, Clone)]
pub(crate) struct Stopped {
    /// The piece of work it was met in, `None` where none was under way:
    /// then it holds for none.
    work: Option<u64>,
    /// What the function failed with.
    fault: Fault,
}

/// What a designer's function failed with: a panic, by its words, since a
/// panic's payload cannot be copied; or a priority that is not a finite
/// number, which fails the choice.
#[derive(Debug, Clone)]
pub(crate) enum Fault {
    Panic(String),
    /// A binding function's failure, a panic of its own or of an answer it
    /// should not have given ([`Failed`](crate::binding_function::Failed)),
    /// by its words.
    Binding(String),
    Choice(SelectionFailed),
}

impl Fault {
    /// Fails again as it failed: a panic with its words, or the choice.
    fn again<R>(&self) -> Result<R, SelectionFailed> {
        match self {
            Fault::Panic(words) | Fault::Binding(words) => resume_unwind(Box::new(words.clone())),
            Fault::Choice(failed) => Err(failed.clone()),
        }
    }

    /// What a designer's function failed with as it went on as `payload`,
    /// a binding function's mark taken off: the fault kept, and the payload
    /// that goes on.
    fn of_payload(
        payload: Box<dyn std::any::Any + Send>,
    ) -> (Fault, Box<dyn std::any::Any + Send>) {
        let (payload, binding) = crate::binding_function::unmarked(payload);
        let words = crate::error::Panicked::of_payload(&*payload).message;
        let fault = if binding {
            Fault::Binding(words)
        } else {
            Fault::Panic(words)
        };
        (fault, payload)
    }
}

/// What a stage of an answer's working-out failed with, as it failed: the
/// panic's own payload, or the choice.
enum Failed {
    Panic(Box<dyn std::any::Any + Send>),
    Choice(SelectionFailed),
}

impl Answer {
    /// Whether the transition is enabled.
    pub(crate) fn enabled(&self) -> bool {
        self.launch.is_some() || matches!(self.enabling, Some(Some(_)))
    }

    /// The binding the priority is asked of: the launch binding, else the
    /// enabling one.
    fn binding(&self) -> Option<&Found> {
        self.launch
            .as_ref()
            .or(self.enabling.as_ref().and_then(Option::as_ref))
    }

    /// The answer of a transition whose bindings failed with `fault` as
    /// they were searched for: not known, and searched for again from
    /// `notes`, what the calls before the failure answered, which stand as
    /// they would had nothing failed. In the piece of work under way,
    /// `under_way`, it fails every part again; met outside any, it keeps no
    /// failure. It is marked with the piece of work `work`, that one or the
    /// last, so that a net that goes by another clock forgets it
    /// ([`Net::forget_timed`]).
    fn failed(fault: Fault, under_way: Option<u64>, work: u64, notes: Notes) -> Answer {
        Answer {
            launch: None,
            enabling: None,
            priority: None,
            degree: None,
            stopped: None,
            held_back: None,
            notes: boxed(notes),
            until: None,
            work: Some(work),
            raised: under_way.map(|work| {
                Box::new(Raised {
                    work,
                    parts: vec![(Part::Bindings, fault)],
                })
            }),
        }
    }

    /// Whether its bindings are not known, their search having failed
    /// ([`Answer::failed`]): a search that answers finds a launch binding
    /// or the enabling one.
    fn bindings_unknown(&self) -> bool {
        self.launch.is_none() && self.enabling.is_none()
    }

    /// What `part` failed with in the pieces of work `works`, those whose
    /// failures hold now, if it did: every part, where any part but the
    /// priority and what holds it back did ([`Raised`]).
    fn raised_for(&self, part: Part, works: Option<&RangeInclusive<u64>>) -> Option<&Fault> {
        let raised = self.raised.as_deref()?;
        if !works.is_some_and(|works| works.contains(&raised.work)) {
            return None;
        }
        raised
            .parts
            .iter()
            .find(|(failed, _)| {
                !matches!(failed, Part::Priority | Part::HeldBack) || *failed == part
            })
            .map(|(_, fault)| fault)
    }

    /// Keeps that `part` failed with `fault` in the piece of work `work`.
    fn keep_raised(&mut self, part: Part, fault: Fault, work: u64) {
        match self.raised.as_deref_mut() {
            Some(raised) if raised.work == work => raised.parts.push((part, fault)),
            _ => {
                self.raised = Some(Box::new(Raised {
                    work,
                    parts: vec![(part, fault)],
                }));
            }
        }
    }

    /// Whether its enabling degree is counted for the pieces of work
    /// `works`: counted whole, or stopped at a failure in one of them.
    fn counted_in(&self, works: Option<&RangeInclusive<u64>>) -> bool {
        self.degree.is_some()
            && self.stopped.as_deref().is_none_or(|stopped| {
                stopped
                    .work
                    .is_some_and(|work| works.is_some_and(|works| works.contains(&work)))
            })
    }

    /// Where the count of its enabling degree stopped at a failure, whether
    /// its binding function failed, else its guard, a filter or a key
    /// function; `None` where the count did not stop.
    pub(crate) fn stopped_by_binding(&self) -> Option<bool> {
        self.stopped
            .as_deref()
            .map(|stopped| matches!(stopped.fault, Fault::Binding(_)))
    }
}

/// Which part of an answer a caller needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    /// Whether it can launch and is enabled, and the launch binding.
    Bindings,
    /// The enabling binding too.
    Enabling,
    /// The priority too.
    Priority,
    /// The enabling degree too.
    Degree,
    /// What a place's limit holds it back by too.
    HeldBack,
}

/// What a change that a net makes at a port of its subnet changes there
/// ([`Kept::mark_from_around`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AtAPort {
    /// The tokens or the amount.
    Tokens,
    /// What a firing that took tokens there held, as it lands.
    Levels,
    /// A key of the library's of a token there, and nothing else.
    NetKeys,
}

/// What a net keeps between calls, and what tells it which answers a change
/// reaches. In memory only: never saved, duplicated or copied.
pub(crate) struct Kept {
    /// Per transition, by declaration index, its answer: `None` while
    /// marked.
    answers: Mutex<Vec<Option<Answer>>>,
    /// Per place, by index, the transitions with an arc of any kind on it,
    /// an output arc only where the place has a capacity.
    on_place: Vec<Vec<TransitionId>>,
    /// Per parameter, by index, the transitions whose guard, filter,
    /// priority, binding function or an arc's limit names it.
    on_param: Vec<Vec<TransitionId>>,
    /// Per place, by index, the transitions whose binding function is
    /// handed its level: what a landing that lets go of tokens out of it
    /// marks ([`Net::touch_levels`]).
    on_level: Vec<Vec<TransitionId>>,
    /// What the designer's filters answered about this net's tokens in the
    /// piece of work under way, whichever transition or net asked
    /// ([`filter_answers`](crate::filter_answers)).
    pub(crate) filter_answers: FilterAnswers,
    /// What the guards, priority functions and binding functions of this
    /// net answered in the piece of work under way ([`shared_answers`](crate::shared_answers)).
    pub(crate) shared_answers: SharedAnswers,
    /// The tokens of ports of this net whose nets a change of its own
    /// reached, or whose value it replaced, since the net around last
    /// lifted it, which then forgets what its functions answered of them;
    /// with the piece of work they are of, the only one that needs them.
    changed_at_ports: (u64, Vec<TokenId>),
    /// The ports of this net a change of its own reached since the net
    /// around last lifted it.
    ports: Vec<PlaceId>,
    /// The ports of this net out of which a firing of its own let go of
    /// tokens as it landed since the net around last lifted it: what the
    /// readers of a window on them in the net around are told.
    level_ports: Vec<PlaceId>,
    /// Each arc whose filter reads one of the library's keys of the tokens of its
    /// place, as the place and the transition: whose answers a change of the
    /// key marks that no other change tells ([`Net::quiescence_changed`]).
    on_net_keys: Vec<(PlaceId, TransitionId)>,
    /// The ports of this net at which a key changed so since the net
    /// around last lifted it.
    net_key_ports: Vec<PlaceId>,
    /// Its completion criteria, and what it keeps of them
    /// ([`completion`](crate::completion)); `None` for a net that declares none.
    pub(crate) completion: Option<Box<Completion>>,
    /// Whether every choice and reading checks what is kept against answers
    /// worked out afresh ([`Net::check_kept_answers`]).
    pub(crate) check: bool,
    /// The transitions that read external state, by index: asked again in
    /// each piece of work.
    external: Vec<usize>,
    /// This net's summary of itself and the nets inside it, `None` while
    /// marked ([`summary`](crate::summary)).
    summary: Mutex<Option<std::sync::Arc<crate::summary::Summary>>>,
    /// Its readiness, the part of the summary its answers decide, `None`
    /// while marked.
    readiness: Mutex<Option<std::sync::Arc<crate::summary::Summary>>>,
    /// Per transition, by index, for one that reads external state with a
    /// `recheck_every`: the instant on the net's clock its last answer
    /// holds until, set each time it is asked, and `None` once an asking
    /// failed, which gave no answer. What is due: kept while the answer is
    /// forgotten or marked, since forgetting asks nothing, and replaced only
    /// as the transition is asked again.
    rechecks: Mutex<Vec<Option<SystemTime>>>,
    /// Per transition, by index, whether it is timed; empty in a net with
    /// none, which then pays nothing for timing.
    timed: Vec<bool>,
    /// Per transition, by index, the transitions given the same designer's
    /// timing, itself among them, in declaration order; `None` where no
    /// other is, and empty in a net where none is given to two.
    same_timing: Vec<Option<Arc<[usize]>>>,
    /// What the net notes of its timed transitions
    /// ([`waits`](crate::waits)).
    waits: Mutex<Waits>,
    /// Whether a change of this net's own reached a timed transition of a
    /// subnet through a window, which is noted with this net's change.
    pub(crate) subnets_to_note: std::sync::atomic::AtomicBool,
    /// How many changes of several events this net is making, one within
    /// another: while any is, nothing is noted ([`waits`](crate::waits)).
    pub(crate) changing: u32,
    /// Whether a change of the net around, not yet whole, reached a port
    /// of this net through a window: nothing is noted until it is.
    pub(crate) held_by_around: std::sync::atomic::AtomicBool,
    /// The room a firing of a net around reserved in this net's places, by
    /// place, as the answers were worked out under it
    /// ([`Net::held_room`]): a hold that starts or lapses changes no place
    /// of this net, so it is compared at every choice and reading.
    held_room: Mutex<Vec<(PlaceId, u32)>>,
}

/// The instant each of `rechecks`, those of `transitions` by index, is due,
/// with that index, as [`Net::over_rechecks`] says.
pub(crate) fn rechecks_due(
    transitions: &[TransitionSlot],
    rechecks: &[Option<SystemTime>],
) -> impl Iterator<Item = (SystemTime, usize)> {
    let each = transitions.iter().zip(rechecks).enumerate();
    each.filter(|(_, (slot, _))| slot.switched_on && slot.room() > 0)
        .filter_map(|(index, (_, until))| Some(((*until)?, index)))
}

/// What [`Kept::same_timing`] reads.
fn same_timing(transitions: &[TransitionSlot]) -> Vec<Option<Arc<[usize]>>> {
    let mut given: HashMap<_, Vec<usize>> = HashMap::new();
    for (index, slot) in transitions.iter().enumerate() {
        if let Some(function) = slot.timing.as_ref().and_then(Timing::function_info) {
            let question = (function.id(), function.asks());
            given.entry(question).or_default().push(index);
        }
    }
    let mut same = Vec::new();
    for group in given.into_values().filter(|group| group.len() > 1) {
        same.resize(transitions.len(), None);
        let group: Arc<[usize]> = group.into();
        for &index in &*group {
            same[index] = Some(Arc::clone(&group));
        }
    }
    same
}

/// A timed transition that is enabled: since when, and when it is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Wait {
    /// Its start: the reading when it was noted enabled, or chosen.
    pub(crate) start: SystemTime,
    /// Its due instant, worked out from the start and kept until the start
    /// or a parameter its timing reads changes; `None` until worked out
    /// again.
    pub(crate) due: Option<Due>,
}

/// What a timing gave for a start: the due instant, or, where it failed,
/// the number of the piece of work it failed in, or, where it failed outside
/// one, as a net is built or a token is put, of the last one before. It is
/// not asked again until the next piece of work. The number is `None` where
/// it failed in a tree the net has left, whose numbers mean nothing here.
pub(crate) type Due = Result<SystemTime, Option<u64>>;

/// What a net notes of its timed transitions.
#[derive(Debug, Default)]
pub(crate) struct Waits {
    /// Per transition, by index: its wait while it is noted enabled.
    pub(crate) each: Vec<Option<Wait>>,
    /// The timed transitions to be noted again, in the order reached, each
    /// with whether a change reached it; else only a new piece of work did,
    /// which asks again one that reads external state
    /// ([`Net::pend_external`]), and then only a reading notes it
    /// ([`Net::note_waits`]), the change of an event not.
    pub(crate) pending: Vec<(usize, bool)>,
    /// Per transition, by index: what its timing's function panicked with
    /// as the due instant of its wait was last worked out, if it did.
    pub(crate) panics: Vec<Option<Arc<str>>>,
    /// The transitions whose timing failed as last asked, by index, and
    /// some whose wait has ended since.
    pub(crate) failed: Vec<usize>,
}

impl Waits {
    /// Whether the timing of a transition that is noted enabled failed as
    /// last asked.
    pub(crate) fn any_failed(&self) -> bool {
        self.failed.iter().any(|&index| {
            let wait = self.each.get(index).copied().flatten();
            wait.is_some_and(|wait| matches!(wait.due, Some(Err(_))))
        })
    }

    /// Before the waits of the transitions `reads` says are read in the
    /// pieces of work `works`: has each whose timing failed in none of these
    /// asked again, from the same start.
    pub(crate) fn ask_failed_again(
        &mut self,
        works: &RangeInclusive<u64>,
        reads: impl Fn(usize) -> bool,
    ) {
        let Waits {
            each,
            pending,
            failed,
            ..
        } = self;
        failed.retain(|&index| {
            // A scope that lends the net keeps its waits meanwhile.
            let Some(wait) = each.get_mut(index) else {
                return true;
            };
            let Some(Wait { due, .. }) = wait else {
                return false;
            };
            let Some(Err(failed_in)) = due else {
                return false;
            };
            if !reads(index) || failed_in.is_some_and(|work| works.contains(&work)) {
                return true;
            }
            *due = None;
            if !pending.iter().any(|&(at, _)| at == index) {
                pending.push((index, false));
            }
            false
        });
    }

    /// Pends the transition at `index`, which a change reached.
    pub(crate) fn pend_changed(&mut self, index: usize) {
        match self.pending.iter_mut().find(|(at, _)| *at == index) {
            Some((_, changed)) => *changed = true,
            None => self.pending.push((index, true)),
        }
    }
}

impl std::fmt::Debug for Kept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Kept")
            .field("check", &self.check)
            .finish_non_exhaustive()
    }
}

impl Kept {
    /// What a net just built keeps: every answer marked, and who each place
    /// and each parameter reaches.
    pub(crate) fn new(
        places: &[crate::place::PlaceSlot],
        transitions: &[TransitionSlot],
        params: &[crate::param::ParamSlot],
        criteria: Arc<[crate::completion::CompletionCriterion]>,
    ) -> Kept {
        let mut on_place: Vec<Vec<TransitionId>> = vec![Vec::new(); places.len()];
        let mut on_param: Vec<Vec<TransitionId>> = vec![Vec::new(); params.len()];
        let mut on_level: Vec<Vec<TransitionId>> = vec![Vec::new(); places.len()];
        for (index, slot) in transitions.iter().enumerate() {
            let transition = TransitionId::new(index as u32);
            // A subnet that a read arc reads whole reaches those that change it at its
            // ports too: they wait for its readers.
            for place in &*slot.apart {
                on_place[place.0 as usize].push(transition);
            }
            // A binding function reads the level of each place it is
            // handed one of, a place without a capacity included.
            for place in levels_read(slot) {
                for list in [
                    &mut on_place[place.0 as usize],
                    &mut on_level[place.0 as usize],
                ] {
                    if !list.contains(&transition) {
                        list.push(transition);
                    }
                }
            }
            // A quantitative place reaches the transitions with an arc on it.
            let amounts = slot.amounts.iter().flat_map(|amounts| amounts.places());
            // A place with a capacity reaches the transitions that produce
            // into it too: its room is part of their answer.
            let producing = slot
                .outputs
                .iter()
                .filter(|place| places[place.0 as usize].meta.capacity.is_some());
            let of_tokens = slot.inputs.iter().map(|(place, _)| place);
            for place in of_tokens.chain(producing).copied().chain(amounts) {
                let list = &mut on_place[place.0 as usize];
                if !list.contains(&transition) {
                    list.push(transition);
                }
            }
            for name in names_params(slot) {
                if let Some(at) = crate::param::param_slot_index(params, name) {
                    let list = &mut on_param[at];
                    if !list.contains(&transition) {
                        list.push(transition);
                    }
                }
            }
        }
        Kept {
            answers: Mutex::new(vec![None; transitions.len()]),
            on_place,
            on_param,
            on_level,
            filter_answers: FilterAnswers::default(),
            shared_answers: SharedAnswers::default(),
            changed_at_ports: (0, Vec::new()),
            ports: Vec::new(),
            level_ports: Vec::new(),
            on_net_keys: on_net_keys(places, transitions),
            net_key_ports: Vec::new(),
            completion: Completion::of(criteria, params),
            check: cfg!(feature = "check-kept-answers"),
            external: transitions
                .iter()
                .enumerate()
                .filter(|(_, slot)| slot.external.is_some())
                .map(|(index, _)| index)
                .collect(),
            summary: Mutex::new(None),
            readiness: Mutex::new(None),
            rechecks: Mutex::new(vec![None; transitions.len()]),
            timed: if transitions.iter().any(|slot| slot.timing.is_some()) {
                transitions
                    .iter()
                    .map(|slot| slot.timing.is_some())
                    .collect()
            } else {
                Vec::new()
            },
            same_timing: same_timing(transitions),
            // Each timed transition is noted when the net is made.
            waits: Mutex::new(Waits {
                each: vec![None; transitions.len()],
                panics: vec![None; transitions.len()],
                pending: transitions
                    .iter()
                    .enumerate()
                    .filter(|(_, slot)| slot.timing.is_some())
                    .map(|(index, _)| (index, true))
                    .collect(),
                failed: Vec::new(),
            }),
            subnets_to_note: std::sync::atomic::AtomicBool::new(false),
            changing: 0,
            held_by_around: std::sync::atomic::AtomicBool::new(false),
            held_room: Mutex::new(Vec::new()),
        }
    }

    /// Whether a transition of this net is timed.
    pub(crate) fn any_timed(&self) -> bool {
        !self.timed.is_empty()
    }

    /// The transitions given the designer's timing that the one at `index`
    /// has, itself among them; none where no other is given it.
    pub(crate) fn same_timing(&self, index: usize) -> &[usize] {
        self.same_timing
            .get(index)
            .and_then(Option::as_deref)
            .unwrap_or_default()
    }

    /// Whether the transition at `index` is timed.
    pub(crate) fn is_timed(&self, index: usize) -> bool {
        self.timed.get(index).copied().unwrap_or(false)
    }

    /// What the net notes of its timed transitions, locked.
    pub(crate) fn waits(&self) -> MutexGuard<'_, Waits> {
        self.waits.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the net notes of its timed transitions.
    pub(crate) fn waits_mut(&mut self) -> &mut Waits {
        self.waits.get_mut().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes that a change reached the transition at `index`, if it is
    /// timed: whether it is enabled is noted again.
    fn pend(timed: &[bool], waits: &mut Waits, index: usize) {
        if timed.get(index).copied().unwrap_or(false) {
            waits.pend_changed(index);
        }
    }

    /// Starts every start over: each timed transition is noted afresh.
    pub(crate) fn restart_waits(&self) {
        if !self.any_timed() {
            return;
        }
        let mut waits = self.waits();
        waits.each.fill(None);
        for index in 0..self.timed.len() {
            Kept::pend(&self.timed, &mut waits, index);
        }
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Option<Answer>>> {
        self.answers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn answers_mut(&mut self) -> &mut Vec<Option<Answer>> {
        self.answers
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Marks every answer.
    #[cfg(feature = "serde")]
    pub(crate) fn mark_all(&mut self) {
        if let Some(completion) = self.completion.as_deref_mut() {
            completion.kept_mut().all_changed();
        }
        self.filter_answers.clear();
        self.shared_answers.clear();
        self.answers_mut()
            .iter_mut()
            .for_each(|answer| *answer = None);
        if self.any_timed() {
            let waits = self.waits.get_mut().unwrap_or_else(PoisonError::into_inner);
            for index in 0..self.timed.len() {
                Kept::pend(&self.timed, waits, index);
            }
        }
        self.forget_summary();
    }

    /// Marks the answer of `transition`.
    pub(crate) fn mark(&mut self, transition: TransitionId) {
        if let Some(answer) = self.answers_mut().get_mut(transition.0 as usize) {
            *answer = None;
        }
        if self.any_timed() {
            let waits = self.waits.get_mut().unwrap_or_else(PoisonError::into_inner);
            Kept::pend(&self.timed, waits, transition.0 as usize);
        }
        self.forget_summary();
    }

    /// Marks whether the net is completed.
    pub(crate) fn forget_completion(&mut self) {
        if let Some(completion) = self.completion.as_deref_mut() {
            completion.kept_mut().changed();
        }
    }

    /// Marks the summary, and whether the net is completed: something in the net,
    /// or in a net inside it, changed.
    pub(crate) fn forget_summary(&mut self) {
        self.forget_completion();
        *self
            .summary
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner) = None;
        *self
            .readiness
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// The readiness kept, if one is.
    pub(crate) fn readiness(&self) -> Option<std::sync::Arc<crate::summary::Summary>> {
        self.readiness
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Keeps `readiness`, just worked out.
    pub(crate) fn keep_readiness(&self, readiness: std::sync::Arc<crate::summary::Summary>) {
        *self
            .readiness
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(readiness);
    }

    /// The summary kept, if one is.
    pub(crate) fn summary(&self) -> Option<std::sync::Arc<crate::summary::Summary>> {
        self.summary
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Keeps `summary`, just worked out.
    pub(crate) fn keep_summary(&self, summary: std::sync::Arc<crate::summary::Summary>) {
        *self.summary.lock().unwrap_or_else(PoisonError::into_inner) = Some(summary);
    }

    /// Whether a transition of this net reads external state.
    pub(crate) fn reads_external(&self) -> bool {
        !self.external.is_empty()
    }

    pub(crate) fn rechecks(&self) -> MutexGuard<'_, Vec<Option<SystemTime>>> {
        self.rechecks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the net notes of each timed transition, and the instant each
    /// recheck is due, per transition by index.
    pub(crate) fn instants_mut(
        &mut self,
    ) -> (&mut Vec<Option<Wait>>, &mut Vec<Option<SystemTime>>) {
        let waits = self.waits.get_mut().unwrap_or_else(PoisonError::into_inner);
        let rechecks = self
            .rechecks
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        (&mut waits.each, rechecks)
    }

    /// Marks the answers of the transitions with an arc on `place`.
    fn mark_on_place(&mut self, place: PlaceId) {
        let Kept {
            answers,
            on_place,
            timed,
            waits,
            ..
        } = self;
        let answers = answers.get_mut().unwrap_or_else(PoisonError::into_inner);
        let waits = waits.get_mut().unwrap_or_else(PoisonError::into_inner);
        if let Some(list) = on_place.get(place.0 as usize) {
            for transition in list {
                answers[transition.0 as usize] = None;
                Kept::pend(timed, waits, transition.0 as usize);
            }
        }
        if let Some(completion) = self.completion.as_deref_mut() {
            completion.kept_mut().place_changed(place);
        }
        // The place may hold nets: what they hold is summed up afresh.
        self.forget_summary();
    }

    /// Marks the answers of the transitions with an arc on each of
    /// `places`, from a reading, through the locks: what a hold on the net
    /// that starts or lapses changes ([`Net::forget_held`]).
    fn mark_on_places(&self, places: &[PlaceId]) {
        let on = |place: &PlaceId| self.on_place.get(place.0 as usize).into_iter().flatten();
        self.mark_each(places.iter().flat_map(on).copied());
        self.forget_summary_from_around();
    }

    /// Marks the answers of `transitions`, through the locks.
    fn mark_each(&self, transitions: impl Iterator<Item = TransitionId>) {
        let (mut answers, mut waits) = (self.lock(), self.waits());
        for transition in transitions {
            answers[transition.0 as usize] = None;
            Kept::pend(&self.timed, &mut waits, transition.0 as usize);
        }
    }

    /// [`forget_summary`](Kept::forget_summary), through the locks.
    pub(crate) fn forget_summary_from_around(&self) {
        if let Some(completion) = &self.completion {
            completion.kept().changed();
        }
        *self.summary.lock().unwrap_or_else(PoisonError::into_inner) = None;
        *self
            .readiness
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Marks what a change that the net around made at `port` reaches, as
    /// [`mark_on_place`](Kept::mark_on_place), [`mark_levels`](Kept::mark_levels) and
    /// [`mark_net_keys`](Kept::mark_net_keys) do for one of this net's own, but through
    /// the locks.
    pub(crate) fn mark_from_around(&self, port: PlaceId, what: AtAPort) {
        let reached =
            |lists: &[Vec<TransitionId>]| lists.get(port.0 as usize).cloned().unwrap_or_default();
        let marked = match what {
            AtAPort::Tokens => reached(&self.on_place),
            AtAPort::Levels => reached(&self.on_level),
            AtAPort::NetKeys => {
                let readers = self.on_net_keys.iter().filter(|(on, _)| *on == port);
                readers.map(|&(_, transition)| transition).collect()
            }
        };
        if what == AtAPort::Levels && marked.is_empty() {
            return;
        }
        self.mark_each(marked.into_iter());
        if what != AtAPort::Levels
            && let Some(completion) = &self.completion
        {
            completion.kept().place_changed(port);
        }
        self.forget_summary_from_around();
    }

    /// Marks the answers of the transitions that name the parameter at
    /// `index`.
    pub(crate) fn mark_param(&mut self, index: usize) {
        let Kept {
            answers,
            on_param,
            timed,
            waits,
            ..
        } = self;
        let answers = answers.get_mut().unwrap_or_else(PoisonError::into_inner);
        let waits = waits.get_mut().unwrap_or_else(PoisonError::into_inner);
        if let Some(list) = on_param.get(index) {
            for transition in list {
                answers[transition.0 as usize] = None;
                // Its due instant is worked out again, from the same start.
                if let Some(wait) = &mut waits.each[transition.0 as usize] {
                    wait.due = None;
                }
                Kept::pend(timed, waits, transition.0 as usize);
            }
        }
        if let Some(completion) = self.completion.as_deref_mut() {
            completion.kept_mut().param_changed(index);
        }
        self.forget_summary();
    }

    /// The ports a change of this net's own reached since the last call,
    /// emptied.
    pub(crate) fn take_ports(&mut self) -> Vec<PlaceId> {
        std::mem::take(&mut self.ports)
    }

    /// The ports out of which a landing of this net's own let go of tokens
    /// since the last call, emptied.
    pub(crate) fn take_level_ports(&mut self) -> Vec<PlaceId> {
        std::mem::take(&mut self.level_ports)
    }

    /// Marks the answers of the transitions whose binding function is
    /// handed the level of `place`.
    fn mark_levels(&mut self, place: PlaceId) {
        let Kept {
            answers,
            on_level,
            timed,
            waits,
            ..
        } = self;
        let Some(list) = on_level
            .get(place.0 as usize)
            .filter(|list| !list.is_empty())
        else {
            return;
        };
        let answers = answers.get_mut().unwrap_or_else(PoisonError::into_inner);
        let waits = waits.get_mut().unwrap_or_else(PoisonError::into_inner);
        for transition in list {
            answers[transition.0 as usize] = None;
            Kept::pend(timed, waits, transition.0 as usize);
        }
        self.forget_summary();
    }

    /// Marks the answers of the transitions with an arc on `place` whose
    /// filter reads one of the library's keys, what the filter of a completion
    /// criterion answered there, and the summary, which sums up what the nets there
    /// hold.
    pub(crate) fn mark_net_keys(&mut self, place: PlaceId) {
        if let Some(completion) = self.completion.as_deref_mut() {
            completion.kept_mut().place_changed(place);
        }
        let Kept {
            answers,
            on_net_keys,
            timed,
            waits,
            ..
        } = self;
        let answers = answers.get_mut().unwrap_or_else(PoisonError::into_inner);
        let waits = waits.get_mut().unwrap_or_else(PoisonError::into_inner);
        for &(_, transition) in on_net_keys.iter().filter(|(on, _)| *on == place) {
            answers[transition.0 as usize] = None;
            Kept::pend(timed, waits, transition.0 as usize);
        }
        self.forget_summary();
    }

    /// Notes the port `place` for the net around, which marks the
    /// transitions of its own whose filter reads one of the library's keys there
    /// when it next lifts this net.
    pub(crate) fn note_net_key_port(&mut self, place: PlaceId) {
        if !self.net_key_ports.contains(&place) {
            self.net_key_ports.push(place);
        }
    }

    /// Whether the filter of an arc of this net reads one of the library's keys.
    pub(crate) fn reads_net_keys(&self) -> bool {
        !self.on_net_keys.is_empty()
    }

    /// Whether the answer kept of the transition at `index` holds for one
    /// piece of work alone.
    fn is_of_one_work(&self, index: usize) -> bool {
        self.lock()[index]
            .as_ref()
            .is_some_and(|answer| answer.work.is_some())
    }

    /// Whether the answer kept of any transition whose filter reads one of the
    /// library's keys holds for one piece of work alone.
    pub(crate) fn any_of_this_work(&self) -> bool {
        let mut readers = self.on_net_keys.iter();
        readers.any(|(_, transition)| self.is_of_one_work(transition.0 as usize))
    }

    /// The transitions, by index, asked again in each piece of work: each
    /// that reads external state, and each whose filter read a key of the library's
    /// that holds for one alone.
    pub(crate) fn asked_each_work(&self) -> Vec<usize> {
        let readers = self.on_net_keys.iter();
        let readers = readers.map(|(_, transition)| transition.0 as usize);
        let of_a_key = readers.filter(|&index| self.is_of_one_work(index));
        self.external.iter().copied().chain(of_a_key).collect()
    }
}

/// What a designer's function panicked with, a binding function's mark taken
/// off its payload.
pub(crate) fn panicked(payload: Box<dyn std::any::Any + Send>) -> crate::error::Panicked {
    crate::error::Panicked::from_payload(crate::binding_function::unmarked(payload).0)
}

/// The arcs of `transitions` whose filter reads one of the library's keys of the
/// tokens of their place, each as its place and its transition.
fn on_net_keys(
    places: &[crate::place::PlaceSlot],
    transitions: &[TransitionSlot],
) -> Vec<(PlaceId, TransitionId)> {
    let mut found = Vec::new();
    for (index, slot) in transitions.iter().enumerate() {
        for ((place, _), filter) in slot.inputs.iter().zip(&slot.filters) {
            let meta = crate::net::arc_meta(places, *place);
            let reads = |filter: &crate::filter::Filter| filter.reads_a_net_key(meta);
            let each = (*place, TransitionId::new(index as u32));
            if filter.as_ref().is_some_and(reads) && !found.contains(&each) {
                found.push(each);
            }
        }
    }
    found
}

/// The places whose level a transition's binding function is handed: those
/// of the input arcs it decides and of the output arcs it names.
pub(crate) fn levels_read(slot: &TransitionSlot) -> impl Iterator<Item = PlaceId> + '_ {
    slot.binding
        .iter()
        .flat_map(|binding| &binding.inputs)
        .filter_map(|input| match input {
            crate::binding_function::Asked::Decided(arc) => Some(slot.inputs[*arc].0),
            crate::binding_function::Asked::Level(output) => Some(slot.outputs[*output]),
            _ => None,
        })
}

/// The names of the parameters a transition's guard, filters, priority,
/// binding function or the limits of its arcs read: the parameters whose change reaches its answer. A parameter only
/// its transition function is handed reaches no answer.
fn names_params(slot: &TransitionSlot) -> Vec<&str> {
    let asked = slot
        .asked
        .iter()
        .flat_map(|asked| asked.inputs.iter())
        .chain(&slot.priority_asked)
        .filter_map(|input| match input {
            crate::guard::AskedInput::Param(name) => Some(name.as_str()),
            crate::guard::AskedInput::Arc(_)
            | crate::guard::AskedInput::Amount(_)
            | crate::guard::AskedInput::Given(_) => None,
        });
    let bound = slot
        .binding
        .iter()
        .flat_map(|binding| &binding.inputs)
        .filter_map(|input| match input {
            crate::binding_function::Asked::Param(name) => Some(name.as_str()),
            _ => None,
        });
    let filtered = slot
        .filters
        .iter()
        .flatten()
        .flat_map(crate::filter::Filter::parameters);
    let timing = slot
        .timing
        .iter()
        .flat_map(crate::timing::Timing::parameters);
    let limits = crate::arc_limits::parameters(slot);
    let named = asked.chain(bound).chain(filtered).chain(timing);
    named.chain(limits).collect()
}

impl Net {
    // ----- marking --------------------------------------------------------

    /// Marks the answers a change to the tokens of `place` reaches, a place
    /// of this net's own or a window: the transitions with an arc on it,
    /// and through a window those on its port in the subnet as well.
    pub(crate) fn touch(&mut self, place: PlaceId) {
        self.kept.mark_on_place(place);
        let Some(window) = self
            .places
            .get(place.0 as usize)
            .and_then(|slot| slot.meta.window)
        else {
            self.note_port(place);
            return;
        };
        // The net around made this change, and has marked its own side.
        self.mark_subnet(window, AtAPort::Tokens);
        self.whole_subnet_changed(window.subnet);
    }

    /// Marks what a change of this net's own at a port reaches in the subnet behind
    /// `window`: through its locks, since a firing may be reading it whole.
    fn mark_subnet(&self, window: crate::place::Window, what: AtAPort) {
        let Some(subnet) = self.subnet(window.subnet) else {
            return;
        };
        subnet.kept.mark_from_around(window.port, what);
        // Its timed transitions are noted with this net's change, and not before it is
        // whole.
        if subnet.kept.any_timed() {
            let relaxed = std::sync::atomic::Ordering::Relaxed;
            self.kept.subnets_to_note.store(true, relaxed);
            if self.kept.changing > 0 {
                subnet.kept.held_by_around.store(true, relaxed);
            }
        }
    }

    /// Notes `place`, if it is one of this net's ports, for the net around
    /// to mark its window on it when it next lifts this net.
    fn note_port(&mut self, place: PlaceId) {
        if self
            .places
            .get(place.0 as usize)
            .is_some_and(|slot| slot.meta.port)
            && !self.kept.ports.contains(&place)
        {
            self.kept.ports.push(place);
        }
    }

    /// Forgets what the functions of this net, and of the subnet whose port
    /// `place` is a window on, answered of the token `token` there in the
    /// piece of work under way: its value was replaced, or a net it carries
    /// changed, which a filter, a guard, a priority or a binding function may
    /// read. Of a token in a port of this net, the net around forgets it as
    /// it lifts this one ([`Net::lift_ports`]).
    pub(crate) fn forget_answers(&mut self, place: PlaceId, token: TokenId) {
        let work = self.clock.work();
        let (window, port) = self
            .places
            .get(place.0 as usize)
            .map_or((None, false), |slot| (slot.meta.window, slot.meta.port));
        let (holder, _) = self.holder_mut(place);
        holder.kept.filter_answers.forget(token);
        holder.kept.shared_answers.forget(None, token);
        if let Some(window) = window {
            self.kept.shared_answers.forget(Some(window.subnet), token);
        } else if port {
            let (of, tokens) = &mut self.kept.changed_at_ports;
            if *of != work {
                (*of, *tokens) = (work, Vec::new());
            }
            if !tokens.contains(&token) {
                tokens.push(token);
            }
        }
    }

    /// Marks the windows on the ports of the subnet at `place` that a change
    /// of the subnet's own reached: the subnet was just lifted. Where a
    /// landing of the subnet's own let go of tokens out of a port, the
    /// transitions whose binding function reads the level of a window on
    /// it are marked too.
    pub(crate) fn lift_ports(&mut self, place: PlaceId) {
        let Some(subnet) = self
            .places
            .get_mut(place.0 as usize)
            .and_then(crate::place::PlaceSlot::subnet_net_mut)
        else {
            return;
        };
        let ports = subnet.kept.take_ports();
        let level_ports = subnet.kept.take_level_ports();
        let net_key_ports = std::mem::take(&mut subnet.kept.net_key_ports);
        for token in std::mem::take(&mut subnet.kept.changed_at_ports.1) {
            self.kept.shared_answers.forget(Some(place), token);
        }
        let windows = |places: &[crate::place::PlaceSlot], port: PlaceId| -> Vec<PlaceId> {
            places
                .iter()
                .enumerate()
                .filter(|(_, slot)| {
                    slot.meta
                        .window
                        .is_some_and(|window| window.subnet == place && window.port == port)
                })
                .map(|(index, _)| PlaceId(index as u32))
                .collect()
        };
        self.whole_subnet_changed(place);
        for port in ports {
            for window in windows(&self.places, port) {
                self.kept.mark_on_place(window);
            }
        }
        for port in level_ports {
            for window in windows(&self.places, port) {
                self.kept.mark_levels(window);
            }
        }
        for port in net_key_ports {
            for window in windows(&self.places, port) {
                self.kept.mark_net_keys(window);
            }
        }
    }

    /// Marks the readers of the levels a landing changed: the transitions
    /// whose binding function reads the level of a place without a
    /// capacity among `consumed`, the tokens the firing took, which it lets
    /// go of; through a window, those on its port in the subnet as well; and
    /// for a port of this net, the net around is told as it lifts it. A
    /// place with a capacity is marked whole as the firing lands
    /// ([`Net::touch_out`]).
    pub(crate) fn touch_levels(&mut self, consumed: &[(PlaceId, TokenId)]) {
        let mut touched: Vec<PlaceId> = Vec::new();
        for &(place, _) in consumed {
            if touched.contains(&place) {
                continue;
            }
            touched.push(place);
            let Some(meta) = self.places.get(place.0 as usize).map(|slot| &slot.meta) else {
                continue;
            };
            if meta.capacity.is_some() {
                continue;
            }
            let (window, port) = (meta.window, meta.port);
            self.kept.mark_levels(place);
            if port && !self.kept.level_ports.contains(&place) {
                self.kept.level_ports.push(place);
            }
            let Some(window) = window else {
                continue;
            };
            self.mark_subnet(window, AtAPort::Levels);
        }
    }

    /// Marks the answer of `transition`: its switch, or its own firings,
    /// changed.
    pub(crate) fn mark_transition(&mut self, transition: TransitionId) {
        self.kept.mark(transition);
        // Where it reads a subnet whole or changes it at a port, its firings keep others
        // waiting there, and a criterion of the subnet may count what they are to put.
        for at in 0..self.transitions[transition.0 as usize].apart.len() {
            let place = self.transitions[transition.0 as usize].apart[at];
            self.whole_subnet_changed(place);
        }
    }

    /// Marks what a change of the subnet of `place`, or of what stands at its ports,
    /// reaches among the transitions that read it whole, and forgets what this net's
    /// functions answered of it in the piece of work under way.
    pub(crate) fn whole_subnet_changed(&mut self, place: PlaceId) {
        let subnet = self.places[place.0 as usize].subnet.as_deref();
        if subnet.is_none_or(|subnet| subnet.whole.is_empty()) {
            return;
        }
        self.kept.mark_on_place(place);
        let token = crate::place::whole_subnet(place);
        self.kept.filter_answers.forget(token);
        self.kept.shared_answers.forget(None, token);
    }

    /// Marks everything: the net's tokens, parameters or switches were
    /// written all at once.
    #[cfg(feature = "serde")]
    pub(crate) fn mark_all(&mut self) {
        self.kept.mark_all();
    }

    // ----- what is kept, read -----------------------------------------------

    /// `f` of the answer of the transition at `index`, with at least `part`
    /// worked out: the kept one, else worked out now and kept. A guard,
    /// filter, binding or priority function that fails, a panic or a
    /// priority that is not finite, fails the call; what it failed with is
    /// kept for the piece of work under way, so that `part`, and where the
    /// bindings failed every part ([`Raised`]), fails again there as it did
    /// without asking it. In the next, it is asked again, and
    /// what answered before it stands, at whichever stage it failed. One
    /// that fails as the enabling degree is counted fails no call: the
    /// degree is the firings counted before it ([`Stopped`]).
    pub(crate) fn answer<R>(
        &self,
        index: usize,
        part: Part,
        f: impl FnOnce(&Answer) -> R,
    ) -> Result<R, SelectionFailed> {
        // A net inside is read through the net around it too, which asks
        // nothing of its own first: a hold that started or lapsed is looked
        // at here.
        self.forget_held();
        let works = self.clock.works_under_way();
        let works = works.as_ref();
        let (kept, noted) = {
            let mut answers = self.kept.lock();
            match answers[index].as_ref() {
                Some(answer) if answer.bindings_unknown() => {
                    if let Some(fault) = answer.raised_for(part, works) {
                        let fault = fault.clone();
                        drop(answers);
                        return fault.again();
                    }
                    // Searched for again from what answered before the
                    // failure, unless it reads external state, which is
                    // asked afresh.
                    let notes = answers[index].take().and_then(|failed| failed.notes);
                    (
                        None,
                        notes.filter(|notes| {
                            self.transitions[index].external.is_none() && !notes.of_this_work
                        }),
                    )
                }
                Some(answer) if self.holds(answer) => {
                    if answer.raised.is_some()
                        && let Some(fault) = answer.raised_for(part, works)
                    {
                        let fault = fault.clone();
                        drop(answers);
                        return fault.again();
                    }
                    if has(answer, part, works) {
                        if self.kept.check {
                            let answer = answer.clone();
                            drop(answers);
                            self.check_answer(index, &answer);
                            return Ok(f(&answer));
                        }
                        return Ok(f(answer));
                    }
                    // Taken out while it is worked further, its notes with
                    // it, and put back after: a reading meanwhile works its
                    // own out.
                    (answers[index].take(), None)
                }
                _ => (None, None),
            }
        };
        let mut answer = match kept {
            Some(answer) => {
                if self.kept.check {
                    self.check_answer(index, &answer);
                }
                answer
            }
            None => {
                let notes = RefCell::new(unboxed(noted));
                match catch_unwind(AssertUnwindSafe(|| self.bindings_from(index, &notes))) {
                    Ok(answer) => {
                        // Asked: what reads external state is due again from now.
                        self.kept.rechecks()[index] = answer.until;
                        answer
                    }
                    Err(payload) => {
                        // Asked too, and with no answer to hold for a time:
                        // the recheck that was due is over, and none is next.
                        self.kept.rechecks()[index] = None;
                        let (fault, payload) = Fault::of_payload(payload);
                        let failed = Answer::failed(
                            fault,
                            self.clock.work_under_way(),
                            self.clock.work(),
                            notes.into_inner(),
                        );
                        self.kept.lock()[index] = Some(failed);
                        resume_unwind(payload);
                    }
                }
            }
        };
        let failed = self.complete(index, &mut answer, part).err();
        // A key of the library's its filter read may hold for this piece of work
        // alone, and the answer then does too.
        if answer.work.is_none()
            && let Some(notes) = &answer.notes
            && notes.of_this_work
        {
            answer.work = Some(self.clock.work());
        }
        if answer.until.is_some() {
            // The readiness's earliest time may be this answer's.
            *self
                .kept
                .readiness
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = None;
        }
        let work = failed.as_ref().and_then(|_| self.clock.work_under_way());
        let result = match failed {
            None => Ok(f(&answer)),
            Some(Failed::Choice(failed)) => {
                if let Some(work) = work {
                    answer.keep_raised(part, Fault::Choice(failed.clone()), work);
                }
                Err(failed)
            }
            Some(Failed::Panic(payload)) => {
                let (fault, payload) = Fault::of_payload(payload);
                if let Some(work) = work {
                    answer.keep_raised(part, fault, work);
                }
                self.kept.lock()[index] = Some(answer);
                resume_unwind(payload);
            }
        };
        self.kept.lock()[index] = Some(answer);
        result
    }

    /// `f` of the working notes of the answer kept of the transition at
    /// `index`, which it reads and adds to: none, where no answer is kept.
    /// They are kept again whatever `f` comes to.
    pub(crate) fn with_notes<R>(&self, index: usize, f: impl FnOnce(&RefCell<Notes>) -> R) -> R {
        let noted = self.kept.lock()[index]
            .as_mut()
            .and_then(|answer| answer.notes.take());
        let notes = RefCell::new(unboxed(noted));
        let done = catch_unwind(AssertUnwindSafe(|| f(&notes)));
        if let Some(answer) = self.kept.lock()[index].as_mut() {
            answer.notes = boxed(notes.into_inner());
        }
        done.unwrap_or_else(|payload| resume_unwind(payload))
    }

    /// Whether the binding function of the transition at `index` failed as
    /// its answer was worked out in the piece of work under way, as the
    /// net keeps it: what a status tells as `binding_failed`.
    pub(crate) fn binding_failed(&self, index: usize) -> bool {
        let works = self.clock.works_under_way();
        self.kept.lock()[index]
            .as_ref()
            .and_then(|answer| answer.raised.as_deref())
            .is_some_and(|raised| {
                works
                    .as_ref()
                    .is_some_and(|works| works.contains(&raised.work))
                    && raised
                        .parts
                        .iter()
                        .any(|(_, fault)| matches!(fault, Fault::Binding(_)))
            })
    }

    /// The earliest instant a recheck of this net's own is due, with the
    /// index of its transition, the first in declaration order among those
    /// due together: of the transitions that read external state and were
    /// asked, those that can be asked again, switched on with room under
    /// their auto-concurrency. Read from what the net keeps, asking nothing.
    pub(crate) fn earliest_recheck(&self) -> Option<(SystemTime, usize)> {
        self.over_rechecks(|each| each.min())
    }

    /// What `read` makes of the instant each recheck of this net's own is
    /// due, with the index of its transition, in declaration order: those
    /// [`earliest_recheck`](Net::earliest_recheck) is the first of.
    pub(crate) fn over_rechecks<T>(
        &self,
        read: impl FnOnce(&mut dyn Iterator<Item = (SystemTime, usize)>) -> T,
    ) -> T {
        read(&mut rechecks_due(&self.transitions, &self.kept.rechecks()))
    }

    /// Whether a kept answer still holds: one a function that reads
    /// external state gave holds for the piece of work it was asked in, and
    /// there whatever its time: its time says only when the next piece of
    /// work, which asks again, is due.
    fn holds(&self, answer: &Answer) -> bool {
        answer.work.is_none_or(|work| self.clock.holds(work))
    }

    /// Works out what `part` needs of `answer` beyond what it has.
    /// A stage of its working-out that carries on from the notes of those
    /// before it, which it keeps whatever it comes to: a designer's
    /// function that panics is caught here, its payload handed back.
    fn complete(&self, index: usize, answer: &mut Answer, part: Part) -> Result<(), Failed> {
        if has(answer, part, self.clock.works_under_way().as_ref()) {
            return Ok(());
        }
        let notes = RefCell::new(unboxed(answer.notes.take()));
        let worked = catch_unwind(AssertUnwindSafe(|| self.stage(index, answer, part, &notes)));
        answer.notes = boxed(notes.into_inner());
        match worked {
            Ok(None) => Ok(()),
            Ok(Some(failed)) => Err(Failed::Choice(failed)),
            Err(payload) => Err(Failed::Panic(payload)),
        }
    }

    /// The stage of [`complete`](Net::complete) for `part`: the choice it
    /// failed, for a priority that is not finite.
    fn stage(
        &self,
        index: usize,
        answer: &mut Answer,
        part: Part,
        notes: &RefCell<Notes>,
    ) -> Option<SelectionFailed> {
        let mut fault = None;
        match part {
            Part::Bindings => {}
            Part::Enabling => {
                if answer.enabling.is_none() {
                    answer.enabling = Some(self.enabling_now(index, notes));
                }
            }
            Part::Priority => {
                if answer.priority.is_none() {
                    match answer
                        .binding()
                        .map(|binding| self.priority_once(index, binding))
                    {
                        None => answer.priority = Some(None),
                        Some(Ok(priority)) => answer.priority = Some(Some(priority)),
                        Some(Err(failed)) => fault = Some(failed),
                    }
                }
            }
            Part::Degree => {
                // Counted afresh, or again where a count stopped at a
                // failure in an earlier piece of work: the notes ask the
                // call that failed alone.
                let (degree, fault) = self.degree_now(index, answer.launch.as_ref(), notes);
                answer.degree = Some(degree);
                answer.stopped = fault.map(|fault| {
                    Box::new(Stopped {
                        work: self.clock.work_under_way(),
                        fault,
                    })
                });
            }
            Part::HeldBack => {
                if answer.held_back.is_none() {
                    let slot = &self.transitions[index];
                    answer.held_back = Some(
                        if answer.enabled() || !slot.switched_on || slot.room() == 0 {
                            None
                        } else {
                            self.held_back_by_limits(slot, notes).map(Box::new)
                        },
                    );
                }
            }
        }
        fault
    }

    // ----- answers worked out afresh -----------------------------------------

    /// The bindings of the transition at `index` as the net stands: the one a
    /// launch would take, and when there is none, the one that makes it
    /// enabled.
    pub(crate) fn bindings_now(&self, index: usize) -> Answer {
        self.bindings_from(index, &RefCell::new(Notes::default().afresh()))
    }

    /// [`bindings_now`](Net::bindings_now), a stage that asks nothing
    /// `notes` hold, and adds to them what it asks: those of a search that
    /// failed ([`Answer::failed`]), and on a panic what answered before it.
    /// The answer takes them.
    fn bindings_from(&self, index: usize, notes: &RefCell<Notes>) -> Answer {
        let slot = &self.transitions[index];
        let mut answer = Answer {
            launch: None,
            enabling: Some(None),
            priority: None,
            degree: None,
            stopped: None,
            held_back: None,
            notes: None,
            until: None,
            work: slot.external.as_ref().map(|_| self.clock.work()),
            raised: None,
        };
        if !slot.switched_on || slot.room() == 0 {
            answer.priority = Some(None);
            answer.degree = Some(0);
            return answer;
        }
        // The reading as the answer is asked for: what reads external state
        // is asked again an interval from it, never later, so that an answer
        // that changes while it is worked out is not slept past.
        let asked = slot
            .external
            .as_ref()
            .and_then(|external| external.recheck_every)
            .map(|every| (self.now(), every));
        // The room a firing of a net around holds here is taken, as the
        // places count it (PROTOCOL.md §12.3).
        let held = self.held_room();
        // None while another firing keeps it from a subnet, whatever tokens it finds.
        answer.launch = match self.is_kept_from_a_subnet(index) {
            true => None,
            false => search_setting_aside(
                self,
                slot,
                Busy::launching(),
                &mut Aside::reserving(&held),
                notes,
            ),
        };
        // Where it cannot launch, the search counting the tokens in use:
        // where none is in use, it walks the same choices, and reads every
        // answer from the notes.
        answer.enabling = match answer.launch {
            Some(_) => None,
            None => Some(self.enabling_now(index, notes)),
        };
        answer.notes = boxed(notes.take());
        // An answer read from outside the net holds as long as it says, on
        // the net's clock, until a whole millisecond; for good past the
        // last instant a clock keeps.
        answer.until = asked
            .and_then(|(asked, every)| asked.checked_add(every))
            .map(crate::clock::whole_milliseconds_up)
            .filter(|until| *until <= crate::clock::last_instant());
        answer
    }

    /// The binding that makes the transition at `index` enabled, every token
    /// counted, busy or not: a stage of its working-out, which asks
    /// nothing `notes` hold.
    pub(crate) fn enabling_now(&self, index: usize, notes: &RefCell<Notes>) -> Option<Found> {
        let slot = &self.transitions[index];
        if !slot.switched_on || slot.room() == 0 {
            return None;
        }
        search_setting_aside(
            self,
            slot,
            Busy::enabling(),
            &mut Aside::reserving(&self.held_room()),
            notes,
        )
    }

    /// The priority of `binding` for the transition at `index`: a number, or
    /// its function asked, refused when it is not finite.
    pub(crate) fn priority_now(
        &self,
        index: usize,
        binding: &Found,
    ) -> Result<f64, SelectionFailed> {
        self.priority_in(index, binding, None)
    }

    /// [`priority_now`](Net::priority_now), its function asked once of the
    /// same tokens and parameters in
    /// the piece of work under way
    /// ([`shared_answers`](crate::shared_answers)).
    fn priority_once(&self, index: usize, binding: &Found) -> Result<f64, SelectionFailed> {
        self.priority_in(index, binding, self.clock.works_under_way().as_ref())
    }

    /// The priority of `binding` for the transition at `index`, read among
    /// the answers of the pieces of work `works`, or asked for `None`.
    fn priority_in(
        &self,
        index: usize,
        binding: &Found,
        works: Option<&RangeInclusive<u64>>,
    ) -> Result<f64, SelectionFailed> {
        let slot = &self.transitions[index];
        let priority = match &slot.priority {
            PriorityInfo::Number(number) => *number,
            PriorityInfo::Function(function) => {
                // Of a batch firing, the first time's binding.
                let (whole, binding) = (binding, crate::search::first_time(slot, binding));
                let asked = &slot.priority_asked;
                let counted = crate::amount_arcs::CountedAmounts::default();
                let handed_by = |moves: Option<&crate::amount_arcs::Moves>| {
                    amounts_handed(&self.places, slot, asked, &counted, moves)
                };
                let mut amounts = handed_by(binding.moves.as_ref());
                if whole.times > 1
                    && let Some(of_the_slot) = slot.amounts.as_deref()
                {
                    // A survey hands what every time leaves, as an arc that reads
                    // all does.
                    let every_time = handed_by(whole.moves.as_ref());
                    let arcs = asked.iter().filter_map(|asked| match asked {
                        AskedInput::Amount(arc) => Some(*arc),
                        _ => None,
                    });
                    for (at, arc) in arcs.enumerate() {
                        if of_the_slot.surveys(arc) {
                            amounts[at] = every_time[at];
                        }
                    }
                }
                self.kept.shared_answers.once(
                    function.id(),
                    works,
                    || {
                        (
                            question(&self.places, slot, asked, |arc| binding.get(arc), &amounts),
                            Vec::new(),
                        )
                    },
                    || {
                        function.ask(&handed(
                            (&self.places, &self.params),
                            slot,
                            asked,
                            |arc| binding.get(arc),
                            &amounts,
                        ))
                    },
                )
            }
        };
        let transition = TransitionId::new(index as u32);
        let fault = if priority.is_nan() {
            SelectionFault::NanPriority {
                transition,
                name: slot.name.clone(),
            }
        } else if priority.is_infinite() {
            SelectionFault::InfinitePriority {
                transition,
                name: slot.name.clone(),
            }
        } else {
            return Ok(priority);
        };
        Err(SelectionFailed::new(fault))
    }

    /// The enabling degree of the transition at `index`: how many firings
    /// of it could launch at once, each with tokens of its own, the room its
    /// auto-concurrency leaves at most. Each binding found sets aside the
    /// tokens it takes and the room it reserves, and puts the tokens it
    /// reads in use to an arc that takes. A batch firing counts once, its
    /// times' tokens all set aside and their room reserved.
    ///
    /// A stage of its working-out: the first binding is `launch`, the one a
    /// launch would take, and the searches after it ask nothing `notes`
    /// hold. At an auto-concurrency of 1 there is no search. A guard,
    /// filter, key or binding function that panics as a later firing is
    /// searched for stops the count there (`rules/enabling.md` 7): the
    /// firings counted before it, 1 or more, with what it failed with,
    /// which goes no further.
    pub(crate) fn degree_now(
        &self,
        index: usize,
        launch: Option<&Found>,
        notes: &RefCell<Notes>,
    ) -> (u32, Option<Fault>) {
        let slot = &self.transitions[index];
        let Some(launch) = launch.filter(|_| slot.switched_on) else {
            return (0, None);
        };
        let room = match self.fires_one_at_a_time(index) {
            true => slot.room().min(1),
            false => slot.room(),
        };
        // The tokens the bindings found take and read, and the room in
        // places with a capacity they reserve, beside what a firing of a net
        // around holds here.
        let mut aside = Aside::reserving(&self.held_room());
        aside.counting();
        let mut degree = 0;
        let mut next = Some(launch.clone());
        while degree < room {
            let found = match next.take() {
                Some(found) => Some(found),
                None => match catch_unwind(AssertUnwindSafe(|| {
                    search_setting_aside(self, slot, Busy::launching(), &mut aside, notes)
                })) {
                    Ok(found) => found,
                    Err(payload) => return (degree, Some(Fault::of_payload(payload).0)),
                },
            };
            let Some(found) = found else {
                break;
            };
            degree += 1;
            if degree == room {
                break;
            }
            let mut nothing = true;
            for (&(place, kind), chosen) in slot.inputs.iter().zip(&found) {
                for at in chosen.positions() {
                    if kind.consumes() {
                        aside.taken.mark(place, at);
                        nothing = false;
                    } else {
                        aside.read.mark(place, at);
                    }
                }
            }
            if slot.limited {
                let counts: Vec<u32> = found.iter().map(crate::limits::chosen_count).collect();
                let reserved = aside.reserved();
                if let Ok(reserving) =
                    crate::limits::reservation(&self.places, slot, &counts, reserved, found.times)
                {
                    nothing &= reserving.is_empty();
                    aside.reserve(&reserving);
                }
            }
            if let Some(amounts) = slot.amounts.as_deref() {
                let moves = found.moves.as_ref().unwrap_or(amounts.moves());
                let amounts = amounts.of_a_firing(moves);
                aside.count_amounts(&self.places, amounts);
                // Reads are shared: one more finds as much there.
                nothing &= !amounts.move_any();
            }
            if nothing {
                // A binding that takes nothing and reserves no room is found
                // again, as often as there is room.
                return (room, None);
            }
        }
        (degree, None)
    }

    /// What every choice and every reading does first: begins a piece of
    /// work in the net's tree, or joins the one under way, held while the
    /// returned value is ([`Work`](crate::clock::Work)); and, where the net
    /// checks what it keeps, the check, of this net and every net inside
    /// it.
    pub(crate) fn begin_need(&self) -> crate::clock::Work {
        let (work, began) = crate::clock::Work::begin(&self.clock);
        if began {
            self.pend_external();
        }
        self.forget_held();
        if self.kept.check {
            self.check_deep();
            self.check_count();
        }
        work
    }

    /// The number of the piece of work under way in this net's tree, or of
    /// the last one: what [`waiting_left_due`](Net::waiting_left_due) goes
    /// on with.
    #[doc(hidden)]
    pub fn last_piece_of_work(&self) -> u64 {
        self.clock.work()
    }

    /// One piece of work of this net's tree, begun, or the one under way
    /// joined, held while the value returned is: every call into a net of
    /// the tree meanwhile joins it, so that a designer's function that
    /// reads external state is asked once in it of the same tokens. What a
    /// reader that tells one state from several calls, such as the runner,
    /// holds them in. It borrows nothing.
    #[doc(hidden)]
    pub fn piece_of_work(&self) -> impl Sized + use<> {
        self.begin_need()
    }

    /// On the outermost net of a tree, checks the tree's count of the calls
    /// on threads against those found afresh in every net of the tree: each
    /// firing in flight on a thread and each abandoned function counted.
    fn check_count(&self) {
        if self.clock.is_outermost() {
            assert_eq!(
                self.clock.shared().in_use(),
                self.in_use_deep(),
                "the tree's count of calls on threads is what its nets hold"
            );
        }
    }

    /// Marks the answers of the transitions on each place where the room a
    /// firing of a net around reserved in this net ([`Net::held_room`]) is
    /// not what they were worked out under: the hold starts as that firing
    /// takes the token that carries this net and lapses as it ends, and
    /// neither changes this net. A net no firing ever held asks nothing.
    pub(crate) fn forget_held(&self) {
        if self.held.is_none() {
            return;
        }
        let now = self.held_room();
        let mut under = self
            .kept
            .held_room
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if *under == now {
            return;
        }
        let places: Vec<PlaceId> = under.iter().chain(&now).map(|&(place, _)| place).collect();
        *under = now;
        drop(under);
        self.kept.mark_on_places(&places);
    }

    /// Marks every answer that holds until a time, and the readiness that
    /// may hold one: what a net that goes by another clock waits for starts
    /// over, since an instant of the clock it went by means nothing on it;
    /// and forgets what its functions failed with in a piece of work of
    /// that clock's tree ([`forget_raised`](Net::forget_raised)).
    pub(crate) fn forget_timed(&self) {
        // An answer read from outside holds for a piece of work of the
        // tree it was asked in.
        for answer in self.kept.lock().iter_mut() {
            if answer
                .as_ref()
                .is_some_and(|answer| answer.until.is_some() || answer.work.is_some())
            {
                *answer = None;
            }
        }
        self.forget_raised();
        self.kept.rechecks().fill(None);
        *self
            .kept
            .readiness
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        // Every start over, at the reading now, here and in the nets inside.
        for slot in &self.places {
            slot.tokens.forget_first_due();
        }
        self.kept.restart_waits();
        self.note_waits();
    }

    /// Forgets what this net's designer's functions failed with, kept for
    /// a piece of work of the tree it went by ([`Raised`]), and what its
    /// functions answered there ([`FilterAnswers`], [`SharedAnswers`]): a net that comes
    /// to go by another clock counts its pieces of work there, so the call
    /// that failed is asked again in its next one there, whatever its
    /// number, and what answered before it stands.
    pub(crate) fn forget_raised(&self) {
        self.kept.filter_answers.clear();
        self.kept.shared_answers.clear();
        for wait in self.kept.waits().each.iter_mut().flatten() {
            if let Some(Err(failed_in)) = &mut wait.due {
                *failed_in = None;
            }
        }
        for answer in self.kept.lock().iter_mut().flatten() {
            answer.raised = None;
            // A count that stopped at a failure is counted again.
            if answer.stopped.take().is_some() {
                answer.degree = None;
            }
        }
    }

    /// Notes again whether each timed transition that reads external state,
    /// itself or by a key of the library's, is enabled, at the next reading: in a new piece of work it is asked
    /// again, and may answer otherwise. Its answer is not marked: it holds
    /// for the piece of work it was asked in alone ([`Answer::work`]). The
    /// change of an event, which does not reach it, notes it not, so that a
    /// call asks it only where it reads it.
    pub(crate) fn pend_external(&self) {
        if !self.kept.any_timed() {
            return;
        }
        let again = self.kept.asked_each_work();
        if again.is_empty() {
            return;
        }
        let mut waits = self.kept.waits();
        for index in again {
            if self.kept.is_timed(index) && !waits.pending.iter().any(|(at, _)| *at == index) {
                waits.pending.push((index, false));
            }
        }
    }

    // ----- the check ----------------------------------------------------------

    /// Asks the net to check what it keeps, or stops it: while on, every
    /// choice and every reading works each answer it uses out afresh as
    /// well, and the keys kept beside every token, compares the two, and
    /// panics naming the net, the transition or the place and token, and
    /// what differed. For tests: it finds a guard, filter, key, priority or
    /// binding function that reads something the net does not hold. Off unless
    /// asked, and then it costs nothing.
    pub fn check_kept_answers(&mut self, on: bool) {
        self.kept.check = on;
    }

    /// Whether this net checks what it keeps
    /// ([`check_kept_answers`](Net::check_kept_answers)).
    pub fn checks_kept_answers(&self) -> bool {
        self.kept.check
    }

    /// Checks every answer this net keeps, and those of every net inside it
    /// at any depth, against answers worked out afresh.
    fn check_deep(&self) {
        self.forget_held();
        self.check_waits();
        let answers: Vec<Option<Answer>> = self.kept.lock().clone();
        for (index, answer) in answers.iter().enumerate() {
            if let Some(answer) = answer
                && self.holds(answer)
            {
                self.check_answer(index, answer);
            }
        }
        self.check_summary();
        self.check_first_due();
        self.check_keys();
        self.each_net_at_rest(&mut |inner| inner.check_deep());
    }

    /// Compares the keys kept beside each token of this net's own places
    /// with its keys worked out afresh, and panics where they differ. A
    /// window's tokens are its port's, checked in its subnet.
    fn check_keys(&self) {
        for (position, slot) in self.places.iter().enumerate() {
            let Some(keys) = &slot.meta.keys else {
                continue;
            };
            if slot.meta.window.is_some() {
                continue;
            }
            for (at, (token, value)) in slot.tokens.iter().enumerate() {
                let Some(kept) = slot.keys_at(at) else {
                    continue;
                };
                let fresh = keys.values(&**value);
                assert!(
                    *kept == fresh,
                    "the net {:?} kept keys for its token {token:?} in place {:?} ({:?}) that no \
                     longer hold: kept {kept:?}, worked out afresh {fresh:?}",
                    self.id,
                    slot.meta.name,
                    crate::ids::PlaceId(position as u32),
                );
            }
        }
    }

    /// Calls `visit` with each net directly inside this one: a subnet, or a
    /// net a token in a place carries, but not one a firing has taken.
    pub(crate) fn each_net_at_rest(&self, visit: &mut dyn FnMut(&Net)) {
        if !self.holds_nets {
            return;
        }
        for slot in &self.places {
            if slot.meta.window.is_some() {
                continue;
            }
            if let Some(subnet) = &slot.subnet {
                visit(subnet.net());
                continue;
            }
            let Some(nested) = slot.meta.nested else {
                continue;
            };
            for (_, value) in &slot.tokens {
                let value: &dyn std::any::Any = &**value;
                for (_, inner) in (nested.nets)(value) {
                    visit(inner);
                }
            }
        }
    }

    /// Compares the kept `answer` of the transition at `index` with one
    /// worked out afresh, part by part as far as the kept one goes, and
    /// panics where they differ.
    fn check_answer(&self, index: usize, answer: &Answer) {
        // Asked again in each piece of work, and free to answer otherwise
        // each time; and what failed is asked again in the next, as are
        // bindings whose search failed outside any piece of work.
        if self.transitions[index].external.is_some()
            || answer.work.is_some()
            || answer.raised.is_some()
            || answer.bindings_unknown()
        {
            return;
        }
        let mut fresh = self.bindings_now(index);
        let differ = |what: &str, kept: &dyn std::fmt::Debug, fresh: &dyn std::fmt::Debug| {
            panic!(
                "the net {:?} kept an answer for its transition {:?} that no longer holds: \
                 {what} kept {kept:?}, worked out afresh {fresh:?}",
                self.id, self.transitions[index].name,
            )
        };
        if fresh.launch != answer.launch {
            differ("the launch binding", &answer.launch, &fresh.launch);
        }
        let enabled = fresh.enabled();
        if enabled != answer.enabled() {
            differ("enabled", &answer.enabled(), &enabled);
        }
        let notes = RefCell::new(unboxed(fresh.notes.take()).afresh());
        if let Some(enabling) = &answer.enabling {
            let now = match &fresh.enabling {
                Some(now) => now.clone(),
                None => self.enabling_now(index, &notes),
            };
            if *enabling != now {
                differ("the enabling binding", enabling, &now);
            }
        }
        if let Some(priority) = answer.priority {
            let now = match answer.binding() {
                Some(binding) => match self.priority_now(index, binding) {
                    Ok(now) => Some(now),
                    Err(failed) => differ("the priority", &priority, &failed),
                },
                None => None,
            };
            if priority != now {
                differ("the priority", &priority, &now);
            }
        }
        // A count that stopped at a failure is not compared: a count afresh
        // would only stop at it again.
        if let Some(degree) = answer.degree.filter(|_| answer.stopped.is_none()) {
            match self.degree_now(index, fresh.launch.as_ref(), &notes) {
                (now, None) if now == degree => {}
                (now, None) => {
                    differ("the enabling degree", &degree, &now);
                }
                (now, Some(fault)) => {
                    differ(
                        "the enabling degree",
                        &degree,
                        &format_args!("{now}, the count stopped at {fault:?}"),
                    );
                }
            }
        }
        let slot = &self.transitions[index];
        if let Some(held_back) = &answer.held_back
            && !enabled
            && slot.switched_on
            && slot.room() > 0
        {
            let now = self.held_back_by_limits(slot, &notes);
            if held_back.as_deref() != now.as_ref() {
                differ("what holds it back", held_back, &now);
            }
        }
    }
}

/// `notes` as an answer keeps them: boxed, or `None` where they say
/// nothing, as for a transition with no filter and no guard.
fn boxed(notes: Notes) -> Option<Box<Notes>> {
    (!notes.is_empty()).then(|| Box::new(notes))
}

/// The notes an answer keeps, for a stage to read and add to.
fn unboxed(notes: Option<Box<Notes>>) -> Notes {
    notes.map_or_else(Notes::default, |notes| *notes)
}

/// Whether `answer` has what `part` needs in the piece of work `work`.
fn has(answer: &Answer, part: Part, works: Option<&RangeInclusive<u64>>) -> bool {
    match part {
        Part::Bindings => true,
        Part::Enabling => answer.enabling.is_some(),
        Part::Priority => answer.priority.is_some(),
        Part::Degree => answer.counted_in(works),
        Part::HeldBack => answer.held_back.is_some(),
    }
}
