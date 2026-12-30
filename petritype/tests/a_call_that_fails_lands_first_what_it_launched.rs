//! A step, a fire or a launch that fails lands, before its error goes on,
//! what it launched in the call whose function has returned: an inline
//! firing, and a firing whose function on a thread or whose async function
//! has returned, a try due that the call launched among them. It waits for
//! no function still running and launches nothing more, as a run's round
//! does that meets a failure (`rules/firing.md` 2). Each firing it launched
//! that failed is read from the net, `Net::failed_beside_call_error`. An
//! observer's failure as one lands, and a key that fails as the landing
//! changes a net a token carries, are logged beside the call's own, which
//! goes on.
//!
//! `Ship` takes a parcel from `Parcels` (1, then 2) and puts it in
//! `Shipped`, two firings at once; the function a test fails panics for
//! parcel 2, after the first firing has launched. Each function records its
//! calls in order. No test waits by time: the function that fails first
//! waits to hear that a function on a thread has returned, or that function
//! waits at a gate; and an async function runs to its end as its task is
//! handed its job ([`AtOnce`]).

use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Wake, Waker};
use std::time::{Duration, SystemTime};

use petritype::control::Value;
use petritype::drivers::{self, DriverError, Limits, Mode};
use petritype::priority::{Offered, Selector};
use petritype::{
    BindingFunction, Candidates, Clock, Event, Filter, FiringId, FiringTask, Guard, Inside, Launch,
    Lent, Loan, ManualTime, Net, NetBuilder, NetError, Observing, PathStep, PlaceRef, Priority,
    Spawner, TakeArc, Timing, TransitionId,
};

use crate::support;
use support::gate::{Gate, Returns};

/// What a net's functions were asked, in order.
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<String>>>);

impl Asked {
    fn note(&self, call: String) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(call);
    }

    fn calls(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// Which of `Ship`'s functions, or the net's selector, panics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fails {
    Guard,
    Filter,
    BindingFunction,
    Priority,
    Selector,
}

const FAILS: [Fails; 5] = [
    Fails::Guard,
    Fails::Filter,
    Fails::BindingFunction,
    Fails::Priority,
    Fails::Selector,
];

impl Fails {
    /// What it panics with.
    fn words(self) -> String {
        format!("{self:?} fails for parcel 2")
    }

    /// What a step asks and calls, in order: nothing more is asked or
    /// launched after the failure. The Python library's twin records the
    /// same.
    fn asked(self) -> [&'static str; 3] {
        match self {
            Fails::Guard => ["guard(1)", "ship(1)", "guard(2)"],
            Fails::Filter => ["filter(1)", "ship(1)", "filter(2)"],
            Fails::BindingFunction => ["pick([1, 2])", "ship(1)", "pick([2])"],
            Fails::Priority => ["priority(1)", "ship(1)", "priority(2)"],
            Fails::Selector => [
                "choose([\"Ship\", \"Pallet\"])",
                "ship(1)",
                "choose([\"Ship\"])",
            ],
        }
    }
}

/// What the function that fails does before it panics: nothing, unless a
/// test says otherwise.
#[derive(Clone, Default)]
struct First(Arc<Mutex<Option<Act>>>);

type Act = Box<dyn Fn() + Send>;

impl First {
    fn does(&self, act: impl Fn() + Send + 'static) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(act));
    }

    fn run(&self) {
        if let Some(act) = &*self.0.lock().unwrap_or_else(PoisonError::into_inner) {
            act();
        }
    }
}

/// How `Ship`'s function runs.
#[derive(Clone)]
enum Runs {
    Inline,
    /// On a thread, passing the gate before it returns.
    OnAThread(Gate),
    Async,
}

/// A closure as `pick`.
fn picking<F>(f: F) -> F
where
    F: for<'a> Fn(Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)>,
{
    f
}

/// `Parcels`, `Shipped` and `Ship`, declared in `b`.
#[derive(Clone, Copy)]
struct Shipping {
    parcels: PlaceRef<u32>,
    shipped: PlaceRef<u32>,
    ship: TransitionId,
}

/// The parcels of [`shipping`].
struct Parcels<'a> {
    held: &'a [u32],
    /// The one the function that fails panics for.
    at: u32,
    /// Those `Ship`'s transition function fails for.
    broken: &'a [u32],
}

impl<'a, const N: usize> From<&'a [u32; N]> for Parcels<'a> {
    fn from(held: &'a [u32; N]) -> Parcels<'a> {
        Parcels {
            held,
            at: 2,
            broken: &[],
        }
    }
}

/// `Parcels`, holding `parcels`, `-(Ship)-> Shipped`, as many at once as
/// there are, two or more, with the function `fails` names, which panics for
/// parcel 2, or the one `parcels` says, once it has done `first`.
fn shipping<'a>(
    b: &mut NetBuilder,
    fails: Fails,
    parcels: impl Into<Parcels<'a>>,
    runs: Runs,
    (asked, first): (&Asked, &First),
) -> Shipping {
    let Parcels {
        held: parcels,
        at,
        broken,
    } = parcels.into();
    let broken = broken.to_vec();
    let shipped_or_not = move |parcel: u32| {
        if broken.contains(&parcel) {
            return Err(std::io::Error::other(format!("parcel {parcel} broke")));
        }
        Ok((parcel,))
    };
    let fail = {
        let first = first.clone();
        move |kind: Fails, parcel: u32| {
            if fails == kind && parcel == at {
                first.run();
                panic!("{}", kind.words());
            }
        }
    };
    let place = b.place::<u32>("Parcels");
    let shipped = b.place::<u32>("Shipped");
    b.seed(place, parcels.iter().copied());
    let arc = if fails == Fails::Filter {
        let (asked, fail) = (asked.clone(), fail.clone());
        TakeArc::new(place)
            .filter(Filter::function("accepts", move |parcel: &u32| {
                asked.note(format!("filter({parcel})"));
                fail(Fails::Filter, *parcel);
                true
            }))
            .named("parcel")
    } else {
        TakeArc::new(place).named("parcel")
    };
    let called = asked.clone();
    let inline = matches!(runs, Runs::Inline);
    let mut ship = match runs {
        Runs::Async => b.transition_async(
            "Ship",
            (arc,),
            (shipped.named("shipped"),),
            move |parcel: Loan<u32>| {
                called.note(format!("ship({})", *parcel));
                let done = shipped_or_not(*parcel);
                async move { done }
            },
        ),
        Runs::Inline => b.transition(
            "Ship",
            (arc,),
            (shipped.named("shipped"),),
            move |parcel: Lent<u32>| {
                called.note(format!("ship({})", *parcel));
                shipped_or_not(*parcel)
            },
        ),
        Runs::OnAThread(gate) => b.transition(
            "Ship",
            (arc,),
            (shipped.named("shipped"),),
            move |parcel: Lent<u32>| {
                called.note(format!("ship({})", *parcel));
                gate.pass();
                shipped_or_not(*parcel)
            },
        ),
    };
    ship.auto_concurrency(parcels.len().max(2) as u32);
    if inline {
        ship.inline();
    }
    let noted = asked.clone();
    match fails {
        Fails::Guard => {
            let fail = fail.clone();
            ship.guard(Guard::function(
                "guard",
                ("parcel",),
                move |parcel: &u32| {
                    noted.note(format!("guard({parcel})"));
                    fail(Fails::Guard, *parcel);
                    true
                },
            ));
        }
        Fails::Priority => {
            let fail = fail.clone();
            ship.priority(Priority::function(
                "urgency",
                ("parcel",),
                move |parcel: &u32| {
                    noted.note(format!("priority({parcel})"));
                    fail(Fails::Priority, *parcel);
                    1.0
                },
            ));
        }
        Fails::BindingFunction => {
            let fail = fail.clone();
            ship.binding_function(BindingFunction::function(
                "pick",
                ("parcel",),
                ("parcel",),
                picking(move |parcels| {
                    noted.note(format!("pick({:?})", parcels.to_vec()));
                    fail(Fails::BindingFunction, *parcels[0]);
                    Some((vec![parcels[0]],))
                }),
            ));
        }
        Fails::Filter | Fails::Selector => {}
    }
    let ship = ship.id();
    if fails == Fails::Selector {
        takes_two(b, place);
        let noted = asked.clone();
        b.selector(Selector::function(
            "choose",
            (),
            move |offered: &[Offered]| {
                let names: Vec<&str> = offered.iter().map(|each| each.name).collect();
                noted.note(format!("choose({names:?})"));
                // Once a parcel is gone, there is no pallet to offer.
                fail(Fails::Selector, if offered.len() == 1 { 2 } else { 1 });
                offered.first().map(|each| each.transition)
            },
        ));
    }
    Shipping {
        parcels: place,
        shipped,
        ship,
    }
}

/// `Pallet`, which takes two of `parcels` at once: of two parcels, it is
/// offered beside `Ship` until one is shipped, so that a selector is asked
/// again after that launch.
fn takes_two(b: &mut NetBuilder, parcels: PlaceRef<u32>) {
    let pair = TakeArc::new(parcels).list_of(2).named("pair");
    b.transition("Pallet", (pair,), (), |_: Vec<Lent<u32>>| {});
}

/// The net of [`shipping`] alone, its parcels 1 and 2, its events kept.
fn harbour(fails: Fails, runs: Runs, (asked, first): (&Asked, &First)) -> (Net, Shipping) {
    let mut b = NetBuilder::new();
    let at = shipping(&mut b, fails, &[1, 2], runs, (asked, first));
    (made(b), at)
}

/// The net `b` declares, its events kept, checking nothing it keeps: that
/// check asks the functions too.
fn made(mut b: NetBuilder) -> Net {
    b.exposed();
    let mut net = b.build().expect("the net builds");
    net.record_events(true);
    net.check_kept_answers(false);
    net
}

fn values(net: &Net, place: PlaceRef<u32>) -> Vec<u32> {
    net.tokens(place.id())
        .map(|(id, _)| *net.token::<u32>(place.id(), id).expect("its value"))
        .collect()
}

/// The kinds of the events `net` told since the last look, in order.
fn kinds(net: &mut Net) -> Vec<&'static str> {
    net.drain_events()
        .map(|event| match event {
            Event::Launched { .. } => "launched",
            Event::Landed { .. } => "landed",
            Event::Failed { .. } => "failed",
            Event::TryFailed { .. } => "try failed",
            Event::TryLaunched { .. } => "try launched",
            other => panic!("not looked for: {other:?}"),
        })
        .collect()
}

/// The words `call` failed with: its error's, or those of its panic.
fn failed_with<R>(call: impl FnOnce() -> Result<R, NetError>) -> String {
    match catch_unwind(AssertUnwindSafe(call)) {
        Ok(Ok(_)) => panic!("the call did not fail"),
        Ok(Err(error)) => error.to_string(),
        Err(payload) => payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|&said| said.to_owned()))
            .expect("a panic of words"),
    }
}

/// Has the function that fails wait first until a function `net` launched
/// has returned, its result with the net.
fn once_one_has_returned(net: &mut Net, first: &First) {
    let returns = Returns::of(net);
    first.does(move || returns.next());
}

/// An executor that polls each task on the thread that wakes it: an async
/// function runs to its end as its launch hands the task its job, and has
/// returned before the call goes on.
struct AtOnce(Mutex<Option<FiringTask>>);

impl AtOnce {
    fn spawner() -> Spawner {
        Spawner::on_own_threads(|task| {
            Arc::new(AtOnce(Mutex::new(Some(task)))).wake();
            Ok(())
        })
    }
}

impl Wake for AtOnce {
    fn wake(self: Arc<Self>) {
        let taken = self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
        let Some(mut task) = taken else {
            return;
        };
        let waker = Waker::from(Arc::clone(&self));
        if Pin::new(&mut task)
            .poll(&mut Context::from_waker(&waker))
            .is_pending()
        {
            *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(task);
        }
    }
}

// ----- a step ----------------------------------------------------------------

#[test]
fn a_step_lands_its_inline_firing_then_goes_on_with_the_failure() {
    for fails in FAILS {
        let asked = Asked::default();
        let (mut net, at) = harbour(fails, Runs::Inline, (&asked, &First::default()));
        assert_eq!(failed_with(|| net.step()), fails.words());
        assert_eq!(asked.calls(), fails.asked(), "{fails:?}");
        assert_eq!(
            (values(&net, at.parcels), values(&net, at.shipped)),
            (vec![2], vec![1]),
            "{fails:?}"
        );
        assert_eq!(kinds(&mut net), ["launched", "landed"], "{fails:?}");
    }
}

/// A choice that cannot be made is an error rather than a panic: the
/// selector declines once `Ship` is offered alone.
#[test]
fn a_step_whose_selector_declines_lands_first_what_it_launched() {
    let asked = Asked::default();
    let mut b = NetBuilder::new();
    let at = shipping(
        &mut b,
        Fails::Guard,
        &[1, 3],
        Runs::OnAThread(Gate::opened()),
        (&asked, &First::default()),
    );
    let returns: Arc<Mutex<Option<Returns>>> = Arc::default();
    let heard = Arc::clone(&returns);
    takes_two(&mut b, at.parcels);
    b.selector(Selector::function(
        "one",
        (),
        move |offered: &[Offered]| {
            if offered.len() == 1 {
                let heard = heard.lock().unwrap_or_else(PoisonError::into_inner);
                heard.as_ref().expect("the net tells").next();
                return None;
            }
            offered.first().map(|each| each.transition)
        },
    ));
    let mut net = made(b);
    *returns.lock().unwrap_or_else(PoisonError::into_inner) = Some(Returns::of(&mut net));
    assert!(matches!(net.step(), Err(NetError::SelectionFailed(_))));
    assert_eq!(values(&net, at.shipped), [1]);
    assert_eq!(kinds(&mut net), ["launched", "landed"]);
}

#[test]
fn a_step_lands_a_firing_whose_function_on_a_thread_has_returned() {
    let (asked, first) = (Asked::default(), First::default());
    let runs = Runs::OnAThread(Gate::opened());
    let (mut net, at) = harbour(Fails::Guard, runs, (&asked, &first));
    once_one_has_returned(&mut net, &first);
    assert_eq!(failed_with(|| net.step()), Fails::Guard.words());
    // Its thread and the step's record in either order.
    let mut calls = asked.calls();
    calls.sort_unstable();
    assert_eq!(calls, ["guard(1)", "guard(2)", "ship(1)"]);
    assert_eq!(values(&net, at.shipped), [1]);
    assert_eq!(kinds(&mut net), ["launched", "landed"]);
}

#[test]
fn a_step_lands_a_firing_whose_async_function_has_returned() {
    let asked = Asked::default();
    let (mut net, at) = harbour(Fails::Guard, Runs::Async, (&asked, &First::default()));
    net.set_spawner(AtOnce::spawner())
        .expect("the outermost net");
    assert_eq!(failed_with(|| net.step()), Fails::Guard.words());
    assert_eq!(values(&net, at.shipped), [1]);
    assert_eq!(kinds(&mut net), ["launched", "landed"]);
}

#[test]
fn what_a_step_launched_lands_in_launch_order() {
    let asked = Asked::default();
    let mut b = NetBuilder::new();
    let jobs = b.place::<u32>("Jobs");
    b.seed(jobs, [9]);
    let note = b
        .transition_async(
            "Note",
            (TakeArc::new(jobs).named("job"),),
            (),
            |_: Loan<u32>| async {},
        )
        .id();
    let first = First::default();
    let runs = Runs::Inline;
    let at = shipping(&mut b, Fails::Guard, &[1, 2], runs, (&asked, &first));
    let mut net = made(b);
    net.set_spawner(AtOnce::spawner())
        .expect("the outermost net");
    assert_eq!(failed_with(|| net.step()), Fails::Guard.words());
    let landed: Vec<TransitionId> = net
        .drain_events()
        .filter_map(|event| match event {
            Event::Landed { transition, .. } => Some(transition),
            _ => None,
        })
        .collect();
    assert_eq!(landed, [note, at.ship], "async, then inline");
}

#[test]
fn a_step_waits_for_no_function_still_running() {
    let gate = Gate::new();
    let asked = Asked::default();
    let runs = Runs::OnAThread(gate.clone());
    let (mut net, at) = harbour(Fails::Guard, runs, (&asked, &First::default()));
    let returns = Returns::of(&mut net);
    assert_eq!(failed_with(|| net.step()), Fails::Guard.words());
    assert_eq!(net.in_flight(), [at.ship], "still in flight");
    assert_eq!(kinds(&mut net), ["launched"]);
    gate.open();
    returns.next();
    net.catch_up().unwrap();
    assert_eq!(values(&net, at.shipped), [1], "the next call lands it");
}

/// It ends nothing it did not launch: a firing of an earlier call that runs
/// out of time meanwhile is left to the next call that lands.
#[test]
fn a_step_that_fails_leaves_what_an_earlier_call_launched() {
    let (asked, first, gate) = (Asked::default(), First::default(), Gate::new());
    let hand = ManualTime::new(SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000));
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let jobs = b.place::<u32>("Jobs");
    b.seed(jobs, [9]);
    let held = gate.clone();
    let slow = b
        .transition(
            "Slow",
            (TakeArc::new(jobs).named("job"),),
            (),
            move |_: Lent<u32>| held.pass(),
        )
        .real_time_limit(Duration::from_secs(5))
        .id();
    let at = shipping(
        &mut b,
        Fails::Guard,
        &[1, 2],
        Runs::Inline,
        (&asked, &first),
    );
    let mut net = made(b);
    net.fire(slow).expect("Slow launches");
    gate.arrivals(1);
    first.does(move || hand.move_on(Duration::from_secs(10)));
    assert_eq!(failed_with(|| net.step()), Fails::Guard.words());
    assert_eq!(values(&net, at.shipped), [1]);
    assert_eq!(net.in_flight(), [slow]);
    assert_eq!(kinds(&mut net), ["launched", "launched", "landed"]);
    net.catch_up().unwrap();
    assert_eq!(kinds(&mut net), ["failed"], "out of time");
    gate.open();
}

// ----- a firing that fails ------------------------------------------------------

/// What `net` tells of the firings that failed beside its last call's own
/// failure: each by its message.
fn beside(net: &Net) -> Vec<String> {
    net.failed_beside_call_error()
        .iter()
        .map(ToString::to_string)
        .collect()
}

/// What [`beside`] tells of `Ship`'s firing for `parcel`.
fn broke(at: Shipping, parcel: u32) -> String {
    format!(
        "transition \"Ship\" ({:?}) failed: parcel {parcel} broke",
        at.ship
    )
}

/// A firing the call launched that fails as it lands, inline, on a thread or
/// async, is told beside the call's own failure, whose caller gets no
/// handle, with its cause; and only until the net's next call.
#[test]
fn a_firing_that_fails_as_the_failing_step_lands_it_is_told_beside_its_failure() {
    for runs in [Runs::Inline, Runs::OnAThread(Gate::opened()), Runs::Async] {
        let (asked, first) = (Asked::default(), First::default());
        let mut b = NetBuilder::new();
        let parcels = Parcels {
            held: &[1, 2],
            at: 2,
            broken: &[1],
        };
        let threaded = matches!(runs, Runs::OnAThread(_));
        let at = shipping(&mut b, Fails::Guard, parcels, runs, (&asked, &first));
        let mut net = made(b);
        net.set_spawner(AtOnce::spawner())
            .expect("the outermost net");
        if threaded {
            once_one_has_returned(&mut net, &first);
        }
        assert!(beside(&net).is_empty(), "no call has failed");
        assert_eq!(failed_with(|| net.step()), Fails::Guard.words());
        assert_eq!(beside(&net), [broke(at, 1)]);
        let failed = &net.failed_beside_call_error()[0];
        assert_eq!(failed.error.to_string(), "parcel 1 broke");
        let mut calls = asked.calls();
        calls.sort_unstable();
        assert_eq!(calls, ["guard(1)", "guard(2)", "ship(1)"], "nothing more");
        assert_eq!(values(&net, at.parcels), [1, 2]);
        assert_eq!(kinds(&mut net), ["launched", "failed"]);
        net.switch_off(at.ship).expect("Ship is there");
        net.step().expect("nothing to launch");
        assert!(beside(&net).is_empty(), "the last call did not fail");
    }
}

/// Each of several is told, in launch order, and the one that landed is not.
#[test]
fn each_firing_that_failed_is_told_in_launch_order() {
    let asked = Asked::default();
    let mut b = NetBuilder::new();
    let parcels = Parcels {
        held: &[1, 2, 3, 4],
        at: 4,
        broken: &[1, 3],
    };
    let with = (&asked, &First::default());
    let at = shipping(&mut b, Fails::Guard, parcels, Runs::Inline, with);
    let mut net = made(b);
    failed_with(|| net.step());
    assert_eq!(beside(&net), [broke(at, 1), broke(at, 3)]);
    assert_eq!(values(&net, at.parcels), [1, 3, 4]);
    assert_eq!(values(&net, at.shipped), [2]);
}

/// A firing that failed before the call met its own failure is told too: an
/// observer fails as the launch is told, and the firing, inline, fails as it
/// lands, before the observer's failure leaves the call.
#[test]
fn a_firing_that_failed_before_the_call_met_its_failure_is_told_too() {
    for act in ["step", "fire", "named fire"] {
        let asked = Asked::default();
        let mut b = NetBuilder::new();
        let parcels = Parcels {
            held: &[1],
            at: 2,
            broken: &[1],
        };
        let with = (&asked, &First::default());
        let at = shipping(&mut b, Fails::Guard, parcels, Runs::Inline, with);
        let mut net = made(b);
        net.observe_with(
            |event, _, _| assert!(!matches!(event, Event::Launched { .. }), "seen Launched"),
            STOPS,
        );
        let words = failed_with(|| match act {
            "step" => net.step().map(drop),
            "fire" => net.fire(None).map(drop),
            _ => net.fire(at.ship).map(drop),
        });
        assert_eq!(words, "seen Launched", "{act}");
        assert_eq!(beside(&net), [broke(at, 1)], "{act}");
    }
}

/// So is one an unnamed fire launched in a net inside, its way told from the
/// net the call was made on.
#[test]
fn a_firing_inside_that_failed_is_told_with_its_way() {
    let asked = Asked::default();
    let mut inner = NetBuilder::new();
    let parcels = Parcels {
        held: &[1],
        at: 2,
        broken: &[1],
    };
    let with = (&asked, &First::default());
    shipping(&mut inner, Fails::Guard, parcels, Runs::Inline, with);
    let mut b = NetBuilder::new();
    let place = b.subnet_place("Harbour", made(inner));
    let mut net = made(b);
    net.subnet_scope(place.id(), |harbour| {
        harbour.observe_with(
            |event, _, _| assert!(!matches!(event, Event::Launched { .. }), "seen Launched"),
            STOPS,
        );
    })
    .expect("the subnet is there");
    assert_eq!(failed_with(|| net.fire(None)), "seen Launched");
    let [failed] = net.failed_beside_call_error() else {
        panic!("one: {:?}", beside(&net));
    };
    assert_eq!(failed.path, [PathStep::Subnet { place: place.id() }]);
    assert_eq!(failed.nested_ids.len(), 1);
    let said = failed.to_string();
    assert!(
        said.contains("Harbour") && said.ends_with("failed: parcel 1 broke"),
        "{said}"
    );
}

/// A call that ends well has none to tell, a firing of its own that failed
/// told by its handle.
#[test]
fn a_call_that_ends_well_tells_none() {
    let asked = Asked::default();
    let mut b = NetBuilder::new();
    let parcels = Parcels {
        held: &[1],
        at: 2,
        broken: &[1],
    };
    let with = (&asked, &First::default());
    shipping(&mut b, Fails::Guard, parcels, Runs::Inline, with);
    let mut net = made(b);
    let firing = net.fire(None).expect("a choice").expect("Ship");
    assert!(firing.outcome().is_some_and(|outcome| !outcome.landed()));
    assert!(beside(&net).is_empty());
}

/// A run ends with the first firing that failed in its tree, and each other is told
/// beside that error, whoever launched it, until the next run.
#[test]
fn a_run_that_fails_tells_each_other_firing_that_failed_while_it_went() {
    for mode in [Mode::Concurrent, Mode::Sequential] {
        let (asked, gate) = (Asked::default(), Gate::new());
        let shipping_of = |b: &mut NetBuilder, held: &[u32; 2]| {
            let parcels = Parcels {
                held,
                at: 0,
                broken: held,
            };
            let runs = Runs::OnAThread(gate.clone());
            shipping(b, Fails::Guard, parcels, runs, (&asked, &First::default()))
        };
        let mut inner = NetBuilder::new();
        let inside = shipping_of(&mut inner, &[3, 4]);
        let mut b = NetBuilder::new();
        let harbour = b.subnet_place("Harbour", made(inner)).id();
        let at = shipping_of(&mut b, &[1, 2]);
        let mut net = made(b);
        let returns = Returns::of(&mut net);
        assert_eq!(net.step().unwrap().len(), 2);
        let launched = net.subnet_scope(harbour, |harbour| harbour.step().unwrap().len());
        assert_eq!(launched.unwrap(), 2);
        gate.open();
        returns.take(4);

        match drivers::run(&mut net, mode, Limits::default()) {
            Err(DriverError::FiringFailed { error, .. }) => {
                assert_eq!(error.to_string(), broke(at, 1), "{mode:?}");
            }
            other => panic!("{mode:?}: parcel 1 broke, not {other:?}"),
        }
        let told = net.failed_beside_call_error();
        let words: Vec<_> = told.iter().map(|each| each.error.to_string()).collect();
        assert_eq!(
            words,
            ["parcel 2 broke", "parcel 3 broke", "parcel 4 broke"],
            "{mode:?}"
        );
        let to_harbour = [PathStep::Subnet { place: harbour }];
        assert_eq!(told[0].path, [], "{mode:?}");
        assert_eq!(told[1].path, to_harbour, "{mode:?}");
        assert!(told[1].to_string().contains("Harbour"), "{}", told[1]);

        let refused = Limits {
            until: Some(SystemTime::UNIX_EPOCH),
            ..Limits::default()
        };
        assert!(matches!(
            drivers::run(&mut net, mode, refused),
            Err(DriverError::BeforeNow { .. })
        ));
        assert!(beside(&net).is_empty(), "{mode:?}: it launched nothing");
        net.switch_off(at.ship).unwrap();
        (net.subnet_scope(harbour, |harbour| harbour.switch_off(inside.ship))
            .unwrap())
        .unwrap();
        drivers::run(&mut net, mode, Limits::default()).unwrap();
        assert!(beside(&net).is_empty(), "{mode:?}: it did not fail");
    }
}

// ----- a landing that fails -----------------------------------------------------

/// How an observer that ends the call it is told in is attached.
const STOPS: Observing = Observing {
    inside: Inside::Yes,
    stop_on_failure: true,
};

/// The observer's failure at the landing is counted and its words kept, as
/// any is, the landing whole; the step's own goes on.
#[test]
fn where_an_observer_fails_as_it_lands_the_step_s_own_failure_goes_on() {
    let asked = Asked::default();
    let (mut net, at) = harbour(Fails::Guard, Runs::Inline, (&asked, &First::default()));
    net.observe_with(
        |event, _, _| assert!(!matches!(event, Event::Landed { .. }), "seen Landed"),
        STOPS,
    );
    assert_eq!(failed_with(|| net.step()), Fails::Guard.words());
    assert_eq!(net.observer_failures(), 1);
    let kept = net.last_observer_failure().expect("its words");
    assert!(kept.contains("seen Landed"), "{kept}");
    assert_eq!(values(&net, at.shipped), [1], "the landing is whole");
}

/// The step's net is carried by a token in `Depots`, whose key counts the
/// parcels shipped and fails once one is: only the landing changes that.
/// The key's failure is met as the call ends, beside the step's own, which
/// goes on; the token rests without keys.
#[test]
fn where_the_landing_fails_a_key_the_step_s_own_failure_goes_on() {
    let asked = Asked::default();
    let (depot, at) = harbour(Fails::Guard, Runs::Inline, (&asked, &First::default()));
    let mut b = NetBuilder::new();
    let depots = b.place_nested::<Net>("Depots");
    b.stepping(depots, petritype::Stepping::Passive);
    b.key(depots, "shipped", move |depot: &Net| {
        let shipped = depot.count(at.shipped.id()) as i64;
        assert_eq!(shipped, 0, "a depot that shipped is not counted");
        shipped
    });
    b.seed(depots, [depot]);
    let mut net = made(b);
    let (token, _) = net.tokens(depots.id()).next().expect("the depot");
    let keyed = |net: &Net| {
        let keys = net.keys(depots.id(), token).expect("the depot rests");
        keys.get("shipped").is_some()
    };
    assert!(keyed(&net));
    let words = failed_with(|| {
        net.nested_scope(depots.id(), token, |nets| nets[0].1.step())
            .expect("the depot is there")
    });
    assert_eq!(words, Fails::Guard.words());
    let depot = net.token::<Net>(depots.id(), token).expect("the depot");
    assert_eq!(values(depot, at.shipped), [1], "the landing stands");
    assert!(!keyed(&net), "it rests without keys");
    // Kept beside the call's own failure, for a program that tells it.
    let beside = net.take_keys_failed_beside().expect("the key's failure");
    assert_eq!((beside.key, beside.token), ("shipped", Some(token)));
    assert_eq!(net.take_keys_failed_beside(), None, "taken");
}

// ----- an observer that ends the call at a launch ---------------------------------

/// A step whose observer fails as it is told of a launch launches nothing
/// more, lands what it launched and goes on with that failure.
#[test]
fn an_observer_that_fails_at_a_launch_ends_the_step_there() {
    let asked = Asked::default();
    let mut b = NetBuilder::new();
    let at = shipping(
        &mut b,
        Fails::Guard,
        &[1, 3],
        Runs::Inline,
        (&asked, &First::default()),
    );
    let mut net = made(b);
    net.observe_with(
        |event, _, _| assert!(!matches!(event, Event::Launched { .. }), "seen Launched"),
        STOPS,
    );
    assert_eq!(failed_with(|| net.step()), "seen Launched");
    assert_eq!(asked.calls(), ["guard(1)", "ship(1)"]);
    assert_eq!(
        (values(&net, at.parcels), values(&net, at.shipped)),
        (vec![3], vec![1])
    );
    assert_eq!(kinds(&mut net), ["launched", "landed"]);
}

/// So does a fire, by name or not, and a launch, of a function that has
/// returned by then.
#[test]
fn a_fire_or_a_launch_an_observer_ends_lands_its_own_firing_once_returned() {
    for act in ["fire", "named fire", "launch"] {
        let mut b = NetBuilder::new();
        let parcels = b.place::<u32>("Parcels");
        let shipped = b.place::<u32>("Shipped");
        b.seed(parcels, [1]);
        let mut ship = b.transition_async(
            "Ship",
            (TakeArc::new(parcels).named("parcel"),),
            (shipped.named("shipped"),),
            |parcel: Loan<u32>| async move { (*parcel,) },
        );
        if act == "launch" {
            ship.waits_for_launch();
        }
        let ship = ship.id();
        let mut net = made(b);
        net.set_spawner(AtOnce::spawner())
            .expect("the outermost net");
        if act == "launch" {
            net.fire(ship).expect("Ship is reserved");
        }
        net.observe_with(
            |event, _, _| assert!(!matches!(event, Event::Launched { .. }), "seen Launched"),
            STOPS,
        );
        let words = failed_with(|| match act {
            "fire" => net.fire(None).map(drop),
            "named fire" => net.fire(ship).map(drop),
            _ => net.launch(ship, Value::None).map(drop),
        });
        assert_eq!(words, "seen Launched", "{act}");
        assert_eq!(values(&net, shipped), [1], "{act}");
    }
}

// ----- a try due that the call launched -------------------------------------------

/// `Orders -(Charge)-> Paid`, `Charge` async, one order, of two tries, the
/// next due at once; its first `declined` tries fail. A failure switches it
/// off.
fn charging(b: &mut NetBuilder, declined: u32) -> (TransitionId, PlaceRef<u32>) {
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    b.seed(orders, [7]);
    let tries = Arc::new(Mutex::new(0));
    let charge = b
        .transition_async(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (paid.named("paid"),),
            move |order: Loan<u32>| {
                let tries = Arc::clone(&tries);
                async move {
                    let mut tries = tries.lock().unwrap_or_else(PoisonError::into_inner);
                    *tries += 1;
                    if *tries <= declined {
                        return Err(std::io::Error::other("declined"));
                    }
                    Ok((*order,))
                }
            },
        )
        .tries(2)
        .wait_between_tries(Timing::after(Duration::ZERO))
        .switched_off_when_failed(true)
        .id();
    (charge, paid)
}

/// A call launches the tries due before anything new: a try whose function
/// has returned when the call fails lands first. `Charge`'s first try,
/// launched by a fire before, has failed; the call lands that, launches its
/// next try, which returns, and then fails: by `Ship`'s guard for a step
/// and the fires, and for a launch by a firing that is not reserved.
#[test]
fn a_try_due_that_the_call_launched_lands_before_the_error_goes_on() {
    for act in ["step", "fire", "fire told", "named fire", "launch"] {
        let asked = Asked::default();
        let mut b = NetBuilder::new();
        let at = shipping(
            &mut b,
            Fails::Guard,
            &[2],
            Runs::Inline,
            (&asked, &First::default()),
        );
        let (charge, paid) = charging(&mut b, 1);
        let mut net = made(b);
        net.set_spawner(AtOnce::spawner())
            .expect("the outermost net");
        let first = net.fire(charge).expect("Charge launches").expect("named");
        assert!(first.outcome().is_none(), "{act}: not landed yet");
        let words = failed_with(|| match act {
            "step" => net.step().map(drop),
            "fire" => net.fire(None).map(drop),
            "fire told" => net
                .fire_choice_with(petritype::Launch::default(), |_, _| {})
                .map(drop),
            "named fire" => net.fire(at.ship).map(drop),
            _ => net.launch(FiringId::new(99), Value::None).map(drop),
        });
        if act == "launch" {
            assert!(words.contains("reserved"), "{words}");
        } else {
            assert_eq!(words, Fails::Guard.words(), "{act}");
        }
        assert_eq!(values(&net, paid), [7], "{act}: the try landed");
        assert_eq!(
            kinds(&mut net),
            ["launched", "try failed", "try launched", "landed"],
            "{act}"
        );
    }
}

/// A last try the call launched that fails is told beside the call's own
/// failure.
#[test]
fn a_last_try_the_call_launched_that_fails_is_told_beside_its_failure() {
    for act in ["step", "fire", "named fire", "launch"] {
        let asked = Asked::default();
        let mut b = NetBuilder::new();
        let with = (&asked, &First::default());
        let at = shipping(&mut b, Fails::Guard, &[2], Runs::Inline, with);
        let (charge, _) = charging(&mut b, 2);
        let mut net = made(b);
        net.set_spawner(AtOnce::spawner())
            .expect("the outermost net");
        net.fire(charge).expect("Charge launches").expect("named");
        failed_with(|| match act {
            "step" => net.step().map(drop),
            "fire" => net.fire(None).map(drop),
            "named fire" => net.fire(at.ship).map(drop),
            _ => net.launch(FiringId::new(99), Value::None).map(drop),
        });
        let told = beside(&net);
        assert_eq!(told.len(), 1, "{act}: {told:?}");
        assert!(told[0].contains("\"Charge\""), "{act}: {told:?}");
        assert!(told[0].ends_with("declined"), "{act}: {told:?}");
    }
}

/// `Charge` is in `Till`, a subnet: the unnamed fire of the net around
/// launches its try there, finds nothing else to fire inside, and meets the
/// failure of `Ship`'s guard in its own net. Where the try fails, its last,
/// and an observer of `Till` fails as it is told so, the landing is whole
/// all the same, `Charge` switched off by it, and the fire's own failure
/// goes on.
#[test]
fn a_try_in_a_net_inside_that_a_fire_launched_lands_before_the_error_goes_on() {
    for fails in [false, true] {
        let asked = Asked::default();
        let mut inner = NetBuilder::new();
        let (charge, paid) = charging(&mut inner, if fails { 2 } else { 1 });
        let till = made(inner);
        let mut b = NetBuilder::new();
        shipping(
            &mut b,
            Fails::Guard,
            &[2],
            Runs::Inline,
            (&asked, &First::default()),
        );
        let place = b.subnet_place("Till", till);
        let mut net = made(b);
        net.set_spawner(AtOnce::spawner())
            .expect("the outermost net");
        let charged = net
            .subnet_scope(place.id(), |till| {
                till.observe_with(
                    |event, _, _| assert!(!matches!(event, Event::Failed { .. }), "seen Failed"),
                    STOPS,
                );
                till.fire(charge)
            })
            .expect("the subnet is there")
            .expect("Charge launches")
            .expect("named");
        assert_eq!(failed_with(|| net.fire(None)), Fails::Guard.words());
        assert_eq!(asked.calls(), ["guard(2)"]);
        let outcome = charged.outcome().expect("the try ended the firing");
        assert_eq!(outcome.landed(), !fails);
        let told = net.failed_beside_call_error();
        assert_eq!(told.len(), usize::from(fails), "{told:?}");
        for failed in told {
            assert_eq!(failed.path, [PathStep::Subnet { place: place.id() }]);
        }
        let till = net.subnet(place.id()).expect("the subnet");
        assert_eq!(values(till, paid), if fails { vec![] } else { vec![7] });
        assert_eq!(till.is_switched_on(charge), !fails);
        assert_eq!(till.observer_failures(), u64::from(fails));
    }
}

/// An inline later try has ended as it launches, so nothing else tells the
/// caller, who gets no handle, that its firing failed for good: it is told
/// beside the call's own failure, once, also where two of its tries fail in
/// the one call. One that lands is not.
#[test]
fn an_inline_later_try_that_fails_for_good_is_told_beside_the_call_s_failure_once() {
    for act in ["step", "fire", "named fire", "launch"] {
        // How many tries `Charge` has, and how many of them are declined.
        for (tries, declined) in [(2, 1), (2, 2), (3, 3)] {
            let case = format!("{act}, {declined} of {tries} declined");
            let asked = Asked::default();
            let hand = ManualTime::new(SystemTime::UNIX_EPOCH);
            let mut b = NetBuilder::new();
            b.clock(Clock::real().source(hand.clone()));
            let with = (&asked, &First::default());
            let at = shipping(&mut b, Fails::Guard, &[2], Runs::Inline, with);
            let (charge, paid) = charging_inline(&mut b, tries, declined, Duration::from_secs(5));
            let mut net = made(b);
            let first = net.fire(charge).expect("Charge launches").expect("named");
            assert!(first.is_between_tries(), "{case}");
            kinds(&mut net);
            hand.move_on(Duration::from_secs(5));
            failed_with(|| match act {
                "step" => net.step().map(drop),
                "fire" => net.fire(None).map(drop),
                "named fire" => net.fire(at.ship).map(drop),
                _ => net.launch(FiringId::new(99), Value::None).map(drop),
            });
            let ended = first.outcome().expect("its last try ran in the call");
            assert_eq!(ended.landed(), declined < tries, "{case}");
            let told = beside(&net);
            if declined < tries {
                assert_eq!(told, [""; 0], "{case}");
                assert_eq!(values(&net, paid), [7], "{case}");
            } else {
                assert_eq!(
                    told,
                    [format!(
                        "transition \"Charge\" ({charge:?}) failed: declined"
                    )],
                    "{case}"
                );
            }
        }
    }
}

/// `Orders -(Charge)-> Paid`, `Charge` inline, one order, the first
/// `declined` of its `tries` declined: the second is due `after` its first
/// failed, and each later one at once.
fn charging_inline(
    b: &mut NetBuilder,
    tries: u32,
    declined: u32,
    after: Duration,
) -> (TransitionId, PlaceRef<u32>) {
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    b.seed(orders, [7]);
    let made = Mutex::new(0);
    let wait = Timing::wait_function("first_only", (), move |failed: SystemTime, tried: u32| {
        Some(if tried == 1 { failed + after } else { failed })
    });
    let charge = b
        .transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (paid.named("paid"),),
            move |order: Lent<u32>| {
                let mut made = made.lock().unwrap_or_else(PoisonError::into_inner);
                *made += 1;
                if *made <= declined {
                    return Err(std::io::Error::other("declined"));
                }
                Ok((*order,))
            },
        )
        .inline()
        .tries(tries)
        .wait_between_tries(wait)
        .id();
    (charge, paid)
}

/// So is one in a net inside, whose try the unnamed fire of the net around
/// launches and which an observer that ends the call hears fail: told once,
/// with its way.
#[test]
fn an_inline_later_try_in_a_net_inside_is_told_with_its_way_once() {
    for act in ["step", "fire"] {
        let hand = ManualTime::new(SystemTime::UNIX_EPOCH);
        let mut inner = NetBuilder::new();
        let (charge, _) = charging_inline(&mut inner, 2, 2, Duration::from_secs(5));
        let till = made(inner);
        let mut b = NetBuilder::new();
        b.clock(Clock::real().source(hand.clone()));
        let place = b.subnet_place("Till", till);
        let mut net = made(b);
        net.subnet_scope(place.id(), |till| {
            till.fire(charge).expect("Charge launches");
            till.observe_with(
                |event, _, _| assert!(!matches!(event, Event::Failed { .. }), "seen Failed"),
                STOPS,
            );
        })
        .expect("the subnet is there");
        hand.move_on(Duration::from_secs(5));
        let words = failed_with(|| match act {
            "step" => net.step().map(drop),
            _ => net.fire(None).map(drop),
        });
        assert_eq!(words, "seen Failed", "{act}");
        let [failed] = net.failed_beside_call_error() else {
            panic!("{act}, once: {:?}", beside(&net));
        };
        assert_eq!(failed.path, [PathStep::Subnet { place: place.id() }]);
        assert_eq!(failed.error.to_string(), "declined", "{act}");
    }
}

/// A catch-up, here and across the tree, a wait and a cancel launch the tries
/// due too: one of them that fails tells beside its failure each firing it
/// tried again that failed, as the calls that launch something new do. Each
/// fails as an observer does, told of the later try, and the cancel as it is
/// refused too. `Charge`'s last try, inline, is declined or not.
#[test]
fn a_call_that_launches_only_what_is_due_tells_each_firing_it_tried_that_failed() {
    let calls = [
        "catch-up",
        "deep catch-up",
        "wait",
        "cancel",
        "refused cancel",
        "waited fire",
    ];
    for call in calls {
        for declined in [1, 2] {
            let case = format!("{call}, {declined} of 2 declined");
            let hand = ManualTime::new(SystemTime::UNIX_EPOCH);
            let mut b = NetBuilder::new();
            b.clock(Clock::real().source(hand.clone()));
            let (charge, _) = charging_inline(&mut b, 2, declined, Duration::from_secs(5));
            let mut net = made(b);
            if call != "refused cancel" {
                net.observe_with(
                    |event, _, _| {
                        assert!(!matches!(event, Event::TryLaunched { .. }), "seen a try");
                    },
                    STOPS,
                );
            }
            let first = net.fire(charge).expect("Charge launches").expect("named");
            assert!(first.is_between_tries(), "{case}");
            hand.move_on(Duration::from_secs(5));
            let words = failed_with(|| match call {
                "catch-up" => net.catch_up().map(drop),
                "deep catch-up" => net.catch_up_deep().map(drop),
                "wait" => net.wait(std::slice::from_ref(&first)).map(drop),
                "waited fire" => net.fire_with(None, Launch::WAIT).map(drop),
                _ => net.cancel(FiringId::new(99)).map(drop),
            });
            assert_eq!(words == "seen a try", call != "refused cancel", "{case}");
            let ended = first.outcome().expect("its last try ran in the call");
            assert_eq!(ended.landed(), declined == 1, "{case}");
            let expected = if declined == 1 {
                vec![]
            } else {
                vec![format!(
                    "transition \"Charge\" ({charge:?}) failed: declined"
                )]
            };
            assert_eq!(beside(&net), expected, "{case}");
            net.catch_up().expect("nothing is due");
            assert!(
                beside(&net).is_empty(),
                "{case}: the last call did not fail"
            );
        }
    }
}

/// A wait that fails lands first a try it launched that has returned: here
/// an async one, which its executor ran as it launched.
#[test]
fn a_wait_that_fails_lands_first_a_try_it_launched_that_has_returned() {
    let hand = ManualTime::new(SystemTime::UNIX_EPOCH);
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let orders = b.place::<u32>("Orders");
    b.seed(orders, [7]);
    let charge = b
        .transition_async(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (),
            |_: Loan<u32>| async { Err::<(), _>(std::io::Error::other("declined")) },
        )
        .tries(2)
        .wait_between_tries(Timing::after(Duration::from_secs(5)))
        .id();
    let mut net = made(b);
    net.set_spawner(AtOnce::spawner())
        .expect("the outermost net");
    let first = net.fire(charge).expect("Charge launches").expect("named");
    net.catch_up().expect("its first try fails");
    assert!(first.is_between_tries());
    hand.move_on(Duration::from_secs(5));
    net.observe_with(
        |event, _, _| assert!(!matches!(event, Event::TryLaunched { .. }), "seen a try"),
        STOPS,
    );
    let words = failed_with(|| net.wait(std::slice::from_ref(&first)));
    assert_eq!(words, "seen a try");
    assert!(first.outcome().is_some(), "landed before the wait failed");
    assert_eq!(
        beside(&net),
        [format!(
            "transition \"Charge\" ({charge:?}) failed: declined"
        )]
    );
}

/// A net parameter whose copy panics once it is `armed`.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Rate {
    #[cfg_attr(feature = "serde", serde(skip))]
    armed: Arc<std::sync::atomic::AtomicBool>,
}

impl Clone for Rate {
    fn clone(&self) -> Rate {
        assert!(
            !self.armed.load(std::sync::atomic::Ordering::SeqCst),
            "no copy of the rate"
        );
        Rate {
            armed: Arc::clone(&self.armed),
        }
    }
}

/// A firing between tries that the call fails, a copy of a net parameter
/// panicking as its next try is to launch, is told beside the call's own
/// failure too, though no try of it launched.
#[test]
fn a_firing_failed_as_its_try_was_to_launch_is_told_beside_the_call_s_failure() {
    for act in ["step", "fire", "named fire", "launch", "cancel"] {
        for inside in [false, true] {
            let case = format!("{act}, inside {inside}");
            let armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let rate = Rate {
                armed: Arc::clone(&armed),
            };
            let pricing = |b: &mut NetBuilder| {
                let orders = b.place::<u32>("Orders");
                b.seed(orders, [7]);
                b.param("rate", rate.clone());
                let price = b
                    .transition(
                        "Price",
                        (
                            TakeArc::new(orders).named("order"),
                            petritype::Param::<Rate>::named("rate"),
                        ),
                        (),
                        |_: Lent<u32>, _: Rate| Err::<(), _>(std::io::Error::other("declined")),
                    )
                    .inline()
                    .tries(2)
                    .wait_between_tries(Timing::after(Duration::from_secs(5)))
                    .id();
                b.clock(petritype::Clock::simulated(
                    std::time::SystemTime::UNIX_EPOCH,
                ));
                price
            };
            let asked = Asked::default();
            let mut b = NetBuilder::new();
            let with = (&asked, &First::default());
            let at = shipping(&mut b, Fails::Guard, &[2], Runs::Inline, with);
            let mut net = if inside {
                let mut till = NetBuilder::new();
                let price = pricing(&mut till);
                b.clock(petritype::Clock::simulated(
                    std::time::SystemTime::UNIX_EPOCH,
                ));
                let till = b.subnet_place("Till", made(till));
                let mut net = made(b);
                net.subnet_scope(till.id(), |till| till.fire(price))
                    .unwrap()
                    .unwrap();
                net
            } else {
                let price = pricing(&mut b);
                let mut net = made(b);
                net.fire(price).unwrap();
                net
            };
            assert_eq!(net.in_flight_summary().between_tries, 1, "{case}");
            armed.store(true, std::sync::atomic::Ordering::SeqCst);
            net.advance_by(Duration::from_secs(5)).unwrap();
            failed_with(|| match act {
                "step" => net.step().map(drop),
                "fire" => net.fire(None).map(drop),
                "named fire" => net.fire(at.ship).map(drop),
                "launch" => net.launch(FiringId::new(99), Value::None).map(drop),
                _ => net.cancel(FiringId::new(99)).map(drop),
            });
            let told = beside(&net);
            assert_eq!(told.len(), 1, "{case}: {told:?}");
            assert!(told[0].contains("\"Price\""), "{case}: {told:?}");
            assert!(told[0].contains("no copy of the rate"), "{case}: {told:?}");
        }
    }
}
