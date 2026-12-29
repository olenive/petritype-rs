//! The `kiln` conformance net (PROTOCOL.md §11) over the wire, one test
//! for each mechanic its shared recording shows, so that the replay holds
//! when the recording comes: a place's capacity and minimum, a carried
//! net's capacity and the reach that passes on in the topology; `inject` up
//! to a capacity and past it; room reserved and the second firing held
//! back by it; a minimum that a firing fills and that holds back the arcs
//! that would take below it; an arc of every token that leaves the minimum
//! behind; a full crate passed over, then room holding `Pack` back in a
//! carried net; and the controls `break_one` and `glaze_one`, a remove and
//! a replace of a pot on the shelf, the remove refused at the minimum.

use std::time::Duration;

use petritype_runner::protocol::Request;
use petritype_runner::{Input, Outgoing, Owner};
use serde_json::{Value, json};

use crate::gate;

use gate::{Wakes, settle};

use crate::nets;

// ----- the harness -----------------------------------------------------------------

/// The kiln behind an `Owner`, loaded, and the returns of its functions.
struct H {
    owner: Owner,
    wakes: Wakes,
    next: u64,
}

impl H {
    fn loaded() -> H {
        let mut owner = Owner::new(
            nets::kiln_registry(),
            Default::default(),
            Duration::from_secs(30),
        );
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            next: 0,
        };
        assert_eq!(
            h.result("load", json!({"net": "kiln", "threads": 4}))["status"],
            "loaded"
        );
        h
    }

    /// The lines of a request, and those of each transition function's
    /// return while a firing is in flight.
    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        let request = Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        });
        settle(&mut self.owner, &self.wakes, request, true)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let last = lines.last().expect("an answer");
        assert!(last.get("result").is_some(), "{last}");
        last["result"].clone()
    }

    /// A refusal, which changes nothing and tells nothing.
    fn error(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let last = lines.last().expect("an answer");
        assert!(last.get("error").is_some(), "{last}");
        assert!(
            lines[..lines.len() - 1].is_empty(),
            "a refusal changes nothing and tells nothing: {lines:?}"
        );
        last["error"].clone()
    }

    fn state(&mut self) -> Value {
        self.result("get_state", json!({}))
    }

    /// Injects pots `g1` to `gN` into `Greenware`.
    fn greenware(&mut self, pots: usize) {
        for n in 1..=pots {
            self.result(
                "inject",
                json!({"place": "Greenware", "token": {"id": format!("g{n}")}}),
            );
        }
    }

    /// Loads two pots into the kiln, reserved and launched, and fires them
    /// onto the shelf, each firing landing.
    fn load_and_fire(&mut self) {
        let reserved = self.result("fire", json!({"transition": "Load"}));
        assert_eq!(reserved["reserved"][0]["transition"], "Load", "{reserved}");
        let launched = self.result("launch", json!({"transition": "Load", "wait": true}));
        assert_eq!(launched["firings"][0]["status"], "landed", "{launched}");
        let fired = self.result("fire", json!({"transition": "Fire", "wait": true}));
        assert_eq!(fired["firings"][0]["status"], "landed", "{fired}");
    }

    /// The kiln with `pots` pots on the shelf (2, 4 or 6), and none
    /// anywhere else outside the crates.
    fn shelved(pots: usize) -> H {
        let mut h = H::loaded();
        h.greenware(pots);
        for _ in 0..pots / 2 {
            h.load_and_fire();
        }
        assert_eq!(h.state()["marking"]["places"]["Shelf"]["count"], pots);
        h
    }
}

/// The notifications among `lines` of `method`, their params.
fn told(lines: &[Value], method: &str) -> Vec<Value> {
    lines
        .iter()
        .filter(|line| line["method"] == method)
        .map(|line| line["params"].clone())
        .collect()
}

/// The last entry of `transition` in an `enabled` among `lines`.
fn enabled_entry(lines: &[Value], transition: &str) -> Option<Value> {
    told(lines, "enabled")
        .into_iter()
        .rev()
        .find_map(|params| params["transitions"].get(transition).cloned())
}

/// `[count, out, coming]` of `place` in `state`, each `null` when absent.
fn holding(state: &Value, place: &str) -> Value {
    let entry = &state["marking"]["places"][place];
    json!([entry["count"], entry.get("out"), entry.get("coming")])
}

/// The ids of the pots in `place` of `state`'s net, oldest first, read
/// from their labels.
fn pots(state: &Value, place: &str) -> Vec<String> {
    state["marking"]["places"][place]["tokens"]
        .as_array()
        .unwrap()
        .iter()
        .map(|token| {
            let label = token["label"].as_str().unwrap();
            label.split('"').nth(1).expect("a pot's id").to_owned()
        })
        .collect()
}

/// The nested id of each crate, oldest first: a crate is a net, so its one
/// net is named `""`.
fn crates(state: &Value) -> Vec<Value> {
    state["marking"]["places"]["Crates"]["tokens"]
        .as_array()
        .unwrap()
        .iter()
        .map(|token| {
            let nets = token["nets"].as_array().unwrap();
            assert_eq!(nets.len(), 1, "a crate is one net");
            assert_eq!(
                (&nets[0]["name"], &nets[0]["template"]),
                (&json!(""), &json!("crate"))
            );
            nets[0]["nested_id"].clone()
        })
        .collect()
}

/// The arcs of `transition` in `topology`, in their order there.
fn arcs_of(topology: &Value, transition: &str) -> Vec<Value> {
    topology["arcs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|arc| arc["transition"] == transition)
        .cloned()
        .collect()
}

// ----- 1. the topology -------------------------------------------------------------

/// A capacity and a port, a capacity, a minimum, a place of crates, a
/// place with no limit, a port with none, the wheel, another port with
/// none and a quantitative place, in declaration order; a crate's net, from its template, whose `Slots` holds two;
/// `Pack`'s pot, a list of 1, and its reach into a crate passing on the
/// pot; `Throw`'s batch of 2 to 3 and its arcs; and the control, a button
/// on `Shelf` with no action.
#[test]
fn the_topology_tells_a_capacity_a_minimum_a_carried_net_s_capacity_and_the_reach() {
    let mut h = H::loaded();
    let described = h.result("describe", json!({}));
    assert_eq!(
        described["nets"],
        json!([{
            "name": "kiln",
            "description": "Pots are loaded, fired, shelved and packed within their places' limits",
            "mode": "manual",
            "params": [],
        }])
    );
    let state = h.state();
    let topology = &state["topology"];
    let limits: Vec<Value> = topology["places"]
        .as_array()
        .unwrap()
        .iter()
        .map(|place| {
            json!([
                place["name"],
                place.get("capacity"),
                place.get("minimum"),
                place.get("port"),
                place.get("nested"),
                place.get("stepping"),
            ])
        })
        .collect();
    assert_eq!(
        limits,
        [
            json!(["Greenware", 6, null, true, null, null]),
            json!(["Kiln", 3, null, null, null, null]),
            json!(["Shelf", null, 2, null, null, null]),
            json!(["Crates", null, null, null, true, "inner_first"]),
            json!(["Sold", null, null, null, null, null]),
            json!(["Clay", null, null, true, null, null]),
            json!(["Wheel", null, null, null, null, null]),
            json!(["Inspectors", null, null, true, null, null]),
            json!(["Glaze", 10.0, null, true, null, null]),
        ]
    );
    let transitions: Vec<Value> = topology["transitions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| json!([t["name"], t["waits_for_launch"], t["auto_concurrency"]]))
        .collect();
    assert_eq!(
        transitions,
        [
            json!(["Load", true, 2]),
            json!(["Fire", false, 1]),
            json!(["Pack", false, 1]),
            json!(["Sell", false, 1]),
            json!(["Throw", false, 1]),
            json!(["Inspect", true, 4]),
            json!(["Thin", true, 1]),
            json!(["Thin Rechecked", true, 1]),
        ]
    );
    // `Throw` fires in batches of 2 to 3; no other transition carries the
    // fields.
    for t in topology["transitions"].as_array().unwrap() {
        let batch = json!([t.get("batch_at_least"), t.get("batch_at_most")]);
        let expected = if t["name"] == "Throw" {
            json!([2, 3])
        } else {
            json!([null, null])
        };
        assert_eq!(batch, expected, "{}", t["name"]);
    }
    assert_eq!(
        arcs_of(topology, "Throw"),
        [
            json!({"transition": "Throw", "direction": "in", "name": "lumps", "place": "Clay",
                   "does": "take", "list_of": 2}),
            json!({"transition": "Throw", "direction": "in", "name": "wheel", "place": "Wheel",
                   "does": "read"}),
            json!({"transition": "Throw", "direction": "out", "name": "thrown",
                   "place": "Greenware", "count": 1}),
        ]
    );
    assert_eq!(topology["tie_break"], "first_declared");
    // Functions of their own, on the shelf: a node and no action. Then
    // `Load`'s switch, launch and cancel.
    assert_eq!(
        topology["controls"],
        json!([
            {"name": "break_one", "label": "Break One", "kind": "button", "node": "Shelf"},
            {"name": "glaze_one", "label": "Glaze One", "kind": "button", "node": "Shelf"},
            {"name": "load_switch", "label": "Load On", "kind": "toggle", "node": "Load",
             "action": "switch", "config": {"value": true}},
            {"name": "launch_load", "label": "Launch Load", "kind": "button", "node": "Load",
             "action": "launch"},
            {"name": "cancel_load", "label": "Cancel Load", "kind": "button", "node": "Load",
             "action": "cancel"},
        ])
    );
    assert_eq!(
        arcs_of(topology, "Pack"),
        [
            json!({"transition": "Pack", "direction": "in", "name": "pot", "place": "Shelf",
                   "does": "take", "list_of": 1}),
            json!({"transition": "Pack", "direction": "in", "name": "crate", "place": "Crates",
                   "does": "take",
                   "reaches": [{"place": "Slots", "count": {"as_many_as": "pot"},
                                "passes_on": "pot"}]}),
            json!({"transition": "Pack", "direction": "out", "name": "packed", "place": "Crates",
                   "count": {"as_many_as": "crate"}, "passes_on": "crate"}),
        ]
    );
    assert_eq!(
        arcs_of(topology, "Load"),
        [
            json!({"transition": "Load", "direction": "in", "name": "pots", "place": "Greenware",
                   "does": "take", "list_of": 2}),
            json!({"transition": "Load", "direction": "out", "name": "loaded", "place": "Kiln",
                   "count": {"as_many_as": "pots"}, "passes_on": "pots"}),
        ]
    );
    for (transition, from, to, out) in [
        ("Fire", "Kiln", "Shelf", "fired"),
        ("Sell", "Shelf", "Sold", "sold"),
    ] {
        let arcs: Vec<Value> = arcs_of(topology, transition)
            .iter()
            .map(|arc| {
                json!([
                    arc["name"],
                    arc["place"],
                    arc.get("does"),
                    arc.get("list_of"),
                    arc.get("count"),
                    arc.get("at_least"),
                    arc.get("passes_on")
                ])
            })
            .collect();
        assert_eq!(
            arcs,
            [
                json!(["pots", from, "take", "all", null, 1, null]),
                json!([out, to, null, null, {"as_many_as": "pots"}, null, "pots"]),
            ],
            "{transition}"
        );
    }

    let [older, younger] = <[Value; 2]>::try_from(crates(&state)).unwrap();
    for crate_net in [&older, &younger] {
        let inner = h.result("get_state", json!({"nested_id": crate_net}));
        assert_eq!(inner["net"], "", "a token that is a net");
        assert_eq!(inner["template"], "crate");
        let places = inner["topology"]["places"].as_array().unwrap();
        assert_eq!(places.len(), 1);
        assert_eq!(
            json!([
                places[0]["name"],
                places[0]["capacity"],
                places[0].get("minimum")
            ]),
            json!(["Slots", 2, null])
        );
        assert_eq!(inner["topology"]["transitions"], json!([]));
        assert_eq!(inner["topology"]["exposed"], true, "{}", inner["topology"]);
    }
    let older = h.result("get_state", json!({"nested_id": older}));
    assert_eq!(pots(&older, "Slots"), ["s1", "s2"]);
    assert_eq!(holding(&older, "Slots"), json!([2, 0, 0]));
    let younger = h.result("get_state", json!({"nested_id": younger}));
    assert_eq!(holding(&younger, "Slots"), json!([0, 0, 0]));
}

// ----- 2. a capacity filled by inject, and refused past it --------------------------

/// `Greenware` takes six pots and refuses a seventh `place_full`, with
/// nothing changed.
#[test]
fn greenware_takes_six_pots_and_refuses_a_seventh() {
    let mut h = H::loaded();
    h.greenware(6);
    assert_eq!(holding(&h.state(), "Greenware"), json!([6, 0, 0]));
    let full = h.error(
        "inject",
        json!({"place": "Greenware", "token": {"id": "g7"}}),
    );
    assert_eq!(full["code"], "place_full");
    assert!(
        full["message"].as_str().unwrap().contains("Greenware"),
        "the library's words: {full}"
    );
    let state = h.state();
    assert_eq!(holding(&state, "Greenware"), json!([6, 0, 0]));
    assert_eq!(
        pots(&state, "Greenware"),
        ["g1", "g2", "g3", "g4", "g5", "g6"]
    );
}

// ----- 3. a reservation's room, and the second firing held back by it ---------------

/// `Load` reserved holds room for two pots in `Kiln`, told in its
/// `reserved` and in its state; `Kiln` counts them as coming and
/// `Greenware` its two as out. Load has pots and a free firing of its two,
/// but no room: held back by room, in its state and its `enabled` entry,
/// and a named `fire` is refused `not_enabled`.
#[test]
fn a_reservation_holds_room_and_holds_the_second_firing_back() {
    let mut h = H::loaded();
    h.greenware(6);
    let lines = h.send("fire", json!({"transition": "Load"}));
    let reserved = told(&lines, "reserved");
    assert_eq!(reserved.len(), 1, "{lines:?}");
    assert_eq!(
        reserved[0]["room_reserved"],
        json!([{"place": "Kiln", "room": 2}])
    );
    assert!(reserved[0].get("left_behind").is_none());
    let room = json!({"limit": "room", "arc": "loaded", "place": "Kiln"});
    let entry = enabled_entry(&lines, "Load").expect("Load's entry changed");
    assert_eq!(
        (&entry["enabling_degree"], &entry["held_back"]),
        (&json!(0), &room)
    );

    let state = h.state();
    assert_eq!(holding(&state, "Kiln"), json!([0, 0, 2]));
    assert_eq!(holding(&state, "Greenware"), json!([4, 2, 0]));
    let load = &state["transitions"]["Load"];
    assert_eq!(load["reserved"].as_array().unwrap().len(), 1, "one of two");
    assert_eq!(
        load["reserved"][0]["room_reserved"],
        json!([{"place": "Kiln", "room": 2}])
    );
    assert_eq!(
        (
            &load["enabled"],
            &load["enabling_degree"],
            &load["held_back"]
        ),
        (&json!(false), &json!(0), &room)
    );

    let refused = h.error("fire", json!({"transition": "Load"}));
    assert_eq!(refused["code"], "not_enabled");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .ends_with("no room in place \"Kiln\": it has room for 1 and the firing needs 2"),
        "{refused}"
    );
}

// ----- 4. an inject while a reservation holds pots out ------------------------------

/// Against its capacity `Greenware` counts the pots a reservation holds
/// out as well as those present: with six in, four present and two out is
/// full, and an inject is refused `place_full`; with four in, two present
/// and two out leaves room, and an inject lands.
#[test]
fn an_inject_counts_the_pots_a_reservation_holds_out() {
    let mut h = H::loaded();
    h.greenware(6);
    h.result("fire", json!({"transition": "Load"}));
    let full = h.error(
        "inject",
        json!({"place": "Greenware", "token": {"id": "g7"}}),
    );
    assert_eq!(full["code"], "place_full");
    assert_eq!(holding(&h.state(), "Greenware"), json!([4, 2, 0]));

    let mut h = H::loaded();
    h.greenware(4);
    h.result("fire", json!({"transition": "Load"}));
    assert_eq!(holding(&h.state(), "Greenware"), json!([2, 2, 0]));
    for n in 5..=6 {
        h.result(
            "inject",
            json!({"place": "Greenware", "token": {"id": format!("g{n}")}}),
        );
    }
    assert_eq!(holding(&h.state(), "Greenware"), json!([4, 2, 0]));
    let full = h.error(
        "inject",
        json!({"place": "Greenware", "token": {"id": "g7"}}),
    );
    assert_eq!(full["code"], "place_full");
}

// ----- 5. the reservation launched and landed ---------------------------------------

/// The launch tells no room again, and the landing frees it: `Kiln` holds
/// the two pots and nothing coming, and `Load`, with four pots left, is
/// still held back by room, one free and two needed.
#[test]
fn the_launch_lands_and_room_still_holds_load_back() {
    let mut h = H::loaded();
    h.greenware(6);
    h.result("fire", json!({"transition": "Load"}));
    let lines = h.send("launch", json!({"transition": "Load", "wait": true}));
    let launched = told(&lines, "launched");
    assert!(
        launched[0].get("room_reserved").is_none(),
        "told at its reservation"
    );
    let landed = told(&lines, "landed");
    assert_eq!(landed.len(), 1, "{lines:?}");
    let produced: Vec<Value> = landed[0]["produced"]
        .as_array()
        .unwrap()
        .iter()
        .map(|pot| json!([pot["arc"], pot["place"]]))
        .collect();
    assert_eq!(
        produced,
        [json!(["loaded", "Kiln"]), json!(["loaded", "Kiln"])]
    );

    let state = h.state();
    assert_eq!(holding(&state, "Kiln"), json!([2, 0, 0]));
    assert_eq!(pots(&state, "Kiln"), ["g1", "g2"]);
    assert_eq!(holding(&state, "Greenware"), json!([4, 0, 0]));
    assert_eq!(
        state["transitions"]["Load"]["held_back"],
        json!({"limit": "room", "arc": "loaded", "place": "Kiln"})
    );
    let refused = h.error("fire", json!({"transition": "Load"}));
    assert_eq!(refused["code"], "not_enabled");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .ends_with("no room in place \"Kiln\": it has room for 1 and the firing needs 2"),
        "{refused}"
    );
}

// ----- 6. a minimum filled by a firing, holding back the arcs that take -------------

/// `Fire` puts two pots into the empty `Shelf`, below its minimum, which
/// fills it. With two on the shelf and none above the minimum, `Pack` and
/// `Sell` have pots and are held back by the minimum, told in the state and
/// in their `enabled` entries, and a named `fire` of each is refused.
/// While the shelf was empty they lacked pots, which is no limit.
#[test]
fn fire_fills_the_shelf_and_its_minimum_holds_pack_and_sell_back() {
    let mut h = H::loaded();
    h.greenware(2);
    h.result("fire", json!({"transition": "Load"}));
    h.result("launch", json!({"transition": "Load", "wait": true}));
    let state = h.state();
    for transition in ["Pack", "Sell"] {
        assert!(
            state["transitions"][transition].get("held_back").is_none(),
            "{transition} lacks pots: {}",
            state["transitions"][transition]
        );
    }

    let lines = h.send("fire", json!({"transition": "Fire", "wait": true}));
    let landed = told(&lines, "landed");
    assert_eq!(landed.len(), 1, "{lines:?}");
    assert_eq!(landed[0]["produced"].as_array().unwrap().len(), 2);
    let minimum = |arc: &str| json!({"limit": "minimum", "arc": arc, "place": "Shelf"});
    for (transition, arc) in [("Pack", "pot"), ("Sell", "pots")] {
        let entry = enabled_entry(&lines, transition).expect("its entry changed");
        assert_eq!(
            (&entry["enabling_degree"], &entry["held_back"]),
            (&json!(0), &minimum(arc)),
            "{transition}"
        );
    }
    let state = h.state();
    assert_eq!(holding(&state, "Shelf"), json!([2, null, null]));
    assert_eq!(pots(&state, "Shelf"), ["g1", "g2"]);
    for (transition, arc) in [("Pack", "pot"), ("Sell", "pots")] {
        let entry = &state["transitions"][transition];
        assert_eq!(
            (&entry["enabled"], &entry["held_back"]),
            (&json!(false), &minimum(arc)),
            "{transition}"
        );
        let refused = h.error("fire", json!({"transition": transition}));
        assert_eq!(refused["code"], "not_enabled", "{transition}");
        assert!(
            refused["message"]
                .as_str()
                .unwrap()
                .ends_with("place \"Shelf\" keeps 2: 2 are present and the firing would take 1"),
            "{refused}"
        );
    }
}

// ----- 7. an arc of every token that leaves the minimum behind ----------------------

/// With four pots on the shelf, `Sell` takes the two oldest and leaves two,
/// the minimum: told at its launch as `left_behind`, limit `minimum`. Then
/// it is held back by the minimum.
#[test]
fn sell_takes_all_but_the_minimum_and_says_what_it_left() {
    let mut h = H::shelved(4);
    let lines = h.send("fire", json!({"transition": "Sell", "wait": true}));
    let launched = told(&lines, "launched");
    assert_eq!(
        launched[0]["left_behind"],
        json!([{"arc": "pots", "left": 2, "place": "Shelf", "limit": "minimum"}])
    );
    assert!(
        launched[0].get("room_reserved").is_none(),
        "Sold has no capacity"
    );
    let took: Vec<Value> = launched[0]["tokens"]
        .as_array()
        .unwrap()
        .iter()
        .map(|token| json!([token["arc"], token["place"]]))
        .collect();
    assert_eq!(took, [json!(["pots", "Shelf"]), json!(["pots", "Shelf"])]);
    assert_eq!(told(&lines, "landed").len(), 1);
    let state = h.state();
    assert_eq!(pots(&state, "Sold"), ["g1", "g2"]);
    assert_eq!(pots(&state, "Shelf"), ["g3", "g4"]);
    assert_eq!(
        state["transitions"]["Sell"]["held_back"],
        json!({"limit": "minimum", "arc": "pots", "place": "Shelf"})
    );
}

// ----- 8. a full crate passed over; room held in a carried net ----------------------

/// The older crate's `Slots` is full, so `Pack` passes it over and takes
/// the younger, whose room it reserves at its launch, named by its net's
/// nested id; the pot lands in the younger crate, which goes back to its
/// place with its id and position. Once the younger is full too, `Pack`
/// has a pot above the minimum and a crate, but no room: held back naming a
/// crate's `Slots` by nested id, and a named `fire` is refused.
#[test]
fn pack_passes_over_a_full_crate_and_is_then_held_back_by_room_in_one() {
    let mut h = H::shelved(6);
    let state = h.state();
    let [older, younger] = <[Value; 2]>::try_from(crates(&state)).unwrap();
    let crate_ids: Vec<Value> = state["marking"]["places"]["Crates"]["tokens"]
        .as_array()
        .unwrap()
        .iter()
        .map(|token| token["id"].clone())
        .collect();

    for (n, pot) in [(1, "g1"), (2, "g2")] {
        let lines = h.send("fire", json!({"transition": "Pack", "wait": true}));
        let launched = told(&lines, "launched");
        assert_eq!(
            launched[0]["room_reserved"],
            json!([{"place": "Slots", "nested_id": younger, "room": 1}]),
            "pack {n}"
        );
        let took: Vec<Value> = launched[0]["tokens"]
            .as_array()
            .unwrap()
            .iter()
            .map(|token| json!([token["arc"], token["place"], token["id"]]))
            .collect();
        assert_eq!(
            took[1],
            json!(["crate", "Crates", crate_ids[1]]),
            "the younger crate, pack {n}"
        );
        let landed = told(&lines, "landed");
        assert_eq!(landed.len(), 1, "{lines:?}");
        assert_eq!(
            landed[0]["produced"][0]["id"], crate_ids[1],
            "passed on, its id kept"
        );
        let inner = h.result("get_state", json!({"nested_id": younger}));
        assert_eq!(pots(&inner, "Slots").last().unwrap(), pot, "pack {n}");
        assert_eq!(inner["marking"]["places"]["Slots"]["coming"], 0);
    }

    let state = h.state();
    assert_eq!(crates(&state), [older.clone(), younger.clone()], "in place");
    assert_eq!(pots(&state, "Shelf"), ["g3", "g4", "g5", "g6"]);
    // The first crate the search tried names the place, the older.
    assert_eq!(
        state["transitions"]["Pack"]["held_back"],
        json!({"limit": "room", "arc": "crate", "place": "Slots", "nested_id": older})
    );
    let refused = h.error("fire", json!({"transition": "Pack"}));
    assert_eq!(refused["code"], "not_enabled");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .ends_with("it has room for 0 and the firing needs 1"),
        "{refused}"
    );
    assert!(
        refused["message"].as_str().unwrap().contains("\"Slots\""),
        "{refused}"
    );
}

/// `Pack`'s `enabled` entry turns to held back by room as the second pack
/// lands, naming the older crate's `Slots`.
#[test]
fn the_landing_that_fills_the_last_crate_tells_pack_held_back() {
    let mut h = H::shelved(6);
    let [older, _] = <[Value; 2]>::try_from(crates(&h.state())).unwrap();
    h.result("fire", json!({"transition": "Pack", "wait": true}));
    let lines = h.send("fire", json!({"transition": "Pack", "wait": true}));
    assert_eq!(
        enabled_entry(&lines, "Pack").expect("Pack's entry changed")["held_back"],
        json!({"limit": "room", "arc": "crate", "place": "Slots", "nested_id": older})
    );
}

// ----- 9. the controls --------------------------------------------------------------

/// A press of `break_one` with the shelf above its minimum removes its
/// oldest pot, one `removed`, which fires nothing; the other pots keep
/// their ids.
#[test]
fn break_one_removes_the_oldest_pot_above_the_minimum() {
    let mut h = H::shelved(4);
    let before: Vec<Value> = h.state()["marking"]["places"]["Shelf"]["tokens"]
        .as_array()
        .unwrap()
        .iter()
        .map(|token| token["id"].clone())
        .collect();
    let lines = h.send("press", json!({"control": "break_one"}));
    let removed: Vec<Value> = told(&lines, "removed")
        .iter()
        .map(|params| json!([params["place"], params["id"]]))
        .collect();
    assert_eq!(removed, [json!(["Shelf", before[0]])], "{lines:?}");
    assert!(told(&lines, "added").is_empty(), "{lines:?}");
    assert!(told(&lines, "launched").is_empty() && told(&lines, "reserved").is_empty());
    let answer = &lines.last().unwrap()["result"];
    assert_eq!(answer["status"], "pressed", "{answer}");
    assert!(answer.get("firings").is_none() && answer.get("reserved").is_none());
    assert_eq!(lines.len(), 1 + 1, "nothing else is told: {lines:?}");
    let state = h.state();
    assert_eq!(pots(&state, "Shelf"), ["g2", "g3", "g4"]);
    let after: Vec<Value> = state["marking"]["places"]["Shelf"]["tokens"]
        .as_array()
        .unwrap()
        .iter()
        .map(|token| token["id"].clone())
        .collect();
    assert_eq!(after, before[1..], "the others keep their ids");
}

/// A press of `break_one` with the shelf at its minimum is refused
/// `below_minimum`, as the same remove from the program is, the shelf
/// unchanged and nothing told.
#[test]
fn break_one_at_the_minimum_is_refused_below_minimum() {
    let mut h = H::shelved(2);
    let refused = h.error("press", json!({"control": "break_one"}));
    assert_eq!(refused["code"], "below_minimum", "{refused}");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .ends_with("keeps 2, and it would be left with 1 of the 2 present"),
        "the net's words: {refused}"
    );
    assert_eq!(pots(&h.state(), "Shelf"), ["g1", "g2"]);
}

/// A press of `break_one` with no pot on the shelf gives nothing to do:
/// `nothing`, with the one fixed reason, and nothing told.
#[test]
fn break_one_on_an_empty_shelf_does_nothing() {
    let mut h = H::loaded();
    let lines = h.send("press", json!({"control": "break_one"}));
    assert_eq!(lines.len(), 1, "nothing told: {lines:?}");
    assert_eq!(
        lines[0]["result"],
        json!({"status": "nothing", "reason": "break_one has nothing to do",
               "marking_stamp": 0, "running": false, "running_stamp": 0})
    );
}

/// A press of `glaze_one` glazes the oldest pot not glazed, on a shelf at
/// its minimum too: one `mutated`, the pot keeping its id. Once every pot
/// is glazed, and on an empty shelf, it has nothing to do.
#[test]
fn glaze_one_glazes_the_oldest_pot_not_glazed_in_place() {
    let mut h = H::shelved(2);
    let before = h.state()["marking"]["places"]["Shelf"]["tokens"].clone();
    let lines = h.send("press", json!({"control": "glaze_one"}));
    let mutated = told(&lines, "mutated");
    assert_eq!(mutated.len(), 1, "{lines:?}");
    assert_eq!(
        json!([mutated[0]["place"], mutated[0]["id"]]),
        json!(["Shelf", before[0]["id"]]),
        "the oldest, its id kept"
    );
    assert!(told(&lines, "removed").is_empty() && told(&lines, "added").is_empty());
    assert_eq!(lines.last().unwrap()["result"]["status"], "pressed");
    assert_eq!(lines.len(), 1 + 1, "nothing else is told: {lines:?}");
    assert_eq!(pots(&h.state(), "Shelf"), ["g1-glazed", "g2"]);

    h.result("press", json!({"control": "glaze_one"}));
    let state = h.state();
    assert_eq!(pots(&state, "Shelf"), ["g1-glazed", "g2-glazed"]);
    let ids = |tokens: &Value| -> Vec<Value> {
        tokens
            .as_array()
            .unwrap()
            .iter()
            .map(|token| token["id"].clone())
            .collect()
    };
    assert_eq!(
        ids(&state["marking"]["places"]["Shelf"]["tokens"]),
        ids(&before)
    );
    assert_eq!(
        h.result("press", json!({"control": "glaze_one"})),
        json!({"status": "nothing", "reason": "glaze_one has nothing to do",
               "marking_stamp": state["marking_stamp"], "running": false, "running_stamp": 0})
    );

    let mut h = H::loaded();
    assert_eq!(
        h.result("press", json!({"control": "glaze_one"}))["status"],
        "nothing"
    );
}

/// A `failed` lists what its firing's `reserved` listed of the tokens it put
/// back (PROTOCOL.md §13.4), whatever filter the connection has set since:
/// one that hides the place they go back to, or, for a reservation made
/// under it, one that shows it.
#[test]
fn a_cancelled_reservation_puts_back_what_it_listed_whatever_filter_was_set_since() {
    let ids = |told: &Value| -> Vec<Value> {
        let listed = told.as_array().expect("a list");
        listed.iter().map(|token| token["id"].clone()).collect()
    };
    let mut h = H::loaded();
    h.greenware(2);
    let load = json!({"transition": "Load"});
    let listed = ids(&told(&h.send("fire", load.clone()), "reserved")[0]["tokens"]);
    assert_eq!(listed.len(), 2);
    h.result("set_filter", json!({"places": ["Sold"]}));
    let cancelled = h.send("cancel", load.clone());
    assert_eq!(ids(&told(&cancelled, "failed")[0]["put_back"]), listed);

    h.result("set_filter", json!({"places": ["Sold"]}));
    let unlisted = h.send("fire", load.clone());
    assert_eq!(told(&unlisted, "reserved")[0]["tokens"], json!([]));
    h.result("set_filter", json!({"places": ["Greenware"]}));
    let cancelled = h.send("cancel", load);
    assert_eq!(told(&cancelled, "failed")[0]["put_back"], json!([]));
}
