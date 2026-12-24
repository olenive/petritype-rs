//! Three sentences of the rules, each held by a net of its own: a designer's
//! wait between tries has a name of its own among the functions of its net
//! (`rules/nets-and-tokens.md` 15); a step tries its inline firings again
//! once it has landed each (`rules/firing.md` 27); and a net-time deadline
//! covers the placement function (`rules/time.md` 17, `rules/arcs.md` 15).
//! No test sleeps: a clock follows a source moved by hand.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::{
    BindingFunction, BuildError, Candidates, Clock, Event, FailureKind, Filter, Guard, Launch,
    Lent, ManualTime, NetBuilder, Offered, Outcome, Placement, PlacementFunction, Priority,
    ResetArc, Selector, TakeArc, Timing, TransitionBuilder,
};

/// Declares what shares its name with `Charge`'s wait on the net, or on
/// `Other`, or on neither.
type Declares = (
    fn(&mut NetBuilder),
    fn(TakeArc<u32>) -> TakeArc<u32>,
    fn(&mut TransitionBuilder<'_>),
);

fn wait() -> Timing {
    Timing::wait_function("w", (), |start: SystemTime, _: u32| Some(start))
}

fn another_wait() -> Timing {
    Timing::wait_function("w", (), |start: SystemTime, number: u32| {
        start.checked_add(Duration::from_secs(u64::from(number)))
    })
}

fn timing() -> Timing {
    Timing::function("w", (), |start: SystemTime| Some(start))
}

/// The build of a net whose `Charge` waits by `w` between its tries, beside
/// `Other`, which declares what `declares` says.
fn built((on_net, on_arc, on_other): Declares) -> Result<(), BuildError> {
    let mut b = NetBuilder::new();
    on_net(&mut b);
    let orders = b.place::<u32>("Orders");
    let take = (TakeArc::new(orders).named("order"),);
    b.transition("Charge", take, (), |_: Lent<u32>| ())
        .tries(2)
        .wait_between_tries(wait());
    let take = (on_arc(TakeArc::new(orders)).named("order"),);
    let mut other = b.transition("Other", take, (), |_: Lent<u32>| ());
    on_other(&mut other);
    b.build().map(drop)
}

#[test]
fn a_wait_named_as_another_function_of_its_net_is_refused_at_build() {
    let same = |arc| arc;
    let others: [(&str, Declares); 8] = [
        (
            r#"the wait between tries of transition "Other" is named "w", as a function of the wait between tries of transition "Charge" is"#,
            (
                |_| {},
                same,
                |other| {
                    other.tries(2).wait_between_tries(another_wait());
                },
            ),
        ),
        (
            r#"the wait between tries of transition "Charge" is named "w", as a function of the net's wait between tries is"#,
            (
                |b| {
                    b.tries(2).wait_between_tries(another_wait());
                },
                same,
                |_| {},
            ),
        ),
        (
            r#"the wait between tries of transition "Charge" is named "w", as a function of the timing of transition "Other" is"#,
            (
                |_| {},
                same,
                |other| {
                    other.timing(timing());
                },
            ),
        ),
        (
            r#"the wait between tries of transition "Charge" is named "w", as a function of the net-time deadline of transition "Other" is"#,
            (
                |_| {},
                same,
                |other| {
                    other.net_time_deadline(timing());
                },
            ),
        ),
        (
            r#"the wait between tries of transition "Charge" is named "w", as a function of the priority of transition "Other" is"#,
            (
                |_| {},
                same,
                |other| {
                    other.priority(Priority::function("w", ("order",), |_: &u32| 1.0));
                },
            ),
        ),
        (
            r#"the guard of transition "Other" is named "w", as a function of the wait between tries of transition "Charge" is"#,
            (
                |_| {},
                same,
                |other| {
                    other.guard(Guard::function("w", ("order",), |_: &u32| true));
                },
            ),
        ),
        (
            r#"input arc "order" of transition "Other" has a filter named "w", as a function of the wait between tries of transition "Charge" is"#,
            (
                |_| {},
                |arc| arc.filter(Filter::function("w", |_: &u32| true)),
                |_| {},
            ),
        ),
        (
            r#"the wait between tries of transition "Charge" is named "w", as a function of the net's selector is"#,
            (
                |b| {
                    b.selector(Selector::function("w", (), |offered: &[Offered<'_>]| {
                        offered.first().map(|each| each.transition)
                    }));
                },
                same,
                |_| {},
            ),
        ),
    ];
    for (what, declares) in others {
        assert!(
            matches!(built(declares), Err(BuildError::DuplicateFunctionName { name, .. }) if name == "w"),
            "{what}"
        );
    }
    // One function may be the wait of several.
    let one: Declares = (
        |_| {},
        same,
        |other| {
            other.tries(2).wait_between_tries(wait());
        },
    );
    built(one).expect("one name for one function");
}

/// So is one named as a placement function, declared with its transition
/// function, or as a binding function, which decides an arc of all.
#[test]
fn a_wait_named_as_a_placement_or_a_binding_function_is_refused_at_build() {
    fn all<'a>(orders: Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)> {
        Some((orders.iter().copied().collect(),))
    }
    for placement in [true, false] {
        let mut b = NetBuilder::new();
        let orders = b.place::<u32>("Orders");
        let paid = b.place::<u32>("Paid");
        let out = paid.named("paid");
        let to = out.arc_ref();
        let place = move |paid: u32| Placement::new().along(&to, paid);
        let name = if placement { "w" } else { "to paid" };
        let sum = |orders: Vec<Lent<u32>>| orders.iter().map(|order| **order).sum::<u32>();
        let mut charge = b.transition(
            "Charge",
            (ResetArc::new(orders).named("orders"),),
            (out,),
            sum.placement_function(name, place),
        );
        charge.tries(2).wait_between_tries(wait());
        if !placement {
            charge.binding_function(BindingFunction::function(
                "w",
                ("orders",),
                ("orders",),
                all,
            ));
        }
        assert!(
            matches!(b.build(), Err(BuildError::DuplicateFunctionName { name, .. }) if name == "w"),
            "placement {placement}"
        );
    }
}

/// Three inline firings of one step whose tries fail, each next try due as
/// its last failed: the step runs every first try and lands each, then runs
/// the second ones, in the order launched.
#[test]
fn a_step_tries_its_inline_firings_again_once_it_has_landed_each() {
    let called: Arc<Mutex<Vec<String>>> = Arc::default();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(SystemTime::UNIX_EPOCH));
    b.exposed();
    for name in ["A", "B", "C"] {
        let place = b.place::<u32>(format!("{name} In"));
        b.seed(place, [1]);
        let (called, tries) = (Arc::clone(&called), Mutex::new(0));
        b.transition(
            name,
            (TakeArc::new(place).named("in"),),
            (),
            move |_: Lent<u32>| {
                let mut tries = tries.lock().unwrap();
                *tries += 1;
                called.lock().unwrap().push(format!("{name}{tries}"));
                match *tries {
                    1 => Err(std::io::Error::other("declined")),
                    _ => Ok(()),
                }
            },
        )
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(Duration::ZERO));
    }
    let mut net = b.build().unwrap();
    net.record_events(true);
    assert_eq!(net.step().unwrap().len(), 3);
    assert_eq!(
        *called.lock().unwrap(),
        ["A1", "B1", "C1", "A2", "B2", "C2"]
    );
    let told: Vec<_> = net
        .drain_events()
        .filter_map(|event| match event {
            Event::TryFailed { firing, .. } => Some(("failed", firing.get())),
            Event::TryLaunched { firing, .. } => Some(("again", firing.get())),
            _ => None,
        })
        .collect();
    let of = |what| [1, 2, 3].map(|firing| (what, firing));
    assert_eq!(told, [of("failed"), of("again")].concat());
}

/// A deadline 5 s after the launch, the transition function returning at
/// once: a placement function that ends at 4 s lands its firing, and one
/// that ends at 6 s fails it as past its deadline; so on the calling thread
/// and on one of its own.
#[test]
fn a_net_time_deadline_covers_the_placement_function() {
    let secs = Duration::from_secs;
    for inline in [true, false] {
        for (ends, lands) in [(4, true), (6, false)] {
            let case = format!("inline {inline}, ends at {ends} s");
            let hand = ManualTime::new(SystemTime::UNIX_EPOCH);
            let mut b = NetBuilder::new();
            b.clock(
                Clock::simulated(SystemTime::UNIX_EPOCH)
                    .rate(1.0)
                    .source(hand.clone()),
            );
            b.exposed();
            let orders = b.place::<u32>("Orders");
            b.seed(orders, [1]);
            let paid = b.place::<u32>("Paid");
            let out = paid.named("paid");
            let to = out.arc_ref();
            let mut charge = b.transition(
                "Charge",
                (TakeArc::new(orders).named("order"),),
                (out,),
                (|order: Lent<u32>| *order).placement_function("to paid", move |order: u32| {
                    hand.move_on(secs(ends));
                    Placement::new().along(&to, order)
                }),
            );
            charge
                .net_time_deadline(Timing::after(secs(5)))
                .real_time_limit(secs(600));
            if inline {
                charge.inline();
            }
            let charge = charge.id();
            let mut net = b.build().unwrap();
            let firing = net.fire_with(charge, Launch::WAIT).unwrap().expect("named");
            assert_eq!(net.count(paid.id()), usize::from(lands), "{case}");
            assert_eq!(net.count(orders.id()), usize::from(!lands), "{case}");
            let failed = firing
                .outcome()
                .and_then(Outcome::failure)
                .map(|failed| failed.kind);
            let expected = (!lands).then_some(FailureKind::DeadlinePassed);
            assert_eq!(failed, expected, "{case}");
        }
    }
}
