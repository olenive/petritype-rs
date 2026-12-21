//! A panic of the net's own code leaves nothing stranded. The code is the
//! author's, a guard, a priority, a selector, a key function, a `Clone`, a
//! driver's `each_tick` or a scope's closure, and it should not panic; when
//! it does, the panic goes on to the caller, and these tests hold the net
//! to what it promises on the way:
//!
//! - a launch that panics before its firing is made clears the in-flight
//!   mark, so the transition is not in flight for good, and takes none of
//!   its tokens;
//! - a concurrent driver that panics on its own thread lands every firing
//!   airborne first, so none is in flight when the panic comes out;
//! - a scope whose closure panics still indexes the token again, lifts the
//!   inner events and checks that the subnet is the one it lent, and a key
//!   function that panics as a scope indexes its token loses none of them.
//!
//! The Python library holds its concurrent runs to the same rule: a guard,
//! a priority or a selector that raises mid-sweep lands the firings in
//! flight before the error goes on.

use petritype::drivers::{self, Limits, Mode, RunSignal};
use petritype::{
    Event, Filter, Guard, InhibitorArc, KeyFault, KeyRefused, Lent, Nested, Net, NetBuilder,
    Offered, Param, PlaceRef, Priority, Query, Selector, Stepping, SubnetRef, SurveyArc, TakeArc,
    TokenId, TransitionId,
};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

mod support;
use support::Waiting;
use support::gate::Gate;

/// Opens its gate as it is dropped: held by code about to panic, it opens
/// the gate as the panic unwinds, so that a transition function waiting
/// there is still running when that code panics and returns before the
/// panic comes out.
struct OpensAsItUnwinds(Gate);

impl Drop for OpensAsItUnwinds {
    fn drop(&mut self) {
        self.0.open();
    }
}

/// Panics with `message`, opening `gate` as the panic unwinds.
fn panic_opening(gate: &Gate, message: &str) -> ! {
    let _opens = OpensAsItUnwinds(gate.clone());
    panic!("{message}")
}

/// The message a caught panic carried.
fn message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default()
}

/// Runs `act`, which must panic, and gives back the panic's message.
fn panics<R>(act: impl FnOnce() -> R) -> String {
    match catch_unwind(AssertUnwindSafe(act)) {
        Ok(_) => panic!("it was to panic"),
        Err(payload) => message(&*payload),
    }
}

// ----- a launch that panics ------------------------------------------------

/// A job in `Jobs`, and a box in `Boxes`, a net with things in `Things`,
/// keyed by how many it holds, whose key function panics while `fragile` is
/// set; `Leave` takes the job and then the box. A take asks the key
/// function of a token whose keys are not kept alone, and the box keeps
/// none: a thing was put in it while the key function panicked, so they
/// could not be worked out again, and are worked out at each use. The net
/// does not check what it keeps, which would ask the key function too.
fn a_job_and_a_box_with_no_keys_kept() -> (Net, [PlaceRef<u32>; 2], TransitionId, Arc<AtomicBool>) {
    let fragile = Arc::new(AtomicBool::new(false));
    let mut inner = NetBuilder::new();
    let things = inner.place::<u32>("Things");
    inner.port(things);
    let one = inner.build().expect("a box");
    let mut b = NetBuilder::new();
    b.exposed();
    let jobs = b.place::<u32>("Jobs");
    let boxes = b.place_nested::<Net>("Boxes");
    let done = b.place::<u32>("Done");
    let gone = b.place_nested::<Net>("Gone");
    let breaks = Arc::clone(&fragile);
    b.key(boxes, "things", move |held: &Net| {
        assert!(!breaks.load(Ordering::SeqCst), "the key function broke");
        let things = held.place_named("Things").expect("a box has things");
        i64::try_from(held.count(things)).expect("a count")
    });
    b.seed(jobs, [7]);
    b.seed(boxes, [one]);
    let leave = b
        .transition(
            "Leave",
            (
                TakeArc::new(jobs).named("jobs"),
                TakeArc::new(boxes).named("boxes"),
            ),
            (
                done.named("done").passing_on("jobs"),
                gone.named("gone").passing_on("boxes"),
            ),
            |job: Lent<u32>, held: Lent<Net>| (job.pass_on(), held.pass_on()),
        )
        .id();
    let mut net = b.build().expect("a keyed place of nets");
    net.check_kept_answers(false);
    let (token, _) = net.tokens(boxes.id()).next().expect("a box");
    fragile.store(true, Ordering::SeqCst);
    let said = panics(|| net.nested_scope(boxes.id(), token, |nets| nets[0].1.put(things, 1)));
    assert!(said.contains("the key function broke"), "{said}");
    fragile.store(false, Ordering::SeqCst);
    (net, [jobs, done], leave, fragile)
}

/// A take whose key function panics, asked of a token whose keys are not
/// kept, leaves that token where it was, and the token an arc took before
/// it too. Through `fire`, named or not, `step` and both drivers.
#[test]
fn a_key_function_that_panics_in_a_take_leaves_the_token_where_it_was() {
    for how in ["fire", "unnamed fire", "step", "sequential", "concurrent"] {
        let (mut net, [jobs, done], leave, fragile) = a_job_and_a_box_with_no_keys_kept();
        let boxes = net.place_named("Boxes").expect("a place of boxes");
        fragile.store(true, Ordering::SeqCst);
        let said = panics(|| match how {
            "fire" => drop(net.fire(leave)),
            "unnamed fire" => drop(net.fire(None)),
            "step" => drop(net.step()),
            "sequential" => drop(drivers::run(&mut net, Mode::Sequential, Limits::default())),
            _ => drop(drivers::run(&mut net, Mode::Concurrent, Limits::default())),
        });
        assert!(said.contains("the key function broke"), "{how}: {said}");
        assert!(net.in_flight().is_empty(), "{how}: Leave is not in flight");
        assert_eq!(net.count(jobs.id()), 1, "{how}: the job is where it was");
        assert_eq!(net.count(boxes), 1, "{how}: the box is where it was");

        fragile.store(false, Ordering::SeqCst);
        assert_eq!(net.step_one().expect("Leave fires"), Some(leave), "{how}");
        assert_eq!(net.count(done.id()), 1, "{how}");
    }
}

// ----- a launch that panics takes nothing -----------------------------------

/// A parameter value whose `Clone` panics while its flag is set.
#[derive(Debug)]
struct Brittle {
    n: u32,
    breaks: Arc<AtomicBool>,
}

impl Clone for Brittle {
    fn clone(&self) -> Brittle {
        assert!(!self.breaks.load(Ordering::SeqCst), "the clone broke");
        Brittle {
            n: self.n,
            breaks: Arc::clone(&self.breaks),
        }
    }
}

/// The tokens of a place, with their ids, oldest first.
fn held_u32(net: &Net, place: PlaceRef<u32>) -> Vec<(TokenId, u32)> {
    net.tokens(place.id())
        .map(|(id, _)| (id, *net.token::<u32>(place.id(), id).expect("a u32")))
        .collect()
}

/// A net whose `Use` takes a job from `Jobs` first and then reads, takes or
/// asks for something whose own code panics while `breaks` is set, as
/// `declare` wires it; `Jobs` holds one job, 7.
fn job_then(
    declare: impl FnOnce(&mut NetBuilder, PlaceRef<u32>, PlaceRef<u32>, Arc<AtomicBool>) -> TransitionId,
) -> (Net, PlaceRef<u32>, TransitionId, Arc<AtomicBool>) {
    let breaks = Arc::new(AtomicBool::new(false));
    let mut b = NetBuilder::new();
    let jobs = b.place::<u32>("Jobs");
    let out = b.place::<u32>("Out");
    b.seed(jobs, [7]);
    let used = declare(&mut b, jobs, out, Arc::clone(&breaks));
    (b.build().expect("the net builds"), jobs, used, breaks)
}

/// A token that carries a net, whose `nets_mut` panics while its flag is
/// set.
#[derive(Debug)]
struct Crate {
    net: Net,
    breaks: Arc<AtomicBool>,
}

impl Nested for Crate {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("inside", &self.net)]
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        assert!(!self.breaks.load(Ordering::SeqCst), "nets_mut broke");
        vec![("inside", &mut self.net)]
    }
}

/// Each way the launch runs the net's own code after a consuming arc has
/// chosen its token: a parameter's `Clone` and a nested token's
/// `nets_mut`; a later take's key function, asked of a token whose keys
/// are not kept alone, is the test above. Each panics, and the job is still
/// in `Jobs`, with its id, since the launch moves no token until all of
/// that code has run. Through `fire`, named or not, `step` and both drivers.
#[test]
fn a_launch_that_panics_takes_none_of_its_tokens() {
    type Declare =
        fn(&mut NetBuilder, PlaceRef<u32>, PlaceRef<u32>, Arc<AtomicBool>) -> TransitionId;
    let cases: [(&str, &str, Declare); 2] = [
        (
            "a parameter's clone",
            "the clone broke",
            |b, jobs, out, breaks| {
                b.param("brittle", Brittle { n: 3, breaks });
                b.transition(
                    "Use",
                    (
                        TakeArc::new(jobs).named("jobs"),
                        Param::<Brittle>::named("brittle"),
                    ),
                    (out.named("out"),),
                    |n: Lent<u32>, c: Brittle| (*n * c.n,),
                )
                .id()
            },
        ),
        (
            "a nested token's nets",
            "nets_mut broke",
            |b, jobs, out, breaks| {
                let crates = b.place_nested::<Crate>("Crates");
                let net = NetBuilder::new().build().expect("an empty net");
                b.seed(crates, [Crate { net, breaks }]);
                // So that an unnamed fire asks nothing of the crate's net.
                b.stepping(crates, Stepping::Passive);
                b.transition(
                    "Use",
                    (
                        TakeArc::new(jobs).named("jobs"),
                        TakeArc::new(crates).named("crates"),
                    ),
                    (out.named("out").passing_on("jobs"),),
                    |n: Lent<u32>, _: Lent<Crate>| (n.pass_on(),),
                )
                .id()
            },
        ),
    ];
    for (what, says, declare) in cases {
        for how in ["fire", "unnamed fire", "step", "sequential", "concurrent"] {
            let (mut net, jobs, used, breaks) = job_then(declare);
            net.record_events(true);
            let before = held_u32(&net, jobs);
            breaks.store(true, Ordering::SeqCst);
            let said = panics(|| match how {
                "fire" => drop(net.fire(used)),
                "unnamed fire" => drop(net.fire(None)),
                "step" => drop(net.step()),
                "sequential" => drop(drivers::run(&mut net, Mode::Sequential, Limits::default())),
                _ => drop(drivers::run(&mut net, Mode::Concurrent, Limits::default())),
            });
            assert!(said.contains(says), "{what}, {how}: {said}");
            assert!(net.in_flight().is_empty(), "{what}, {how}: not in flight");
            assert_eq!(
                held_u32(&net, jobs),
                before,
                "{what}, {how}: the job is where it was"
            );
            assert!(
                net.drain_events().next().is_none(),
                "{what}, {how}: nothing happened"
            );

            breaks.store(false, Ordering::SeqCst);
            assert_eq!(
                net.step_one().expect("it fires"),
                Some(used),
                "{what}, {how}"
            );
            assert!(net.tokens(jobs.id()).next().is_none(), "{what}, {how}");
        }
    }
}

// ----- a concurrent driver that panics on its own thread -------------------

/// `Slow` takes from `A` and `Other` from `B`, each into `Done`; `Slow` is
/// declared first, so it launches first, and its transition function waits
/// at `held`. `question` says what of `Other`'s panics once `Slow` has
/// launched: its `"guard"`, its `"priority"` or the net's `"selector"`.
/// Each gives the same answer for the same inputs, so each panics on what
/// `Slow`'s launch changed, and opens `held` as its panic unwinds. For a
/// guard `Other` also waits for `A` to be empty, through an inhibitor arc,
/// which holds it back before its guard is asked, and the guard panics
/// whenever it is asked; for a priority `Other` surveys `A`, and its
/// priority panics once `A` is empty; and the selector panics once `Slow`
/// is not among the transitions it is offered.
fn two_lanes(question: &str, held: &Gate) -> (Net, [PlaceRef<u32>; 3]) {
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let bee = b.place::<u32>("B");
    let done = b.place::<u32>("Done");
    b.seed(a, [1]);
    b.seed(bee, [2]);
    b.transition(
        "Slow",
        (TakeArc::new(a).named("a"),),
        (done.named("done"),),
        {
            let held = held.clone();
            move |n: Lent<u32>| {
                held.pass();
                (*n * 10,)
            }
        },
    );
    if question == "priority" {
        b.transition(
            "Other",
            (
                TakeArc::new(bee).named("bee"),
                SurveyArc::new(a).named("a_all"),
            ),
            (done.named("done").passing_on("bee"),),
            |n: Lent<u32>, _: Vec<&u32>| (n.pass_on(),),
        )
        .priority(Priority::function("priority_that_panics", ("a_all",), {
            let held = held.clone();
            move |a: &[&u32]| {
                if a.is_empty() {
                    panic_opening(&held, "the priority panics");
                }
                0.0
            }
        }));
    } else {
        let mut other = b.transition(
            "Other",
            (TakeArc::new(bee).named("bee"),),
            (done.named("done").passing_on("bee"),),
            |n: Lent<u32>| (n.pass_on(),),
        );
        if question == "guard" {
            other
                .inhibitor(InhibitorArc::new(a).named("a_gone"))
                .guard(Guard::function("guard_that_panics", ("bee",), {
                    let held = held.clone();
                    move |_: &u32| -> bool { panic_opening(&held, "the guard panics") }
                }));
        }
    }
    if question == "selector" {
        b.selector(Selector::function("selector_that_panics", (), {
            let held = held.clone();
            move |offered: &[Offered]| {
                if !offered.iter().any(|o| o.name == "Slow") {
                    panic_opening(&held, "the selector panics");
                }
                offered.first().map(|o| o.transition)
            }
        }));
    }
    (b.build().expect("the net builds"), [a, bee, done])
}

/// What two lanes look like after a run that panicked on its second
/// question: `Slow` landed, `Other` never launched, nothing in flight.
fn slow_landed_first(net: &Net, places: [PlaceRef<u32>; 3]) {
    let [a, bee, done] = places;
    assert!(net.in_flight().is_empty(), "nothing is left in flight");
    assert_eq!(net.count(a.id()), 0);
    assert_eq!(net.count(bee.id()), 1, "Other did not launch");
    let landed: Vec<u32> = net
        .tokens(done.id())
        .map(|(id, _)| *net.token::<u32>(done.id(), id).unwrap())
        .collect();
    assert_eq!(landed, [10], "Slow landed");
}

/// `Slow`'s transition function waits at a gate that the question opens as
/// its panic unwinds, so that `Slow` is still running when the question
/// panics.
#[test]
fn a_question_that_panics_mid_sweep_lands_the_firing_in_flight_first() {
    for indefinitely in [false, true] {
        for question in ["guard", "priority", "selector"] {
            let (mut net, places) = two_lanes(question, &Gate::new());
            net.record_events(true);
            let said = panics(|| {
                if indefinitely {
                    drop(drivers::run_indefinitely(
                        &mut net,
                        two_threads(),
                        None,
                        &RunSignal::new(),
                        |_| {},
                    ));
                } else {
                    drop(drivers::run(&mut net, two_threads(), Limits::default()));
                }
            });
            assert!(
                said.contains(&format!("the {question} panics")),
                "{question}: {said}"
            );
            slow_landed_first(&net, places);
            let launched = net
                .drain_events()
                .filter(|event| matches!(event, Event::Launched { .. }))
                .count();
            assert_eq!(launched, 1, "{question}: Slow alone launched");
        }
    }
}

/// Two threads, so that two functions run at once.
fn two_threads() -> Mode {
    Mode::ConcurrentWith {
        threads: std::num::NonZeroUsize::new(2).expect("not zero"),
    }
}

/// `Slow`'s transition function waits at a gate that `each_round` opens as
/// its panic unwinds, so that `Slow` is still airborne then, and lands
/// before the panic goes on.
#[test]
fn a_panic_of_each_round_lands_the_firing_in_flight_first() {
    let held = Gate::new();
    let (mut net, places) = two_lanes("none", &held);
    let rounds = AtomicUsize::new(0);
    let said = panics(|| {
        drivers::run_indefinitely(&mut net, two_threads(), None, &RunSignal::new(), |net| {
            // The first round launches both, and Slow is still airborne at
            // its end.
            if rounds.fetch_add(1, Ordering::SeqCst) == 1 {
                let _opens = OpensAsItUnwinds(held.clone());
                assert!(!net.in_flight().is_empty(), "Slow is airborne");
                panic!("each_round panics");
            }
        })
    });
    assert!(said.contains("each_round panics"), "{said}");
    let [a, _, done] = places;
    assert!(net.in_flight().is_empty(), "nothing is left in flight");
    assert_eq!(net.count(a.id()), 0);
    assert_eq!(net.count(done.id()), 2, "Slow landed beside Other");
}

/// A key function that panics on a token about to land fails that firing,
/// its token back where it was, and lets the others land: nothing goes on to
/// the caller but the failure.
#[test]
fn a_key_function_that_panics_at_a_landing_fails_that_firing_and_lets_the_others_land() {
    // `Done` is keyed by its value, and the key function panics on 1, which
    // `Fast` makes; `Slow` makes 2, once that panic unwinds, so that it is
    // still running when `Fast` fails.
    let held = Gate::new();
    let mut b = NetBuilder::new();
    let left = b.place::<u32>("Left");
    let right = b.place::<u32>("Right");
    let done = b.place::<u32>("Done");
    let key_held = held.clone();
    b.key(done, "n", move |n: &u32| {
        if *n == 1 {
            panic_opening(&key_held, "the key function broke on 1");
        }
        i64::from(*n)
    });
    b.seed(left, [1]);
    b.seed(right, [2]);
    let fast = b
        .transition(
            "Fast",
            (TakeArc::new(left).named("left"),),
            (done.named("done").passing_on("left"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let slow = b
        .transition(
            "Slow",
            (TakeArc::new(right).named("right"),),
            (done.named("done").passing_on("right"),),
            move |n: Lent<u32>| {
                held.pass();
                (n.pass_on(),)
            },
        )
        .id();
    let mut net = b.build().expect("the net builds");
    let before = net.tokens(left.id()).map(|(id, _)| id).collect::<Vec<_>>();

    let error = drivers::run(&mut net, two_threads(), Limits::default())
        .expect_err("Fast fails at its landing");
    let drivers::DriverError::FiringFailed { error, .. } = error else {
        panic!("a failed firing, not {error:?}");
    };
    assert_eq!(error.transition, fast);
    let refused = error
        .error
        .downcast_ref::<KeyRefused>()
        .expect("the key refused");
    assert!(
        matches!(&refused.why, KeyFault::Panicked(message) if message.contains("the key function broke on 1")),
        "{refused}"
    );
    assert!(net.in_flight().is_empty(), "both functions are home");
    assert!(!net.is_in_flight(fast) && !net.is_in_flight(slow));
    assert_eq!(
        net.tokens(left.id()).map(|(id, _)| id).collect::<Vec<_>>(),
        before,
        "Fast's token is back"
    );
    let landed = net
        .query(&Query::from(Filter::equal("n", 2_i64)))
        .expect("Done declares n");
    assert_eq!(landed.len(), 1, "Slow's token landed, and is indexed");
    assert_eq!(net.count(done.id()), 1, "and Fast's did not");
}

// ----- a scope whose closure panics ----------------------------------------

#[test]
fn a_nested_scope_that_panics_still_indexes_the_token_and_lifts_its_events() {
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    inner.port(todo);
    let idle = inner.build().expect("the inner net builds");

    let mut b = NetBuilder::new();
    let desks = b.place_nested::<Net>("Desks");
    b.key(desks, "busy", move |net: &Net| net.count(todo.id()) > 0);
    b.seed(desks, [idle]);
    b.exposed();
    let mut net = b.build().expect("the net builds");
    net.record_events(true);
    let (desk, _) = net.tokens(desks.id()).next().expect("one desk");
    let busy = Query::from(Filter::equal("busy", true));
    assert!(net.query(&busy).unwrap().is_empty());

    let said = panics(|| {
        net.nested_scope(desks.id(), desk, |nets| {
            nets[0].1.put(todo, 1);
            panic!("the closure panics");
        })
    });

    assert!(said.contains("the closure panics"), "{said}");
    let found: Vec<_> = net
        .query(&busy)
        .unwrap()
        .into_iter()
        .map(|found| found.token)
        .collect();
    assert_eq!(found, [desk], "indexed again as the closure left it");
    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        matches!(
            &events[..],
            [Event::Nested { place, event, .. }]
                if *place == desks.id() && matches!(**event, Event::Added { .. })
        ),
        "the put is lifted: {events:?}"
    );
}

#[test]
fn a_key_function_that_panics_as_a_nested_scope_indexes_its_token_loses_no_event() {
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    inner.port(todo);
    let idle = inner.build().expect("the inner net builds");

    let fragile = Arc::new(AtomicBool::new(false));
    let breaks = Arc::clone(&fragile);
    let mut b = NetBuilder::new();
    let desks = b.place_nested::<Net>("Desks");
    b.key(desks, "busy", move |net: &Net| {
        assert!(!breaks.load(Ordering::SeqCst), "the key function panics");
        net.count(todo.id()) > 0
    });
    b.seed(desks, [idle]);
    b.exposed();
    let mut net = b.build().expect("the net builds");
    net.record_events(true);
    let (desk, _) = net.tokens(desks.id()).next().expect("one desk");

    // The closure returns; the key function panics as the token is indexed
    // again after it.
    let said = panics(|| {
        net.nested_scope(desks.id(), desk, |nets| {
            nets[0].1.put(todo, 1);
            fragile.store(true, Ordering::SeqCst);
        })
    });

    assert!(said.contains("the key function panics"), "{said}");
    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        matches!(
            &events[..],
            [Event::Nested { place, token, event, .. }]
                if *place == desks.id()
                    && *token == desk
                    && matches!(**event, Event::Added { .. })
        ),
        "the put is lifted before the panic goes on: {events:?}"
    );
    // A scope that writes nothing lifts what the inner log holds: nothing.
    fragile.store(false, Ordering::SeqCst);
    net.nested_scope(desks.id(), desk, |_| ())
        .expect("the desk is where it was");
    let events: Vec<Event> = net.drain_events().collect();
    assert!(events.is_empty(), "nothing was left pending: {events:?}");
}

/// A world with one subnet place, `Level`, whose subnet has a port
/// `Lobby`, and the world declared exposed so the program may write there.
fn world() -> (Net, SubnetRef, PlaceRef<String>) {
    let mut b = NetBuilder::new();
    let lobby = b.place::<String>("Lobby");
    b.port(lobby);
    let level = b.build().expect("the level builds");
    let mut b = NetBuilder::new();
    let place = b.subnet_place("Level", level);
    b.exposed();
    (b.build().expect("the world builds"), place, lobby)
}

#[test]
fn a_subnet_scope_that_panics_still_lifts_its_events() {
    let (mut net, level, lobby) = world();
    net.record_events(true);
    let said = panics(|| {
        net.subnet_scope(level.id(), |subnet| {
            subnet.put(lobby, "Ada".to_owned());
            panic!("the closure panics");
        })
    });
    assert!(said.contains("the closure panics"), "{said}");
    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        matches!(
            &events[..],
            [Event::Subnet { place, event, .. }]
                if *place == level.id() && matches!(**event, Event::Added { .. })
        ),
        "the put is lifted: {events:?}"
    );
}

#[test]
fn a_subnet_scope_that_panics_after_swapping_the_subnet_says_so() {
    let (mut net, level, _) = world();
    let said = panics(|| {
        net.subnet_scope(level.id(), |subnet| {
            *subnet = NetBuilder::new().build().expect("an empty net");
            panic!("the closure panics");
        })
    });
    assert!(
        said.contains("the closure put another net in the place of the subnet"),
        "{said}"
    );
}
