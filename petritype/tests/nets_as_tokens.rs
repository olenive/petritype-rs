//! Nets as tokens (DESIGN §6.6).
//!
//! A token may carry Petri nets of its own. The engine runs them beside the
//! outer net (an unnamed `fire`, the drivers), lets the outer net read and
//! reach them (`nested`, a transition function through the arc that takes
//! the token, `nested_scope`), and *lifts* what they log into the outer log
//! as `Event::Nested`, at moments fixed by the lifting rules listed on that
//! variant. Most of what is tested here is those moments and that order;
//! the transit example (`examples/transit.rs`) is a city built on them,
//! whose journey runs under plain unnamed fires.

use std::fmt;

use petritype::drivers::{self, DriverError, Limits, Mode, RunSignal};
use petritype::{
    BuildError, Does, Event, FailureKind, Filter, FiringFailed, FiringId, InputToken, Launch, Lent,
    Nested, Net, NetBuilder, NetError, Out, Outcome, PassOn, PathStep, PlaceId, PlaceRef,
    PlacedToken, ReadArc, Stepping, TakeArc, TokenId, TransitionId,
};

use crate::support;
use support::{UNTIMED, Waiting, timeless};

/// An inner net with work to do: `Todo -> Work -> Done`, jobs arriving at
/// `Todo`, its port.
struct Worker {
    net: Net,
    todo: PlaceRef<u32>,
    done: PlaceRef<u32>,
    work: TransitionId,
}

fn worker(jobs: u32) -> Worker {
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    let done = b.place::<u32>("Done");
    b.port(todo);
    b.seed(todo, 0..jobs);
    let work = b
        .transition(
            "Work",
            (TakeArc::new(todo).named("todo"),),
            (done.named("done").passing_on("todo"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    Worker {
        net: b.build().expect("a worker builds"),
        todo,
        done,
        work,
    }
}

/// A token owning one net under a name, as a vehicle owns its cabin.
#[derive(Debug)]
struct Bus {
    inner: Net,
}

impl Nested for Bus {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("cabin", &self.inner)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("cabin", &mut self.inner)]
    }
}

/// A token owning two nets, to see the order `nets` gives them in.
#[derive(Debug)]
struct Pair {
    left: Net,
    right: Net,
}

impl Nested for Pair {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("left", &self.left), ("right", &self.right)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("left", &mut self.left), ("right", &mut self.right)]
    }
}

/// A transition function's failure.
#[derive(Debug)]
struct Refused;

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("refused")
    }
}

impl std::error::Error for Refused {}

/// The firing failure a fire ended with.
fn failure(error: NetError) -> FiringFailed {
    match error {
        NetError::FiringFailed(failed) => failed,
        other => panic!("a failed firing, not {other:?}"),
    }
}

/// The only token of a place.
fn only(net: &Net, place: PlaceId) -> TokenId {
    let mut tokens = net.tokens(place);
    let (token, _) = tokens.next().expect("one token");
    assert!(tokens.next().is_none(), "exactly one token");
    token
}

/// The inner net of the only token of a nested place.
fn inside(net: &Net, place: PlaceId) -> &Net {
    net.nested(place, only(net, place))
        .expect("a nested place")
        .remove(0)
        .1
}

/// An event with the wrapper taken off, and where it was: `None` for an event
/// of the net itself.
fn unwrap(event: &Event) -> (Option<(PlaceId, TokenId, &str)>, &Event) {
    match event {
        Event::Nested {
            place,
            token,
            net,
            event,
            ..
        } => (Some((*place, *token, net.as_str())), event),
        event => (None, event),
    }
}

/// Whether `events` are the two moments of one firing of `transition` in
/// the inner net at `at`, lifted: its `Launched`, then its `Landed` with
/// the same id.
fn lifted_firing(events: &[Event], at: (PlaceId, TokenId, &str), transition: TransitionId) -> bool {
    let [launched, landed] = events else {
        return false;
    };
    matches!(
        (unwrap(launched), unwrap(landed)),
        (
            (Some(a), Event::Launched { firing: f, transition: t, .. }),
            (Some(b), Event::Landed { firing: g, transition: u, .. }),
        ) if a == at && b == at && f == g && *t == transition && *u == transition
    )
}

fn take(arc: usize, place: PlaceId, id: TokenId) -> InputToken {
    InputToken {
        arc,
        place,
        id,
        does: Does::Take,
    }
}

fn placed(arc: usize, place: PlaceId, id: TokenId) -> PlacedToken {
    PlacedToken { arc, place, id }
}

// ----- declaring ----------------------------------------------------------

#[test]
fn a_bare_net_is_a_nested_token_with_no_name() {
    let Worker {
        net: inner,
        done,
        work,
        ..
    } = worker(1);
    let inner_id = inner.id();
    let mut b = NetBuilder::new();
    let desks = b.place_nested::<Net>("Desks");
    b.seed(desks, [inner]);
    let mut net = b.build().expect("builds");
    net.record_events(true);
    let token = only(&net, desks.id());

    let nets = net.nested(desks.id(), token).expect("nested");
    assert_eq!(nets.len(), 1);
    assert_eq!(nets[0].0, "");
    assert_eq!(nets[0].1.id(), inner_id);

    let fired = net
        .fire_choice_and_wait()
        .expect("nothing fails")
        .expect("work inside");
    assert_eq!(fired.transition(), work);
    assert_eq!(
        fired.path(),
        [PathStep::Token {
            place: desks.id(),
            token,
            net: String::new(),
        }]
    );
    assert_eq!(fired.nested_ids(), [inner_id]);
    assert_eq!(inside(&net, desks.id()).count(done.id()), 1);
    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        matches!(&events[..], [
                Event::Nested { net: a, nested_id: x, event: launched, .. },
                Event::Nested { net: b, nested_id: y, event: landed, .. },
            ] if a.is_empty() && b.is_empty() && *x == inner_id && *y == inner_id
                && matches!(**launched, Event::Launched { .. })
                && matches!(**landed, Event::Landed { .. })),
        "{events:?}"
    );
}

#[test]
fn nested_answers_only_for_a_nested_place_and_a_token_in_it() {
    let mut b = NetBuilder::new();
    let plain = b.place::<u32>("Plain");
    let depot = b.place_nested::<Bus>("Depot");
    b.seed(plain, [1]);
    b.seed(
        depot,
        [Bus {
            inner: worker(0).net,
        }],
    );
    let net = b.build().expect("builds");

    assert!(
        net.nested(plain.id(), only(&net, plain.id())).is_none(),
        "not nested"
    );
    assert!(
        net.nested(depot.id(), TokenId::new(99)).is_none(),
        "no such token"
    );
    assert!(
        net.nested(PlaceId::new(9), TokenId::new(0)).is_none(),
        "no such place"
    );
    let nets = net
        .nested(depot.id(), only(&net, depot.id()))
        .expect("the bus");
    assert_eq!(nets[0].0, "cabin");

    let places: Vec<(bool, Option<Stepping>)> = net
        .places()
        .map(|(_, info)| (info.nested, info.stepping))
        .collect();
    assert_eq!(
        places,
        [(false, None), (true, Some(Stepping::InnerFirst))],
        "only a nested place has a rule, inner first as built"
    );
    let topology = net.topology();
    assert!(!topology.places[0].nested && topology.places[1].nested);
}

#[test]
fn a_stepping_rule_on_a_place_that_holds_no_nets_is_a_build_error() {
    let mut b = NetBuilder::new();
    let plain = b.place::<u32>("Plain");
    let other = b.place::<u32>("Other");
    let desks = b.place_nested::<Net>("Desks");
    b.stepping(desks, Stepping::TakeTurns);
    b.stepping(plain, Stepping::Passive);
    b.stepping(other, Stepping::InnerFirst);
    let error = b.build().expect_err("Plain holds no nets");
    assert!(
        matches!(&error, BuildError::NotNested { place, .. } if place == "Plain"),
        "the first declared: {error:?}"
    );
    assert_eq!(
        error.to_string(),
        "place \"Plain\" is given a stepping rule but holds no nets; also, place \"Other\" is given \
         a stepping rule but holds no nets"
    );

    // After the build, the same refusal is the net's.
    let mut b = NetBuilder::new();
    let plain = b.place::<u32>("Plain");
    let desks = b.place_nested::<Net>("Desks");
    let mut net = b.build().expect("builds");
    let error = net
        .set_stepping(plain.id(), Stepping::Passive)
        .expect_err("Plain holds no nets");
    assert!(
        matches!(&error, petritype::NetError::NotNested { place, name }
            if *place == plain.id() && name == "Plain"),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        format!(
            "place \"Plain\" ({:?}) holds no nets, so it has no stepping rule",
            plain.id()
        )
    );
    assert!(matches!(
        net.set_stepping(PlaceId::new(9), Stepping::Passive),
        Err(petritype::NetError::NoSuchPlace { .. })
    ));
    net.set_stepping(desks.id(), Stepping::OuterFirst)
        .expect("Desks holds nets");
    assert_eq!(net.stepping(desks.id()), Some(Stepping::OuterFirst));
    assert_eq!(net.stepping(plain.id()), None);
}

/// A nested place records no cloner, and needs none for its arcs: a read
/// lends its token where it lies and a take moves it. A whole-net snapshot
/// is where the missing cloner shows.
#[test]
fn a_nested_place_is_a_no_clone_place() {
    /// A token that owns no net.
    #[derive(Debug)]
    struct Hollow;
    impl Nested for Hollow {
        fn nets(&self) -> Vec<(&str, &Net)> {
            Vec::new()
        }
        fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
            Vec::new()
        }
    }

    let mut b = NetBuilder::new();
    let shells = b.place_nested::<Hollow>("Shells");
    let out = b.place::<u32>("Out");
    b.seed(shells, [Hollow]);
    let peek = b
        .transition(
            "Peek",
            (ReadArc::new(shells).named("shells"),),
            (out.named("out"),),
            |_shell: &Hollow| (1_u32,),
        )
        .id();
    let mut net = b
        .build()
        .expect("a read of a place of nets builds: it lends the token where it lies");
    let shell = only(&net, shells.id());
    net.fire_and_wait(peek).expect("enabled");
    assert_eq!(only(&net, shells.id()), shell, "read, not taken");
    assert_eq!(net.count(out.id()), 1);

    let mut b = NetBuilder::new();
    let depot = b.place_nested::<Bus>("Depot");
    b.transition(
        "Scrap",
        (TakeArc::new(depot).named("depot"),),
        (),
        |_bus: Lent<Bus>| {},
    );
    b.build()
        .expect("a take of a place of nets builds: the engine keeps the token, so needs no clone");

    // A whole-net snapshot: without `serde` a nested place cannot be copied
    // at all; with it, its tokens are duplicated from their templates
    // (`tests/saving_and_duplicating.rs`), and an empty one has nothing to
    // duplicate.
    let mut b = NetBuilder::new();
    let depot = b.place_nested::<Bus>("Depot");
    let net = b.build().expect("builds");
    #[cfg(not(feature = "serde"))]
    assert!(matches!(
        net.snapshot(),
        Err(petritype::NetError::NoClonePlace { place, .. }) if place == depot.id()
    ));
    #[cfg(feature = "serde")]
    assert_eq!(
        net.snapshot()
            .expect("nothing to duplicate")
            .count(depot.id()),
        0
    );
}

#[test]
fn what_a_seeded_inner_net_logged_before_the_build_is_setup() {
    let Worker {
        net: mut inner,
        todo,
        ..
    } = worker(0);
    inner.record_events(true);
    inner.put(todo, 1);
    assert_eq!(inner.drain_events().count(), 1, "the inner net did log it");
    inner.put(todo, 2);

    let mut b = NetBuilder::new();
    let desks = b.place_nested::<Net>("Desks");
    b.seed(desks, [inner]);
    let mut net = b.build().expect("builds");
    net.record_events(true);
    assert_eq!(net.state_counter(), 0);

    net.fire_choice_and_wait()
        .expect("nothing fails")
        .expect("work inside");
    let events: Vec<Event> = net.drain_events().collect();
    assert_eq!(
        events.len(),
        2,
        "the firing's two moments and nothing older: {events:?}"
    );
    assert!(matches!(unwrap(&events[0]).1, Event::Launched { .. }));
    assert!(matches!(unwrap(&events[1]).1, Event::Landed { .. }));
}

// ----- running ------------------------------------------------------------

#[test]
fn step_deep_under_outer_first_goes_outer_first_then_place_order_then_token_order() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let outbox = b.place::<u32>("Outbox");
    b.port(inbox);
    let first = b.place_nested::<Net>("First");
    let second = b.place_nested::<Pair>("Second");
    b.stepping(first, Stepping::OuterFirst);
    b.stepping(second, Stepping::OuterFirst);
    b.seed(inbox, [1]);
    let a = worker(1);
    let b_ = worker(1);
    let (a_id, b_id) = (a.net.id(), b_.net.id());
    b.seed(first, [a.net, b_.net]);
    let (left, right) = (worker(1).net, worker(1).net);
    let (left_id, right_id) = (left.id(), right.id());
    b.seed(second, [Pair { left, right }]);
    let outer = b
        .transition(
            "Outer",
            (TakeArc::new(inbox).named("inbox"),),
            (outbox.named("outbox").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let mut net = b.build().expect("builds");

    let mut order = Vec::new();
    while let Some(fired) = net.fire_choice_and_wait().expect("nothing fails") {
        order.push(match (fired.path(), fired.nested_ids()) {
            ([], []) => {
                assert_eq!(fired.transition(), outer);
                ("outer".to_owned(), None)
            }
            (
                [
                    PathStep::Token {
                        place, net: name, ..
                    },
                ],
                [nested_id],
            ) => (format!("{place:?}/{name}"), Some(*nested_id)),
            other => unreachable!("this net has no subnet places: {other:?}"),
        });
        // Once, after the first inner firing: the outer net goes first again
        // as soon as it has something.
        if order.len() == 2 {
            net.put(inbox, 2);
        }
    }

    let first = format!("{:?}/", first.id());
    let second = format!("{:?}/", second.id());
    assert_eq!(
        order,
        [
            ("outer".to_owned(), None),
            (first.clone(), Some(a_id)),
            ("outer".to_owned(), None),
            (first, Some(b_id)),
            (format!("{second}left"), Some(left_id)),
            (format!("{second}right"), Some(right_id)),
        ],
    );
    assert!(net.is_quiescent_deep());
}

#[test]
fn quiescence_is_deep_and_enabled_stays_shallow() {
    let mut b = NetBuilder::new();
    let desks = b.place_nested::<Net>("Desks");
    b.seed(desks, [worker(1).net]);
    let mut net = b.build().expect("builds");

    assert!(net.enabled().is_empty(), "nothing out here");
    assert!(!net.is_quiescent_deep(), "but there is work inside");
    net.fire_choice_and_wait().expect("nothing fails");
    assert!(net.is_quiescent_deep());
}

#[test]
fn a_passive_place_is_stepped_only_by_the_program() {
    let mut b = NetBuilder::new();
    let machines = b.place_nested::<Net>("Machines");
    b.stepping(machines, Stepping::Passive);
    let Worker {
        net: inner,
        todo,
        done,
        work,
    } = worker(2);
    b.seed(machines, [inner]);
    let mut net = b.build().expect("builds");
    net.record_events(true);
    let machine = only(&net, machines.id());
    assert_eq!(
        net.places().next().expect("Machines").1.stepping,
        Some(Stepping::Passive)
    );

    // Left alone: the inner net has work, and nothing does it.
    assert!(net.is_quiescent_deep(), "a passive place does not count");
    assert_eq!(net.fire_choice_and_wait().expect("nothing fails"), None);
    let summary =
        drivers::run(&mut net, Mode::Sequential, Limits::default()).expect("nothing fails");
    assert_eq!((summary.quiesced, summary.counts.landed), (true, 0));
    assert_eq!(inside(&net, machines.id()).count(todo.id()), 2);

    // The program steps it once, and the step is lifted when the scope
    // returns.
    let stepped = net
        .nested_scope(machines.id(), machine, |nets| nets[0].1.step_one())
        .expect("a nested place")
        .expect("nothing fails");
    assert_eq!(stepped, Some(work));
    assert_eq!(inside(&net, machines.id()).count(done.id()), 1);
    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        lifted_firing(&events, (machines.id(), machine, ""), work),
        "{events:?}"
    );
    assert!(net.is_quiescent_deep(), "still not counted, with work left");
}

#[test]
fn two_levels_down_is_a_nested_inside_a_nested() {
    /// A passenger who carries luggage: a net inside a token inside a net.
    #[derive(Debug)]
    struct Passenger {
        luggage: Net,
    }
    impl Nested for Passenger {
        fn nets(&self) -> Vec<(&str, &Net)> {
            vec![("luggage", &self.luggage)]
        }
        fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
            vec![("luggage", &mut self.luggage)]
        }
    }

    let Worker {
        net: luggage,
        work: stow,
        done: stowed,
        ..
    } = worker(1);
    let luggage_id = luggage.id();
    let mut cabin = NetBuilder::new();
    let seats = cabin.place_nested::<Passenger>("Seats");
    cabin.seed(seats, [Passenger { luggage }]);
    let cabin = cabin.build().expect("the cabin builds");
    let cabin_id = cabin.id();

    let mut b = NetBuilder::new();
    let depot = b.place_nested::<Bus>("Depot");
    b.seed(depot, [Bus { inner: cabin }]);
    let mut net = b.build().expect("the city builds");
    net.record_events(true);
    let bus = only(&net, depot.id());
    let passenger = only(inside(&net, depot.id()), seats.id());
    assert!(!net.is_quiescent_deep(), "two levels down counts");

    let fired = net
        .fire_choice_and_wait()
        .expect("nothing fails")
        .expect("the luggage moves");
    assert_eq!(
        fired.path(),
        [
            PathStep::Token {
                place: depot.id(),
                token: bus,
                net: "cabin".to_owned(),
            },
            PathStep::Token {
                place: seats.id(),
                token: passenger,
                net: "luggage".to_owned(),
            },
        ]
    );
    assert_eq!(fired.nested_ids(), [cabin_id, luggage_id]);
    assert_eq!(fired.transition(), stow);
    assert_eq!(fired.net(), luggage_id, "the net it fired in");

    let events: Vec<Event> = net.drain_events().collect();
    assert_eq!(
        events.len(),
        2,
        "the firing's two moments, each doubly wrapped: {events:?}"
    );
    let innermost: Vec<&Event> = events
        .iter()
        .map(|event| {
            let Event::Nested {
                place,
                token,
                net: outer_name,
                nested_id,
                event,
            } = event
            else {
                panic!("wrapped: {event:?}");
            };
            assert_eq!(
                (*place, *token, outer_name.as_str(), *nested_id),
                (depot.id(), bus, "cabin", cabin_id)
            );
            let Event::Nested {
                place,
                token,
                net: inner_name,
                nested_id,
                event,
            } = &**event
            else {
                panic!("wrapped twice: {event:?}");
            };
            assert_eq!(
                (*place, *token, inner_name.as_str(), *nested_id),
                (seats.id(), passenger, "luggage", luggage_id)
            );
            &**event
        })
        .collect();
    assert!(
        matches!(innermost[..], [
                Event::Launched { transition: a, .. },
                Event::Landed { transition: b, .. },
            ] if *a == stow && *b == stow),
        "{innermost:?}"
    );

    // The middle net's log was emptied on the way up, one tick a moment.
    assert_eq!(inside(&net, depot.id()).state_counter(), 2);
    let luggage = inside(&net, depot.id())
        .nested(seats.id(), passenger)
        .expect("the passenger")
        .remove(0)
        .1;
    assert_eq!(luggage.count(stowed.id()), 1);
    assert!(net.is_quiescent_deep());
}

#[test]
fn the_concurrent_driver_reaches_deep_quiescence() {
    let mut b = NetBuilder::new();
    let desks = b.place_nested::<Net>("Desks");
    let shelf = b.place_nested::<Net>("Shelf");
    let inbox = b.place::<u32>("Inbox");
    let outbox = b.place::<u32>("Outbox");
    let Worker {
        net: inner,
        todo,
        done,
        ..
    } = worker(2);
    b.seed(desks, [inner, worker(1).net]);
    b.seed(inbox, [1, 2]);
    b.transition(
        "Double",
        (TakeArc::new(inbox).named("inbox"),),
        (outbox.named("outbox"),),
        |n: Lent<u32>| (*n * 2,),
    );
    // Collect a desk once its work is done: an outer filter reading an inner
    // marking, so the outer sweep has to look again after inner firings.
    b.transition(
        "Collect",
        (TakeArc::new(desks)
            .filter(Filter::function("work_done", move |desk: &Net| {
                desk.count(todo.id()) == 0
            }))
            .named("desks"),),
        (shelf.named("shelf").passing_on("desks"),),
        |desk: Lent<Net>| (desk.pass_on(),),
    );
    let mut net = b.build().expect("builds");

    let summary =
        drivers::run(&mut net, Mode::Concurrent, Limits::default()).expect("nothing fails");
    assert!(summary.quiesced);
    assert_eq!(
        summary.counts.landed,
        2 + 3 + 2,
        "two doubles, three jobs, two collections"
    );
    assert!(net.is_quiescent_deep());
    assert!(net.in_flight().is_empty());
    assert_eq!(net.count(desks.id()), 0);
    assert_eq!(net.count(shelf.id()), 2);
    let done_counts: Vec<usize> = net
        .tokens(shelf.id())
        .map(|(token, _)| {
            net.nested(shelf.id(), token).expect("nested")[0]
                .1
                .count(done.id())
        })
        .collect();
    assert_eq!(done_counts.iter().sum::<usize>(), 3);
}

#[test]
fn run_indefinitely_steps_inner_nets_in_both_modes() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let mut b = NetBuilder::new();
        let desks = b.place_nested::<Net>("Desks");
        let Worker {
            net: inner, done, ..
        } = worker(2);
        b.seed(desks, [inner]);
        let mut net = b.build().expect("builds");

        let bell = RunSignal::new();
        let summary = drivers::run_indefinitely(&mut net, mode, None, &bell, |net| {
            if net.is_quiescent_deep() {
                bell.stop();
            }
        })
        .expect("nothing fails");
        assert!(net.is_quiescent_deep(), "{mode:?}");
        assert_eq!(summary.counts.landed, 2, "{mode:?}: both inner firings");
        assert_eq!(inside(&net, desks.id()).count(done.id()), 2);
    }
}

#[test]
fn limits_count_inner_launches() {
    let build = || {
        let mut b = NetBuilder::new();
        let desks = b.place_nested::<Net>("Desks");
        b.seed(desks, [worker(3).net]);
        b.build().expect("builds")
    };

    let mut net = build();
    let limited = Limits {
        stop_after_n_firings: Some(2),
        ..Limits::default()
    };
    let summary = drivers::run(&mut net, Mode::Sequential, limited).expect("nothing fails");
    assert_eq!((summary.quiesced, summary.counts.landed), (false, 2));

    for mode in [Mode::Sequential, Mode::Concurrent] {
        let mut net = build();
        let fuse = Limits {
            error_after_n_firings: Some(2),
            ..Limits::default()
        };
        let error = drivers::run(&mut net, mode, fuse).expect_err("three jobs, a fuse of two");
        assert!(
            matches!(&error, DriverError::TooManyFirings { name, summary, .. }
                if name == "Work" && summary.counts.landed == 2),
            "{mode:?}: {error:?}"
        );
    }
}

// ----- the net's choice, inside -------------------------------------------

/// `In -Move-> Out`, holding `items`; `Move` refuses 13.
fn bin(items: &[u32]) -> Net {
    #[derive(Debug)]
    struct Refused;
    impl std::fmt::Display for Refused {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("refused")
        }
    }
    impl std::error::Error for Refused {}
    let mut b = NetBuilder::new();
    let input = b.place::<u32>("In");
    let output = b.place::<u32>("Out");
    b.seed(input, items.iter().copied());
    b.transition(
        "Move",
        (TakeArc::new(input).named("input"),),
        (output.named("output"),),
        |n: Lent<u32>| -> Result<(u32,), Refused> {
            if *n == 13 { Err(Refused) } else { Ok((*n,)) }
        },
    );
    b.build().unwrap()
}

/// An unnamed `fire` takes an inner-first net's turn before the outer net's
/// own, though the outer net has work, and never a passive net's.
#[test]
fn an_unnamed_fire_fires_an_inner_first_net_before_the_outer_one_and_never_a_passive_one() {
    let mut b = NetBuilder::new();
    let ready = b.place::<u32>("Ready");
    let done = b.place::<u32>("Done");
    let shelf = b.place_nested::<Net>("Shelf");
    let lazy = b.place_nested::<Net>("Lazy");
    b.stepping(lazy, Stepping::Passive);
    b.seed(ready, [1]);
    b.seed(shelf, [bin(&[1])]);
    b.seed(lazy, [bin(&[2])]);
    b.transition(
        "Out Here",
        (TakeArc::new(ready).named("ready"),),
        (done.named("done").passing_on("ready"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    let mut net = b.build().unwrap();
    net.record_events(true);
    assert!(!net.enabled().is_empty(), "the outer net has work");
    let out_here = net.transition_named("Out Here").unwrap();

    let fired = net.fire_with(None, Launch::WAIT).unwrap();
    let fired = fired.expect("the shelf's bin had work");
    assert!(matches!(fired.path(), [PathStep::Token { place, .. }] if *place == shelf.id()));
    assert!(fired.outcome().is_some_and(Outcome::landed), "{fired:?}");
    assert_eq!(
        net.count(ready.id()),
        1,
        "the outer transition was not fired"
    );
    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        matches!(&events[..], [
                Event::Nested { place: a, event: launched, .. },
                Event::Nested { place: b, event: landed, .. },
            ] if *a == shelf.id() && *b == shelf.id()
                && matches!(**launched, Event::Launched { .. })
                && matches!(**landed, Event::Landed { .. })),
        "lifted by the time it returns: {events:?}"
    );
    assert_eq!(
        net.counts().landed,
        0,
        "an inner firing is not the outer net's"
    );

    // Then the outer net's own, and then nothing: the passive bin is never
    // stepped.
    let fired = net.fire_choice_and_wait().unwrap().expect("Out Here");
    assert_eq!((fired.transition(), fired.path()), (out_here, &[][..]));
    assert_eq!(
        net.fire(None).unwrap(),
        None,
        "the passive bin is never stepped"
    );
}

/// A failure inside is the outcome of the firing an unnamed `fire` hands
/// back, which says where it was.
#[test]
fn an_unnamed_fire_reports_an_inner_failure_with_its_path() {
    let mut b = NetBuilder::new();
    let shelf = b.place_nested::<Net>("Shelf");
    b.seed(shelf, [bin(&[13])]);
    let mut net = b.build().unwrap();
    net.record_events(true);
    let fired = net
        .fire_with(None, Launch::WAIT)
        .expect("a failure is not refused")
        .expect("the bin has work");
    let failed = fired
        .outcome()
        .and_then(Outcome::failure)
        .expect("Move refuses 13");
    assert_eq!(fired.path(), failed.path);
    assert_eq!(&*failed.name, "Move");
    assert!(
        matches!(&failed.path[..], [PathStep::Token { place, net, .. }] if *place == shelf.id() && net.is_empty()),
        "{:?}",
        failed.path
    );
    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        matches!(&events[..], [
                Event::Nested { event: launched, .. },
                Event::Nested { event: failed, .. },
            ] if matches!(**launched, Event::Launched { .. })
                && matches!(**failed, Event::Failed { kind: FailureKind::TransitionFunction, .. })),
        "{events:?}"
    );
}

// ----- reaching inside ----------------------------------------------------

/// What a transition function writes into a net it reaches lands with its
/// firing, so a failed firing leaves the net as it was.
#[test]
fn a_failing_transition_function_restores_its_tokens_and_its_inner_write_never_lands() {
    let Worker {
        net: cabin,
        todo: door,
        ..
    } = worker(0);
    let mut b = NetBuilder::new();
    let platform = b.place::<u32>("Platform");
    let depot = b.place_nested::<Bus>("Depot");
    b.seed(platform, [42]);
    b.seed(depot, [Bus { inner: cabin }]);
    let board = b
        .transition(
            "Board",
            (
                TakeArc::new(platform).named("platform"),
                TakeArc::new(depot).reaching(["Todo"]).named("depot"),
            ),
            (depot.named("depot").passing_on("depot"),),
            move |passenger: Lent<u32>, bus: Lent<Bus>| -> Result<(PassOn<Bus>,), Refused> {
                bus.nets()[0]
                    .1
                    .put(door, *passenger)
                    .expect("at a port the arc reaches");
                Err(Refused)
            },
        )
        .id();
    let mut net = b.build().expect("builds");
    net.record_events(true);
    let waiting = only(&net, platform.id());
    let bus = only(&net, depot.id());

    let failure = failure(net.step_one().expect_err("the function refuses"));
    assert_eq!(failure.transition, board);
    assert!(failure.path.is_empty(), "the outer net's own transition");

    assert_eq!(only(&net, platform.id()), waiting, "back on the platform");
    assert_eq!(only(&net, depot.id()), bus, "the bus is back, with its id");
    let inner = inside(&net, depot.id());
    assert_eq!(inner.count(door.id()), 0, "the write inside never landed");
    assert_eq!(inner.state_counter(), 0, "the cabin changed in no way");

    let events: Vec<Event> = timeless(net.drain_events());
    assert_eq!(
        events,
        [
            Event::Launched {
                firing: FiringId::new(1),
                transition: board,
                launched_at: UNTIMED,
                tokens: Some(vec![
                    take(0, platform.id(), waiting),
                    take(1, depot.id(), bus)
                ]),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
                amounts: vec![],
            },
            Event::Failed {
                firing: FiringId::new(1),
                transition: board,
                kind: FailureKind::TransitionFunction,
                error: String::from("refused"),
                put_back: vec![
                    placed(0, platform.id(), waiting),
                    placed(1, depot.id(), bus)
                ],
                abandoned: false,
                amounts: vec![],
            },
        ],
        "nothing inside to lift"
    );
}

#[test]
fn nested_scope_lifts_when_it_returns_and_only_what_changed() {
    let Worker {
        net: inner, todo, ..
    } = worker(0);
    let mut b = NetBuilder::new();
    let plain = b.place::<u32>("Plain");
    let depot = b.place_nested::<Bus>("Depot");
    b.seed(plain, [1]);
    b.seed(depot, [Bus { inner }]);
    // Exposed, so that the program may write inside through `nested_scope`: an
    // encapsulated net shields the nets inside it.
    b.exposed();
    let mut net = b.build().expect("builds");
    net.record_events(true);
    let bus = only(&net, depot.id());

    let names = net
        .nested_scope(depot.id(), bus, |nets| {
            nets.iter()
                .map(|(name, _)| name.to_string())
                .collect::<Vec<_>>()
        })
        .expect("nested");
    assert_eq!(names, ["cabin"]);
    assert_eq!(
        net.drain_events().count(),
        0,
        "nothing changed, nothing said"
    );
    assert_eq!(net.state_counter(), 0);

    let added = net
        .nested_scope(depot.id(), bus, |nets| {
            let cabin = &mut *nets[0].1;
            (cabin.put(todo, 1), cabin.put(todo, 2))
        })
        .expect("nested");
    let events: Vec<Event> = net.drain_events().collect();
    let added_inside: Vec<TokenId> = events
        .iter()
        .map(|event| match unwrap(event) {
            (Some((place, token, "cabin")), Event::Added { token: inner, .. })
                if place == depot.id() && token == bus =>
            {
                *inner
            }
            other => panic!("only lifted additions: {other:?}"),
        })
        .collect();
    assert_eq!(added_inside, [added.0, added.1]);
    assert_eq!(net.state_counter(), 2, "one tick per lifted event");

    let plain_token = only(&net, plain.id());
    assert!(matches!(
        net.nested_scope(plain.id(), plain_token, |_| ()),
        Err(NetError::NotNested { place, .. }) if place == plain.id()
    ));
    assert!(matches!(
        net.nested_scope(depot.id(), TokenId::new(99), |_| ()),
        Err(NetError::NoSuchToken { place, .. }) if place == depot.id()
    ));
}

// ----- the lifting rules --------------------------------------------------

#[test]
fn rule_1_an_inner_firing_is_lifted_at_once_under_where_the_token_sits() {
    let Worker {
        net: inner, work, ..
    } = worker(1);
    let inner_id = inner.id();
    let mut b = NetBuilder::new();
    let depot = b.place_nested::<Bus>("Depot");
    b.seed(depot, [Bus { inner }]);
    let mut net = b.build().expect("builds");
    net.record_events(true);
    let bus = only(&net, depot.id());

    net.fire_choice_and_wait().expect("nothing fails");
    assert_eq!(net.state_counter(), 2, "the firing's two moments");
    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        lifted_firing(&events, (depot.id(), bus, "cabin"), work),
        "{events:?}"
    );
    assert!(
        events.iter().all(
            |event| matches!(event, Event::Nested { nested_id, .. } if *nested_id == inner_id)
        ),
        "{events:?}"
    );
}

/// Rule 2: what a transition function wrote into the net of a token that
/// lands is logged before the event that ends the firing, under the place
/// and the id that event announces for it: the id it kept when passed on, a
/// new one when carried on, which a reader of the log meets first in the
/// `Nested`.
#[test]
fn rule_2_a_token_that_lands_speaks_before_the_event_that_ends_its_firing() {
    for (split, carried_on) in [(false, false), (true, false), (false, true), (true, true)] {
        let Worker {
            net: inner, todo, ..
        } = worker(0);
        let mut b = NetBuilder::new();
        let yard = b.place_nested::<Bus>("Yard");
        let shop = b.place_nested::<Bus>("Shop");
        b.seed(yard, [Bus { inner }]);
        // A bus carried on is a new token; one passed on is the one taken.
        let to_shop = if carried_on {
            shop.named("shop")
        } else {
            shop.named("shop").passing_on("yard")
        };
        let paint = b
            .transition(
                "Paint",
                (TakeArc::new(yard).reaching(["Todo"]).named("yard"),),
                (to_shop,),
                move |bus: Lent<Bus>| {
                    bus.nets()[0]
                        .1
                        .put(todo, 1)
                        .expect("at a port the arc reaches");
                    if carried_on {
                        (Out::from(bus.carry_on(Bus {
                            inner: Net::stand_in(),
                        })),)
                    } else {
                        (bus.pass_on().into(),)
                    }
                },
            )
            .id();
        let mut net = b.build().expect("builds");
        net.record_events(true);
        let old = only(&net, yard.id());

        if split {
            let firing = net.fire(paint).expect("enabled").expect("named");
            let outcomes = net.wait(&[firing]).expect("its own");
            assert!(outcomes[0].landed(), "nothing fails: {outcomes:?}");
        } else {
            net.fire_and_wait(paint).expect("enabled");
        }
        let new = only(&net, shop.id());
        assert_eq!(old == new, !carried_on, "passed on, the bus keeps its id");

        let events: Vec<Event> = net.drain_events().collect();
        let last = events.len() - 1;
        assert!(
            matches!(&events[last], Event::Landed { produced, .. }
                if *produced == [placed(0, shop.id(), new)]),
            "the firing ends the log: {events:?}"
        );
        assert!(
            matches!(
                unwrap(&events[last - 1]),
                (Some((place, token, "cabin")), Event::Added { .. }) if place == shop.id() && token == new
            ),
            "the write, just before, under the id the firing announces: {events:?}"
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, Event::Nested { .. }))
                .count(),
            1,
            "{events:?}"
        );
    }
}

/// A token that arrives speaks after the event that announces it. One
/// that leaves would speak before its event, but no token sits in a place
/// with anything left to say: every change inside is lifted as it is made.
#[test]
fn rule_3_arriving_tokens_speak_after_the_event_that_announces_them() {
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Bus>("Yard");
    // Buses come and go from outside: the yard is a port.
    b.port(yard);
    b.seed(
        yard,
        [Bus {
            inner: worker(0).net,
        }],
    );
    let mut net = b.build().expect("the yard builds");
    net.record_events(true);

    // Arriving: a bus whose cabin already logged something.
    let Worker {
        net: mut cabin,
        todo: cabin_todo,
        ..
    } = worker(0);
    cabin.put(cabin_todo, 1);
    let arrived = net.put(yard, Bus { inner: cabin });
    let events: Vec<Event> = net.drain_events().collect();
    assert_eq!(
        events[0],
        Event::Added {
            place: yard.id(),
            token: arrived,
            firing: None,
        }
    );
    assert!(
        matches!(unwrap(&events[1]), (Some((_, token, "cabin")), Event::Added { .. }) if token == arrived)
    );
    assert_eq!(events.len(), 2);

    // Leaving: the front bus has nothing left to say, so its `Removed` is
    // all.
    let front = net.tokens(yard.id()).next().expect("the first bus").0;
    net.remove(yard.id(), front).expect("the bus is there");
    let events: Vec<Event> = net.drain_events().collect();
    assert_eq!(
        events,
        [Event::Removed {
            place: yard.id(),
            token: front,
            firing: None,
        }]
    );

    // Replacing: the `Mutated`, then the new value's words.
    let Worker {
        net: mut fresh,
        todo: fresh_todo,
        ..
    } = worker(0);
    fresh.put(fresh_todo, 9);
    net.replace(yard, arrived, Bus { inner: fresh })
        .expect("the bus is there");
    let shapes: Vec<&str> = net
        .drain_events()
        .map(|event| match event {
            Event::Nested { token, .. } if token == arrived => "nested",
            Event::Mutated { token, .. } if token == arrived => "mutated",
            other => panic!("unexpected: {other:?}"),
        })
        .collect();
    assert_eq!(shapes, ["mutated", "nested"]);

    // And `set_tokens` is both: everything out, everything in.
    let Worker {
        net: mut fresh,
        todo: fresh_todo,
        ..
    } = worker(0);
    fresh.put(fresh_todo, 3);
    net.set_tokens(yard, [Bus { inner: fresh }]);
    let events: Vec<Event> = net.drain_events().collect();
    assert!(matches!(events[0], Event::Removed { token, .. } if token == arrived));
    let added = only(&net, yard.id());
    assert_eq!(
        events[1],
        Event::Added {
            place: yard.id(),
            token: added,
            firing: None,
        }
    );
    assert!(
        matches!(unwrap(&events[2]), (Some((_, token, "cabin")), Event::Added { .. }) if token == added)
    );
    assert_eq!(events.len(), 3);
}

// ----- failures -----------------------------------------------------------

/// A bus whose cabin has one job that fails, behind a `Depot`.
fn breakdown() -> (Net, PlaceRef<Bus>, TransitionId) {
    let mut cabin = NetBuilder::new();
    let todo = cabin.place::<u32>("Todo");
    cabin.seed(todo, [1]);
    let fail = cabin
        .transition(
            "Break",
            (TakeArc::new(todo).named("todo"),),
            (),
            |_: Lent<u32>| -> Result<(), Refused> { Err(Refused) },
        )
        .id();
    let cabin = cabin.build().expect("the cabin builds");
    let mut b = NetBuilder::new();
    let depot = b.place_nested::<Bus>("Depot");
    b.seed(depot, [Bus { inner: cabin }]);
    (b.build().expect("builds"), depot, fail)
}

#[test]
fn an_inner_failure_says_where_it_happened() {
    let (mut net, depot, fail) = breakdown();
    net.record_events(true);
    let bus = only(&net, depot.id());

    let fired = net
        .fire_with(None, Launch::WAIT)
        .expect("a failure is not refused")
        .expect("the inner function runs");
    let failure = fired
        .outcome()
        .and_then(Outcome::failure)
        .expect("the inner function refuses");
    assert_eq!(fired.path(), failure.path);
    assert_eq!(failure.transition, fail);
    assert_eq!(&*failure.name, "Break");
    assert_eq!(
        failure.path,
        [PathStep::Token {
            place: depot.id(),
            token: bus,
            net: "cabin".to_owned()
        }]
    );
    let cabin = net.nested(depot.id(), bus).unwrap()[0].1.id();
    assert_eq!(
        failure.to_string(),
        format!(
            "transition \"Break\" ({fail:?}) in net \"{cabin:?}\", which token {bus} at place \
             \"Depot\" carries, failed: refused"
        ),
        "the nets and the place by name"
    );
    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        matches!(
            unwrap(&events[0]),
            (Some((_, token, "cabin")), Event::Launched { .. }) if token == bus
        ),
        "{events:?}"
    );
    assert!(
        matches!(
            unwrap(&events[1]),
            (Some((_, token, "cabin")), Event::Failed { kind: FailureKind::TransitionFunction, .. }) if token == bus
        ),
        "{events:?}"
    );
}

#[test]
fn drivers_stop_on_an_inner_failure() {
    let (mut net, _, _) = breakdown();
    let error = drivers::run(&mut net, Mode::Sequential, Limits::default()).expect_err("Stop");
    assert!(
        matches!(&error, DriverError::FiringFailed { error, summary }
            if error.path.len() == 1 && summary.counts.failed == 1),
        "{error:?}"
    );
}

// ----- the wire -----------------------------------------------------------

#[cfg(feature = "serde")]
mod wire {
    use super::*;
    use petritype::serde_json::{self, json};

    #[test]
    fn a_nested_event_carries_its_inner_event_under_inner() {
        let Worker {
            net: inner,
            todo,
            done,
            work,
        } = worker(1);
        let inner_id = inner.id();
        let job = only(&inner, todo.id());
        let mut b = NetBuilder::new();
        let depot = b.place_nested::<Bus>("Depot");
        b.seed(depot, [Bus { inner }]);
        let mut net = b.build().expect("builds");
        net.record_events(true);
        net.fire_choice_and_wait().expect("nothing fails");
        let events: Vec<Event> = timeless(net.drain_events());

        let wrapped = |inner: serde_json::Value| {
            json!({
                "event": "nested",
                "place": depot.id(),
                "token": 0,
                "net": "cabin",
                "nested_id": inner_id.get(),
                "inner": inner,
            })
        };
        assert_eq!(
            serde_json::to_value(&events).unwrap(),
            json!([
                wrapped(json!({
                    "event": "launched",
                    "firing": 1,
                    "transition": work,
                    "launched_at": {"secs_since_epoch": 0, "nanos_since_epoch": 0},
                    "tokens": [{"arc": 0, "place": todo.id(), "id": job, "does": "take"}],
                })),
                wrapped(json!({
                    "event": "landed",
                    "firing": 1,
                    "transition": work,
                    "produced": [{"arc": 0, "place": done.id(), "id": job}],
                })),
            ]),
        );
        assert_eq!(
            serde_json::to_value(inner_id).unwrap(),
            json!(inner_id.get())
        );
    }

    #[test]
    fn a_topology_marks_nested_places_and_their_rules_and_only_those() {
        let mut b = NetBuilder::new();
        let _plain = b.place::<u32>("Plain");
        let depot = b.place_nested::<Bus>("Depot");
        let _yard = b.place_nested::<Bus>("Yard");
        b.stepping(depot, Stepping::Passive);
        let net = b.build().expect("builds");
        let bus = std::any::type_name::<Bus>();
        assert_eq!(
            serde_json::to_value(net.topology()).unwrap()["places"],
            json!([
                {"id": 0, "name": "Plain", "type_name": "u32", "serializable": false},
                {"id": 1, "name": "Depot", "type_name": bus,
                 "serializable": false, "nested": true, "stepping": "passive"},
                {"id": 2, "name": "Yard", "type_name": bus,
                 "serializable": false, "nested": true, "stepping": "inner_first"},
            ]),
        );
        let names = [
            Stepping::InnerFirst,
            Stepping::TakeTurns,
            Stepping::OuterFirst,
            Stepping::Passive,
        ]
        .map(|stepping| serde_json::to_value(stepping).unwrap());
        assert_eq!(
            names,
            ["inner_first", "take_turns", "outer_first", "passive"].map(|name| json!(name)),
            "the protocol's names"
        );
    }
}
