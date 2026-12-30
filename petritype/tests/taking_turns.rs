//! Engine policies (DESIGN §6.1, §6.6, §13).
//!
//! A third tie-break, [`TieBreak::RoundRobin`], takes a net's transitions in
//! turn. The second policy, a net and the nets its tokens carry
//! taken in turn so that an outer net that can always fire no longer
//! starves its inner nets, is the stepping rule [`Stepping::TakeTurns`] of a
//! nested place, and its tests here are the evidence that one level of take
//! turns steps as that policy did. The rules' own tests are in
//! `tests/stepping.rs`.

use petritype::drivers::{self, DriverError, Limits, Mode, RunSignal};
use petritype::{
    Filter, Firing, Launch, Lent, Nested, Net, NetBuilder, NetId, Offered, Outcome, PlaceRef,
    ReadArc, Selector, Stepping, TakeArc, TieBreak, TransitionId,
};

use crate::support;
use support::Waiting;
use support::gate::Gate;

// ----- round robin -------------------------------------------------------------

/// A chain `A -> First -> B -> Second -> C`, `a` tokens in `A` and `b` in `B`.
fn pipeline(a: u32, b_seed: u32, tie_break: TieBreak) -> (Net, TransitionId, TransitionId) {
    let mut b = NetBuilder::new();
    let start = b.place::<u32>("A");
    let mid = b.place::<u32>("B");
    let end = b.place::<u32>("C");
    b.seed(start, 0..a);
    b.seed(mid, 0..b_seed);
    let first = b
        .transition(
            "First",
            (TakeArc::new(start).named("start"),),
            (mid.named("mid").passing_on("start"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let second = b
        .transition(
            "Second",
            (TakeArc::new(mid).named("mid"),),
            (end.named("end").passing_on("mid"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    b.tie_break(tie_break);
    (b.build().expect("a pipeline"), first, second)
}

/// Three transitions competing for the tokens of one place.
fn rivals(tokens: u32) -> (Net, [TransitionId; 3]) {
    rivals_with(tokens, None)
}

/// [`rivals`], its net built with `selector`, if any.
fn rivals_with(tokens: u32, selector: Option<Selector>) -> (Net, [TransitionId; 3]) {
    let mut b = NetBuilder::new();
    let pool = b.place::<u32>("Pool");
    let out = b.place::<u32>("Out");
    b.seed(pool, 0..tokens);
    let ids = ["Left", "Middle", "Right"].map(|name| {
        b.transition(
            name,
            (TakeArc::new(pool).named("pool"),),
            (out.named("out").passing_on("pool"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id()
    });
    b.tie_break(TieBreak::RoundRobin);
    if let Some(selector) = selector {
        b.selector(selector);
    }
    (b.build().expect("three rivals"), ids)
}

/// Every firing `step` makes until the net is quiescent, in order.
fn run_order(net: &mut Net) -> Vec<TransitionId> {
    std::iter::from_fn(|| net.step_one().expect("nothing fails")).collect()
}

/// The net's choice, fired by an unnamed `fire` and waited for: the
/// transition its tie-break or selector gave.
fn choice(net: &mut Net) -> Option<TransitionId> {
    let firing = net.fire(None).expect("nothing refused")?;
    let outcomes = net.wait(std::slice::from_ref(&firing)).expect("its own");
    assert!(outcomes[0].landed(), "{firing:?}");
    Some(firing.transition())
}

#[test]
fn a_pipeline_alternates_its_stages_under_round_robin() {
    let (mut net, first, second) = pipeline(3, 0, TieBreak::RoundRobin);
    assert_eq!(net.tie_break(), TieBreak::RoundRobin);
    assert_eq!(
        run_order(&mut net),
        [first, second, first, second, first, second]
    );

    // Not flow order: with tokens already in `B`, flow order drains `B`
    // first, and turn order still alternates.
    let (mut net, first, second) = pipeline(3, 2, TieBreak::RoundRobin);
    assert_eq!(
        run_order(&mut net),
        [first, second, first, second, first, second, second, second]
    );
    let (mut net, first, second) = pipeline(3, 2, TieBreak::LastDeclared);
    assert_eq!(
        run_order(&mut net),
        [second, second, first, second, first, second, first, second]
    );
}

#[test]
fn rivals_take_turns_skipping_what_cannot_fire_and_priority_still_wins() {
    let (mut net, [left, middle, right]) = rivals(6);
    assert_eq!(
        run_order(&mut net),
        [left, middle, right, left, middle, right]
    );

    // A switched-off transition is not enabled, so never a candidate.
    let (mut net, [left, middle, right]) = rivals(4);
    net.switch_off(middle).expect("Middle exists");
    assert_eq!(run_order(&mut net), [left, right, left, right]);

    // A tie is only a tie between equal priorities.
    let mut b = NetBuilder::new();
    let pool = b.place::<u32>("Pool");
    let out = b.place::<u32>("Out");
    b.seed(pool, 0..3);
    b.transition(
        "Low",
        (TakeArc::new(pool).named("pool"),),
        (out.named("out").passing_on("pool"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    let high = b
        .transition(
            "High",
            (TakeArc::new(pool).named("pool"),),
            (out.named("out").passing_on("pool"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .priority(1.0)
        .id();
    b.tie_break(TieBreak::RoundRobin);
    let mut net = b.build().expect("a prioritised pair");
    assert_eq!(run_order(&mut net), [high, high, high]);
}

/// The cursor moves when the net's own choice fires, by an unnamed `fire`,
/// and not for a firing by name.
#[test]
fn the_cursor_moves_only_when_a_default_choice_is_taken() {
    let (mut net, [left, middle, right]) = rivals(12);

    assert_eq!(
        choice(&mut net),
        Some(left),
        "no cursor yet: the first declared"
    );

    // Firing by name is not the default selector's choice.
    net.fire_and_wait(right).expect("Right is enabled");
    assert_eq!(
        choice(&mut net),
        Some(middle),
        "the cursor stayed on Left: the next in turn after it"
    );

    // The tie-break is the net's as built, and its topology says so: the
    // turns go on, wrapping round after the last declared.
    assert_eq!(net.tie_break(), TieBreak::RoundRobin);
    assert_eq!(net.topology().tie_break, TieBreak::RoundRobin);
    assert_eq!(choice(&mut net), Some(right), "after Middle");
    assert_eq!(
        choice(&mut net),
        Some(left),
        "after Right, round to the first declared"
    );

    // A net with a selector, given at build, does not read
    // the cursor: its selector chooses, and the round robin takes no turns.
    let last = Selector::function("last", (), |offered: &[Offered]| {
        offered.last().map(|o| o.transition)
    });
    let (mut net, [_, _, right]) = rivals_with(3, Some(last));
    assert_eq!(run_order(&mut net), [right, right, right]);
}

#[test]
fn every_net_has_its_own_cursor() {
    // An inner net of rivals inside a quiet outer net, stepped deep: its
    // turns are its own.
    let (inner, [left, middle, right]) = rivals(3);
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    b.seed(desk, [inner]);
    b.tie_break(TieBreak::RoundRobin);
    let mut net = b.build().expect("one inner net");
    let order: Vec<TransitionId> =
        std::iter::from_fn(|| net.fire_choice_and_wait().expect("no failure"))
            .map(|step| step.transition())
            .collect();
    assert_eq!(order, [left, middle, right]);
}

#[cfg(feature = "serde")]
mod saved {
    use petritype::serde_json;
    use petritype::{Lent, Net, NetBuilder, Params, Stepping, TakeArc, Templates, TieBreak};

    use super::choice;
    use super::support::Waiting;

    /// `Rivals`: `Left` and `Right` compete for `Pool`, which holds 0 to 5,
    /// under round robin, beside an empty `Desk` of nets that take turns.
    fn templates() -> Templates {
        let mut templates = Templates::new();
        templates.register("Rivals", |_: &Params| {
            let mut b = NetBuilder::new();
            let pool = b.place::<u32>("Pool");
            let out = b.place::<u32>("Out");
            let desk = b.place_nested::<Net>("Desk");
            b.serializable(pool);
            b.serializable(out);
            b.serializable(desk);
            b.seed(pool, 0..6);
            b.transition(
                "Left",
                (TakeArc::new(pool).named("pool"),),
                (out.named("out").passing_on("pool"),),
                |n: Lent<u32>| (n.pass_on(),),
            );
            b.transition(
                "Right",
                (TakeArc::new(pool).named("pool"),),
                (out.named("out").passing_on("pool"),),
                |n: Lent<u32>| (n.pass_on(),),
            );
            b.tie_break(TieBreak::RoundRobin);
            b.stepping(desk, Stepping::TakeTurns);
            b.build()
        });
        templates
    }

    #[test]
    fn a_restored_a_duplicated_or_a_rebuilt_net_starts_its_round_afresh() {
        let templates = templates();
        let mut net = templates.build("Rivals", &Params::new()).expect("built");
        let left = net.transition_named("Left").expect("Left");
        let right = net.transition_named("Right").expect("Right");
        // The cursor is on Left once it has fired: each copy is asked for
        // its choice before the original is.
        assert_eq!(net.step_one().expect("fires"), Some(left));

        let saved = serde_json::to_value(&net).expect("a stamped net saves");
        let mut restored = templates.restore(saved).expect("and restores");
        assert_eq!(restored.tie_break(), TieBreak::RoundRobin, "the factory's");
        assert_eq!(choice(&mut restored), Some(left), "the cursor is not saved");

        let desk = net.place_named("Desk").expect("Desk");
        net.set_stepping(desk, Stepping::Passive)
            .expect("Desk holds nets");
        let mut duplicate = net.duplicate().expect("a duplicate");
        assert_eq!(
            (duplicate.tie_break(), duplicate.stepping(desk)),
            (TieBreak::RoundRobin, Some(Stepping::Passive)),
            "the settings are"
        );
        assert_eq!(choice(&mut duplicate), Some(left), "nor duplicated");
        assert_eq!(
            choice(&mut net),
            Some(right),
            "the original's cursor is on Left"
        );
        let restored = templates
            .restore(serde_json::to_value(&net).expect("saves"))
            .expect("restores");
        assert_eq!(
            restored.stepping(desk),
            Some(Stepping::Passive),
            "a rule is saved"
        );

        // A reset is a rebuild, and a rebuilt net has no cursor either.
        let mut rebuilt = templates.build("Rivals", &Params::new()).expect("built");
        assert_eq!(choice(&mut rebuilt), Some(left));
    }
}

// ----- take turns, one level deep ---------------------------------------------

/// A bare inner net with `jobs` things to do: `Todo -Work-> Done`.
fn worker(jobs: u32) -> Net {
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    let done = b.place::<u32>("Done");
    b.seed(todo, 0..jobs);
    b.transition(
        "Work",
        (TakeArc::new(todo).named("todo"),),
        (done.named("done").passing_on("todo"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    b.build().expect("a worker")
}

/// How much an inner net has left to do.
fn todo(net: &Net) -> usize {
    net.count(net.place_named("Todo").expect("a worker has a Todo"))
}

/// An outer net that can always fire (`Spin` puts back what it takes) and
/// a `Desk` of workers under `stepping`, plus a passive `Shelf` holding a
/// worker no deep step may touch.
struct Carousel {
    net: Net,
    desk: PlaceRef<Net>,
    spin: TransitionId,
}

fn carousel(stepping: Stepping, workers: &[u32]) -> Carousel {
    carousel_that(stepping, workers, false)
}

/// A [`carousel`] whose `Spin` is inline or not.
fn carousel_that(stepping: Stepping, workers: &[u32], inline: bool) -> Carousel {
    let mut b = NetBuilder::new();
    let wheel = b.place::<u32>("Wheel");
    let desk = b.place_nested::<Net>("Desk");
    let shelf = b.place_nested::<Net>("Shelf");
    b.stepping(desk, stepping);
    b.stepping(shelf, Stepping::Passive);
    b.seed(wheel, [0]);
    b.seed(desk, workers.iter().map(|&jobs| worker(jobs)));
    b.seed(shelf, [worker(5)]);
    // Some tests take a token off the wheel or the desk from outside.
    b.exposed();
    let mut spin = b.transition(
        "Spin",
        (TakeArc::new(wheel).named("wheel"),),
        (wheel.named("wheel"),),
        |n: Lent<u32>| (*n + 1,),
    );
    if inline {
        spin.inline();
    }
    let spin = spin.id();
    Carousel {
        net: b.build().expect("a carousel"),
        desk,
        spin,
    }
}

/// The nested ids of the workers on the desk, in token order.
fn desk_ids(c: &Carousel) -> Vec<NetId> {
    let tokens: Vec<_> = c.net.tokens(c.desk.id()).map(|(token, _)| token).collect();
    tokens
        .into_iter()
        .map(|token| {
            c.net.nested(c.desk.id(), token).expect("a worker")[0]
                .1
                .id()
        })
        .collect()
}

/// What each work left on the desk, in token order.
fn desk_todo(c: &Carousel) -> Vec<usize> {
    let tokens: Vec<_> = c.net.tokens(c.desk.id()).map(|(token, _)| token).collect();
    tokens
        .into_iter()
        .map(|token| todo(c.net.nested(c.desk.id(), token).expect("a worker")[0].1))
        .collect()
}

/// Where a firing of the net's choice was: `None` for the outer net, else
/// the nested id of the innermost net.
fn fired_in(firing: &Firing) -> Option<NetId> {
    firing.nested_ids().last().copied()
}

/// Where each of `n` firings of the net's choice was, each waited for.
fn deep_order(net: &mut Net, n: usize) -> Vec<Option<NetId>> {
    (0..n)
        .map(|_| {
            fired_in(
                &net.fire_choice_and_wait()
                    .expect("no failure")
                    .expect("something fires"),
            )
        })
        .collect()
}

#[test]
fn an_always_live_outer_net_starves_its_inner_net_under_outer_first() {
    let mut c = carousel(Stepping::OuterFirst, &[2]);
    assert_eq!(deep_order(&mut c.net, 10), [None; 10], "Spin, every time");
    assert_eq!(desk_todo(&c), [2], "the worker never had a turn");
}

#[test]
fn take_turns_gives_the_inner_net_its_turn() {
    let mut c = carousel(Stepping::TakeTurns, &[2]);
    let [worker] = desk_ids(&c)[..] else {
        panic!("one worker")
    };
    assert_eq!(
        deep_order(&mut c.net, 6),
        [None, Some(worker), None, Some(worker), None, None],
        "the outer net, the worker, round again; then the outer net alone"
    );
    assert_eq!(desk_todo(&c), [0]);
    let shelf = c.net.place_named("Shelf").expect("a shelf");
    let (token, _) = c.net.tokens(shelf).next().expect("a shelved worker");
    assert_eq!(
        todo(c.net.nested(shelf, token).expect("a worker")[0].1),
        5,
        "a passive place is not in the round"
    );

    // Set on the net, it takes effect from the next deep step.
    let mut c = carousel(Stepping::OuterFirst, &[1]);
    assert_eq!(deep_order(&mut c.net, 2), [None, None]);
    c.net
        .set_stepping(c.desk.id(), Stepping::TakeTurns)
        .expect("the desk holds nets");
    let [worker] = desk_ids(&c)[..] else {
        panic!("one worker")
    };
    assert_eq!(deep_order(&mut c.net, 2), [Some(worker), None]);
}

/// Only a fire that names no transition takes turns: a step, and a fire that
/// names one, fire the net's own and leave whose turn it is as it was.
#[test]
fn a_step_and_a_named_fire_are_no_turn() {
    for named in [false, true] {
        let mut c = carousel(Stepping::TakeTurns, &[5]);
        let [worker] = desk_ids(&c)[..] else {
            panic!("one worker")
        };
        let spin = c.net.transition_named("Spin").expect("declared");
        let its_own = |net: &mut Net| {
            let fired = match named {
                true => net.fire_with(spin, Launch::WAIT).map(Vec::from_iter),
                false => net.step_with(Launch::WAIT),
            };
            let fired = fired.expect("nothing refused");
            let ids: Vec<TransitionId> = fired.iter().map(Firing::transition).collect();
            assert_eq!(ids, [spin], "named {named}");
        };
        assert_eq!(deep_order(&mut c.net, 1), [None]);
        its_own(&mut c.net);
        assert_eq!(deep_order(&mut c.net, 1), [Some(worker)], "named {named}");
        its_own(&mut c.net);
        assert_eq!(deep_order(&mut c.net, 1), [None], "named {named}");
    }
}

#[test]
fn two_live_inner_nets_alternate_under_take_turns() {
    // No outer transition can fire: `Spin`'s wheel is empty.
    let quiet = |stepping| {
        let mut c = carousel(stepping, &[3, 3]);
        let wheel = c.net.place_named("Wheel").expect("a wheel");
        let (token, _) = c.net.tokens(wheel).next().expect("the wheel's token");
        c.net.remove(wheel, token).expect("removable");
        c
    };
    let mut c = quiet(Stepping::TakeTurns);
    let [a, b] = desk_ids(&c)[..] else {
        panic!("two workers")
    };
    assert_eq!(
        deep_order(&mut c.net, 6),
        [a, b, a, b, a, b].map(Some),
        "each in turn"
    );
    assert!(c.net.fire_choice_and_wait().expect("no failure").is_none());

    let mut c = quiet(Stepping::OuterFirst);
    let [a, b] = desk_ids(&c)[..] else {
        panic!("two workers")
    };
    assert_eq!(
        deep_order(&mut c.net, 6),
        [a, a, a, b, b, b].map(Some),
        "the first until it is quiet"
    );
}

#[test]
fn the_round_starts_at_the_outer_net_when_its_cursor_has_gone() {
    let mut c = carousel(Stepping::TakeTurns, &[3, 3]);
    let [a, b] = desk_ids(&c)[..] else {
        panic!("two workers")
    };
    assert_eq!(deep_order(&mut c.net, 2), [None, Some(a)]);
    // `a` fired last; take its token away, and the round has nowhere to
    // resume but the start.
    let (token, _) = c.net.tokens(c.desk.id()).next().expect("a's token");
    c.net.remove(c.desk.id(), token).expect("removable");
    assert_eq!(deep_order(&mut c.net, 3), [None, Some(b), None]);
}

/// A token holding a net that holds a token holding a net: depth two.
#[derive(Debug)]
struct Crate {
    middle: Net,
}

impl Nested for Crate {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("middle", &self.middle)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("middle", &mut self.middle)]
    }
}

#[test]
fn two_levels_under_one_rule_step_as_the_old_policies_did() {
    let nested = |stepping| {
        // The middle net works through two jobs of its own and holds a
        // worker with two more.
        let mut b = NetBuilder::new();
        let todo = b.place::<u32>("Todo");
        let done = b.place::<u32>("Done");
        let held = b.place_nested::<Net>("Held");
        b.seed(todo, 0..2);
        b.seed(held, [worker(2)]);
        b.stepping(held, stepping);
        b.transition(
            "Work",
            (TakeArc::new(todo).named("todo"),),
            (done.named("done").passing_on("todo"),),
            |n: Lent<u32>| (n.pass_on(),),
        );
        let middle = b.build().expect("the middle net");
        let mut b = NetBuilder::new();
        let yard = b.place_nested::<Crate>("Yard");
        b.seed(yard, [Crate { middle }]);
        b.stepping(yard, stepping);
        let net = b.build().expect("the outer net");
        let (token, _) = net.tokens(yard.id()).next().expect("the crate");
        let ids = {
            let nets = net.nested(yard.id(), token).expect("a crate");
            let middle = nets[0].1;
            let held = middle.place_named("Held").expect("Held");
            let (inner, _) = middle.tokens(held).next().expect("the worker");
            (
                middle.id(),
                middle.nested(held, inner).expect("a worker")[0].1.id(),
            )
        };
        (net, ids)
    };
    // With nothing to fire out here, the middle net and the bottom one
    // alternate as the interleaved policy's cycle had them, but as two
    // rings: the outer net's holds the middle net, the middle net's the
    // bottom one.
    let (mut net, (middle, bottom)) = nested(Stepping::TakeTurns);
    assert_eq!(
        deep_order(&mut net, 4),
        [middle, bottom, middle, bottom].map(Some),
        "two rings of one level each, the outer net's and the middle net's"
    );
    let (mut net, (middle, bottom)) = nested(Stepping::OuterFirst);
    assert_eq!(
        deep_order(&mut net, 4),
        [middle, middle, bottom, bottom].map(Some),
        "the middle net's own selector first, as its own place's rule says"
    );
}

/// An unnamed `fire` returns the outer net's own choice and a firing inside
/// alike at launch, each in its turn, and a wait asked of the outer net lands
/// either.
#[test]
fn the_outer_choice_and_an_inner_one_return_in_flight_each_in_its_turn() {
    let mut c = carousel(Stepping::TakeTurns, &[1]);
    let wheel = c.net.place_named("Wheel").expect("a wheel");

    let spun = c
        .net
        .fire(None)
        .expect("nothing refused")
        .expect("the outer net's turn comes first");
    assert_eq!(spun.transition(), c.spin);
    assert!(spun.path().is_empty(), "the outer net's own");
    assert_eq!(c.net.count(wheel), 0, "launched, its token taken");
    assert!(spun.outcome().is_none(), "in flight until a call lands it");
    assert!(c.net.wait(std::slice::from_ref(&spun)).unwrap()[0].landed());
    assert_eq!(c.net.count(wheel), 1);

    let worked = c
        .net
        .fire(None)
        .expect("nothing refused")
        .expect("then the worker's turn");
    let [worker] = desk_ids(&c)[..] else {
        panic!("one worker")
    };
    assert_eq!(fired_in(&worked), Some(worker));
    assert!(
        worked.outcome().is_none(),
        "in flight until a call lands it"
    );
    assert!(c.net.wait(&[worked]).unwrap()[0].landed());
    assert_eq!(desk_todo(&c), [0]);

    let spun = c.net.fire(None).expect("nothing refused").expect("Spin");
    assert_eq!((spun.transition(), spun.path()), (c.spin, &[][..]));
    assert!(c.net.wait(&[spun]).unwrap()[0].landed());
}

#[test]
fn the_sequential_drivers_follow_the_rule() {
    for (stepping, left) in [(Stepping::OuterFirst, 2), (Stepping::TakeTurns, 0)] {
        let mut c = carousel(stepping, &[2]);
        let limits = Limits {
            stop_after_n_firings: Some(10),
            ..Limits::default()
        };
        let summary = drivers::run(&mut c.net, Mode::Sequential, limits).expect("nothing fails");
        assert_eq!(summary.counts.landed, 10, "{stepping:?}");
        assert_eq!(desk_todo(&c), [left], "{stepping:?}");
    }

    // The fuse blames what the round would have tried next.
    for (stepping, blamed) in [
        (Stepping::OuterFirst, "Spin"),
        (Stepping::TakeTurns, "Work"),
    ] {
        let mut c = carousel(stepping, &[2]);
        let limits = Limits {
            error_after_n_firings: Some(1),
            ..Limits::default()
        };
        match drivers::run(&mut c.net, Mode::Sequential, limits) {
            Err(DriverError::TooManyFirings { name, .. }) => assert_eq!(name, blamed),
            other => panic!("{stepping:?}: the fuse, not {other:?}"),
        }
    }
}

#[test]
fn the_concurrent_drivers_follow_the_rule() {
    // An outer-first worker has its turn while a `Spin` on a thread is in
    // flight, so that one is inline.
    for (stepping, inline, left) in [
        (Stepping::OuterFirst, true, 3),
        (Stepping::TakeTurns, false, 0),
    ] {
        let mut c = carousel_that(stepping, &[3], inline);
        let limits = Limits {
            stop_after_n_firings: Some(40),
            ..Limits::default()
        };
        let summary = drivers::run(&mut c.net, Mode::Concurrent, limits).expect("nothing fails");
        assert!(!summary.quiesced, "{stepping:?}: Spin never stops");
        assert!(c.net.in_flight().is_empty());
        assert_eq!(
            desk_todo(&c),
            [left],
            "{stepping:?}, inline {inline}: the worker has its turns, or none"
        );
    }

    // In a run that never ends, too: the worker finishes while `Spin`
    // keeps launching.
    let mut c = carousel(Stepping::TakeTurns, &[3]);
    let desk = c.desk.id();
    let bell = RunSignal::new();
    let mut rounds = 0;
    let summary = drivers::run_indefinitely(&mut c.net, Mode::Concurrent, None, &bell, |net| {
        rounds += 1;
        let (token, _) = net.tokens(desk).next().expect("the worker");
        let left = todo(net.nested(desk, token).expect("a worker")[0].1);
        if left == 0 || rounds > 500 {
            bell.stop();
        }
    })
    .expect("nothing fails");
    assert!(summary.counts.landed >= 3);
    assert_eq!(desk_todo(&c), [0], "done in {rounds} rounds");
}

#[test]
fn a_failed_firing_moves_the_ring_s_cursor_too() {
    // An inner net whose one transition fails and puts its token back, so
    // that it could fail for ever, beside an outer net that can always fire.
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    let done = inner.place::<u32>("Done");
    inner.seed(todo, [1]);
    inner.transition(
        "Fail",
        (TakeArc::new(todo).named("todo"),),
        (done.named("done"),),
        |_: Lent<u32>| -> Result<(u32,), std::fmt::Error> { Err(std::fmt::Error) },
    );
    let inner = inner.build().expect("a failing worker");
    let mut b = NetBuilder::new();
    let wheel = b.place::<u32>("Wheel");
    let desk = b.place_nested::<Net>("Desk");
    b.seed(wheel, [0]);
    b.seed(desk, [inner]);
    b.transition(
        "Spin",
        (TakeArc::new(wheel).named("wheel"),),
        (wheel.named("wheel"),),
        |n: Lent<u32>| (*n + 1,),
    );
    b.stepping(desk, Stepping::TakeTurns);
    let mut net = b.build().expect("a carousel with a failing worker");

    let outcomes: Vec<&str> = (0..4)
        .map(|_| {
            let firing = net
                .fire(None)
                .expect("a failure is not refused")
                .expect("something fires");
            let outcomes = net.wait(std::slice::from_ref(&firing)).unwrap();
            match (outcomes[0].outcome(), firing.path().is_empty()) {
                (Some(Outcome::Landed { .. }), true) => "outer",
                (Some(Outcome::Failed(failed)), false) if failed.path == firing.path() => {
                    "inner failed"
                }
                other => panic!("{other:?}: {firing:?}"),
            }
        })
        .collect();
    assert_eq!(
        outcomes,
        ["outer", "inner failed", "outer", "inner failed"],
        "the failure was the inner net's turn, and the next is the outer net's"
    );
}

// ----- a net that is held --------------------------------------------------------

/// `Loads`, with a load for each of several firings of `Weigh`, inline, in `b`.
fn weighing(b: &mut NetBuilder) {
    let loads = b.place::<u32>("Loads");
    b.seed(loads, 0..5);
    b.transition(
        "Weigh",
        (TakeArc::new(loads).named("load"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline();
}

/// The jobs of a car or of a subnet, two that are done at once, in `b`.
fn two_jobs(b: &mut NetBuilder) {
    let jobs = b.place::<u32>("Jobs");
    b.seed(jobs, 0..2);
    b.transition(
        "Work",
        (TakeArc::new(jobs).named("job"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline();
}

/// The net that a fire which leaves the choice to `net` fires in, `None` for `net`.
fn fires_in(net: &mut Net) -> Option<NetId> {
    let fired = net
        .fire(None)
        .expect("nothing fails")
        .expect("work is left");
    fired_in(&fired)
}

/// A net that is held is passed over, and the turns go on after it.
#[test]
fn a_net_that_is_held_keeps_its_place_in_the_turns() {
    // A carried net that is being read.
    let gate = Gate::new();
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    b.stepping(yard, Stepping::TakeTurns);
    let cars = [(); 2].map(|()| {
        let mut car = NetBuilder::new();
        two_jobs(&mut car);
        car.build().expect("a car")
    });
    let [car_1, car_2] = [cars[0].id(), cars[1].id()];
    b.seed(yard, cars);
    weighing(&mut b);
    let held = gate.clone();
    let inspect = b
        .transition(
            "Inspect",
            (ReadArc::new(yard).named("car"),),
            (),
            move |_: &Net| held.pass(),
        )
        .id();
    let mut net = b.build().expect("a scrapyard");
    assert_eq!(fires_in(&mut net), None);
    assert_eq!(fires_in(&mut net), Some(car_1));
    let inspecting = net.fire(inspect).expect("nothing refused").expect("named");
    assert_eq!(fires_in(&mut net), Some(car_2), "car 1 is being read");
    gate.open();
    assert!(net.wait(&[inspecting]).expect("its own")[0].landed());

    // A subnet that is held at its port.
    let gate = Gate::new();
    let mut b = NetBuilder::new();
    let parcels = b.place::<u32>("Parcels");
    b.seed(parcels, [1]);
    let [(a, id_a), (_, id_b)] = ["A", "B"].map(|name| {
        let mut inner = NetBuilder::new();
        let door = inner.place::<u32>("Door");
        inner.port(door);
        two_jobs(&mut inner);
        let inner = inner.build().expect("a subnet");
        let id = inner.id();
        let place = b.subnet_place(name, inner);
        b.stepping(place, Stepping::TakeTurns);
        (place, id)
    });
    let door = b.port_of::<u32>(a, "Door");
    weighing(&mut b);
    let held = gate.clone();
    let deliver = b
        .transition(
            "Deliver",
            (TakeArc::new(parcels).named("parcel"),),
            (door.named("parcel").passing_on("parcel"),),
            move |parcel: Lent<u32>| {
                held.pass();
                (parcel.pass_on(),)
            },
        )
        .id();
    let mut net = b.build().expect("a net with two subnets");
    assert_eq!(fires_in(&mut net), None);
    assert_eq!(fires_in(&mut net), Some(id_a));
    let delivering = net.fire(deliver).expect("nothing refused").expect("named");
    assert_eq!(fires_in(&mut net), Some(id_b), "A is held at its port");
    gate.open();
    assert!(net.wait(&[delivering]).expect("its own")[0].landed());
}

#[test]
fn after_a_held_net_the_turns_go_on_with_the_net_after_it() {
    let gate = Gate::new();
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    b.stepping(yard, Stepping::TakeTurns);
    let cars = [(); 3].map(|()| {
        let mut car = NetBuilder::new();
        two_jobs(&mut car);
        car.build().expect("a car")
    });
    let [car_1, car_2, car_3] = [cars[0].id(), cars[1].id(), cars[2].id()];
    b.seed(yard, cars);
    weighing(&mut b);
    let held = gate.clone();
    let second = Filter::function("the_second_car", move |car: &Net| car.id() == car_2);
    let inspect = b
        .transition(
            "Inspect",
            (ReadArc::new(yard).filter(second).named("car"),),
            (),
            move |_: &Net| held.pass(),
        )
        .id();
    let mut net = b.build().expect("a scrapyard");
    assert_eq!(fires_in(&mut net), None);
    assert_eq!(fires_in(&mut net), Some(car_1));
    assert_eq!(fires_in(&mut net), Some(car_2));
    let inspecting = net.fire(inspect).expect("nothing refused").expect("named");
    assert_eq!(fires_in(&mut net), Some(car_3), "car 2 is being read");
    gate.open();
    assert!(net.wait(&[inspecting]).expect("its own")[0].landed());
}
