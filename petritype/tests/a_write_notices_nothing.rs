//! Only a call that launches, lands, waits or cancels lands what has
//! returned and fails what is out of time: a fire, a step, a run, a wait, a
//! catch-up, a launch of a reservation, a cancel. Every other call notices
//! nothing: a write, a load, a setting, and a lend of a net inside for any
//! of these. A firing past its real-time limit, or past its deadline on the
//! net's clock, stays in flight through them, its tokens taken; a refused
//! write changes nothing; a load is refused while the firing is in flight.
//!
//! Real time is a `ManualTime` the test moves, and the net's clock follows
//! it, so nothing sleeps; a gate holds each transition function until the
//! test opens it.

use std::time::{Duration, SystemTime};

use petritype::control::{Control, Value};
use petritype::{
    Clock, Command, Event, FailureKind, Firing, Launch, Lent, ManualTime, Net, NetBuilder,
    NetError, Outcome, PlaceRef, Stepping, SubnetRef, TakeArc, Timing, TokenId, TransitionId,
};

use crate::support;
use support::gate::Gate;

/// A launch that hands a transition function to a thread and does not wait
/// for it.
const ROOM: Launch = Launch {
    threads: std::num::NonZeroUsize::new(4),
    wait: false,
};

fn start() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// Which limit `Cook` runs out of: its real-time limit of five seconds, or its
/// deadline five seconds after its launch on the net's clock, under a
/// real-time limit of a minute.
#[derive(Clone, Copy, Debug)]
enum Limit {
    RealTime,
    Deadline,
}

impl Limit {
    const BOTH: [Limit; 2] = [Limit::RealTime, Limit::Deadline];

    fn kind(self) -> FailureKind {
        match self {
            Limit::RealTime => FailureKind::TimedOut,
            Limit::Deadline => FailureKind::DeadlinePassed,
        }
    }
}

/// The kitchen of the rule: `Orders -Cook-> Meals`.
struct Kitchen {
    net: Net,
    cook: TransitionId,
    orders: PlaceRef<u32>,
    meals: PlaceRef<u32>,
    /// A nested place holding one net, and a subnet place, for the lends;
    /// `None` in a kitchen built for a load.
    inside: Option<(PlaceRef<Net>, SubnetRef)>,
    hand: ManualTime,
    gate: Gate,
}

/// The kitchen, `Orders` holding `orders` and at most `capacity`, its
/// clock following `hand`; `Cook` runs out of `limit`, its transition
/// function held at `gate`. A parameter `burners`, a control `order` that
/// puts a 9 into `Orders`, a control `look` whose function gives no command
/// and is refused unless it finds a firing in flight, and, with `inside`, a
/// nested place `Desks` and a subnet place `Room`. Every place is
/// serializable, for a load, where the crate has serde.
fn kitchen(limit: Limit, orders: &[u32], capacity: u32, inside: bool) -> Kitchen {
    let hand = ManualTime::new(start());
    let gate = Gate::new();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()).rate(1.0).source(hand.clone()));
    b.exposed();
    let order_place = b.place::<u32>("Orders");
    let meals = b.place::<u32>("Meals");
    b.capacity(order_place, capacity);
    b.seed(order_place, orders.iter().copied());
    #[cfg(feature = "serde")]
    {
        b.serializable(order_place);
        b.serializable(meals);
    }
    b.param("burners", 2_u32);
    b.control(Control::inject("order", "Order", order_place, |_, _| 9));
    b.control(Control::button("look", "Look", |_, net| {
        if net.in_flight().len() == 1 {
            Ok(None)
        } else {
            Err("nothing in flight".to_owned())
        }
    }));
    let inside = inside.then(|| {
        let desks = b.place_nested::<Net>("Desks");
        b.seed(desks, [NetBuilder::new().build().expect("an empty net")]);
        b.stepping(desks, Stepping::Passive);
        let room = b.subnet_place("Room", NetBuilder::new().build().expect("an empty net"));
        (desks, room)
    });
    let held = gate.clone();
    let mut cook = b.transition(
        "Cook",
        (TakeArc::new(order_place).named("order"),),
        (meals.named("meal").passing_on("order"),),
        move |n: Lent<u32>| {
            held.pass();
            (n.pass_on(),)
        },
    );
    match limit {
        Limit::RealTime => {
            cook.real_time_limit(secs(5));
        }
        Limit::Deadline => {
            cook.real_time_limit(secs(60))
                .net_time_deadline(Timing::after(secs(5)));
        }
    }
    let cook = cook.id();
    Kitchen {
        net: b.build().expect("a kitchen"),
        cook,
        orders: order_place,
        meals,
        inside,
        hand,
        gate,
    }
}

/// [`kitchen`] with `Cook` launched on the oldest order, its transition
/// function started and held, and six seconds moved on: past the limit
/// `limit` names, and before any other. What the launch logged is drained.
fn overdue(limit: Limit, orders: &[u32], capacity: u32, inside: bool) -> (Kitchen, Firing) {
    let mut k = kitchen(limit, orders, capacity, inside);
    k.net.record_events(true);
    let firing = k.net.fire_with(k.cook, ROOM).unwrap().expect("named");
    k.gate.arrivals(1);
    k.hand.move_on(secs(6));
    k.net.drain_events().for_each(drop);
    (k, firing)
}

fn values(net: &Net, place: PlaceRef<u32>) -> Vec<u32> {
    net.tokens(place.id())
        .map(|(_, value)| *value.downcast_ref::<u32>().expect("a u32"))
        .collect()
}

fn ids(net: &Net, place: PlaceRef<u32>) -> Vec<TokenId> {
    net.tokens(place.id()).map(|(id, _)| id).collect()
}

/// The kinds of the `Failed` events among `events`.
fn failures(events: &[Event]) -> Vec<FailureKind> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Failed { kind, .. } => Some(*kind),
            _ => None,
        })
        .collect()
}

/// `Cook`'s firing is still in flight, as the call `name` found it: no
/// outcome, nothing failed or abandoned, no `Failed` logged since the last
/// drain, which this drains.
fn still_in_flight(k: &mut Kitchen, firing: &Firing, name: &str) {
    assert_eq!(k.net.in_flight(), [k.cook], "{name}: still in flight");
    assert!(firing.outcome().is_none(), "{name}: no outcome");
    assert_eq!(k.net.counts().failed, 0, "{name}: nothing failed");
    assert!(k.net.abandoned().is_empty(), "{name}: nothing abandoned");
    let events: Vec<Event> = k.net.drain_events().collect();
    assert!(failures(&events).is_empty(), "{name}: {events:?}");
}

/// `Cook`'s firing has failed past `limit`, its function abandoned, and
/// order 1 is back, the oldest in `Orders`.
fn failed_past(k: &Kitchen, firing: &Firing, limit: Limit, name: &str) {
    let failed = firing
        .outcome()
        .and_then(Outcome::failure)
        .unwrap_or_else(|| panic!("{name}, {limit:?}: failed, not {:?}", firing.outcome()));
    assert_eq!(failed.kind, limit.kind(), "{name}");
    assert!(k.net.in_flight().is_empty(), "{name}, {limit:?}");
    assert_eq!(k.net.abandoned().len(), 1, "{name}, {limit:?}: it runs on");
    assert_eq!(
        values(&k.net, k.orders).first(),
        Some(&1),
        "{name}, {limit:?}: order 1 back"
    );
}

// ----- the kitchen of the rule ------------------------------------------------------

/// The rule's table, row by row, for a firing past either limit, with
/// `Orders` holding at most two orders, the one `Cook` took counted while
/// it may come back. The put that follows the launch
/// leaves `Cook` in flight, `Orders` holding order 2 alone; a put refused
/// over capacity changes nothing; and the next step, wait or cancel fails
/// `Cook`, order 1 back ahead of order 2.
#[test]
fn the_kitchen_of_the_rule() {
    type Next = fn(&mut Kitchen, &Firing);
    let nexts: [(&str, Next); 6] = [
        ("step", |k, _| {
            assert!(matches!(
                k.net.step(),
                Err(NetError::FunctionStillRunning(_))
            ));
        }),
        ("wait", |k, firing| {
            let waited = k.net.wait(std::slice::from_ref(firing)).unwrap();
            assert!(!waited[0].landed());
        }),
        ("cancel_in_flight", |k, firing| {
            assert_eq!(k.net.cancel_in_flight(), std::slice::from_ref(firing));
        }),
        ("refused cancel", |k, _| {
            assert!(matches!(
                k.net.cancel(k.cook),
                Err(NetError::NotReserved(_))
            ));
        }),
        ("catch_up", |k, firing| {
            assert_eq!(k.net.catch_up().unwrap(), std::slice::from_ref(firing));
        }),
        ("fire", |k, _| {
            assert!(matches!(
                k.net.fire(k.cook),
                Err(NetError::FunctionStillRunning(_))
            ));
        }),
    ];
    for limit in Limit::BOTH {
        for (name, next) in nexts {
            let (mut k, firing) = overdue(limit, &[1], 2, false);

            // After the put: Cook in flight, Orders [2].
            let two = k
                .net
                .try_put(k.orders, 2)
                .unwrap_or_else(|refused| panic!("{limit:?}: the put goes ahead: {refused}"));
            assert_eq!(values(&k.net, k.orders), [2], "{limit:?}");
            still_in_flight(&mut k, &firing, "put");

            // The put refused over capacity: nothing changed.
            assert!(
                matches!(k.net.try_put(k.orders, 3), Err(NetError::PlaceFull { .. })),
                "{limit:?}"
            );
            assert_eq!(ids(&k.net, k.orders), [two], "{limit:?}");
            still_in_flight(&mut k, &firing, "refused put");

            // The next step, wait or cancel fails Cook, order 1 back.
            next(&mut k, &firing);
            failed_past(&k, &firing, limit, name);
            assert_eq!(values(&k.net, k.orders), [1, 2], "{name}, {limit:?}");
            assert_eq!(k.net.count(k.meals.id()), 0, "{name}, {limit:?}");
            k.gate.open();
        }
    }
}

/// A load straight after, the rule's third row: refused while `Cook` is in
/// flight, out of time or not, and nothing changed; once a cancel has
/// failed it, the load goes ahead.
#[cfg(feature = "serde")]
#[test]
fn a_load_is_refused_while_a_firing_out_of_time_is_in_flight() {
    use petritype::{CommandError, Marking};
    for limit in Limit::BOTH {
        let (mut k, firing) = overdue(limit, &[1], 2, false);
        let empty = Marking::new();
        assert!(
            matches!(
                k.net.import_marking(&empty),
                Err(CommandError::Net(NetError::InFlight { transition, .. })) if transition == k.cook
            ),
            "{limit:?}"
        );
        assert!(values(&k.net, k.orders).is_empty(), "{limit:?}");
        still_in_flight(&mut k, &firing, "load");
        k.net.cancel_in_flight();
        failed_past(&k, &firing, limit, "cancel_in_flight");
        k.net.import_marking(&empty).expect("nothing in flight");
        assert!(values(&k.net, k.orders).is_empty(), "{limit:?}: loaded");
        k.gate.open();
    }
}

// ----- every write, setting and lend ------------------------------------------------

/// Every kind of write, as the typed call, its fallible half, the erased
/// command and a press, leaves a firing out of time in flight and does what
/// it does to the net as it stands: `Cook` holds order 1, `Orders` holds 2
/// and 3. The next catch-up fails it, order 1 back first.
#[test]
fn no_write_notices_a_firing_out_of_time() {
    type Write = fn(&mut Kitchen);
    let writes: Vec<(&str, Write, &[u32])> = vec![
        (
            "put",
            |k| {
                k.net.put(k.orders, 4);
            },
            &[2, 3, 4],
        ),
        (
            "try_put",
            |k| {
                k.net.try_put(k.orders, 4).unwrap();
            },
            &[2, 3, 4],
        ),
        (
            "extend",
            |k| drop(k.net.extend(k.orders, [4, 5])),
            &[2, 3, 4, 5],
        ),
        (
            "try_extend",
            |k| drop(k.net.try_extend(k.orders, [4, 5]).unwrap()),
            &[2, 3, 4, 5],
        ),
        ("take", |k| assert_eq!(k.net.take(k.orders, 1), [2]), &[3]),
        (
            "try_take",
            |k| assert_eq!(k.net.try_take(k.orders, 2).unwrap(), [2, 3]),
            &[],
        ),
        (
            "remove",
            |k| {
                let three = ids(&k.net, k.orders)[1];
                k.net.remove(k.orders.id(), three).unwrap();
            },
            &[2],
        ),
        (
            "replace",
            |k| {
                let two = ids(&k.net, k.orders)[0];
                k.net.replace(k.orders, two, 8).unwrap();
            },
            &[8, 3],
        ),
        ("set_tokens", |k| k.net.set_tokens(k.orders, [7]), &[7]),
        (
            "try_set_tokens",
            |k| k.net.try_set_tokens(k.orders, [7]).unwrap(),
            &[7],
        ),
        (
            "apply extend",
            |k| drop(k.net.apply(Command::extend(k.orders, [4])).unwrap()),
            &[2, 3, 4],
        ),
        (
            "apply set_tokens",
            |k| drop(k.net.apply(Command::set_tokens(k.orders, [7])).unwrap()),
            &[7],
        ),
        (
            "apply remove",
            |k| {
                let two = ids(&k.net, k.orders)[0];
                drop(k.net.apply(Command::remove(k.orders, two)).unwrap());
            },
            &[3],
        ),
        (
            "apply replace",
            |k| {
                let three = ids(&k.net, k.orders)[1];
                drop(k.net.apply(Command::replace(k.orders, three, 8)).unwrap());
            },
            &[2, 8],
        ),
        (
            "press",
            |k| drop(k.net.press("order", Value::None).unwrap()),
            &[2, 3, 9],
        ),
    ];
    for limit in Limit::BOTH {
        for (name, write, after) in &writes {
            let (mut k, firing) = overdue(limit, &[1, 2, 3], 10, false);
            write(&mut k);
            assert_eq!(values(&k.net, k.orders), *after, "{name}, {limit:?}");
            still_in_flight(&mut k, &firing, name);

            assert_eq!(k.net.catch_up().unwrap(), std::slice::from_ref(&firing));
            failed_past(&k, &firing, limit, name);
            let events: Vec<Event> = k.net.drain_events().collect();
            assert_eq!(failures(&events), [limit.kind()], "{name}");
            k.gate.open();
        }
    }
}

/// A write refused while a firing is out of time changes nothing, and
/// fails nothing: a removal or a replacement of the token `Cook` took, a
/// take of more than `Orders` holds, a put over its capacity.
#[test]
fn a_refused_write_changes_nothing() {
    type Write = fn(&mut Kitchen, TokenId) -> Result<(), NetError>;
    let writes: [(&str, Write); 5] = [
        ("remove", |k, one| k.net.remove(k.orders.id(), one)),
        ("replace", |k, one| k.net.replace(k.orders, one, 8)),
        ("try_take", |k, _| k.net.try_take(k.orders, 2).map(drop)),
        ("try_put", |k, _| k.net.try_put(k.orders, 4).map(drop)),
        ("apply remove", |k, one| {
            k.net
                .apply(Command::remove(k.orders, one))
                .map(drop)
                .map_err(|refused| match refused {
                    petritype::CommandError::Net(refused) => refused,
                    other => panic!("a refusal of the net's: {other}"),
                })
        }),
    ];
    for limit in Limit::BOTH {
        for (name, write) in writes {
            let mut k = kitchen(limit, &[1, 2], 2, false);
            let one = ids(&k.net, k.orders)[0];
            k.net.record_events(true);
            let firing = k.net.fire_with(k.cook, ROOM).unwrap().expect("named");
            k.gate.arrivals(1);
            k.hand.move_on(secs(6));
            k.net.drain_events().for_each(drop);
            let before: Vec<TokenId> = ids(&k.net, k.orders);
            let counter = k.net.state_counter();

            assert!(write(&mut k, one).is_err(), "{name}, {limit:?}: refused");
            assert_eq!(ids(&k.net, k.orders), before, "{name}, {limit:?}");
            assert_eq!(k.net.state_counter(), counter, "{name}, {limit:?}");
            assert_eq!(k.net.drain_events().count(), 0, "{name}, {limit:?}");
            still_in_flight(&mut k, &firing, name);
            k.gate.open();
        }
    }
}

/// A setting notices nothing: a parameter, a switch, the clock's rate, and
/// the erased commands for the first two. Nor does a press: its function
/// reads the net as it stands, `Cook` in flight.
#[test]
fn no_setting_notices_a_firing_out_of_time() {
    type Set = fn(&mut Kitchen);
    let settings: [(&str, Set); 7] = [
        ("set_param", |k| k.net.set_param("burners", 3_u32).unwrap()),
        ("switch_off", |k| k.net.switch_off(k.cook).unwrap()),
        ("switch_on", |k| k.net.switch_on(k.cook).unwrap()),
        ("set_clock_rate", |k| k.net.set_clock_rate(2.0).unwrap()),
        ("apply set_param", |k| {
            drop(k.net.apply(Command::set_param("burners", 3_u32)).unwrap());
        }),
        ("apply switch_off", |k| {
            drop(k.net.apply(Command::switch_off(k.cook)).unwrap());
        }),
        ("press", |k| {
            k.net
                .press("look", Value::None)
                .expect("the function saw Cook in flight");
        }),
    ];
    for limit in Limit::BOTH {
        for (name, set) in settings {
            let (mut k, firing) = overdue(limit, &[1], 10, false);
            set(&mut k);
            still_in_flight(&mut k, &firing, name);
            k.net.catch_up().unwrap();
            failed_past(&k, &firing, limit, name);
            k.gate.open();
        }
    }
}

/// A lend of a net inside notices nothing of this net's firings, whatever
/// is done inside: the token's net and the subnet are written to, and
/// `Cook` stays in flight.
#[test]
fn a_lend_notices_nothing() {
    for limit in Limit::BOTH {
        let (mut k, firing) = overdue(limit, &[1], 10, true);
        let (desks, room) = k.inside.expect("nets inside");
        let (desk, _) = k.net.tokens(desks.id()).next().expect("a desk");
        k.net
            .nested_scope(desks.id(), desk, |nets| {
                assert_eq!(nets.len(), 1);
            })
            .expect("lends");
        still_in_flight(&mut k, &firing, "nested_scope");
        k.net
            .subnet_scope(room.id(), |subnet| {
                assert!(subnet.in_flight().is_empty());
            })
            .expect("lends");
        still_in_flight(&mut k, &firing, "subnet_scope");
        k.net.catch_up().unwrap();
        failed_past(&k, &firing, limit, "catch_up");
        k.gate.open();
    }
}
