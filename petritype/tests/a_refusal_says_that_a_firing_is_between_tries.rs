//! A refusal that concerns a firing between tries says so, in its words and
//! its typed fields, and what ends the hold: it lands, fails for good or is
//! cancelled, and a launch does not end it (`rules/firing.md` 26). So does
//! what a net waits for, of the firing that holds a token or a net
//! (`rules/time.md` 20). No test waits by time: the clocks stand still, and
//! every function that ends is inline.

use std::time::Duration;

use petritype::control::Value;
use petritype::{
    Clock, FiringId, HolderState, Lent, Net, NetBuilder, NetError, PlaceId, ResetArc, Stepping,
    SubnetRef, TakeArc, Timing, Waiting,
};

use crate::support;
use support::gate::Gate;

const ENDS: &str = "until it lands, fails for good or is cancelled";

/// What a firing that waits is.
#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    Reserved,
    BetweenTries,
}

use State::{BetweenTries, Reserved};

const STATES: [State; 2] = [Reserved, BetweenTries];

impl State {
    fn words(self) -> &'static str {
        match self {
            Reserved => "reserved",
            BetweenTries => "between tries",
        }
    }

    /// The fields `reserved` and `between_tries` of a refusal.
    fn fields(self) -> (bool, bool) {
        (self == Reserved, self == BetweenTries)
    }
}

fn exposed() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    b
}

fn still() -> Clock {
    Clock::simulated(std::time::SystemTime::UNIX_EPOCH)
}

fn declined(_: Lent<u32>) -> Result<(), std::io::Error> {
    Err(std::io::Error::other("declined"))
}

/// `Work`, inline, whose firings are to be reserved, or go between tries as
/// their first try fails, or, where `both`, the one and then the other as
/// they are launched.
fn worker(state: State, both: bool) -> Net {
    let mut b = exposed();
    let work = b.place::<u32>("In");
    b.seed(work, [1, 2]);
    let take = (TakeArc::new(work).named("x"),);
    let mut work = b.transition("Work", take, (), declined);
    work.inline();
    if state == Reserved || both {
        work.waits_for_launch();
    }
    if state == BetweenTries || both {
        work.tries(2)
            .wait_between_tries(Timing::after(Duration::from_secs(60)));
    }
    if both {
        work.auto_concurrency(2);
    }
    b.build().unwrap()
}

/// How `Eat` would take the token at `Dock`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Eat {
    Takes,
    IsHandedAll,
}

/// `Eat` takes the token at `Dock`, which carries `work`, or, where `deeper`,
/// a net around it. A firing of `Stew` ends only with the test: while one is
/// in flight, the net waits for no instant of the clock.
fn dock(work: Net, deeper: bool, eat: Eat) -> (Net, PlaceId, Gate) {
    let work = if deeper {
        let mut middle = exposed();
        let seats = middle.place_nested::<Net>("Seats");
        middle.stepping(seats, Stepping::Passive);
        middle.seed(seats, [work]);
        middle.build().unwrap()
    } else {
        work
    };
    let mut b = exposed();
    b.clock(still());
    let dock = b.place_nested::<Net>("Dock");
    b.stepping(dock, Stepping::Passive);
    b.seed(dock, [work]);
    match eat {
        Eat::Takes => {
            let take = (TakeArc::new(dock).named("m"),);
            b.transition("Eat", take, (), |_: Lent<Net>| {}).inline();
        }
        Eat::IsHandedAll => {
            let every = ResetArc::new(dock)
                .filter_all("every", |ms: &[&Net]| ms.to_vec())
                .named("ms");
            b.transition("Eat", (every,), (), |_: Vec<Lent<Net>>| {})
                .inline();
        }
    }
    let pots = b.place::<u32>("Pots");
    b.seed(pots, [1]);
    let gate = Gate::new();
    let held = gate.clone();
    let take = (TakeArc::new(pots).named("x"),);
    b.transition("Stew", take, (), move |_: Lent<u32>| held.pass());
    (b.build().unwrap(), dock.id(), gate)
}

fn fire(net: &mut Net, name: &str) -> FiringId {
    let transition = net.transition_named(name).unwrap();
    net.fire(transition).unwrap().expect("named").id()
}

/// `f` in the worker's net, `deeper` or in the token at `place` itself.
fn in_worker<R>(net: &mut Net, place: PlaceId, deeper: bool, f: impl FnOnce(&mut Net) -> R) -> R {
    let token = net.tokens(place).next().unwrap().0;
    net.nested_scope(place, token, |nets| {
        let net = &mut *nets[0].1;
        if !deeper {
            return f(net);
        }
        let seats = net.place_named("Seats").unwrap();
        in_worker(net, seats, false, f)
    })
    .unwrap()
}

/// The names the library gives the worker's net and, where `deeper`, the net
/// around it.
fn names(net: &Net, place: PlaceId, deeper: bool) -> (String, Option<String>) {
    let carried = |net: &Net, place| {
        let token = net.tokens(place).next().unwrap().0;
        format!("{:?}", net.nested(place, token).unwrap()[0].1.id())
    };
    let outer = carried(net, place);
    if !deeper {
        return (outer, None);
    }
    let token = net.tokens(place).next().unwrap().0;
    let middle = net.nested(place, token).unwrap()[0].1;
    let seats = middle.place_named("Seats").unwrap();
    (carried(middle, seats), Some(outer))
}

fn eat(net: &mut Net) -> NetError {
    let eat = net.transition_named("Eat").unwrap();
    net.fire(eat).expect_err("Eat waits for a free token")
}

/// The fields of a [`NetError::CarrierBusy`].
fn busy(refused: &NetError) -> (bool, bool) {
    let NetError::CarrierBusy {
        reserved,
        between_tries,
        ..
    } = refused
    else {
        panic!("{refused:?}");
    };
    (*reserved, *between_tries)
}

#[test]
fn a_take_waits_for_a_firing_between_tries_and_says_so() {
    for deeper in [false, true] {
        let (mut net, dock, gate) = dock(worker(BetweenTries, false), deeper, Eat::Takes);
        let firing = in_worker(&mut net, dock, deeper, |work| fire(work, "Work"));
        let refused = eat(&mut net);
        let (worker, middle) = names(&net, dock, deeper);
        let inside = middle.map_or(String::new(), |net| format!(", a net inside net {net:?}"));
        let said = format!(
            "transition \"Eat\" waits for a free token: a firing of transition \"Work\" is \
             between tries in net {worker:?}{inside}, which a token it would take at place \
             \"Dock\" carries, {ENDS}, and an arc that takes passes over a token whose net, at \
             any depth, has a firing between tries, unless every token the arc takes is passed \
             on, so that the firing lands in the tree it began in, or the arc declares that it \
             cancels what is reserved. Fire it again once that firing has ended"
        );
        assert_eq!(refused.to_string(), said);
        assert_eq!(busy(&refused), (false, true));
        fire(&mut net, "Stew");
        let Some(Waiting::FreeToken(waiting)) = net.waiting() else {
            panic!("{:?}", net.waiting());
        };
        assert_eq!(waiting.words, said);
        let holder = waiting.holder.unwrap();
        assert_eq!(
            (holder.state, holder.firing),
            (HolderState::BetweenTries, firing)
        );
        gate.open();
    }
}

#[test]
fn a_reset_arc_whose_filter_is_handed_the_token_says_so_too() {
    let (mut net, dock, _gate) = dock(worker(BetweenTries, false), false, Eat::IsHandedAll);
    in_worker(&mut net, dock, false, |work| fire(work, "Work"));
    let refused = eat(&mut net);
    assert_eq!(busy(&refused), (false, true));
    let said = refused.to_string();
    assert!(said.contains("is between tries in net"), "{said}");
    assert!(said.contains(ENDS), "{said}");
    assert!(said.ends_with("once that firing has ended"), "{said}");
}

#[test]
fn the_fields_and_the_words_agree() {
    for state in STATES {
        let (mut net, dock, _gate) = dock(worker(state, false), false, Eat::Takes);
        in_worker(&mut net, dock, false, |work| fire(work, "Work"));
        let refused = eat(&mut net);
        assert_eq!(busy(&refused), state.fields(), "{state:?}");
        let said = refused.to_string();
        assert!(
            said.contains(&format!("is {} in net", state.words())),
            "{said}"
        );
        assert_eq!(said.contains(ENDS), state == BetweenTries, "{said}");
    }
}

/// `Work` waits for its launch and has two tries: one of its firings is
/// reserved, and the other between tries.
#[test]
fn of_two_firings_the_first_listed_says_what_it_is() {
    for between_first in [true, false] {
        let (mut net, dock, gate) = dock(worker(BetweenTries, true), false, Eat::Takes);
        fire(&mut net, "Stew");
        in_worker(&mut net, dock, false, |work| {
            let firings = [fire(work, "Work"), fire(work, "Work")];
            let launched = firings[usize::from(!between_first)];
            work.launch(launched, Value::None).unwrap();
        });
        let state = if between_first {
            BetweenTries
        } else {
            Reserved
        };
        let refused = eat(&mut net);
        assert_eq!(busy(&refused), state.fields(), "{refused}");
        assert!(
            matches!(net.waiting(), Some(Waiting::Launch(_))),
            "a firing reserved goes first"
        );
        in_worker(&mut net, dock, false, |work| {
            let reserved = work.transition_named("Work").unwrap();
            work.cancel(reserved).unwrap();
        });
        let Some(Waiting::FreeToken(waiting)) = net.waiting() else {
            panic!("{:?}", net.waiting());
        };
        assert_eq!(waiting.holder.unwrap().state, HolderState::BetweenTries);
        gate.open();
    }
}

/// `Enter`, whose firing is as `state` says, puts a token at a port of the
/// subnet at `Level`, whose `Other` is enabled.
fn world(state: State) -> (Net, SubnetRef) {
    let mut level = exposed();
    let port = level.place::<u32>("In");
    level.port(port);
    let spare = level.place::<u32>("Spare");
    level.seed(spare, [1]);
    let take = (TakeArc::new(spare).named("x"),);
    level
        .transition("Other", take, (), |_: Lent<u32>| {})
        .inline();
    let mut b = exposed();
    b.clock(still());
    let door = b.place::<u32>("Door");
    b.seed(door, [7]);
    let level = b.subnet_place("Level", level.build().unwrap());
    let port = b.port_of::<u32>(level, "In");
    let mut enter = b.transition(
        "Enter",
        (TakeArc::new(door).named("x"),),
        (port.named("y"),),
        |_: Lent<u32>| Err::<(u32,), _>(std::io::Error::other("declined")),
    );
    enter.inline();
    match state {
        Reserved => enter.waits_for_launch(),
        BetweenTries => enter
            .tries(2)
            .wait_between_tries(Timing::after(Duration::from_secs(60))),
    };
    (b.build().unwrap(), level)
}

#[test]
fn a_subnet_held_at_its_port_says_which_the_firing_is() {
    for state in STATES {
        let (mut net, level) = world(state);
        let port = net.port_ref::<u32>(level.id(), "In").unwrap();
        fire(&mut net, "Enter");
        let refusals = [
            net.try_put(port, 1).expect_err("a write at the port"),
            net.subnet_scope(level.id(), |_| ()).expect_err("a scope"),
        ];
        for refused in refusals {
            let NetError::SubnetHeld {
                firing,
                reserved,
                between_tries,
                ..
            } = refused
            else {
                panic!("{refused:?}");
            };
            assert_eq!((reserved, between_tries), state.fields());
            let is = match state {
                Reserved => "is reserved".to_owned(),
                BetweenTries => format!("is between tries, {ENDS}"),
            };
            assert_eq!(firing.get(), 1);
            let said = refused.to_string();
            assert!(
                said.contains(" is held still while firing 1 of transition \"Enter\" ")
                    && said.ends_with(&format!("which has an arc on one of its ports, {is}")),
                "{said}"
            );
        }
    }
}

#[test]
fn a_held_net_asked_itself_names_what_holds_it() {
    for state in STATES {
        let (mut net, level) = world(state);
        fire(&mut net, "Enter");
        let asked = net.subnet(level.id()).unwrap();
        let Some((Waiting::Held(held), _)) = net.waiting_inside(asked) else {
            panic!("{:?}", net.waiting_inside(asked));
        };
        let (holds, until) = match state {
            Reserved => (HolderState::Reserved, "until it lands or is cancelled"),
            BetweenTries => (HolderState::BetweenTries, ENDS),
        };
        assert_eq!(held.holder.state, holds);
        assert_eq!(
            held.words,
            format!(
                "the net has something enabled and is held by firing 1 of transition \"Enter\" of \
                 net \"{:?}\", {until}",
                net.id()
            )
        );
    }
}

#[test]
fn what_a_place_s_firings_hold_counts_one_between_tries() {
    let mut b = exposed();
    b.clock(still());
    let door = b.place::<u32>("In");
    b.seed(door, [1]);
    let out = b.place::<u32>("Out");
    b.capacity(out, 1);
    let take = (TakeArc::new(door).named("x"),);
    b.transition("Work", take, (out.named("y"),), |_: Lent<u32>| {
        Err::<(u32,), _>(std::io::Error::other("declined"))
    })
    .inline()
    .tries(2)
    .wait_between_tries(Timing::after(Duration::from_secs(60)));
    let mut net = b.build().unwrap();
    fire(&mut net, "Work");
    let refused = net.try_put(out, 1).expect_err("the room is held");
    let said = refused.to_string();
    assert!(
        said.contains("1 of them held by firings reserved, in flight or between tries, so it"),
        "{said}"
    );
}

/// Of a transition with one firing reserved and one between tries, the first
/// by id says what holds the subnet, in the refusal and in the answer of the
/// net held.
#[test]
fn of_two_firings_that_hold_a_subnet_the_first_says_what_it_is() {
    for between_first in [true, false] {
        let mut level = exposed();
        let port = level.place::<u32>("In");
        level.port(port);
        let spare = level.place::<u32>("Spare");
        level.seed(spare, [1]);
        let take = (TakeArc::new(spare).named("x"),);
        level.transition("Other", take, (), |_: Lent<u32>| {});
        let mut b = exposed();
        b.clock(still());
        let door = b.place::<u32>("Door");
        b.seed(door, [7, 8]);
        let level = b.subnet_place("Level", level.build().unwrap());
        let port = b.port_of::<u32>(level, "In");
        b.transition(
            "Enter",
            (TakeArc::new(door).named("x"),),
            (port.named("y"),),
            |_: Lent<u32>| Err::<(u32,), _>(std::io::Error::other("declined")),
        )
        .inline()
        .auto_concurrency(2)
        .waits_for_launch()
        .tries(2)
        .wait_between_tries(Timing::after(Duration::from_secs(60)));
        let mut net = b.build().unwrap();
        let firings = [fire(&mut net, "Enter"), fire(&mut net, "Enter")];
        let launched = firings[usize::from(!between_first)];
        net.launch(launched, Value::None).unwrap();
        let state = if between_first {
            BetweenTries
        } else {
            Reserved
        };
        let refused = net.subnet_scope(level.id(), |_| ()).expect_err("held");
        assert!(
            matches!(refused, NetError::SubnetHeld { reserved, between_tries, .. }
                if (reserved, between_tries) == state.fields()),
            "{refused:?}"
        );
        let asked = net.subnet(level.id()).unwrap();
        let Some((Waiting::Held(held), _)) = net.waiting_inside(asked) else {
            panic!("{:?}", net.waiting_inside(asked));
        };
        assert_eq!(held.holder.firing, firings[0]);
        let holds = match state {
            Reserved => HolderState::Reserved,
            BetweenTries => HolderState::BetweenTries,
        };
        assert_eq!(held.holder.state, holds);
    }
}
