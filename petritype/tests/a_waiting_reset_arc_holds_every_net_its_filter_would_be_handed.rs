//! A waiting reset arc holds every net its filter would be handed
//! (`rules/nets-inside-nets.md` 21; `arcs.md` 6 and 11).
//!
//! `Yard`, passive, holds worker nets: each has jobs at its port `Todo`, and
//! `Work` takes one into `Done`. `Sweep` takes all of `Yard` with a filter
//! over all, `two_to_do`, which returns the workers with two jobs to do.
//! With a firing of `Work` in flight in the first worker, `Sweep` waits for
//! it: its filter is handed no token in use, so it cannot say it would not
//! take it. A step, or a fire with no transition named, of the net around
//! that finds `Sweep` waiting holds still every worker its filter would be
//! handed, the free ones too, not only those of its binding: none launches
//! anything new, and a fire, a step, a run and the launch of a reservation
//! there are refused, but no cancel or write. The firing in flight lands as
//! usual, and the next such step or fire fires `Sweep`, which ends the hold.
//!
//! Every transition function that must be held open waits at a gate the
//! test opens.

use petritype::control::Value;
use petritype::drivers::{self, DriverError, Limits, Mode};
use petritype::{
    Filter, Firing, Lent, Net, NetBuilder, NetError, PlaceId, PlaceRef, ReadArc, ResetArc,
    Stepping, TakeArc, TokenId, TokenUse, TransitionId,
};

use crate::support;
use support::gate::Gate;

/// A worker's handles, which stay its own once its net is in a token.
#[derive(Clone, Copy)]
struct Worker {
    work: TransitionId,
    todo: PlaceRef<u32>,
    done: PlaceRef<u32>,
}

/// `Todo -(Work)-> Done`, both ports, `Todo` holding `jobs` jobs; `Work`
/// waits for its launch, two firings at once, and its transition function
/// for `gate`.
fn worker(gate: &Gate, jobs: u32) -> (Net, Worker) {
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    let done = b.place::<u32>("Done");
    b.port(todo);
    b.port(done);
    b.seed(todo, 1..=jobs);
    let gate = gate.clone();
    let work = b
        .transition(
            "Work",
            (TakeArc::new(todo).named("job"),),
            (done.named("done").passing_on("job"),),
            move |job: Lent<u32>| {
                gate.pass();
                (job.pass_on(),)
            },
        )
        .waits_for_launch()
        .auto_concurrency(2)
        .id();
    (b.build().expect("a worker"), Worker { work, todo, done })
}

/// The net a token at `Yard` carries: `work` itself, or, `depth` levels
/// deeper, an exposed net whose port `Seats` holds the net one level less
/// deep, so that the program may write into the worker.
fn carrying(work: Net, depth: usize) -> Net {
    let mut net = work;
    for _ in 0..depth {
        let mut b = NetBuilder::new();
        b.exposed();
        let seats = b.place_nested::<Net>("Seats");
        b.port(seats);
        b.seed(seats, [net]);
        net = b.build().expect("a net around the worker");
    }
    net
}

/// How many jobs the worker `carried` is, or carries at any depth, has to
/// do.
fn to_do(carried: &Net) -> usize {
    match carried.place_named("Todo") {
        Some(todo) => carried.count(todo),
        None => {
            let seats = carried.place_named("Seats").expect("a net around a worker");
            let (token, _) = carried.tokens(seats).next().expect("a seat");
            to_do(carried.nested(seats, token).expect("a seat")[0].1)
        }
    }
}

/// How `Sweep`'s reset arc on `Yard` chooses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sweeping {
    /// A filter over all that returns the workers with exactly two to do.
    TwoToDo,
    /// A filter over all that returns those with at most two to do.
    AtMostTwo,
    /// A filter asked of one worker at a time: at most two to do.
    AtMostTwoEach,
    /// No filter.
    Unfiltered,
}

/// The net around the workers, and its handles.
struct Depot {
    net: Net,
    yard: PlaceRef<Net>,
    swept: PlaceRef<u32>,
    sweep: TransitionId,
    /// `Inspect`, where the depot has it.
    inspect: Option<TransitionId>,
    /// The token at `Bench`, where the depot has one.
    benched: Option<(PlaceId, TokenId)>,
}

/// `Yard -(Sweep)-> Swept`, `Yard` passive and holding `carried`, so that
/// only the program drives the workers; `Sweep`, inline, takes all of
/// `Yard` as `sweeping` says and puts how many it took into `Swept`. With
/// `bench`, `Sweep` takes the worker at `Bench`, passive too, first, and
/// counts it. With `look`, `Inspect` reads the oldest worker at `Yard` and
/// takes the one ticket, its transition function waiting at `look`.
/// Exposed, so that the program may write into the workers.
fn depot(carried: Vec<Net>, sweeping: Sweeping, bench: Option<Net>, look: Option<Gate>) -> Depot {
    let mut b = NetBuilder::new();
    b.exposed();
    let yard = b.place_nested::<Net>("Yard");
    let swept = b.place::<u32>("Swept");
    b.stepping(yard, Stepping::Passive);
    b.seed(yard, carried);
    let bench = bench.map(|benched| {
        let place = b.place_nested::<Net>("Bench");
        b.stepping(place, Stepping::Passive);
        b.seed(place, [benched]);
        place
    });
    let arc = ResetArc::new(yard);
    let counted = |yard: Vec<Lent<Net>>| (u32::try_from(yard.len()).unwrap(),);
    let sweep = match (sweeping, bench) {
        (Sweeping::TwoToDo, None) => b
            .transition(
                "Sweep",
                (arc.filter_all("two_to_do", |all: &[&Net]| {
                    all.iter().copied().filter(|net| to_do(net) == 2).collect()
                })
                .named("yard"),),
                (swept.named("n"),),
                counted,
            )
            .inline()
            .id(),
        (Sweeping::TwoToDo, Some(bench)) => b
            .transition(
                "Sweep",
                (
                    TakeArc::new(bench).named("benched"),
                    arc.filter_all("two_to_do", |all: &[&Net]| {
                        all.iter().copied().filter(|net| to_do(net) == 2).collect()
                    })
                    .named("yard"),
                ),
                (swept.named("n"),),
                |_: Lent<Net>, yard: Vec<Lent<Net>>| (u32::try_from(yard.len()).unwrap() + 1,),
            )
            .inline()
            .id(),
        (Sweeping::AtMostTwo, None) => b
            .transition(
                "Sweep",
                (arc.filter_all("at_most_two", |all: &[&Net]| {
                    all.iter().copied().filter(|net| to_do(net) <= 2).collect()
                })
                .named("yard"),),
                (swept.named("n"),),
                counted,
            )
            .inline()
            .id(),
        (Sweeping::AtMostTwoEach, None) => b
            .transition(
                "Sweep",
                (
                    arc.filter(Filter::function("at_most_two", |net: &Net| to_do(net) <= 2))
                        .named("yard"),
                ),
                (swept.named("n"),),
                counted,
            )
            .inline()
            .id(),
        (Sweeping::Unfiltered, None) => b
            .transition("Sweep", (arc.named("yard"),), (swept.named("n"),), counted)
            .inline()
            .id(),
        (_, Some(_)) => unreachable!("a bench is swept with two_to_do"),
    };
    let inspect = look.map(|look| {
        let tickets = b.place::<u32>("Tickets");
        let seen = b.place::<u32>("Seen");
        b.seed(tickets, [1]);
        b.transition(
            "Inspect",
            (
                ReadArc::new(yard).named("work"),
                TakeArc::new(tickets).named("ticket"),
            ),
            (seen.named("seen").passing_on("ticket"),),
            move |_: &Net, ticket: Lent<u32>| {
                look.pass();
                (ticket.pass_on(),)
            },
        )
        .id()
    });
    let net = b.build().expect("a depot");
    let benched = bench.map(|place| {
        let (token, _) = net.tokens(place.id()).next().expect("a benched worker");
        (place.id(), token)
    });
    Depot {
        net,
        yard,
        swept,
        sweep,
        inspect,
        benched,
    }
}

/// The tokens at `place`, oldest first.
fn ids<T>(net: &Net, place: PlaceRef<T>) -> Vec<TokenId> {
    net.tokens(place.id()).map(|(id, _)| id).collect()
}

fn swept(depot: &Depot) -> Vec<u32> {
    let net = &depot.net;
    ids(net, depot.swept)
        .into_iter()
        .map(|id| *net.token::<u32>(depot.swept.id(), id).unwrap())
        .collect()
}

/// `f` handed the worker the token `token` at `place` carries, at any
/// depth.
fn in_worker<R>(
    net: &mut Net,
    (place, token): (PlaceId, TokenId),
    f: impl FnOnce(&mut Net) -> R,
) -> R {
    net.nested_scope(place, token, |nets| down(nets[0].1, f))
        .expect("the worker's carrier")
}

fn down<R>(net: &mut Net, f: impl FnOnce(&mut Net) -> R) -> R {
    match net.place_named("Seats") {
        None => f(net),
        Some(seats) => {
            let (token, _) = net.tokens(seats).next().expect("a seat");
            net.nested_scope(seats, token, |nets| down(nets[0].1, f))
                .expect("the seat")
        }
    }
}

/// A firing of `Work` launched in the worker at `at`, in flight until its
/// gate opens.
fn busy(net: &mut Net, at: (PlaceId, TokenId), worker: Worker) -> Firing {
    in_worker(net, at, |inner| {
        let reserved = inner.fire(worker.work).unwrap().expect("named");
        assert!(reserved.is_reserved());
        inner.launch(worker.work, Value::None).expect("launched")
    })
}

/// Lands `firing` in the worker at `at`, its gate opened.
fn lands(net: &mut Net, at: (PlaceId, TokenId), firing: &Firing) {
    in_worker(net, at, |inner| {
        let outcomes = inner.wait(std::slice::from_ref(firing)).unwrap();
        assert!(outcomes[0].landed(), "{outcomes:?}");
    });
}

/// A choice of the depot that launches nothing: an unnamed `fire`, or a
/// `step`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    Fire,
    Step,
}

fn choose(depot: &mut Depot, how: How) {
    match how {
        How::Fire => assert_eq!(depot.net.fire(None).unwrap(), None, "{how:?}"),
        How::Step => assert!(depot.net.step().unwrap().is_empty(), "{how:?}"),
    }
}

/// A choice of the depot that fires `Sweep`, inline, and lands it.
fn sweeps(depot: &mut Depot, how: How) {
    let fired: Vec<TransitionId> = match how {
        How::Fire => depot
            .net
            .fire(None)
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>(),
        How::Step => depot.net.step().unwrap(),
    }
    .iter()
    .map(|firing| {
        assert!(
            firing.outcome().is_some_and(|outcome| outcome.landed()),
            "{how:?}: {firing:?}"
        );
        firing.transition()
    })
    .collect();
    assert_eq!(fired, [depot.sweep], "{how:?}");
}

fn waiting(depot: &Depot) -> bool {
    depot.net.transition_status(depot.sweep).unwrap().enabled
        && depot
            .net
            .transition_status(depot.sweep)
            .unwrap()
            .waiting_for_free_token
}

/// Asserts the worker at `at` is held still by `Sweep` of the depot: a fire
/// by name and with none named, a step and a run are refused, naming
/// `Sweep` and its net, and nothing changed.
fn assert_held(depot: &mut Depot, at: (PlaceId, TokenId), worker: Worker, case: &str) {
    let (sweep, around) = (depot.sweep, depot.net.id());
    let said = format!(
        "the net is held still, since transition \"Sweep\" of net \"{around:?}\" is firable and \
         waits; it launches nothing until that transition has its turn in its net, is no longer \
         firable or waits only for firings reserved or between tries"
    );
    in_worker(&mut depot.net, at, |inner| {
        let todo = ids(inner, worker.todo);
        let refused = [
            inner.fire(worker.work).map(drop),
            inner.fire(None).map(drop),
            inner.step().map(drop),
        ];
        for refused in refused {
            match refused {
                Err(NetError::NetHeld(held)) => {
                    assert_eq!((held.transition, held.net), (sweep, around), "{case}");
                    assert_eq!(held.to_string(), said, "{case}");
                }
                other => panic!("{case}: held still, but {other:?}"),
            }
        }
        match drivers::run(inner, Mode::Sequential, Limits::default()) {
            Err(DriverError::NetHeld { error, .. }) => {
                assert_eq!((error.transition, error.net), (sweep, around), "{case}");
                assert_eq!(error.to_string(), said, "{case}");
            }
            other => panic!("{case}: held still, but the run gave {other:?}"),
        }
        assert_eq!(ids(inner, worker.todo), todo, "{case}: nothing changed");
    });
}

/// Whether the worker at `at` is held still by nothing: a fire of `Work` by
/// name is not refused for a hold, and the reservation it makes is
/// cancelled.
fn free(depot: &mut Depot, at: (PlaceId, TokenId), worker: Worker) -> bool {
    in_worker(&mut depot.net, at, |inner| match inner.fire(worker.work) {
        Err(NetError::NetHeld(_)) => false,
        Ok(Some(reserved)) => {
            assert!(reserved.is_reserved());
            inner.cancel(worker.work).expect("the reservation");
            true
        }
        _ => true,
    })
}

const DEPTHS: [usize; 2] = [0, 1];
const CHOICES: [How; 2] = [How::Fire, How::Step];

// ----- the hold, and how it ends ---------------------------------------------------

/// The first worker has `Work` in flight and one reserved, the second is
/// free: both are held, the free one too, which `Sweep` would take; a launch
/// of the reservation is refused, and a write into either and the cancel of
/// the reservation are not. Once `Work` has landed, the next choice fires
/// `Sweep`, whose filter takes the second alone, and nothing is held.
#[test]
fn a_waiting_sweep_holds_every_worker_its_filter_would_be_handed_until_it_fires() {
    for depth in DEPTHS {
        for how in CHOICES {
            let case = format!("depth {depth}, {how:?}");
            let gates = [Gate::new(), Gate::new()];
            let (first, one) = worker(&gates[0], 2);
            let (second, two) = worker(&gates[1], 2);
            let mut depot = depot(
                vec![carrying(first, depth), carrying(second, depth)],
                Sweeping::TwoToDo,
                None,
                None,
            );
            let yard = depot.yard.id();
            let [a, b] = ids(&depot.net, depot.yard)[..] else {
                panic!("two workers")
            };
            let flying = busy(&mut depot.net, (yard, a), one);
            let reserved = in_worker(&mut depot.net, (yard, a), |inner| {
                inner.fire(one.work).unwrap().expect("named")
            });
            assert!(reserved.is_reserved(), "{case}");
            assert!(
                free(&mut depot, (yard, a), one) && free(&mut depot, (yard, b), two),
                "{case}: nothing is held before a choice of the net around"
            );

            choose(&mut depot, how);
            assert!(waiting(&depot), "{case}");
            assert_held(&mut depot, (yard, a), one, &case);
            assert_held(&mut depot, (yard, b), two, &case);
            in_worker(&mut depot.net, (yard, a), |inner| {
                assert!(
                    matches!(
                        inner.launch(one.work, Value::None),
                        Err(NetError::NetHeld(_))
                    ),
                    "{case}: the launch of a reservation"
                );
                assert!(reserved.is_reserved(), "{case}: the reservation stands");
            });
            for (token, worker) in [(a, one), (b, two)] {
                in_worker(&mut depot.net, (yard, token), |inner| {
                    inner.try_put(worker.done, 7).expect("a write is no launch");
                });
            }
            in_worker(&mut depot.net, (yard, a), |inner| {
                assert_eq!(
                    inner.cancel(one.work).expect("a cancel"),
                    reserved,
                    "{case}"
                );
            });

            gates[0].open();
            lands(&mut depot.net, (yard, a), &flying);
            assert_held(&mut depot, (yard, a), one, &format!("{case}, landed"));
            assert_held(&mut depot, (yard, b), two, &format!("{case}, landed"));
            sweeps(&mut depot, how);
            assert_eq!(swept(&depot), [1], "{case}");
            assert_eq!(ids(&depot.net, depot.yard), [a], "{case}: the second taken");
            assert!(free(&mut depot, (yard, a), one), "{case}");
            gates[1].open();
        }
    }
}

/// `Sweep` is switched off: the hold lasts until the next choice of the net
/// around, which ends it, though `Work` is still in flight.
#[test]
fn the_hold_ends_once_a_choice_finds_sweep_no_longer_firable() {
    for how in CHOICES {
        let case = format!("{how:?}");
        let gates = [Gate::new(), Gate::new()];
        let (first, one) = worker(&gates[0], 2);
        let (second, two) = worker(&gates[1], 2);
        let mut depot = depot(vec![first, second], Sweeping::TwoToDo, None, None);
        let yard = depot.yard.id();
        let [a, b] = ids(&depot.net, depot.yard)[..] else {
            panic!("two workers")
        };
        let flying = busy(&mut depot.net, (yard, a), one);
        choose(&mut depot, how);
        depot.net.switch_off(depot.sweep).unwrap();
        assert_held(&mut depot, (yard, a), one, &case);
        assert_held(&mut depot, (yard, b), two, &case);
        choose(&mut depot, how);
        assert!(
            free(&mut depot, (yard, a), one) && free(&mut depot, (yard, b), two),
            "{case}: the free worker fires again"
        );
        gates[0].open();
        lands(&mut depot.net, (yard, a), &flying);
        gates[1].open();
    }
}

/// Refused while it waits, saying why, it begins no hold; refused again
/// while a step's hold lasts, it does not end it; and once `Work` has
/// landed it fires, taking the second worker, and the first stays held
/// until the next choice, which offers `Sweep` again and so ends the hold.
#[test]
fn a_fire_of_sweep_by_name_neither_begins_nor_ends_the_hold() {
    let gates = [Gate::new(), Gate::new()];
    let (first, one) = worker(&gates[0], 2);
    let (second, two) = worker(&gates[1], 2);
    let mut depot = depot(vec![first, second], Sweeping::TwoToDo, None, None);
    let yard = depot.yard.id();
    let [a, b] = ids(&depot.net, depot.yard)[..] else {
        panic!("two workers")
    };
    let worker_net = depot.net.nested(yard, a).unwrap()[0].1.id();
    let flying = busy(&mut depot.net, (yard, a), one);
    let refused = depot.net.fire(depot.sweep).unwrap_err();
    assert!(
        matches!(
            &refused,
            NetError::CarrierBusy { busy, token_use: TokenUse::Handed, .. } if *busy == one.work
        ),
        "{refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        format!(
            "transition \"Sweep\" waits for a free token: a firing of transition \"Work\" is in flight \
             in net \"{worker_net:?}\", which a token its filter would be handed at place \"Yard\" \
             carries, until it lands, and its filter is handed every token the other arcs leave, \
             none in use, so it waits while one is. Fire it again once that firing has landed"
        )
    );
    assert!(
        free(&mut depot, (yard, a), one) && free(&mut depot, (yard, b), two),
        "it begins no hold"
    );
    choose(&mut depot, How::Step);
    assert!(matches!(
        depot.net.fire(depot.sweep),
        Err(NetError::CarrierBusy { .. })
    ));
    assert_held(&mut depot, (yard, a), one, "refused by name");
    assert_held(&mut depot, (yard, b), two, "refused by name");

    gates[0].open();
    lands(&mut depot.net, (yard, a), &flying);
    let fired = depot.net.fire(depot.sweep).unwrap().expect("named");
    assert!(fired.outcome().is_some_and(|outcome| outcome.landed()));
    assert_eq!(ids(&depot.net, depot.yard), [a]);
    assert_held(&mut depot, (yard, a), one, "fired by name");
    sweeps(&mut depot, How::Step);
    assert_eq!(swept(&depot), [1, 0], "offered, taking nothing");
    assert!(free(&mut depot, (yard, a), one));
    gates[1].open();
}

// ----- which workers it holds ------------------------------------------------------

/// Three workers, with one job left to do beside `Work` in flight, two and
/// three, and `Sweep` taking those with at most two to do. A filter over all
/// holds the third too, which it would be handed and refuse; a filter of
/// one token holds only those it would take, the first two; and with no
/// filter the reset arc takes, so holds, all three, as before.
#[test]
fn a_filter_over_all_holds_every_worker_it_would_be_handed_besides_those_it_takes() {
    for (sweeping, held) in [
        (Sweeping::AtMostTwo, 3),
        (Sweeping::AtMostTwoEach, 2),
        (Sweeping::Unfiltered, 3),
    ] {
        let case = format!("{sweeping:?}");
        let gates = [Gate::new(), Gate::new(), Gate::new()];
        let (nets, workers): (Vec<Net>, Vec<Worker>) = gates
            .iter()
            .zip([2, 2, 3])
            .map(|(gate, jobs)| worker(gate, jobs))
            .unzip();
        let mut depot = depot(nets, sweeping, None, None);
        let yard = depot.yard.id();
        let tokens = ids(&depot.net, depot.yard);
        let flying = busy(&mut depot.net, (yard, tokens[0]), workers[0]);
        choose(&mut depot, How::Step);
        assert!(waiting(&depot), "{case}");
        for at in 0..3 {
            if at < held {
                assert_held(&mut depot, (yard, tokens[at]), workers[at], &case);
            } else {
                assert!(
                    free(&mut depot, (yard, tokens[at]), workers[at]),
                    "{case}: worker {at} is free"
                );
            }
        }
        gates[0].open();
        lands(&mut depot.net, (yard, tokens[0]), &flying);
        for gate in &gates[1..] {
            gate.open();
        }
    }
}

/// `Sweep` takes the worker at `Bench` too, which has `Work` in flight; the
/// yard's workers are free, the second with three jobs, which its filter
/// refuses. Waiting for the bench, it holds every worker its filter would
/// be handed, both.
#[test]
fn while_sweep_waits_for_a_worker_at_another_place_its_filter_over_all_holds_the_yard_too() {
    let gates = [Gate::new(), Gate::new(), Gate::new()];
    let (benched, on_bench) = worker(&gates[0], 2);
    let (second, two) = worker(&gates[1], 2);
    let (third, three) = worker(&gates[2], 3);
    let mut depot = depot(vec![second, third], Sweeping::TwoToDo, Some(benched), None);
    let yard = depot.yard.id();
    let bench = depot.benched.expect("a bench");
    let [b, c] = ids(&depot.net, depot.yard)[..] else {
        panic!("two workers")
    };
    let flying = busy(&mut depot.net, bench, on_bench);
    choose(&mut depot, How::Step);
    assert!(waiting(&depot));
    assert_held(&mut depot, bench, on_bench, "the bench");
    assert_held(&mut depot, (yard, b), two, "the second");
    assert_held(&mut depot, (yard, c), three, "the third");

    gates[0].open();
    lands(&mut depot.net, bench, &flying);
    sweeps(&mut depot, How::Step);
    assert_eq!(swept(&depot), [2]);
    assert_eq!(ids(&depot.net, depot.yard), [c]);
    assert!(free(&mut depot, (yard, c), three));
    for gate in &gates[1..] {
        gate.open();
    }
}

/// `Inspect` reads the first worker, three jobs to do, which `Sweep`'s
/// filter would be handed and refuse; `Work` is in flight in the second.
/// Once `Work` has landed, `Sweep` still waits, for the worker `Inspect`
/// reads, a launched firing, so the hold lasts; once `Inspect` has landed,
/// `Sweep` fires, taking the third. The worker `Inspect` reads is not lent
/// while it does.
#[test]
fn the_hold_lasts_while_sweep_waits_for_a_worker_a_launched_firing_reads_that_its_filter_refuses() {
    let gates = [Gate::new(), Gate::new(), Gate::new()];
    let look = Gate::new();
    let (first, one) = worker(&gates[0], 3);
    let (second, two) = worker(&gates[1], 2);
    let (third, three) = worker(&gates[2], 2);
    let mut depot = depot(
        vec![first, second, third],
        Sweeping::TwoToDo,
        None,
        Some(look.clone()),
    );
    let yard = depot.yard.id();
    let [a, b, c] = ids(&depot.net, depot.yard)[..] else {
        panic!("three workers")
    };
    let inspect = depot.inspect.expect("Inspect");
    let reading = depot.net.fire(inspect).unwrap().expect("named");
    assert!(!reading.is_reserved());
    let flying = busy(&mut depot.net, (yard, b), two);
    choose(&mut depot, How::Step);
    assert_held(&mut depot, (yard, b), two, "Work in flight");
    assert_held(&mut depot, (yard, c), three, "Work in flight");
    assert!(
        matches!(
            depot.net.nested_scope(yard, a, |_| ()),
            Err(NetError::BeingRead { .. })
        ),
        "the worker Inspect reads is not lent"
    );

    gates[1].open();
    lands(&mut depot.net, (yard, b), &flying);
    choose(&mut depot, How::Step);
    assert!(waiting(&depot));
    assert_held(&mut depot, (yard, b), two, "Inspect reads the first");
    assert_held(&mut depot, (yard, c), three, "Inspect reads the first");

    look.open();
    let outcomes = depot.net.wait(&[reading]).unwrap();
    assert!(outcomes[0].landed(), "{outcomes:?}");
    sweeps(&mut depot, How::Step);
    assert_eq!(swept(&depot), [1]);
    assert_eq!(ids(&depot.net, depot.yard), [a, b]);
    assert!(free(&mut depot, (yard, a), one) && free(&mut depot, (yard, b), two));
    for gate in [&gates[0], &gates[2]] {
        gate.open();
    }
}
