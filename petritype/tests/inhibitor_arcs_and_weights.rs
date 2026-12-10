//! Integration tests for what an arc may say since round 3a of stage 2
//! (DESIGN §4.4): inhibitor arcs, weights on take and read arcs, and a
//! least of any size and a filter on reset and survey arcs.

use petritype::{
    ArcInfo, BuildError, Count, Does, Event, Filter, FilterRefusal, Guard, GuardRefusal,
    InhibitorArc, InputToken, Inputs, Lent, Net, NetBuilder, NetError, PlaceId, PlaceRef, ReadArc,
    ResetArc, SurveyArc, TakeArc, TokenId, TransitionId,
};

mod support;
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
            (out.named("shipped"),),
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
    assert!(net.is_enabled(t), "no alarm");
    net.put(alarms, 9);
    assert!(!net.is_enabled(t), "exactly one: not fewer than 1");
    net.put(alarms, 9);
    assert!(!net.is_enabled(t), "more than one");

    // A count of 3: fewer than 3.
    let (mut net, inbox, alarms, t) = guarded(Some(3));
    net.put(inbox, 1);
    for held in 0..5 {
        assert_eq!(net.is_enabled(t), held < 3, "{held} alarms");
        assert_eq!(net.enabled().contains(&t), held < 3, "{held} alarms");
        net.put(alarms, held);
    }
}

#[test]
fn an_inhibitor_arc_hands_the_body_nothing_and_takes_nothing() {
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
            Event::Launched { tokens, .. } => Some(tokens),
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
    assert!(net.is_enabled(routine), "routine orders only");
    net.put(orders, (3, true));
    assert!(!net.is_enabled(routine), "an urgent order waits");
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
                (out.named("out"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .inhibitor(InhibitorArc::new(p).count(2).named("few"))
            .id()
        };
        let mut net = b.build().unwrap();
        assert!(!net.is_enabled(t), "read {read}: nothing to take or read");
        net.put(p, 1);
        assert!(net.is_enabled(t), "read {read}: one, fewer than two");
        net.put(p, 2);
        assert!(
            !net.is_enabled(t),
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
            (out.named("out"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let watch = b
        .transition(
            "Watch",
            (TakeArc::new(go).named("go"),),
            (out.named("out"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inhibitor(InhibitorArc::new(p).named("empty"))
        .id();
    let mut net = b.build().unwrap();
    net.put(p, 1);
    net.put(go, 2);
    assert!(!net.is_enabled(watch), "P holds a token");
    let firing = net.fire(take).unwrap().expect("named");
    assert!(net.is_enabled(watch), "the token is out with its firing");
    let outcomes = net.wait(&[firing]).unwrap();
    assert!(outcomes[0].landed(), "{outcomes:?}");
    assert!(net.is_enabled(watch));
}

#[test]
fn an_inhibitor_arc_is_listed_and_named_after_the_body_inputs() {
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
    assert_eq!(
        kinds,
        [(Does::Take, Count::Number(1)), inhibit(2), inhibit(1)]
    );
    assert!(info.filters[2].is_some());
    let arcs: Vec<ArcInfo> = net.arcs().collect();
    assert!(arcs.iter().any(|arc| matches!(
        arc,
        ArcInfo::Input { name, place, transition, kind, filter: None, reaches }
            if name == "calm" && *place == alarms.id() && *transition == t
                && kind.does == Does::Inhibit && kind.count == Count::Number(2)
                && reaches.is_empty()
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
        (TakeArc::new(p).count(2).named("a"),),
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
        (out.named("out"),),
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
            (lobby.named("lobby"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inhibitor(InhibitorArc::new(lobby).count(2).named("room"))
        .id();
    let mut net = b.build().unwrap();
    net.extend(inbox, [1, 2, 3]);
    assert_eq!(net.step_one().unwrap(), Some(t));
    assert_eq!(net.step_one().unwrap(), Some(t));
    assert_eq!(net.count(lobby.id()), 2);
    assert!(!net.is_enabled(t), "the lobby is full");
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
            (out.named("out"),),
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
        }
    );
    assert_eq!(
        error.to_string(),
        "the guard of transition \"T\": same_key names arc \"same\", which hands a list rather \
         than one token"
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
        "arc \"never\" of transition \"T\" has a count of 0: an inhibitor arc's count is 1 or \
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
        }
    );
    // It hands the body no token, so no arc is paired with it, on either
    // side.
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
        BuildError::SourceTransition { transition } if transition == "Spin"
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
                orders: TakeArc::new(orders).count(2),
                rates: ReadArc::new(rates).count(2),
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
    assert!(!net.is_enabled(t));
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
            (TakeArc::new(p).count(batch).named("batch"),),
            (out.named("out"),),
            |batch: Vec<Lent<u32>>| (batch.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    net.extend(p, [5, 6]);
    assert!(!net.is_enabled(t), "two, fewer than three");
    net.put(p, 7);
    assert!(net.is_enabled(t), "exactly three");
    net.put(p, 8);
    assert!(net.is_enabled(t), "more than three");
    let ids: Vec<_> = net.tokens(p.id()).map(|(id, _)| id).collect();
    net.drain_events().for_each(drop);
    assert_eq!(net.step_one().unwrap(), Some(t));
    assert_eq!(values(&net, out), [5, 6, 7], "oldest first");
    assert_eq!(values(&net, p), [8]);
    let taken = net
        .drain_events()
        .find_map(|event| match event {
            Event::Launched { tokens, .. } => Some(tokens),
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
                .count(2)
                .filter(urgent(true))
                .named("two"),),
            (done.named("done"),),
            |two: Vec<Lent<Order>>| (two.iter().map(|order| order.0).collect::<Vec<_>>(),),
        )
        .id();
    let mut net = b.build().unwrap();
    net.extend(orders, [(1, true), (2, false), (3, false)]);
    assert!(!net.is_enabled(t), "one urgent order");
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
                ReadArc::new(p).count(2).named("pair"),
            ),
            (out.named("out"),),
            |_: Lent<u32>, pair: Vec<&u32>| (*pair[0] * 10 + *pair[1],),
        )
        .id();
    let mut net = b.build().unwrap();
    net.extend(go, [0, 0]);
    net.put(p, 1);
    assert!(!net.is_enabled(t), "one, fewer than two");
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
                TakeArc::new(p).count(2).named("first"),
                TakeArc::new(p).named("then"),
                TakeArc::new(p).count(3).named("last"),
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
    assert!(!net.is_enabled(t), "five, fewer than six");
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
        (TakeArc::new(p).count(2).named("pair"),),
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
fn a_count_of_0_or_1_on_a_take_or_a_read_arc_is_refused_at_build() {
    type Declare = fn(&mut NetBuilder, PlaceRef<u32>);
    let cases: [(Declare, u32, &str); 4] = [
        (
            |b, p| {
                b.transition(
                    "T",
                    (TakeArc::new(p).count(1).named("a"),),
                    (),
                    |_: Vec<Lent<u32>>| {},
                );
            },
            1,
            "arc \"a\" of transition \"T\" has a count of 1: one token needs no count",
        ),
        (
            |b, p| {
                b.transition(
                    "T",
                    (ReadArc::new(p).count(1).named("a"),),
                    (),
                    |_: Vec<&u32>| {},
                );
            },
            1,
            "arc \"a\" of transition \"T\" has a count of 1: one token needs no count",
        ),
        (
            |b, p| {
                b.transition(
                    "T",
                    (TakeArc::new(p).count(0).named("a"),),
                    (),
                    |_: Vec<Lent<u32>>| {},
                );
            },
            0,
            "arc \"a\" of transition \"T\" has a count of 0: a take or a read arc's count, where \
             one is written, is 2 or more",
        ),
        (
            |b, p| {
                b.transition(
                    "T",
                    (ReadArc::new(p).count(3).count(0).named("a"),),
                    (),
                    |_: Vec<&u32>| {},
                );
            },
            0,
            "arc \"a\" of transition \"T\" has a count of 0: a take or a read arc's count, where \
             one is written, is 2 or more",
        ),
    ];
    for (declare, count, message) in cases {
        let mut b = NetBuilder::new();
        let p = b.place::<u32>("P");
        declare(&mut b, p);
        let error = b.build().unwrap_err();
        assert!(
            matches!(&error, BuildError::InvalidCount { transition, arc, count: c, .. }
                if transition == "T" && arc == "a" && *c == count),
            "{error:?}"
        );
        assert_eq!(error.to_string(), message);
    }
}

#[test]
fn a_weighted_read_shares_its_place_with_no_arc_but_an_inhibitor() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    b.transition(
        "T",
        (
            ReadArc::new(p).count(2).named("a"),
            TakeArc::new(p).named("b"),
        ),
        (),
        |_: Vec<&u32>, _: Lent<u32>| {},
    );
    let error = b.build().unwrap_err();
    assert!(
        matches!(&error, BuildError::ArcCannotSharePlace { kind, .. }
            if kind.does == Does::Read && kind.count == Count::Number(2)),
        "{error:?}"
    );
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
            (out.named("out"),),
            |batch: Vec<Lent<u32>>| (batch.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        )
        .id();
    let mut net = b.build().unwrap();
    net.extend(p, [1, 2]);
    assert!(!net.is_enabled(t), "two, fewer than three");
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
            (done.named("done"),),
            |urgent: Vec<Lent<Order>>| (urgent.iter().map(|order| order.0).collect::<Vec<_>>(),),
        )
        .id();
    let mut net = b.build().unwrap();
    net.extend(orders, [(1, true), (2, false), (3, false)]);
    assert!(!net.is_enabled(t), "one urgent order, fewer than two");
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
    assert!(!net.is_enabled(t), "one urgent order, fewer than two");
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

#[cfg(feature = "serde")]
#[test]
fn the_core_writes_a_weight_a_least_and_an_inhibitor_arc_as_the_definition_does() {
    use petritype::serde_json::{self, json};

    let mut b = NetBuilder::new();
    let (orders, done) = order_places(&mut b);
    let p = b.place::<u32>("P");
    b.transition(
        "T",
        (
            TakeArc::new(p).count(2).named("pair"),
            ResetArc::new(orders).at_least(3).named("all"),
        ),
        (done.named("done"),),
        |pair: Vec<Lent<u32>>, _: Vec<Lent<Order>>| (*pair[0],),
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
                   "does": "take", "count": 2}),
            json!({"arc": "input", "name": "all", "place": 0, "transition": 0,
                   "does": "take", "count": "all", "at_least": 3}),
            json!({"arc": "input", "name": "calm", "place": 0, "transition": 0,
                   "does": "inhibit", "count": 2,
                   "filter": {"function": "equal", "key": "urgent", "value": true}}),
        ]
    );
}
