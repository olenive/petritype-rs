//! A try due that the system refuses a thread while no call on a thread
//! counts in the tree, or, its function async, that no executor takes, ends
//! the call that would launch it (`firing.md` 27, 15, 14): each is refused with the error, which says that the firing stays
//! between tries, as it does, its try due, and the next call that lands
//! with a thread or an executor to be had launches it. The call launched nothing and said
//! nothing. A launch of a firing reserved says that it stays reserved. The
//! drivers' own tests hold the runs that get no thread, whose threads are
//! the run's.
//!
//! The clock stands still and is advanced to the try. No test sleeps or
//! polls.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use petritype::control::Value;
use petritype::drivers::{self, DriverError, Limits, Mode};
use petritype::{
    Clock, Firing, Launch, Lent, Loan, Net, NetBuilder, NetError, PathStep, Stepping, TakeArc,
    Timing, TransitionId, Waited,
};

use crate::support;
use support::executors::Pool;
use support::gate::Returns;

/// 2026-12-12T09:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_797_066_000)
}

const WAIT: Duration = Duration::from_secs(10);

fn a_thread(work: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    std::thread::spawn(work);
    Ok(())
}

/// What starts no thread: the system refusing every one.
fn no_thread(_: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    Err(std::io::Error::other("no threads here"))
}

/// What the next try of `Work` cannot have.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Lack {
    /// A thread, `Work`'s function being on one.
    Thread,
    /// An executor, `Work`'s function being async: the tree has none.
    Executor,
}

const LACKS: [Lack; 2] = [Lack::Thread, Lack::Executor];

impl Lack {
    /// The refusal after the name of the transition and where it is, `so`
    /// what became of its firing.
    fn said(self, so: &str) -> String {
        match self {
            Lack::Thread => format!(
                " did not launch: no thread could be had for its transition function (no threads \
                 here), so {so}; a transition function runs on a thread of its own unless its \
                 transition is declared inline"
            ),
            Lack::Executor => format!(
                " cannot launch: its function is async, and its tree has no spawner to hand its \
                 task to: give the outermost net one with Net::set_spawner, so {so}"
            ),
        }
    }
}

/// Where `Work` is: the net asked, the subnet of its place `Till`, or the
/// net of the one token of its passive place `Tills`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Where {
    Own,
    Subnet,
    Passive,
}

const WHERE: [Where; 3] = [Where::Own, Where::Subnet, Where::Passive];

/// `Jobs [1] -Work-> Worked`, `Work` on a thread, or async, its first try
/// declined and its second, `WAIT` later, done.
fn retried(lack: Lack) -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    let jobs = b.place::<u32>("Jobs");
    let worked = b.place::<u32>("Worked");
    b.seed(jobs, [1]);
    let tried = AtomicBool::new(false);
    let done = move || {
        if tried.swap(true, Ordering::SeqCst) {
            Ok(())
        } else {
            Err(std::io::Error::other("not yet"))
        }
    };
    let takes = (TakeArc::new(jobs).named("job"),);
    let gives = (worked.named("worked").passing_on("job"),);
    let mut work = match lack {
        Lack::Thread => b.transition("Work", takes, gives, move |job: Lent<u32>| {
            done().map(|()| (job.pass_on(),))
        }),
        Lack::Executor => b.transition_async("Work", takes, gives, move |job: Loan<u32>| {
            let done = done();
            async move { done.map(|()| (job.pass_on(),)) }
        }),
    };
    work.tries(2).wait_between_tries(Timing::after(WAIT));
    b
}

/// `act` on the net `at` names, inside `net`.
fn inside<R>(net: &mut Net, at: Where, act: impl FnOnce(&mut Net) -> R) -> R {
    match at {
        Where::Own => act(net),
        Where::Subnet => {
            let till = net.place_named("Till").expect("a subnet place");
            net.subnet_scope(till, act).expect("the subnet")
        }
        Where::Passive => {
            let tills = net.place_named("Tills").expect("a passive place");
            let (token, _) = net.tokens(tills).next().expect("a net there");
            net.nested_scope(tills, token, |nets| act(&mut *nets[0].1))
                .expect("its net")
        }
    }
}

/// Gives the net `at` names, inside `net`, threads, or `net`'s tree `pool`
/// as its executor, or takes them away.
fn provide(net: &mut Net, at: Where, lack: Lack, pool: Option<&Pool>) {
    match (lack, pool) {
        (Lack::Thread, Some(_)) => inside(net, at, |inner| inner.set_thread_starter(a_thread)),
        (Lack::Thread, None) => inside(net, at, |inner| inner.set_thread_starter(no_thread)),
        (Lack::Executor, Some(pool)) => net.set_spawner(pool.spawner()).unwrap(),
        (Lack::Executor, None) => net.clear_spawner().unwrap(),
    }
}

/// A net whose `Work`, where `at` says, has its second try due, beside
/// `Note`, inline, and `Hold`, whose firing is reserved; with the firings of
/// `Work` and `Hold`, and the executor its first try ran on. No thread, or
/// no executor, can be had from here on.
fn a_try_due(at: Where, lack: Lack) -> (Net, Firing, Firing, Pool) {
    let mut b = match at {
        Where::Own => retried(lack),
        Where::Subnet | Where::Passive => {
            let mut b = NetBuilder::new();
            b.exposed();
            if at == Where::Subnet {
                b.subnet_place("Till", retried(lack).build().unwrap());
            } else {
                let tills = b.place_nested::<Net>("Tills");
                b.seed(tills, [retried(lack).build().unwrap()]);
                b.stepping(tills, Stepping::Passive);
            }
            b
        }
    };
    b.clock(Clock::simulated(nine()));
    for (name, from) in [("Note", "Notes"), ("Hold", "Calls")] {
        let from = b.place::<u32>(from);
        b.seed(from, [1]);
        let mut made = b.transition(
            name,
            (TakeArc::new(from).named("token"),),
            (),
            |_: Lent<u32>| {},
        );
        made.inline();
        if name == "Hold" {
            made.waits_for_launch();
        }
    }
    let mut net = b.build().unwrap();
    let pool = Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();
    let returns = Returns::of(&mut net);
    let work = inside(&mut net, at, |inner| {
        let work = inner.transition_named("Work").unwrap();
        inner.fire(work).unwrap().expect("named")
    });
    returns.next();
    net.catch_up().unwrap();
    assert!(work.is_between_tries());
    let hold = net.transition_named("Hold").unwrap();
    let hold = net.fire(hold).unwrap().expect("named");
    assert!(hold.is_reserved());
    net.advance().unwrap();
    provide(&mut net, at, lack, None);
    (net, work, hold, pool)
}

/// The refusal of a call for want of a thread or an executor: which, the
/// transition, the way down to its net, and its words.
type Refused = (Lack, TransitionId, Vec<PathStep>, String);

/// A call on a net, handed the firing of `Work`: what it was refused with.
type Call = fn(&mut Net, &Firing) -> Option<Refused>;

fn refused<T>(called: Result<T, NetError>) -> Option<Refused> {
    match called {
        Ok(_) => None,
        Err(NetError::ThreadUnavailable(refused)) => {
            let words = refused.to_string();
            Some((Lack::Thread, refused.transition, refused.path, words))
        }
        Err(NetError::NoSpawner(refused)) => {
            let words = refused.to_string();
            Some((Lack::Executor, refused.transition, refused.path, words))
        }
        Err(other) => panic!("refused otherwise: {other}"),
    }
}

/// Every call that lands.
const CALLS: [(&str, Call); 10] = [
    ("a fire", |net, _| refused(net.fire(None))),
    ("a fire that waits", |net, _| {
        refused(net.fire_with(None, Launch::WAIT))
    }),
    ("a fire by name", |net, _| {
        let note = net.transition_named("Note").unwrap();
        refused(net.fire(note))
    }),
    ("a fire that tells an inner launch", |net, _| {
        refused(net.fire_choice_with(Launch::default(), |_, _| {}))
    }),
    ("a step", |net, _| refused(net.step())),
    ("a launch", |net, _| {
        let hold = net.transition_named("Hold").unwrap();
        refused(net.launch(hold, Value::None))
    }),
    ("a cancel", |net, _| {
        let hold = net.transition_named("Hold").unwrap();
        refused(net.cancel(hold))
    }),
    ("a wait", |net, work| {
        refused(net.wait(std::slice::from_ref(work)))
    }),
    ("a catch-up", |net, _| refused(net.catch_up())),
    ("a deep catch-up", |net, _| refused(net.catch_up_deep())),
];

#[test]
fn every_call_that_would_launch_a_try_due_that_gets_no_thread_is_refused() {
    for (at, lack) in WHERE
        .into_iter()
        .flat_map(|at| LACKS.map(|lack| (at, lack)))
    {
        for (name, call) in CALLS {
            let case = format!("{name}, {at:?}, {lack:?}");
            let (mut net, work, _, pool) = a_try_due(at, lack);
            let before = net.counts();
            let (lacked, transition, way, words) =
                call(&mut net, &work).unwrap_or_else(|| panic!("{case}: refused"));
            assert_eq!((lacked, transition), (lack, work.transition()), "{case}");
            let id = inside(&mut net, at, |inner| inner.id());
            let (path, within) = match at {
                Where::Own => (vec![], String::new()),
                Where::Subnet => {
                    let place = net.place_named("Till").unwrap();
                    let within = format!(" in net \"{id:?}\", the subnet of place \"Till\",");
                    (vec![PathStep::Subnet { place }], within)
                }
                Where::Passive => {
                    let place = net.place_named("Tills").unwrap();
                    let (token, _) = net.tokens(place).next().unwrap();
                    let within = format!(
                        " in net \"{id:?}\", which token {token} at place \"Tills\" carries,"
                    );
                    let step = PathStep::Token {
                        place,
                        token,
                        net: String::new(),
                    };
                    (vec![step], within)
                }
            };
            assert_eq!(way, path, "{case}");
            let stays = lack.said("its firing 1 stays between tries, its next try due");
            assert_eq!(
                words,
                format!("transition \"Work\"{within}{stays}"),
                "{case}"
            );

            assert!(work.is_between_tries(), "{case}: as it was");
            assert_eq!(net.counts(), before, "{case}: nothing launched or ended");
            assert_eq!(net.next_due(), Some(net.now()), "{case}: its try is due");

            provide(&mut net, at, lack, Some(&pool));
            let returns = Returns::of(&mut net);
            net.catch_up().unwrap();
            assert!(!work.is_between_tries(), "{case}: its try launched");
            returns.next();
            net.catch_up().unwrap();
            assert!(
                work.outcome().is_some_and(petritype::Outcome::landed),
                "{case}"
            );
        }
    }
}

/// So does a run, of an async function's try that no executor takes, in
/// either mode: it lands nothing and launches nothing more.
#[test]
fn a_run_ends_at_a_try_due_that_no_executor_takes() {
    for at in WHERE {
        for mode in [Mode::Sequential, Mode::Concurrent] {
            let case = format!("{at:?}, {mode:?}");
            let (mut net, work, _, _pool) = a_try_due(at, Lack::Executor);
            let ended = drivers::run(&mut net, mode, Limits::default());
            let Err(DriverError::NoSpawner { summary, error }) = ended else {
                panic!("{case}: {ended:?}");
            };
            assert_eq!(error.transition, work.transition(), "{case}");
            assert_eq!(error.path.is_empty(), at == Where::Own, "{case}");
            assert!(
                error
                    .to_string()
                    .ends_with(", so its firing 1 stays between tries, its next try due"),
                "{case}: {error}"
            );
            assert_eq!(summary.counts.launched, 0, "{case}");
            assert!(work.is_between_tries(), "{case}");
        }
    }
}

/// An inline try due earlier launches, and has landed as the call is
/// refused for the later one, which stays due.
#[test]
fn an_inline_try_launched_before_the_one_refused_has_landed() {
    let mut b = retried(Lack::Thread);
    b.clock(Clock::simulated(nine()));
    let bills = b.place::<u32>("Bills");
    let paid = b.place::<u32>("Paid");
    b.seed(bills, [7]);
    let tried = AtomicBool::new(false);
    let charge = b
        .transition(
            "Charge",
            (TakeArc::new(bills).named("bill"),),
            (paid.named("paid").passing_on("bill"),),
            move |bill: Lent<u32>| {
                if tried.swap(true, Ordering::SeqCst) {
                    Ok((bill.pass_on(),))
                } else {
                    Err(std::io::Error::other("declined"))
                }
            },
        )
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(WAIT))
        .id();
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    let charged = net.fire(charge).unwrap().expect("named");
    let work = net.transition_named("Work").unwrap();
    let worked = net.fire(work).unwrap().expect("named");
    returns.next();
    net.catch_up().unwrap();
    net.advance().unwrap();
    net.set_thread_starter(no_thread);

    let (_, transition, ..) = refused(net.catch_up()).expect("refused for Work");
    assert_eq!(transition, work);
    assert!(charged.outcome().is_some_and(petritype::Outcome::landed));
    assert_eq!(net.count(paid.id()), 1);
    assert!(worked.is_between_tries());
}

/// A wait for a firing reserved, or for none, answers at once, whatever
/// else is due.
#[test]
fn a_wait_with_nothing_to_wait_for_is_not_refused_for_a_try_due() {
    let (mut net, work, hold, _pool) = a_try_due(Where::Own, Lack::Thread);
    let answered = net.wait(std::slice::from_ref(&hold)).unwrap();
    assert!(matches!(&answered[..], [Waited::Reserved(_)]));
    assert!(net.wait(&[]).unwrap().is_empty());
    assert!(work.is_between_tries(), "its try waits, due");
}

/// A launch of a firing reserved that gets no thread, or no executor,
/// leaves it reserved, and says so, where the first said that nothing was
/// taken and no firing was recorded.
#[test]
fn a_launch_of_a_firing_reserved_that_gets_no_thread_says_it_stays_reserved() {
    for lack in LACKS {
        let mut b = NetBuilder::new();
        let jobs = b.place::<u32>("Jobs");
        b.seed(jobs, [1]);
        let takes = (TakeArc::new(jobs).named("job"),);
        let mut work = match lack {
            Lack::Thread => b.transition("Work", takes, (), |_: Lent<u32>| {}),
            Lack::Executor => b.transition_async("Work", takes, (), |_: Loan<u32>| async {}),
        };
        let work = work.waits_for_launch().id();
        let mut net = b.build().unwrap();
        net.set_thread_starter(no_thread);
        let reserved = net.fire(work).unwrap().expect("named");
        let (lacked, _, _, words) = refused(net.launch(work, Value::None)).expect("refused");
        assert_eq!(lacked, lack);
        assert_eq!(
            words,
            format!(
                "transition \"Work\"{}",
                lack.said("its firing 1 stays reserved")
            )
        );
        assert!(reserved.is_reserved());
    }
}
