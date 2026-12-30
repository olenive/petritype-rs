//! A refusal that concerns a firing between tries says so, in its words and
//! its typed fields, and what ends the hold: it lands, fails for good or is
//! cancelled, and a launch does not end it (`rules/firing.md` 26). So does
//! what a net waits for, of the firing that holds a token or a net
//! (`rules/time.md` 20). No test waits by time: the clocks stand still, and
//! every function that ends is inline.

use std::time::Duration;

use petritype::control::Value;
use petritype::{
    Clock, FailureKind, FiringId, HolderState, Lent, ManualTime, Net, NetBuilder, NetError, NetId,
    PlaceId, QuantityRef, ReadArc, ResetArc, Stepping, SubnetRef, TakeArc, Timing, TokenId,
    Waiting,
};

use crate::support;
use support::gate::{Gate, Returns};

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

// ----- a token that a firing between tries reads ---------------------------------

/// `Look` reads the token at `Dock`, twice over, its firings as `state` says;
/// `Eat` would take that token, or be handed it, as `eat` says, and `Stew` is as
/// in [`dock`].
fn quay(state: State, eat: Eat) -> (Net, PlaceId, TokenId, Gate) {
    let mut b = exposed();
    b.clock(still());
    let dock = b.place::<u32>("Dock");
    // A filter handed both takes the second, which no firing reads.
    b.seed(
        dock,
        if eat == Eat::Takes {
            vec![1]
        } else {
            vec![1, 2]
        },
    );
    let mut look = b.transition("Look", (ReadArc::new(dock).named("x"),), (), |_: &u32| {
        Err::<(), _>(std::io::Error::other("declined"))
    });
    look.inline().auto_concurrency(2);
    match state {
        Reserved => look.waits_for_launch(),
        BetweenTries => look
            .tries(2)
            .wait_between_tries(Timing::after(Duration::from_secs(60))),
    };
    match eat {
        Eat::Takes => {
            let take = (TakeArc::new(dock).named("m"),);
            b.transition("Eat", take, (), |_: Lent<u32>| {}).inline();
        }
        Eat::IsHandedAll => {
            let every = ResetArc::new(dock)
                .filter_all("the second", |ms: &[&u32]| ms[1..].to_vec())
                .named("ms");
            b.transition("Eat", (every,), (), |_: Vec<Lent<u32>>| {})
                .inline();
        }
    }
    let pots = b.place::<u32>("Pots");
    b.seed(pots, [1]);
    let gate = Gate::new();
    let held = gate.clone();
    let take = (TakeArc::new(pots).named("x"),);
    b.transition("Stew", take, (), move |_: Lent<u32>| held.pass());
    let net = b.build().unwrap();
    let token = net.tokens(dock.id()).next().unwrap().0;
    (net, dock.id(), token, gate)
}

/// A removal of a token that two firings between tries read names each, and
/// says of each that it is between tries, and what ends its hold.
#[test]
fn a_removal_of_a_token_that_such_firings_read_says_so_of_each() {
    for state in STATES {
        let (mut net, dock, token, _gate) = quay(state, Eat::Takes);
        fire(&mut net, "Look");
        fire(&mut net, "Look");
        let refused = net.remove(dock, token).expect_err("it is read");
        let told = match state {
            Reserved => format!(
                "cannot remove a token from place \"Dock\" ({dock:?}): token {token:?} is being \
                 read by the firing of transition \"Look\", until its firing lands; also, firing \
                 2 of transition \"Look\" reads token {token:?}, until it lands"
            ),
            BetweenTries => format!(
                "cannot remove a token from place \"Dock\" ({dock:?}): token {token:?} is being \
                 read by the firing of transition \"Look\", between tries, {ENDS}; also, firing 2 \
                 of transition \"Look\", between tries, reads token {token:?}, {ENDS}"
            ),
        };
        assert_eq!(refused.to_string(), told);
        let fields: Vec<bool> = refused
            .reasons()
            .map(|reason| match reason {
                NetError::BeingRead { between_tries, .. } => *between_tries,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(fields, [state == BetweenTries; 2]);
    }
}

/// So do a fire that would take the token, or whose filter would be handed it,
/// and what the net waits for.
#[test]
fn a_fire_that_waits_for_a_token_such_a_firing_reads_says_so() {
    for eats in [Eat::Takes, Eat::IsHandedAll] {
        for state in STATES {
            let (mut net, _, _, _gate) = quay(state, eats);
            fire(&mut net, "Look");
            // With no room for a third, nothing but `Eat` could fire.
            fire(&mut net, "Look");
            fire(&mut net, "Stew");
            let refused = eat(&mut net);
            let NetError::TokensBeingRead { between_tries, .. } = &refused else {
                panic!("{refused:?}")
            };
            assert_eq!(*between_tries, state == BetweenTries);
            let (what, why) = match eats {
                Eat::Takes => (
                    "a token it would take",
                    "a firing that takes a token needs it alone, and one being read is held, \
                     shared, until its firing lands",
                ),
                Eat::IsHandedAll => (
                    "a token its filter would be handed",
                    "its filter is handed every token the other arcs leave, none in use, so it \
                     waits while one is",
                ),
            };
            let words = match state {
                Reserved => format!(
                    "transition \"Eat\" waits for a free token: firing 1 of transition \"Look\" \
                     reads {what}, until it lands, and {why}. Fire it again once that firing has \
                     landed"
                ),
                BetweenTries => format!(
                    "transition \"Eat\" waits for a free token: firing 1 of transition \"Look\", \
                     between tries, reads {what}, {ENDS}, and {why}. Fire it again once that \
                     firing has ended"
                ),
            };
            assert_eq!(refused.to_string(), words);
            if state == BetweenTries {
                let Some(Waiting::FreeToken(waiting)) = net.waiting() else {
                    panic!("{:?}", net.waiting());
                };
                assert_eq!(waiting.words, words);
            }
        }
    }
}

// ----- an amount that a firing between tries reads -------------------------------

/// `Look` reads 5 of the 6 at `Vat`, its firing as `state` says; `Pour` would
/// take 3. `Vat` is the net's own, or, where `inside`, a port of a subnet, whose
/// `Look` it then is. `Stew` is as in [`dock`].
fn vat(state: State, inside: bool) -> (Net, Option<SubnetRef>, QuantityRef<i64>, Gate) {
    let look = |b: &mut NetBuilder, vat: QuantityRef<i64>| {
        let mut look = b.transition("Look", (), (), || {
            Err::<(), _>(std::io::Error::other("declined"))
        });
        look.amount_arc(vat.read(5).named("gauge")).inline();
        match state {
            Reserved => look.waits_for_launch(),
            BetweenTries => look
                .tries(2)
                .wait_between_tries(Timing::after(Duration::from_secs(60))),
        };
    };
    let mut b = exposed();
    b.clock(still());
    let (cellar, vat) = if inside {
        let mut cellar = exposed();
        let vat = cellar.quantitative_place::<i64>("Vat");
        cellar.seed_amount(vat, 6);
        cellar.port(vat);
        look(&mut cellar, vat);
        let cellar = b.subnet_place("Cellar", cellar.build().unwrap());
        (Some(cellar), b.quantitative_port_of::<i64>(cellar, "Vat"))
    } else {
        let vat = b.quantitative_place::<i64>("Vat");
        b.seed_amount(vat, 6);
        look(&mut b, vat);
        (None, vat)
    };
    b.transition("Pour", (), (), || {})
        .amount_arc(vat.take(3).named("x"))
        .inline();
    let pots = b.place::<u32>("Pots");
    b.seed(pots, [1]);
    let gate = Gate::new();
    let held = gate.clone();
    let take = (TakeArc::new(pots).named("x"),);
    b.transition("Stew", take, (), move |_: Lent<u32>| held.pass());
    (b.build().unwrap(), cellar, vat, gate)
}

/// A take that waits for the read of an amount says that the firing that reads
/// it is between tries, and so does what the net waits for.
#[test]
fn a_take_that_waits_for_an_amount_such_a_firing_reads_says_so() {
    for (state, inside) in STATES.into_iter().flat_map(|s| [(s, false), (s, true)]) {
        let (mut net, cellar, vat, _gate) = vat(state, inside);
        let look = match cellar {
            None => fire(&mut net, "Look"),
            Some(cellar) => net
                .subnet_scope(cellar.id(), |inner| fire(inner, "Look"))
                .unwrap(),
        };
        fire(&mut net, "Stew");
        let pour = net.transition_named("Pour").unwrap();
        let refused = net.fire(pour).expect_err("the amount is read");
        let NetError::AmountBeingRead { between_tries, .. } = &refused else {
            panic!("{refused:?}")
        };
        assert_eq!(*between_tries, state == BetweenTries);
        let (way, of, port) = match cellar {
            None => (String::new(), String::new(), "place \"Vat\""),
            Some(cellar) => {
                let asked = net.subnet(cellar.id()).unwrap();
                let named = format!("\"{:?}\"", asked.id());
                (
                    format!(" in net {named}, the subnet of place \"Cellar\""),
                    format!(" of net {named}"),
                    "port \"Vat\" of subnet place \"Cellar\"",
                )
            }
        };
        let said = |of: &str, after: &str, vat: &str| {
            let (stage, ends, ended) = match state {
                Reserved => (after, "until it lands", "landed"),
                BetweenTries => (", between tries,", ENDS, "ended"),
            };
            format!(
                "transition \"Pour\" waits for a read to end: firing {look} of transition \
                 \"Look\"{of}{stage} reads 5 of the 6 that {vat} holds, {ends}, so 1 may be taken \
                 and not the 3 of input arc \"x\". Fire it again once that firing has {ended}"
            )
        };
        let after = if inside { "," } else { "" };
        assert_eq!(
            refused.message_naming(None, None),
            said(&way, after, "place \"Vat\"")
        );
        let refused = net.remove_amount(vat, 3).expect_err("the amount is read");
        assert!(
            matches!(&refused, NetError::AmountBeingRead { between_tries, read_by, .. }
                if *between_tries == (state == BetweenTries) && read_by.firing == Some(look)),
            "{refused:?}"
        );
        if state == BetweenTries {
            let Some(Waiting::FreeToken(waiting)) = net.waiting() else {
                panic!("{:?}", net.waiting());
            };
            assert_eq!(waiting.words, said(&of, "", port));
        }
    }
}

// ----- a firing between tries whose last try's function runs on ------------------

/// `Look` reads the token at `Dock`, which carries a net whose `Work` is
/// enabled, or, where `takes`, takes it, and is out of time as its function
/// runs: abandoned, that runs on until `gate` opens, and the firing is between
/// tries.
fn abandoned_look(takes: bool) -> (Net, (PlaceId, TokenId, NetId), Gate, Returns) {
    let hand = ManualTime::new(std::time::SystemTime::UNIX_EPOCH);
    let mut work = exposed();
    let jobs = work.place::<u32>("In");
    work.seed(jobs, [1]);
    let take = (TakeArc::new(jobs).named("x"),);
    work.transition("Work", take, (), |_: Lent<u32>| {});
    let mut b = exposed();
    b.clock(still().source(hand.clone()));
    let dock = b.place_nested::<Net>("Dock");
    b.stepping(dock, Stepping::Passive);
    b.seed(dock, [work.build().unwrap()]);
    let gate = Gate::new();
    let held = gate.clone();
    let mut look = if takes {
        let take = (TakeArc::new(dock).named("box"),);
        b.transition("Look", take, (), move |_: Lent<Net>| held.pass())
    } else {
        let read = (ReadArc::new(dock).named("box"),);
        b.transition("Look", read, (), move |_: &Net| held.pass())
    };
    look.tries(3)
        .real_time_limit(Duration::from_secs(1))
        .wait_between_tries(Timing::after(Duration::from_secs(5)));
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    let token = net.tokens(dock.id()).next().unwrap().0;
    let inside = net.nested(dock.id(), token).unwrap()[0].1.id();
    fire(&mut net, "Look");
    gate.arrivals(1);
    hand.move_on(Duration::from_secs(2));
    net.catch_up().unwrap();
    assert_eq!(net.firings_between_tries().len(), 1);
    assert_eq!(net.abandoned().len(), 1);
    (net, (dock.id(), token, inside), gate, returns)
}

/// The token is held by both, and each refusal, and what the net inside waits
/// for, names both: the function until it returns, and the firing after that
/// too. It is one firing, and is named once.
#[test]
fn a_token_an_abandoned_function_and_its_firing_between_tries_hold_is_told_as_held_by_both() {
    let (mut net, (dock, token, inside), gate, returns) = abandoned_look(false);
    let both = |what: &str, of: &str| {
        format!(
            "the function of firing 1 of transition \"Look\"{of}, abandoned when its firing ran \
             out of time, was handed {what}, until it returns, and the firing, between tries, \
             reads it, {ENDS}"
        )
    };

    let removed = net.remove(dock, token).expect_err("it is held");
    let NetError::BeingRead {
        between_tries,
        abandoned,
        also,
        ..
    } = &removed
    else {
        panic!("{removed:?}")
    };
    assert_eq!(
        (*between_tries, *abandoned, also.len()),
        (true, Some(FailureKind::TimedOut), 0)
    );
    let why = "a firing that ran out of time, passed its deadline or was cancelled keeps every \
               token it was handed in use, those put back included, while its function, \
               abandoned, has not returned. Make the change once the function has returned and \
               that firing has ended";
    let named = format!("token {token:?}");
    assert_eq!(
        removed.to_string(),
        format!(
            "cannot remove a token from place \"Dock\" ({dock:?}): {}, and {why}",
            both(&named, "")
        )
    );
    // After another reason.
    assert_eq!(
        removed.reason_naming(true, (net.id(), None), &mut |_| String::new()),
        both("token 0", "")
    );

    let holders = net.net_held_by(inside);
    assert_eq!(holders.len(), 1);
    assert_eq!(
        (holders[0].firing.get(), holders[0].between_tries),
        (1, true)
    );
    assert_eq!(
        net.holds_net_words(holders[0].firing, inside, "net \"yard\""),
        Some(both("the token that carries the net", " of net \"yard\""))
    );

    let asked = net.nested(dock, token).unwrap()[0].1;
    let Some((Waiting::Held(held), _)) = net.waiting_inside(asked) else {
        panic!("{:?}", net.waiting_inside(asked));
    };
    assert_eq!(held.holder.state, HolderState::Keeps);
    assert_eq!(
        held.words,
        format!(
            "the net has something enabled and is held by the function of firing 1 of transition \
             \"Look\" of net \"{:?}\", abandoned when its firing ran out of time, until it \
             returns, and by the firing, between tries, {ENDS}",
            net.id()
        )
    );

    // Once the function has returned, the firing alone holds it.
    gate.open();
    returns.next();
    net.catch_up().unwrap();
    assert!(net.abandoned().is_empty());
    let removed = net.remove(dock, token).expect_err("it is held");
    assert!(
        matches!(
            removed,
            NetError::BeingRead {
                between_tries: true,
                abandoned: None,
                ..
            }
        ),
        "{removed:?}"
    );
    net.cancel_in_flight();
    net.remove(dock, token).expect("nothing holds it");
}

/// A token such a firing took is its own: the firing is named, and not the
/// function that runs on as well.
#[test]
fn a_token_such_a_firing_took_is_told_as_held_by_the_firing() {
    let (net, (_, _, inside), gate, _returns) = abandoned_look(true);
    let holders = net.net_held_by(inside);
    assert_eq!(holders.len(), 1);
    assert_eq!(
        net.holds_net_words(holders[0].firing, inside, "net \"yard\""),
        Some(format!(
            "firing 1 of transition \"Look\" of net \"yard\", between tries, has the token that \
             carries the net, {ENDS}"
        ))
    );
    gate.open();
}
