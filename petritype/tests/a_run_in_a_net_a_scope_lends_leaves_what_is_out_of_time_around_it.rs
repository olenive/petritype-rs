//! A run's round first lands what has returned and fails what is out of time
//! in every net of its tree (`rules/firing.md` 2), but on a net a scope lends
//! it reaches that net and those inside it: the nets around are the scope's
//! until it ends (`rules/in-rust.md` 19). So a firing between tries in the
//! net around, past its net-time deadline or its wait failed, stays as it is
//! while the run does all there is to do in its own net, and the first call
//! that lands on the net around ends it. So too with a next try due there:
//! that call launches it. One that holds the net refuses the
//! scope, so no run begins on a net whose firing around is to be waited for.
//! The clock stands still, and nothing here waits by time.

use std::time::Duration;

use petritype::drivers::{Limits, Mode, run};
use petritype::{
    Clock, Event, FailureKind, Firing, Lent, Net, NetBuilder, NetError, ReadArc, SystemTime,
    TakeArc, Timing,
};

const MINUTE: Duration = Duration::from_secs(60);

/// `Work`, inline, moves each of three jobs from `Jobs`, a port, to `Done`.
fn jobs() -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let jobs = b.place::<u32>("Jobs");
    let done = b.place::<u32>("Done");
    b.port(jobs);
    b.seed(jobs, [1, 2, 3]);
    b.transition(
        "Work",
        (TakeArc::new(jobs).named("job"),),
        (done.named("done"),),
        |job: Lent<u32>| (*job,),
    )
    .inline();
    b.build().expect("jobs")
}

fn done(net: &Net) -> usize {
    net.count(net.place_named("Done").expect("Done"))
}

/// What the firing between tries around holds of the run's net.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Holds {
    Nothing,
    /// It read the token that carries it, or a token at its port.
    TheNet,
}

/// The run's net in `Bay`, a token's net or a subnet, and `Charge` around it,
/// inline, whose tries fail, the next due an hour after or, once `pause` is
/// below 0, failing its wait; its deadline a minute after its launch.
fn around(in_a_subnet: bool, holds: Holds) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::simulated(SystemTime::UNIX_EPOCH));
    let orders = b.place::<u32>("Orders");
    b.seed(orders, [7]);
    b.param("pause", 3600.0_f64);
    let declined = || -> Result<(), std::io::Error> { Err(std::io::Error::other("declined")) };
    let order = TakeArc::new(orders).named("order");
    let mut charge = if in_a_subnet {
        let bay = b.subnet_place("Bay", jobs());
        let port = b.port_of::<u32>(bay, "Jobs");
        match holds {
            Holds::Nothing => b.transition("Charge", (order,), (), move |_: Lent<u32>| declined()),
            Holds::TheNet => b.transition(
                "Charge",
                (order, ReadArc::new(port).named("job")),
                (),
                move |_: Lent<u32>, _: &u32| declined(),
            ),
        }
    } else {
        let bay = b.place_nested::<Net>("Bay");
        b.stepping(bay, petritype::Stepping::Passive);
        b.seed(bay, [jobs()]);
        match holds {
            Holds::Nothing => b.transition("Charge", (order,), (), move |_: Lent<u32>| declined()),
            Holds::TheNet => b.transition(
                "Charge",
                (order, ReadArc::new(bay).named("bay")),
                (),
                move |_: Lent<u32>, _: &Net| declined(),
            ),
        }
    };
    charge
        .tries(2)
        .wait_between_tries(Timing::wait_function(
            "pause",
            ("pause",),
            |start: SystemTime, _: u32, pause: &f64| {
                start.checked_add(Duration::try_from_secs_f64(*pause).ok()?)
            },
        ))
        .net_time_deadline(Timing::after(MINUTE))
        .inline();
    b.build().expect("the net around")
}

/// `call` on the run's net, through the scope that reaches it.
fn within<R>(net: &mut Net, call: impl FnOnce(&mut Net) -> R) -> Result<R, NetError> {
    let bay = net.place_named("Bay").expect("Bay");
    if net.subnet(bay).is_some() {
        return net.subnet_scope(bay, call);
    }
    let (token, _) = net.tokens(bay).next().expect("the bay");
    net.nested_scope(bay, token, |nets| call(nets[0].1))
}

fn failed_kinds(net: &mut Net) -> Vec<FailureKind> {
    net.drain_events()
        .filter_map(|event| match event {
            Event::Failed { kind, .. } => Some(kind),
            _ => None,
        })
        .collect()
}

/// `Charge` between its tries, its first declined.
fn charged(net: &mut Net) -> Firing {
    let charge = net.transition_named("Charge").expect("Charge");
    let firing = net.fire(charge).expect("it launches").expect("named");
    assert!(firing.is_between_tries());
    net.record_events(true);
    firing
}

#[test]
fn a_firing_out_of_time_around_a_run_stays_until_a_call_lands_there() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        for in_a_subnet in [false, true] {
            for late in [true, false] {
                let case = format!("{mode:?}, in a subnet {in_a_subnet}, late {late}");
                let mut net = around(in_a_subnet, Holds::Nothing);
                let charge = charged(&mut net);
                if late {
                    net.advance_by(MINUTE).expect("to its deadline");
                } else {
                    net.set_param("pause", -1.0_f64).expect("a parameter");
                }
                let (summary, worked) = within(&mut net, |inner| {
                    let summary = run(inner, mode, Limits::default()).expect("it runs");
                    (summary, done(inner))
                })
                .expect("a net nothing holds");
                assert!(summary.quiesced, "{case}");
                assert_eq!((summary.counts.landed, worked), (3, 3), "{case}");
                assert_eq!(summary.counts.failed, 0, "{case}");
                assert!(charge.is_between_tries(), "{case}: left as it was");
                assert_eq!(failed_kinds(&mut net), [], "{case}");

                net.catch_up().expect("nothing is refused");
                let kind = if late {
                    FailureKind::DeadlinePassed
                } else {
                    FailureKind::NetFunction
                };
                let failure = charge.outcome().and_then(|outcome| outcome.failure());
                assert_eq!(failure.map(|each| each.kind), Some(kind), "{case}");
                assert_eq!(failed_kinds(&mut net), [kind], "{case}");
            }
        }
    }
}

/// The scope is refused while `Charge` holds the net, in time or past its
/// deadline: no run waits in there for a deadline around it. Ended by the
/// first call that lands, it lets the net go.
#[test]
fn a_firing_that_holds_the_net_refuses_the_scope_a_run_would_begin_in() {
    for in_a_subnet in [false, true] {
        let mut net = around(in_a_subnet, Holds::TheNet);
        let charge = charged(&mut net);
        for late in [false, true] {
            if late {
                net.advance_by(MINUTE).expect("to its deadline");
            }
            let refused = within(&mut net, |_| ()).expect_err("held");
            assert!(
                matches!(
                    refused,
                    NetError::SubnetHeld { .. } | NetError::BeingRead { .. }
                ),
                "in a subnet {in_a_subnet}, late {late}: {refused:?}"
            );
            assert!(charge.is_between_tries());
        }
        net.catch_up().expect("nothing is refused");
        assert!(charge.outcome().is_some(), "it failed by its deadline");
        let worked = within(&mut net, |inner| {
            run(inner, Mode::Sequential, Limits::default()).expect("it runs");
            done(inner)
        });
        assert_eq!(worked.expect("let go"), 3);
    }
}

/// A try due around a run's net is not the run's to launch, whether its limit
/// on launches is spent or not, where a call on the outermost net launches the
/// tries due in every net of the tree (`rules/firing.md` 27): the first call
/// that lands there once the scope has ended launches it.
#[test]
fn a_try_due_around_a_run_waits_for_a_call_there() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        for in_a_subnet in [false, true] {
            for limit in [None, Some(0)] {
                let case = format!("{mode:?}, in a subnet {in_a_subnet}, limit {limit:?}");
                let mut net = around(in_a_subnet, Holds::Nothing);
                net.set_param("pause", 30.0_f64).expect("a parameter");
                let charge = charged(&mut net);
                net.advance_by(MINUTE / 2).expect("to its next try");
                let limits = Limits {
                    stop_after_n_firings: limit,
                    ..Limits::default()
                };
                let worked = within(&mut net, |inner| {
                    run(inner, mode, limits).expect("it runs");
                    done(inner)
                });
                let expected = if limit.is_none() { 3 } else { 0 };
                assert_eq!(worked.expect("a net nothing holds"), expected, "{case}");
                assert!(charge.is_between_tries(), "{case}: its try is due still");
                let launched = |net: &mut Net| {
                    net.drain_events()
                        .filter(|event| matches!(event, Event::TryLaunched { .. }))
                        .count()
                };
                assert_eq!(launched(&mut net), 0, "{case}");

                net.catch_up().expect("nothing is refused");
                assert_eq!(launched(&mut net), 1, "{case}");
                let failure = charge.outcome().and_then(|outcome| outcome.failure());
                let kind = failure.map(|each| each.kind);
                assert_eq!(kind, Some(FailureKind::TransitionFunction), "{case}");
            }
        }
    }
}
