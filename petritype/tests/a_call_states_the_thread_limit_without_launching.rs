//! `Net::set_thread_limit` states the thread limit of a tree of nets as a
//! launching call's `Launch::threads` does, and launches nothing
//! (`rules/firing.md` 15): the limit is in force in the whole tree until
//! another is stated, whatever is in use, and the call lands nothing.
//!
//! The number is a `NonZeroUsize` in both, so neither can state a limit
//! that is no whole number of 1 or more. Each asks for the net itself,
//! `&mut Net`, so a transition function, which is lent a net of its tree
//! to read and to write at its ports, is refused both as its program
//! compiles (`tests/ui/fail_carried_net_only_reads_and_writes_ports.rs`),
//! and a net a firing holds is lent to no caller, for either.
//!
//! Transition functions wait at gates the test opens, and a return is
//! heard through `wake_on_return`. Nothing sleeps or polls.

use std::collections::BTreeMap;
use std::num::{NonZeroU32, NonZeroUsize};

use petritype::{
    Firing, Launch, Lent, Net, NetBuilder, NetError, Outcome, PlaceId, ReadArc, TakeArc, TokenId,
    TransitionId,
};

use crate::support;
use support::gate::{Gate, Returns};

/// So many threads, as a limit.
fn threads(limit: usize) -> NonZeroUsize {
    NonZeroUsize::new(limit).expect("1 or more")
}

/// A launch that states a thread limit of `limit`, returning at launch.
fn limited(limit: usize) -> Launch {
    Launch {
        threads: Some(threads(limit)),
        wait: false,
    }
}

/// So many calls at one to a thread in use.
fn calls(count: u64) -> BTreeMap<NonZeroU32, u64> {
    BTreeMap::from([(NonZeroU32::MIN, count)])
}

/// The limit a launch was refused by for want of a thread, and how many
/// calls it was told were in use.
fn waiting(refused: Result<Option<Firing>, NetError>) -> (usize, Vec<u64>) {
    match refused {
        Err(NetError::WaitingForThread(waiting)) => (
            waiting.limit.get(),
            waiting.in_use.values().copied().collect(),
        ),
        other => panic!("refused for want of a thread, not {other:?}"),
    }
}

/// `Jobs -(Own)-> Done` on a thread, a token at `Jobs`, in `b`.
fn own(b: &mut NetBuilder) -> (TransitionId, [PlaceId; 2]) {
    let jobs = b.place::<u32>("Jobs");
    let done = b.place::<u32>("Done");
    b.seed(jobs, [5]);
    let own = b
        .transition(
            "Own",
            (TakeArc::new(jobs).named("n"),),
            (done.named("done"),),
            |n: Lent<u32>| (*n * 2,),
        )
        .id();
    (own, [jobs.id(), done.id()])
}

/// A tree of two nets: the net around, with `Hold`, whose function waits
/// at a gate, and an `Own`; and at its `Shelf` a token that is a net with
/// an `Own` of its own.
struct Tree {
    net: Net,
    hold: TransitionId,
    own: TransitionId,
    /// `Held`, `Spent`, `Jobs` and `Done` of the net around.
    places: [PlaceId; 4],
    shelf: PlaceId,
    token: TokenId,
    inner_own: TransitionId,
    /// `Jobs` and `Done` of the net inside.
    inner_places: [PlaceId; 2],
}

impl Tree {
    fn new(gate: &Gate) -> Tree {
        let mut inner = NetBuilder::new();
        let (inner_own, inner_places) = own(&mut inner);
        let gate = gate.clone();
        let mut b = NetBuilder::new();
        let held = b.place::<u32>("Held");
        let spent = b.place::<u32>("Spent");
        b.seed(held, [1]);
        let hold = b
            .transition(
                "Hold",
                (TakeArc::new(held).named("n"),),
                (spent.named("spent"),),
                move |n: Lent<u32>| {
                    gate.pass();
                    (*n * 10,)
                },
            )
            .id();
        let (own, [jobs, done]) = own(&mut b);
        let shelf = b.place_nested::<Net>("Shelf");
        b.seed(shelf, [inner.build().unwrap()]);
        let net = b.build().unwrap();
        let (token, _) = net.tokens(shelf.id()).next().unwrap();
        Tree {
            net,
            hold,
            own,
            places: [held.id(), spent.id(), jobs, done],
            shelf: shelf.id(),
            token,
            inner_own,
            inner_places,
        }
    }

    /// The net inside, to read.
    fn inner(&self) -> &Net {
        self.net.nested(self.shelf, self.token).unwrap()[0].1
    }

    /// `f`, asked of the net inside, lent by a scope.
    fn in_inner<R>(&mut self, f: impl FnOnce(&mut Net) -> R) -> R {
        self.net
            .nested_scope(self.shelf, self.token, |nets| f(&mut *nets[0].1))
            .unwrap()
    }

    /// How many tokens each place of both nets holds.
    fn marking(&self) -> Vec<usize> {
        let around = self.places.iter().map(|&place| self.net.count(place));
        let inside = self.inner_places.iter().map(|&p| self.inner().count(p));
        around.chain(inside).collect()
    }

    /// The limit in force as each net of the tree reads it.
    fn limits(&self) -> [usize; 2] {
        [self.net.threads().get(), self.inner().threads().get()]
    }
}

/// One thread stated on either net of the tree is in force in both, with
/// nothing launched, reserved or moved. `Hold`, fired by a call that states
/// none, then has the one thread, and `Own` cannot start in either net
/// while it runs. The limit stays until another is stated, on either net.
#[test]
fn it_states_the_limit_of_the_whole_tree_and_launches_nothing() {
    for inside in [false, true] {
        let case = if inside {
            "stated on the net inside"
        } else {
            "stated on the net around"
        };
        let gate = Gate::new();
        let mut tree = Tree::new(&gate);
        let returns = Returns::of(&mut tree.net);
        let before = tree.marking();
        assert_eq!(tree.limits(), [16, 16], "{case}: none stated yet");

        if inside {
            tree.in_inner(|net| net.set_thread_limit(threads(1)));
        } else {
            tree.net.set_thread_limit(threads(1));
        }
        assert_eq!(tree.limits(), [1, 1], "{case}: in force in the whole tree");
        for net in [&tree.net, tree.inner()] {
            assert!(net.threads_in_use().is_empty(), "{case}");
            assert!(net.firings_in_flight().is_empty(), "{case}");
            assert!(net.firings_reserved().is_empty(), "{case}");
        }
        assert_eq!(tree.marking(), before, "{case}: no token moved");

        let hold = tree.net.fire(tree.hold).unwrap().expect("named");
        gate.arrivals(1);
        assert_eq!(tree.inner().threads_in_use(), calls(1), "{case}");
        let own = tree.own;
        assert_eq!(waiting(tree.net.fire(own)), (1, vec![1]), "{case}");
        let inner_own = tree.inner_own;
        assert_eq!(
            waiting(tree.in_inner(|net| net.fire(inner_own))),
            (1, vec![1]),
            "{case}: nor in the net inside"
        );
        let mut taken = before.clone();
        taken[0] = 0;
        assert_eq!(tree.marking(), taken, "{case}: Hold's token alone is taken");

        gate.open();
        returns.next();
        tree.net.wait(&[hold]).unwrap();
        let landed = tree
            .in_inner(|net| net.fire_with(inner_own, Launch::WAIT))
            .unwrap()
            .expect("named");
        assert!(
            matches!(landed.outcome(), Some(Outcome::Landed { .. })),
            "{case}"
        );
        assert_eq!(tree.limits(), [1, 1], "{case}: until another is stated");
        tree.in_inner(|net| net.set_thread_limit(threads(2)));
        assert_eq!(tree.limits(), [2, 2], "{case}");
    }
}

/// Two calls of `Work` are on threads under a limit of 2. One thread stated
/// then, by `set_thread_limit` or by a launching call, is in force though
/// two are in use: both go on, and `Own` starts only once both have landed.
#[test]
fn a_limit_below_the_threads_in_use_is_in_force_and_stops_nothing() {
    for by_a_launching_call in [false, true] {
        let case = if by_a_launching_call {
            "a launching call"
        } else {
            "set_thread_limit"
        };
        let (first_gate, second_gate) = (Gate::new(), Gate::new());
        let gates = support::gate::InTurn::new(&[first_gate.clone(), second_gate.clone()]);
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("In");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [1, 2]);
        let work = b
            .transition(
                "Work",
                (TakeArc::new(inbox).named("n"),),
                (out.named("out"),),
                move |n: Lent<u32>| {
                    gates.pass();
                    (*n * 10,)
                },
            )
            .auto_concurrency(2)
            .id();
        let (own, [jobs, done]) = own(&mut b);
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);

        let working = [(); 2].map(|()| net.fire_with(work, limited(2)).unwrap().expect("named"));
        first_gate.arrivals(1);
        second_gate.arrivals(1);
        assert_eq!(net.threads_in_use(), calls(2), "{case}");

        if by_a_launching_call {
            assert_eq!(waiting(net.fire_with(own, limited(1))), (1, vec![2]));
        } else {
            net.set_thread_limit(threads(1));
        }
        assert_eq!(net.threads().get(), 1, "{case}: in force");
        assert_eq!(net.threads_in_use(), calls(2), "{case}");
        assert_eq!(
            net.firings_in_flight().len(),
            2,
            "{case}: nothing is stopped"
        );

        first_gate.open();
        returns.next();
        net.catch_up().unwrap();
        assert_eq!(
            waiting(net.fire(own)),
            (1, vec![1]),
            "{case}: the one thread is still in use"
        );
        assert_eq!(net.count(jobs), 1, "{case}");
        second_gate.open();
        returns.next();
        net.wait(&working).unwrap();
        let landed = net.fire_with(own, Launch::WAIT).unwrap().expect("named");
        assert!(
            matches!(landed.outcome(), Some(Outcome::Landed { .. })),
            "{case}"
        );
        assert_eq!((net.count(out.id()), net.count(done)), (2, 1), "{case}");
    }
}

/// `Hold`'s function has returned and its firing has not landed: stating a
/// limit leaves it in flight, its thread counted, for the next call that
/// lands; a launching call that states one lands it first.
#[test]
fn it_lands_nothing() {
    let gate = Gate::new();
    let mut tree = Tree::new(&gate);
    let returns = Returns::of(&mut tree.net);
    let spent = tree.places[1];
    let hold = tree.net.fire(tree.hold).unwrap().expect("named");
    gate.open();
    returns.next();

    tree.net.set_thread_limit(threads(1));
    assert!(hold.outcome().is_none(), "returned, and not landed");
    assert_eq!(tree.net.threads_in_use(), calls(1));
    assert_eq!(tree.net.firings_in_flight().len(), 1);
    assert_eq!(tree.net.count(spent), 0);
    tree.in_inner(|net| net.set_thread_limit(threads(1)));
    assert!(hold.outcome().is_none(), "nor stated on the net inside");
    assert_eq!(tree.net.threads_in_use(), calls(1));

    let own = tree.own;
    let launched = tree.net.fire_with(own, limited(1)).unwrap();
    assert!(
        launched.is_some(),
        "a launching call lands Hold, then judges"
    );
    assert!(matches!(hold.outcome(), Some(Outcome::Landed { .. })));
    assert_eq!(tree.net.count(spent), 1);
}

/// A net a firing holds is lent to no caller: while `Read` reads the token
/// that carries the net at `Shelf`, the scope that would lend it is refused
/// before a launching call or `set_thread_limit` is asked of it, in the
/// same words, and the tree's limit stays. Stated on the net around, which
/// nothing holds, the limit is in force in the net held too.
#[test]
fn a_net_a_firing_holds_is_lent_for_neither() {
    let gate = Gate::new();
    let mut carried = NetBuilder::new();
    let (carried_own, _) = own(&mut carried);
    let mut b = NetBuilder::new();
    let shelf = b.place_nested::<Net>("Shelf");
    let go = b.place::<u32>("Go");
    let spent = b.place::<u32>("Spent");
    b.seed(shelf, [carried.build().unwrap()]);
    b.seed(go, [1]);
    let read = {
        let gate = gate.clone();
        b.transition(
            "Read",
            (
                ReadArc::new(shelf).named("shelf"),
                TakeArc::new(go).named("n"),
            ),
            (spent.named("spent"),),
            move |_: &Net, n: Lent<u32>| {
                gate.pass();
                (*n,)
            },
        )
        .id()
    };
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    let (token, _) = net.tokens(shelf.id()).next().unwrap();
    net.nested_scope(shelf.id(), token, |nets| {
        nets[0].1.set_thread_limit(threads(3));
    })
    .unwrap();
    assert_eq!(
        net.threads().get(),
        3,
        "stated on the net inside, kept for the tree"
    );

    let reading = net.fire(read).unwrap().expect("named");
    gate.arrivals(1);
    let by_set = net
        .nested_scope(shelf.id(), token, |nets| {
            nets[0].1.set_thread_limit(threads(2));
        })
        .expect_err("the net is held");
    let by_a_launching_call = net
        .nested_scope(shelf.id(), token, |nets| {
            nets[0].1.fire_with(carried_own, limited(2))
        })
        .expect_err("the net is held");
    assert!(
        matches!(by_set, NetError::BeingRead { .. }),
        "refused as a token being read: {by_set}"
    );
    assert_eq!(by_set.to_string(), by_a_launching_call.to_string());
    let held = |net: &Net| net.nested(shelf.id(), token).unwrap()[0].1.threads().get();
    assert_eq!((net.threads().get(), held(&net)), (3, 3), "the limit stays");

    net.set_thread_limit(threads(2));
    assert_eq!(
        (net.threads().get(), held(&net)),
        (2, 2),
        "the net around is not held"
    );
    gate.open();
    returns.next();
    net.wait(&[reading]).unwrap();
}
