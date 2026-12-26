//! A transition function on a thread has begun once its firing launches
//! (`rules/firing.md` 17): a firing that ends before its thread has called
//! its function, cancelled, past its real-time limit or past its deadline,
//! or a try out of time, abandons the function as one whose thread had
//! called it, with the same events, failure and refusals (rule 19). The
//! function never runs: its thread lets go of it as it reaches it, which
//! counts as its return, and the net tells that return at its next call
//! that looks.
//!
//! A function's thread is held back by the net's thread starter, which
//! keeps the thread's work in a lot until the test lets it through
//! ([`held`]), so that no assertion depends on how soon a thread runs; a
//! return is waited for with the net's own `wake_on_return` ([`Returns`]).

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, SystemTime};

use petritype::control::Value;
use petritype::drivers::{self, Mode, RunSignal};
use petritype::{
    AskFiring, Clock, DeadlinePassed, Event, FailureKind, Firing, FiringId, FiringInfo,
    FunctionStillRunning, InFlightSummary, Lent, ManualTime, Net, NetBuilder, NetError, NetId,
    Outcome, PlaceRef, ReadArc, TakeArc, TimedOut, Timing, TransitionBuilder, TransitionId,
};

use crate::support;
use support::gate::{Gate, PATIENCE, Returns, patiently};

const MODES: [Mode; 2] = [Mode::Sequential, Mode::Concurrent];

/// 2027-01-15T09:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_799_971_200 + 9 * 3_600)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

// ----- threads held back ------------------------------------------------------

type Work = Box<dyn FnOnce() + Send>;

/// What a [`held`] starter keeps back for one test: whether it lets threads
/// start, and the work of each it has not started.
struct Lot(Mutex<Kept>);

struct Kept {
    open: bool,
    work: Vec<Work>,
}

/// One lot for each test, or each part of one, that holds threads back,
/// named by its number.
static LOTS: [Lot; 16] = [const {
    Lot(Mutex::new(Kept {
        open: false,
        work: Vec::new(),
    }))
}; 16];

fn kept(lot: usize) -> MutexGuard<'static, Kept> {
    LOTS[lot].0.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A net's thread starter that holds threads back: while lot `LOT` is shut
/// it keeps each thread's work there and starts nothing, as a thread the
/// system has not yet run; once the lot is open, it starts each at once.
fn held<const LOT: usize>(work: Work) -> std::io::Result<()> {
    let mut lot = kept(LOT);
    if lot.open {
        drop(lot);
        return start(work);
    }
    lot.work.push(work);
    Ok(())
}

fn start(work: Work) -> std::io::Result<()> {
    thread::Builder::new().spawn(work).map(drop)
}

/// Opens lot `lot`: each thread it kept starts now, and each later one at
/// once.
fn open(lot: usize) {
    let work = {
        let mut lot = kept(lot);
        lot.open = true;
        std::mem::take(&mut lot.work)
    };
    for each in work {
        start(each).expect("a thread");
    }
}

/// Runs here, to its end, the one thread lot `lot` kept, which reaches the
/// function and calls it or lets go of it.
fn let_one_through(lot: usize) {
    let work = {
        let mut lot = kept(lot);
        assert_eq!(lot.work.len(), 1, "one thread kept");
        lot.work.remove(0)
    };
    work();
}

/// How many threads lot `lot` keeps.
fn kept_back(lot: usize) -> usize {
    kept(lot).work.len()
}

// ----- the net ----------------------------------------------------------------

/// A function that notes each firing it is called for, then waits at its
/// gate.
#[derive(Clone)]
struct Function {
    called: Arc<Mutex<Vec<FiringId>>>,
    gate: Gate,
}

impl Function {
    fn new(gate: &Gate) -> Function {
        Function {
            called: Arc::default(),
            gate: gate.clone(),
        }
    }

    /// The firings it was called for.
    fn called(&self) -> Vec<FiringId> {
        self.called
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// How a firing of `Work` ends after its launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// The program cancels it.
    Cancel,
    /// Its real-time limit of 30 s passes on a source moved by hand.
    RealTime,
    /// Its deadline 5 s after its launch passes on a clock that stands still.
    Deadline,
}

const ENDINGS: [Ending; 3] = [Ending::Cancel, Ending::RealTime, Ending::Deadline];

impl Ending {
    fn kind(self) -> FailureKind {
        match self {
            Ending::Cancel => FailureKind::Cancelled,
            Ending::RealTime => FailureKind::TimedOut,
            Ending::Deadline => FailureKind::DeadlinePassed,
        }
    }
}

struct Shop {
    net: Net,
    work: TransitionId,
    store: TransitionId,
    sign: TransitionId,
    jobs: PlaceRef<u32>,
    tools: PlaceRef<u32>,
    done: PlaceRef<u32>,
    places: Vec<PlaceRef<u32>>,
    /// The source of real time a real clock goes by, moved by hand.
    hand: ManualTime,
}

/// `Work` takes the job in `Jobs`, reads the tool in `Tools` and asks for
/// its firing, its transition function `function`, on a thread; `Store`,
/// inline, takes the tool; `Sign`, inline, waits for its launch and takes
/// the form in `Forms`. As `ending` ends it, `Work` has a real-time limit
/// of 30 s on a real clock whose source is moved by hand, or a deadline 5 s
/// after its launch on a clock that stands still; `declare` declares it
/// further.
fn shop(
    function: &Function,
    ending: Ending,
    declare: impl FnOnce(&mut TransitionBuilder<'_>),
) -> Shop {
    let hand = ManualTime::new(nine());
    let mut b = NetBuilder::new();
    b.clock(match ending {
        Ending::Deadline => Clock::simulated(nine()),
        Ending::Cancel | Ending::RealTime => Clock::real().source(hand.clone()),
    });
    let jobs = b.place::<u32>("Jobs");
    let tools = b.place::<u32>("Tools");
    let done = b.place::<u32>("Done");
    let stored = b.place::<u32>("Stored");
    let forms = b.place::<u32>("Forms");
    let signed = b.place::<u32>("Signed");
    b.seed(jobs, [1]);
    b.seed(tools, [7]);
    b.seed(forms, [3]);
    let noted = function.clone();
    let mut work = b.transition(
        "Work",
        (
            TakeArc::new(jobs).named("job"),
            ReadArc::new(tools).named("tool"),
            AskFiring,
        ),
        (done.named("done").passing_on("job"),),
        move |job: Lent<u32>, _: &u32, firing: FiringInfo| {
            noted
                .called
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(firing.id());
            noted.gate.pass();
            (job.pass_on(),)
        },
    );
    work.real_time_limit(secs(30));
    if ending == Ending::Deadline {
        work.net_time_deadline(Timing::after(secs(5)));
    }
    declare(&mut work);
    let work = work.id();
    let store = b
        .transition(
            "Store",
            (TakeArc::new(tools).named("tool"),),
            (stored.named("stored").passing_on("tool"),),
            |tool: Lent<u32>| (tool.pass_on(),),
        )
        .inline()
        .id();
    let sign = b
        .transition(
            "Sign",
            (TakeArc::new(forms).named("form"),),
            (signed.named("signed").passing_on("form"),),
            |form: Lent<u32>| (form.pass_on(),),
        )
        .inline()
        .waits_for_launch()
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    Shop {
        net,
        work,
        store,
        sign,
        jobs,
        tools,
        done,
        places: vec![jobs, tools, done, stored, forms, signed],
        hand,
    }
}

impl Shop {
    /// What ends a firing of `Work` but for the net's look: nothing for a
    /// cancel, which is the look; else its limit or its deadline passed.
    fn pass_time(&mut self, ending: Ending) {
        match ending {
            Ending::Cancel => {}
            Ending::RealTime => self.hand.move_on(secs(31)),
            Ending::Deadline => {
                self.net.advance_by(secs(5)).expect("to the deadline");
            }
        }
    }

    /// Ends the firings in flight as `ending` does, and hands back those
    /// ended.
    fn end(&mut self, ending: Ending) -> Vec<Firing> {
        self.pass_time(ending);
        match ending {
            Ending::Cancel => self.net.cancel_in_flight(),
            Ending::RealTime | Ending::Deadline => self.net.catch_up().unwrap(),
        }
    }

    /// Each place's tokens, in declaration order.
    fn marking(&self) -> Vec<Vec<u32>> {
        self.places
            .iter()
            .map(|place| {
                self.net
                    .tokens(place.id())
                    .map(|(_, token)| *token.downcast_ref::<u32>().unwrap())
                    .collect()
            })
            .collect()
    }
}

/// The failure of `firing`, which has ended.
fn failure(firing: &Firing) -> petritype::FiringFailed {
    firing
        .outcome()
        .and_then(Outcome::failure)
        .cloned()
        .expect("failed")
}

/// `refused`, a launch refused while a function abandoned runs, by its
/// words.
fn still_running(refused: Result<impl std::fmt::Debug, NetError>) -> FunctionStillRunning {
    match refused {
        Err(NetError::FunctionStillRunning(refused)) => refused,
        other => panic!("not refused for a function still running: {other:?}"),
    }
}

/// The firing of `Work`, `firing`, failed as `ending` ends it, its function
/// never called and abandoned: its job back in its place, and the job and
/// the tool it read kept in use until the function is found returned.
fn ended_and_abandoned(shop: &mut Shop, firing: &Firing, ending: Ending, function: &Function) {
    assert_eq!(failure(firing).kind, ending.kind());
    let failed: Vec<(FiringId, FailureKind, bool)> = shop
        .net
        .drain_events()
        .filter_map(|event| match event {
            Event::Failed {
                firing,
                kind,
                abandoned,
                ..
            } => Some((firing, kind, abandoned)),
            _ => None,
        })
        .collect();
    assert_eq!(failed, [(firing.id(), ending.kind(), true)]);
    assert_eq!(function.called(), [], "the function was never called");
    let abandoned: Vec<(FiringId, TransitionId)> = shop
        .net
        .abandoned()
        .iter()
        .map(|each| (each.firing, each.transition))
        .collect();
    assert_eq!(abandoned, [(firing.id(), shop.work)]);
    assert_eq!(shop.net.count(shop.jobs.id()), 1, "the job is back");
    let status = shop.net.transition_status(shop.work).unwrap();
    assert_eq!(status.enabling_degree, 0);
    assert!(status.waiting_for_free_token, "the job is in use");
    let status = shop.net.transition_status(shop.store).unwrap();
    assert_eq!(status.enabling_degree, 0);
    assert!(status.waiting_for_free_token, "the tool is in use");
}

/// A launch is refused while the thread holds the function, saying why
/// `ending` abandoned it; once lot `lot` opens, the thread lets go of it
/// uncalled, the net's wake on its return is called, and the next fire
/// tells its return and launches, its transition function running and
/// landing.
fn refused_until_its_thread_lets_go(
    shop: &mut Shop,
    (lot, ending): (usize, Ending),
    returns: &Returns,
    function: &Function,
    first: &Firing,
) {
    let refused = still_running(shop.net.fire(shop.work));
    assert_eq!(refused.firing, first.id());
    let why = match ending {
        Ending::Cancel => "was cancelled",
        Ending::RealTime => "ran out of time",
        Ending::Deadline => "passed its deadline",
    };
    assert_eq!(
        refused.to_string(),
        format!(
            "the function of firing {} of transition \"Work\" \
             has not returned, and neither its net, the nets around it nor the nets inside them launch anything until it returns: it was abandoned when its firing {why}",
            first.id()
        )
    );
    open(lot);
    returns.next();
    let again = shop.net.fire(shop.work).unwrap().expect("launched again");
    assert_ne!(again.id(), first.id());
    let told: Vec<Event> = shop
        .net
        .drain_events()
        .filter(|event| matches!(event, Event::FunctionReturned { .. }))
        .collect();
    assert_eq!(
        told,
        [Event::FunctionReturned {
            firing: first.id(),
            transition: shop.work,
            net: shop.net.id(),
            error: None,
        }]
    );
    let waited = patiently("the second firing", &mut shop.net, move |net| {
        net.wait(&[again]).unwrap()
    });
    assert!(waited[0].landed());
    assert_eq!(
        function.called().len(),
        1,
        "the first firing's function never ran"
    );
    assert_ne!(function.called()[0], first.id());
    assert_eq!(shop.net.count(shop.done.id()), 1);
}

// ----- each way of ending -----------------------------------------------------

#[test]
fn a_cancel_before_the_thread_called_the_function_abandons_it() {
    const LOT: usize = 0;
    let function = Function::new(&Gate::opened());
    let mut shop = shop(&function, Ending::Cancel, |_| {});
    shop.net.set_thread_starter(held::<LOT>);
    let returns = Returns::of(&mut shop.net);
    let firing = shop.net.fire(shop.work).unwrap().expect("named");
    assert_eq!(kept_back(LOT), 1, "its thread is held back");
    assert_eq!(shop.net.cancel_in_flight(), std::slice::from_ref(&firing));
    ended_and_abandoned(&mut shop, &firing, Ending::Cancel, &function);
    refused_until_its_thread_lets_go(
        &mut shop,
        (LOT, Ending::Cancel),
        &returns,
        &function,
        &firing,
    );
}

#[test]
fn the_real_time_limit_passed_before_the_thread_called_the_function() {
    const LOT: usize = 1;
    let function = Function::new(&Gate::opened());
    let mut shop = shop(&function, Ending::RealTime, |_| {});
    shop.net.set_thread_starter(held::<LOT>);
    let returns = Returns::of(&mut shop.net);
    let firing = shop.net.fire(shop.work).unwrap().expect("named");
    assert_eq!(shop.end(Ending::RealTime), std::slice::from_ref(&firing));
    let failed = failure(&firing);
    let cause = failed.error.downcast_ref::<TimedOut>().expect("timed out");
    assert!(cause.abandoned && cause.begun);
    assert_eq!(
        cause.to_string(),
        format!(
            "firing {} of transition \"Work\" ran out of its real_time_limit of 30 s: its \
             function, abandoned, has not returned, and no net launches beside it until it returns",
            firing.id()
        )
    );
    ended_and_abandoned(&mut shop, &firing, Ending::RealTime, &function);
    refused_until_its_thread_lets_go(
        &mut shop,
        (LOT, Ending::RealTime),
        &returns,
        &function,
        &firing,
    );
}

#[test]
fn the_deadline_passed_before_the_thread_called_the_function() {
    const LOT: usize = 2;
    let function = Function::new(&Gate::opened());
    let mut shop = shop(&function, Ending::Deadline, |_| {});
    shop.net.set_thread_starter(held::<LOT>);
    let returns = Returns::of(&mut shop.net);
    let firing = shop.net.fire(shop.work).unwrap().expect("named");
    assert_eq!(shop.end(Ending::Deadline), std::slice::from_ref(&firing));
    let failed = failure(&firing);
    let cause = failed
        .error
        .downcast_ref::<DeadlinePassed>()
        .expect("past its deadline");
    assert!(cause.abandoned && cause.begun);
    assert_eq!(
        cause.to_string(),
        format!(
            "firing {} of transition \"Work\" had not landed by its net-time deadline, \
             2027-01-15T09:00:05.000Z: its function, abandoned, has not returned, and no net \
             launches beside it until it returns",
            firing.id()
        )
    );
    ended_and_abandoned(&mut shop, &firing, Ending::Deadline, &function);
    refused_until_its_thread_lets_go(
        &mut shop,
        (LOT, Ending::Deadline),
        &returns,
        &function,
        &firing,
    );
}

/// Its thread reaches the function once the limit, or the deadline, has
/// passed, before the net has looked: the function could only be late, so
/// the thread lets go of it uncalled. The net, finding the firing out of
/// time, abandons it all the same, as an observer of the failure reads,
/// already returned: its return is told, and the next fire launches.
#[test]
fn a_function_whose_thread_reaches_it_once_its_firing_is_out_of_time_is_abandoned_uncalled() {
    for (lot, ending) in [(3, Ending::RealTime), (4, Ending::Deadline)] {
        let function = Function::new(&Gate::opened());
        let mut shop = shop(&function, ending, |_| {});
        match lot {
            3 => shop.net.set_thread_starter(held::<3>),
            _ => shop.net.set_thread_starter(held::<4>),
        }
        let listed = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&listed);
        shop.net.observe(move |event, _, net| {
            if matches!(event, Event::Failed { .. }) {
                seen.lock()
                    .unwrap()
                    .extend(net.abandoned().iter().map(|each| each.firing));
            }
        });
        let firing = shop.net.fire(shop.work).unwrap().expect("named");
        shop.pass_time(ending);
        let_one_through(lot);
        assert_eq!(function.called(), [], "the function was never called");
        let ended = shop.net.catch_up().unwrap();
        assert_eq!(ended, std::slice::from_ref(&firing), "{ending:?}");
        let failed = failure(&firing);
        assert_eq!(failed.kind, ending.kind());
        let (abandoned, begun) = match ending {
            Ending::RealTime => {
                let cause = failed.error.downcast_ref::<TimedOut>().unwrap();
                (cause.abandoned, cause.begun)
            }
            _ => {
                let cause = failed.error.downcast_ref::<DeadlinePassed>().unwrap();
                (cause.abandoned, cause.begun)
            }
        };
        assert!(abandoned && begun, "{ending:?}");
        assert_eq!(
            *listed.lock().unwrap(),
            [firing.id()],
            "listed as it failed"
        );
        open(lot);
        let again = shop.net.fire(shop.work).unwrap().expect("launched again");
        let told: Vec<Event> = shop
            .net
            .drain_events()
            .filter(|event| {
                matches!(
                    event,
                    Event::Failed { .. } | Event::FunctionReturned { .. } | Event::Launched { .. }
                )
            })
            .collect();
        assert!(
            matches!(
                &told[..],
                [
                    Event::Launched { firing: one, .. },
                    Event::Failed { firing: failed, abandoned: true, .. },
                    Event::FunctionReturned { firing: returned, .. },
                    Event::Launched { firing: two, .. },
                ] if *one == firing.id() && *failed == firing.id() && *returned == firing.id()
                    && *two == again.id()
            ),
            "{told:?}"
        );
        let waited = patiently("the second firing", &mut shop.net, move |net| {
            net.wait(&[again]).unwrap()
        });
        assert!(waited[0].landed());
        assert_eq!(
            function.called().len(),
            1,
            "only the second firing's function ran"
        );
    }
}

// ----- called or not, the same record -------------------------------------------

/// What the net tells and refuses from `Sign`'s reservation until a
/// function abandoned returns, or its thread lets go of it, and after the
/// net's wake on that return, until `Sign` and `Work` have landed again.
#[derive(Debug, PartialEq)]
struct Told {
    until: Vec<Event>,
    abandoned: Vec<(FiringId, TransitionId, FailureKind, SystemTime)>,
    summary: InFlightSummary,
    threads: BTreeMap<NonZeroU32, u64>,
    tool_held_by: Vec<(FiringId, TransitionId, bool, bool)>,
    degrees: Vec<(u32, bool)>,
    refused: Vec<String>,
    after: Vec<Event>,
    marking: Vec<Vec<u32>>,
}

/// `events` with each `FunctionReturned` of the net `from` told as of the
/// net `to`: for comparing what two nets told.
fn as_of(events: Vec<Event>, from: NetId, to: NetId) -> Vec<Event> {
    events
        .into_iter()
        .map(|event| match event {
            Event::FunctionReturned {
                firing,
                transition,
                net,
                error,
            } if net == from => Event::FunctionReturned {
                firing,
                transition,
                net: to,
                error,
            },
            other => other,
        })
        .collect()
}

/// `Sign` reserved, then a firing of `Work` launched, its function called
/// and held at its gate, or, without `called`, its thread held back in lot
/// `lot`; the firing ended as `ending` ends it. What the net told, the
/// transition function, the first firing's id and the net's id.
fn ended_called_or_not(
    ending: Ending,
    called: bool,
    lot: usize,
) -> (Told, Function, FiringId, NetId) {
    let gate = if called { Gate::new() } else { Gate::opened() };
    let function = Function::new(&gate);
    let mut shop = shop(&function, ending, |_| {});
    if !called {
        match lot {
            5 => shop.net.set_thread_starter(held::<5>),
            6 => shop.net.set_thread_starter(held::<6>),
            _ => shop.net.set_thread_starter(held::<7>),
        }
    }
    let returns = Returns::of(&mut shop.net);
    let signing = shop.net.fire(shop.sign).unwrap().expect("named");
    assert!(signing.is_reserved());
    let first = shop.net.fire(shop.work).unwrap().expect("named");
    if called {
        gate.arrivals(1);
    }
    let ended = shop.end(ending);
    assert!(ended.contains(&first), "{ending:?}");
    let until = shop.net.drain_events().collect();
    let (tool, _) = shop.net.tokens(shop.tools.id()).next().unwrap();
    let mut told = Told {
        until,
        abandoned: shop
            .net
            .abandoned()
            .iter()
            .map(|each| (each.firing, each.transition, each.kind, each.launched_at))
            .collect(),
        summary: shop.net.in_flight_summary(),
        threads: shop.net.threads_in_use(),
        tool_held_by: shop
            .net
            .token_held_by(shop.tools.id(), tool)
            .iter()
            .map(|holder| {
                (
                    holder.firing,
                    holder.transition,
                    holder.reserved,
                    holder.between_tries,
                )
            })
            .collect(),
        degrees: [shop.work, shop.store, shop.sign]
            .iter()
            .map(|&each| {
                let status = shop.net.transition_status(each).unwrap();
                (status.enabling_degree, status.waiting_for_free_token)
            })
            .collect(),
        refused: vec![
            still_running(shop.net.fire(shop.work)).to_string(),
            still_running(shop.net.fire(shop.store)).to_string(),
            still_running(shop.net.step()).to_string(),
            match shop.net.launch(shop.sign, Value::None) {
                Err(error) => error.to_string(),
                Ok(launched) => panic!("launched {launched:?}"),
            },
        ],
        after: Vec::new(),
        marking: Vec::new(),
    };
    if called {
        gate.open();
    } else {
        open(lot);
    }
    returns.next();
    assert_eq!(shop.net.catch_up().unwrap(), [], "nothing more ended");
    // A net-wide cancel ended the reservation too.
    if ending == Ending::Cancel {
        let again = shop.net.fire(shop.sign).unwrap().expect("named");
        assert!(again.is_reserved());
    }
    let sign = shop.net.launch(shop.sign, Value::None).expect("launches");
    let again = shop.net.fire(shop.work).unwrap().expect("launches");
    let waited = patiently("the second firing", &mut shop.net, move |net| {
        net.wait(&[sign, again]).unwrap()
    });
    assert!(waited.iter().all(petritype::Waited::landed));
    told.after = shop.net.drain_events().collect();
    told.marking = shop.marking();
    (told, function, first.id(), shop.net.id())
}

/// The same events, failure and refusals, the same function listed
/// abandoned, the same tokens in use and threads counted, whether or not
/// the thread had called the function as the firing ended; and the same
/// once the net's wake has heard it return, or its thread let go of it.
/// Where it had not, it never ran.
#[test]
fn a_firing_ended_before_its_thread_called_the_function_is_told_as_one_ended_after() {
    for (lot, ending) in [5, 6, 7].into_iter().zip(ENDINGS) {
        let (not_called, never, first, not_called_net) = ended_called_or_not(ending, false, lot);
        let (was_called, ran, first_again, called_net) = ended_called_or_not(ending, true, lot);
        assert_eq!(first, first_again);
        assert_eq!(
            never.called().len(),
            1,
            "{ending:?}: the first firing's function never ran"
        );
        assert_ne!(never.called()[0], first);
        assert_eq!(ran.called().len(), 2);
        assert_eq!(ran.called()[0], first);
        let not_called = Told {
            until: as_of(not_called.until, not_called_net, called_net),
            after: as_of(not_called.after, not_called_net, called_net),
            ..not_called
        };
        assert_eq!(not_called, was_called, "{ending:?}");
        assert!(
            not_called.until.iter().any(|event| matches!(
                event,
                Event::Failed { firing, kind, abandoned: true, .. }
                    if *firing == first && *kind == ending.kind()
            )),
            "{ending:?}"
        );
        assert_eq!(not_called.abandoned.len(), 1);
        assert_eq!(not_called.summary.abandoned, 1);
        assert_eq!(
            not_called.threads,
            BTreeMap::from([(NonZeroU32::MIN, 1)]),
            "{ending:?}: its call counts until its return is told"
        );
        assert_eq!(
            not_called
                .tool_held_by
                .iter()
                .map(|each| each.0)
                .collect::<Vec<_>>(),
            [first],
            "the tool is kept"
        );
        assert!(
            matches!(
                not_called.after.first(),
                Some(Event::FunctionReturned { firing, .. }) if *firing == first
            ),
            "{ending:?}: the return is told first, at the next call: {:?}",
            not_called.after
        );
    }
}

// ----- tries ------------------------------------------------------------------

/// A firing of `Work` with two tries, the next at once, whose first try
/// runs out of time, its function called and held at its gate, or, without
/// `called`, its thread held back in lot 8. What the net tells and refuses
/// until the function returns, or its thread lets go of it; what it tells
/// after, until the firing has landed; the transition function, the
/// firing's id and the net's id.
fn a_try_out_of_time(called: bool) -> (Vec<String>, Vec<Event>, Function, FiringId, NetId) {
    const LOT: usize = 8;
    let gate = if called { Gate::new() } else { Gate::opened() };
    let function = Function::new(&gate);
    let mut shop = shop(&function, Ending::RealTime, |work| {
        work.tries(2)
            .wait_between_tries(Timing::after(Duration::ZERO));
    });
    if !called {
        shop.net.set_thread_starter(held::<LOT>);
    }
    let returns = Returns::of(&mut shop.net);
    let firing = shop.net.fire(shop.work).unwrap().expect("named");
    let id = firing.id();
    if called {
        gate.arrivals(1);
    }
    shop.hand.move_on(secs(31));
    assert_eq!(shop.net.catch_up().unwrap(), [], "between tries");
    let between = shop.net.firings_between_tries();
    assert_eq!(between.len(), 1);
    assert_eq!(between[0].firing, id);
    assert_eq!(between[0].next_try_at, nine() + secs(31), "due, and held");
    let mut until: Vec<String> = shop
        .net
        .drain_events()
        .map(|event| format!("{event:?}"))
        .collect();
    until.push(still_running(shop.net.fire(shop.store)).to_string());
    until.push(still_running(shop.net.wait(std::slice::from_ref(&firing))).to_string());
    if called {
        gate.open();
    } else {
        open(LOT);
    }
    returns.next();
    let waited = patiently("the second try", &mut shop.net, move |net| {
        net.wait(&[firing]).unwrap()
    });
    assert!(waited[0].landed());
    let after = shop.net.drain_events().collect();
    (until, after, function, id, shop.net.id())
}

/// The try fails and its function is abandoned, so the next try, due at
/// once, waits, and a wait for the firing is refused, until the thread lets
/// go of it, as for a function its thread had called. The next try is the
/// first whose function runs.
#[test]
fn a_try_out_of_time_before_its_thread_called_the_function_waits_for_its_thread_to_let_go() {
    let (until, after, function, firing, net) = a_try_out_of_time(false);
    assert_eq!(
        function.called(),
        [firing],
        "only the second try's function ran"
    );
    let (until_called, after_called, ran, _, called_net) = a_try_out_of_time(true);
    assert_eq!(ran.called(), [firing, firing]);
    let after = as_of(after, net, called_net);
    assert_eq!((&until, &after), (&until_called, &after_called));
    assert!(
        until.iter().any(|event| event.starts_with("TryFailed")
            && event.contains("kind: TimedOut")
            && event.contains("abandoned: true")),
        "{until:?}"
    );
    let names: Vec<&str> = after
        .iter()
        .map(|event| match event {
            Event::FunctionReturned { .. } => "FunctionReturned",
            Event::TryLaunched { .. } => "TryLaunched",
            Event::Landed { .. } => "Landed",
            _ => "other",
        })
        .collect();
    assert_eq!(names, ["FunctionReturned", "TryLaunched", "Landed"]);
}

// ----- runs -------------------------------------------------------------------

/// The firing a sequential run launched runs out of time before its thread
/// calls the function, and its transition is switched off when it fails:
/// the run waits for the function's return, as for any abandoned function,
/// and ends once the thread has let go of it, having told the return.
#[test]
fn a_run_waits_for_the_thread_to_let_go_of_a_function_switched_off_when_it_failed() {
    const LOT: usize = 9;
    let function = Function::new(&Gate::opened());
    let mut shop = shop(&function, Ending::RealTime, |work| {
        work.switched_off_when_failed(true);
    });
    shop.net.set_thread_starter(held::<LOT>);
    let (tell, heard) = mpsc::channel();
    shop.net.observe(move |event, _, _| match event {
        // A helper that has stopped listening has gone.
        Event::Launched { .. } => drop(tell.send("launched")),
        Event::Failed { .. } => drop(tell.send("failed")),
        _ => {}
    });
    let work = shop.work;
    let hand = shop.hand.clone();
    let helper = thread::spawn(move || {
        assert_eq!(heard.recv_timeout(PATIENCE), Ok("launched"));
        hand.move_on(secs(31));
        assert_eq!(heard.recv_timeout(PATIENCE), Ok("failed"));
        // The run, told of the failure, waits for the return.
        open(LOT);
    });
    let summary = patiently("the run", &mut shop.net, |net| {
        drivers::run(net, Mode::Sequential, petritype::drivers::Limits::default())
    })
    .expect("a failure that switches its transition off ends no run");
    helper.join().unwrap();
    assert_eq!(summary.counts.failed, 1);
    assert_eq!(function.called(), [], "never called");
    let told: Vec<&str> = shop
        .net
        .drain_events()
        .filter_map(|event| match event {
            Event::Failed { .. } => Some("Failed"),
            Event::Switched { .. } => Some("Switched"),
            Event::FunctionReturned { .. } => Some("FunctionReturned"),
            _ => None,
        })
        .collect();
    assert_eq!(told, ["Failed", "Switched", "FunctionReturned"]);
    assert!(!shop.net.is_switched_on(work));
    assert!(shop.net.abandoned().is_empty());
}

/// A run's `each_round` cancels the firing it launched before its thread
/// called the function, in either mode: the function is abandoned, the
/// cancel ends no run, and the run's next launch meets the function still
/// running, which ends it. Once the thread has let go, the net launches
/// again.
#[test]
fn a_cancel_in_a_run_before_the_thread_called_the_function_abandons_it() {
    for (lot, mode) in [10, 11].into_iter().zip(MODES) {
        let function = Function::new(&Gate::opened());
        let mut shop = shop(&function, Ending::Cancel, |_| {});
        match lot {
            10 => shop.net.set_thread_starter(held::<10>),
            _ => shop.net.set_thread_starter(held::<11>),
        }
        let returns = Returns::of(&mut shop.net);
        let work = shop.work;
        let signal = RunSignal::new();
        let stop = signal.clone();
        let mut round = 0;
        let ran = patiently("the run", &mut shop.net, move |net| {
            drivers::run_indefinitely(net, mode, None, &signal, move |net| {
                round += 1;
                match round {
                    1 => {
                        net.fire(work).unwrap().expect("named");
                    }
                    2 => {
                        let cancelled = net.cancel_in_flight();
                        assert!(
                            cancelled.iter().any(|each| each.transition() == work),
                            "{mode:?}"
                        );
                    }
                    _ => stop.stop(),
                }
            })
        });
        let error = ran.expect_err("the function still runs");
        assert!(
            matches!(
                error,
                petritype::drivers::DriverError::FunctionStillRunning { .. }
            ),
            "{mode:?}: {error}"
        );
        let failed: Vec<(FailureKind, bool)> = shop
            .net
            .drain_events()
            .filter_map(|event| match event {
                Event::Failed {
                    transition,
                    kind,
                    abandoned,
                    ..
                } if transition == work => Some((kind, abandoned)),
                _ => None,
            })
            .collect();
        assert_eq!(failed, [(FailureKind::Cancelled, true)], "{mode:?}");
        assert_eq!(function.called(), [], "{mode:?}");
        assert_eq!(shop.net.abandoned().len(), 1);
        open(lot);
        returns.next();
        let again = shop.net.fire(shop.work).unwrap().expect("launches");
        let waited = patiently("the second firing", &mut shop.net, move |net| {
            net.wait(&[again]).unwrap()
        });
        assert!(waited[0].landed());
        assert_eq!(function.called().len(), 1, "{mode:?}: only the second ran");
    }
}

// ----- unheld ---------------------------------------------------------------------

/// No thread held back: a cancel races each function's start. Each firing
/// is abandoned the same way, whether its function was called or not, and
/// once the net's wake has heard it return, or its thread let go of it, the
/// net launches again.
#[test]
fn a_cancel_abandons_a_function_on_a_thread_whether_or_not_its_thread_had_called_it() {
    let gate: Arc<Mutex<Gate>> = Arc::new(Mutex::new(Gate::new()));
    let called = Arc::new(Mutex::new(Vec::new()));
    let (calls, at) = (Arc::clone(&called), Arc::clone(&gate));
    let mut b = NetBuilder::new();
    let jobs = b.place::<u32>("Jobs");
    let done = b.place::<u32>("Done");
    b.seed(jobs, [1]);
    let work = b
        .transition(
            "Work",
            (TakeArc::new(jobs).named("job"), AskFiring),
            (done.named("done").passing_on("job"),),
            move |job: Lent<u32>, firing: FiringInfo| {
                calls.lock().unwrap().push(firing.id());
                let gate = at.lock().unwrap().clone();
                gate.pass();
                (job.pass_on(),)
            },
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let returns = Returns::of(&mut net);
    let mut fired = Vec::new();
    for turn in 0..200_u64 {
        let firing = net.fire(work).unwrap().expect("named");
        fired.push(firing.id());
        if turn % 3 > 0 {
            // Only so that the race goes either way.
            thread::sleep(Duration::from_micros(200 * (turn % 3)));
        }
        assert_eq!(net.cancel_in_flight(), std::slice::from_ref(&firing));
        let failed: Vec<(FailureKind, bool)> = net
            .drain_events()
            .filter_map(|event| match event {
                Event::Failed {
                    kind, abandoned, ..
                } => Some((kind, abandoned)),
                _ => None,
            })
            .collect();
        assert_eq!(failed, [(FailureKind::Cancelled, true)], "turn {turn}");
        assert_eq!(
            net.abandoned()
                .iter()
                .map(|each| each.firing)
                .collect::<Vec<_>>(),
            [firing.id()]
        );
        gate.lock().unwrap().open();
        returns.next();
        net.catch_up().unwrap();
        assert!(net.abandoned().is_empty());
        *gate.lock().unwrap() = Gate::new();
        assert_eq!(net.count(jobs.id()), 1);
    }
    let called = called.lock().unwrap().clone();
    assert!(called.iter().all(|each| fired.contains(each)));
}
