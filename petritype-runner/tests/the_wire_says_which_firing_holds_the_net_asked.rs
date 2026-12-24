//! The state of a net inside that a firing around it holds, with something
//! enabled in it or a firing reserved there, says which firing (PROTOCOL.md
//! §5): `waiting` of kind `held` with no `token`, its `path` and `nested_id`
//! the net's own, its `holder` the firing, by the way to its net where that is
//! not the loaded net. The words name that net as a request addresses it. The
//! function of the firing waits at a gate.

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

/// `Work`, which takes the one token of `Jobs`, and waits for a launch where
/// `reserves`.
fn work(b: &mut NetBuilder, reserves: bool) {
    let jobs = b.place::<u32>("Jobs");
    b.seed(jobs, [1]);
    let take = (TakeArc::new(jobs).named("job"),);
    let mut work = b.transition("Work", take, (), |_: Lent<u32>| {});
    if reserves {
        work.waits_for_launch();
    }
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

/// `f` in the net the places named lead down to from `net`, each a subnet or
/// one whose first token carries one.
fn within(net: &mut Net, way: &[&str], f: &mut dyn FnMut(&mut Net)) {
    let [name, way @ ..] = way else {
        return f(net);
    };
    let place = net.place_named(name).unwrap();
    let token = net.tokens(place).next().map(|(token, _)| token);
    match token {
        None => net.subnet_scope(place, |inner| within(inner, way, f)),
        Some(token) => net.nested_scope(place, token, |nets| within(&mut *nets[0].1, way, f)),
    }
    .unwrap();
}

fn fire(net: &mut Net, name: &str) {
    let transition = net.transition_named(name).unwrap();
    net.fire(transition).unwrap().expect("named");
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
                for enabled in [true, false] {
                    names_the_firing(deep, further, (takes, reserved, held_as), enabled);
                }
            }
        }
    }
}

/// `Move`, of the loaded net or, where `deep`, of a net inside, holds the net
/// asked or, where `further`, one around it. There `Work` is `enabled`, or has
/// a firing reserved.
fn names_the_firing(
    deep: bool,
    further: bool,
    (takes, reserved, held_as): (bool, bool, &str),
    enabled: bool,
) {
    let case = format!("deep {deep}, further {further}, {held_as}, {reserved}, enabled {enabled}");
    let gate = Gate::new();
    let mut depot = exposed();
    work(&mut depot, !enabled);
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
    let town: &[&str] = if deep { &["Town"] } else { &[] };
    let yard: &[&str] = if further { &["Yard"] } else { &[] };
    let mut host = Host::new("city", net);
    if enabled {
        let before = state(&mut host, asked);
        assert_eq!(before.get("waiting"), None, "{case}");
    } else {
        let way = [town, &["Depots"], yard].concat();
        host.change(|net| within(net, &way, &mut |depot| fire(depot, "Work")));
        let before = state(&mut host, asked);
        assert_eq!(before["waiting"]["kind"], "launch", "{case}");
    }
    host.change(|net| within(net, town, &mut |city| fire(city, "Move")));
    let state = state(&mut host, asked);
    let whose = match deep {
        true => format!("the net with nested_id {holds}"),
        false => "net \"city\"".to_owned(),
    };
    let has = if enabled {
        "something enabled"
    } else {
        "a firing reserved"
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
            "the net has {has} and is held by firing 1 of transition \"Move\" of {whose}, until \
             it lands{until}"
        ),
        "path": state["path"],
        "nested_id": asked.to_string(),
        "holder": holder,
    });
    assert_eq!(state["waiting"], waiting, "{case}");
    let listed = state["transitions"]["Work"]["reserved"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(listed, usize::from(!enabled), "{case}: still listed");
    gate.open();
}
