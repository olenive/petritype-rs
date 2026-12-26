//! A call on one net among the many its place holds looks at that net and
//! not at the others, and answers what it would had it looked at them all.
//!
//! What a call looks at is counted, not timed: every look at the nets of a
//! token goes through its type's `Nested`, which here counts it, so a walk
//! over the place shows as a count that grows with the place.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use petritype::{
    AnyAmount, Clock, Command, ExternalState, Guard, Lent, Nested, Net, NetBuilder, NetError,
    PathStep, PlaceId, PlaceRef, Stepping, TakeArc, Timing, TokenId, TransitionId,
};

use crate::support;
use support::gate::{Gate, Returns};

/// The counts of nets compared: a call costs the same looks among each.
const FEW: usize = 3;
const MANY: usize = 3000;

/// A token that carries one net and counts each look at it.
struct Carrier {
    net: Net,
    looks: Arc<AtomicUsize>,
}

impl std::fmt::Debug for Carrier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Carrier")
    }
}

impl Nested for Carrier {
    fn nets(&self) -> Vec<(&str, &Net)> {
        self.looks.fetch_add(1, Ordering::Relaxed);
        vec![("net", &self.net)]
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        self.looks.fetch_add(1, Ordering::Relaxed);
        vec![("net", &mut self.net)]
    }
}

/// A net to carry: `In`, its port, `Vat`, a quantitative place, and `Work`, which takes a number from it,
/// inline, or on a thread where it waits at `gate`. Exposed, so that a scope
/// on it may write in the nets inside it, which `Deeper` holds.
fn carried(gate: Option<Gate>) -> Net {
    let mut b = NetBuilder::new();
    let into = b.place::<u32>("In");
    b.port(into);
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, 1.0);
    b.exposed();
    b.place_nested::<Net>("Deeper");
    let quick = gate.is_none();
    let mut work = b.transition(
        "Work",
        (TakeArc::new(into).named("number"),),
        (),
        move |_: Lent<u32>| {
            if let Some(gate) = &gate {
                gate.pass();
            }
        },
    );
    if quick {
        work.inline();
    }
    b.build().expect("the carried net builds")
}

/// The net around: `Nets`, whose nets take turns with it; `Tick`, which
/// takes a number; and `Go round`, which takes a net and passes it back.
struct World {
    net: Net,
    nets: PlaceRef<Carrier>,
    tick: TransitionId,
    go_round: TransitionId,
    tokens: Vec<TokenId>,
    looks: Arc<AtomicUsize>,
}

fn world(count: usize) -> World {
    let mut b = NetBuilder::new();
    let nets = b.place_nested::<Carrier>("Nets");
    let numbers = b.place::<u32>("Numbers");
    b.stepping(nets, Stepping::TakeTurns);
    b.seed(numbers, 0..100);
    b.exposed();
    let tick = b
        .transition(
            "Tick",
            (TakeArc::new(numbers).named("number"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .id();
    let go_round = b
        .transition(
            "Go round",
            (TakeArc::new(nets).named("net"),),
            (nets.named("net").passing_on("net"),),
            |net: Lent<Carrier>| (net.pass_on(),),
        )
        .inline()
        .id();
    let mut net = b.build().expect("the world builds");
    let looks = Arc::new(AtomicUsize::new(0));
    let tokens = (0..count)
        .map(|_| net.put(nets, carrier(carried(None), &looks)))
        .collect();
    World {
        net,
        nets,
        tick,
        go_round,
        tokens,
        looks,
    }
}

fn carrier(net: Net, looks: &Arc<AtomicUsize>) -> Carrier {
    Carrier {
        net,
        looks: Arc::clone(looks),
    }
}

impl World {
    /// `within` of the net of the token at `at`, lent by a scope.
    fn reach<R>(&mut self, at: usize, within: impl FnOnce(&mut Net) -> R) -> R {
        let token = self.tokens[at];
        self.net
            .nested_scope(self.nets.id(), token, |nets| within(nets[0].1))
            .expect("nothing holds the net")
    }
}

/// How many looks each of a few calls of `call` made at the nets of a world of
/// `count`, each on another part of the place, once two calls before them
/// have worked out what is worked out once: the call's `settled` part.
fn looks(count: usize, call: &mut dyn FnMut(&mut World, usize)) -> Vec<usize> {
    let mut world = world(count);
    let spread = |turn: usize| (turn * 1009 + 1) % count;
    for turn in 0..2 {
        call(&mut world, spread(turn));
    }
    (2..8)
        .map(|turn| {
            let before = world.looks.load(Ordering::Relaxed);
            call(&mut world, spread(turn));
            world.looks.load(Ordering::Relaxed) - before
        })
        .collect()
}

/// Checks that `call` looks at as many nets among many as among a few. A
/// net that checks what it keeps works it all out afresh, so nothing is
/// compared there.
fn looks_alike(call: &mut dyn FnMut(&mut World, usize)) {
    if world(0).net.checks_kept_answers() {
        return;
    }
    let few = looks(FEW, call);
    let many = looks(MANY, call);
    assert_eq!(
        few, many,
        "looks at a token's nets by each call, among {FEW} nets and among {MANY}"
    );
}

fn put_and_remove(net: &mut Net) {
    let into = net.place_ref::<u32>("In").expect("In");
    let put = net.put(into, 7);
    net.remove(into.id(), put).expect("the token just put");
}

#[test]
fn a_scope_that_changes_nothing_looks_at_the_net_it_reaches_alone() {
    looks_alike(&mut |world, at| {
        world.reach(at, |net| net.counts().landed);
    });
}

#[test]
fn a_change_in_a_scope_looks_at_the_net_it_reaches_alone() {
    looks_alike(&mut |world, at| {
        world.reach(at, put_and_remove);
    });
}

/// So does each write of an amount.
#[test]
fn an_amount_written_in_a_scope_looks_at_the_net_it_reaches_alone() {
    type Write = fn(PlaceId, AnyAmount) -> Command;
    let writes: [Write; 3] = [
        |place, amount| Command::AddAmount {
            place,
            amount,
            net: None,
        },
        |place, amount| Command::RemoveAmount {
            place,
            amount,
            net: None,
        },
        |place, amount| Command::SetAmount {
            place,
            amount,
            net: None,
        },
    ];
    for write in writes {
        looks_alike(&mut |world, at| {
            world.reach(at, |inner| {
                let vat = inner.place_named("Vat").expect("Vat");
                inner
                    .apply(write(vat, AnyAmount::Real(0.25)))
                    .expect("done");
            });
        });
    }
}

/// Nets reached and left as they were cost the next change nothing.
#[test]
fn a_change_after_scopes_that_changed_nothing_looks_at_one_net_alone() {
    looks_alike(&mut |world, at| {
        for reached in 0..20 {
            let count = world.tokens.len();
            world.reach((at + reached * 7) % count, |net| net.counts().landed);
        }
        world.reach(at, put_and_remove);
    });
}

#[test]
fn a_firing_in_a_scope_looks_at_the_net_it_reaches_alone() {
    looks_alike(&mut |world, at| {
        world.reach(at, |net| {
            let into = net.place_ref::<u32>("In").expect("In");
            net.put(into, 7);
            let work = net.transition_named("Work").expect("Work");
            net.fire(work).unwrap().expect("named");
        });
    });
}

/// Each asks for the summary after it, which a change has forgotten.
#[test]
fn a_put_and_a_remove_look_at_the_net_that_comes_or_goes_alone() {
    looks_alike(&mut |world, at| {
        let new = carrier(carried(None), &world.looks);
        let put = world.net.put(world.nets, new);
        assert_eq!(world.net.in_flight_summary().in_flight, 0);
        world.net.remove(world.nets.id(), world.tokens[at]).unwrap();
        assert_eq!(world.net.in_flight_summary().in_flight, 0);
        world.tokens[at] = put;
    });
}

#[test]
fn reading_a_token_s_net_looks_at_it_alone() {
    looks_alike(&mut |world, at| {
        let nets = world.net.nested(world.nets.id(), world.tokens[at]);
        assert_eq!(nets.expect("a nested place").len(), 1);
    });
}

#[test]
fn a_named_fire_of_the_net_around_looks_at_no_more_nets_among_many() {
    looks_alike(&mut |world, _| {
        world.net.fire(world.tick).unwrap().expect("named");
    });
}

/// Each net inside is asked for a turn before the net around takes its own,
/// once: one with nothing to do is not asked again until it changes.
#[test]
fn an_unnamed_fire_of_the_net_around_looks_at_no_net_with_nothing_to_do() {
    looks_alike(&mut |world, _| {
        let fired = world.net.fire(None).unwrap().expect("Tick");
        assert_eq!(fired.transition(), world.tick);
    });
}

/// Nor does a reading of whether anything is left to do.
#[test]
fn whether_the_net_is_quiescent_looks_at_no_net_with_nothing_to_do() {
    looks_alike(&mut |world, at| {
        world.reach(at, put_and_remove);
        assert!(!world.net.is_quiescent_deep(), "Tick has numbers");
    });
}

/// `Go round` takes the oldest net and puts it back as the newest.
#[test]
fn a_firing_that_moves_a_net_looks_at_that_net_alone() {
    looks_alike(&mut |world, _| {
        world.net.fire(world.go_round).unwrap().expect("named");
    });
}

// ----- what the walks found is found all the same --------------------------

/// Launches `Work` of `net`, whose function waits at `gate`, and cancels it
/// once it has come there, so that it runs on, abandoned.
fn abandon(net: &mut Net, gate: &Gate) {
    let into = net.place_ref::<u32>("In").expect("In");
    net.put(into, 1);
    let work = net.transition_named("Work").expect("Work");
    net.fire(work).unwrap().expect("named");
    gate.arrivals(1);
    net.cancel_in_flight();
    assert_eq!(net.abandoned().len(), 1, "its function runs on");
}

/// Whether the net at `at`, lent by a scope, is refused a launch for a
/// function that runs on outside it.
fn refused_from_outside(world: &mut World, at: usize) -> bool {
    world.reach(at, |net| {
        let refused = net.function_still_running();
        let into = net.place_ref::<u32>("In").expect("In");
        let put = net.put(into, 7);
        let work = net.transition_named("Work").expect("Work");
        match (net.fire(work), refused) {
            (Err(NetError::FunctionStillRunning(fired)), Some(refused)) => {
                assert!(fired.around && refused.around, "outside the net lent");
                net.remove(into.id(), put).expect("the token just put");
                true
            }
            (Ok(_), None) => false,
            (fired, refused) => panic!("told apart: {fired:?} and {refused:?}"),
        }
    })
}

/// A function abandoned two nets down, in a scope of a scope, keeps every
/// other net of the place from launching, until it returns.
#[test]
fn a_function_abandoned_deep_in_one_net_is_found_by_a_scope_on_another() {
    let gate = Gate::new();
    let mut world = world(20);
    let returns = Returns::of(&mut world.net);
    assert!(!refused_from_outside(&mut world, 3));
    let (deeper, token) = world.reach(11, |net| {
        let deeper = net.place_ref::<Net>("Deeper").expect("Deeper");
        (deeper, net.put(deeper, carried(Some(gate.clone()))))
    });
    assert!(!refused_from_outside(&mut world, 3));
    world.reach(11, |net| {
        net.nested_scope(deeper.id(), token, |nets| abandon(nets[0].1, &gate))
            .expect("nothing holds it");
    });
    assert!(refused_from_outside(&mut world, 3));
    assert!(refused_from_outside(&mut world, 19));
    let refused = world.net.fire(world.tick).unwrap_err();
    let NetError::FunctionStillRunning(refused) = refused else {
        panic!("refused for the function: {refused}");
    };
    assert_eq!(refused.path.len(), 2, "the way down to it: {refused}");

    gate.open();
    returns.next();
    world.net.catch_up().unwrap();
    assert!(!refused_from_outside(&mut world, 3));
    world.net.fire(world.tick).expect("launches again");
}

/// A net that holds an abandoned function as it is put in keeps the nets
/// already there from launching, and so no more once it is taken out.
#[test]
fn a_net_put_in_with_an_abandoned_function_is_found_and_forgotten_as_it_leaves() {
    let gate = Gate::new();
    let mut world = world(20);
    assert!(!refused_from_outside(&mut world, 3));
    let mut net = carried(Some(gate.clone()));
    abandon(&mut net, &gate);
    let token = world.net.put(world.nets, carrier(net, &world.looks));
    assert!(refused_from_outside(&mut world, 3));
    world.net.remove(world.nets.id(), token).unwrap();
    assert!(!refused_from_outside(&mut world, 3));
    gate.open();
}

/// A function a net takes on from one it replaced, in a scope, tells nothing
/// and changes no marking, and keeps the nets beside it from launching.
#[test]
fn a_function_taken_on_within_a_scope_is_found_by_a_scope_on_another() {
    let gate = Gate::new();
    let mut world = world(20);
    let mut before = carried(Some(gate.clone()));
    abandon(&mut before, &gate);
    assert!(!refused_from_outside(&mut world, 3));
    world.reach(11, |net| net.continue_abandoned(&before));
    assert!(refused_from_outside(&mut world, 3));
    let refused = world.net.fire(world.tick).unwrap_err();
    assert!(
        matches!(&refused, NetError::FunctionStillRunning(refused) if refused.path.len() == 1),
        "the net around launches nothing either: {refused}"
    );
    gate.open();
}

/// A closure that puts another net in place of the one it was lent is
/// refused by a panic, and what the net it left there holds counts from
/// then on.
#[test]
fn a_net_put_in_anothers_place_within_a_scope_is_found_though_the_scope_panics() {
    let gate = Gate::new();
    let mut world = world(20);
    let mut other = carried(Some(gate.clone()));
    abandon(&mut other, &gate);
    assert!(!refused_from_outside(&mut world, 3));
    let swapped = catch_unwind(AssertUnwindSafe(|| {
        world.reach(11, |net| std::mem::swap(net, &mut other));
    }));
    assert!(swapped.is_err(), "a net leaves its tree with its token");
    assert!(refused_from_outside(&mut world, 3));
    gate.open();
}

/// What the net around says is under way inside it, beside a count over
/// every net made here.
fn under_way(world: &World) -> (usize, usize) {
    let counted: usize = world
        .net
        .tokens(world.nets.id())
        .map(|(token, _)| {
            let nets = world.net.nested(world.nets.id(), token).expect("nested");
            nets[0].1.firings_reserved().len()
        })
        .sum();
    (world.net.in_flight_summary().reserved, counted)
}

/// A net whose `Work` waits for its launch, so that a firing of it stays
/// under way with no function running.
fn waiting() -> Net {
    let mut b = NetBuilder::new();
    let into = b.place::<u32>("In");
    b.port(into);
    b.seed(into, 0..5);
    b.transition(
        "Work",
        (TakeArc::new(into).named("number"),),
        (),
        |_: Lent<u32>| {},
    )
    .auto_concurrency(5)
    .waits_for_launch()
    .inline();
    b.build().expect("the waiting net builds")
}

fn reserve(net: &mut Net) {
    let work = net.transition_named("Work").expect("Work");
    net.fire(work).unwrap().expect("named");
}

/// The net around counts what is under way in the nets inside it after each
/// way one of them comes, goes, moves or changes.
#[test]
fn what_is_under_way_inside_is_counted_whatever_changed_it() {
    let mut world = world(20);
    let nets = world.nets;
    let looks = Arc::clone(&world.looks);
    let check = |world: &World, expected: usize, what: &str| {
        assert_eq!(under_way(world), (expected, expected), "{what}");
    };
    let scoped = |world: &mut World, token: TokenId, within: &mut dyn FnMut(&mut Net)| {
        world
            .net
            .nested_scope(nets.id(), token, |nets| within(nets[0].1))
            .expect("nothing holds the net");
    };
    check(&world, 0, "nothing yet");
    let first = world.net.put(nets, carrier(waiting(), &looks));
    check(&world, 0, "a net put in");
    // The net's own turn first, then that of a net inside.
    world.net.fire(None).unwrap().expect("something to fire");
    let fired = world.net.fire(None).unwrap().expect("something to fire");
    assert_eq!(fired.path().len(), 1, "in a net inside: {fired:?}");
    check(&world, 1, "reserved by an unnamed fire");
    scoped(&mut world, first, &mut reserve);
    check(&world, 2, "reserved in a scope");
    let second = world.net.put(nets, carrier(waiting(), &looks));
    scoped(&mut world, second, &mut reserve);
    check(&world, 3, "reserved in another net");
    scoped(&mut world, first, &mut |net| {
        let work = net.transition_named("Work").expect("Work");
        net.cancel(work).expect("reserved");
    });
    check(&world, 2, "cancelled in a scope");
    // The oldest net is taken and passed back at each, those with a firing
    // reserved among them.
    for _ in 0..world.net.count(nets.id()) {
        world.net.fire(world.go_round).unwrap().expect("named");
        check(&world, 2, "nets moved by a firing");
    }
    // A net at rest replaced by another, which then changes.
    let replaced = world.tokens[10];
    world
        .net
        .replace(nets, replaced, carrier(waiting(), &looks))
        .unwrap();
    check(&world, 2, "a net replaced");
    scoped(&mut world, replaced, &mut reserve);
    check(&world, 3, "reserved in the net that replaced it");
    world.net.cancel_in_flight();
    check(&world, 0, "all cancelled");
    world.net.remove(nets.id(), second).unwrap();
    scoped(&mut world, first, &mut reserve);
    check(&world, 1, "one more, a net removed before it");
}

/// Gives the net at each of `at` that many numbers to work on.
fn give_work(world: &mut World, work: &[(usize, u32)]) {
    for &(at, numbers) in work {
        world.reach(at, |net| {
            let into = net.place_ref::<u32>("In").expect("In");
            for number in 0..numbers {
                net.put(into, number);
            }
        });
    }
}

/// Which net each of `turns` unnamed fires fired in: by its place in
/// `world.tokens`, `None` for the net around.
fn turns(world: &mut World, turns: usize) -> Vec<Option<usize>> {
    (0..turns)
        .map(|_| {
            let fired = world.net.fire(None).unwrap().expect("something to fire");
            fired.path().first().map(|step| {
                let PathStep::Token { token, .. } = step else {
                    panic!("a token's net: {step:?}");
                };
                let at = world.tokens.iter().position(|each| each == token);
                at.expect("a token of the world")
            })
        })
        .collect()
}

/// Has the net around look at every net inside, so that it knows from then on
/// which have nothing to do.
fn look_at_all(world: &World) {
    assert_eq!(world.net.in_flight_summary().in_flight, 0);
    assert!(!world.net.is_quiescent_deep(), "Tick has numbers");
}

/// The ring goes round the nets with something to do in the order their
/// tokens stand, from after the one that fired last, whether that one still
/// has something to do, has moved or is gone.
#[test]
fn turns_go_round_the_nets_with_something_to_do_in_their_order() {
    let own = None;
    let mut world = world(20);
    assert_eq!(turns(&mut world, 2), [own, own]);
    give_work(&mut world, &[(4, 1), (9, 3), (15, 2)]);
    assert_eq!(
        turns(&mut world, 9),
        [
            Some(4),
            Some(9),
            Some(15),
            own,
            Some(9),
            Some(15),
            own,
            Some(9),
            own
        ]
    );
    // After a net that is left with nothing to do, those behind it come
    // before the net around, and those before it after.
    give_work(&mut world, &[(9, 1)]);
    assert_eq!(turns(&mut world, 1), [Some(9)]);
    look_at_all(&world);
    give_work(&mut world, &[(2, 1), (12, 1)]);
    assert_eq!(turns(&mut world, 3), [Some(12), own, Some(2)]);
    // Four taken from the front and put behind, the third of them the last
    // to fire: the ring goes on from where it stands now.
    for at in 0..4 {
        let carrier = world.net.take(world.nets, 1).pop().expect("the oldest");
        world.tokens[at] = world.net.put(world.nets, carrier);
    }
    look_at_all(&world);
    give_work(&mut world, &[(0, 1), (3, 1)]);
    assert_eq!(turns(&mut world, 3), [Some(3), own, Some(0)]);
    give_work(&mut world, &[(5, 1)]);
    assert_eq!(turns(&mut world, 2), [own, Some(5)]);
    give_work(&mut world, &[(1, 1), (6, 1), (7, 1)]);
    world
        .net
        .remove(world.nets.id(), world.tokens[5])
        .expect("nothing holds it");
    // The cursor names no net of the ring: all come after the net around.
    assert_eq!(turns(&mut world, 4), [own, Some(6), Some(7), Some(1)]);
}

/// A net with a timed transition enabled has something to tell though
/// nothing can launch: once the clock comes to its instant, its turn is
/// taken, though nothing changed it in between.
#[test]
fn a_net_waiting_for_the_clock_takes_its_turn_when_it_is_due() {
    let mut b = NetBuilder::new();
    let nets = b.place_nested::<Net>("Nets");
    b.stepping(nets, Stepping::TakeTurns);
    b.exposed();
    b.clock(Clock::simulated(SystemTime::UNIX_EPOCH));
    let mut net = b.build().unwrap();
    for number in 0..20 {
        let mut b = NetBuilder::new();
        let into = b.place::<u32>("In");
        b.seed(into, (number == 13).then_some(1));
        b.transition(
            "Work",
            (TakeArc::new(into).named("number"),),
            (),
            |_: Lent<u32>| {},
        )
        .timing(Timing::after(Duration::from_secs(60)))
        .inline();
        net.put(nets, b.build().unwrap());
    }
    for _ in 0..3 {
        assert!(net.fire(None).unwrap().is_none(), "not due yet");
        assert!(!net.is_quiescent_deep(), "but enabled");
    }
    let due = SystemTime::UNIX_EPOCH + Duration::from_secs(60);
    assert_eq!(net.advance().unwrap(), due);
    let fired = net.fire(None).unwrap().expect("due");
    assert_eq!(fired.path().len(), 1);
    assert!(net.fire(None).unwrap().is_none() && net.is_quiescent_deep());
}

/// A net whose guard reads external state is asked again at each step, with
/// no change of it in between.
#[test]
fn a_net_that_reads_external_state_is_asked_again_though_nothing_changed_it() {
    let mut world = world(20);
    let open = Arc::new(AtomicBool::new(false));
    let read = Arc::clone(&open);
    let mut b = NetBuilder::new();
    let into = b.place::<u32>("In");
    b.seed(into, [1]);
    b.transition(
        "Work",
        (TakeArc::new(into).named("number"),),
        (),
        |_: Lent<u32>| {},
    )
    .guard(Guard::function("open", ("number",), move |_: &u32| {
        read.load(Ordering::Relaxed)
    }))
    .reads_external_state(ExternalState::new())
    .inline();
    let net = b.build().unwrap();
    world.net.put(world.nets, carrier(net, &world.looks));
    for _ in 0..4 {
        let fired = world.net.fire(None).unwrap().expect("Tick");
        assert!(fired.path().is_empty(), "nothing inside is open yet");
        look_at_all(&world);
    }
    open.store(true, Ordering::Relaxed);
    let fired = world.net.fire(None).unwrap().expect("Work");
    assert_eq!(fired.path().len(), 1, "open now");
}

/// A net with something enabled that cannot launch keeps the net around from
/// being quiescent, however often others change: here `Ship`, whose one
/// token carries a net with a firing reserved.
#[test]
fn a_net_with_something_enabled_that_waits_is_not_taken_to_have_nothing() {
    let mut b = NetBuilder::new();
    let into = b.place::<u32>("In");
    b.seed(into, [1]);
    b.transition(
        "Work",
        (TakeArc::new(into).named("number"),),
        (),
        |_: Lent<u32>| {},
    )
    .waits_for_launch()
    .inline();
    let cargo = b.build().unwrap();
    let mut b = NetBuilder::new();
    let hold = b.place_nested::<Net>("Hold");
    b.seed(hold, [cargo]);
    b.exposed();
    b.transition(
        "Ship",
        (TakeArc::new(hold).named("net"),),
        (),
        |_: Lent<Net>| {},
    )
    .inline();
    let port = b.build().unwrap();

    let mut b = NetBuilder::new();
    let ports = b.place_nested::<Net>("Ports");
    b.exposed();
    let mut net = b.build().unwrap();
    let port = net.put(ports, port);
    let other = net.put(ports, carried(None));
    net.nested_scope(ports.id(), port, |nets| {
        let (token, _) = nets[0].1.tokens(hold.id()).next().expect("the cargo");
        nets[0]
            .1
            .nested_scope(hold.id(), token, |nets| reserve(nets[0].1))
            .unwrap();
    })
    .unwrap();
    for _ in 0..3 {
        assert!(net.fire(None).unwrap().is_none(), "nothing can launch");
        assert!(!net.is_quiescent_deep(), "but Ship is enabled");
        net.nested_scope(ports.id(), other, |nets| put_and_remove(nets[0].1))
            .unwrap();
    }
}

/// Who says how much a firing puts, if any function does.
#[derive(Clone, Copy)]
enum Puts {
    Fixed,
    ByFunction,
    NoFunction,
}

/// A firing that moves, reads, surveys and is inhibited by an amount looks at
/// no net but its own, also where its function gives the amount it puts and
/// where it has no function.
#[test]
fn a_firing_of_an_amount_looks_alike_among_few_nets_and_many() {
    let looks = |count: usize, puts: Puts| -> Vec<usize> {
        let looks = Arc::new(AtomicUsize::new(0));
        let mut b = NetBuilder::new();
        let vats = b.place_nested::<Carrier>("Vats");
        b.stepping(vats, Stepping::Passive);
        b.exposed();
        let mut net = b.build().unwrap();
        let tokens: Vec<TokenId> = (0..count)
            .map(|_| {
                let mut b = NetBuilder::new();
                let vat = b.quantitative_place::<f64>("Vat");
                b.seed_amount(vat, 9.0);
                b.port(vat);
                let back = vat.put(1.0).named("back");
                let given = vat.put_by_function().at_most(1.0).named("back");
                macro_rules! turns {
                    ($turn:expr) => {
                        $turn
                            .amount_arc(vat.take(1.0).named("out"))
                            .amount_arc(vat.read(5.0).named("gauge"))
                            .amount_arc(vat.survey().named("rest"))
                            .amount_arc(vat.inhibit_from(10.0).named("full"))
                    };
                }
                match puts {
                    Puts::Fixed => {
                        turns!(b.transition("Turn", (), (), || ()))
                            .amount_arc(back)
                            .inline();
                    }
                    Puts::ByFunction => {
                        turns!(b.transition("Turn", (), (given,), || (1.0,))).inline();
                    }
                    Puts::NoFunction => {
                        turns!(b.transition_no_function("Turn")).amount_arc(back);
                    }
                }
                net.put(vats, carrier(b.build().unwrap(), &looks))
            })
            .collect();
        let mut turn = |at: usize| {
            net.nested_scope(vats.id(), tokens[at], |nets| {
                let turn = nets[0].1.transition_named("Turn").expect("Turn");
                nets[0].1.fire(turn).expect("it fits");
            })
            .unwrap();
        };
        turn(1);
        [0, count / 2, count - 1]
            .map(|at| {
                let before = looks.load(Ordering::Relaxed);
                turn(at);
                looks.load(Ordering::Relaxed) - before
            })
            .to_vec()
    };
    if !world(0).net.checks_kept_answers() {
        for puts in [Puts::Fixed, Puts::ByFunction, Puts::NoFunction] {
            assert_eq!(looks(FEW, puts), looks(MANY, puts));
        }
    }
}
