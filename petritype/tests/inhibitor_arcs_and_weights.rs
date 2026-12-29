//! Integration tests for what an arc may say (DESIGN §4.4): inhibitor arcs,
//! weights on take and read arcs, and a least of any size and a filter on reset
//! and survey arcs.

use petritype::{
    ArcInfo, ArcKind, BuildError, Count, Does, Event, Filter, FilterRefusal, Guard, GuardRefusal,
    InhibitorArc, InputToken, Inputs, Lent, Net, NetBuilder, NetError, PlaceId, PlaceRef, Priority,
    ReadArc, ResetArc, SurveyArc, TakeArc, TokenId, TransitionId,
};

use crate::support;
use support::Waiting;

fn take(arc: usize, place: PlaceId, id: TokenId) -> InputToken {
    InputToken {
        arc,
        place,
        id,
        does: Does::Take,
    }
}

/// The values of a place's tokens, oldest first.
fn values(net: &Net, place: PlaceRef<u32>) -> Vec<u32> {
    net.tokens(place.id())
        .map(|(token, _)| *net.token::<u32>(place.id(), token).unwrap())
        .collect()
}

/// An order: its number and whether it is urgent.
type Order = (u32, bool);

/// `Orders`, keyed by `urgent`, and `Done`.
fn order_places(b: &mut NetBuilder) -> (PlaceRef<Order>, PlaceRef<u32>) {
    let orders = b.place::<Order>("Orders");
    let done = b.place::<u32>("Done");
    b.key(orders, "urgent", |(_, urgent): &Order| *urgent);
    (orders, done)
}

fn urgent(is: bool) -> Filter {
    Filter::equal("urgent", is)
}

// ----- inhibitor arcs ------------------------------------------------------------

/// A transition with one take arc on `Inbox` and an inhibitor arc of
/// `count` on `Alarms`, or of the default count with `None`.
fn guarded(count: Option<u32>) -> (Net, PlaceRef<u32>, PlaceRef<u32>, TransitionId) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let alarms = b.place::<u32>("Alarms");
    let out = b.place::<u32>("Out");
    b.exposed();
    let arc = InhibitorArc::new(alarms);
    let arc = match count {
        Some(count) => arc.count(count),
        None => arc,
    };
    let t = b
        .transition(
            "Ship",
            (TakeArc::new(inbox).named("order"),),
            (out.named("shipped").passing_on("order"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inhibitor(arc.named("calm"))
        .id();
    (b.build().unwrap(), inbox, alarms, t)
}

#[test]
fn an_inhibitor_arc_enables_only_while_its_place_holds_fewer_than_its_count() {
    // The default count, 1: only while the place holds none.
    let (mut net, inbox, alarms, t) = guarded(None);
    net.put(inbox, 1);
    assert!(net.transition_status(t).unwrap().enabled, "no alarm");
    net.put(alarms, 9);
    assert!(
        !net.transition_status(t).unwrap().enabled,
        "exactly one: not fewer than 1"
    );
    net.put(alarms, 9);
    assert!(!net.transition_status(t).unwrap().enabled, "more than one");

    // A count of 3: fewer than 3.
    let (mut net, inbox, alarms, t) = guarded(Some(3));
    net.put(inbox, 1);
    for held in 0..5 {
        assert_eq!(
            net.transition_status(t).unwrap().enabled,
            held < 3,
            "{held} alarms"
        );
        assert_eq!(net.enabled().contains(&t), held < 3, "{held} alarms");
        net.put(alarms, held);
    }
}

#[test]
fn an_inhibitor_arc_hands_the_transition_function_nothing_and_takes_nothing() {
    let (mut net, inbox, alarms, t) = guarded(Some(2));
    net.record_events(true);
    net.put(alarms, 7);
    let order = net.put(inbox, 1);
    let (alarm, _) = net.tokens(alarms.id()).next().unwrap();
    net.drain_events().for_each(drop);
    assert_eq!(net.step_one().unwrap(), Some(t));
    assert_eq!(
        net.tokens(alarms.id())
            .map(|(id, _)| id)
            .collect::<Vec<_>>(),
        [alarm],
        "the alarm stays, with its id"
    );
    let launched = net
        .drain_events()
        .find_map(|event| match event {
            Event::Launched {
                tokens: Some(tokens),
                ..
            } => Some(tokens),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        launched,
        [take(0, inbox.id(), order)],
        "only the order is consumed"
    );
}

#[test]
fn an_inhibitor_arc_counts_only_the_tokens_its_filter_accepts() {
    let mut b = NetBuilder::new();
    let (orders, done) = order_places(&mut b);
    b.exposed();
    let routine = b
        .transition(
            "Routine",
            (TakeArc::new(orders).filter(urgent(false)).named("order"),),
            (done.named("done"),),
            |order: Lent<Order>| (order.0,),
        )
        .inhibitor(
            InhibitorArc::new(orders)
                .filter(urgent(true))
                .named("no_urgent"),
        )
        .id();
    let mut net = b.build().unwrap();
    net.put(orders, (1, false));
    net.put(orders, (2, false));
    assert!(
        net.transition_status(routine).unwrap().enabled,
        "routine orders only"
    );
    net.put(orders, (3, true));
    assert!(
        !net.transition_status(routine).unwrap().enabled,
        "an urgent order waits"
    );
    let (urgent_one, _) = net.tokens(orders.id()).nth(2).unwrap();
    net.remove(orders.id(), urgent_one).unwrap();
    assert_eq!(net.step_one().unwrap(), Some(routine));
    assert_eq!(values(&net, done), [1]);
}

/// A token another arc of the same firing would take is still in its place
/// when the inhibitor arc counts: the marking is as it stands before the
/// firing.
#[test]
fn an_inhibitor_arc_counts_a_token_its_own_transition_would_take_or_read() {
    for read in [false, true] {
        let mut b = NetBuilder::new();
        let p = b.place::<u32>("P");
        let out = b.place::<u32>("Out");
        b.exposed();
        let t = if read {
            b.transition(
                "T",
                (ReadArc::new(p).named("one"),),
                (out.named("out"),),
                |n: &u32| (*n,),
            )
            .inhibitor(InhibitorArc::new(p).count(2).named("few"))
            .id()
        } else {
            b.transition(
                "T",
                (TakeArc::new(p).named("one"),),
                (out.named("out").passing_on("one"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .inhibitor(InhibitorArc::new(p).count(2).named("few"))
            .id()
        };
        let mut net = b.build().unwrap();
        assert!(
            !net.transition_status(t).unwrap().enabled,
            "read {read}: nothing to take or read"
        );
        net.put(p, 1);
        assert!(
            net.transition_status(t).unwrap().enabled,
            "read {read}: one, fewer than two"
        );
        net.put(p, 2);
        assert!(
            !net.transition_status(t).unwrap().enabled,
            "read {read}: two, the one it would use counted"
        );
    }
}

/// A token a firing in flight took is out of its place, and is not
/// counted.
#[test]
fn a_token_out_with_a_firing_is_not_counted() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let out = b.place::<u32>("Out");
    let go = b.place::<u32>("Go");
    b.exposed();
    let take = b
        .transition(
            "Take",
            (TakeArc::new(p).named("one"),),
            (out.named("out").passing_on("one"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let watch = b
        .transition(
            "Watch",
            (TakeArc::new(go).named("go"),),
            (out.named("out").passing_on("go"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inhibitor(InhibitorArc::new(p).named("empty"))
        .id();
    let mut net = b.build().unwrap();
    net.put(p, 1);
    net.put(go, 2);
    assert!(
        !net.transition_status(watch).unwrap().enabled,
        "P holds a token"
    );
    let firing = net.fire(take).unwrap().expect("named");
    assert!(
        net.transition_status(watch).unwrap().enabled,
        "the token is out with its firing"
    );
    let outcomes = net.wait(&[firing]).unwrap();
    assert!(outcomes[0].landed(), "{outcomes:?}");
    assert!(net.transition_status(watch).unwrap().enabled);
}

#[test]
fn an_inhibitor_arc_is_listed_and_named_after_the_transition_function_inputs() {
    let mut b = NetBuilder::new();
    let (orders, done) = order_places(&mut b);
    let alarms = b.place::<u32>("Alarms");
    let t = b
        .transition(
            "Routine",
            (TakeArc::new(orders).named("order"),),
            (done.named("done"),),
            |order: Lent<Order>| (order.0,),
        )
        .inhibitor(InhibitorArc::new(alarms).count(2).named("calm"))
        .inhibitor(
            InhibitorArc::new(orders)
                .filter(urgent(true))
                .named("no_urgent"),
        )
        .id();
    let net = b.build().unwrap();
    let info = net.transitions().next().unwrap().1;
    assert_eq!(info.input_names, ["order", "calm", "no_urgent"]);
    let inhibit = |count| (Does::Inhibit, Count::Number(count));
    let kinds: Vec<(Does, Count)> = info
        .inputs
        .iter()
        .map(|(_, kind)| (kind.does, kind.count))
        .collect();
    assert_eq!(kinds, [(Does::Take, Count::One), inhibit(2), inhibit(1)]);
    assert!(info.filters[2].is_some());
    let arcs: Vec<ArcInfo> = net.arcs().collect();
    assert!(arcs.iter().any(|arc| matches!(
        arc,
        ArcInfo::Input { name, place, transition, kind, filter: None, reaches, cancels_reserved }
            if name == "calm" && *place == alarms.id() && *transition == t
                && kind.does == Does::Inhibit && kind.count == Count::Number(2)
                && reaches.is_empty() && !cancels_reserved
    )));
}

#[test]
fn an_inhibitor_arc_shares_a_place_with_any_arc() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let q = b.place::<u32>("Q");
    b.key(p, "n", |n: &u32| i64::from(*n));
    b.key(q, "n", |n: &u32| i64::from(*n));
    let out = b.place::<u32>("Out");
    let calm = |place| InhibitorArc::new(place).count(5);
    b.transition(
        "Take",
        (TakeArc::new(p).list_of(2).named("a"),),
        (out.named("out"),),
        |a: Vec<Lent<u32>>| (*a[0],),
    )
    .inhibitor(calm(p).named("x"))
    .inhibitor(calm(p).named("y"));
    b.transition(
        "Read",
        (ReadArc::new(p).named("a"), SurveyArc::new(q).named("b")),
        (out.named("out"),),
        |a: &u32, _: Vec<&u32>| (*a,),
    )
    .inhibitor(calm(p).named("x"))
    .inhibitor(calm(q).named("y"));
    b.transition(
        "Reset",
        (ResetArc::new(p).named("a"),),
        (out.named("out"),),
        |a: Vec<Lent<u32>>| (a.len() as u32,),
    )
    .inhibitor(calm(p).named("x"));
    // Each arc of a `same_key` may have an inhibitor arc beside it: it
    // takes no token a pair was found with.
    b.transition(
        "Pair",
        (
            TakeArc::new(q).named("first"),
            TakeArc::new(p).named("second"),
        ),
        (out.named("out").passing_on("first"),),
        |a: Lent<u32>, _: Lent<u32>| (a.pass_on(),),
    )
    .inhibitor(calm(p).named("x"))
    .inhibitor(calm(q).named("y"))
    .guard(Guard::same_key(("first", "n"), ("second", "n")));
    b.build().unwrap();
}

#[test]
fn an_inhibitor_arc_on_a_port_counts_the_port() {
    let mut inner = NetBuilder::new();
    let lobby = inner.place::<u32>("Lobby");
    inner.port(lobby);
    let inner = inner.build().unwrap();
    let mut b = NetBuilder::new();
    let level = b.subnet_place("Level", inner);
    let lobby = b.port_of::<u32>(level, "Lobby");
    let inbox = b.place::<u32>("Inbox");
    b.exposed();
    let t = b
        .transition(
            "Admit",
            (TakeArc::new(inbox).named("guest"),),
            (lobby.named("lobby").passing_on("guest"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inhibitor(InhibitorArc::new(lobby).count(2).named("room"))
        .id();
    let mut net = b.build().unwrap();
    net.extend(inbox, [1, 2, 3]);
    assert_eq!(net.step_one().unwrap(), Some(t));
    assert_eq!(net.step_one().unwrap(), Some(t));
    assert_eq!(net.count(lobby.id()), 2);
    assert!(
        !net.transition_status(t).unwrap().enabled,
        "the lobby is full"
    );
}

/// An inhibitor arc holds nothing and writes nothing, so a firing in flight
/// whose only arc on a subnet's port is an inhibitor arc does not hold the
/// subnet still.
#[test]
fn an_inhibitor_arc_on_a_port_does_not_hold_its_subnet_still() {
    let mut inner = NetBuilder::new();
    let lobby = inner.place::<u32>("Lobby");
    inner.port(lobby);
    let inner = inner.build().unwrap();
    let mut b = NetBuilder::new();
    let level = b.subnet_place("Level", inner);
    let lobby = b.port_of::<u32>(level, "Lobby");
    let door = b.place::<u32>("Door");
    let out = b.place::<u32>("Out");
    b.seed(door, [1]);
    let watch = b
        .transition(
            "Watch",
            (TakeArc::new(door).named("door"),),
            (out.named("out").passing_on("door"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inhibitor(InhibitorArc::new(lobby).named("empty_lobby"))
        .id();
    let mut net = b.build().unwrap();
    let firing = net.fire(watch).unwrap().expect("named");
    net.subnet_scope(level.id(), |_| ())
        .expect("the level is not held still");
    let outcomes = net.wait(&[firing]).unwrap();
    assert!(outcomes[0].landed(), "{outcomes:?}");
}

/// `same_key` pairs one token with one: an arc of every token is refused.
#[test]
fn same_key_on_an_arc_of_every_token_is_refused() {
    let mut b = NetBuilder::new();
    let (orders, done) = order_places(&mut b);
    let flags = b.place::<bool>("Flags");
    b.key(flags, "urgent", |flag: &bool| *flag);
    b.transition(
        "T",
        (
            TakeArc::new(flags).named("flag"),
            ResetArc::new(orders).named("same"),
        ),
        (done.named("done"),),
        |_: Lent<bool>, same: Vec<Lent<Order>>| (same.len() as u32,),
    )
    .guard(Guard::same_key(("flag", "urgent"), ("same", "urgent")));
    let error = b.build().unwrap_err();
    assert_eq!(
        error,
        BuildError::GuardRefused {
            transition: "T".to_owned(),
            refusal: Box::new(GuardRefusal::NotOneToken {
                arc: "same".to_owned()
            }),
            also: Box::default()
        }
    );
    assert_eq!(
        error.to_string(),
        "the guard of transition \"T\": same_key names arc \"same\", which hands a list rather \
         than one token: same_key pairs a take or a read arc that declares no list_of, so leave \
         list_of out, a 1 included"
    );
}

#[test]
fn an_inhibitor_arc_is_refused_a_count_of_0_and_a_pairing() {
    let mut b = NetBuilder::new();
    let (orders, done) = order_places(&mut b);
    b.transition(
        "T",
        (TakeArc::new(orders).named("order"),),
        (done.named("done"),),
        |order: Lent<Order>| (order.0,),
    )
    .inhibitor(InhibitorArc::new(orders).count(0).named("never"));
    let error = b.build().unwrap_err();
    assert!(
        matches!(&error, BuildError::InvalidCount { arc, count: 0, .. } if arc == "never"),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        "arc \"never\" of transition \"T\" has a weight of 0: an inhibitor arc's count is 1 or \
         more, since no place holds fewer tokens than none"
    );

    let mut b = NetBuilder::new();
    let (orders, done) = order_places(&mut b);
    let flags = b.place::<bool>("Flags");
    b.key(flags, "urgent", |flag: &bool| *flag);
    b.transition(
        "T",
        (TakeArc::new(orders).named("order"),),
        (done.named("done"),),
        |order: Lent<Order>| (order.0,),
    )
    .inhibitor(InhibitorArc::new(flags).named("same"))
    .guard(Guard::same_key(("order", "urgent"), ("same", "urgent")));
    let error = b.build().unwrap_err();
    assert_eq!(
        error,
        BuildError::GuardRefused {
            transition: "T".to_owned(),
            refusal: Box::new(GuardRefusal::Inhibitor {
                arc: "same".to_owned()
            }),
            also: Box::default()
        }
    );
    assert_eq!(
        error.to_string(),
        "the guard of transition \"T\": same_key names inhibitor arc \"same\", which hands no \
         token"
    );
}

#[test]
fn an_inhibitor_arc_follows_the_rules_of_every_input_arc() {
    // Its name is unique among the inputs.
    let mut b = NetBuilder::new();
    let (orders, done) = order_places(&mut b);
    b.transition(
        "T",
        (TakeArc::new(orders).named("order"),),
        (done.named("done"),),
        |order: Lent<Order>| (order.0,),
    )
    .inhibitor(InhibitorArc::new(orders).named("order"));
    assert!(matches!(
        b.build().unwrap_err(),
        BuildError::DuplicateArcName { direction: "input", name, .. } if name == "order"
    ));
    // A standard filter names a key its place declares.
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let out = b.place::<u32>("Out");
    b.transition("T", (TakeArc::new(out).named("o"),), (), |_: Lent<u32>| {})
        .inhibitor(InhibitorArc::new(p).filter(urgent(true)).named("x"));
    assert_eq!(
        b.build().unwrap_err(),
        BuildError::FilterRefused {
            transition: "T".to_owned(),
            arc: "x".to_owned(),
            refusal: Box::new(FilterRefusal::KeyNotDeclared {
                place: "P".to_owned(),
                key: "urgent".to_owned(),
            }),
            also: Box::default()
        }
    );
    // It hands the transition function no token, so no arc is paired with
    // it, on either side.
    let mut b = NetBuilder::new();
    let (orders, done) = order_places(&mut b);
    let flags = b.place::<bool>("Flags");
    b.key(flags, "urgent", |flag: &bool| *flag);
    b.transition(
        "T",
        (TakeArc::new(orders).named("order"),),
        (done.named("done"),),
        |order: Lent<Order>| (order.0,),
    )
    .inhibitor(InhibitorArc::new(flags).named("no_flag"))
    .guard(Guard::same_key(("no_flag", "urgent"), ("order", "urgent")));
    assert!(matches!(
        b.build().unwrap_err(),
        BuildError::GuardRefused { refusal, .. }
            if *refusal == GuardRefusal::Inhibitor { arc: "no_flag".to_owned() }
    ));
    // It takes nothing, so a transition with only it is a source.
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let out = b.place::<u32>("Out");
    b.transition("Spin", (), (out.named("out"),), || (1_u32,))
        .inhibitor(InhibitorArc::new(p).named("empty"));
    b.assert_no_source_transitions();
    assert!(matches!(
        b.build().unwrap_err(),
        BuildError::SourceTransition { transition, .. } if transition == "Spin"
    ));
}

/// A wiring is handed what its fields read, and the inhibitor arc is added
/// on the transition beside it.
#[test]
fn an_inhibitor_arc_beside_a_wiring() {
    #[derive(Inputs)]
    struct Batch<'a> {
        orders: Vec<Lent<'a, u32>>,
        rates: Vec<&'a u32>,
    }
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    let rates = b.place::<u32>("Rates");
    let alarms = b.place::<u32>("Alarms");
    let out = b.place::<u32>("Out");
    b.exposed();
    b.seed(orders, [1, 2, 3]);
    b.seed(rates, [10, 20, 30]);
    let t = b
        .transition(
            "Batch",
            (BatchArcs {
                orders: TakeArc::new(orders).list_of(2),
                rates: ReadArc::new(rates).list_of(2),
            },),
            (out.named("out"),),
            |batch: Batch<'_>| (batch.orders.iter().map(|n| **n).sum::<u32>() * *batch.rates[1],),
        )
        .inhibitor(InhibitorArc::new(alarms).named("calm"))
        .id();
    let mut net = b.build().unwrap();
    let info = net.transitions().next().unwrap().1;
    assert_eq!(info.input_names, ["orders", "rates", "calm"]);
    net.put(alarms, 1);
    assert!(!net.transition_status(t).unwrap().enabled);
    let (alarm, _) = net.tokens(alarms.id()).next().unwrap();
    net.remove(alarms.id(), alarm).unwrap();
    assert_eq!(net.step_one().unwrap(), Some(t));
    assert_eq!(values(&net, out), [(1 + 2) * 20]);
    assert_eq!(values(&net, orders), [3]);
    assert_eq!(values(&net, rates), [10, 20, 30], "read, not taken");
}

// ----- weights --------------------------------------------------------------------

#[test]
fn a_weighted_take_takes_its_count_of_the_oldest_tokens_oldest_first() {
    // The number is a value, so it may come from data.
    let batch: u32 = "3".parse().unwrap();
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let out = b.place::<u32>("Out");
    b.exposed();
    let t = b
        .transition(
            "Batch",
            (TakeArc::new(p).list_of(batch).named("batch"),),
            (out.named("out").passing_on("batch"),),
            |batch: Vec<Lent<u32>>| (batch.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    net.extend(p, [5, 6]);
    assert!(
        !net.transition_status(t).unwrap().enabled,
        "two, fewer than three"
    );
    net.put(p, 7);
    assert!(net.transition_status(t).unwrap().enabled, "exactly three");
    net.put(p, 8);
    assert!(net.transition_status(t).unwrap().enabled, "more than three");
    let ids: Vec<_> = net.tokens(p.id()).map(|(id, _)| id).collect();
    net.drain_events().for_each(drop);
    assert_eq!(net.step_one().unwrap(), Some(t));
    assert_eq!(values(&net, out), [5, 6, 7], "oldest first");
    assert_eq!(values(&net, p), [8]);
    let taken = net
        .drain_events()
        .find_map(|event| match event {
            Event::Launched {
                tokens: Some(tokens),
                ..
            } => Some(tokens),
            _ => None,
        })
        .unwrap();
    let expected: Vec<InputToken> = ids[..3].iter().map(|&id| take(0, p.id(), id)).collect();
    assert_eq!(taken, expected);
}

#[test]
fn a_weighted_take_with_a_filter_takes_the_oldest_it_accepts() {
    let mut b = NetBuilder::new();
    let (orders, done) = order_places(&mut b);
    b.exposed();
    let t = b
        .transition(
            "Urgent",
            (TakeArc::new(orders)
                .list_of(2)
                .filter(urgent(true))
                .named("two"),),
            (done.named("done").as_many_as("two"),),
            |two: Vec<Lent<Order>>| (two.iter().map(|order| order.0).collect::<Vec<_>>(),),
        )
        .id();
    let mut net = b.build().unwrap();
    net.extend(orders, [(1, true), (2, false), (3, false)]);
    assert!(
        !net.transition_status(t).unwrap().enabled,
        "one urgent order"
    );
    net.extend(orders, [(4, true), (5, true)]);
    assert_eq!(net.step_one().unwrap(), Some(t));
    assert_eq!(values(&net, done), [1, 4]);
    let left: Vec<u32> = net
        .tokens(orders.id())
        .map(|(id, _)| net.token::<Order>(orders.id(), id).unwrap().0)
        .collect();
    assert_eq!(left, [2, 3, 5], "the rest stay where they were");
}

#[test]
fn a_weighted_read_lends_its_count_of_the_oldest_tokens_and_moves_none() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let go = b.place::<u32>("Go");
    let out = b.place::<u32>("Out");
    b.exposed();
    let t = b
        .transition(
            "Look",
            (
                TakeArc::new(go).named("go"),
                ReadArc::new(p).list_of(2).named("pair"),
            ),
            (out.named("out"),),
            |_: Lent<u32>, pair: Vec<&u32>| (*pair[0] * 10 + *pair[1],),
        )
        .id();
    let mut net = b.build().unwrap();
    net.extend(go, [0, 0]);
    net.put(p, 1);
    assert!(
        !net.transition_status(t).unwrap().enabled,
        "one, fewer than two"
    );
    net.extend(p, [2, 3]);
    assert_eq!(net.step_one().unwrap(), Some(t));
    assert_eq!(values(&net, out), [12]);
    assert_eq!(values(&net, p), [1, 2, 3], "nothing moves");
    // In flight, it holds the two it reads, and those alone, until a call
    // lands it.
    let firing = net.fire(t).unwrap().expect("named");
    let ids: Vec<TokenId> = net.tokens(p.id()).map(|(id, _)| id).collect();
    for read in &ids[..2] {
        assert!(matches!(
            net.remove(p.id(), *read),
            Err(NetError::BeingRead { token, .. }) if token == *read
        ));
    }
    net.remove(p.id(), ids[2]).expect("not read");
    let outcomes = net.wait(&[firing]).unwrap();
    assert!(outcomes[0].landed(), "{outcomes:?}");
    assert_eq!(values(&net, out), [12, 12]);
    assert_eq!(values(&net, p), [1, 2]);
}

/// Take arcs that share a place each take the oldest tokens no arc before
/// them chose, in declaration order, and the transition waits for all.
#[test]
fn weighted_takes_on_one_place_each_take_the_oldest_left() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let out = b.place::<u32>("Out");
    b.exposed();
    let t = b
        .transition(
            "Split",
            (
                TakeArc::new(p).list_of(2).named("first"),
                TakeArc::new(p).named("then"),
                TakeArc::new(p).list_of(3).named("last"),
            ),
            (out.named("out"),),
            |first: Vec<Lent<u32>>, then: Lent<u32>, last: Vec<Lent<u32>>| {
                (*first[0] * 100_000
                    + *first[1] * 10_000
                    + *then * 1000
                    + *last[0] * 100
                    + *last[1] * 10
                    + *last[2],)
            },
        )
        .id();
    let mut net = b.build().unwrap();
    net.extend(p, [1, 2, 3, 4, 5]);
    assert!(
        !net.transition_status(t).unwrap().enabled,
        "five, fewer than six"
    );
    net.extend(p, [6, 7]);
    assert_eq!(net.step_one().unwrap(), Some(t));
    assert_eq!(values(&net, out), [123_456]);
    assert_eq!(values(&net, p), [7]);
}

#[test]
fn a_failed_weighted_take_puts_back_every_token() {
    #[derive(Debug)]
    struct Refused;
    impl std::fmt::Display for Refused {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("refused")
        }
    }
    impl std::error::Error for Refused {}
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let out = b.place::<u32>("Out");
    b.exposed();
    b.transition(
        "Fail",
        (TakeArc::new(p).list_of(2).named("pair"),),
        (out.named("out"),),
        |_: Vec<Lent<u32>>| -> Result<(u32,), Refused> { Err(Refused) },
    );
    let mut net = b.build().unwrap();
    net.extend(p, [1, 2, 3]);
    let ids: Vec<_> = net.tokens(p.id()).map(|(id, _)| id).collect();
    assert!(net.step_one().is_err());
    let after: Vec<_> = net.tokens(p.id()).map(|(id, _)| id).collect();
    assert_eq!(after, ids, "every token back, at the front, in order");
}

#[test]
fn a_list_of_0_on_a_take_or_a_read_arc_is_refused_at_build() {
    type Declare = fn(&mut NetBuilder, PlaceRef<u32>);
    let cases: [Declare; 2] = [
        |b, p| {
            b.transition(
                "T",
                (TakeArc::new(p).list_of(0).named("a"),),
                (),
                |_: Vec<Lent<u32>>| {},
            );
        },
        |b, p| {
            b.transition(
                "T",
                (ReadArc::new(p).list_of(3).list_of(0).named("a"),),
                (),
                |_: Vec<&u32>| {},
            );
        },
    ];
    for declare in cases {
        let mut b = NetBuilder::new();
        let p = b.place::<u32>("P");
        declare(&mut b, p);
        let error = b.build().unwrap_err();
        assert!(
            matches!(&error, BuildError::InvalidCount { transition, arc, count: 0, .. }
                if transition == "T" && arc == "a"),
            "{error:?}"
        );
        assert_eq!(
            error.to_string(),
            "arc \"a\" of transition \"T\" has a weight of 0: a take or a read arc's list_of is \
             1 or more"
        );
    }
}

/// `Out` gets the sum of a token taken from `P` and one read from `Q`, by a
/// transition whose two arcs each declare a list of 1, or declare none.
fn one_token_arcs(listed: bool) -> (Net, TransitionId, [PlaceRef<u32>; 3]) {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let q = b.place::<u32>("Q");
    let out = b.place::<u32>("Out");
    b.seed(p, [1, 2]);
    b.seed(q, [30, 40]);
    let t = if listed {
        b.transition(
            "Add",
            (
                TakeArc::new(p).list_of(1).named("taken"),
                ReadArc::new(q).list_of(1).named("read"),
            ),
            (out.named("sum"),),
            |taken: Vec<Lent<u32>>, read: Vec<&u32>| {
                assert_eq!((taken.len(), read.len()), (1, 1), "one token in each list");
                (*taken[0] + *read[0],)
            },
        )
        .id()
    } else {
        b.transition(
            "Add",
            (
                TakeArc::new(p).named("taken"),
                ReadArc::new(q).named("read"),
            ),
            (out.named("sum"),),
            |taken: Lent<u32>, read: &u32| (*taken + *read,),
        )
        .id()
    };
    (b.build().unwrap(), t, [p, q, out])
}

/// A list of 1 is told from the arc that declares none in its net's
/// topology and in its drawing, which writes the 1 on each arc; in all else
/// the two nets are drawn alike.
#[test]
fn a_list_of_1_on_a_take_or_a_read_arc_is_told_from_the_arc_without_one() {
    let (listed, _, _) = one_token_arcs(true);
    let (plain, _, _) = one_token_arcs(false);
    let kinds = |net: &Net| -> Vec<ArcKind> {
        net.topology().transitions[0]
            .inputs
            .iter()
            .map(|&(_, kind)| kind)
            .collect()
    };
    let kind = |does, count| ArcKind { does, count };
    assert_eq!(
        kinds(&listed),
        [
            kind(Does::Take, Count::Number(1)),
            kind(Does::Read, Count::Number(1))
        ]
    );
    assert_eq!(
        kinds(&plain),
        [kind(Does::Take, Count::One), kind(Does::Read, Count::One)]
    );
    let drawn = petritype_dot::dot(&listed);
    assert_eq!(drawn.matches("taillabel=\"1\"").count(), 2, "{drawn}");
    assert_eq!(
        drawn.replace(", taillabel=\"1\"", ""),
        petritype_dot::dot(&plain),
        "drawn alike but for the 1s"
    );
}

#[test]
fn a_list_of_1_on_a_take_or_a_read_arc_fires_as_the_arc_without_one() {
    let (mut counted, t, [p, q, out]) = one_token_arcs(true);
    let (mut plain, _, _) = one_token_arcs(false);
    let launched = |net: &mut Net| {
        net.drain_events()
            .filter_map(|event| match event {
                Event::Launched { tokens, .. } => tokens,
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let marking = |net: &Net| {
        [p, q, out].map(|place| {
            (
                net.tokens(place.id()).map(|(id, _)| id).collect::<Vec<_>>(),
                values(net, place),
            )
        })
    };
    counted.record_events(true);
    plain.record_events(true);
    for _ in 0..3 {
        assert_eq!(counted.step_one().unwrap(), plain.step_one().unwrap());
        assert_eq!(launched(&mut counted), launched(&mut plain));
        assert_eq!(marking(&counted), marking(&plain));
    }
    assert_eq!(values(&counted, out), [31, 32]);
    assert_eq!(values(&counted, q), [30, 40], "read, not moved");
    assert!(!counted.transition_status(t).unwrap().enabled, "P is empty");
}

/// A guard and a priority that ask for an arc of a list of 1 are handed a
/// slice of its one token, as the transition function is handed a list;
/// asking for the token alone is refused when the net is built.
#[test]
fn a_list_of_1_hands_a_guard_and_a_priority_a_slice_as_it_hands_the_function_a_list() {
    let built = |guard: Guard| {
        let mut b = NetBuilder::new();
        let p = b.place::<u32>("P");
        let q = b.place::<u32>("Q");
        let idle = b.place::<u32>("Idle");
        let out = b.place::<u32>("Out");
        b.seed(p, [1, 2]);
        b.seed(q, [30]);
        b.seed(idle, [0]);
        let add = b
            .transition(
                "Add",
                (
                    TakeArc::new(p).list_of(1).named("taken"),
                    ReadArc::new(q).list_of(1).named("read"),
                ),
                (out.named("sum"),),
                |taken: Vec<Lent<u32>>, read: Vec<&u32>| (*taken[0] + *read[0],),
            )
            .guard(guard)
            .priority(Priority::function(
                "taken",
                ("taken",),
                |taken: &[&u32]| {
                    assert_eq!(taken.len(), 1, "a slice of one");
                    f64::from(*taken[0])
                },
            ))
            .id();
        b.transition(
            "Idle",
            (TakeArc::new(idle).named("idle"),),
            (),
            |_: Lent<u32>| (),
        )
        .priority(1.5);
        (b.build(), add, out)
    };
    let not_one = Guard::function(
        "not_one",
        ("taken", "read"),
        |taken: &[&u32], read: &[&u32]| {
            assert_eq!((taken.len(), read.len()), (1, 1), "a slice of one each");
            *taken[0] != 1
        },
    );
    let (net, add, out) = built(not_one);
    let mut net = net.unwrap();
    assert_eq!(
        net.step_one().unwrap(),
        Some(add),
        "Add, its 2 outranking Idle's 1.5"
    );
    assert_eq!(values(&net, out), [32], "the guard passed over 1");

    let (refused, _, _) = built(Guard::function("bare", ("taken",), |_: &u32| true));
    assert_eq!(
        refused.unwrap_err(),
        BuildError::GuardRefused {
            transition: "Add".into(),
            refusal: Box::new(GuardRefusal::TypeMismatch {
                guard: "bare".into(),
                input: "taken".into(),
                hands: "&[&u32]".into(),
                asked: "&u32".into(),
            }),
            also: Box::default()
        }
    );
}

/// Pairing by key pairs one token with one token: an arc that declares a
/// list of 1 hands a list, and is refused there, the message saying to
/// leave `list_of` out.
#[test]
fn same_key_refuses_a_list_of_1() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let q = b.place::<u32>("Q");
    b.key(p, "n", |n: &u32| i64::from(*n));
    b.key(q, "n", |n: &u32| i64::from(*n));
    b.transition(
        "T",
        (
            TakeArc::new(p).named("a"),
            ReadArc::new(q).list_of(1).named("b"),
        ),
        (),
        |_: Lent<u32>, _: Vec<&u32>| (),
    )
    .guard(Guard::same_key(("a", "n"), ("b", "n")));
    let error = b.build().unwrap_err();
    assert_eq!(
        error,
        BuildError::GuardRefused {
            transition: "T".into(),
            refusal: Box::new(GuardRefusal::NotOneToken { arc: "b".into() }),
            also: Box::default()
        }
    );
    assert_eq!(
        error.to_string(),
        "the guard of transition \"T\": same_key names arc \"b\", which hands a list rather \
         than one token: same_key pairs a take or a read arc that declares no list_of, so leave \
         list_of out, a 1 included"
    );
}

/// A read arc with a list shares its place with a take: the read has the two
/// oldest tokens, and the take the next, which alone leaves.
#[test]
fn a_read_arc_with_a_list_shares_its_place_with_a_take() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let out = b.place::<(Vec<u32>, u32)>("Out");
    b.seed(p, [1, 2, 3]);
    let t = b
        .transition(
            "T",
            (
                ReadArc::new(p).list_of(2).named("a"),
                TakeArc::new(p).named("b"),
            ),
            (out.named("out"),),
            |a: Vec<&u32>, b: Lent<u32>| ((a.into_iter().copied().collect(), *b),),
        )
        .id();
    let mut net = b.build().unwrap();
    net.fire_and_wait(t).unwrap();
    let (_, made) = net.tokens(out.id()).next().unwrap();
    assert_eq!(
        made.downcast_ref::<(Vec<u32>, u32)>(),
        Some(&(vec![1, 2], 3))
    );
    let left: Vec<u32> = net
        .tokens(p.id())
        .map(|(_, value)| *value.downcast_ref::<u32>().unwrap())
        .collect();
    assert_eq!(left, [1, 2], "the read tokens stay");
}

// ----- leasts and filters on reset and survey arcs --------------------------------

#[test]
fn a_reset_arc_with_a_least_waits_for_that_many() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let out = b.place::<u32>("Out");
    b.exposed();
    let t = b
        .transition(
            "Batch",
            (ResetArc::new(p).at_least(3).named("batch"),),
            (out.named("out").passing_on("batch"),),
            |batch: Vec<Lent<u32>>| (batch.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        )
        .id();
    let mut net = b.build().unwrap();
    net.extend(p, [1, 2]);
    assert!(
        !net.transition_status(t).unwrap().enabled,
        "two, fewer than three"
    );
    net.extend(p, [3, 4]);
    assert_eq!(net.step_one().unwrap(), Some(t));
    assert_eq!(values(&net, out), [1, 2, 3, 4], "every token, not three");
    assert_eq!(net.count(p.id()), 0);
}

#[test]
fn a_reset_arc_with_a_filter_takes_every_token_it_accepts_and_leaves_the_rest() {
    let mut b = NetBuilder::new();
    let (orders, done) = order_places(&mut b);
    b.exposed();
    let t = b
        .transition(
            "Clear",
            (ResetArc::new(orders)
                .filter(urgent(true))
                .at_least(2)
                .named("urgent"),),
            (done.named("done").as_many_as("urgent"),),
            |urgent: Vec<Lent<Order>>| (urgent.iter().map(|order| order.0).collect::<Vec<_>>(),),
        )
        .id();
    let mut net = b.build().unwrap();
    net.extend(orders, [(1, true), (2, false), (3, false)]);
    assert!(
        !net.transition_status(t).unwrap().enabled,
        "one urgent order, fewer than two"
    );
    net.extend(orders, [(4, true), (5, false), (6, true)]);
    let kept: Vec<_> = net
        .tokens(orders.id())
        .filter(|(id, _)| !net.token::<Order>(orders.id(), *id).unwrap().1)
        .map(|(id, _)| id)
        .collect();
    assert_eq!(net.step_one().unwrap(), Some(t));
    assert_eq!(values(&net, done), [1, 4, 6]);
    let left: Vec<_> = net.tokens(orders.id()).map(|(id, _)| id).collect();
    assert_eq!(left, kept, "the others stay, with their ids, in order");
}

#[test]
fn a_survey_arc_with_a_least_and_a_filter_lends_every_token_it_accepts() {
    let mut b = NetBuilder::new();
    let (orders, done) = order_places(&mut b);
    let go = b.place::<u32>("Go");
    b.exposed();
    let t = b
        .transition(
            "Count",
            (
                TakeArc::new(go).named("go"),
                SurveyArc::new(orders)
                    .at_least(2)
                    .filter(urgent(true))
                    .named("urgent"),
            ),
            (done.named("done"),),
            |_: Lent<u32>, urgent: Vec<&Order>| (urgent.iter().map(|(n, _)| *n).sum::<u32>(),),
        )
        .id();
    let mut net = b.build().unwrap();
    net.extend(go, [0, 0]);
    net.extend(orders, [(1, true), (2, false)]);
    assert!(
        !net.transition_status(t).unwrap().enabled,
        "one urgent order, fewer than two"
    );
    net.put(orders, (4, true));
    assert_eq!(net.step_one().unwrap(), Some(t));
    assert_eq!(values(&net, done), [5]);
    assert_eq!(net.count(orders.id()), 3, "nothing moves");
}

#[test]
fn a_survey_arc_with_no_least_lends_what_its_filter_accepts_even_none() {
    let mut b = NetBuilder::new();
    let (orders, done) = order_places(&mut b);
    let go = b.place::<u32>("Go");
    b.exposed();
    b.transition(
        "Count",
        (
            TakeArc::new(go).named("go"),
            SurveyArc::new(orders).filter(urgent(true)).named("urgent"),
        ),
        (done.named("done"),),
        |_: Lent<u32>, urgent: Vec<&Order>| (urgent.len() as u32,),
    );
    let mut net = b.build().unwrap();
    net.extend(go, [0, 0]);
    net.put(orders, (2, false));
    net.step_one().unwrap();
    net.put(orders, (3, true));
    net.step_one().unwrap();
    assert_eq!(values(&net, done), [0, 1]);
}

/// An arc of one token writes neither `list_of` nor `count`, an arc that
/// declares a list writes its `list_of`, a 1 included, and an inhibitor arc
/// its `count`.
#[cfg(feature = "serde")]
#[test]
fn the_core_writes_a_weight_a_least_and_an_inhibitor_arc_as_the_definition_does() {
    use petritype::serde_json::{self, json};

    let mut b = NetBuilder::new();
    let (orders, done) = order_places(&mut b);
    let p = b.place::<u32>("P");
    let q = b.place::<u32>("Q");
    let r = b.place::<u32>("R");
    b.transition(
        "T",
        (
            TakeArc::new(p).list_of(2).named("pair"),
            ResetArc::new(orders).at_least(3).named("all"),
            TakeArc::new(q).named("one"),
            ReadArc::new(r).list_of(1).named("glance"),
        ),
        (done.named("done"),),
        |pair: Vec<Lent<u32>>, _: Vec<Lent<Order>>, _: Lent<u32>, _: Vec<&u32>| (*pair[0],),
    )
    .inhibitor(
        InhibitorArc::new(orders)
            .filter(urgent(true))
            .count(2)
            .named("calm"),
    );
    let net = b.build().unwrap();
    let arcs: Vec<_> = net
        .arcs()
        .filter(|arc| matches!(arc, ArcInfo::Input { .. }))
        .map(|arc| serde_json::to_value(arc).unwrap())
        .collect();
    assert_eq!(
        arcs,
        [
            json!({"arc": "input", "name": "pair", "place": 2, "transition": 0,
                   "does": "take", "list_of": 2}),
            json!({"arc": "input", "name": "all", "place": 0, "transition": 0,
                   "does": "take", "list_of": "all", "at_least": 3}),
            json!({"arc": "input", "name": "one", "place": 3, "transition": 0,
                   "does": "take"}),
            json!({"arc": "input", "name": "glance", "place": 4, "transition": 0,
                   "does": "read", "list_of": 1}),
            json!({"arc": "input", "name": "calm", "place": 0, "transition": 0,
                   "does": "inhibit", "count": 2,
                   "filter": {"function": "equal", "key": "urgent", "value": true}}),
        ]
    );
}
