//! The state of a net inside that a firing around it holds, with something
//! enabled in it, says which firing (PROTOCOL.md §5): `waiting` of kind `held`
//! with no `token`, its `path` and `nested_id` the net's own, its `holder` the
//! firing, by the way to its net where that is not the loaded net. The words
//! name that net as a request addresses it. The function of the firing waits
//! at a gate.

use petritype::{Lent, Net, NetBuilder, NetId, ReadArc, Stepping, TakeArc};
use petritype_runner::Host;
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::Gate;

fn exposed() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    b
}

/// `name`, which takes the one token of `Jobs`.
fn work(b: &mut NetBuilder) {
    let jobs = b.place::<u32>("Jobs");
    b.seed(jobs, [1]);
    b.transition(
        "Work",
        (TakeArc::new(jobs).named("job"),),
        (),
        |_: Lent<u32>| {},
    );
}

/// `Move`, reserved or in flight at `gate`, reads the depot in `Depots`, or,
/// where `takes`, takes it and passes it on.
fn city(depot: Net, gate: &Gate, takes: bool, reserved: bool) -> NetBuilder {
    let mut b = exposed();
    let depots = b.place_nested::<Net>("Depots");
    b.stepping(depots, Stepping::Passive);
    b.seed(depots, [depot]);
    let held = gate.clone();
    let mut moves = if takes {
        let moved = b.place_nested::<Net>("Moved");
        b.stepping(moved, Stepping::Passive);
        b.transition(
            "Move",
            (TakeArc::new(depots).named("depot"),),
            (moved.named("moved").passing_on("depot"),),
            move |depot: Lent<Net>| {
                held.pass();
                (depot.pass_on(),)
            },
        )
    } else {
        let read = (ReadArc::new(depots).named("depot"),);
        b.transition("Move", read, (), move |_: &Net| held.pass())
    };
    if reserved {
        moves.waits_for_launch();
    }
    b
}

fn state(host: &mut Host, nested_id: NetId) -> Value {
    let params = json!({"nested_id": nested_id.to_string()});
    let request = json!({"id": "q", "method": "get_state", "params": params});
    let lines = host.request(&request.to_string());
    let answer: Value = serde_json::from_str(&lines[0]).unwrap();
    assert!(answer["error"].is_null(), "{answer:#}");
    answer["result"].clone()
}

/// The first net inside `net`.
fn first(net: &Net) -> NetId {
    let (place, _) = net.places().next().unwrap();
    match net.subnet(place) {
        Some(subnet) => subnet.id(),
        None => {
            let token = net.tokens(place).next().unwrap().0;
            net.nested(place, token).unwrap()[0].1.id()
        }
    }
}

#[test]
fn the_state_of_a_net_inside_names_the_firing_and_no_token() {
    for deep in [false, true] {
        for further in [false, true] {
            for (takes, reserved, held_as) in [
                (false, false, "reads"),
                (false, true, "reads"),
                (true, false, "in_flight"),
                (true, true, "reserved"),
            ] {
                let case = format!("deep {deep}, further {further}, {held_as}, {reserved}");
                let gate = Gate::new();
                let mut depot = exposed();
                work(&mut depot);
                let mut depot = depot.build().unwrap();
                let mut asked = depot.id();
                if further {
                    let mut around = exposed();
                    around.subnet_place("Yard", depot);
                    depot = around.build().unwrap();
                    asked = first(&depot);
                }
                let mut net = city(depot, &gate, takes, reserved).build().unwrap();
                let mut holds = net.id();
                if deep {
                    let mut around = exposed();
                    around.subnet_place("Town", net);
                    net = around.build().unwrap();
                    holds = first(&net);
                }
                let mut host = Host::new("city", net);
                let before = state(&mut host, asked);
                assert_eq!(before.get("waiting"), None, "{case}");
                let moves = |net: &mut Net| {
                    let moves = net.transition_named("Move").unwrap();
                    net.fire(moves).unwrap().expect("named");
                };
                host.change(|net| match deep {
                    true => {
                        let town = net.place_named("Town").unwrap();
                        net.subnet_scope(town, moves).unwrap();
                    }
                    false => moves(net),
                });
                let state = state(&mut host, asked);
                let whose = match deep {
                    true => format!("the net with nested_id {holds}"),
                    false => "net \"city\"".to_owned(),
                };
                let until = if reserved { " or is cancelled" } else { "" };
                let mut holder = json!({"firing": 1, "transition": "Move", "state": held_as});
                if deep {
                    holder["path"] = json!([{"place": "Town"}]);
                    holder["nested_id"] = json!(holds.to_string());
                }
                let waiting = json!({
                    "kind": "held",
                    "words": format!(
                        "the net has something enabled and is held by firing 1 of transition \
                         \"Move\" of {whose}, until it lands{until}"
                    ),
                    "path": state["path"],
                    "nested_id": asked.to_string(),
                    "holder": holder,
                });
                assert_eq!(state["waiting"], waiting, "{case}");
                gate.open();
            }
        }
    }
}
