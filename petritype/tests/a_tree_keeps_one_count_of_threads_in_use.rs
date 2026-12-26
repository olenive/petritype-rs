//! A tree of nets keeps one count of the calls of transition functions on
//! threads, beside its one thread limit, and every net of the tree reads and
//! judges by that count: the outermost net, a net lent by a scope beside
//! another net of the same token, and a net inside reached only to read. A
//! net that leaves the tree with its token takes the calls it counts with
//! it, and one that enters a tree brings its own in; a net dropped with its
//! token takes its calls out of the count.
//!
//! Every function a test needs held waits at a [`Gate`], and a return is
//! heard through `wake_on_return`. Nothing sleeps or polls.

use std::collections::BTreeMap;
use std::num::{NonZeroU32, NonZeroUsize};

use petritype::{
    Firing, Launch, Lent, Nested, Net, NetBuilder, NetError, PlaceRef, TakeArc, TransitionId,
};

use crate::support;
use support::gate::{Gate, Returns};

/// A launch that states a thread limit of `threads`, returning at launch.
fn limited(threads: usize) -> Launch {
    Launch {
        threads: NonZeroUsize::new(threads),
        wait: false,
    }
}

/// One call at one to a thread in use.
fn one() -> BTreeMap<NonZeroU32, u64> {
    BTreeMap::from([(NonZeroU32::MIN, 1)])
}

/// `In -(name)-> Out` on a thread, a token at `In`, its function passing
/// `gate` first.
fn worker(name: &str, gate: &Gate) -> (Net, TransitionId) {
    let gate = gate.clone();
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let work = b
        .transition(
            name,
            (TakeArc::new(inbox).named("n"),),
            (out.named("out").passing_on("n"),),
            move |n: Lent<u32>| {
                gate.pass();
                (n.pass_on(),)
            },
        )
        .id();
    (b.build().unwrap(), work)
}

/// The transition a launch was refused for want of a thread, the limit it
/// was judged by and what it was told was in use.
fn waiting(refused: Result<Option<Firing>, NetError>) -> (TransitionId, usize, Vec<u64>) {
    match refused {
        Err(NetError::WaitingForThread(waiting)) => (
            waiting.transition,
            waiting.limit.get(),
            waiting.in_use.values().copied().collect(),
        ),
        other => panic!("refused for want of a thread, not {other:?}"),
    }
}

/// Two nets in one token.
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

/// Two nets of one token, lent together by one scope, count each other's
/// calls as they are made. With one thread, once `Left` launches in the
/// left net, the right net reads that call in use and `Right` waiting for a
/// thread, and a fire of `Right` is refused for want of one: the tree never
/// goes past its limit.
#[test]
fn two_nets_of_one_token_lent_together_count_each_other_s_calls() {
    let gate = Gate::new();
    let (left, left_work) = worker("Left", &gate);
    let (right, right_work) = worker("Right", &gate);
    let mut b = NetBuilder::new();
    let pairs = b.place_nested::<Pair>("Pairs");
    b.seed(pairs, [Pair { left, right }]);
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    let (token, _) = net.tokens(pairs.id()).next().unwrap();

    let (launched, right_reads, refused, left_reads) = net
        .nested_scope(pairs.id(), token, |nets| {
            let launched = nets[0].1.fire_with(left_work, limited(1));
            let right_reads = (
                nets[1].1.threads_in_use(),
                nets[1].1.is_waiting_for_thread(right_work),
            );
            let refused = nets[1].1.fire_with(right_work, limited(1));
            let left_reads = nets[0].1.threads_in_use();
            (launched, right_reads, refused, left_reads)
        })
        .unwrap();
    assert!(launched.unwrap().is_some(), "Left launches");
    assert_eq!(
        right_reads,
        (one(), true),
        "the right net reads the left's call"
    );
    assert_eq!(waiting(refused), (right_work, 1, vec![1]));
    assert_eq!(left_reads, one());
    assert_eq!(net.threads_in_use(), one(), "never above the limit");

    gate.open();
    returns.next();
    net.catch_up().unwrap();
    assert!(net.threads_in_use().is_empty());
}

/// A net inside read alone, by `subnet` or `nested`, reads the tree's
/// count and judges by it: with one thread, held by `Hold` in the net
/// around, each reads that call in use and its `Rest` waiting for a thread.
#[test]
fn a_net_inside_read_alone_reads_the_tree_s_count() {
    let gate = Gate::new();
    let (sub, sub_rest) = worker("Rest", &Gate::opened());
    let (carried, carried_rest) = worker("Rest", &Gate::opened());
    let mut b = NetBuilder::new();
    let held = b.place::<u32>("Held");
    let done = b.place::<u32>("Done");
    b.seed(held, [1]);
    let hold = {
        let gate = gate.clone();
        b.transition(
            "Hold",
            (TakeArc::new(held).named("n"),),
            (done.named("done").passing_on("n"),),
            move |n: Lent<u32>| {
                gate.pass();
                (n.pass_on(),)
            },
        )
        .id()
    };
    let lot = b.subnet_place("Lot", sub);
    let desk: PlaceRef<Net> = b.place_nested("Desk");
    b.seed(desk, [carried]);
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    let (token, _) = net.tokens(desk.id()).next().unwrap();

    net.fire_with(hold, limited(1)).unwrap().expect("named");
    gate.arrivals(1);
    let in_lot = net.subnet(lot.id()).unwrap();
    let on_desk = net.nested(desk.id(), token).unwrap()[0].1;
    assert_eq!(
        (
            in_lot.threads().get(),
            in_lot.threads_in_use(),
            in_lot.is_waiting_for_thread(sub_rest)
        ),
        (1, one(), true),
        "a subnet read alone"
    );
    assert_eq!(
        (
            on_desk.threads().get(),
            on_desk.threads_in_use(),
            on_desk.is_waiting_for_thread(carried_rest)
        ),
        (1, one(), true),
        "a token's net read alone"
    );

    gate.open();
    returns.next();
    net.catch_up().unwrap();
    let in_lot = net.subnet(lot.id()).unwrap();
    assert_eq!(
        (
            in_lot.threads_in_use(),
            in_lot.is_waiting_for_thread(sub_rest)
        ),
        (BTreeMap::new(), false)
    );
}

/// `In -(Work)-> Out` in a net at `Desk` of a tree, or, `deep`, in the
/// subnet `Bench` of that net, its function abandoned by a cancel while it
/// waits at `gate`, so that it counts against the tree's limit until its
/// return is told: the tree, its desk, the token's id and the wake that
/// hears the return.
fn abandoned_at_a_desk(
    gate: &Gate,
    deep: bool,
) -> (Net, PlaceRef<Net>, petritype::TokenId, Returns) {
    let (worker, work) = worker("Work", gate);
    let (inner, bench) = if deep {
        let mut b = NetBuilder::new();
        let bench = b.subnet_place("Bench", worker);
        (b.build().unwrap(), Some(bench))
    } else {
        (worker, None)
    };
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    b.port(desk);
    b.seed(desk, [inner]);
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    let (token, _) = net.tokens(desk.id()).next().unwrap();
    net.nested_scope(desk.id(), token, |nets| match bench {
        Some(bench) => nets[0]
            .1
            .subnet_scope(bench.id(), |bench| bench.fire_with(work, limited(1)))
            .unwrap(),
        None => nets[0].1.fire_with(work, limited(1)),
    })
    .unwrap()
    .unwrap()
    .expect("named");
    gate.arrivals(1);
    net.cancel_in_flight();
    assert_eq!(net.abandoned().len(), 0, "abandoned in the net inside");
    assert_eq!(
        net.threads_in_use(),
        one(),
        "counted until its return is told"
    );
    (net, desk, token, returns)
}

/// A net taken out of its tree with its token takes the calls it and the
/// nets inside it count with it, an abandoned function's among them, into a
/// tree of its own; put into another tree, it brings them into that tree's
/// count, until a call there tells the function's return.
#[test]
fn a_net_takes_the_calls_it_counts_out_of_its_tree_and_into_another() {
    for deep in [false, true] {
        let gate = Gate::new();
        let (mut first, desk, _, returns) = abandoned_at_a_desk(&gate, deep);

        let [taken] = <[Net; 1]>::try_from(first.take(desk, 1)).unwrap();
        assert!(
            first.threads_in_use().is_empty(),
            "deep {deep}: the call left with its net"
        );
        assert_eq!(
            taken.threads_in_use(),
            one(),
            "deep {deep}: a tree of its own"
        );

        let mut b = NetBuilder::new();
        let other_desk = b.place_nested::<Net>("Desk");
        b.port(other_desk);
        let mut second = b.build().unwrap();
        second.put(other_desk, taken);
        let (token, _) = second.tokens(other_desk.id()).next().unwrap();
        let inside = |net: &Net| {
            net.nested(other_desk.id(), token).unwrap()[0]
                .1
                .threads_in_use()
        };
        assert_eq!(
            second.threads_in_use(),
            one(),
            "deep {deep}: it came in with its net"
        );
        assert_eq!(inside(&second), one(), "deep {deep}");
        assert!(first.threads_in_use().is_empty(), "deep {deep}");

        gate.open();
        returns.next();
        second.catch_up().unwrap();
        assert!(
            second.threads_in_use().is_empty(),
            "deep {deep}: its return told"
        );
        assert!(inside(&second).is_empty(), "deep {deep}");
    }
}

/// A net dropped with its token takes the calls it and the nets inside it
/// count out of its tree's count, an abandoned function's among them,
/// though the function still runs.
#[test]
fn a_net_removed_with_its_token_takes_its_calls_out_of_the_count() {
    for deep in [false, true] {
        let gate = Gate::new();
        let (mut net, desk, token, returns) = abandoned_at_a_desk(&gate, deep);
        net.remove(desk.id(), token).unwrap();
        assert!(net.threads_in_use().is_empty(), "deep {deep}");
        gate.open();
        returns.next();
        net.catch_up().unwrap();
        assert!(net.threads_in_use().is_empty(), "deep {deep}");
    }
}
