//! What a reach entry states its transition function removes, as the wire
//! tells it (PROTOCOL.md §5.1): beside what it puts, `removes` for an exact
//! number, or `removes_at_least` and `removes_at_most`, a number or
//! `"any"`; none of the three where the entry states no removal, and no
//! number of what it puts where it states a removal alone. The topology
//! goes out and is read back by the protocol's own types.

use std::time::Duration;

use petritype::{Lent, Net, NetBuilder, PassOn, Reach, TakeArc};
use petritype_runner::protocol::{AtMost, Request, Topology};
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params, StatusCell};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Wakes, settle};

/// A taxi: the ports `Driver` (capacity 1), `Log` and `Seats` (capacity 4).
fn taxi() -> Net {
    let mut b = NetBuilder::new();
    let driver = b.place::<String>("Driver");
    let log = b.place::<String>("Log");
    let seats = b.place::<String>("Seats");
    for port in [driver, log, seats] {
        b.port(port);
    }
    b.capacity(driver, 1);
    b.capacity(seats, 4);
    b.seed(driver, ["Ann".to_owned()]);
    b.build().expect("a taxi")
}

/// The rank of the drawing's example: `Change shift` takes a taxi from
/// `Rank`, passing it on there, and a driver from `Depot`, its reach
/// swapping the driver (`Driver` puts 1, removes 1) and clearing up to two
/// trips from `Log`; beside them, an entry with no removal, `Seats` putting
/// up to 2.
fn rank(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let rank = b.place_nested::<Net>("Rank");
    let depot = b.place::<String>("Depot");
    b.serializable(depot);
    b.seed(rank, [taxi()]);
    b.seed(depot, ["Bo".to_owned()]);
    b.transition(
        "Change shift",
        (
            TakeArc::new(rank)
                .reaching([
                    Reach::new("Driver").count(1).removes(1),
                    Reach::new("Log").removes_at_most(2),
                    Reach::new("Seats").at_most(2),
                ])
                .named("taxi"),
            TakeArc::new(depot).named("driver"),
        ),
        (rank.named("taxi").passing_on("taxi"),),
        |taxi: Lent<Net>, driver: Lent<String>| -> Result<(PassOn<Net>,), petritype::NetError> {
            let at = taxi.place_ref::<String>("Driver").expect("a driver's seat");
            let (ann, _) = taxi.tokens(at.id()).next().expect("a driver");
            taxi.net().remove(at, ann)?;
            taxi.net().put(at, (*driver).clone())?;
            Ok((taxi.pass_on(),))
        },
    )
    .inline();
    Ok(b.build()?)
}

/// The net's topology as `get_state` tells it, with the runner loaded.
fn topology() -> Value {
    let entry = NetEntry::new("rank", rank);
    let mut owner = Owner::new(vec![entry], StatusCell::default(), Duration::from_secs(30));
    let wakes = Wakes::of(&mut owner);
    let mut next = 0;
    let mut send = |method: &str, params: Value| -> Vec<Value> {
        next += 1;
        let input = Input::Request(Request {
            id: next.to_string(),
            method: method.into(),
            params,
        });
        settle(&mut owner, &wakes, input, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    };
    let loaded = send("load", json!({"net": "rank", "threads": 1}));
    assert_eq!(
        loaded.last().unwrap()["result"]["status"],
        "loaded",
        "{loaded:?}"
    );
    let state = send("get_state", json!({}));
    state.last().unwrap()["result"]["topology"].clone()
}

/// Row 16. The topology of the drawing's example carries each entry's
/// removal in the protocol's words, and the entry with no removal carries
/// none; the removal alone carries no number of what it puts. Read back,
/// the topology keeps them.
#[test]
fn the_topology_tells_each_entry_s_removal_and_none_where_it_states_none() {
    let topology = topology();
    let taxi_arc = topology["arcs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|arc| arc["name"] == "taxi" && arc["direction"] == "in")
        .expect("the arc that takes a taxi")
        .clone();
    assert_eq!(
        taxi_arc["reaches"],
        json!([
            {"place": "Driver", "count": 1, "removes": 1},
            {"place": "Log", "removes_at_least": 0, "removes_at_most": 2},
            {"place": "Seats", "at_least": 0, "at_most": 2},
        ])
    );
    let read: Topology = serde_json::from_value(topology).expect("read back");
    let reaches = &read
        .arcs
        .iter()
        .find(|arc| arc.name == "taxi")
        .expect("the arc that takes a taxi")
        .reaches;
    let removal = |at: usize| {
        (
            reaches[at].removes,
            reaches[at].removes_at_least,
            reaches[at].removes_at_most.clone(),
        )
    };
    assert_eq!(removal(0), (Some(1), None, None));
    assert_eq!(removal(1), (None, Some(0), Some(AtMost::Number(2))));
    assert_eq!(removal(2), (None, None, None));
    assert_eq!(
        (reaches[1].count.clone(), reaches[1].at_most.clone()),
        (None, None),
        "a removal alone puts none, and says no number of it"
    );
}
