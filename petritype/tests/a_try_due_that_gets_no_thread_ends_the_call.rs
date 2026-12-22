//! A try due that the system refuses a thread while no call on a thread
//! counts in the tree ends the call that would launch it (`firing.md` 27,
//! 15): each is refused with the error, which says that the firing stays
//! between tries, as it does, its try due, and the next call that lands
//! with a thread to be had launches it. The call launched nothing and said
//! nothing. A launch of a firing reserved says that it stays reserved. The
//! drivers' own tests hold the runs, whose threads are the run's.
//!
//! The clock stands still and is advanced to the try. No test sleeps or
//! polls.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use petritype::control::Value;
use petritype::{
    Clock, Firing, Launch, Lent, Net, NetBuilder, NetError, PathStep, Stepping, TakeArc,
    ThreadUnavailable, Timing, Waited,
};

mod support;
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

/// The refusal after the name of the transition and where it is, `so` what
/// became of its firing.
fn unavailable(so: &str) -> String {
    format!(
        " did not launch: no thread could be had for its transition function (no threads here), \
         so {so}; a transition function runs on a thread of its own unless its transition is \
         declared inline"
    )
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

/// `Jobs [1] -Work-> Worked`, `Work` on a thread, its first try declined
/// and its second, `WAIT` later, done.
fn retried() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    let jobs = b.place::<u32>("Jobs");
    let worked = b.place::<u32>("Worked");
    b.seed(jobs, [1]);
    let tried = AtomicBool::new(false);
    b.transition(
        "Work",
        (TakeArc::new(jobs).named("job"),),
        (worked.named("worked").passing_on("job"),),
        move |job: Lent<u32>| {
            if tried.swap(true, Ordering::SeqCst) {
                Ok((job.pass_on(),))
            } else {
                Err(std::io::Error::other("not yet"))
            }
        },
    )
    .tries(2)
    .wait_between_tries(Timing::after(WAIT));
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

/// Has `start` start the threads of the net `at` names, inside `net`.
fn starter(net: &mut Net, at: Where, start: fn(Box<dyn FnOnce() + Send>) -> std::io::Result<()>) {
    inside(net, at, |inner| inner.set_thread_starter(start));
}

/// A net whose `Work`, where `at` says, has its second try due, beside
/// `Note`, inline, and `Hold`, whose firing is reserved; with the firings of
/// `Work` and `Hold`. No thread can be had from here on.
fn a_try_due(at: Where) -> (Net, Firing, Firing) {
    let mut b = match at {
        Where::Own => retried(),
        Where::Subnet | Where::Passive => {
            let mut b = NetBuilder::new();
            b.exposed();
            if at == Where::Subnet {
                b.subnet_place("Till", retried().build().unwrap());
            } else {
                let tills = b.place_nested::<Net>("Tills");
                b.seed(tills, [retried().build().unwrap()]);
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
    starter(&mut net, at, no_thread);
    (net, work, hold)
}

/// A call on a net, handed the firing of `Work`: what it was refused with.
type Call = fn(&mut Net, &Firing) -> Option<ThreadUnavailable>;

fn refused<T>(called: Result<T, NetError>) -> Option<ThreadUnavailable> {
    match called {
        Ok(_) => None,
        Err(NetError::ThreadUnavailable(refused)) => Some(refused),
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
    for at in WHERE {
        for (name, call) in CALLS {
            let case = format!("{name}, {at:?}");
            let (mut net, work, _) = a_try_due(at);
            let before = net.counts();
            let error = call(&mut net, &work).unwrap_or_else(|| panic!("{case}: refused"));
            assert_eq!(error.transition, work.transition(), "{case}");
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
            assert_eq!(error.path, path, "{case}");
            let stays = unavailable("its firing 1 stays between tries, its next try due");
            assert_eq!(
                error.to_string(),
                format!("transition \"Work\"{within}{stays}"),
                "{case}"
            );

            assert!(work.is_between_tries(), "{case}: as it was");
            assert_eq!(net.counts(), before, "{case}: nothing launched or ended");
            assert_eq!(net.next_due(), Some(net.now()), "{case}: its try is due");

            starter(&mut net, at, a_thread);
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

/// An inline try due earlier launches, and has landed as the call is
/// refused for the later one, which stays due.
#[test]
fn an_inline_try_launched_before_the_one_refused_has_landed() {
    let mut b = retried();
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

    let error = refused(net.catch_up()).expect("refused for Work");
    assert_eq!(error.transition, work);
    assert!(charged.outcome().is_some_and(petritype::Outcome::landed));
    assert_eq!(net.count(paid.id()), 1);
    assert!(worked.is_between_tries());
}

/// A wait for a firing reserved, or for none, answers at once, whatever
/// else is due.
#[test]
fn a_wait_with_nothing_to_wait_for_is_not_refused_for_a_try_due() {
    let (mut net, work, hold) = a_try_due(Where::Own);
    let answered = net.wait(std::slice::from_ref(&hold)).unwrap();
    assert!(matches!(&answered[..], [Waited::Reserved(_)]));
    assert!(net.wait(&[]).unwrap().is_empty());
    assert!(work.is_between_tries(), "its try waits, due");
}

/// A launch of a firing reserved that gets no thread leaves it reserved,
/// and says so, where it said that nothing was taken and no firing was
/// recorded.
#[test]
fn a_launch_of_a_firing_reserved_that_gets_no_thread_says_it_stays_reserved() {
    let mut b = NetBuilder::new();
    let jobs = b.place::<u32>("Jobs");
    b.seed(jobs, [1]);
    let work = b
        .transition(
            "Work",
            (TakeArc::new(jobs).named("job"),),
            (),
            |_: Lent<u32>| {},
        )
        .waits_for_launch()
        .id();
    let mut net = b.build().unwrap();
    net.set_thread_starter(no_thread);
    let reserved = net.fire(work).unwrap().expect("named");
    let error = refused(net.launch(work, Value::None)).expect("refused");
    assert_eq!(
        error.to_string(),
        format!(
            "transition \"Work\"{}",
            unavailable("its firing 1 stays reserved")
        )
    );
    assert!(reserved.is_reserved());
}
