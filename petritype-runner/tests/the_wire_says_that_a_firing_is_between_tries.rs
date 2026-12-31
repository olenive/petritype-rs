//! What concerns a firing between tries says so on the wire (PROTOCOL.md §5,
//! §6.3; `rules/firing.md` 26): the `holder` of a `waiting` is of `state`
//! `between_tries`, and a request refused for such a firing says in its
//! `message` that it is between tries, and until when it holds what it took.
//! The clocks stand still, and the functions on a thread, those of `Stew` and of
//! one `Look`, are at a gate.

use std::time::Duration;

use petritype::control::Control;
use petritype::{Clock, Lent, ManualTime, Net, NetBuilder, ReadArc, TakeArc, Timing};
use petritype_runner::protocol::{Request, Waiting, WaitingHolderState};
use petritype_runner::{Input, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

use crate::gate;

use gate::Gate;

const ENDS: &str = "until it lands, fails for good or is cancelled";

fn exposed() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    b
}

fn minute() -> Timing {
    Timing::after(Duration::from_secs(60))
}

/// The runner with the net that `build` makes loaded.
fn loaded(build: impl Fn() -> Net + Send + Sync + 'static) -> Owner {
    let entry = NetEntry::new("harbour", move |_: &Params| Ok(build()));
    let mut owner = Owner::new(vec![entry], Default::default(), Duration::from_secs(30));
    answer(&mut owner, "load", json!({"net": "harbour", "threads": 4}));
    owner
}

/// The `result` or the `error` of `method`.
fn answer(owner: &mut Owner, method: &str, params: Value) -> Value {
    let request = Request {
        id: "q".to_owned(),
        method: method.to_owned(),
        params,
    };
    let lines = owner.handle(Input::Request(request));
    let mut answers = lines.into_iter().filter_map(|line| match line {
        Outgoing::Line(line) => Some(serde_json::from_str::<Value>(&line).unwrap()),
        Outgoing::Exit => None,
    });
    let answer = answers.find(|line| line["id"] == "q").expect("answered");
    if answer["error"].is_null() {
        answer["result"].clone()
    } else {
        answer["error"].clone()
    }
}

/// The holder a state's `waiting` names, between tries, as this crate reads
/// it back too.
fn holder(state: &Value) -> Value {
    let waiting = &state["waiting"];
    let words = waiting["words"].as_str().unwrap();
    assert!(words.contains(ENDS), "{words}");
    let read: Waiting = serde_json::from_value(waiting.clone()).unwrap();
    assert_eq!(read.holder.unwrap().state, WaitingHolderState::BetweenTries);
    waiting["holder"].clone()
}

/// `Eat` would take the token at `Dock`, whose net's `Work` is between tries.
#[test]
fn a_token_whose_net_has_a_firing_between_tries() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut owner = loaded(move || {
        let mut net = harbour(&held);
        net.had_its_turn();
        net
    });
    let state = answer(&mut owner, "get_state", json!({}));
    let inside = &state["marking"]["places"]["Dock"]["tokens"][0]["nets"][0]["nested_id"];
    // The net's choice, which is the net inside's turn.
    answer(&mut owner, "fire", json!({}));
    // In flight, it leaves the net nothing to wait for on the clock.
    answer(&mut owner, "fire", json!({"transition": "Stew"}));
    let state_now = answer(&mut owner, "get_state", json!({}));
    let holder = holder(&state_now);
    assert_eq!(
        (
            &holder["state"],
            &holder["transition"],
            &holder["nested_id"]
        ),
        (&json!("between_tries"), &json!("Work"), inside)
    );
    let refused = answer(&mut owner, "fire", json!({"transition": "Eat"}));
    assert_eq!(refused["code"], "carrier_busy");
    let nested_id = inside.as_str().unwrap();
    for said in [&state_now["waiting"]["words"], &refused["message"]] {
        let said = said.as_str().unwrap();
        assert!(
            said.contains(&format!(
                "a firing of transition \"Work\" is between tries in the net with nested_id \
                 {nested_id}, which a token it would take at place \"Dock\" carries, {ENDS}, and "
            )),
            "{said}"
        );
        assert!(
            said.contains("Fire it again once that firing has ended"),
            "{said}"
        );
    }
    gate.open();
}

fn harbour(gate: &Gate) -> Net {
    let mut work = exposed();
    let jobs = work.place::<u32>("In");
    work.seed(jobs, [1]);
    let take = (TakeArc::new(jobs).named("x"),);
    work.transition("Work", take, (), |_: Lent<u32>| {
        Err::<(), _>(std::io::Error::other("declined"))
    })
    .inline()
    .tries(2)
    .wait_between_tries(minute());
    let mut b = exposed();
    b.clock(Clock::simulated(std::time::SystemTime::UNIX_EPOCH));
    let dock = b.place_nested::<Net>("Dock");
    b.seed(dock, [work.build().unwrap()]);
    let take = (TakeArc::new(dock).named("m"),);
    b.transition("Eat", take, (), |_: Lent<Net>| {}).inline();
    let pots = b.place::<u32>("Pots");
    b.seed(pots, [1]);
    let held = gate.clone();
    let take = (TakeArc::new(pots).named("x"),);
    b.transition("Stew", take, (), move |_: Lent<u32>| held.pass());
    b.build().unwrap()
}

/// `Enter`, between tries, has an arc on a port of the subnet at `Level`: the
/// subnet's state, a request made of it, an inject and a press at that port.
#[test]
fn a_subnet_held_by_a_firing_between_tries() {
    let mut owner = loaded(street);
    answer(&mut owner, "fire", json!({"transition": "Enter"}));
    let path = json!([{"place": "Level"}]);

    let state = answer(&mut owner, "get_state", json!({"path": path}));
    assert_eq!(state["waiting"]["kind"], "held");
    let holder = holder(&state);
    assert_eq!(
        holder,
        json!({"firing": 1, "transition": "Enter", "state": "between_tries"})
    );
    let refusals = [
        ("launch", json!({"path": path, "transition": "Other"})),
        (
            "inject",
            json!({"place": "Level", "port": "In", "token": 1}),
        ),
        ("press", json!({"control": "add"})),
    ];
    for (method, params) in refusals {
        let refused = answer(&mut owner, method, params);
        assert_eq!(refused["code"], "held_by_firing", "{method}: {refused}");
        let said = refused["message"].as_str().unwrap();
        assert!(
            said.contains(&format!(
                "the subnet of place \"Level\" is held still while firing 1 of transition \
                 \"Enter\", which has an arc on one of its ports, is between tries, {ENDS}; the change can be made \
                 once that firing has ended"
            )),
            "{method}: {said}"
        );
    }
}

/// `Level`, whose `Other` is enabled, and `Enter`, which puts a token at its
/// port and declines each try; and `add`, which puts one there too.
fn street() -> Net {
    let mut level = exposed();
    let port = level.place::<u32>("In");
    level.port(port);
    level.serializable(port);
    let spare = level.place::<u32>("Spare");
    level.seed(spare, [1]);
    let take = (TakeArc::new(spare).named("x"),);
    level
        .transition("Other", take, (), |_: Lent<u32>| {})
        .inline();
    let mut b = exposed();
    b.clock(Clock::simulated(std::time::SystemTime::UNIX_EPOCH));
    let door = b.place::<u32>("Door");
    b.seed(door, [7]);
    let level = b.subnet_place("Level", level.build().unwrap());
    let port = b.port_of::<u32>(level, "In");
    b.transition(
        "Enter",
        (TakeArc::new(door).named("x"),),
        (port.named("y"),),
        |_: Lent<u32>| Err::<(u32,), _>(std::io::Error::other("declined")),
    )
    .inline()
    .tries(2)
    .wait_between_tries(minute());
    b.control(Control::inject("add", "Add", port, |_, _| 9));
    b.build().unwrap()
}

/// `Look`, between tries, reads the token at `Dock`, twice over: an inject into
/// the net the token carries says so of each firing that holds that net.
#[test]
fn a_net_whose_token_firings_between_tries_read() {
    let mut owner = loaded(|| {
        let mut work = exposed();
        let port = work.place::<u32>("In");
        work.serializable(port);
        let mut b = exposed();
        b.clock(Clock::simulated(std::time::SystemTime::UNIX_EPOCH));
        let dock = b.place_nested::<Net>("Dock");
        b.seed(dock, [work.build().unwrap()]);
        let read = (ReadArc::new(dock).named("x"),);
        b.transition("Look", read, (), |_: &Net| {
            Err::<(), _>(std::io::Error::other("declined"))
        })
        .inline()
        .auto_concurrency(2)
        .tries(2)
        .wait_between_tries(minute());
        b.build().unwrap()
    });
    let state = answer(&mut owner, "get_state", json!({}));
    let inside = &state["marking"]["places"]["Dock"]["tokens"][0]["nets"][0]["nested_id"];
    let inside = inside.as_str().unwrap();
    let inject = json!({"nested_id": inside, "place": "In", "token": 1});

    answer(&mut owner, "fire", json!({"transition": "Look"}));
    let alone = format!(
        "an inject into the net with nested_id {inside} is refused: firing 1 of \"Look\", between \
         tries, holds it, {ENDS}; the change can be made once that firing has ended"
    );
    let refused = answer(&mut owner, "inject", inject.clone());
    assert_eq!(refused["code"], "held_by_firing");
    assert_eq!(refused["message"], alone);

    answer(&mut owner, "fire", json!({"transition": "Look"}));
    let refused = answer(&mut owner, "inject", inject);
    assert_eq!(
        refused["message"],
        format!(
            "{alone}; also, firing 2 of transition \"Look\" of net \"harbour\", between tries, \
             reads the token that carries the net, {ENDS}"
        )
    );
}

/// `Look`'s try is out of time and its function, abandoned, runs on: an inject
/// into the net that the token it reads carries is refused for both, the
/// function and the firing between tries, which is one firing. With another
/// firing before it, `Glance`, which reads the token too, it is named after it.
#[test]
fn a_net_that_a_firing_between_tries_and_its_abandoned_function_hold() {
    for beside in [false, true] {
        let gate = Gate::new();
        let hand = ManualTime::new(std::time::SystemTime::UNIX_EPOCH);
        let (held, source) = (gate.clone(), hand.clone());
        let mut owner = loaded(move || {
            let mut work = exposed();
            let port = work.place::<u32>("In");
            work.serializable(port);
            let mut b = exposed();
            let still = Clock::simulated(std::time::SystemTime::UNIX_EPOCH);
            b.clock(still.source(source.clone()));
            let dock = b.place_nested::<Net>("Dock");
            b.seed(dock, [work.build().unwrap()]);
            let read = (ReadArc::new(dock).named("x"),);
            b.transition("Glance", read, (), |_: &Net| {
                Err::<(), _>(std::io::Error::other("declined"))
            })
            .inline()
            .tries(2)
            .wait_between_tries(minute());
            let held = held.clone();
            let read = (ReadArc::new(dock).named("x"),);
            b.transition("Look", read, (), move |_: &Net| held.pass())
                .real_time_limit(Duration::from_secs(1))
                .tries(2)
                .wait_between_tries(minute());
            b.build().unwrap()
        });
        let state = answer(&mut owner, "get_state", json!({}));
        let inside = &state["marking"]["places"]["Dock"]["tokens"][0]["nets"][0]["nested_id"];
        let inside = inside.as_str().unwrap();
        if beside {
            answer(&mut owner, "fire", json!({"transition": "Glance"}));
        }
        answer(&mut owner, "fire", json!({"transition": "Look"}));
        gate.arrivals(1);
        hand.move_on(Duration::from_secs(2));
        owner.handle(Input::Tick);
        let inject = json!({"nested_id": inside, "place": "In", "token": 1});
        let refused = answer(&mut owner, "inject", inject);
        assert_eq!(refused["code"], "held_by_firing");
        let start = format!("an inject into the net with nested_id {inside} is refused: ");
        let told = if beside {
            format!(
                "firing 1 of \"Glance\", between tries, holds it, {ENDS}; the change can be made \
                 once that firing has ended; also, the function of firing 2 of transition \
                 \"Look\" of net \"harbour\", abandoned when its firing ran out of time, was \
                 handed the token that carries the net, until it returns, and the firing, between \
                 tries, reads it, {ENDS}"
            )
        } else {
            format!(
                "firing 1 of \"Look\", between tries, and its abandoned function hold it, the \
                 function until it returns, and the firing {ENDS}; the change can be made once \
                 the function has returned and that firing has ended"
            )
        };
        assert_eq!(refused["message"], format!("{start}{told}"));
        // A request that names every holder at once.
        let launch = json!({"nested_id": inside, "transition": "Work"});
        let refused = answer(&mut owner, "launch", launch);
        assert_eq!(refused["code"], "held_by_firing");
        if beside {
            let said = refused["message"].as_str().unwrap();
            assert!(
                said.ends_with(
                    "firing 1 of \"Glance\", between tries, and firing 2 of \"Look\", between \
                     tries, and its abandoned function hold it; the change can be made once each \
                     firing that holds it has ended and each abandoned function has returned"
                ),
                "{said}"
            );
        }
        gate.open();
    }
}
