//! A call of a transition function on a thread counts against the thread
//! limit from the launch of its try until the net records how that
//! try ended: its result landed, its firing failed, or the try failed and
//! the firing waits for its next. A function the engine abandoned counts
//! until the net tells its return. So the count changes only at moments
//! the net tells, and every reading of it says the same: `threads_in_use`,
//! `is_waiting_for_thread`, and a launch refused for want of a thread. A
//! try due that waits for a thread launches in the deep catch-up or the
//! run's round whose landings gave it back.
//!
//! Every function a test needs held waits at a [`Gate`]; a return is heard
//! through `wake_on_return`, once the result is with the net; and a result
//! still on its way is held by an error whose words the net reads after the
//! function is marked returned. Nothing sleeps or polls.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::num::{NonZeroU32, NonZeroUsize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, Mode, RunSignal};
use petritype::{
    Clock, Event, Firing, Launch, Lent, ManualTime, Net, NetBuilder, NetError, Outcome, PassOn,
    PlaceRef, TakeArc, TransitionId,
};

use crate::support;
use support::gate::{Deadline, Gate, Returns};

/// A launch judged against a thread limit of `threads`, returning at launch.
fn limited(threads: usize) -> Launch {
    Launch {
        threads: NonZeroUsize::new(threads),
        wait: false,
    }
}

fn per_thread(n: u32) -> NonZeroU32 {
    NonZeroU32::new(n).expect("not zero")
}

/// Whether `firing` has landed.
fn landed(firing: &Firing) -> bool {
    firing.outcome().is_some_and(Outcome::landed)
}

/// Whether `firing` has failed.
fn failed(firing: &Firing) -> bool {
    firing.outcome().and_then(Outcome::failure).is_some()
}

/// One call at `per_thread` to a thread in use.
fn one_at(n: u32) -> BTreeMap<NonZeroU32, u64> {
    BTreeMap::from([(per_thread(n), 1)])
}

/// A transition `name` taking a `u32` from `from` into `to`, its function
/// passing `gate` first.
fn gated(
    b: &mut NetBuilder,
    name: &str,
    from: PlaceRef<u32>,
    to: PlaceRef<u32>,
    gate: &Gate,
) -> TransitionId {
    let gate = gate.clone();
    b.transition(
        name,
        (TakeArc::new(from).named("from"),),
        (to.named("to").passing_on("from"),),
        move |n: Lent<u32>| {
            gate.pass();
            (n.pass_on(),)
        },
    )
    .id()
}

/// A transition `name` taking a `u32` from `from` into `to` at once.
fn quick(b: &mut NetBuilder, name: &str, from: PlaceRef<u32>, to: PlaceRef<u32>) -> TransitionId {
    b.transition(
        name,
        (TakeArc::new(from).named("from"),),
        (to.named("to").passing_on("from"),),
        |n: Lent<u32>| (n.pass_on(),),
    )
    .id()
}

/// `Work`, held at a gate, and `Other`, which runs at once, each on a
/// thread and each with one token of its own.
struct Desk {
    net: Net,
    work: TransitionId,
    other: TransitionId,
    other_in: PlaceRef<u32>,
    gate: Gate,
}

fn desk() -> Desk {
    let gate = Gate::new();
    let mut b = NetBuilder::new();
    let work_in = b.place::<u32>("WorkIn");
    let other_in = b.place::<u32>("OtherIn");
    let out = b.place::<u32>("Out");
    b.seed(work_in, [1]);
    b.seed(other_in, [2]);
    let work = gated(&mut b, "Work", work_in, out, &gate);
    let other = quick(&mut b, "Other", other_in, out);
    let mut net = b.build().unwrap();
    net.record_events(true);
    Desk {
        net,
        work,
        other,
        other_in,
        gate,
    }
}

/// The launches and the ends the net told since it was last asked, in
/// order, as `(what, transition)`.
fn told(net: &mut Net) -> Vec<(&'static str, TransitionId)> {
    net.drain_events()
        .filter_map(|event| match event {
            Event::Launched { transition, .. } => Some(("launched", transition)),
            Event::Landed { transition, .. } => Some(("landed", transition)),
            Event::Failed { transition, .. } => Some(("failed", transition)),
            Event::TryFailed { transition, .. } => Some(("try_failed", transition)),
            Event::FunctionReturned { transition, .. } => Some(("returned", transition)),
            _ => None,
        })
        .collect()
}

/// The transition a launch was refused for want of a thread, and what it
/// was told was in use.
fn waiting(refused: Result<Option<Firing>, NetError>) -> (TransitionId, Vec<u64>) {
    match refused {
        Err(NetError::WaitingForThread(waiting)) => (
            waiting.transition,
            waiting.in_use.values().copied().collect(),
        ),
        other => panic!("refused for want of a thread, not {other:?}"),
    }
}

/// With one thread, a function that has returned, its result with the net
/// and not landed, still holds the thread: the net says one call in use and
/// `Other` waiting for a thread, `Work` in flight and `Other`'s token in
/// place. The next call that lands the result frees it: a fire of `Other`
/// lands `Work`, then launches.
#[test]
fn a_returned_function_holds_its_thread_until_its_result_lands() {
    let Desk {
        mut net,
        work,
        other,
        other_in,
        gate,
    } = desk();
    let returns = Returns::of(&mut net);
    let held = net.fire_with(work, limited(1)).unwrap().expect("named");
    assert_eq!(net.threads_in_use(), one_at(1));
    assert!(net.is_waiting_for_thread(other));

    gate.open();
    returns.next();
    assert_eq!(
        net.threads_in_use(),
        one_at(1),
        "returned, its result with the net, not landed"
    );
    assert!(net.is_waiting_for_thread(other), "the one thread is held");
    assert_eq!(net.in_flight(), [work]);
    assert_eq!(net.count(other_in.id()), 1, "Other's token is in place");
    assert!(held.outcome().is_none());
    assert_eq!(told(&mut net), [("launched", work)]);

    let launched = net.fire_with(other, limited(1)).unwrap().expect("named");
    assert!(landed(&held), "the fire landed Work first");
    assert_eq!(told(&mut net), [("landed", work), ("launched", other)]);
    assert_eq!(net.threads_in_use(), one_at(1), "Other's call alone");
    net.wait(&[launched]).unwrap();
    assert!(net.threads_in_use().is_empty());
}

/// What `File`'s function fails with: its words, read past `display` the
/// first time only. The net first reads them once the function is marked
/// returned and before its result reaches the net, as it asks whether the
/// failure passes the function's refused write on: there the test holds the
/// function's thread.
struct HeldWords {
    display: Gate,
    read: AtomicBool,
}

impl fmt::Debug for HeldWords {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HeldWords")
    }
}

impl fmt::Display for HeldWords {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.read.swap(true, Ordering::SeqCst) {
            self.display.pass();
        }
        f.write_str("the kiln cracked")
    }
}

impl Error for HeldWords {}

/// `File` takes the unit from `Field`, reaching its port `Orders In`, puts a
/// note into its `Notes`, which is no port and refuses it, and fails with
/// [`HeldWords`]; `Other` runs at once on a thread.
struct Filing {
    net: Net,
    file: TransitionId,
    other: TransitionId,
    other_in: PlaceRef<u32>,
    display: Gate,
}

fn filing() -> Filing {
    let display = Gate::new();
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders In");
    b.place::<String>("Notes");
    b.port(orders);
    let unit = b.build().unwrap();
    let mut b = NetBuilder::new();
    let field = b.place_nested::<Net>("Field");
    let other_in = b.place::<u32>("OtherIn");
    let out = b.place::<u32>("Out");
    b.seed(field, [unit]);
    b.seed(other_in, [2]);
    let words = display.clone();
    let file = b
        .transition(
            "File",
            (TakeArc::new(field).reaching(["Orders In"]).named("unit"),),
            (field.named("back").passing_on("unit"),),
            move |unit: Lent<Net>| -> Result<(PassOn<Net>,), HeldWords> {
                let carried = unit.net();
                let notes = carried.place_ref::<String>("Notes").expect("Notes");
                carried
                    .put(notes, "Forged".to_owned())
                    .expect_err("Notes is no port");
                Err(HeldWords {
                    display: words.clone(),
                    read: AtomicBool::new(false),
                })
            },
        )
        .id();
    let other = quick(&mut b, "Other", other_in, out);
    let mut net = b.build().unwrap();
    net.record_events(true);
    Filing {
        net,
        file,
        other,
        other_in,
        display,
    }
}

/// With one thread, a function marked returned whose result is still on
/// its way to the net holds the thread: a fire that names `Other` lands
/// nothing and is refused for want of a thread, and a step leaves `Other`
/// waiting, firable, its token in place. Once the result is with the net,
/// a fire of `Other` records `File`'s failure, then launches.
#[test]
fn a_result_on_its_way_holds_its_thread_and_a_launch_waits_for_it() {
    let Filing {
        mut net,
        file,
        other,
        other_in,
        display,
    } = filing();
    let returns = Returns::of(&mut net);
    let filed = net.fire_with(file, limited(1)).unwrap().expect("named");
    display.arrivals(1);

    assert_eq!(net.threads_in_use(), one_at(1));
    assert!(net.is_waiting_for_thread(other));
    assert_eq!(
        waiting(net.fire_with(other, limited(1))),
        (other, vec![1]),
        "the one thread is File's until its end is recorded"
    );
    assert_eq!(net.step_with(limited(1)).unwrap(), [], "nothing launches");
    assert!(net.is_waiting_for_thread(other), "Other waits, firable");
    assert_eq!(net.count(other_in.id()), 1, "Other's token is in place");
    assert_eq!(net.in_flight(), [file]);
    assert_eq!(told(&mut net), [("launched", file)]);

    display.open();
    returns.next();
    let launched = net.fire_with(other, limited(1)).unwrap().expect("named");
    assert!(failed(&filed), "the fire recorded File's end first");
    assert_eq!(told(&mut net), [("failed", file), ("launched", other)]);
    net.wait(&[launched]).unwrap();
}

/// What `Charge`'s first call fails with.
#[derive(Debug)]
struct Declined;

impl fmt::Display for Declined {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("declined")
    }
}

impl Error for Declined {}

/// 2027-01-15T08:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

/// With one thread, a try that failed and will be tried again holds the
/// thread until the net records the try's failure: its firing then waits
/// for its next try, on a clock that stands still, and holds none.
#[test]
fn a_failed_try_holds_its_thread_until_its_failure_is_recorded() {
    let gate = Gate::new();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let orders = b.place::<u32>("Orders");
    let other_in = b.place::<u32>("OtherIn");
    let out = b.place::<u32>("Out");
    b.seed(orders, [1]);
    b.seed(other_in, [2]);
    let held = gate.clone();
    let charge = b
        .transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (out.named("paid").passing_on("order"),),
            move |_: Lent<u32>| -> Result<(PassOn<u32>,), Declined> {
                held.pass();
                Err(Declined)
            },
        )
        .tries(2)
        .id();
    let other = quick(&mut b, "Other", other_in, out);
    let mut net = b.build().unwrap();
    net.record_events(true);
    let returns = Returns::of(&mut net);

    let charging = net.fire_with(charge, limited(1)).unwrap().expect("named");
    gate.open();
    returns.next();
    assert_eq!(
        net.threads_in_use(),
        one_at(1),
        "the try failed, its failure not yet recorded"
    );
    assert!(net.is_waiting_for_thread(other));
    assert_eq!(told(&mut net), [("launched", charge)]);

    net.catch_up().unwrap();
    assert_eq!(told(&mut net), [("try_failed", charge)]);
    assert!(charging.is_between_tries());
    assert!(
        net.threads_in_use().is_empty(),
        "between tries, the firing holds no thread"
    );
    assert!(!net.is_waiting_for_thread(other));
    let launched = net.fire_with(other, limited(1)).unwrap().expect("named");
    net.wait(&[launched]).unwrap();
}

/// With one thread, a function the engine abandoned holds the thread until
/// the net tells its return, not as its thread comes free: once its
/// firing is cancelled the net launches nothing until then, and once the
/// function has returned, its return not yet told, `Other` waits for a
/// thread. The fire that follows tells the return, then launches.
#[test]
fn an_abandoned_function_holds_its_thread_until_its_return_is_told() {
    let Desk {
        mut net,
        work,
        other,
        gate,
        ..
    } = desk();
    let returns = Returns::of(&mut net);
    net.fire_with(work, limited(1)).unwrap().expect("named");
    gate.arrivals(1);
    net.cancel_in_flight();
    assert_eq!(net.abandoned().len(), 1, "its function still runs");
    assert_eq!(net.threads_in_use(), one_at(1));
    assert!(matches!(
        net.fire_with(other, limited(1)),
        Err(NetError::FunctionStillRunning(_))
    ));
    assert_eq!(told(&mut net), [("launched", work), ("failed", work)]);

    gate.open();
    returns.next();
    assert_eq!(
        net.threads_in_use(),
        one_at(1),
        "its thread is free, its return not yet told"
    );
    assert!(net.is_waiting_for_thread(other));
    assert_eq!(net.abandoned().len(), 1);

    let launched = net.fire_with(other, limited(1)).unwrap().expect("named");
    assert_eq!(told(&mut net), [("returned", work), ("launched", other)]);
    assert!(net.abandoned().is_empty());
    assert_eq!(net.threads_in_use(), one_at(1), "Other's call alone");
    net.wait(&[launched]).unwrap();
}

/// The net around `Inside`, a net in its place `Desk` whose `Work` is held
/// at a gate, and the net's own `Other`, which runs at once: each on a
/// thread, each with one token.
struct Office {
    net: Net,
    desk: PlaceRef<Net>,
    work: TransitionId,
    other: TransitionId,
    other_in: PlaceRef<u32>,
    gate: Gate,
}

fn office() -> Office {
    let gate = Gate::new();
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    let done = inner.place::<u32>("Done");
    inner.seed(todo, [1]);
    let work = gated(&mut inner, "Work", todo, done, &gate);
    let inner = inner.build().unwrap();
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    let other_in = b.place::<u32>("OtherIn");
    let out = b.place::<u32>("Out");
    b.seed(desk, [inner]);
    b.seed(other_in, [2]);
    let other = quick(&mut b, "Other", other_in, out);
    let net = b.build().unwrap();
    Office {
        net,
        desk,
        work,
        other,
        other_in,
        gate,
    }
}

/// `act` on the net in `office`'s `Desk`.
fn inside<R>(net: &mut Net, desk: PlaceRef<Net>, act: impl FnOnce(&mut Net) -> R) -> R {
    let (token, _) = net.tokens(desk.id()).next().expect("a net at the desk");
    net.nested_scope(desk.id(), token, |nets| act(&mut *nets[0].1))
        .expect("the desk's net")
}

/// The thread limit counts every call in the net and the nets inside it.
/// With one thread, `Work` in the net inside has returned and nobody has
/// landed it: the net around says one call in use and `Other` waiting for
/// a thread, firable, its token in place. The next call that lands, a fire
/// of `Other` in the net around, lands `Work` first, and then launches.
#[test]
fn a_call_in_a_net_inside_holds_the_tree_s_thread_until_a_call_lands_it() {
    let Office {
        mut net,
        desk,
        work,
        other,
        other_in,
        gate,
    } = office();
    let working = inside(&mut net, desk, |inner| {
        inner.fire_with(work, limited(1)).unwrap().expect("named")
    });
    // Heard from here on, by every function in the tree.
    let returns = Returns::of(&mut net);
    gate.open();
    returns.next();

    assert_eq!(
        net.threads_in_use(),
        one_at(1),
        "Work, returned, not landed"
    );
    // Between calls the net around judges by the tree's one thread, which
    // the call inside stated.
    assert!(net.is_waiting_for_thread(other));
    assert_eq!(net.count(other_in.id()), 1);
    assert!(working.outcome().is_none(), "nobody landed it");

    let launched = net.fire_with(other, limited(1)).unwrap().expect("named");
    assert!(landed(&working), "the fire landed Work first");
    assert_eq!(net.threads_in_use(), one_at(1), "Other's call alone");
    net.wait(&[launched]).unwrap();
    assert!(net.threads_in_use().is_empty());
}

/// A function abandoned in a net inside holds the tree's thread until a
/// call tells its return. Once its thread has let go, the net around
/// launches again as far as the abandonment goes, but `Other` waits for the
/// thread, until a fire of it tells the return inside, and launches.
#[test]
fn a_function_abandoned_inside_holds_the_tree_s_thread_until_a_call_tells_its_return() {
    let Office {
        mut net,
        desk,
        work,
        other,
        gate,
        ..
    } = office();
    inside(&mut net, desk, |inner| {
        inner.fire_with(work, limited(1)).unwrap().expect("named");
    });
    let returns = Returns::of(&mut net);
    gate.arrivals(1);
    inside(&mut net, desk, Net::cancel_in_flight);
    assert_eq!(net.threads_in_use(), one_at(1));
    assert!(matches!(
        net.fire_with(other, limited(1)),
        Err(NetError::FunctionStillRunning(_))
    ));

    gate.open();
    returns.next();
    assert_eq!(
        net.threads_in_use(),
        one_at(1),
        "its thread is free, its return not yet told inside"
    );
    assert!(net.is_waiting_for_thread(other));

    let launched = net.fire_with(other, limited(1)).unwrap().expect("named");
    let left = inside(&mut net, desk, |inner| inner.abandoned().len());
    assert_eq!(left, 0, "the fire told the return inside first");
    assert_eq!(net.threads_in_use(), one_at(1), "Other's call alone");
    net.wait(&[launched]).unwrap();
}

/// A transition's share of a thread follows the same moments: two `Half`
/// calls at two to a thread fill one thread, and hold their shares once
/// returned until they land; the fire of the third lands both first.
#[test]
fn a_share_of_a_thread_is_held_until_its_call_s_end_is_recorded() {
    let gate = Gate::new();
    let mut b = NetBuilder::new();
    let halves = b.place::<u32>("Halves");
    let whole_in = b.place::<u32>("WholeIn");
    let out = b.place::<u32>("Out");
    b.seed(halves, [1, 2, 3]);
    b.seed(whole_in, [4]);
    let held = gate.clone();
    let half = b
        .transition(
            "Half",
            (TakeArc::new(halves).named("from"),),
            (out.named("to").passing_on("from"),),
            move |n: Lent<u32>| {
                held.pass();
                (n.pass_on(),)
            },
        )
        .per_thread(2)
        .auto_concurrency(3)
        .id();
    let whole = quick(&mut b, "Whole", whole_in, out);
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    let first = net.fire_with(half, limited(1)).unwrap().expect("named");
    let second = net.fire_with(half, limited(1)).unwrap().expect("named");
    assert_eq!(net.threads_in_use(), BTreeMap::from([(per_thread(2), 2)]));

    gate.open();
    returns.take(2);
    assert_eq!(
        net.threads_in_use(),
        BTreeMap::from([(per_thread(2), 2)]),
        "both returned, neither landed"
    );
    assert!(net.is_waiting_for_thread(half), "the third half waits");
    assert!(net.is_waiting_for_thread(whole));

    let third = net.fire_with(half, limited(1)).unwrap().expect("named");
    assert!(landed(&first) && landed(&second));
    assert_eq!(net.threads_in_use(), BTreeMap::from([(per_thread(2), 1)]));
    assert!(!net.is_waiting_for_thread(half), "no token left for it");
    assert!(net.is_waiting_for_thread(whole), "a half is in use");
    net.wait(&[third]).unwrap();
}

/// A run judges by the same count. With one thread, `Work` comes home
/// between two rounds, heard by the program's `each_round`: the next
/// round's launch phase finds its result with the net, not landed, and
/// launches nothing on its thread; its land phase lands `Work`, and only
/// the round after launches `Other`, a new firing, which only a launch
/// phase chooses. A try due launches after the landings of the same round
/// (below).
#[test]
fn a_run_launches_nothing_on_the_thread_of_a_function_come_home_until_it_lands() {
    let Desk {
        mut net,
        work,
        other,
        gate,
        ..
    } = desk();
    let out = net.place_ref::<u32>("Out").expect("Out");
    let returns = Returns::of(&mut net);
    let signal = RunSignal::new();
    let _deadline = Deadline::on(&signal);
    let mut rounds = 0;
    let stop = signal.clone();
    drivers::run_indefinitely(
        &mut net,
        Mode::ConcurrentWith {
            threads: NonZeroUsize::MIN,
        },
        None,
        &signal,
        move |net| {
            rounds += 1;
            // The first call comes before the first round, which launches
            // `Work`; the second, once that round is over.
            if rounds == 2 {
                gate.open();
                returns.next();
            }
            if net.count(out.id()) == 2 {
                stop.stop();
            }
        },
    )
    .unwrap();
    assert_eq!(
        told(&mut net),
        [
            ("launched", work),
            ("landed", work),
            ("launched", other),
            ("landed", other)
        ]
    );
}

/// The net around `Till`, a net in its place `Desk` whose `Charge`, on a
/// thread, of two tries, declines its first call; and the net's own
/// `Work`, held at a gate: each with one token, on a simulated clock that
/// stands still.
struct Counter {
    net: Net,
    desk: PlaceRef<Net>,
    charge: TransitionId,
    work: TransitionId,
    gate: Gate,
}

fn counter() -> Counter {
    counter_at(1)
}

/// [`counter`], its till `levels` nets down: at one level in `Desk`, at
/// two in the place `Desk` of the net there, and so on.
fn counter_at(levels: usize) -> Counter {
    let gate = Gate::new();
    let mut inner = NetBuilder::new();
    let orders = inner.place::<u32>("Orders");
    let paid = inner.place::<u32>("Paid");
    inner.seed(orders, [1]);
    let calls = AtomicBool::new(false);
    let charge = inner
        .transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (paid.named("paid").passing_on("order"),),
            move |order: Lent<u32>| -> Result<(PassOn<u32>,), Declined> {
                if calls.swap(true, Ordering::SeqCst) {
                    Ok((order.pass_on(),))
                } else {
                    Err(Declined)
                }
            },
        )
        .tries(2)
        .id();
    let mut till = inner.build().unwrap();
    for _ in 1..levels {
        let mut b = NetBuilder::new();
        let desk = b.place_nested::<Net>("Desk");
        b.seed(desk, [till]);
        till = b.build().unwrap();
    }
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let desk = b.place_nested::<Net>("Desk");
    let work_in = b.place::<u32>("WorkIn");
    let out = b.place::<u32>("Out");
    b.seed(desk, [till]);
    b.seed(work_in, [1]);
    let work = gated(&mut b, "Work", work_in, out, &gate);
    let mut net = b.build().unwrap();
    net.record_events(true);
    Counter {
        net,
        desk,
        charge,
        work,
        gate,
    }
}

/// The calls on threads in use, in threads: each count over its
/// `per_thread`, summed.
fn threads_used(net: &Net) -> f64 {
    net.threads_in_use()
        .iter()
        .map(|(per_thread, count)| *count as f64 / f64::from(per_thread.get()))
        .sum()
}

/// A deep catch-up launches a try due in a net inside only where it fits
/// the thread limit of the whole tree, the limit of the net asked. With one
/// thread, `Work` holds it, and `Charge`'s second try comes due in the net
/// at `Desk`: the catch-up leaves it waiting, between tries, and the count
/// stays at one call. Once `Work` has returned, the next deep catch-up lands
/// it and then launches the try on the thread it frees.
#[test]
fn a_deep_catch_up_launches_a_try_inside_only_within_the_tree_s_thread_limit() {
    let Counter {
        mut net,
        desk,
        charge,
        work,
        gate,
    } = counter();
    let charging = inside(&mut net, desk, |inner| {
        let charging = inner.fire_with(charge, limited(1)).unwrap().expect("named");
        inner.wait(std::slice::from_ref(&charging)).unwrap();
        charging
    });
    assert!(charging.is_between_tries(), "its first call declined");
    // Heard from here on, by every function in the tree.
    let returns = Returns::of(&mut net);
    let working = net.fire_with(work, limited(1)).unwrap().expect("named");
    assert_eq!(net.threads(), NonZeroUsize::MIN);
    assert_eq!(net.threads_in_use(), one_at(1), "Work's call");
    net.advance().unwrap();
    told(&mut net);

    assert_eq!(net.catch_up_deep().unwrap(), []);
    assert_eq!(
        net.threads_in_use(),
        one_at(1),
        "the try waits for the tree's one thread"
    );
    assert!(charging.is_between_tries(), "its try is not launched");
    assert_eq!(told(&mut net), []);

    gate.open();
    returns.next();
    let ended = net.catch_up_deep().unwrap();
    assert_eq!(ended, std::slice::from_ref(&working));
    assert!(landed(&working));
    assert!(
        threads_used(&net) <= 1.0,
        "{:?} in use",
        net.threads_in_use()
    );
    assert!(!charging.is_between_tries(), "its try launched");
    returns.next();
    net.catch_up_deep().unwrap();
    assert!(landed(&charging), "its second call charged");
    assert!(net.threads_in_use().is_empty());
}

/// The net around: `Again`, on a thread, of two tries, whose first call
/// declines, from `Retry` into `Out`; and `Work`, on a thread, held at a
/// gate, in the net in the place `Desk` where `inside`, else beside `Again`.
/// Each has one token, and the clock is `clock`.
struct Retrying {
    net: Net,
    again: TransitionId,
    work: TransitionId,
    desk: Option<PlaceRef<Net>>,
    out: PlaceRef<u32>,
    gate: Gate,
}

fn retrying(clock: Clock, inside: bool) -> Retrying {
    let gate = Gate::new();
    let mut b = NetBuilder::new();
    b.clock(clock);
    let retry = b.place::<u32>("Retry");
    let out = b.place::<u32>("Out");
    b.seed(retry, [1]);
    let calls = AtomicBool::new(false);
    let again = b
        .transition(
            "Again",
            (TakeArc::new(retry).named("order"),),
            (out.named("done").passing_on("order"),),
            move |order: Lent<u32>| -> Result<(PassOn<u32>,), Declined> {
                if calls.swap(true, Ordering::SeqCst) {
                    Ok((order.pass_on(),))
                } else {
                    Err(Declined)
                }
            },
        )
        .tries(2)
        .id();
    let (work, desk) = if inside {
        let mut inner = NetBuilder::new();
        let todo = inner.place::<u32>("Todo");
        let done = inner.place::<u32>("Done");
        inner.seed(todo, [2]);
        let work = gated(&mut inner, "Work", todo, done, &gate);
        let desk = b.place_nested::<Net>("Desk");
        b.seed(desk, [inner.build().unwrap()]);
        (work, Some(desk))
    } else {
        let work_in = b.place::<u32>("WorkIn");
        b.seed(work_in, [2]);
        (gated(&mut b, "Work", work_in, out, &gate), None)
    };
    let mut net = b.build().unwrap();
    net.record_events(true);
    Retrying {
        net,
        again,
        work,
        desk,
        out,
        gate,
    }
}

/// [`retrying`] on a clock that stands still, with one thread: `Again`'s
/// first call declined, `Work` launched and held at its gate, and the clock
/// advanced to `Again`'s next try, which waits for the thread `Work` holds.
/// Hands back `Again`'s firing, between tries, and `Work`'s, whose returns
/// `returns` hears.
fn a_try_due_behind_work(retrying: &mut Retrying) -> (Firing, Firing, Returns) {
    let (again, work) = (retrying.again, retrying.work);
    let net = &mut retrying.net;
    let again = net.fire_with(again, limited(1)).unwrap().expect("named");
    net.wait(std::slice::from_ref(&again)).unwrap();
    assert!(again.is_between_tries(), "its first call declined");
    let working = match retrying.desk {
        Some(desk) => inside(net, desk, |inner| {
            inner.fire_with(work, limited(1)).unwrap().expect("named")
        }),
        None => net.fire_with(work, limited(1)).unwrap().expect("named"),
    };
    // Heard from here on, by every function in the tree.
    let returns = Returns::of(net);
    net.advance().unwrap();
    assert_eq!(net.threads_in_use(), one_at(1), "Work's call");
    assert!(again.is_between_tries(), "its try waits for the thread");
    net.drain_events().for_each(drop);
    (again, working, returns)
}

/// What the net told since it was last asked of a landing, a failure or a
/// try's launch, in order, at any depth: `"landed Work"`, `"try Again"`.
fn ends_and_tries(net: &mut Net) -> Vec<String> {
    let names: Vec<String> = net.transitions().map(|(_, t)| t.name.to_owned()).collect();
    fn said(event: &Event, names: &[String], inner: bool) -> Option<String> {
        let name = |transition: &TransitionId| {
            if inner {
                // The nets inside these tests each have one transition.
                String::from("Work")
            } else {
                names[transition.index() as usize].clone()
            }
        };
        match event {
            Event::Landed { transition, .. } => Some(format!("landed {}", name(transition))),
            Event::Failed { transition, .. } => Some(format!("failed {}", name(transition))),
            Event::TryLaunched { transition, .. } => Some(format!("try {}", name(transition))),
            Event::Nested { event, .. } => said(event, names, true),
            _ => None,
        }
    }
    net.drain_events()
        .filter_map(|event| said(&event, &names, false))
        .collect()
}

/// A deep catch-up lands what has returned and fails what is out of time in
/// every net of the tree before it launches the tries due, so that a try
/// launches on the thread a landing anywhere in the tree gives back.
/// With one thread, `Again`'s second try is due in the net around and
/// waits for the thread `Work` holds in the net at `Desk`. Once `Work` has
/// returned, the deep catch-up lands it there and then launches the try,
/// though it looks at the net around before the net inside.
#[test]
fn a_deep_catch_up_lands_every_net_before_it_launches_a_try_due() {
    let mut retrying = retrying(Clock::simulated(nine()), true);
    let (again, working, returns) = a_try_due_behind_work(&mut retrying);
    let net = &mut retrying.net;
    assert_eq!(net.catch_up_deep().unwrap(), [], "nothing has returned");
    assert!(again.is_between_tries(), "the thread is Work's");
    assert_eq!(ends_and_tries(net), Vec::<String>::new());

    retrying.gate.open();
    returns.next();
    let ended = net.catch_up_deep().unwrap();
    assert_eq!(ended, std::slice::from_ref(&working));
    assert!(landed(&working));
    assert!(
        !again.is_between_tries(),
        "its try took the thread Work gave back"
    );
    assert_eq!(ends_and_tries(net), ["landed Work", "try Again"]);
    assert_eq!(net.threads_in_use(), one_at(1), "the try's call alone");
    returns.next();
    net.catch_up_deep().unwrap();
    assert!(landed(&again), "its second call went through");
    assert_eq!(net.count(retrying.out.id()), 1);
}

/// A run's round, either way of running, lands what has come home and then
/// launches the tries due in it, so that a try waiting for a thread
/// launches in the round whose landing gave that thread back. With one
/// thread, `Work` holds it and has returned, its result not yet landed, and
/// `Again`'s second try is due: the first round lands `Work` and launches
/// the try, which `each_round` sees launched at that round's end.
#[test]
fn a_run_launches_a_try_due_in_the_round_whose_landing_gave_its_thread_back() {
    for mode in [
        Mode::Sequential,
        Mode::ConcurrentWith {
            threads: NonZeroUsize::MIN,
        },
    ] {
        let mut retrying = retrying(Clock::simulated(nine()), false);
        let (again, working, returns) = a_try_due_behind_work(&mut retrying);
        retrying.gate.open();
        returns.next();
        let out = retrying.out;
        let signal = RunSignal::new();
        let _deadline = Deadline::on(&signal);
        let stop = signal.clone();
        let watched = again.clone();
        let mut seen = Vec::new();
        drivers::run_indefinitely(&mut retrying.net, mode, None, &signal, |net| {
            // Called once before the first round, then at the end of each.
            seen.push((watched.is_between_tries(), ends_and_tries(net)));
            if net.count(out.id()) == 2 {
                stop.stop();
            }
        })
        .unwrap();
        assert!(landed(&working) && landed(&again), "{mode:?}");
        // The try's own landing may come in the same round, as its function
        // comes home.
        let first = seen.get(1).expect("a first round");
        assert!(
            !first.0
                && first
                    .1
                    .starts_with(&["landed Work".to_owned(), "try Again".to_owned()]),
            "{mode:?}: the first round launched the try on the thread it freed: {seen:?}"
        );
    }
}

/// The tries a round launches once its landings are done wait, as those of
/// its launch phase do, while a function the engine abandoned runs anywhere
/// in the tree (`firing.md` 19). With two threads, `Work`, in the net
/// around, has run out of its real-time limit at its gate, its transition
/// switched off when its firing fails, so that the run waits for its
/// return; `Charge`'s second try is due in the net at `Desk`, and a thread
/// is free for it. The first round fails `Work` and launches no try; the
/// try launches once `Work`'s function has returned.
#[test]
fn a_round_launches_no_try_after_its_landings_while_an_abandoned_function_runs() {
    const LIMIT: Duration = Duration::from_secs(10);
    let hand = ManualTime::new(nine());
    let gate = Gate::new();
    let mut inner = NetBuilder::new();
    let orders = inner.place::<u32>("Orders");
    let paid = inner.place::<u32>("Paid");
    inner.seed(orders, [1]);
    let calls = AtomicBool::new(false);
    let charge = inner
        .transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (paid.named("paid").passing_on("order"),),
            move |order: Lent<u32>| -> Result<(PassOn<u32>,), Declined> {
                if calls.swap(true, Ordering::SeqCst) {
                    Ok((order.pass_on(),))
                } else {
                    Err(Declined)
                }
            },
        )
        .tries(2)
        .id();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()).source(hand.clone()));
    let desk = b.place_nested::<Net>("Desk");
    let work_in = b.place::<u32>("WorkIn");
    let out = b.place::<u32>("Out");
    b.seed(desk, [inner.build().unwrap()]);
    b.seed(work_in, [1]);
    let held = gate.clone();
    let work = b
        .transition(
            "Work",
            (TakeArc::new(work_in).named("from"),),
            (out.named("to").passing_on("from"),),
            move |n: Lent<u32>| {
                held.pass();
                (n.pass_on(),)
            },
        )
        .real_time_limit(LIMIT)
        .switched_off_when_failed(true)
        .id();
    let mut net = b.build().unwrap();
    let charging = inside(&mut net, desk, |inner| {
        let charging = inner.fire_with(charge, limited(2)).unwrap().expect("named");
        inner.wait(std::slice::from_ref(&charging)).unwrap();
        charging
    });
    assert!(charging.is_between_tries(), "its first call declined");
    net.fire_with(work, limited(2)).unwrap().expect("named");
    gate.arrivals(1);
    net.advance().unwrap();
    hand.move_on(LIMIT);

    let signal = RunSignal::new();
    let _deadline = Deadline::on(&signal);
    let stop = signal.clone();
    let watched = charging.clone();
    let mut seen = Vec::new();
    drivers::run_indefinitely(
        &mut net,
        Mode::ConcurrentWith {
            threads: NonZeroUsize::new(2).unwrap(),
        },
        None,
        &signal,
        |net| {
            // Called once before the first round, then at the end of each.
            seen.push((watched.is_between_tries(), net.abandoned().len()));
            if seen.len() == 2 {
                gate.open();
            }
            if landed(&watched) {
                stop.stop();
            }
        },
    )
    .unwrap();
    assert_eq!(
        seen.get(1),
        Some(&(true, 1)),
        "the first round failed Work and launched no try beside its function: {seen:?}"
    );
    assert!(landed(&charging), "its try launched once Work returned");
}

/// The round a run given an instant to run until makes last, on a clock
/// that moves, lands and then launches the tries due as any round does, and
/// the run lands what that launched before it ends. With one thread, `Work`
/// holds it and has returned, and `Again`'s second try is due: a run until
/// the clock's reading lands `Work`, then the try, and comes to rest.
#[test]
fn a_run_s_last_round_launches_a_try_its_landing_gave_a_thread_back() {
    let hand = ManualTime::new(nine());
    let mut retrying = retrying(Clock::real().source(hand.clone()), false);
    let returns = Returns::of(&mut retrying.net);
    let net = &mut retrying.net;
    let again = net
        .fire_with(retrying.again, limited(1))
        .unwrap()
        .expect("named");
    returns.next();
    net.catch_up().unwrap();
    assert!(again.is_between_tries(), "its first call declined");
    let working = net
        .fire_with(retrying.work, limited(1))
        .unwrap()
        .expect("named");
    hand.move_on(Duration::from_secs(1));
    retrying.gate.open();
    returns.next();
    assert!(again.is_between_tries(), "its try waits for the thread");
    net.drain_events().for_each(drop);

    let until = net.now();
    let ran = drivers::run(
        net,
        Mode::ConcurrentWith {
            threads: NonZeroUsize::MIN,
        },
        drivers::Limits {
            until: Some(until),
            ..drivers::Limits::default()
        },
    )
    .unwrap();
    assert!(landed(&working));
    assert!(landed(&again), "the last round launched the try: {ran:?}");
    assert_eq!(
        ends_and_tries(net),
        ["landed Work", "try Again", "landed Again"]
    );
    assert!(ran.quiesced, "{ran:?}");
    assert_eq!(net.count(retrying.out.id()), 2);
}

/// An unnamed fire that tells a return in a net inside as it enters it
/// judges what follows by the count after it. With one thread, `Work`'s
/// function, abandoned in the net at `Desk` with its token put back, has
/// returned, its return not yet told: the fire enters that net first,
/// tells the return there, and launches `Work` again on the thread that
/// frees.
#[test]
fn an_unnamed_fire_that_tells_a_return_inside_launches_on_the_thread_it_frees() {
    let Office {
        mut net,
        desk,
        work,
        gate,
        ..
    } = office();
    inside(&mut net, desk, |inner| {
        inner.fire_with(work, limited(1)).unwrap().expect("named");
    });
    let returns = Returns::of(&mut net);
    gate.arrivals(1);
    inside(&mut net, desk, Net::cancel_in_flight);
    gate.open();
    returns.next();
    assert_eq!(net.threads_in_use(), one_at(1), "its return not yet told");

    let fired = net
        .fire_with(None, limited(1))
        .unwrap()
        .expect("Work again");
    assert_eq!(fired.transition(), work);
    assert_eq!(net.threads_in_use(), one_at(1), "the one thread, again");
    net.wait(std::slice::from_ref(&fired)).unwrap();
    assert!(landed(&fired));
    assert!(net.threads_in_use().is_empty());
    let abandoned = inside(&mut net, desk, |inner| inner.abandoned().len());
    assert_eq!(abandoned, 0, "the fire told the return inside");
}

/// How many returns of functions abandoned in a net inside the net told
/// since it was last asked.
fn returns_told_inside(net: &mut Net) -> usize {
    net.drain_events()
        .filter(|event| {
            matches!(event, Event::Nested { event, .. }
                if matches!(**event, Event::FunctionReturned { .. }))
        })
        .count()
}

/// A deep catch-up enters a net whose only work is a function the engine
/// abandoned, and tells its return there, as it enters one with a firing in
/// flight or between tries. With one thread, `Work`'s function, abandoned in
/// the net at `Desk`, has returned, its return not yet told: the net around
/// holds the thread, and `Other` waits for it. The deep catch-up tells the
/// return, and the thread is free.
#[test]
fn a_deep_catch_up_tells_the_return_of_a_function_abandoned_inside() {
    let Office {
        mut net,
        desk,
        work,
        other,
        gate,
        ..
    } = office();
    net.record_events(true);
    inside(&mut net, desk, |inner| {
        inner.fire_with(work, limited(1)).unwrap().expect("named");
    });
    let returns = Returns::of(&mut net);
    gate.arrivals(1);
    inside(&mut net, desk, Net::cancel_in_flight);
    gate.open();
    returns.next();
    returns_told_inside(&mut net);
    assert_eq!(net.threads_in_use(), one_at(1), "its return not yet told");
    assert_eq!(net.in_flight_summary().abandoned, 1);
    assert!(net.is_waiting_for_thread(other));

    assert_eq!(net.catch_up_deep().unwrap(), [], "no firing ended");
    assert_eq!(returns_told_inside(&mut net), 1, "the return, told inside");
    assert!(net.threads_in_use().is_empty());
    assert_eq!(net.in_flight_summary().abandoned, 0);
    let abandoned = inside(&mut net, desk, |inner| inner.abandoned().len());
    assert_eq!(abandoned, 0);
    let launched = net.fire_with(other, limited(1)).unwrap().expect("named");
    net.wait(&[launched]).unwrap();
}

/// A wait for a firing whose try is due tells the return of a function
/// abandoned inside that holds the thread the try needs, and then launches
/// the try, as a run does: a wait is woken only by this net's own returns
/// and limits, so a share held by a return no call records would keep it
/// waiting for good. With one thread, `Charge`'s second try is due, and
/// `Work`'s function, abandoned in the net at `Desk`, has returned, its
/// return not yet told. The wait is bounded only to catch a wait that never
/// ends.
#[test]
fn a_wait_for_a_try_tells_the_return_of_a_function_abandoned_inside_that_holds_its_thread() {
    let gate = Gate::new();
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    let done = inner.place::<u32>("Done");
    inner.seed(todo, [1]);
    let work = gated(&mut inner, "Work", todo, done, &gate);
    let inner = inner.build().unwrap();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let desk = b.place_nested::<Net>("Desk");
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    b.seed(desk, [inner]);
    b.seed(orders, [1]);
    let calls = AtomicBool::new(false);
    let charge = b
        .transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (paid.named("paid").passing_on("order"),),
            move |order: Lent<u32>| -> Result<(PassOn<u32>,), Declined> {
                if calls.swap(true, Ordering::SeqCst) {
                    Ok((order.pass_on(),))
                } else {
                    Err(Declined)
                }
            },
        )
        .tries(2)
        .id();
    let mut net = b.build().unwrap();
    let charging = net.fire_with(charge, limited(1)).unwrap().expect("named");
    net.wait(std::slice::from_ref(&charging)).unwrap();
    assert!(charging.is_between_tries(), "its first call declined");
    inside(&mut net, desk, |inner| {
        inner.fire_with(work, limited(1)).unwrap().expect("named");
    });
    let returns = Returns::of(&mut net);
    gate.arrivals(1);
    inside(&mut net, desk, Net::cancel_in_flight);
    gate.open();
    returns.next();
    net.advance().unwrap();
    assert_eq!(net.threads_in_use(), one_at(1), "its return not yet told");

    let waiting_for = charging.clone();
    let waited = support::gate::patiently("the wait for Charge's try", &mut net, move |net| {
        net.wait(std::slice::from_ref(&waiting_for))
    });
    assert!(waited.is_ok(), "{waited:?}");
    assert!(landed(&charging), "its second call charged");
    let abandoned = inside(&mut net, desk, |inner| inner.abandoned().len());
    assert_eq!(abandoned, 0, "the wait told the return inside");
    assert!(net.threads_in_use().is_empty());
}

/// [`office`], its place `Desk` passive, and `Work`'s function, abandoned in
/// the net at `Desk`, returned, its return not yet told: the thread it
/// holds is the tree's one.
fn office_with_a_return_untold_in_a_passive_net() -> Office {
    let mut office = office();
    let (net, desk, work, gate) = (&mut office.net, office.desk, office.work, &office.gate);
    net.set_stepping(desk.id(), petritype::Stepping::Passive)
        .unwrap();
    inside(net, desk, |inner| {
        inner.fire_with(work, limited(1)).unwrap().expect("named");
    });
    let returns = Returns::of(net);
    gate.arrivals(1);
    inside(net, desk, Net::cancel_in_flight);
    gate.open();
    returns.next();
    net.clear_wake_on_return();
    assert_eq!(net.threads_in_use(), one_at(1), "its return not yet told");
    office
}

/// An unnamed fire tells the return of a function abandoned in any net
/// inside, before it judges a choice, a passive place's net included, which
/// no deep step enters: with one thread, it then launches `Other` on the
/// thread the return frees.
#[test]
fn an_unnamed_fire_tells_a_return_in_a_passive_place_s_net_before_it_chooses() {
    let Office {
        mut net,
        desk,
        other,
        ..
    } = office_with_a_return_untold_in_a_passive_net();
    let fired = net.fire_with(None, limited(1)).unwrap();
    assert_eq!(fired.map(|firing| firing.transition()), Some(other));
    let abandoned = inside(&mut net, desk, |inner| inner.abandoned().len());
    assert_eq!(abandoned, 0, "the fire told the return inside");
}

/// A run tells the return of a function abandoned in any net inside before
/// its round launches, a passive place's net included, which its passes
/// never enter: with one thread, `Other` fires on the thread the return
/// frees, and the run comes to rest with it landed.
#[test]
fn a_run_tells_a_return_in_a_passive_place_s_net_before_it_launches() {
    for mode in [
        Mode::Sequential,
        Mode::ConcurrentWith {
            threads: NonZeroUsize::MIN,
        },
    ] {
        let Office {
            mut net,
            desk,
            other_in,
            ..
        } = office_with_a_return_untold_in_a_passive_net();
        let ran = drivers::run(&mut net, mode, drivers::Limits::default()).unwrap();
        assert!(ran.quiesced, "{mode:?}: {ran:?}");
        assert_eq!(net.count(other_in.id()), 0, "{mode:?}: Other fired");
        let abandoned = inside(&mut net, desk, |inner| inner.abandoned().len());
        assert_eq!(abandoned, 0, "{mode:?}: the run told the return inside");
    }
}

/// `act` on the net `levels` levels down, through the place `Desk` of each
/// net on the way, lent by a scope at each.
fn down<R>(net: &mut Net, levels: usize, act: impl FnOnce(&mut Net) -> R) -> R {
    if levels == 0 {
        return act(net);
    }
    let desk = net.place_named("Desk").expect("a desk");
    let (token, _) = net.tokens(desk).next().expect("a net at the desk");
    net.nested_scope(desk, token, |nets| down(&mut *nets[0].1, levels - 1, act))
        .expect("the desk's net")
}

/// A call on a net inside, lent by a scope at any depth, is judged by the
/// tree's count and thread limit, and reads them. With one thread, stated
/// by the call that launched `Work` at the outermost net after the till's
/// own call stated four, `Work` holds it, and `Charge`'s second try is due
/// in the till: a catch-up and a step there leave the try waiting, and the
/// till reads one thread and `Work`'s call in use. Once `Work` lands, a
/// catch-up there launches the try.
#[test]
fn a_scope_s_call_counts_every_call_on_a_thread_in_the_tree() {
    for levels in [1, 2] {
        let Counter {
            mut net,
            charge,
            work,
            gate,
            ..
        } = counter_at(levels);
        let charging = down(&mut net, levels, |till| {
            let charging = till.fire_with(charge, limited(4)).unwrap().expect("named");
            till.wait(std::slice::from_ref(&charging)).unwrap();
            charging
        });
        assert!(
            charging.is_between_tries(),
            "{levels}: its first call declined"
        );
        assert_eq!(
            net.threads().get(),
            4,
            "{levels}: the number the till's call stated is the tree's"
        );
        let working = net.fire_with(work, limited(1)).unwrap().expect("named");
        net.advance().unwrap();

        assert_eq!(
            down(&mut net, levels, Net::catch_up).unwrap(),
            [],
            "{levels}"
        );
        assert!(
            charging.is_between_tries(),
            "{levels}: the catch-up leaves the try waiting for the tree's one thread"
        );
        let stepped = down(&mut net, levels, |till| till.step_with(limited(1)));
        assert_eq!(stepped.unwrap(), [], "{levels}");
        assert!(
            charging.is_between_tries(),
            "{levels}: the step leaves it waiting too"
        );
        let read = down(&mut net, levels, |till| {
            (till.threads(), till.threads_in_use())
        });
        assert_eq!(
            read,
            (NonZeroUsize::MIN, one_at(1)),
            "{levels}: the till reads the tree's thread limit and count"
        );
        assert_eq!(net.threads_in_use(), one_at(1), "{levels}: Work's call");

        gate.open();
        net.wait(&[working]).unwrap();
        down(&mut net, levels, Net::catch_up).unwrap();
        assert!(
            !charging.is_between_tries(),
            "{levels}: the try launches on the thread Work gave back"
        );
        down(&mut net, levels, |till| {
            till.wait(std::slice::from_ref(&charging)).unwrap();
        });
        assert!(landed(&charging), "{levels}: its second call charged");
    }
}

/// A launch of a reservation in a net inside that does not fit the tree's
/// thread limit is refused for want of a thread, what it says is in use
/// counting the whole tree; and one whose transition is switched off is
/// refused for that first, before any thread is asked for, as on the net
/// around. With one thread, `Work` holds it.
#[test]
fn a_launch_inside_is_refused_for_its_switch_before_a_thread() {
    let gate = Gate::new();
    let mut inner = NetBuilder::new();
    let sofa = inner.place::<u32>("Sofa");
    let rested = inner.place::<u32>("Rested");
    inner.seed(sofa, [1]);
    let rest = inner
        .transition(
            "Rest",
            (TakeArc::new(sofa).named("guest"),),
            (rested.named("rested").passing_on("guest"),),
            |guest: Lent<u32>| (guest.pass_on(),),
        )
        .waits_for_launch()
        .id();
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    let work_in = b.place::<u32>("WorkIn");
    let out = b.place::<u32>("Out");
    b.seed(desk, [inner.build().unwrap()]);
    b.seed(work_in, [1]);
    let work = gated(&mut b, "Work", work_in, out, &gate);
    let mut net = b.build().unwrap();
    let reserved = inside(&mut net, desk, |inner| {
        inner.fire(rest).unwrap().expect("named")
    });
    let working = net.fire_with(work, limited(1)).unwrap().expect("named");
    let launch = |net: &mut Net| {
        inside(net, desk, |inner| {
            inner.launch_with(reserved.id(), petritype::control::Value::None, limited(1))
        })
    };

    match launch(&mut net) {
        Err(NetError::WaitingForThread(waiting)) => {
            assert_eq!(waiting.transition, rest);
            assert_eq!(waiting.in_use, one_at(1), "Work's call, in the net around");
        }
        other => panic!("refused for want of a thread, not {other:?}"),
    }
    inside(&mut net, desk, |inner| inner.switch_off(rest).unwrap());
    assert!(
        matches!(launch(&mut net), Err(NetError::NotEnabled { .. })),
        "switched off, refused for that before any thread is asked for"
    );
    assert!(reserved.is_reserved(), "the reservation stands");
    gate.open();
    net.wait(&[working]).unwrap();
}

/// `Work`, held at a gate, `Other`, which runs at once, and `Book`, which
/// waits for its launch and then runs at once, in the outermost net, and
/// `Rest`, which runs at once, in the net in its place `Desk`: each on a
/// thread, with one token of its own.
struct Home {
    net: Net,
    desk: PlaceRef<Net>,
    work: TransitionId,
    other: TransitionId,
    rest: TransitionId,
    sofa: PlaceRef<u32>,
    gate: Gate,
}

fn home() -> Home {
    let gate = Gate::new();
    let mut inner = NetBuilder::new();
    let sofa = inner.place::<u32>("Sofa");
    let rested = inner.place::<u32>("Rested");
    inner.seed(sofa, [1]);
    let rest = quick(&mut inner, "Rest", sofa, rested);
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    let work_in = b.place::<u32>("WorkIn");
    let other_in = b.place::<u32>("OtherIn");
    let out = b.place::<u32>("Out");
    b.seed(desk, [inner.build().unwrap()]);
    b.seed(work_in, [1]);
    b.seed(other_in, [2]);
    let forms = b.place::<u32>("Forms");
    b.seed(forms, [3]);
    let work = gated(&mut b, "Work", work_in, out, &gate);
    let other = quick(&mut b, "Other", other_in, out);
    b.transition(
        "Book",
        (TakeArc::new(forms).named("from"),),
        (out.named("to").passing_on("from"),),
        |n: Lent<u32>| (n.pass_on(),),
    )
    .waits_for_launch();
    // So that the program may take the net at `Desk` out and put one in.
    b.exposed();
    Home {
        net: b.build().unwrap(),
        desk,
        work,
        other,
        rest,
        sofa,
        gate,
    }
}

/// The thread limit is the tree's, and so is the count. With one thread,
/// stated at the outermost net, `Work` holds it: the net inside reads one
/// thread, `Work`'s call in use and `Rest` waiting for a thread; a fire of
/// `Rest` there that states one thread is refused, and a run there of one
/// thread ends with `Rest` not launched, not at rest. A fire there that states
/// two launches `Rest`, and two is then the limit in force at the
/// outermost net, where `Other` no longer waits for a thread.
#[test]
fn a_thread_limit_stated_inside_is_the_tree_s() {
    let Home {
        mut net,
        desk,
        work,
        other,
        rest,
        sofa,
        gate,
    } = home();
    let working = net.fire_with(work, limited(1)).unwrap().expect("named");
    assert!(net.is_waiting_for_thread(other));

    let read = inside(&mut net, desk, |inner| {
        (
            inner.threads(),
            inner.threads_in_use(),
            inner.is_waiting_for_thread(rest),
        )
    });
    assert_eq!(read, (NonZeroUsize::MIN, one_at(1), true));
    let refused = inside(&mut net, desk, |inner| inner.fire_with(rest, limited(1)));
    assert_eq!(waiting(refused), (rest, vec![1]), "Work's call, around");
    let ran = inside(&mut net, desk, |inner| {
        let one = Mode::ConcurrentWith {
            threads: NonZeroUsize::MIN,
        };
        drivers::run(inner, one, drivers::Limits::default())
    });
    assert!(!ran.unwrap().quiesced, "`Rest` waits for a thread");
    let left = inside(&mut net, desk, |inner| inner.count(sofa.id()));
    assert_eq!(left, 1, "the run launched nothing on the thread Work holds");

    let resting = inside(&mut net, desk, |inner| {
        let resting = inner.fire_with(rest, limited(2)).unwrap().expect("named");
        inner.wait(std::slice::from_ref(&resting)).unwrap();
        resting
    });
    assert!(landed(&resting));
    assert_eq!(
        net.threads().get(),
        2,
        "the number stated inside is the tree's"
    );
    assert_eq!(net.threads_in_use(), one_at(1));
    assert!(
        !net.is_waiting_for_thread(other),
        "one of the two threads is free"
    );
    gate.open();
    net.wait(&[working]).unwrap();
}

/// A net carries no thread limit into a tree or out of one. Put into a
/// tree, a net whose own call stated five reads the tree's limit; taken out
/// with its token, it is the outermost net of a tree of its own, in which no
/// call has stated one, and reads 16; a number stated on it then is its own
/// tree's alone.
#[test]
fn a_net_carries_no_thread_limit_into_or_out_of_its_tree() {
    let Home {
        mut net,
        desk,
        other,
        rest,
        ..
    } = home();
    let fired = net.fire_with(other, limited(3)).unwrap().expect("named");
    net.wait(&[fired]).unwrap();
    let mut taken = net.take(desk, 1).pop().expect("the net at the desk");
    assert_eq!(
        taken.threads().get(),
        16,
        "no call in its own tree stated one"
    );
    let resting = taken.fire_with(rest, limited(5)).unwrap().expect("named");
    taken.wait(&[resting]).unwrap();
    assert_eq!(taken.threads().get(), 5);
    assert_eq!(net.threads().get(), 3, "the tree it left keeps its own");

    net.put(desk, taken);
    let (token, _) = net.tokens(desk.id()).next().expect("a net at the desk");
    let inner = net.nested(desk.id(), token).expect("a nested place")[0].1;
    assert_eq!(inner.threads().get(), 3, "it reads the tree's limit");
}

/// A call that states no thread limit judges by the one in force in its
/// tree, wherever in the tree it is made, and leaves it in force. With one
/// thread, stated by the calls that reserved `Book` and launched `Work`,
/// `Work` holds it: a `fire` of `Other`, a launch of `Book`'s reservation,
/// and a `fire` of `Rest` in the net inside, each stating none, are refused
/// for want of a thread, judged by one; a `step` and an unnamed `fire`
/// launch nothing; and a run in either mode in the net inside ends with
/// `Rest` not launched, not at rest (`firing.md` 4). The limit is one throughout, and once `Work`
/// lands, `Other` launches on the thread it gave back.
#[test]
fn a_call_that_states_no_thread_limit_judges_by_the_one_in_force() {
    let Home {
        mut net,
        desk,
        work,
        other,
        rest,
        sofa,
        gate,
    } = home();
    let forms = net.place_ref::<u32>("Forms").expect("Forms");
    let book = net.transition_named("Book").expect("Book");
    let booked = net.fire_with(book, limited(1)).unwrap().expect("named");
    assert!(booked.is_reserved());
    let working = net.fire_with(work, limited(1)).unwrap().expect("named");
    let one = |refused: Result<Firing, NetError>| match refused {
        Err(NetError::WaitingForThread(waiting)) => (waiting.limit.get(), waiting.in_use),
        other => panic!("refused for want of a thread, not {other:?}"),
    };

    let fired = net.fire(other).map(|fired| fired.expect("named"));
    assert_eq!(one(fired), (1, one_at(1)), "a fire");
    let launched = net.launch(booked.id(), petritype::control::Value::None);
    assert_eq!(one(launched), (1, one_at(1)), "a launch");
    assert!(booked.is_reserved());
    let inside_fired = inside(&mut net, desk, |inner| {
        inner.fire(rest).map(|fired| fired.expect("named"))
    });
    assert_eq!(one(inside_fired), (1, one_at(1)), "a fire inside");
    assert_eq!(net.step().unwrap(), [], "a step");
    assert_eq!(net.fire(None).unwrap(), None, "an unnamed fire");
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let ran = inside(&mut net, desk, |inner| {
            drivers::run(inner, mode, drivers::Limits::default())
        });
        assert!(
            !ran.unwrap().quiesced,
            "{mode:?}: `Rest` waits for a thread"
        );
        let left = inside(&mut net, desk, |inner| inner.count(sofa.id()));
        assert_eq!(left, 1, "{mode:?}: the run launched nothing");
    }
    assert_eq!(net.threads(), NonZeroUsize::MIN);
    assert_eq!(net.count(forms.id()), 0, "Book's form is reserved");

    gate.open();
    net.wait(&[working]).unwrap();
    let launched = net.fire(other).unwrap().expect("named");
    assert_eq!(net.threads(), NonZeroUsize::MIN);
    net.wait(&[launched]).unwrap();
}

/// What starts no thread: the system refusing every one.
fn no_thread(_: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    Err(std::io::Error::other("no threads here"))
}

/// What starts a thread for each transition function, as the system would.
fn a_thread(work: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    std::thread::spawn(work);
    Ok(())
}

/// Whether `launched` was refused for a thread the system refused.
fn refused_a_thread(launched: Result<Option<Firing>, NetError>) -> bool {
    matches!(launched, Err(NetError::WaitingForThread(waiting)) if waiting.refused)
}

/// The net around, whose `Own` takes from `OwnIn`, and the net in its
/// place `Desk`, which takes turns with it, whose `Work` takes from `Todo`:
/// each on a thread, of an auto-concurrency of 2, with two tokens, held at
/// a gate of its own.
struct Refusing {
    net: Net,
    desk: PlaceRef<Net>,
    own: TransitionId,
    work: TransitionId,
    out: PlaceRef<u32>,
    own_gate: Gate,
    work_gate: Gate,
}

fn refusing() -> Refusing {
    let (own_gate, work_gate) = (Gate::new(), Gate::new());
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    let done = inner.place::<u32>("Done");
    inner.seed(todo, [1, 2]);
    let held = work_gate.clone();
    let work = inner
        .transition(
            "Work",
            (TakeArc::new(todo).named("from"),),
            (done.named("to").passing_on("from"),),
            move |n: Lent<u32>| {
                held.pass();
                (n.pass_on(),)
            },
        )
        .auto_concurrency(2)
        .id();
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    let own_in = b.place::<u32>("OwnIn");
    let out = b.place::<u32>("Out");
    b.seed(desk, [inner.build().unwrap()]);
    b.seed(own_in, [3, 4]);
    b.stepping(desk, petritype::Stepping::TakeTurns);
    let held = own_gate.clone();
    let own = b
        .transition(
            "Own",
            (TakeArc::new(own_in).named("from"),),
            (out.named("to").passing_on("from"),),
            move |n: Lent<u32>| {
                held.pass();
                (n.pass_on(),)
            },
        )
        .auto_concurrency(2)
        .id();
    Refusing {
        net: b.build().unwrap(),
        desk,
        own,
        work,
        out,
        own_gate,
        work_gate,
    }
}

/// A launch judged against `threads` threads that waits for its firing's end.
fn waited(threads: usize) -> Launch {
    Launch {
        threads: NonZeroUsize::new(threads),
        wait: true,
    }
}

/// A thread the system refused is the tree's (`firing.md` 15): once a
/// launch anywhere in a tree is refused one while a call on a thread
/// counts there, every launch in the tree waits for a thread, though the
/// system would give one, until a call's share is given back anywhere in
/// the tree. Refused in the net around while `Work` counts in the net at
/// `Desk`, the refusal holds in both nets and is lifted as `Work` lands
/// there; refused in that net while `Own` counts around it, it is lifted as
/// `Own` lands.
#[test]
fn a_thread_the_system_refused_holds_the_tree_back_until_a_share_is_given_back() {
    let Refusing {
        mut net,
        desk,
        own,
        work,
        own_gate,
        work_gate,
        ..
    } = refusing();
    own_gate.open();
    let working = inside(&mut net, desk, |inner| {
        inner.fire_with(work, limited(8)).unwrap().expect("named")
    });
    work_gate.arrivals(1);
    net.set_thread_starter(no_thread);
    assert!(refused_a_thread(net.fire_with(own, limited(8))));
    net.set_thread_starter(a_thread);
    assert!(
        refused_a_thread(net.fire_with(own, limited(8))),
        "the system would start a thread now, and the refusal stands"
    );
    assert!(net.is_waiting_for_thread(own));
    assert_eq!(net.step_with(limited(8)).unwrap(), []);
    let inner_waits = inside(&mut net, desk, |inner| {
        (
            inner.is_waiting_for_thread(work),
            refused_a_thread(inner.fire_with(work, limited(8))),
        )
    });
    assert_eq!(inner_waits, (true, true), "the net inside waits too");

    work_gate.open();
    inside(&mut net, desk, |inner| inner.wait(&[working])).unwrap();
    assert!(
        !net.is_waiting_for_thread(own),
        "Work's share was given back"
    );
    let owned = net.fire_with(own, waited(8)).unwrap().expect("named");
    assert!(landed(&owned));

    let Refusing {
        mut net,
        desk,
        own,
        work,
        own_gate,
        work_gate,
        ..
    } = refusing();
    work_gate.open();
    let owning = net.fire_with(own, limited(8)).unwrap().expect("named");
    own_gate.arrivals(1);
    let inner_waits = inside(&mut net, desk, |inner| {
        inner.set_thread_starter(no_thread);
        let first = refused_a_thread(inner.fire_with(work, limited(8)));
        inner.set_thread_starter(a_thread);
        (
            first,
            refused_a_thread(inner.fire_with(work, limited(8))),
            inner.is_waiting_for_thread(work),
        )
    });
    assert_eq!(
        inner_waits,
        (true, true, true),
        "refused inside, while Own counts around it, and the refusal stands"
    );
    assert!(net.is_waiting_for_thread(own), "the net around waits too");
    assert!(refused_a_thread(net.fire_with(own, limited(8))));

    own_gate.open();
    net.wait(&[owning]).unwrap();
    let worked = inside(&mut net, desk, |inner| {
        assert!(
            !inner.is_waiting_for_thread(work),
            "Own's share was given back"
        );
        inner.fire_with(work, waited(8)).unwrap().expect("named")
    });
    assert!(landed(&worked));
}

/// A run judges by the tree's refusal too: a thread the system refused a
/// call before the run, while `Work` counts in the net at `Desk`, holds
/// `Own` back in the run, though the run's own workers would start, until
/// the run lands `Work`.
#[test]
fn a_run_waits_for_a_thread_the_system_refused_until_a_share_is_given_back() {
    let Refusing {
        mut net,
        desk,
        own,
        work,
        out,
        own_gate,
        work_gate,
    } = refusing();
    own_gate.open();
    inside(&mut net, desk, |inner| {
        inner.fire_with(work, limited(8)).unwrap().expect("named")
    });
    work_gate.arrivals(1);
    net.set_thread_starter(no_thread);
    assert!(refused_a_thread(net.fire_with(own, limited(8))));
    net.set_thread_starter(a_thread);

    let signal = RunSignal::new();
    let _deadline = Deadline::on(&signal);
    let stop = signal.clone();
    let mut launched = Vec::new();
    drivers::run_indefinitely(
        &mut net,
        Mode::ConcurrentWith {
            threads: NonZeroUsize::new(8).unwrap(),
        },
        None,
        &signal,
        |net| {
            // Called once before the first round, then at the end of each.
            launched.push(net.transition_counts(own).launched);
            if launched.len() == 2 {
                work_gate.open();
            }
            if net.count(out.id()) == 2 {
                stop.stop();
            }
        },
    )
    .unwrap();
    assert_eq!(
        launched.get(1),
        Some(&0),
        "the first round launched no Own while the refusal stood: {launched:?}"
    );
    assert_eq!(net.count(out.id()), 2, "Own launched once Work landed");
}

/// The return of an abandoned function, told, gives its share back, and so
/// lifts a thread the system refused while that share alone counted.
/// `Work`'s function, abandoned in the net around, has returned, its return
/// not yet told: a fire of `Rest` in the net at `Desk`, lent by a scope,
/// which reaches no net around it, is refused a thread, and again once the
/// system would give one; a catch-up of the net around tells the return,
/// and `Rest` launches.
#[test]
fn a_return_told_lifts_a_thread_the_system_refused() {
    let Home {
        mut net,
        desk,
        work,
        rest,
        gate,
        ..
    } = home();
    net.fire_with(work, limited(8)).unwrap().expect("named");
    let returns = Returns::of(&mut net);
    gate.arrivals(1);
    net.cancel_in_flight();
    gate.open();
    returns.next();
    assert_eq!(net.threads_in_use(), one_at(1), "its return not yet told");

    let refused = inside(&mut net, desk, |inner| {
        inner.set_thread_starter(no_thread);
        let first = refused_a_thread(inner.fire_with(rest, limited(8)));
        inner.set_thread_starter(a_thread);
        (first, refused_a_thread(inner.fire_with(rest, limited(8))))
    });
    assert_eq!(refused, (true, true));
    assert!(net.thread_refused());

    net.catch_up().unwrap();
    assert!(net.threads_in_use().is_empty(), "the return told");
    assert!(!net.thread_refused());
    let launched = inside(&mut net, desk, |inner| {
        inner.fire_with(rest, waited(8)).unwrap().expect("named")
    });
    assert!(landed(&launched));
}
