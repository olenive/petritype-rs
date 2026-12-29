//! A loan an async function was handed keeps its token in use until it is
//! dropped (`rules/in-rust.md` 16). Where it was handed out in a subnet, one
//! level down or two, every call that lands finds it dropped, asked of the
//! subnet or of a net around it: a catch-up, a fire, a step, a run, a wait and
//! a cancel of everything. `Net::waiting` and `Net::token_held_by`, which only
//! read, say so from that call on. Where the net around handed it out, that
//! net finds it too as it lends the subnet to a scope.
//!
//! `Assign`, async, in the yard, fails and leaves its loan of the unit at the
//! port `Bay` with the program. `Take`, in the net asked, takes the unit.

use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    FailureKind, Holder, Lent, Loan, Net, NetBuilder, Outcome, PlaceId, PlaceRef, ReadArc,
    ReadLoan, Stepping, TakeArc, Waiting,
};

use crate::support;
use support::executors::Pool;
use support::gate::Returns;

/// The loan `Assign` was handed: of a unit it took or of one it read.
#[derive(Debug)]
enum Kept {
    Taken(#[allow(dead_code)] Loan<u32>),
    Read(#[allow(dead_code)] ReadLoan<u32>),
}

fn yard(keep: Sender<Kept>, reads: bool, takes: bool) -> Net {
    let mut b = NetBuilder::new();
    let bay = b.place::<u32>("Bay");
    b.port(bay);
    b.seed(bay, [7]);
    let keep = Mutex::new(keep);
    let failing = || async { Err::<(), _>(std::io::Error::other("no room")) };
    let mut assign = if reads {
        let bay = (ReadArc::new(bay).named("unit"),);
        b.transition_async("Assign", bay, (), move |unit: ReadLoan<u32>| {
            keep.lock().unwrap().send(Kept::Read(unit)).unwrap();
            failing()
        })
    } else {
        let bay = (TakeArc::new(bay).named("unit"),);
        b.transition_async("Assign", bay, (), move |unit: Loan<u32>| {
            keep.lock().unwrap().send(Kept::Taken(unit)).unwrap();
            failing()
        })
    };
    assign.switched_off_when_failed(true);
    if takes {
        take(&mut b, bay);
    }
    b.build().unwrap()
}

fn take(b: &mut NetBuilder, bay: PlaceRef<u32>) {
    b.transition(
        "Take",
        (TakeArc::new(bay).named("unit"),),
        (),
        |_: Lent<u32>| (),
    )
    .inline();
}

/// The net around the yard, with a window on the unit.
fn dock(yard: Net, takes: bool) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let yard = b.subnet_place("Yard", yard);
    let bay = b.port_of::<u32>(yard, "Bay");
    if takes {
        take(&mut b, bay);
    }
    b.build().unwrap()
}

/// The net around the dock, whose `Ring`, switched off, has nothing to do with
/// the unit.
fn harbour(dock: Net) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let dock = b.subnet_place("Dock", dock);
    b.stepping(dock, Stepping::TakeTurns);
    let bell = b.place::<u32>("Bell");
    b.seed(bell, [1, 2]);
    b.transition(
        "Ring",
        (TakeArc::new(bell).named("bell"),),
        (),
        |_: Lent<u32>| (),
    )
    .inline();
    let mut net = b.build().unwrap();
    let ring = net.transition_named("Ring").unwrap();
    net.switch_off(ring).unwrap();
    net
}

/// The net at `depth` subnets down.
fn at<R>(net: &mut Net, depth: usize, f: impl FnOnce(&mut Net) -> R) -> R {
    if depth == 0 {
        return f(net);
    }
    let inside = net.place_named("Dock").or(net.place_named("Yard")).unwrap();
    net.subnet_scope(inside, |inner| at(inner, depth - 1, f))
        .unwrap()
}

/// The bay, or in the dock the window on it.
fn bay(net: &Net) -> PlaceId {
    match net.place_named("Yard") {
        Some(yard) => net.port_ref::<u32>(yard, "Bay").unwrap().id(),
        None => net.place_named("Bay").unwrap(),
    }
}

fn holders(net: &Net) -> Vec<Holder> {
    let bay = bay(net);
    let unit = net.tokens(bay).next().expect("the unit").0;
    net.token_held_by(bay, unit)
}

/// What a call does with the unit once it finds the loan dropped.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Call {
    CatchUp,
    Wait,
    CancelInFlight,
    /// `Take`, or where the net asked has none, a transition of its own.
    Fire,
    /// Whatever can launch, here or in a net inside.
    FireAny,
    Step,
    Run(Mode),
}

const CALLS: [Call; 8] = [
    Call::CatchUp,
    Call::Wait,
    Call::CancelInFlight,
    Call::Fire,
    Call::FireAny,
    Call::Step,
    Call::Run(Mode::Sequential),
    Call::Run(Mode::Concurrent),
];

/// Makes `call` on `net`: how many times `Take` fired.
fn make(net: &mut Net, call: Call) -> usize {
    match call {
        Call::CatchUp => net.catch_up().unwrap().len(),
        Call::Wait => net.wait(&[]).unwrap().len(),
        Call::CancelInFlight => net.cancel_in_flight().len(),
        Call::Fire => match net.transition_named("Take") {
            Some(take) => net.fire(take).map_or(0, |fired| fired.iter().count()),
            None => {
                let ring = net.transition_named("Ring").unwrap();
                net.switch_on(ring).unwrap();
                net.fire(ring).unwrap().expect("named");
                net.switch_off(ring).unwrap();
                0
            }
        },
        Call::FireAny => {
            net.fire(None).unwrap();
            taken(net)
        }
        Call::Step => {
            net.step().unwrap();
            taken(net)
        }
        Call::Run(mode) => {
            let summary = drivers::run(net, mode, Limits::default()).unwrap();
            assert!(summary.quiesced, "{summary:?}");
            taken(net)
        }
    }
}

/// How many times `Take` has landed, here or in the dock.
fn taken(net: &mut Net) -> usize {
    let near = usize::from(net.place_named("Dock").is_some());
    at(net, near, |net| {
        let take = net.transition_named("Take").unwrap();
        net.transition_counts(take).landed as usize
    })
}

/// A yard, `levels` nets around it, `Assign` failed there and its loan with
/// the program; `Take` in the net asked, `asked` levels above the yard, or,
/// two above it, in the dock.
fn lent(levels: usize, asked: usize, reads: bool) -> (Net, Kept, Pool) {
    let (keep, kept): (_, Receiver<Kept>) = channel();
    let mut net = yard(keep, reads, asked == 0);
    if levels > 0 {
        net = dock(net, asked > 0);
    }
    if levels > 1 {
        net = harbour(net);
    }
    let pool = Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();
    let returns = Returns::of(&mut net);
    let assigning = at(&mut net, levels, |yard| {
        let assign = yard.transition_named("Assign").unwrap();
        yard.fire(assign).unwrap().expect("named")
    });
    returns.next();
    net.catch_up().unwrap();
    let failure = assigning.outcome().and_then(Outcome::failure).unwrap();
    assert_eq!(failure.kind, FailureKind::TransitionFunction);
    (net, kept.recv().unwrap(), pool)
}

/// The holders of the unit, as the net that `Take` is in lists them, and
/// whether the net asked waits for the unit to come free.
fn told(net: &mut Net, asked: usize) -> (Vec<Holder>, bool) {
    let waits = matches!(net.waiting(), Some(Waiting::FreeToken(_)));
    let holders = at(net, asked.saturating_sub(1), |net| holders(net));
    (holders, waits)
}

#[test]
fn a_call_that_lands_finds_a_loan_dropped_wherever_it_was_handed_out() {
    for (levels, asked) in [(0, 0), (1, 0), (1, 1), (2, 0), (2, 1), (2, 2)] {
        for (call, reads) in CALLS.iter().flat_map(|&call| [(call, false), (call, true)]) {
            let case = format!("{call:?} asked {asked} above the yard, of {levels}, {reads}");
            let (mut net, loan, _pool) = lent(levels, asked, reads);
            at(&mut net, levels - asked, |net| {
                let kept = told(net, asked);
                assert_eq!((kept.0.len(), kept.1), (1, true), "{case}");
                if !matches!(call, Call::Run(_)) {
                    assert_eq!(make(net, call), 0, "{case}: the loan is out");
                }
                assert_eq!(told(net, asked), kept, "{case}");
                drop(loan);
                // Neither reading finds anything out.
                assert_eq!(told(net, asked), kept, "{case}");

                make(net, call);
                let took = match call {
                    Call::Fire | Call::Step => asked < 2,
                    _ => matches!(call, Call::FireAny | Call::Run(_)),
                };
                assert_eq!(taken(net), usize::from(took), "{case}");
                if !took {
                    assert_eq!(told(net, asked), (vec![], false), "{case}");
                }
                at(net, asked.saturating_sub(1), |net| {
                    let take = net.transition_named("Take").unwrap();
                    let status = net.transition_status(take).unwrap();
                    assert_eq!(status.enabling_degree, u32::from(!took), "{case}");
                    net.fire(take).ok();
                });
                assert_eq!(taken(net), 1, "{case}");
            });
        }
    }
}

/// A yard carried by a token, two nets down: the call finds the loan dropped
/// there too, and what the carrying net can launch is worked out afresh.
#[test]
fn a_loan_handed_out_in_a_carried_net_is_found_dropped() {
    for call in CALLS {
        let (keep, kept) = channel();
        let carried = |inner: Net| {
            let mut b = NetBuilder::new();
            b.exposed();
            let stand = b.place_nested::<Net>("Stand");
            b.stepping(stand, Stepping::TakeTurns);
            b.seed(stand, [inner]);
            let bell = b.place::<u32>("Bell");
            b.seed(bell, [1]);
            let bell = (TakeArc::new(bell).named("bell"),);
            b.transition("Ring", bell, (), |_: Lent<u32>| ()).inline();
            let mut net = b.build().unwrap();
            let ring = net.transition_named("Ring").unwrap();
            net.switch_off(ring).unwrap();
            net
        };
        fn within<R>(net: &mut Net, depth: usize, f: impl FnOnce(&mut Net) -> R) -> R {
            if depth == 0 {
                return f(net);
            }
            let stand = net.place_named("Stand").unwrap();
            let token = net.tokens(stand).next().unwrap().0;
            net.nested_scope(stand, token, |nets| within(nets[0].1, depth - 1, f))
                .unwrap()
        }
        let mut net = carried(carried(yard(keep, false, true)));
        let pool = Pool::new(1);
        net.set_spawner(pool.spawner()).unwrap();
        let returns = Returns::of(&mut net);
        within(&mut net, 2, |yard| {
            let assign = yard.transition_named("Assign").unwrap();
            yard.fire(assign).unwrap().expect("named");
        });
        returns.next();
        net.catch_up().unwrap();
        assert!(matches!(net.waiting(), Some(Waiting::FreeToken(_))));
        drop(kept.recv().unwrap());

        match call {
            Call::FireAny => drop(net.fire(None).unwrap()),
            Call::Step => drop(net.step().unwrap()),
            Call::Run(mode) => {
                let summary = drivers::run(&mut net, mode, Limits::default()).unwrap();
                assert!(summary.quiesced, "{summary:?}");
            }
            _ => drop(make(&mut net, call)),
        }
        let took = usize::from(matches!(call, Call::FireAny | Call::Run(_)));
        within(&mut net, 2, |yard| {
            assert_eq!(taken(yard), took, "{call:?}");
            if took == 0 {
                assert_eq!(holders(yard), [], "{call:?}");
            }
        });
        assert_eq!(net.waiting(), None, "{call:?}");
        assert_eq!(net.is_quiescent_deep(), took == 1, "{call:?}");
        // What the net can launch is known two nets up, too.
        let summary = drivers::run(&mut net, Mode::Sequential, Limits::default()).unwrap();
        assert!(summary.quiesced, "{call:?}: {summary:?}");
        within(&mut net, 2, |yard| assert_eq!(taken(yard), 1, "{call:?}"));
    }
}

/// `Take` in the yard, reached by `Net::subnet_scope`: how many times it
/// fired.
fn take_in_the_yard(net: &mut Net) -> usize {
    at(net, 1, |yard| {
        let take = yard.transition_named("Take").unwrap();
        yard.fire(take).map_or(0, |fired| fired.iter().count())
    })
}

/// The loan was handed out by the net around, of the unit at the yard's port:
/// the yard, which does not see the net around it, is free of it from the next
/// scope that net opens, or the next call of it that lands.
#[test]
fn a_loan_the_net_around_handed_out_is_found_dropped_as_it_lends_the_subnet() {
    for reads in [false, true] {
        let (keep, kept): (_, Receiver<Kept>) = channel();
        let unused = channel().0;
        let mut b = NetBuilder::new();
        b.exposed();
        let place = b.subnet_place("Yard", yard(unused, reads, true));
        let bay = b.port_of::<u32>(place, "Bay");
        let keep = Mutex::new(keep);
        let failing = || async { Err::<(), _>(std::io::Error::other("no room")) };
        let mut lend = if reads {
            let bay = (ReadArc::new(bay).named("unit"),);
            b.transition_async("Lend", bay, (), move |unit: ReadLoan<u32>| {
                keep.lock().unwrap().send(Kept::Read(unit)).unwrap();
                failing()
            })
        } else {
            let bay = (TakeArc::new(bay).named("unit"),);
            b.transition_async("Lend", bay, (), move |unit: Loan<u32>| {
                keep.lock().unwrap().send(Kept::Taken(unit)).unwrap();
                failing()
            })
        };
        lend.switched_off_when_failed(true);
        let mut net = b.build().unwrap();
        let pool = Pool::new(1);
        net.set_spawner(pool.spawner()).unwrap();
        let returns = Returns::of(&mut net);
        let lend = net.transition_named("Lend").unwrap();
        net.fire(lend).unwrap().expect("named");
        returns.next();
        net.catch_up().unwrap();
        let loan = kept.recv().unwrap();
        assert_eq!(take_in_the_yard(&mut net), 0, "{reads}: the loan is out");
        assert_eq!(holders(&net).len(), 1);

        // Dropped while the yard is lent, it is found at the next scope.
        at(&mut net, 1, |yard| {
            drop(loan);
            let take = yard.transition_named("Take").unwrap();
            assert!(yard.fire(take).is_err(), "{reads}: not found yet");
        });
        assert_eq!(holders(&net).len(), 1, "{reads}: a reading finds nothing");
        assert_eq!(take_in_the_yard(&mut net), 1, "{reads}");
        assert_eq!(net.waiting(), None);
    }
}

/// And of a token that carries nets, as the net lends those nets.
#[test]
fn a_loan_of_a_token_is_found_dropped_as_its_nets_are_lent() {
    let (keep, kept) = channel();
    let keep = Mutex::new(keep);
    let mut b = NetBuilder::new();
    let stand = b.place_nested::<Net>("Stand");
    b.seed(stand, [NetBuilder::new().build().unwrap()]);
    let looking = (ReadArc::new(stand).named("net"),);
    b.transition_async("Look", looking, (), move |net: ReadLoan<Net>| {
        keep.lock().unwrap().send(net).unwrap();
        async { Err::<(), _>(std::io::Error::other("no light")) }
    })
    .switched_off_when_failed(true);
    let mut net = b.build().unwrap();
    let pool = Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();
    let returns = Returns::of(&mut net);
    let look = net.transition_named("Look").unwrap();
    net.fire(look).unwrap().expect("named");
    returns.next();
    net.catch_up().unwrap();
    let token = net.tokens(stand.id()).next().unwrap().0;
    let loan = kept.recv().unwrap();
    assert!(net.nested_scope(stand.id(), token, |_| ()).is_err());
    drop(loan);
    assert_eq!(net.token_held_by(stand.id(), token).len(), 1);
    net.nested_scope(stand.id(), token, |_| ())
        .expect("found dropped");
    assert_eq!(net.token_held_by(stand.id(), token), []);
}
