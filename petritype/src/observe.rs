//! Observation: the observers a net calls at every
//! change, and the record of [`Event`]s it keeps when asked.
//!
//! A net is *observed* while it has an observer ([`Net::observe`]), while it
//! is inside a net that has one with [`Inside::Yes`] and that net reaches
//! into it, or while it keeps its record ([`Net::record_events`]), or a net
//! around it does. A net that nothing observes builds no event and makes no
//! text for one: what every change still moves is its
//! [`state_counter`](Net::state_counter) and its counts of firings.
//!
//! A net inside another is reached only through the net around it: a deep
//! step, a run, a scope, a landing. While it is reached, the net around
//! *lends* it what it has to observe it with ([`Above`]): its observers with
//! [`Inside::Yes`] and those it was lent itself, each with the way down, and
//! whether a record around wants its events, which it keeps for the net
//! around to *lift* into its record once the reach is over. A net lent
//! nothing pays nothing. Nothing is lent between calls, so nothing global or
//! static is kept for this.
//!
//! What a net that arrives inside an observed net has to tell is decided by
//! what it keeps of who was told of it: each net around that was, and the
//! version up to which ([`Told`]). Below its version, it and the nets inside
//! it are told as they are now ([`Net::tell_as_it_is`]).

use std::any::Any;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use crate::deep::Level;
use crate::error::{FiringFailed, KeyRefused, PathStep};
use crate::event::Event;
use crate::ids::{NetId, PlaceId, TokenId};
use crate::net::{Logged, Net};
use crate::place::exclusive;

/// What [`Net::observe`] and [`Net::observe_with`] hand back: the observer,
/// for [`Net::unobserve`] to take.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ObserverId {
    /// The net it observes: another net's `unobserve` takes nothing for it.
    net: NetId,
    /// Its number among that net's observers, never reused.
    number: u64,
}

/// Whether an observer of a net is called for the events of the nets inside
/// it as well ([`Net::observe_with`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Inside {
    /// For the events of every net inside it too, at any depth, a token's
    /// nets and a subnet place's subnet alike, those that arrive after it
    /// was attached included. The default, what [`Net::observe`] attaches.
    #[default]
    Yes,
    /// For the net's own events alone.
    No,
}

/// How an observer is attached ([`Net::observe_with`]): whether it is called
/// for the events of the nets inside its net, and whether its failure goes
/// on to the caller. `Observing::default()` is what [`Net::observe`]
/// attaches: inside too, and the net carries on.
///
/// An [`Inside`] converts into one, the net carrying on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Observing {
    /// Whether it is called for the events of the nets inside its net.
    pub inside: Inside,
    /// Whether its failure, a panic, goes on to the caller of the call that
    /// made the change, once the change is whole; a run lands what is in
    /// flight and ends with it. Otherwise the net carries on, and counts the
    /// failure ([`Net::observer_failures`]).
    pub stop_on_failure: bool,
}

impl From<Inside> for Observing {
    fn from(inside: Inside) -> Observing {
        Observing {
            inside,
            stop_on_failure: false,
        }
    }
}

/// An observer's function, shared with the nets inside its net while they
/// are reached.
type Call = Arc<Mutex<dyn FnMut(&Event, &[PathStep], &Net) + Send>>;

/// An observer as it is called: its function, whether its failure goes on
/// to the caller, and the failures of the net it is attached to, with that
/// net's id and its number there, which a failure's words name.
#[derive(Clone)]
struct Watcher {
    call: Call,
    stop: bool,
    failures: Arc<Failures>,
    net: NetId,
    number: u64,
}

/// The failures of a net's observers: how many, and the
/// words of the last. Kept always, and shared with the nets inside it
/// while they are reached, whose events its observers are told of.
#[derive(Debug, Default)]
pub(crate) struct Failures {
    count: std::sync::atomic::AtomicU64,
    last: Mutex<Option<String>>,
}

impl Failures {
    fn failed(&self, words: String) {
        self.count
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = Some(words);
    }
}

/// A panic, kept to go on later.
pub(crate) type Panic = Box<dyn Any + Send + 'static>;

/// One observer attached to a net.
struct Observer {
    inside: bool,
    watcher: Watcher,
}

/// What the nets around a net lend it while they reach into it.
pub(crate) struct Above {
    /// Each observer with [`Inside::Yes`] of a net around, outermost first,
    /// with the way down from its net to this one.
    observers: Vec<(Vec<PathStep>, Watcher)>,
    /// Whether a net around keeps its record: this net keeps its events
    /// for the net around to lift.
    keep: bool,
    /// Whether this net's events wait to be told to the nets around until
    /// they are lifted: the writes a transition function made into a net
    /// its firing carries, applied as the firing lands, before the token
    /// has the place and the id the way down to the net names.
    defer: bool,
    /// The runs of the nets around that listen for its failures, each with
    /// the way down from its net to this one.
    listeners: Vec<Listening>,
    /// The net around that hears of this one, the outermost of those that do,
    /// known by its [`Observation::failures`]; `None` when none does.
    hearer: Option<Arc<Failures>>,
}

impl Above {
    /// Whether it lends anything to observe the net with: an observer, a
    /// record around, or events kept to be told. Listeners alone observe
    /// nothing: the net builds no event for them.
    pub(crate) fn observes(&self) -> bool {
        !self.observers.is_empty() || self.keep || self.defer
    }
}

/// What a run listens with while it goes ([`crate::drivers`]): how many
/// firings failed in its net or in a net inside it, at any depth, a
/// cancelled one included, and the first failure, a cancel and a failure
/// that switched its transition off excepted, or key that failed as a net
/// a token carries changed (`rules/nets-and-tokens.md` 12), with the way
/// down to its net. The run sets it on its net as it starts and takes it
/// off as it returns, so a failure told before the run started is never
/// heard. A net tells it a failure as it tells its observers, whether or
/// not anything observes the net, and lends it to every net inside it that
/// it reaches, as it lends its observers.
#[derive(Debug, Default)]
pub(crate) struct FailureListener {
    first: Mutex<Option<Heard>>,
    /// Every failure heard that ends a run, in the order told, each with whether
    /// its firing landed as the run ended.
    failures: Mutex<Vec<(FiringFailed, bool)>>,
    /// Whether the run ends: it heard a firing fail that ends it, or it lands what
    /// is in flight before it returns.
    ends: AtomicBool,
    /// Whether the program acts in its part of a round, in which the run neither
    /// lands nor ends.
    program_acts: AtomicBool,
    failed: AtomicU64,
    /// The net the run runs, where the way of what it hears begins.
    net: std::sync::OnceLock<NetId>,
}

/// What ends a run, as its listener hears it: a failed firing, or a key
/// that failed, each other key that failed after it beside it.
#[derive(Debug)]
pub(crate) enum Heard {
    /// A firing that failed.
    Firing(FiringFailed),
    /// A key that cannot be worked out again as a net its token carries
    /// changed.
    Key(KeyRefused),
}

impl FailureListener {
    /// Counts `failed`, and keeps it if it is the first heard since the
    /// last [`take`](FailureListener::take) and no cancel.
    fn hear(&self, failed: FiringFailed) {
        self.failed.fetch_add(1, Ordering::Relaxed);
        if !failed.ends_a_run() {
            return;
        }
        let ends = self.ends.swap(true, Ordering::Relaxed);
        let as_it_ended = ends && !self.program_acts.load(Ordering::Relaxed);
        self.failures
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((failed.clone(), as_it_ended));
        self.first
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert(Heard::Firing(failed));
    }

    /// Keeps `refused` if it is the first heard since the last take, and
    /// else beside the first where that is a key's failure too, as
    /// [`keep_key`](crate::deep::keep_key) does.
    fn hear_key(&self, refused: KeyRefused) {
        let mut first = self.first.lock().unwrap_or_else(PoisonError::into_inner);
        match &mut *first {
            None => *first = Some(Heard::Key(refused)),
            Some(Heard::Key(key)) => key.beside(refused),
            Some(Heard::Firing(_)) => crate::deep::logged_beside(&refused),
        }
    }

    /// The first failure heard since the last take, a cancel excepted,
    /// taken.
    pub(crate) fn take(&self) -> Option<Heard> {
        self.first
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// The run lands what is in flight before it returns, the program's part of
    /// a round over, also where a panic ended it.
    pub(crate) fn run_ends(&self) {
        self.ends.store(true, Ordering::Relaxed);
        self.program_acts(false);
    }

    /// Whether the program acts in its part of a round from now on.
    pub(crate) fn program_acts(&self, acts: bool) {
        self.program_acts.store(acts, Ordering::Relaxed);
    }

    /// Every failure heard that ends a run, in the order told, taken, each with
    /// whether its firing was in flight as the run ended and landed then. One the
    /// run was not yet ending for, and one of the program's part of a round, was
    /// not.
    pub(crate) fn take_failures(&self) -> Vec<(FiringFailed, bool)> {
        std::mem::take(&mut *self.failures.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// How many firings it has heard fail, cancelled ones included.
    pub(crate) fn failed(&self) -> u64 {
        self.failed.load(Ordering::Relaxed)
    }
}

/// A listener of a net around, lent to a net inside it: the steps down
/// from the listener's net, and the id of the net each leads to, the last
/// this net's, written as it is lent ([`Net::set_lent`]).
#[derive(Clone)]
struct Listening {
    steps: Vec<PathStep>,
    ids: Vec<NetId>,
    listener: Arc<FailureListener>,
}

/// That a net around was told of a net, up to a version of it: by its events
/// told while the nets around reached into it, by a lift while they did, or as
/// it was when it came to be inside an observed net, or when the observing
/// began. Below the version, the net holds changes that one was never told.
struct Told {
    /// The net around that heard ([`Above::hearer`]), which this does not
    /// keep alive.
    hearer: Weak<Failures>,
    version: u64,
}

/// What a net keeps for observation: its observers, its record, what the
/// nets around lend it, and what it keeps for them.
#[derive(Default)]
pub(crate) struct Observation {
    observers: Vec<Observer>,
    /// The number the next observer gets.
    next: u64,
    /// Whether the net keeps its record ([`Net::record_events`]).
    recording: bool,
    /// The record: the events kept while recording, until read.
    pub(crate) events: Vec<Event>,
    /// Beside `events`, one entry each: what the error a firing failed with
    /// said, beside its [`Failed`](Event::Failed), when it is the library's.
    pub(crate) said: Vec<Option<Box<crate::said::Said>>>,
    /// What the nets around lend this one while they reach into it.
    above: Option<Box<Above>>,
    /// The events kept for the net around to lift, each with whether the
    /// observers around have been told it.
    pending: Vec<(Logged, bool)>,
    /// The changes since the net around last lifted: what it adds to its
    /// own count of changes, observed or not.
    unlifted: u64,
    /// Whether tokens kept in use here, or in a net inside, came free since
    /// the net around last lifted, which no event tells.
    freed: bool,
    /// Whether this net, or one inside, may have come to be quiescent, or no
    /// longer to be, since the net around last lifted, which no event tells.
    quiescence: bool,
    /// The nets around that were told of this net, one entry each: most
    /// nets have one at most.
    told: Vec<Told>,
    /// While above zero, an observer's panic is kept rather than let go
    /// ([`Net::keeping_panics`]).
    holding: u32,
    /// The first observer's panic kept.
    kept: Mutex<Option<Panic>>,
    /// The failures of this net's own observers.
    failures: Arc<Failures>,
    /// The runs of this net that listen for the failures in its tree.
    listeners: Vec<Arc<FailureListener>>,
}

/// What a net one step inside another has to tell it: how many changes it
/// made since it last told, the events it kept for the nets around, and the
/// keys the call under way is to work out there, or further in, as it ends.
#[derive(Default)]
pub(crate) struct Lifted {
    count: u64,
    /// Whether a token kept in use came free there with nothing told: no
    /// change to count, but what can launch may be otherwise.
    freed: bool,
    /// Whether a net there may have come to be quiescent, or no longer to be,
    /// with nothing told and no token changed ([`Net::quiescence_changed`]).
    quiescence: bool,
    events: Vec<(Logged, bool)>,
    due: crate::one_call::Noted,
}

impl Lifted {
    /// Whether the net inside changed at all, a token come free included.
    pub(crate) fn changed(&self) -> bool {
        self.count > 0 || self.freed
    }

    /// Whether the net inside may have come to be quiescent, or no longer to
    /// be, with nothing told.
    pub(crate) fn quiescence_changed(&self) -> bool {
        self.quiescence
    }

    /// The keys left to work out, taken.
    pub(crate) fn take_due(&mut self) -> crate::one_call::Noted {
        std::mem::take(&mut self.due)
    }

    /// Adds what a net one step further in had to tell, `inner`, `level`
    /// leading to it, each event handed to `tell` as this net's terms word it.
    pub(crate) fn wrap_in(&mut self, inner: Lifted, level: &Level, mut tell: impl FnMut(&Event)) {
        self.count += inner.count;
        self.freed |= inner.freed;
        self.quiescence |= inner.quiescence;
        for ((event, said), told) in inner.events {
            let event = level.wrap(event);
            tell(&event);
            self.events.push(((event, said), told));
        }
    }

    /// The events that wait to be told to the observers around.
    pub(crate) fn untold(&self) -> impl Iterator<Item = Event> + '_ {
        self.events
            .iter()
            .filter(|(_, told)| !told)
            .map(|((event, _), _)| event.clone())
    }
}

impl fmt::Debug for Observation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Observation")
            .field("observers", &self.observers.len())
            .field("recording", &self.recording)
            .field("recorded", &self.events.len())
            .field("lent", &self.above.is_some())
            .finish_non_exhaustive()
    }
}

/// Lets go of a panic kept by [`Net::keeping_panics`], if there is one.
pub(crate) fn resume(kept: Option<Panic>) {
    if let Some(panic) = kept {
        resume_unwind(panic);
    }
}

/// Calls an observer, whether or not it failed before: one that failed is
/// called again at the next change. Its failure, a panic, disturbs nothing:
/// it is logged at error level, counted on its net with its words, and
/// kept in `first`, unless one is there already, only when the observer was
/// attached to stop.
fn call(first: &mut Option<Panic>, watcher: &Watcher, event: &Event, way: &[PathStep], net: &Net) {
    let called = catch_unwind(AssertUnwindSafe(|| {
        let mut observer = watcher.call.lock().unwrap_or_else(PoisonError::into_inner);
        (*observer)(event, way, net);
    }));
    let Err(panic) = called else {
        return;
    };
    let words = failure_words(watcher, event, net, &*panic);
    log::error!("{words}");
    watcher.failures.failed(words);
    if watcher.stop {
        first.get_or_insert(panic);
    }
}

/// The words of an observer's failure: the net it is attached to, the
/// event and the net it happened in, the panic's message, and that what the
/// observer shows may be wrong.
fn failure_words(watcher: &Watcher, event: &Event, net: &Net, panic: &(dyn Any + Send)) -> String {
    let message = panic
        .downcast_ref::<&'static str>()
        .map(|message| (*message).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| String::from("a panic payload of unknown type"));
    let at = if net.id == watcher.net {
        String::new()
    } else {
        format!(" in the net {:?} inside it", net.display_name())
    };
    format!(
        "observer {} of the net {:?} failed when told of {event:?}{at}: it panicked: {message}; \
         the net carried on, and what that observer shows may be wrong",
        watcher.number, watcher.net
    )
}

impl Observation {
    /// Whether anything observes the net: an event it would make is built.
    pub(crate) fn is_observed(&self) -> bool {
        !self.observers.is_empty()
            || self.recording
            || self.above.as_deref().is_some_and(Above::observes)
    }

    /// Whether the net has an observer with [`Inside::Yes`].
    pub(crate) fn has_inside(&self) -> bool {
        self.observers.iter().any(|observer| observer.inside)
    }

    /// Whether the net has anything to observe a net inside it with.
    pub(crate) fn lends(&self) -> bool {
        self.recording
            || self.above.as_deref().is_some_and(Above::observes)
            || self.observers.iter().any(|observer| observer.inside)
    }

    /// Whether a run listens for the failures in this net: a run of its
    /// own, or of a net around it.
    pub(crate) fn listened(&self) -> bool {
        !self.listeners.is_empty()
            || self
                .above
                .as_deref()
                .is_some_and(|above| !above.listeners.is_empty())
    }

    /// What this net lends a net one step inside it, `step` the way to it,
    /// while it reaches in: its observers with [`Inside::Yes`] and those it
    /// was lent itself, each with the way down, whether to keep the events
    /// for a record around, and the runs that listen for failures. `None`
    /// when it has nothing to lend, and then the net inside pays nothing.
    pub(crate) fn lend(&self, step: impl FnOnce() -> PathStep) -> Option<Box<Above>> {
        if !self.lends() && !self.listened() {
            return None;
        }
        let step = step();
        let above = self.above.as_deref();
        let mut observers = Vec::new();
        let mut listeners = Vec::new();
        if let Some(above) = above {
            for (way, observer) in &above.observers {
                let mut way = way.clone();
                way.push(step.clone());
                observers.push((way, observer.clone()));
            }
            for listening in &above.listeners {
                let mut listening = listening.clone();
                listening.steps.push(step.clone());
                listeners.push(listening);
            }
        }
        for observer in self.observers.iter().filter(|observer| observer.inside) {
            observers.push((vec![step.clone()], observer.watcher.clone()));
        }
        for listener in &self.listeners {
            listeners.push(Listening {
                steps: vec![step.clone()],
                ids: Vec::new(),
                listener: Arc::clone(listener),
            });
        }
        Some(Box::new(Above {
            observers,
            keep: self.recording || above.is_some_and(|above| above.keep),
            defer: above.is_some_and(|above| above.defer),
            listeners,
            hearer: self.hearer(),
        }))
    }

    /// The net that hears of a net inside this one, the outermost of those
    /// that do: the one that hears of this net, or else this net, where it
    /// has something to hear with.
    fn hearer(&self) -> Option<Arc<Failures>> {
        let around = self.above.as_deref().and_then(|above| above.hearer.clone());
        around.or_else(|| {
            let hears = self.recording || self.has_inside();
            hears.then(|| Arc::clone(&self.failures))
        })
    }

    /// Notes that `hearer` was told of this net up to `version`, forgetting
    /// each other that is gone where it is new here.
    fn told_up_to(&mut self, hearer: &Arc<Failures>, version: u64) {
        let at = Arc::as_ptr(hearer);
        match self.told.iter_mut().find(|told| told.hearer.as_ptr() == at) {
            Some(told) => told.version = version,
            None => {
                self.told.retain(|told| told.hearer.strong_count() > 0);
                self.told.push(Told {
                    hearer: Arc::downgrade(hearer),
                    version,
                });
            }
        }
    }

    /// Notes that the net around that hears of this one was told of it up to
    /// `version`, where one does.
    fn heard_up_to(&mut self, version: u64) {
        if let Some(hearer) = self.above.as_deref().and_then(|above| above.hearer.clone()) {
            self.told_up_to(&hearer, version);
        }
    }

    /// The version up to which the net around that hears of this one was told
    /// of it, `None` where it was told nothing.
    fn known_up_to(&self) -> Option<u64> {
        let hearer = self.above.as_deref()?.hearer.as_ref()?;
        let at = Arc::as_ptr(hearer);
        let mut told = self.told.iter();
        told.find(|told| told.hearer.as_ptr() == at)
            .map(|told| told.version)
    }

    /// Adds to what is lent through a window what the subnet that holds the
    /// token hears with: its observers with [`Inside::Yes`], `step` the way
    /// to the token's net from that subnet, and whether to keep the events for
    /// its record ([`Net::record_through`]).
    pub(crate) fn lend_also(&self, lent: &mut Option<Box<Above>>, step: impl FnOnce() -> PathStep) {
        if !self.recording && !self.has_inside() {
            return;
        }
        let step = step();
        let lent = lent.get_or_insert_with(|| {
            Box::new(Above {
                observers: Vec::new(),
                keep: false,
                defer: false,
                listeners: Vec::new(),
                hearer: None,
            })
        });
        lent.keep |= self.recording;
        lent.hearer
            .get_or_insert_with(|| Arc::clone(&self.failures));
        for observer in self.observers.iter().filter(|observer| observer.inside) {
            lent.observers
                .push((vec![step.clone()], observer.watcher.clone()));
        }
    }

    /// Keeps in this net's record, while it keeps one, what a net inside it
    /// that `level` leads to had to tell, `lifted`, each event wrapped in this
    /// net's terms.
    pub(crate) fn record_lifted(&mut self, lifted: &Lifted, level: &Level) {
        if !self.recording {
            return;
        }
        for ((event, said), _) in &lifted.events {
            self.events.push(level.wrap(event.clone()));
            self.said.push(said.clone());
        }
    }

    /// What a net lends a net its firing carries while it applies the writes
    /// the firing's transition function made into it: nothing to call yet,
    /// the events kept untold for the landing to tell once the token has
    /// its place. A write fails no firing, so no listener is lent.
    pub(crate) fn lend_deferred(&self) -> Option<Box<Above>> {
        self.lends().then(|| {
            Box::new(Above {
                observers: Vec::new(),
                keep: true,
                defer: true,
                listeners: Vec::new(),
                hearer: self.hearer(),
            })
        })
    }

    /// Calls every observer of this net that hears an event of its own: its
    /// own, and those the nets around lent it unless the event waits to be
    /// told as it is lifted. A failure is counted, and the first of an
    /// observer attached to stop handed back once each has been called.
    fn tell_own(&self, event: &Event, net: &Net) -> Option<Panic> {
        let mut first = None;
        for observer in &self.observers {
            call(&mut first, &observer.watcher, event, &[], net);
        }
        if let Some(above) = self.above.as_deref()
            && !above.defer
        {
            for (way, observer) in &above.observers {
                call(&mut first, observer, event, way, net);
            }
        }
        first
    }

    /// Calls the observers that hear an event of a net inside this one, at
    /// the end of `way` from this net, `net` that net: those of this net's
    /// own with [`Inside::Yes`], and, unless this net's own events wait to
    /// be told, those lent to it, the way down from each.
    fn tell_inside(&self, event: &Event, way: &[PathStep], net: &Net) -> Option<Panic> {
        let mut first = None;
        for observer in self.observers.iter().filter(|observer| observer.inside) {
            call(&mut first, &observer.watcher, event, way, net);
        }
        if let Some(above) = self.above.as_deref()
            && !above.defer
        {
            for (prefix, observer) in &above.observers {
                let whole: Vec<PathStep> = prefix.iter().chain(way).cloned().collect();
                call(&mut first, observer, event, &whole, net);
            }
        }
        first
    }

    /// Notes that tokens kept in use in this net came free, told by no event.
    pub(crate) fn freed_untold(&mut self) {
        self.freed = true;
    }

    /// Notes that this net may have come to be quiescent, or no longer to be,
    /// told by no event.
    pub(crate) fn quiescence_untold(&mut self) {
        self.quiescence = true;
    }

    /// Whether this net's own events wait to be told until they are lifted.
    fn defers(&self) -> bool {
        self.above.as_deref().is_some_and(|above| above.defer)
    }

    /// Whether this net keeps an event for the nets around: a record around
    /// wants it, or it waits to be told.
    fn keeps_for_around(&self) -> bool {
        self.above
            .as_deref()
            .is_some_and(|above| above.keep || above.defer)
    }
}

/// The event `event` names, as a net `net` logged it, followed down its
/// [`Nested`](Event::Nested) and [`Subnet`](Event::Subnet) wrappers to the
/// net it happened in: that event, the way down to that net, and the net.
/// `None` when a net on the way is no longer where the wrapper says.
fn locate<'n>(
    net: &'n Net,
    event: &'n Event,
    way: &mut Vec<PathStep>,
) -> Option<(&'n Event, &'n Net)> {
    match event {
        Event::Nested {
            place,
            token,
            net: name,
            nested_id,
            event,
        } => {
            let step = PathStep::Token {
                place: *place,
                token: *token,
                net: name.clone(),
            };
            // At rest, or taken by a reservation that `Net::end_left` ends.
            let inner = net
                .step_into(&step)
                .filter(|inner| inner.id() == *nested_id)?;
            way.push(step);
            locate(inner, event, way)
        }
        Event::Subnet {
            place,
            nested_id,
            event,
        } => {
            let subnet = net
                .subnet(*place)
                .filter(|subnet| subnet.id() == *nested_id)?;
            way.push(PathStep::Subnet { place: *place });
            locate(subnet, event, way)
        }
        _ => Some((event, net)),
    }
}

impl Net {
    /// Attaches an observer to this net, called at every change of it and,
    /// with [`Inside::Yes`], of every net inside it:
    /// [`observe_with`](Net::observe_with) with [`Inside::Yes`].
    ///
    /// ```
    /// use std::sync::{Arc, Mutex};
    ///
    /// use petritype::{Event, Launch, Lent, NetBuilder, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// let out = b.place::<u32>("Out");
    /// b.port(inbox);
    /// b.transition("Double", (TakeArc::new(inbox).named("n"),), (out.named("out"),), |n: Lent<u32>| (*n * 2,));
    /// let mut net = b.build()?;
    ///
    /// // What the observer saw, and how the net stood as each event left it.
    /// let seen = Arc::new(Mutex::new(Vec::new()));
    /// let log = Arc::clone(&seen);
    /// let observer = net.observe(move |event, way, net| {
    ///     assert!(way.is_empty(), "the net's own events");
    ///     log.lock().unwrap().push((event.clone(), net.in_flight().len()));
    /// });
    /// net.put(inbox, 4);
    /// net.fire_with(None, Launch::WAIT)?;
    /// let seen = seen.lock().unwrap().clone();
    /// assert!(matches!(seen[0], (Event::Added { .. }, 0)));
    /// assert!(matches!(seen[1], (Event::Launched { .. }, 1)), "in flight at its launch");
    /// assert!(matches!(seen[2], (Event::Landed { .. }, 0)));
    /// assert!(net.unobserve(observer));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn observe<F>(&mut self, observer: F) -> ObserverId
    where
        F: FnMut(&Event, &[PathStep], &Net) + Send + 'static,
    {
        self.observe_with(observer, Inside::Yes)
    }

    /// Attaches an observer to this net, at any time, a run's `each_round`
    /// included; [`unobserve`](Net::unobserve) takes it off again.
    ///
    /// The net calls it once for each [`Event`] of the net, in the order
    /// the events happen, within the call that makes the change and on the
    /// thread that makes it, a run's included; never on a transition
    /// function's thread, and never later in a batch. Each call carries the
    /// event; the way down from this net to the net it happened in, empty
    /// for this net's own; and that net, as the event left it, to read.
    /// With [`Inside::Yes`] it is called for the events of every net inside
    /// this one as well, at any depth, the nets that arrive later included;
    /// with [`Inside::No`] for this net's own alone. The writes a
    /// transition function made into a net its firing carries are applied
    /// as the firing lands, and told once the token that carries the net
    /// has its place, before the firing's [`Landed`](Event::Landed): each
    /// with the net as all of them left it.
    ///
    /// It only reads: it is handed `&Net`, through which it changes neither
    /// that net nor any other of its tree. What it starts for later, a
    /// [`Command`](crate::Command) sent to a run among it, is the program's
    /// own. It must be `Send`, since a net moves between threads, and its
    /// own state is its to share, behind a channel or a lock.
    ///
    /// An observer's failure, a panic, never disturbs the change it was told
    /// of: the change is made whole, the record holds the event, and every
    /// other observer is still called for it. By default the net then
    /// carries on: it writes the failure's words to the
    /// [`log`](https://docs.rs/log) facade at error level, every time, words
    /// that name the net, the event and the panic and say that what the
    /// observer shows may be wrong; it counts the failure
    /// ([`observer_failures`](Net::observer_failures)); and it keeps the
    /// last words ([`last_observer_failure`](Net::last_observer_failure)).
    /// A program that installs no logger sees them through those two.
    /// Attached with
    /// [`stop_on_failure`](Observing::stop_on_failure), its panic goes on to
    /// the caller of the call that made the change, once the change is
    /// whole: a [`fire`](Net::fire), a [`step`](Net::step) or a
    /// [`press`](Net::press) panics once its firings are in flight and an
    /// inline one has landed, in whichever net, and a run once every firing it has in flight has
    /// landed, as for a panic of the net's own code. Either way a failing
    /// observer stays attached and is called again at the next change.
    ///
    /// ```
    /// use petritype::{Inside, NetBuilder, Observing};
    ///
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// b.port(inbox);
    /// let mut net = b.build()?;
    ///
    /// net.observe(|_, _, _| panic!("a viewer's own mistake"));
    /// net.put(inbox, 1);
    /// net.put(inbox, 2);
    /// assert_eq!(net.count(inbox.id()), 2, "the net carried on");
    /// assert_eq!(net.observer_failures(), 2, "and counted each failure");
    /// assert!(net.last_observer_failure().unwrap().contains("a viewer's own mistake"));
    ///
    /// let stopping = Observing { inside: Inside::No, stop_on_failure: true };
    /// net.observe_with(|_, _, _| panic!("stop here"), stopping);
    /// let put = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| net.put(inbox, 3)));
    /// assert!(put.is_err(), "its panic went on, the change made");
    /// assert_eq!(net.count(inbox.id()), 3);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// An observer is not saved or duplicated, and a net built again from
    /// its template has none. An [`Inside`] alone is an [`Observing`] that
    /// carries on.
    pub fn observe_with<F>(&mut self, observer: F, how: impl Into<Observing>) -> ObserverId
    where
        F: FnMut(&Event, &[PathStep], &Net) + Send + 'static,
    {
        let how = how.into();
        let inside = how.inside == Inside::Yes;
        if inside && !self.observation.lends() {
            self.told_inside();
        }
        let net = self.id;
        let observation = &mut self.observation;
        let number = observation.next;
        observation.next += 1;
        observation.observers.push(Observer {
            inside,
            watcher: Watcher {
                call: Arc::new(Mutex::new(observer)),
                stop: how.stop_on_failure,
                failures: Arc::clone(&observation.failures),
                net,
                number,
            },
        });
        ObserverId {
            net: self.id,
            number,
        }
    }

    /// Takes an observer off this net: true if it was attached here, false
    /// for one taken off already or attached to another net. It is called
    /// no more, from the next change on.
    pub fn unobserve(&mut self, id: ObserverId) -> bool {
        if id.net != self.id {
            return false;
        }
        let observers = &mut self.observation.observers;
        let before = observers.len();
        observers.retain(|observer| observer.watcher.number != id.number);
        observers.len() < before
    }

    /// How many times this net's observers have failed, a panic each, since
    /// it was built: kept always, so that a program can show that an
    /// observer is not working. A failure of an observer of this net told
    /// of an event of a net inside it counts here.
    pub fn observer_failures(&self) -> u64 {
        self.observation
            .failures
            .count
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The words of this net's observers' last failure, `None` before the
    /// first: the net, the event and the panic's message,
    /// and that what that observer shows may be wrong.
    pub fn last_observer_failure(&self) -> Option<String> {
        self.observation
            .failures
            .last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Asks this net to keep its record of events, or to stop: off unless
    /// asked, and switched at any time.
    ///
    /// While it is on the net keeps every [`Event`] of its own, and those
    /// of the nets inside it, each wrapped in an [`Event::Nested`] or an
    /// [`Event::Subnet`] that says where, until
    /// [`drain_events`](Net::drain_events) reads them. What it kept stays
    /// until read when it is switched off; it keeps nothing new. A net that
    /// was never asked keeps nothing, and `drain_events` hands back
    /// nothing. The record is not saved or duplicated, and a net built
    /// again from its template does not keep one until asked.
    ///
    /// ```
    /// use petritype::{Event, NetBuilder};
    ///
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// b.port(inbox);
    /// let mut net = b.build()?;
    ///
    /// net.put(inbox, 1);
    /// assert_eq!(net.drain_events().count(), 0, "not asked");
    /// net.record_events(true);
    /// let token = net.put(inbox, 2);
    /// assert_eq!(net.drain_events().collect::<Vec<_>>(), [Event::Added { place: inbox.id(), token, firing: None }]);
    /// assert_eq!(net.state_counter(), 2, "every change counts, observed or not");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn record_events(&mut self, on: bool) {
        if on && !self.observation.lends() {
            self.told_inside();
        }
        self.observation.recording = on;
    }

    /// Whether this net keeps its record of events
    /// ([`record_events`](Net::record_events)).
    pub fn records_events(&self) -> bool {
        self.observation.recording
    }

    /// Whether anything observes this net, so that an event it would make
    /// is built.
    pub(crate) fn observed(&self) -> bool {
        self.observation.is_observed()
    }

    /// Counts a change, and, if anything observes this net, builds its
    /// event with `make`, keeps it where it is wanted and tells the
    /// observers. Every change the net makes goes through here, which is
    /// what makes [`state_counter`](Net::state_counter) a count of changes:
    /// one firing moves it twice, at its [`Launched`](Event::Launched) and
    /// at the [`Landed`](Event::Landed) or [`Failed`](Event::Failed) that
    /// ends it.
    pub(crate) fn emit(&mut self, make: impl FnOnce() -> Event) {
        self.emit_said(|| (make(), None));
    }

    /// [`emit`](Net::emit), with what a failure's error said beside its
    /// event.
    pub(crate) fn emit_said(&mut self, make: impl FnOnce() -> Logged) {
        self.count_change();
        // An event outside a change of several is a whole change: what holds
        // after it is noted of its timed transitions before anyone hears of
        // it. Within one, nothing is noted until it is whole.
        self.note_changes();
        if self.observation.is_observed() {
            let logged = make();
            self.tell(logged);
        }
    }

    /// Counts a change of this net's own.
    pub(crate) fn count_change(&mut self) {
        self.state_counter += 1;
        self.observation.unlifted += 1;
        self.keys_due.changed_here();
    }

    /// Counts here the changes the net one step inside this one that `level`
    /// leads to made, `lifted`, each one a change, and keeps the keys left to
    /// work out there for the call here ([`join_due`](Net::join_due)).
    pub(crate) fn count_lifted(&mut self, lifted: &mut Lifted, level: &Level) {
        self.join_due(level, lifted.take_due());
        let count = std::mem::take(&mut lifted.count);
        self.state_counter += count;
        self.observation.unlifted += count;
    }

    /// An event built: kept in the record and for the nets around, as each
    /// wants it, and then told, so that an observer that panics loses no
    /// event for the others.
    pub(crate) fn tell(&mut self, (event, said): Logged) {
        enum At {
            Record,
            Pending,
            Here(Event),
        }
        self.observation.heard_up_to(self.state_counter);
        let observation = &mut self.observation;
        let for_around = observation.keeps_for_around();
        let told = !observation.defers();
        let at = if observation.recording {
            if for_around {
                observation
                    .pending
                    .push(((event.clone(), said.clone()), told));
            }
            observation.events.push(event);
            observation.said.push(said);
            At::Record
        } else if for_around {
            observation.pending.push(((event, said), told));
            At::Pending
        } else {
            At::Here(event)
        };
        let this: &Net = self;
        let event = match &at {
            At::Record => this.observation.events.last(),
            At::Pending => this.observation.pending.last().map(|((event, _), _)| event),
            At::Here(event) => Some(event),
        }
        .expect("the event was kept just now");
        let panicked = this.observation.tell_own(event, this);
        if let Some(panic) = panicked {
            self.observer_panicked(panic);
        }
    }

    /// An event of this net, told though the net does not change, since a
    /// function keeps it: to the net's own observers now, a panic of one to
    /// `first`, and into `lifted` for the net around. This net's own record
    /// does not hold it.
    pub(crate) fn tell_unchanged(
        &self,
        logged: Logged,
        lifted: &mut Lifted,
        first: &mut Option<Panic>,
    ) {
        let panicked = self.observation.tell_own(&logged.0, self);
        *first = first.take().or(panicked);
        lifted.count += 1;
        lifted.events.push((logged, false));
    }

    /// An observer's panic: kept while
    /// [`keeping_panics`](Net::keeping_panics) runs, else let go now.
    pub(crate) fn observer_panicked(&mut self, panic: Panic) {
        if self.observation.holding > 0 {
            self.observation
                .kept
                .get_mut()
                .unwrap_or_else(PoisonError::into_inner)
                .get_or_insert(panic);
        } else {
            resume_unwind(panic);
        }
    }

    /// Runs `f` with this net's observers' panics kept rather than let go,
    /// and hands back the first with what `f` returned, for the caller to
    /// let go once it has done what it must: land the firing it launched.
    /// A panic of `f` itself goes on at once.
    pub(crate) fn keeping_panics<R>(
        &mut self,
        f: impl FnOnce(&mut Net) -> R,
    ) -> (R, Option<Panic>) {
        self.observation.holding += 1;
        let result = catch_unwind(AssertUnwindSafe(|| f(&mut *self)));
        self.observation.holding -= 1;
        let kept = if self.observation.holding == 0 {
            self.observation
                .kept
                .get_mut()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
        } else {
            None
        };
        match result {
            Ok(result) => (result, kept),
            Err(panic) => resume_unwind(panic),
        }
    }

    /// Sets what the nets around lend this one, for as long as they reach
    /// into it; `None` once they are done. Each listener lent learns this
    /// net's id, the end of its way down.
    pub(crate) fn set_lent(&mut self, mut above: Option<Box<Above>>) {
        if let Some(above) = above.as_deref_mut() {
            for listening in &mut above.listeners {
                listening.ids.push(self.id);
            }
        }
        self.observation.above = above;
    }

    /// Sets `listener` to hear the failures in this net's tree from now on,
    /// for a run of this net, until
    /// [`stop_listening`](Net::stop_listening).
    pub(crate) fn listen_for_failures(&mut self, listener: Arc<FailureListener>) {
        let _ = listener.net.set(self.id);
        self.observation.listeners.push(listener);
    }

    /// Takes `listener` off this net: it hears nothing more. One the net
    /// does not have, such as one set on a net a run's `each_round`
    /// replaced, is let be.
    pub(crate) fn stop_listening(&mut self, listener: &Arc<FailureListener>) {
        self.observation
            .listeners
            .retain(|each| !Arc::ptr_eq(each, listener));
    }

    /// Tells every run that listens for the failures in this net
    /// ([`FailureListener`]) that firing `failed` of this net failed: a run
    /// of this net, `failed` as it is, and a run of a net around, `failed`
    /// along the way down to this net.
    pub(crate) fn tell_listeners(&self, failed: &FiringFailed) {
        if !self.observation.listened() {
            return;
        }
        for listener in &self.observation.listeners {
            listener.hear(failed.clone());
        }
        let Some(above) = self.observation.above.as_deref() else {
            return;
        };
        for listening in &above.listeners {
            debug_assert_eq!(listening.steps.len(), listening.ids.len());
            let way: Vec<Level> = listening
                .steps
                .iter()
                .zip(&listening.ids)
                .map(|(step, &id)| Level {
                    step: step.clone(),
                    id,
                })
                .collect();
            listening.listener.hear(failed.clone().along(&way));
        }
    }

    /// Tells every run that listens for the failures in this net that a key
    /// of a token of this net failed as a net it carries changed,
    /// `refused`, whose way leads down from this net: a run of this net
    /// `refused` as it is, and a run of a net around `refused` along the
    /// way down to this net. False, telling nothing, where no run listens.
    pub(crate) fn tell_listeners_key(&self, refused: &KeyRefused) -> bool {
        if !self.observation.listened() {
            return false;
        }
        for listener in &self.observation.listeners {
            listener.hear_key(refused.clone());
        }
        if let Some(above) = self.observation.above.as_deref() {
            for listening in &above.listeners {
                let way: Vec<Level> = listening
                    .steps
                    .iter()
                    .zip(&listening.ids)
                    .map(|(step, &id)| Level {
                        step: step.clone(),
                        id,
                    })
                    .collect();
                let from = listening.listener.net.get().copied().unwrap_or(self.id);
                listening
                    .listener
                    .hear_key(refused.clone().along(&way, from));
            }
        }
        true
    }

    /// What this net has to tell the net around it, taken: its changes
    /// since it last told, the events it kept for the nets around, and the
    /// keys left to work out.
    pub(crate) fn take_lifted(&mut self) -> Lifted {
        Lifted {
            count: std::mem::take(&mut self.observation.unlifted),
            freed: std::mem::take(&mut self.observation.freed),
            quiescence: std::mem::take(&mut self.observation.quiescence),
            events: std::mem::take(&mut self.observation.pending),
            due: self.keys_due.take(),
        }
    }

    /// Lifts what the net one step inside this one that `level` leads to had
    /// to tell: its changes counted here, each one a change; the keys left
    /// to work out there kept for the call here ([`join_due`](Net::join_due));
    /// each event it kept wrapped into this net's terms, told to the observers that have not heard it
    /// yet, found down the wrappers, and kept in this net's record and for
    /// the nets around, as each wants it. An observer's panic goes on once
    /// every event is kept, or is kept while
    /// [`keeping_panics`](Net::keeping_panics) runs.
    pub(crate) fn lift_in(&mut self, mut lifted: Lifted, level: &Level) {
        self.observation.freed |= lifted.freed;
        self.observation.quiescence |= lifted.quiescence;
        self.count_lifted(&mut lifted, level);
        let mut first = None;
        for ((event, said), told) in lifted.events {
            let event = level.wrap(event);
            if !told && let Some(panic) = self.tell_lifted(&event) {
                first.get_or_insert(panic);
            }
            let observation = &mut self.observation;
            let told = told || !observation.defers();
            let for_around = observation.above.as_deref().is_some_and(|above| above.keep) || !told;
            match (observation.recording, for_around) {
                (true, true) => {
                    observation
                        .pending
                        .push(((event.clone(), said.clone()), told));
                    observation.events.push(event);
                    observation.said.push(said);
                }
                (true, false) => {
                    observation.events.push(event);
                    observation.said.push(said);
                }
                (false, true) => observation.pending.push(((event, said), told)),
                (false, false) => {}
            }
        }
        self.observation.heard_up_to(self.state_counter);
        self.note_changes();
        if let Some(panic) = first {
            self.observer_panicked(panic);
        }
    }

    /// Tells the observers of this net that hear the nets inside it of
    /// `event`, an event of a net inside wrapped in this net's terms, found
    /// down its wrappers: the first panic handed back.
    pub(crate) fn tell_lifted(&self, event: &Event) -> Option<Panic> {
        let mut way = Vec::new();
        let (inner, net) = locate(self, event, &mut way)?;
        self.observation.tell_inside(inner, &way, net)
    }

    /// Takes the events this net recorded, each beside what its failure
    /// said.
    pub(crate) fn take_record(&mut self) -> impl Iterator<Item = Logged> + '_ {
        let observation = &mut self.observation;
        debug_assert_eq!(observation.events.len(), observation.said.len());
        observation.events.drain(..).zip(observation.said.drain(..))
    }

    /// Forgets what this net has to tell and what it recorded: what its
    /// setup did is no change.
    pub(crate) fn forget_events(&mut self) {
        self.keys_due.take();
        let observation = &mut self.observation;
        observation.events.clear();
        observation.said.clear();
        observation.pending.clear();
        observation.unlifted = 0;
        observation.freed = false;
        observation.quiescence = false;
    }

    /// Tells the nets around, which lend this net what they observe it
    /// with, what it holds now, if it or a net inside it, at any depth, holds
    /// changes they were never told, whichever of them changed: for a net that
    /// comes to be inside an observed net. Told as the nets' own events, which
    /// move no version: nothing changed.
    ///
    /// A net unchanged since it was built tells nothing, and neither does one
    /// unchanged since another net was told of it, where the net that hears now
    /// never was.
    pub(crate) fn tell_as_it_is(&mut self) {
        let observation = &self.observation;
        let latest = || observation.told.iter().map(|told| told.version).max();
        let known = observation.known_up_to().or_else(latest);
        if known.unwrap_or(0) != self.state_counter {
            self.tell_whole(known.is_some());
        }
    }

    /// Tells this net and every net inside it, at any depth: what it holds, or,
    /// with `again`, that its marking is to be read again.
    ///
    /// What it holds is one [`Added`](Event::Added) per token of each of its
    /// places, in place order and oldest first, and one
    /// [`AmountAdded`](Event::AmountAdded) of what is present at a quantitative
    /// place. That cannot say what has left a net told of before, which says
    /// [`Resynced`](Event::Resynced) instead, once for the net. After that the
    /// nets inside, each where it stands: a subnet at its subnet place, a
    /// carried net after its token. A port's tokens are its subnet's, told there.
    ///
    /// A net inside one that is to be read again is to be read again too, but
    /// for a carried one that is known: whose every change was told to the net
    /// that hears this. Every net told so is told up to its version.
    fn tell_whole(&mut self, again: bool) {
        if again && self.observed() {
            self.tell((Event::Resynced, None));
        }
        for index in 0..self.places.len() {
            let place = PlaceId(index as u32);
            let slot = &self.places[index];
            if slot.meta.window.is_some() {
                continue;
            }
            if slot.subnet.is_some() {
                let lent = self.observation.lend(|| PathStep::Subnet { place });
                // One that a firing reads whole tells no more than a token's net that a
                // firing reads.
                let Some(subnet) = self.places[index].subnet_net_mut() else {
                    continue;
                };
                subnet.set_lent(lent);
                let again = again || subnet.observation.known_up_to().is_some();
                subnet.tell_whole(again);
                subnet.set_lent(None);
                let nested_id = subnet.id;
                let lifted = subnet.take_lifted();
                self.lift_subnet(place, nested_id, lifted);
                continue;
            }
            if let Some(quantity) = slot.quantity.as_deref() {
                let (amount, level) = quantity.present();
                if !again && self.observed() {
                    let told = Event::AmountAdded {
                        place,
                        amount,
                        level,
                    };
                    self.tell((told, None));
                }
                continue;
            }
            let nested = slot.meta.nested;
            if again && nested.is_none() {
                continue;
            }
            let tokens: Vec<TokenId> = slot.tokens.iter().map(|(token, _)| *token).collect();
            for token in tokens {
                if !again && self.observed() {
                    self.tell((
                        Event::Added {
                            place,
                            token,
                            firing: None,
                        },
                        None,
                    ));
                }
                let Some(nested) = nested else {
                    continue;
                };
                let mut lent = self.lend_token_nets(place, token);
                let slot = &mut self.places[index];
                let Some(at) = slot.position(token) else {
                    continue;
                };
                let lifted: Vec<(String, NetId, Lifted)> =
                    match exclusive(slot.tokens.value_mut(at)) {
                        Some(value) => (nested.nets_mut)(value)
                            .into_iter()
                            .map(|(name, inner)| {
                                let id = inner.id;
                                let above = lent
                                    .iter_mut()
                                    .find(|(at, _)| *at == id)
                                    .and_then(|(_, above)| above.take());
                                inner.set_lent(above);
                                let known = inner.observation.known_up_to();
                                if !again || known != Some(inner.state_counter) {
                                    inner.tell_whole(again || known.is_some());
                                }
                                inner.set_lent(None);
                                (name.to_owned(), id, inner.take_lifted())
                            })
                            .collect(),
                        // A token a firing reads cannot be reached: its nets
                        // are not told.
                        None => Vec::new(),
                    };
                for (name, nested_id, lifted) in lifted {
                    self.lift_in(lifted, &Level::of_token(place, token, name, nested_id));
                }
            }
        }
        self.observation.heard_up_to(self.state_counter);
    }

    /// What this net lends each net of the token `token` in its own place
    /// `place`, by the net's id.
    fn lend_token_nets(&self, place: PlaceId, token: TokenId) -> Vec<(NetId, Option<Box<Above>>)> {
        if !self.observation.lends() {
            return Vec::new();
        }
        self.nested(place, token)
            .unwrap_or_default()
            .into_iter()
            .map(|(name, inner)| {
                let lent = self.observation.lend(|| PathStep::Token {
                    place,
                    token,
                    net: name.to_owned(),
                });
                (inner.id, lent)
            })
            .collect()
    }

    /// Notes that this net was told of every net inside it, at any depth, up
    /// to its version: an observer or a record that starts here reads the net
    /// as it is, so what the nets inside held before is not told again when
    /// they move. A subnet moves with the net around it, whose note serves.
    fn told_inside(&mut self) {
        let hearer = Arc::clone(&self.observation.failures);
        self.told_inside_to(&hearer);
    }

    fn told_inside_to(&mut self, hearer: &Arc<Failures>) {
        for slot in &mut self.places {
            if slot.meta.subnet {
                if let Some(subnet) = slot.subnet_net_mut() {
                    subnet.told_inside_to(hearer);
                }
                continue;
            }
            let Some(nested) = slot.meta.nested else {
                continue;
            };
            if slot.meta.window.is_some() {
                continue;
            }
            for at in 0..slot.tokens.len() {
                let Some(value) = exclusive(slot.tokens.value_mut(at)) else {
                    continue;
                };
                for (_, inner) in (nested.nets_mut)(value) {
                    inner.observation.told_up_to(hearer, inner.state_counter);
                    inner.told_inside_to(hearer);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{Net, NetBuilder};

    /// A net keeps no note of a net that heard of it and is gone.
    #[test]
    fn a_net_that_heard_and_is_gone_is_forgotten_as_another_hears() {
        let mut b = NetBuilder::new();
        let till = b.place::<u32>("Till");
        b.port(till);
        let mut moved = b.build().expect("a till");
        for coin in 0..5 {
            moved.put(till, coin);
            let mut b = NetBuilder::new();
            let road = b.place_nested::<Net>("Road");
            b.port(road);
            let mut town = b.build().expect("a town");
            town.record_events(true);
            town.put(road, moved);
            moved = town.take(road, 1).pop().expect("on the road");
        }
        assert_eq!(moved.observation.told.len(), 1);
    }
}
