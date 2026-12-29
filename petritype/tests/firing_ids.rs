//! Every firing has an id, counted per net, and logs both of its moments:
//! `Launched` when its tokens are taken, then `Landed` or `Failed`, each
//! with that id, however the firing was made.

use petritype::control::{Control, Pressed, Value};
use petritype::{
    Does, Event, FailureKind, FiringId, InputToken, Lent, Net, NetBuilder, PassOn, PlaceId,
    PlaceRef, PlacedToken, Placement, PlacementFunction, ReadArc, ResetArc, TakeArc, TokenId,
    TransitionId,
};

use crate::support;
use support::{UNTIMED, Waiting, timeless};

/// A transition function's own failure.
#[derive(Debug)]
struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("refused")
    }
}

impl std::error::Error for Refused {}

/// `Inbox` holding `seeds`, and `Copy`, which passes each one on to `Out`.
fn copier(seeds: &[u32]) -> (Net, PlaceRef<u32>, PlaceRef<u32>, TransitionId) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    // So that a save can hold them.
    #[cfg(feature = "serde")]
    {
        b.serializable(inbox);
        b.serializable(out);
    }
    b.seed(inbox, seeds.iter().copied());
    let copy = b
        .transition(
            "Copy",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    (b.build().expect("builds"), inbox, out, copy)
}

fn ids(net: &Net, place: PlaceId) -> Vec<TokenId> {
    net.tokens(place).map(|(id, _)| id).collect()
}

fn id(n: u64) -> FiringId {
    FiringId::new(n)
}

fn take(arc: usize, place: PlaceId, id: TokenId) -> InputToken {
    InputToken {
        arc,
        place,
        id,
        does: Does::Take,
    }
}

fn read(arc: usize, place: PlaceId, id: TokenId) -> InputToken {
    InputToken {
        arc,
        place,
        id,
        does: Does::Read,
    }
}

fn placed(arc: usize, place: PlaceId, id: TokenId) -> PlacedToken {
    PlacedToken { arc, place, id }
}

/// The firing ids of the firing events among `events`, in order, with
/// what each event is.
fn firings(events: &[Event]) -> Vec<(&'static str, FiringId)> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Launched { firing, .. } => Some(("launched", *firing)),
            Event::Landed { firing, .. } => Some(("landed", *firing)),
            Event::Failed { firing, .. } => Some(("failed", *firing)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_net_counts_its_firings_from_one_and_gives_the_id_when_the_tokens_are_taken() {
    let (mut net, inbox, out, copy) = copier(&[1, 2, 3]);
    net.record_events(true);
    let seeded = ids(&net, inbox.id());
    assert_eq!(net.next_firing_id(), id(1));

    net.step_one().expect("fires").expect("enabled");
    let firing = net.fire(copy).expect("enabled").expect("named");
    assert_eq!(firing.id(), id(2));
    assert_eq!(
        net.next_firing_id(),
        id(3),
        "given at launch, before landing"
    );
    let launched: Vec<Event> = timeless(net.drain_events());
    assert_eq!(launched.len(), 3, "{launched:?}");
    assert_eq!(
        launched[2],
        Event::Launched {
            firing: id(2),
            transition: copy,
            launched_at: UNTIMED,
            tokens: Some(vec![take(0, inbox.id(), seeded[1])]),
            launch_value: petritype::control::Value::None,
            due_at: None,
            deadline_at: None,
            room_reserved: Vec::new(),
            left_behind: Vec::new(),
            times: None,
            amounts: vec![],
        },
        "the launch is logged before the firing lands"
    );
    assert!(
        firing.outcome().is_none(),
        "not landed until a call lands it"
    );
    let outcomes = net
        .wait(std::slice::from_ref(&firing))
        .expect("its own net");
    assert!(outcomes[0].landed());
    assert_eq!(firing.id(), id(2), "it keeps its id once it has landed");
    net.fire_and_wait(copy).expect("fires");

    let events: Vec<Event> = launched.into_iter().chain(net.drain_events()).collect();
    assert_eq!(
        firings(&events),
        [
            ("launched", id(1)),
            ("landed", id(1)),
            ("launched", id(2)),
            ("landed", id(2)),
            ("launched", id(3)),
            ("landed", id(3)),
        ]
    );
    assert_eq!(
        events[1],
        Event::Landed {
            firing: id(1),
            transition: copy,
            produced: vec![placed(0, out.id(), seeded[0])],
            note: None,
            amounts: vec![],
        },
        "a token passed on keeps its id"
    );
}

#[test]
fn step_fire_and_a_press_each_log_both_moments() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2, 3]);
    let double = b
        .transition(
            "Double",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| (*n * 2,),
        )
        .id();
    b.control(Control::fire("go", "Go", double));
    let mut net = b.build().expect("builds");
    net.record_events(true);
    let seeded = ids(&net, inbox.id());

    let stepped = net.step().expect("steps");
    assert_eq!(stepped.len(), 1, "one firing of Double at a time");
    net.wait(&stepped).expect("lands");
    let fired = net.fire(double).expect("fires").expect("named");
    net.wait(&[fired]).expect("lands");
    let Ok(Pressed::Fired(pressed)) = net.press("go", Value::None) else {
        panic!("the press fires Double");
    };
    net.wait(&[pressed]).expect("lands");
    let made = ids(&net, out.id());

    let events: Vec<Event> = timeless(net.drain_events());
    let expected: Vec<Event> = (0..3)
        .flat_map(|n| {
            let firing = id(n as u64 + 1);
            [
                Event::Launched {
                    firing,
                    transition: double,
                    launched_at: UNTIMED,
                    tokens: Some(vec![take(0, inbox.id(), seeded[n])]),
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
                    transition: double,
                    produced: vec![placed(0, out.id(), made[n])],
                    note: None,
                    amounts: vec![],
                },
            ]
        })
        .collect();
    assert_eq!(events, expected);
}

#[test]
fn a_failed_function_logs_launched_then_failed_of_kind_transition_function_with_its_tokens_back() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let rules = b.place::<u32>("Rules");
    let out = b.place::<u32>("Out");
    b.port(inbox);
    b.seed(inbox, [1, 2]);
    b.seed(rules, [10]);
    let check = b
        .transition(
            "Check",
            (
                TakeArc::new(inbox).named("item"),
                ReadArc::new(rules).named("rules"),
            ),
            (out.named("out"),),
            |n: Lent<u32>, _: &u32| -> Result<(u32,), Refused> {
                if *n == 1 { Err(Refused) } else { panic!("no") }
            },
        )
        .id();
    let mut net = b.build().expect("builds");
    net.record_events(true);
    let items = ids(&net, inbox.id());
    let rule = ids(&net, rules.id())[0];

    net.step_one().expect_err("the function returns Err");
    assert_eq!(ids(&net, inbox.id()), items, "put back where it was");
    // The token put back stands first again: out of the way, so that the
    // next firing takes the one the transition function panics on.
    net.remove(inbox.id(), items[0]).expect("removes");
    net.fire_and_wait(check).expect_err("the function panics");

    let events: Vec<Event> = timeless(net.drain_events());
    assert_eq!(events.len(), 5, "{events:?}");
    assert_eq!(
        events[0],
        Event::Launched {
            firing: id(1),
            transition: check,
            launched_at: UNTIMED,
            tokens: Some(vec![
                take(0, inbox.id(), items[0]),
                read(1, rules.id(), rule)
            ]),
            launch_value: petritype::control::Value::None,
            due_at: None,
            deadline_at: None,
            room_reserved: Vec::new(),
            left_behind: Vec::new(),
            times: None,
            amounts: vec![],
        }
    );
    assert_eq!(
        events[1],
        Event::Failed {
            firing: id(1),
            transition: check,
            kind: FailureKind::TransitionFunction,
            error: "refused".into(),
            put_back: vec![placed(0, inbox.id(), items[0])],
            abandoned: false,
            amounts: vec![],
        },
        "the token read never left its place, so is not put back"
    );
    assert!(
        matches!(&events[4], Event::Failed { firing, kind: FailureKind::TransitionFunction, error, .. }
            if *firing == id(2) && error.starts_with("panicked")),
        "a panic is the function's failure too, and the id goes on: {:?}",
        events[4]
    );
}

#[test]
fn a_result_that_cannot_be_placed_fails_as_result() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    let elsewhere = b.place::<u32>("Elsewhere").named("elsewhere").arc_ref();
    b.seed(inbox, [1]);
    let make = b
        .transition(
            "Make",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            (|n: Lent<u32>| n.pass_on()).placement_function("astray", move |n: PassOn<u32>| {
                Placement::new().along(&elsewhere, n)
            }),
        )
        .id();
    let mut net = b.build().expect("builds");
    net.record_events(true);
    let item = ids(&net, inbox.id())[0];

    net.step_one()
        .expect_err("no output arc of Make goes to Elsewhere");

    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        matches!(&events[..], [Event::Launched { .. }, Event::Failed { firing, transition, kind: FailureKind::Unplaced, put_back, .. }]
            if *firing == id(1) && *transition == make && *put_back == [placed(0, inbox.id(), item)]),
        "{events:?}"
    );
}

#[test]
fn launched_lists_every_token_taken_or_read_in_arc_order() {
    let mut b = NetBuilder::new();
    let pairs = b.place::<u32>("Pairs");
    let rules = b.place::<u32>("Rules");
    let empty = b.place::<u32>("Empty");
    let alarms = b.place::<u32>("Alarms");
    let out = b.place::<u32>("Out");
    b.seed(pairs, [1, 2, 3]);
    b.seed(rules, [10]);
    let join = b
        .transition(
            "Join",
            (
                ReadArc::new(rules).named("rules"),
                TakeArc::new(pairs).list_of(2).named("pair"),
                ResetArc::new(empty).named("leftovers"),
            ),
            (out.named("out"),),
            |_: &u32, pair: Vec<Lent<u32>>, _: Vec<Lent<u32>>| (*pair[0] + *pair[1],),
        )
        .inhibitor(petritype::InhibitorArc::new(alarms).named("quiet"))
        .id();
    let mut net = b.build().expect("builds");
    net.record_events(true);
    let taken = ids(&net, pairs.id());
    let rule = ids(&net, rules.id())[0];

    net.fire_and_wait(join).expect("fires");

    let events: Vec<Event> = timeless(net.drain_events());
    assert_eq!(
        events[0],
        Event::Launched {
            firing: id(1),
            transition: join,
            launched_at: UNTIMED,
            tokens: Some(vec![
                read(0, rules.id(), rule),
                take(1, pairs.id(), taken[0]),
                take(1, pairs.id(), taken[1]),
            ]),
            launch_value: petritype::control::Value::None,
            due_at: None,
            deadline_at: None,
            room_reserved: Vec::new(),
            left_behind: Vec::new(),
            times: None,
            amounts: vec![],
        },
        "a reset arc on an empty place and an inhibitor arc list nothing"
    );
}

#[test]
fn landed_names_the_output_arc_of_each_token_a_placement_included() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let small = b.place::<u32>("Small");
    let large = b.place::<u32>("Large");
    b.seed(inbox, [7]);
    let to_large = large.named("large").passing_on("item");
    let along = to_large.arc_ref();
    let sort = b
        .transition(
            "Sort",
            (TakeArc::new(inbox).named("item"),),
            (
                small.named("small").passing_on("item").at_least(0),
                to_large,
            ),
            (|n: Lent<u32>| n.pass_on()).placement_function("large", move |n: PassOn<u32>| {
                Placement::new().along(&along, n)
            }),
        )
        .id();
    let mut net = b.build().expect("builds");
    net.record_events(true);
    let item = ids(&net, inbox.id())[0];

    net.fire_and_wait(sort).expect("fires");

    let events: Vec<Event> = net.drain_events().collect();
    assert_eq!(
        events[1],
        Event::Landed {
            firing: id(1),
            transition: sort,
            produced: vec![placed(1, large.id(), item)],
            note: None,
            amounts: vec![],
        }
    );
}

#[test]
fn a_net_inside_a_net_counts_its_own_firings() {
    let (inner, _, _, inner_copy) = copier(&[5]);
    let inner_id = inner.id();
    let mut b = NetBuilder::new();
    let desks = b.place_nested::<Net>("Desks");
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(desks, [inner]);
    b.seed(inbox, [1, 2]);
    b.transition(
        "Copy",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out").passing_on("inbox"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    b.stepping(desks, petritype::Stepping::OuterFirst);
    let mut net = b.build().expect("builds");
    net.record_events(true);

    for _ in 0..3 {
        net.fire_choice_and_wait()
            .expect("nothing fails")
            .expect("enabled");
    }

    let events: Vec<Event> = net.drain_events().collect();
    assert_eq!(
        firings(&events),
        [
            ("launched", id(1)),
            ("landed", id(1)),
            ("launched", id(2)),
            ("landed", id(2)),
        ],
        "the outer net's own"
    );
    let inner_events: Vec<&Event> = events
        .iter()
        .filter_map(|event| match event {
            Event::Nested {
                nested_id, event, ..
            } if *nested_id == inner_id => Some(&**event),
            _ => None,
        })
        .collect();
    assert!(
        matches!(&inner_events[..], [Event::Launched { firing: a, transition: t, .. }, Event::Landed { firing: b, .. }]
            if *a == id(1) && *b == id(1) && *t == inner_copy),
        "the inner net's first firing is its 1, lifted as both moments: {inner_events:?}"
    );
}

#[test]
fn a_net_rebuilt_in_place_of_another_goes_on_with_its_firing_ids() {
    let (mut net, _, _, copy) = copier(&[1, 2]);
    net.fire_and_wait(copy).expect("fires");
    net.fire_and_wait(copy).expect("fires");

    let (mut rebuilt, _, _, copy_again) = copier(&[1]);
    rebuilt.record_events(true);
    assert_eq!(rebuilt.next_firing_id(), id(1), "a built net counts from 1");
    rebuilt.continue_firing_ids(&net);
    assert_eq!(rebuilt.next_firing_id(), id(3));
    rebuilt.fire_and_wait(copy_again).expect("fires");
    assert!(
        matches!(rebuilt.drain_events().next(), Some(Event::Launched { firing, .. }) if firing == id(3))
    );

    let (fresh, _, _, _) = copier(&[]);
    rebuilt.continue_firing_ids(&fresh);
    assert_eq!(
        rebuilt.next_firing_id(),
        id(4),
        "never back to an id already given"
    );
}

#[cfg(feature = "serde")]
#[test]
fn a_restored_or_duplicated_net_counts_on_from_its_landed_firings() {
    use petritype::{Params, Templates};

    let mut templates = Templates::new();
    templates.register("Copier", |_: &Params| {
        Ok::<_, petritype::BuildError>(copier(&[1, 2]).0)
    });
    let mut net = templates.build("Copier", &Params::new()).expect("builds");
    let copy = net.transition_named("Copy").expect("Copy");
    net.fire_and_wait(copy).expect("fires");
    assert_eq!(net.next_firing_id(), id(2));

    let restored = templates
        .restore(net.to_json().expect("saves"))
        .expect("restores");
    assert_eq!(
        restored.next_firing_id(),
        id(2),
        "one more than the highest the save keeps"
    );
    let duplicate = net.duplicate().expect("duplicates");
    assert_eq!(duplicate.next_firing_id(), id(2));
}
