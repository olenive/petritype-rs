//! Every call that can launch first lands what has returned, fails what is
//! out of time and tells every return in every net of its tree, from the
//! outermost down, and only then judges the thread limit (`firing.md` 2): a
//! fire, named or not, a step, a launch, a catch-up, a cancel, a wait and a
//! run's round, in either way of running. So no thread is refused while a
//! result that has come back anywhere in the tree holds it. A call on a net
//! a scope lends lands that net and the nets inside it: the nets around it
//! are the scope's, and lent to it as they stood when it began.
//!
//! Every function a test needs held waits at a [`Gate`]; a return is heard
//! through `wake_on_return`, once the result is with the net. Nothing sleeps
//! or polls.

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use petritype::control::Value;
use petritype::drivers::{self, Mode, RunSignal};
use petritype::{
    Clock, Event, Firing, Launch, Lent, Net, NetBuilder, Outcome, PassOn, PlaceRef, Stepping,
    TakeArc, TransitionId,
};

use crate::support;
use support::gate::{Deadline, Gate, Returns, patiently};

/// A launch judged against a thread limit of `threads`, returning at
/// launch.
fn limited(threads: usize) -> Launch {
    Launch {
        threads: NonZeroUsize::new(threads),
        wait: false,
    }
}

/// Whether `firing` has landed.
fn landed(firing: &Firing) -> bool {
    firing.outcome().is_some_and(Outcome::landed)
}

/// 2027-01-15T08:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

/// What a declined call fails with.
#[derive(Debug)]
struct Declined;

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("declined")
    }
}

impl std::error::Error for Declined {}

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

/// A net whose `Work`, held at `gate`, takes its one token from `Todo`.
fn desk_net(gate: &Gate) -> (Net, TransitionId) {
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    let done = inner.place::<u32>("Done");
    inner.seed(todo, [1]);
    let work = gated(&mut inner, "Work", todo, done, gate);
    (inner.build().unwrap(), work)
}

/// What the net told since it was last asked of a launch, a try's launch,
/// a landing or a failure, in order, at any depth: `"landed Work"`,
/// `"launched Other"`, `"try Again"`. The nets inside these tests each have
/// one transition, `Work`.
fn said(net: &mut Net) -> Vec<String> {
    let names: Vec<String> = net.transitions().map(|(_, t)| t.name.to_owned()).collect();
    fn words(event: &Event, names: &[String], inner: bool) -> Option<String> {
        let name = |transition: &TransitionId| {
            if inner {
                String::from("Work")
            } else {
                names[transition.index() as usize].clone()
            }
        };
        match event {
            Event::Launched { transition, .. } => Some(format!("launched {}", name(transition))),
            Event::TryLaunched { transition, .. } => Some(format!("try {}", name(transition))),
            Event::Landed { transition, .. } => Some(format!("landed {}", name(transition))),
            Event::Failed { transition, .. } => Some(format!("failed {}", name(transition))),
            Event::Nested { event, .. } | Event::Subnet { event, .. } => words(event, names, true),
            _ => None,
        }
    }
    net.drain_events()
        .filter_map(|event| words(&event, &names, false))
        .collect()
}

/// `act` on the net in the place `Desk` of `net`, lent by a scope.
fn inside<R>(net: &mut Net, act: impl FnOnce(&mut Net) -> R) -> R {
    let desk = net.place_named("Desk").expect("a desk");
    let (token, _) = net.tokens(desk).next().expect("a net at the desk");
    net.nested_scope(desk, token, |nets| act(&mut *nets[0].1))
        .expect("the desk's net")
}

/// The net around a net in its place `Desk` whose `Work` is held at a gate;
/// its own `Other`, which runs at once, and `Approve`, which waits for its
/// launch and then runs at once: each on a thread, with one token of its
/// own.
struct Office {
    net: Net,
    work: TransitionId,
    other: TransitionId,
    approve: TransitionId,
    gate: Gate,
}

fn office() -> Office {
    let gate = Gate::new();
    let (inner, work) = desk_net(&gate);
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    let other_in = b.place::<u32>("OtherIn");
    let approve_in = b.place::<u32>("ApproveIn");
    let out = b.place::<u32>("Out");
    b.seed(desk, [inner]);
    b.seed(other_in, [2]);
    b.seed(approve_in, [3]);
    let other = quick(&mut b, "Other", other_in, out);
    let approve = b
        .transition(
            "Approve",
            (TakeArc::new(approve_in).named("from"),),
            (out.named("to").passing_on("from"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .waits_for_launch()
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    Office {
        net,
        work,
        other,
        approve,
        gate,
    }
}

/// [`office`], `Approve` reserved, and `Work` launched in the net at
/// `Desk` with one thread, returned and not landed: the tree's one thread
/// is its. Hands back `Work`'s firing and `Approve`'s reservation.
fn work_returned_inside(office: &mut Office) -> (Firing, Firing) {
    let net = &mut office.net;
    let reserved = net.fire(office.approve).unwrap().expect("named");
    assert!(reserved.is_reserved());
    let work = office.work;
    let working = inside(net, |inner| {
        inner.fire_with(work, limited(1)).unwrap().expect("named")
    });
    // Heard from here on, by every function in the tree.
    let returns = Returns::of(net);
    office.gate.open();
    returns.next();
    assert_eq!(net.threads_in_use().values().sum::<u64>(), 1, "Work's call");
    assert!(working.outcome().is_none(), "returned, not landed");
    net.drain_events().for_each(drop);
    (working, reserved)
}

#[derive(Debug, Clone, Copy)]
enum Launching {
    Named,
    Unnamed,
    Step,
    Launch,
}

/// A fire, named and not, a step and a launch of a reservation land a
/// result that has come back in a net inside before they judge the thread
/// limit. With one thread, `Work` in the net at `Desk` has returned and not
/// landed: each call lands it there, and then launches on the thread it
/// gave back, the landing told first.
#[test]
fn a_fire_a_step_and_a_launch_land_a_result_inside_before_they_judge_the_thread_limit() {
    for call in [
        Launching::Named,
        Launching::Unnamed,
        Launching::Step,
        Launching::Launch,
    ] {
        let mut office = office();
        let (working, reserved) = work_returned_inside(&mut office);
        let (other, approve) = (office.other, office.approve);
        let net = &mut office.net;
        let launched: Vec<TransitionId> = match call {
            Launching::Named => net
                .fire_with(other, limited(1))
                .map(|fired| fired.iter().map(Firing::transition).collect()),
            Launching::Unnamed => net
                .fire_with(None, limited(1))
                .map(|fired| fired.iter().map(Firing::transition).collect()),
            Launching::Step => net
                .step_with(limited(1))
                .map(|fired| fired.iter().map(Firing::transition).collect()),
            Launching::Launch => net
                .launch_with(reserved.id(), Value::None, limited(1))
                .map(|fired| vec![fired.transition()]),
        }
        .unwrap_or_else(|refused| panic!("{call:?}: refused: {refused}"));
        let expected = match call {
            Launching::Launch => approve,
            _ => other,
        };
        assert_eq!(launched, [expected], "{call:?}");
        assert!(landed(&working), "{call:?}: the call landed Work first");
        let name = match call {
            Launching::Launch => "Approve",
            _ => "Other",
        };
        assert_eq!(
            said(net),
            ["landed Work".to_owned(), format!("launched {name}")],
            "{call:?}"
        );
    }
}

/// The net around a net in its place `Desk`, which holds a net in its own
/// place `Desk` whose `Work` is held at a gate; the net between has `Other`,
/// which runs at once on a thread, with one token.
struct Floors {
    net: Net,
    work: TransitionId,
    other: TransitionId,
    gate: Gate,
}

fn floors() -> Floors {
    let gate = Gate::new();
    let (inner, work) = desk_net(&gate);
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    let other_in = b.place::<u32>("OtherIn");
    let out = b.place::<u32>("Out");
    b.seed(desk, [inner]);
    b.seed(other_in, [2]);
    let other = quick(&mut b, "Other", other_in, out);
    let middle = b.build().unwrap();
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    b.seed(desk, [middle]);
    let mut net = b.build().unwrap();
    net.record_events(true);
    Floors {
        net,
        work,
        other,
        gate,
    }
}

/// A call on a net a scope lends lands what has come back in the nets
/// inside it before it judges the tree's thread limit. With one thread,
/// `Work`, two nets down, has returned and not landed: a fire and a step
/// of the net between, lent by a scope, land it there and then launch
/// `Other`.
#[test]
fn a_call_on_a_net_a_scope_lends_lands_a_result_in_a_net_inside_it() {
    for step in [false, true] {
        let Floors {
            mut net,
            work,
            other,
            gate,
        } = floors();
        let working = inside(&mut net, |middle| {
            inside(middle, |inner| {
                inner.fire_with(work, limited(1)).unwrap().expect("named")
            })
        });
        let returns = Returns::of(&mut net);
        gate.open();
        returns.next();
        let launched = inside(&mut net, |middle| {
            if step {
                middle.step_with(limited(1)).map(|fired| fired.len())
            } else {
                middle
                    .fire_with(other, limited(1))
                    .map(|fired| fired.iter().len())
            }
        });
        assert_eq!(
            launched.unwrap_or_else(|refused| panic!("step {step}: refused: {refused}")),
            1,
            "step {step}: Other launched"
        );
        assert!(landed(&working), "step {step}: Work landed first");
    }
}

/// The net around a net in its place `Desk` whose `Work` is held at a gate;
/// its own `Again`, of two tries, whose first call declines, and `Approve`,
/// which waits for its launch: each on a thread with one token, on a clock
/// that stands still.
struct Retrying {
    net: Net,
    work: TransitionId,
    again: TransitionId,
    approve: TransitionId,
    gate: Gate,
}

fn retrying() -> Retrying {
    let gate = Gate::new();
    let (inner, work) = desk_net(&gate);
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let desk = b.place_nested::<Net>("Desk");
    let retry = b.place::<u32>("Retry");
    let approve_in = b.place::<u32>("ApproveIn");
    let out = b.place::<u32>("Out");
    b.seed(desk, [inner]);
    b.seed(retry, [1]);
    b.seed(approve_in, [3]);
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
    let approve = b
        .transition(
            "Approve",
            (TakeArc::new(approve_in).named("from"),),
            (out.named("to").passing_on("from"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .waits_for_launch()
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    Retrying {
        net,
        work,
        again,
        approve,
        gate,
    }
}

#[derive(Debug, Clone, Copy)]
enum Landing {
    CatchUp,
    Cancel,
    Wait,
}

/// A catch-up, a cancel and a wait land a result that has come back in a
/// net inside before they launch a try due. With one thread, `Again`'s
/// second try is due and `Work`, in the net at `Desk`, has returned and not
/// landed: each call lands `Work` there, then launches the try on the
/// thread it gave back. Without the landing, the wait would wait for good,
/// woken by nothing of the net it was asked of; it is bounded only to
/// catch that.
#[test]
fn a_catch_up_a_cancel_and_a_wait_land_inside_before_they_launch_a_try_due() {
    for call in [Landing::CatchUp, Landing::Cancel, Landing::Wait] {
        let Retrying {
            mut net,
            work,
            again,
            approve,
            gate,
        } = retrying();
        let reserved = net.fire(approve).unwrap().expect("named");
        let again = net.fire_with(again, limited(1)).unwrap().expect("named");
        net.wait(std::slice::from_ref(&again)).unwrap();
        assert!(
            again.is_between_tries(),
            "{call:?}: its first call declined"
        );
        let working = inside(&mut net, |inner| {
            inner.fire_with(work, limited(1)).unwrap().expect("named")
        });
        let returns = Returns::of(&mut net);
        net.advance().unwrap();
        gate.open();
        returns.next();
        assert!(again.is_between_tries(), "{call:?}: the thread is Work's");
        net.drain_events().for_each(drop);

        match call {
            Landing::CatchUp => {
                net.catch_up().unwrap();
            }
            Landing::Cancel => {
                net.cancel(reserved.id()).unwrap();
            }
            Landing::Wait => {
                let waited = again.clone();
                let ended = patiently("the wait for Again", &mut net, move |net| {
                    net.wait(std::slice::from_ref(&waited))
                });
                assert!(ended.is_ok(), "{call:?}: {ended:?}");
            }
        }
        assert!(landed(&working), "{call:?}: the call landed Work first");
        assert!(
            !again.is_between_tries(),
            "{call:?}: the try took the thread Work gave back"
        );
        let told = said(&mut net);
        assert_eq!(
            told[..2],
            ["landed Work".to_owned(), "try Again".to_owned()],
            "{call:?}: {told:?}"
        );
    }
}

/// A run's round lands what has come back anywhere in the tree before it
/// launches anything, in either way of running. With one thread, `Work`,
/// in the net at `Desk`, has returned and not landed: the first round lands
/// it and launches `Other` on the thread it gave back, as `each_round`,
/// called once before the first round and then after each, sees.
#[test]
fn a_run_s_round_lands_across_the_tree_before_it_launches() {
    for mode in [
        Mode::Sequential,
        Mode::ConcurrentWith {
            threads: NonZeroUsize::MIN,
        },
    ] {
        let mut office = office();
        let (working, _) = work_returned_inside(&mut office);
        let net = &mut office.net;
        let other_in = net.place_ref::<u32>("OtherIn").expect("OtherIn");
        let out = net.place_ref::<u32>("Out").expect("Out");
        let signal = RunSignal::new();
        let _deadline = Deadline::on(&signal);
        let stop = signal.clone();
        let mut seen = Vec::new();
        drivers::run_indefinitely(net, mode, None, &signal, |net| {
            seen.push(net.count(other_in.id()));
            if net.count(out.id()) == 1 {
                stop.stop();
            }
        })
        .unwrap();
        assert!(landed(&working), "{mode:?}");
        assert_eq!(
            seen.get(1),
            Some(&0),
            "{mode:?}: the first round launched Other: {seen:?}"
        );
        let told = said(net);
        assert_eq!(
            told[..2],
            ["landed Work".to_owned(), "launched Other".to_owned()],
            "{mode:?}: {told:?}"
        );
    }
}

/// A run that is given an instant to run until, on a clock that moves,
/// makes its last round as any other: it lands first, and so launches on
/// the thread a landing gave back. With one thread, `Work`, in the net at
/// `Desk`, has returned and not landed: a concurrent run until the clock's
/// reading lands it and launches `Other`, and lands that before it ends.
#[test]
fn a_run_s_last_round_lands_across_the_tree_before_it_launches() {
    let mut office = office();
    let (working, _) = work_returned_inside(&mut office);
    let net = &mut office.net;
    let other_in = net.place_ref::<u32>("OtherIn").expect("OtherIn");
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
    assert_eq!(net.count(other_in.id()), 0, "Other launched: {ran:?}");
    assert_eq!(said(net), ["landed Work", "launched Other", "landed Other"]);
}

/// A round's first landing goes from the outermost net down, a net before
/// the nets inside it, whatever order the run took its firings over in, in
/// either way of running. With two threads, the place `Desk` passive,
/// `each_round` launches `Work` in the net at `Desk`, and after the next
/// round `Spin` in the net around; then it lets both go and hears them
/// return, and the next round lands `Spin` first.
#[test]
fn a_round_lands_from_the_outermost_net_down() {
    for mode in [
        Mode::Sequential,
        Mode::ConcurrentWith {
            threads: NonZeroUsize::new(2).unwrap(),
        },
    ] {
        let gate = Gate::new();
        let (inner, work) = desk_net(&gate);
        let mut b = NetBuilder::new();
        let desk = b.place_nested::<Net>("Desk");
        let spin_in = b.place::<u32>("SpinIn");
        let out = b.place::<u32>("Out");
        b.seed(desk, [inner]);
        b.seed(spin_in, [7]);
        b.stepping(desk, Stepping::Passive);
        let spin = gated(&mut b, "Spin", spin_in, out, &gate);
        let mut net = b.build().unwrap();
        // The run's own choice would fire `Spin`: switched off until the
        // program launches it.
        net.switch_off(spin).unwrap();
        net.record_events(true);
        let returns = Returns::of(&mut net);
        let signal = RunSignal::new();
        let _deadline = Deadline::on(&signal);
        let stop = signal.clone();
        let mut calls = 0;
        drivers::run_indefinitely(&mut net, mode, None, &signal, |net| {
            calls += 1;
            match calls {
                2 => {
                    inside(net, |inner| {
                        inner.fire_with(work, limited(2)).unwrap().expect("named")
                    });
                }
                3 => {
                    net.switch_on(spin).unwrap();
                    net.fire_with(spin, limited(2)).unwrap().expect("named");
                }
                4 => {
                    gate.open();
                    returns.take(2);
                }
                _ => {}
            }
            if net.count(out.id()) == 1 {
                stop.stop();
            }
        })
        .unwrap();
        let told: Vec<String> = said(&mut net)
            .into_iter()
            .filter(|said| said.starts_with("landed"))
            .collect();
        assert_eq!(told, ["landed Spin", "landed Work"], "{mode:?}");
    }
}
