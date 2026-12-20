//! What a program reads of the thread limit between its calls:
//! `Net::threads`, the limit the last call that stated one stated, 16
//! before any; `Net::threads_in_use`, the calls on threads whose end the
//! net has not recorded, in the net and the nets inside it, by their
//! `per_thread`; and
//! `Net::is_waiting_for_thread`, a transition firable and able to launch
//! but for a thread.

use std::collections::BTreeMap;
use std::num::{NonZeroU32, NonZeroUsize};

use petritype::control::Value;
use petritype::drivers::{self, Limits, Mode};
use petritype::{Launch, Lent, Net, NetBuilder, NetError, PlaceRef, TakeArc, TransitionId};

mod support;
use support::gate::{Gate, Returns};

/// A launch judged against a capacity of `threads`, returning at launch.
fn capped(threads: usize) -> Launch {
    Launch {
        threads: NonZeroUsize::new(threads),
        wait: false,
    }
}

/// The thread limit before any call states one: 16, on every machine.
const DEFAULT: NonZeroUsize = NonZeroUsize::new(16).expect("16 is not 0");

/// A transition `name` taking a `u32` from `from` into `to`, its transition
/// function passing `gate` first.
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

fn per_thread(n: u32) -> NonZeroU32 {
    NonZeroU32::new(n).expect("not zero")
}

#[test]
fn threads_is_the_limit_the_last_call_that_stated_one_stated() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.port(inbox);
    b.seed(inbox, [1, 2, 3]);
    let work = b
        .transition(
            "Work",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(net.threads(), DEFAULT, "16, before any call");

    let firing = net.fire_with(work, capped(3)).unwrap().expect("named");
    assert_eq!(net.threads().get(), 3);
    net.put(inbox, 4);
    net.catch_up();
    assert_eq!(
        net.threads().get(),
        3,
        "until a call that launches states another"
    );
    net.wait(&[firing]).unwrap();

    let stepped = net.step_with(capped(2)).unwrap();
    assert_eq!(net.threads().get(), 2, "a step states one too");
    net.wait(&stepped).unwrap();
    net.fire(work).unwrap();
    assert_eq!(
        net.threads().get(),
        2,
        "a call that states none keeps the limit in force"
    );
}

/// Every call that launches and states no thread limit keeps the one in
/// force: `fire`, `step`, `launch` and a run in either mode, each right
/// after a call that stated three.
#[test]
fn every_call_that_states_no_thread_limit_keeps_the_one_in_force() {
    type Call = fn(&mut Net, TransitionId, TransitionId, PlaceRef<u32>);
    let calls: [(&str, Call); 6] = [
        ("fire", |net, work, _, _| {
            let firing = net.fire(work).unwrap().expect("named");
            net.wait(&[firing]).unwrap();
        }),
        ("step", |net, _, _, _| {
            let firings = net.step().unwrap();
            net.wait(&firings).unwrap();
        }),
        ("fire_with, stating none", |net, work, _, _| {
            assert!(net.fire_with(work, Launch::WAIT).unwrap().is_some());
        }),
        ("launch", |net, _, approve, waiting| {
            net.put(waiting, 4);
            let reserved = net.fire_with(approve, capped(3)).unwrap();
            assert!(reserved.expect("named").is_reserved());
            assert_eq!(net.threads().get(), 3, "a reservation states one too");
            net.launch_with(approve, Value::None, Launch::WAIT).unwrap();
        }),
        ("a sequential run", |net, _, _, _| {
            let run = drivers::run(net, Mode::Sequential, Limits::default()).unwrap();
            assert!(run.quiesced);
        }),
        ("a concurrent run", |net, _, _, _| {
            let run = drivers::run(net, Mode::Concurrent, Limits::default()).unwrap();
            assert!(run.quiesced);
        }),
    ];
    for (call, make) in calls {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let waiting = b.place::<u32>("Waiting");
        let out = b.place::<u32>("Out");
        b.port(waiting);
        b.seed(inbox, [1, 2, 3]);
        let work = b
            .transition(
                "Work",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out").passing_on("inbox"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id();
        let approve = b
            .transition(
                "Approve",
                (TakeArc::new(waiting).named("waiting"),),
                (out.named("out").passing_on("waiting"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .waits_for_launch()
            .id();
        let mut net = b.build().unwrap();
        assert_eq!(net.threads(), DEFAULT, "{call}: before any call");
        let three = Launch {
            wait: true,
            ..capped(3)
        };
        assert!(net.fire_with(work, three).unwrap().is_some());
        assert_eq!(net.threads().get(), 3, "{call}: as stated");

        make(&mut net, work, approve, waiting);
        assert_eq!(net.threads().get(), 3, "{call}: still the one in force");
    }
}

/// Each transition function on a thread counts at its transition's
/// `per_thread`, in this net and in a token's net inside it, until its
/// firing lands; an inline function counts nowhere. A function that has
/// returned holds its share until a call lands it.
#[test]
fn threads_in_use_counts_the_functions_on_threads_here_and_inside_by_their_share() {
    let gate = Gate::new();
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    let done = inner.place::<u32>("Done");
    inner.seed(todo, [1]);
    let inner_work = gated(&mut inner, "Work", todo, done, &gate);
    let inner = inner.build().unwrap();

    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    let whole_in = b.place::<u32>("WholeIn");
    let half_in = b.place::<u32>("HalfIn");
    let quick_in = b.place::<u32>("QuickIn");
    let out = b.place::<u32>("Out");
    b.seed(desk, [inner]);
    b.seed(whole_in, [1]);
    b.seed(half_in, [1, 2]);
    b.seed(quick_in, [1]);
    let whole = gated(&mut b, "Whole", whole_in, out, &gate);
    let held = gate.clone();
    let half = b
        .transition(
            "Half",
            (TakeArc::new(half_in).named("from"),),
            (out.named("to").passing_on("from"),),
            move |n: Lent<u32>| {
                held.pass();
                (n.pass_on(),)
            },
        )
        .per_thread(2)
        .auto_concurrency(2)
        .id();
    let quick = b
        .transition(
            "Quick",
            (TakeArc::new(quick_in).named("from"),),
            (out.named("to").passing_on("from"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inline()
        .id();
    let mut net = b.build().unwrap();
    assert!(net.threads_in_use().is_empty(), "none at first");

    let room = capped(8);
    let mut firings = vec![
        net.fire_with(whole, room).unwrap().expect("named"),
        net.fire_with(half, room).unwrap().expect("named"),
        net.fire_with(half, room).unwrap().expect("named"),
    ];
    let (token, _) = net.tokens(desk.id()).next().unwrap();
    net.nested_scope(desk.id(), token, |nets| {
        nets[0].1.fire_with(inner_work, room)
    })
    .unwrap()
    .unwrap()
    .expect("named");
    let inline = net.fire_with(quick, room).unwrap().expect("named");
    assert!(
        inline.outcome().is_some(),
        "an inline function has run and landed"
    );
    firings.push(inline);
    assert_eq!(
        net.threads_in_use(),
        BTreeMap::from([(per_thread(1), 2), (per_thread(2), 2)]),
        "Whole and the Work inside at one a thread, the two Halves at two"
    );

    let returns = Returns::of(&mut net);
    gate.open();
    returns.take(4);
    assert_eq!(
        net.threads_in_use(),
        BTreeMap::from([(per_thread(1), 2), (per_thread(2), 2)]),
        "every function has returned, nothing landed yet"
    );
    assert_eq!(net.in_flight(), [whole, half], "landed by no call yet");
    net.wait(&firings).unwrap();
    assert_eq!(
        net.threads_in_use(),
        BTreeMap::from([(per_thread(1), 1)]),
        "the net's own have landed; the Work inside waits for a call of its net"
    );
    let (token, _) = net.tokens(desk.id()).next().unwrap();
    net.nested_scope(desk.id(), token, |nets| nets[0].1.catch_up())
        .unwrap();
    assert!(net.threads_in_use().is_empty(), "every call has landed");
}

/// A transition is waiting for a thread while it is firable and able to
/// launch and its transition function would take the net past the capacity
/// of the last call that launched; an inline transition, and one that is
/// not enabled, never are. A function that has returned holds its thread
/// until a call lands it.
#[test]
fn a_transition_waits_for_a_thread_while_the_capacity_is_full() {
    let gate = Gate::new();
    let mut b = NetBuilder::new();
    let first_in = b.place::<u32>("FirstIn");
    let second_in = b.place::<u32>("SecondIn");
    let empty = b.place::<u32>("Empty");
    let inline_in = b.place::<u32>("InlineIn");
    let out = b.place::<u32>("Out");
    b.seed(first_in, [1]);
    b.seed(second_in, [2]);
    b.seed(inline_in, [3]);
    let first = gated(&mut b, "First", first_in, out, &gate);
    let second = gated(&mut b, "Second", second_in, out, &gate);
    let starved = gated(&mut b, "Starved", empty, out, &gate);
    let inline = b
        .transition(
            "Inline",
            (TakeArc::new(inline_in).named("from"),),
            (out.named("to").passing_on("from"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inline()
        .id();
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    assert!(
        !net.is_waiting_for_thread(second),
        "nothing on a thread yet"
    );

    let held = net.fire_with(first, capped(1)).unwrap().expect("named");
    assert!(net.is_waiting_for_thread(second), "the one thread is taken");
    assert!(
        !net.is_waiting_for_thread(inline),
        "an inline function needs none"
    );
    assert!(!net.is_waiting_for_thread(starved), "not enabled");
    assert!(!net.is_waiting_for_thread(first), "in flight, not enabled");
    match net.fire_with(second, capped(1)) {
        Err(NetError::WaitingForThread(waiting)) => assert_eq!(waiting.transition, second),
        other => panic!("refused for want of a thread, not {other:?}"),
    }

    gate.open();
    returns.next();
    assert!(
        net.is_waiting_for_thread(second),
        "the thread is held until the function's firing lands"
    );
    assert_eq!(net.in_flight(), [first]);
    net.wait(&[held]).unwrap();
    assert!(
        !net.is_waiting_for_thread(second),
        "the thread is free once the firing has landed"
    );
}
