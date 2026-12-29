//! What can fire, which one does, and what one firing changes.
//!
//! The vocabulary settled here is in every test below: **switched on** is
//! the author's on/off switch, **enabled** is "could fire right now".

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use petritype::{
    Does, Event, FailureKind, FiringId, Guard, InputToken, Lent, Net, NetBuilder, NetError,
    NotEnabledReason, Offered, Outcome, PlaceId, PlaceRef, PlacedToken, ReadArc, ResetArc,
    SelectionFault, Selector, TakeArc, TokenId, TransitionId, Waited,
};

use crate::support;
use support::{UNTIMED, Waiting, timeless};

#[derive(Debug, Clone, PartialEq)]
struct Parcel {
    id: u32,
    weight: f32,
}

#[derive(Debug, Clone, PartialEq)]
struct Config {
    max_weight: f32,
}

/// A transition function's failure, erased into [`petritype::FiringFailed`]
/// by the engine.
#[derive(Debug)]
struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("refused")
    }
}

impl std::error::Error for Refused {}

/// Reads a `u32` place back as plain values, oldest first.
fn values(net: &Net, place: PlaceId) -> Vec<u32> {
    net.tokens(place)
        .map(|(_, value)| *value.downcast_ref::<u32>().expect("place holds u32"))
        .collect()
}

fn ids(net: &Net, place: PlaceId) -> Vec<TokenId> {
    net.tokens(place).map(|(id, _)| id).collect()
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

/// Every token of a place, as the input arc `arc` would take them.
fn taken(net: &Net, arc: usize, place: PlaceId) -> Vec<InputToken> {
    ids(net, place)
        .into_iter()
        .map(|id| take(arc, place, id))
        .collect()
}

/// Every token of a place, as the output arc `arc` placed them.
fn placed_in(net: &Net, arc: usize, place: PlaceId) -> Vec<PlacedToken> {
    ids(net, place)
        .into_iter()
        .map(|id| placed(arc, place, id))
        .collect()
}

/// Fires until nothing is enabled, and says how many firings that took.
fn run(net: &mut Net) -> usize {
    let mut fired = 0;
    while net
        .step_one()
        .expect("no function in this net fails")
        .is_some()
    {
        fired += 1;
    }
    fired
}

/// The example from DESIGN §5, fired once.
#[test]
fn the_weigh_example_fires() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<Parcel>("Inbox");
    let heavy = b.place::<Parcel>("Heavy");
    let light = b.place::<Parcel>("Light");
    let count = b.place::<u32>("Count");
    let config = b.place::<Config>("Config");
    b.seed(
        inbox,
        [
            Parcel { id: 1, weight: 3.0 },
            Parcel {
                id: 2,
                weight: 30.0,
            },
        ],
    );
    b.seed(config, [Config { max_weight: 10.0 }]);

    let weigh = b
        .transition(
            "Weigh",
            (
                ResetArc::new(inbox).at_least(1).named("inbox"),
                ReadArc::new(config).named("config"),
            ),
            (
                heavy.named("heavy").passing_on("inbox").at_least(0),
                light.named("light").passing_on("inbox").at_least(0),
                count.named("count").at_most(1),
            ),
            |parcels: Vec<Lent<Parcel>>, cfg: &Config| {
                let (h, l): (Vec<_>, Vec<_>) =
                    parcels.into_iter().partition(|p| p.weight > cfg.max_weight);
                let n = (h.len() + l.len()) as u32;
                let on =
                    |all: Vec<Lent<Parcel>>| all.into_iter().map(Lent::pass_on).collect::<Vec<_>>();
                (on(h), on(l), Some(n))
            },
        )
        .id();
    let mut net = b.build().expect("the wiring of DESIGN §5");
    net.record_events(true);

    let mut tokens = taken(&net, 0, inbox.id());
    tokens.push(InputToken {
        arc: 1,
        place: config.id(),
        id: ids(&net, config.id())[0],
        does: Does::Read,
    });
    assert_eq!(net.enabled(), [weigh]);
    assert!(net.transition_status(weigh).unwrap().enabled);
    assert_eq!(
        net.step_one().expect("this function cannot fail"),
        Some(weigh)
    );

    assert_eq!(net.count(inbox.id()), 0, "a reset arc emptied it");
    assert_eq!(net.count(config.id()), 1, "a read arc consumed nothing");
    assert_eq!(
        net.tokens(heavy.id())
            .map(|(_, value)| value.downcast_ref::<Parcel>().unwrap().id)
            .collect::<Vec<_>>(),
        [2]
    );
    assert_eq!(values(&net, count.id()), [2]);
    assert_eq!(net.counts().landed, 1);
    assert_eq!(net.state_counter(), 2, "two events, two ticks");

    // Produced in output arc order: the heavy parcel, the light one, the count.
    let produced = [
        placed_in(&net, 0, heavy.id()),
        placed_in(&net, 1, light.id()),
        placed_in(&net, 2, count.id()),
    ]
    .concat();
    let firing = FiringId::new(1);
    assert_eq!(
        timeless(net.drain_events()),
        [
            Event::Launched {
                firing,
                transition: weigh,
                launched_at: UNTIMED,
                tokens: Some(tokens),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
                amounts: vec![],
            },
            Event::Landed {
                firing,
                transition: weigh,
                produced,
                note: None,
                amounts: vec![],
            },
        ]
    );
}

#[test]
fn tokens_are_taken_oldest_first_and_passed_on_under_their_ids() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2, 3]);
    b.transition(
        "Copy",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out").passing_on("inbox"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    let mut net = b.build().unwrap();

    let seeded = ids(&net, inbox.id());
    assert_eq!(run(&mut net), 3);
    assert_eq!(values(&net, out.id()), [1, 2, 3], "FIFO in, FIFO out");

    assert_eq!(
        ids(&net, out.id()),
        seeded,
        "a token passed on keeps its id in its net"
    );
}

#[test]
fn a_reset_arc_with_a_least_of_one_empties_its_place() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let total = b.place::<u32>("Total");
    b.seed(inbox, [1, 2, 3]);
    let sum = b
        .transition(
            "Sum",
            (ResetArc::new(inbox).at_least(1).named("inbox"),),
            (total.named("total"),),
            |batch: Vec<Lent<u32>>| (batch.iter().map(|n| **n).sum::<u32>(),),
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);

    let consumed = taken(&net, 0, inbox.id());
    assert_eq!(net.step_one().unwrap(), Some(sum));
    assert_eq!(net.count(inbox.id()), 0);
    assert_eq!(values(&net, total.id()), [6], "every token, oldest first");
    assert!(net.enabled().is_empty(), "an empty place is not enabled");

    match net.drain_events().next() {
        Some(Event::Launched {
            tokens: Some(got), ..
        }) => assert_eq!(got, consumed),
        other => panic!("expected a Launched event, got {other:?}"),
    }
}

#[test]
fn a_read_arc_reads_without_consuming() {
    // What the transition function saw, and where it lay.
    let seen = Arc::new(Mutex::new(Vec::<(Config, usize)>::new()));
    let log = Arc::clone(&seen);

    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let config = b.place::<Config>("Config");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    b.seed(config, [Config { max_weight: 10.0 }]);
    b.transition(
        "Scale",
        (
            TakeArc::new(inbox).named("inbox"),
            ReadArc::new(config).named("config"),
        ),
        (out.named("out"),),
        move |n: Lent<u32>, cfg: &Config| {
            let at = std::ptr::from_ref(cfg) as usize;
            log.lock().expect("not poisoned").push((cfg.clone(), at));
            (*n * cfg.max_weight as u32,)
        },
    );
    let mut net = b.build().unwrap();

    let before = ids(&net, config.id());
    assert!(net.step_one().unwrap().is_some());

    assert_eq!(
        ids(&net, config.id()),
        before,
        "the same token is still there"
    );
    assert_eq!(
        net.tokens(config.id())
            .map(|(_, value)| value.downcast_ref::<Config>().unwrap().clone())
            .collect::<Vec<_>>(),
        [Config { max_weight: 10.0 }],
    );
    let lies = std::ptr::from_ref(net.token::<Config>(config.id(), before[0]).unwrap()) as usize;
    assert_eq!(
        *seen.lock().unwrap(),
        [(Config { max_weight: 10.0 }, lies)],
        "the function saw the token where it lies"
    );
    assert_eq!(values(&net, out.id()), [10]);
}

#[test]
fn an_empty_option_for_an_output_arc_produces_nothing() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2]);
    b.transition(
        "Only even",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out").at_most(1),),
        |n: Lent<u32>| (Some(*n).filter(|n| n % 2 == 0),),
    );
    let mut net = b.build().unwrap();
    net.record_events(true);

    assert!(net.step_one().unwrap().is_some());
    assert_eq!(net.count(out.id()), 0, "the odd one produced no token");
    match net.drain_events().nth(1) {
        Some(Event::Landed { produced, .. }) => assert!(produced.is_empty()),
        other => panic!("expected a Landed event, got {other:?}"),
    }

    assert!(net.step_one().unwrap().is_some());
    assert_eq!(values(&net, out.id()), [2]);
}

#[test]
fn a_vec_for_an_output_arc_produces_one_token_each() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [3]);
    b.transition(
        "Fan out",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out").at_most_any(),),
        |n: Lent<u32>| ((1..=*n).collect::<Vec<u32>>(),),
    );
    let mut net = b.build().unwrap();
    net.record_events(true);

    assert!(net.step_one().unwrap().is_some());
    assert_eq!(values(&net, out.id()), [1, 2, 3]);

    let produced = placed_in(&net, 0, out.id());
    match net.drain_events().nth(1) {
        Some(Event::Landed { produced: got, .. }) => {
            assert_eq!(got, produced, "one token per element, in the Vec's order");
        }
        other => panic!("expected a Landed event, got {other:?}"),
    }
}

#[test]
fn a_transition_with_no_outputs_produces_nothing() {
    let counted = Arc::new(AtomicU32::new(0));
    let tally = Arc::clone(&counted);

    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.seed(inbox, [1, 2]);
    b.transition(
        "Sink",
        (TakeArc::new(inbox).named("inbox"),),
        (),
        move |n: Lent<u32>| {
            tally.fetch_add(*n, Ordering::Relaxed);
        },
    );
    let mut net = b.build().unwrap();
    net.record_events(true);

    assert_eq!(run(&mut net), 2);
    assert_eq!(counted.load(Ordering::Relaxed), 3);
    let events: Vec<Event> = net.drain_events().collect();
    assert_eq!(events.len(), 4, "two firings, two events each");
    assert!(events.iter().all(|event| match event {
        Event::Launched { .. } => true,
        Event::Landed { produced, .. } => produced.is_empty(),
        _ => false,
    }));
}

#[test]
fn a_transition_with_no_inputs_is_always_enabled() {
    let mut b = NetBuilder::new();
    let out = b.place::<u32>("Out");
    let spawn = b
        .transition("Spawn", (), (out.named("out"),), || (1_u32,))
        .id();
    let mut net = b.build().unwrap();

    assert_eq!(net.enabled(), [spawn], "nothing has to be there for it");
    assert_eq!(net.step_one().unwrap(), Some(spawn));
    assert_eq!(values(&net, out.id()), [1]);
    assert_eq!(
        net.enabled(),
        [spawn],
        "a source transition never runs dry; only one step is taken here"
    );
}

#[test]
fn a_guard_that_says_no_leaves_a_transition_not_enabled() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let never = b
        .transition(
            "Never",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .guard(Guard::function("never", ("inbox",), |_: &u32| false))
        .id();
    let mut net = b.build().unwrap();

    assert!(!net.transition_status(never).unwrap().enabled);
    assert!(
        net.is_switched_on(never),
        "the switch is on; the guard says no"
    );
    assert!(net.enabled().is_empty());
    assert_eq!(net.step_one().unwrap(), None);
    assert_eq!(net.count(inbox.id()), 1, "nothing was consumed");
}

/// A guard is handed every token an arc of all would take, so it is asked
/// again as the marking changes.
#[test]
fn a_guard_sees_every_token_an_arc_of_all_would_take() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let total = b.place::<u32>("Total");
    b.port(inbox);
    b.seed(inbox, [1]);
    let pairs_up = b
        .transition(
            "Pair up",
            (ResetArc::new(inbox).at_least(1).named("inbox"),),
            (total.named("total"),),
            |batch: Vec<Lent<u32>>| (batch.iter().map(|n| **n).sum::<u32>(),),
        )
        .guard(Guard::function("a_pair", ("inbox",), |batch: &[&u32]| {
            batch.len() >= 2
        }))
        .id();
    let mut net = b.build().unwrap();

    assert!(
        !net.transition_status(pairs_up).unwrap().enabled,
        "one token is not two"
    );
    assert_eq!(net.step_one().unwrap(), None);

    net.put(inbox, 2);
    assert!(net.transition_status(pairs_up).unwrap().enabled);
    assert_eq!(net.step_one().unwrap(), Some(pairs_up));
    assert_eq!(values(&net, total.id()), [3]);
}

#[test]
fn the_default_selector_prefers_the_higher_priority() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    // Declared first and scoring 0.0, because it sets no priority at all.
    let plain = b
        .transition(
            "Plain",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let urgent = b
        .transition(
            "Urgent",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| (*n * 10,),
        )
        .priority(1.0)
        .id();
    let mut net = b.build().unwrap();

    assert_eq!(net.enabled(), [plain, urgent], "declaration order");
    assert_eq!(
        net.step_one().unwrap(),
        Some(urgent),
        "priority beats order"
    );
    assert_eq!(values(&net, out.id()), [10]);
}

#[test]
fn a_tie_in_priority_goes_to_the_transition_declared_first() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let first = b
        .transition(
            "First",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .priority(2.0)
        .id();
    let second = b
        .transition(
            "Second",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| (*n * 10,),
        )
        .priority(2.0)
        .id();
    let mut net = b.build().unwrap();

    assert_eq!(net.enabled(), [first, second]);
    assert_eq!(net.step_one().unwrap(), Some(first));
    assert_eq!(values(&net, out.id()), [1]);
}

#[test]
fn a_custom_selector_chooses_and_sees_the_firable_list() {
    let offered = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&offered);

    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let first = b
        .transition(
            "First",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .priority(5.0)
        .id();
    let second = b
        .transition(
            "Second",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| (*n * 10,),
        )
        .priority(5.0)
        .id();
    // Enabled too, but of lower priority: held back, so never offered.
    let low = b
        .transition(
            "Low",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| (*n * 100,),
        )
        .id();
    // The last one offered, whatever the order of declaration says.
    b.selector(Selector::function(
        "last",
        (),
        move |offered: &[Offered]| {
            log.lock().expect("not poisoned").push(
                offered
                    .iter()
                    .map(|o| (o.transition, o.name.to_owned()))
                    .collect::<Vec<_>>(),
            );
            offered.last().map(|o| o.transition)
        },
    ));
    let mut net = b.build().unwrap();

    assert_eq!(net.enabled(), [first, second, low]);
    assert_eq!(net.step_one().unwrap(), Some(second));
    assert_eq!(values(&net, out.id()), [10]);
    assert_eq!(
        *offered.lock().unwrap(),
        [vec![
            (first, "First".to_owned()),
            (second, "Second".to_owned())
        ]],
        "the firable transitions, in declaration order, by id and name"
    );
}

#[test]
fn a_selector_that_declines_is_an_error_and_nothing_fires() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let copy = b
        .transition(
            "Copy",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    b.selector(Selector::function("none", (), |_offered: &[Offered]| None));
    let mut net = b.build().unwrap();

    assert_eq!(net.enabled(), [copy], "enabled, but not chosen");
    let Err(NetError::SelectionFailed(failed)) = net.step_one() else {
        panic!("a selector that answers None declines, which is an error");
    };
    assert_eq!(
        failed.why,
        SelectionFault::Declined {
            offered: vec![(copy, "Copy".to_owned())],
        }
    );
    assert_eq!(net.counts().landed, 0);
    assert_eq!(net.count(inbox.id()), 1);
}

#[test]
fn switching_off_a_transition_stops_it_firing() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let copy = b
        .transition(
            "Copy",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);

    net.switch_off(copy).expect("a transition of this net");
    assert!(!net.is_switched_on(copy));
    assert!(!net.transition_status(copy).unwrap().enabled);
    assert!(net.enabled().is_empty());
    assert_eq!(net.step_one().unwrap(), None);
    assert_eq!(net.state_counter(), 1);
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [Event::Switched {
            transition: copy,
            switched_on: false,
        }]
    );
}

#[test]
fn switching_off_twice_reports_one_change() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    let copy = b
        .transition(
            "Copy",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);

    net.switch_off(copy).unwrap();
    net.switch_off(copy).unwrap();
    assert_eq!(net.drain_events().count(), 1, "the switch moved once");
    assert_eq!(net.state_counter(), 1);
}

#[test]
fn switching_on_a_transition_again_lets_it_fire() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let copy = b
        .transition(
            "Copy",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let mut net = b.build().unwrap();

    net.switch_off(copy).unwrap();
    assert_eq!(net.step_one().unwrap(), None);
    net.switch_on(copy).unwrap();
    assert!(net.is_switched_on(copy));
    assert_eq!(net.step_one().unwrap(), Some(copy));
    assert_eq!(values(&net, out.id()), [1]);
}

/// `Copy`, from `Inbox` holding 1 to `Out`, and `Other`, which needs no
/// input and puts 99 into `Out`, of the same priority, in a net whose
/// selector chooses `Other`.
fn copy_beside_the_selector_s_choice() -> (Net, PlaceRef<u32>, TransitionId, TransitionId) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let copy = b
        .transition(
            "Copy",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let other = b
        .transition("Other", (), (out.named("out"),), || (99_u32,))
        .id();
    b.selector(Selector::function("other", (), |offered: &[Offered]| {
        offered
            .iter()
            .find(|o| o.name == "Other")
            .map(|o| o.transition)
    }));
    (b.build().unwrap(), out, copy, other)
}

#[test]
fn firing_a_named_transition_by_hand_works() {
    // Unnamed, the net fires its selector's choice.
    let (mut net, _, _, other) = copy_beside_the_selector_s_choice();
    let chosen = net.fire(None).unwrap().expect("both are firable");
    assert_eq!(chosen.transition(), other);

    // Named, the one named fires.
    let (mut net, out, copy, _) = copy_beside_the_selector_s_choice();
    let fired = net.fire(copy).expect("enabled").expect("named");
    assert_eq!(fired.transition(), copy);
    assert!(net.wait(&[fired]).unwrap()[0].landed());
    assert_eq!(values(&net, out.id()), [1], "the one that was named fired");
    assert_eq!(net.counts().landed, 1);

    // Of higher priority, `Other` holds `Copy` back, and firing `Copy` by
    // name is refused.
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let copy = b
        .transition(
            "Copy",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let other = b
        .transition("Other", (), (out.named("out"),), || (99_u32,))
        .priority(10.0)
        .id();
    let mut net = b.build().unwrap();

    let Err(NetError::Outranked(outranked)) = net.fire(copy) else {
        panic!("Copy is enabled and outranked");
    };
    assert_eq!(
        (
            outranked.transition,
            outranked.outranked_by.transition,
            outranked.outranked_by.firing.is_some()
        ),
        (copy, other, false)
    );
    assert_eq!(net.count(inbox.id()), 1, "nothing fired");
    assert_eq!(net.counts().landed, 0);
}

#[test]
fn firing_a_transition_that_cannot_fire_is_an_error() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.port(inbox);
    let copy = b
        .transition(
            "Copy",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let mut net = b.build().unwrap();

    // Empty input place.
    assert!(matches!(
        net.fire(copy),
        Err(NetError::NotEnabled { transition, reason, .. })
            if transition == copy && *reason == NotEnabledReason::NoBinding
    ));

    // Switched off, with a token waiting.
    net.put(inbox, 1);
    net.switch_off(copy).unwrap();
    assert!(matches!(
        net.fire(copy),
        Err(NetError::NotEnabled { transition, reason, .. })
            if transition == copy && *reason == NotEnabledReason::SwitchedOff { firing: None }
    ));
    assert_eq!(net.count(inbox.id()), 1, "nothing was consumed");
}

#[test]
fn an_unknown_transition_is_rejected() {
    let mut other = NetBuilder::new();
    let p = other.place::<u32>("P");
    other.transition("First", (), (p.named("p"),), || (1_u32,));
    let stranger = other
        .transition("Second", (), (p.named("p"),), || (2_u32,))
        .id();

    let mut b = NetBuilder::new();
    let out = b.place::<u32>("Out");
    b.transition("Only one", (), (out.named("out"),), || (1_u32,));
    let mut net = b.build().unwrap();
    net.record_events(true);

    assert_eq!(net.transition_status(stranger), None);
    assert!(!net.is_switched_on(stranger));
    assert!(matches!(
        net.fire(stranger),
        Err(NetError::UnknownTransition { transition }) if transition == stranger
    ));
    assert!(matches!(
        net.switch_off(stranger),
        Err(NetError::UnknownTransition { .. })
    ));
    assert_eq!(net.drain_events().count(), 0);
}

#[test]
fn a_transition_function_that_returns_err_has_its_inputs_back_and_leaves_the_net_usable() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2]);
    b.port(inbox);
    let fussy = b
        .transition(
            "Fussy",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| -> Result<(u32,), Refused> {
                if *n == 1 { Err(Refused) } else { Ok((*n,)) }
            },
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let refused = ids(&net, inbox.id())[0];

    let firing = net.fire(None).unwrap().expect("Fussy is enabled");
    let outcome = net.wait(&[firing]).unwrap().remove(0);
    let failure = outcome.failure().expect("the first token is refused");
    assert_eq!(failure.transition, fussy);
    assert_eq!(failure.error.to_string(), "refused");
    assert!(failure.to_string().ends_with("failed: refused"));

    assert_eq!(
        ids(&net, inbox.id())[0],
        refused,
        "the token is back in front, with its id"
    );
    assert_eq!(net.count(inbox.id()), 2);
    assert_eq!(net.count(out.id()), 0, "nothing was landed");
    assert_eq!(net.counts().landed, 0, "a failure is not a firing");
    assert_eq!(net.state_counter(), 2);
    let firing = FiringId::new(1);
    assert_eq!(
        timeless(net.drain_events()),
        [
            Event::Launched {
                firing,
                transition: fussy,
                launched_at: UNTIMED,
                tokens: Some(vec![take(0, inbox.id(), refused)]),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
                amounts: vec![],
            },
            Event::Failed {
                firing,
                transition: fussy,
                kind: FailureKind::TransitionFunction,
                error: "refused".to_owned(),
                put_back: vec![placed(0, inbox.id(), refused)],
                abandoned: false,
                amounts: vec![],
            },
        ]
    );

    // The net is consistent: the transition is not in flight, and with the
    // refused token taken away the next one fires normally.
    net.remove(inbox.id(), refused).unwrap();
    net.drain_events().for_each(drop);
    assert_eq!(net.step_one().unwrap(), Some(fussy));
    assert_eq!(values(&net, out.id()), [2]);
    assert_eq!(net.counts().landed, 1);
}

/// A transition function that fails is no error of `fire`, which launched
/// it: the failure is the firing's outcome, which `wait` hands back, and
/// `into_result` gives it as an error.
#[test]
fn a_failing_transition_function_is_its_firing_s_outcome() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let fussy = b
        .transition(
            "Fussy",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |_n: Lent<u32>| -> Result<(u32,), Refused> { Err(Refused) },
        )
        .id();
    let mut net = b.build().unwrap();

    let firing = net.fire(fussy).expect("launched").expect("named");
    let outcomes = net
        .wait(std::slice::from_ref(&firing))
        .expect("its own net");
    assert!(
        matches!(firing.outcome(), Some(Outcome::Failed(failure)) if failure.transition == fussy),
        "the firing keeps its outcome: {firing:?}"
    );
    match outcomes
        .into_iter()
        .next()
        .and_then(Waited::into_outcome)
        .map(Outcome::into_result)
    {
        Some(Err(failure)) => {
            assert_eq!(failure.transition, fussy);
            assert_eq!(failure.error.to_string(), "refused");
        }
        other => panic!("expected the firing's failure, got {other:?}"),
    }
    assert_eq!(net.counts().landed, 0);
    assert!(
        net.transition_status(fussy).unwrap().enabled,
        "its input is back"
    );
}

/// A transition function keeps no state between firings, so a count of them
/// is a token the function takes and hands on.
#[test]
fn a_count_of_firings_is_a_token() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    let count = b.place::<u32>("Count");
    b.seed(inbox, [10, 20, 30]);
    b.seed(count, [0]);
    b.transition(
        "Number them",
        (
            TakeArc::new(inbox).named("inbox"),
            TakeArc::new(count).named("count"),
        ),
        (out.named("out"), count.named("count")),
        |_n: Lent<u32>, firings: Lent<u32>| (*firings + 1, *firings + 1),
    );
    let mut net = b.build().unwrap();

    assert_eq!(run(&mut net), 3);
    assert_eq!(
        values(&net, out.id()),
        [1, 2, 3],
        "the count survives between firings"
    );
    assert_eq!(values(&net, count.id()), [3], "in its token");
}

#[test]
fn a_quiescent_net_fires_nothing() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.transition(
        "Copy",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out").passing_on("inbox"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    let mut net = b.build().unwrap();
    net.record_events(true);

    assert!(net.enabled().is_empty());
    assert_eq!(net.step_one().unwrap(), None);
    assert_eq!(net.counts().landed, 0);
    assert_eq!(net.state_counter(), 0);
    assert_eq!(net.drain_events().count(), 0);
}

/// Two takes on one place take a token each, and so do a take and a read:
/// the read token stays. `tests/arcs_sharing_a_place.rs` holds the rest.
#[test]
fn two_takes_share_a_place_and_so_do_a_take_and_a_read() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.port(inbox);
    let twice = b
        .transition(
            "Twice",
            (
                TakeArc::new(inbox).named("inbox"),
                TakeArc::new(inbox).named("inbox_2"),
            ),
            (out.named("out"),),
            |a: Lent<u32>, c: Lent<u32>| (*a * 10 + *c,),
        )
        .id();
    let mut net = b.build().expect("two takes share a place");
    net.put(inbox, 1);
    assert!(
        !net.transition_status(twice).unwrap().enabled,
        "one token for two arcs"
    );
    net.put(inbox, 2);
    net.fire_and_wait(twice).unwrap();
    assert_eq!(net.count(inbox.id()), 0);
    let (_, value) = net.tokens(out.id()).next().unwrap();
    assert_eq!(value.downcast_ref::<u32>(), Some(&12), "front first");

    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.port(inbox);
    b.transition(
        "Take and read",
        (
            TakeArc::new(inbox).named("inbox"),
            ReadArc::new(inbox).named("inbox_2"),
        ),
        (out.named("out"),),
        |a: Lent<u32>, seen: &u32| (*a + *seen,),
    );
    let mut net = b.build().expect("a take and a read share a place");
    net.put(inbox, 1);
    assert!(
        !net.transition_status(net.transition_named("Take and read").unwrap())
            .unwrap()
            .enabled
    );
    net.put(inbox, 2);
    net.fire_and_wait(net.transition_named("Take and read").unwrap())
        .unwrap();
    let left: Vec<u32> = net
        .tokens(inbox.id())
        .map(|(_, value)| *value.downcast_ref::<u32>().unwrap())
        .collect();
    assert_eq!(left, [2], "the read token stays");
    let (_, value) = net.tokens(out.id()).next().unwrap();
    assert_eq!(value.downcast_ref::<u32>(), Some(&3));
}

/// DESIGN §4.4, §6.6: a transition function keeps no state between
/// firings, so a net that does a function's work is a token it takes and
/// passes on. A carried net fires on its own turn, never in a function's:
/// `Feed` puts work in at one port, the net does it on its turns, and
/// `Collect`, enabled once there is something at the other port, takes it
/// out.
#[test]
fn a_net_carried_by_a_token_does_a_transition_function_s_work_on_its_own_turns() {
    // The inner net triples whatever is put into its input place. The
    // functions that feed and empty it are outside it, at its ports.
    let mut inner_b = NetBuilder::new();
    let inner_in = inner_b.place::<u32>("Inner in");
    let inner_out = inner_b.place::<u32>("Inner out");
    inner_b.port(inner_in);
    inner_b.port(inner_out);
    inner_b.transition(
        "Triple",
        (TakeArc::new(inner_in).named("inner_in"),),
        (inner_out.named("inner_out"),),
        |n: Lent<u32>| (*n * 3,),
    );
    let inner = inner_b.build().expect("the inner net");

    let mut b = NetBuilder::new();
    let outer_in = b.place::<u32>("Outer in");
    let outer_out = b.place::<u32>("Outer out");
    let tool = b.place_nested::<Net>("Tool");
    b.seed(outer_in, [1, 2]);
    b.seed(tool, [inner]);
    let feed = b
        .transition(
            "Feed",
            (
                TakeArc::new(outer_in).named("outer_in"),
                TakeArc::new(tool).reaching(["Inner in"]).named("tool"),
            ),
            (tool.named("tool").passing_on("tool"),),
            move |n: Lent<u32>, inner: Lent<Net>| {
                inner.net().put(inner_in, *n)?;
                Ok::<_, NetError>((inner.pass_on(),))
            },
        )
        .id();
    let ready = move |net: &Net| net.count(inner_out.id()) > 0;
    let collect = b
        .transition(
            "Collect",
            (TakeArc::new(tool)
                .filter(petritype::Filter::function("ready", ready))
                .reaching([petritype::Reach::new("Inner out").removes_at_most_any()])
                .named("tool"),),
            (
                outer_out.named("outer_out").at_most_any(),
                tool.named("tool").passing_on("tool"),
            ),
            move |inner: Lent<Net>| {
                let mut results = Vec::new();
                let tripled: Vec<TokenId> =
                    inner.tokens(inner_out.id()).map(|(id, _)| id).collect();
                for token in tripled {
                    results.push(*inner.net().remove(inner_out, token)?);
                }
                Ok::<_, NetError>((results, inner.pass_on()))
            },
        )
        .id();
    let mut net = b.build().expect("the outer net");
    net.record_events(true);

    while net.fire_choice_and_wait().expect("nothing fails").is_some() {}
    let mut out = values(&net, outer_out.id());
    out.sort_unstable();
    assert_eq!(out, [3, 6]);
    let events: Vec<Event> = net.drain_events().collect();
    let fired = |transition| {
        events
            .iter()
            .filter(
                |event| matches!(event, Event::Landed { transition: t, .. } if *t == transition),
            )
            .count()
    };
    assert_eq!(fired(feed), 2, "fed twice");
    assert!(fired(collect) >= 1, "collected");
    let inner_fired = events
        .iter()
        .filter(|event| matches!(event, Event::Nested { event, .. } if matches!(**event, Event::Landed { .. })))
        .count();
    assert_eq!(
        inner_fired, 2,
        "the inner net tripled twice on its own turns"
    );
}
