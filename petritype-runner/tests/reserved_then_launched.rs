//! A firing reserved, then launched on request, as the wire tells it
//! (PROTOCOL.md §5, §6.3, §6.6, §7): the topology says which transitions
//! wait for their launch; a reservation is told `reserved`, listed in its
//! transition's state apart from the firings in flight, counted among four
//! counts, held as a firing holds, and listed under `reserved` in the
//! answer of the `fire` or `step` that made it, which never waits for it;
//! `launch` and a press of a launch control launch it, its `launched`
//! telling no tokens and the value it was handed; a run with only
//! reservations left says it waits for a launch; and a reset ends a
//! reservation as a cancelled firing. A reservation of a switched-off
//! transition is not launched; `cancel` and a press of a cancel control end
//! one reservation as cancelled. Every transition function that must still
//! run when the test looks is held at a gate; none sleeps.

use std::time::{Duration, SystemTime};

use petritype::control::{Control, ControlKind};
use petritype::{Clock, Lent, ManualTime, Net, NetBuilder, ReadArc, TakeArc, Timing};
use petritype_runner::protocol::Request;
use petritype_runner::{
    Host, Hosting, InFlightNow, Input, LoadError, NetEntry, Outgoing, Owner, ParamSpec, Params,
    StatusCell,
};
use serde_json::{Value, json};

use crate::gate;

use gate::{Gate, Wakes, settle};

/// `Go` waits for its launch: it takes a car from `Queue` and reads the
/// `Light`, and its transition function runs inline, so that it lands
/// within the call that launches it. `Plain` takes from `Waiting`, its
/// function held at the gate on a thread of its own. `Slow` waits for its
/// launch too, takes from `Spare`, and its function runs on a thread, held
/// at the gate. The controls: `go` launches `Go`, a button; `go_with`
/// launches it with a text; and `fire_go` fires it.
fn crossing(_: &Params, gate: &Gate) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let queue = b.place::<u32>("Queue");
    b.serializable(queue);
    let light = b.place::<u32>("Light");
    let done = b.place::<u32>("Done");
    let waiting = b.place::<u32>("Waiting");
    let spare = b.place::<u32>("Spare");
    b.seed(queue, [7, 9]);
    b.seed(light, [1]);
    b.seed(waiting, [3]);
    b.seed(spare, [5]);
    let go = b
        .transition(
            "Go",
            (
                TakeArc::new(queue).named("car"),
                ReadArc::new(light).named("light"),
            ),
            (done.named("done").passing_on("car"),),
            |car: Lent<u32>, _: &u32| (car.pass_on(),),
        )
        .waits_for_launch()
        .inline()
        .id();
    let held = gate.clone();
    b.transition(
        "Plain",
        (TakeArc::new(waiting).named("w"),),
        (),
        move |_: Lent<u32>| held.pass(),
    );
    let held = gate.clone();
    b.transition(
        "Slow",
        (TakeArc::new(spare).named("s"),),
        (),
        move |_: Lent<u32>| held.pass(),
    )
    .waits_for_launch();
    b.control(Control::launch("go", "Go", go));
    b.control(
        Control::launch("go_with", "Go with", go)
            .with_kind(ControlKind::Text { placeholder: None })
            .expect("a launch control of any kind"),
    );
    b.control(Control::fire("fire_go", "Fire Go", go));
    Ok(b.build()?)
}

/// `Go` alone, waiting for its launch, with one car: what a run meets.
fn lone(_: &Params, _: &Gate) -> Result<Net, LoadError> {
    Ok(lone_net())
}

fn lone_net() -> Net {
    let mut b = NetBuilder::new();
    let queue = b.place::<u32>("Queue");
    let done = b.place::<u32>("Done");
    b.seed(queue, [7]);
    b.transition(
        "Go",
        (TakeArc::new(queue).named("car"),),
        (done.named("done").passing_on("car"),),
        |car: Lent<u32>| (car.pass_on(),),
    )
    .waits_for_launch()
    .inline();
    b.build().expect("the net builds")
}

/// `Depot` holds a bare net, the cabin, whose `Sit` waits for its launch;
/// the depot has no transition of its own, so an unnamed `fire` takes its
/// turn inside.
fn depot(_: &Params, _: &Gate) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let door = b.place::<u32>("Door");
    let seats = b.place::<u32>("Seats");
    b.seed(door, [1]);
    b.transition(
        "Sit",
        (TakeArc::new(door).named("p"),),
        (seats.named("seat").passing_on("p"),),
        |p: Lent<u32>| (p.pass_on(),),
    )
    .waits_for_launch()
    .inline();
    let cabin = b.build()?;
    let mut b = NetBuilder::new();
    let depot = b.place_nested::<Net>("Depot");
    b.seed(depot, [cabin]);
    Ok(b.build()?)
}

/// `Yard` holds a bare net with the port `In`; `Tow`, which waits for its
/// launch, takes it.
fn yard(_: &Params, _: &Gate) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    b.serializable(inbox);
    b.port(inbox);
    let bay = b.build()?;
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    let towed = b.place_nested::<Net>("Towed");
    b.seed(yard, [bay]);
    b.transition(
        "Tow",
        (TakeArc::new(yard).named("bay"),),
        (towed.named("towed").passing_on("bay"),),
        |bay: Lent<Net>| (bay.pass_on(),),
    )
    .waits_for_launch()
    .inline();
    b.exposed();
    Ok(b.build()?)
}

/// `Hold` is a subnet place whose subnet's port `Bay` holds a crate;
/// `Unload`, which waits for its launch, takes it from there.
fn dock(_: &Params, _: &Gate) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let bay = b.place::<u32>("Bay");
    b.port(bay);
    b.seed(bay, [4]);
    let hold = b.build()?;
    let mut b = NetBuilder::new();
    let hold = b.subnet_place("Hold", hold);
    let bay = b.port_of::<u32>(hold, "Bay");
    let quay = b.place::<u32>("Quay");
    b.transition(
        "Unload",
        (TakeArc::new(bay).named("crate"),),
        (quay.named("quay").passing_on("crate"),),
        |c: Lent<u32>| (c.pass_on(),),
    )
    .waits_for_launch()
    .inline();
    Ok(b.build()?)
}

/// `Lounge` is a subnet place whose subnet's `Rest`, which waits for its
/// launch, takes a guest from its `Sofa`, its transition function on a
/// thread of its own; the net around has no transition, so an unnamed
/// `fire` takes its turn inside.
fn lounge(_: &Params, _: &Gate) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let sofa = b.place::<u32>("Sofa");
    let rested = b.place::<u32>("Rested");
    b.seed(sofa, [1]);
    b.transition(
        "Rest",
        (TakeArc::new(sofa).named("guest"),),
        (rested.named("rested").passing_on("guest"),),
        |guest: Lent<u32>| (guest.pass_on(),),
    )
    .waits_for_launch();
    let lounge = b.build()?;
    let mut b = NetBuilder::new();
    b.subnet_place("Lounge", lounge);
    Ok(b.build()?)
}

/// `Lounge` as in [`lounge`], beside `Plain`, which takes from the port
/// `Waiting`, empty until a token is injected, two firings at once, each
/// transition function held at the gate on a thread of its own.
fn parlour(_: &Params, gate: &Gate) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let sofa = b.place::<u32>("Sofa");
    let rested = b.place::<u32>("Rested");
    b.seed(sofa, [1]);
    b.transition(
        "Rest",
        (TakeArc::new(sofa).named("guest"),),
        (rested.named("rested").passing_on("guest"),),
        |guest: Lent<u32>| (guest.pass_on(),),
    )
    .waits_for_launch();
    let lounge = b.build()?;
    let mut b = NetBuilder::new();
    b.subnet_place("Lounge", lounge);
    let waiting = b.place::<u32>("Waiting");
    b.serializable(waiting);
    b.port(waiting);
    let held = gate.clone();
    b.transition(
        "Plain",
        (TakeArc::new(waiting).named("w"),),
        (),
        move |_: Lent<u32>| held.pass(),
    )
    .auto_concurrency(2);
    Ok(b.build()?)
}

/// What builds a net here, its functions held at the gate it is handed.
type Factory = fn(&Params, &Gate) -> Result<Net, LoadError>;

struct H {
    owner: Owner,
    wakes: Wakes,
    gate: Gate,
    status: StatusCell,
    next: u64,
}

impl H {
    /// The net `factory` builds, loaded as `name` with `threads` threads.
    fn with(name: &'static str, factory: Factory, threads: u64) -> H {
        H::hosting(name, factory, threads, Hosting::Manual)
    }

    fn hosting(name: &'static str, factory: Factory, threads: u64, hosting: Hosting) -> H {
        H::loading(
            name,
            factory,
            json!({"net": name, "threads": threads}),
            hosting,
        )
    }

    /// The net `factory` builds from the load parameters `params`, loaded
    /// as `name` with four threads.
    fn with_params(name: &'static str, factory: Factory, params: Value) -> H {
        let load = json!({"net": name, "params": params, "threads": 4});
        H::loading(name, factory, load, Hosting::Manual)
    }

    /// The net `factory` builds, loaded by the `load` request `load`, whose
    /// parameters the entry declares.
    fn loading(name: &'static str, factory: Factory, load: Value, hosting: Hosting) -> H {
        let gate = Gate::new();
        let held = gate.clone();
        let declared = [("depth", "u64"), ("reads", "bool"), ("reserved", "bool")];
        let entry = declared
            .into_iter()
            .filter(|(param, _)| load["params"].get(param).is_some())
            .fold(
                NetEntry::new(name, move |params: &Params| factory(params, &held)),
                |entry, (param, type_name)| entry.param(ParamSpec::new(param, type_name)),
            )
            .hosting(hosting);
        let status = StatusCell::default();
        let mut owner = Owner::new(vec![entry], status.clone(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            gate,
            status,
            next: 0,
        };
        let lines = h.send("load", load);
        assert_eq!(
            lines.last().unwrap()["result"]["status"],
            "loaded",
            "{lines:?}"
        );
        h
    }

    fn crossing() -> H {
        H::with("crossing", crossing, 4)
    }

    /// Every line the request causes, as written.
    fn raw(&mut self, method: &str, params: Value) -> Vec<String> {
        self.next += 1;
        let input = Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        });
        settle(&mut self.owner, &self.wakes, input, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(line),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.raw(method, params)
            .iter()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let last = lines.last().expect("an answer");
        assert!(last.get("result").is_some(), "{last}");
        last["result"].clone()
    }

    fn error(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let last = lines.last().expect("an answer");
        assert!(last.get("error").is_some(), "{last}");
        last["error"].clone()
    }

    fn state(&mut self) -> Value {
        self.result("get_state", json!({}))
    }

    /// Lets the functions held at the gate go, and feeds the `calls`
    /// returns.
    fn let_go(&mut self, calls: usize) -> Vec<Value> {
        self.wakes.all_taken();
        self.gate.open();
        self.land(calls)
    }

    /// Lets one transition function held at the gate, or the next to come,
    /// through, and feeds its return.
    fn let_one(&mut self) -> Vec<Value> {
        self.wakes.all_taken();
        self.gate.let_one();
        self.land(1)
    }

    /// Feeds the next `calls` returns.
    fn land(&mut self, calls: usize) -> Vec<Value> {
        self.wakes.take(calls);
        settle(&mut self.owner, &self.wakes, Input::Returned, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn status(&self) -> InFlightNow {
        self.status.lock().unwrap().clone()
    }
}

/// `value` with each `reserved_at` and `launched_at` checked to be a time
/// and masked.
fn timeless(mut value: Value) -> Value {
    match &mut value {
        Value::Object(fields) => {
            for (key, field) in fields.iter_mut() {
                if key == "reserved_at" || key == "launched_at" {
                    assert!(field.is_string(), "a time: {field}");
                    *field = json!("<time>");
                } else {
                    *field = timeless(field.take());
                }
            }
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                *item = timeless(item.take());
            }
        }
        _ => {}
    }
    value
}

/// The notifications among `lines` of `method`, their params.
fn told(lines: &[Value], method: &str) -> Vec<Value> {
    lines
        .iter()
        .filter(|line| line["method"] == method)
        .map(|line| line["params"].clone())
        .collect()
}

/// The raw line of `method` among `lines`, the first.
fn raw_of<'a>(lines: &'a [String], method: &str) -> &'a str {
    lines
        .iter()
        .find(|line| line.starts_with(&format!("{{\"method\":\"{method}\"")))
        .unwrap_or_else(|| panic!("a {method} among {lines:?}"))
}

/// The id of the first token of `place` in `state`.
fn first_token(state: &Value, place: &str) -> String {
    state["marking"]["places"][place]["tokens"][0]["id"]
        .as_str()
        .expect("a token")
        .to_owned()
}

// ----- H1: the topology ------------------------------------------------------

/// Every transition says whether it waits for its launch, written for each;
/// a launch control is told with its action `launch` and its transition.
#[test]
fn the_topology_says_which_transitions_wait_for_their_launch() {
    let mut h = H::crossing();
    let lines = h.raw("get_state", json!({}));
    let state: Value = serde_json::from_str(&lines[0]).unwrap();
    let waits: Vec<(String, Value)> = state["result"]["topology"]["transitions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                t["name"].as_str().unwrap().to_owned(),
                t["waits_for_launch"].clone(),
            )
        })
        .collect();
    assert_eq!(
        waits,
        [
            ("Go".to_owned(), json!(true)),
            ("Plain".to_owned(), json!(false)),
            ("Slow".to_owned(), json!(true)),
        ]
    );
    let launch_controls: Vec<Value> = state["result"]["topology"]["controls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| json!([c["name"], c["action"], c["node"]]))
        .collect();
    assert_eq!(
        launch_controls,
        [
            json!(["go", "launch", "Go"]),
            json!(["go_with", "launch", "Go"]),
            json!(["fire_go", "fire", "Go"])
        ]
    );
}

// ----- H2, H3, H4: a reservation told, listed and counted ---------------------

/// A `fire` of a transition that waits for its launch reserves it: told as
/// `reserved`, shaped as a `launched` with `reserved_at`, raising the
/// stamp by one; listed in its transition's state under `reserved`,
/// beside `in_flight`, which lists the launched alone; a token it reads
/// says it holds it; and counted as reserved and not launched, four counts
/// in the state and the progress alike.
#[test]
fn a_reservation_is_told_listed_before_the_firings_in_flight_and_counted() {
    let mut h = H::crossing();
    let before = h.state();
    let car = first_token(&before, "Queue");
    let light = first_token(&before, "Light");
    let stamp = before["marking_stamp"].as_u64().unwrap();
    let lines = h.raw("fire", json!({"transition": "Go"}));
    let reserved = raw_of(&lines, "reserved");
    let at = reserved.find("\"reserved_at\":").expect("a time");
    assert_eq!(
        &reserved[..at],
        r#"{"method":"reserved","params":{"firing":1,"transition":"Go","#
    );
    assert!(
        reserved.ends_with(&format!(
            r#","tokens":[{{"arc":"car","place":"Queue","id":"{car}","does":"take"}},{{"arc":"light","place":"Light","id":"{light}","does":"read"}}],"marking_stamp":{},"running":false,"running_stamp":0}}}}"#,
            stamp + 1
        )),
        "{reserved}"
    );
    assert!(
        lines.iter().all(|line| !line.contains("\"launched\"")),
        "nothing is launched: {lines:?}"
    );

    let state = timeless(h.state());
    assert_eq!(state["marking_stamp"], stamp + 1);
    assert_eq!(
        state["transitions"]["Go"]["reserved"],
        json!([{"firing": 1, "reserved_at": "<time>", "tokens": [
            {"arc": "car", "place": "Queue", "does": "take", "id": car, "label": "7"},
            {"arc": "light", "place": "Light", "does": "read", "id": light, "label": "1",
             "held_by": [{"firing": 1, "transition": "Go", "reserved": true}]}]}])
    );
    assert_eq!(state["transitions"]["Go"]["in_flight"], json!([]));
    assert_eq!(
        state["marking"]["places"]["Light"]["tokens"][0]["held_by"],
        json!([{"firing": 1, "transition": "Go", "reserved": true}]),
        "a reserved firing holds what it reads, and says it is reserved"
    );
    assert_eq!(
        state["marking"]["places"]["Queue"]["count"], 1,
        "the car it took is in no place"
    );
    assert_eq!(
        state["transitions"]["Go"]["counts"],
        json!({"reserved": 1, "launched": 0, "landed": 0, "failed": 0})
    );
    assert_eq!(
        state["progress"]["counts"],
        json!({"reserved": 1, "launched": 0, "landed": 0, "failed": 0})
    );
}

/// A transition that waits for its launch is reserved without a thread, so
/// it never waits for one: with the only thread taken, it is not told
/// waiting for a thread, a `fire` reserves it, and its launch is refused
/// for the thread, leaving the reservation standing, until a thread is
/// free.
#[test]
fn a_reservation_takes_no_thread_and_its_launch_waits_for_one() {
    let mut h = H::with("crossing", crossing, 1);
    let lines = h.send("fire", json!({"transition": "Plain"}));
    assert_eq!(
        lines.last().unwrap()["result"]["firings"],
        json!([{"firing": 1, "transition": "Plain"}])
    );
    let enabled = told(&lines, "enabled");
    assert!(!enabled.is_empty(), "the threads in use changed: {lines:?}");
    assert!(
        enabled
            .iter()
            .all(|each| each["transitions"].get("Slow").is_none()),
        "Slow's entry is unchanged, not waiting for a thread: {enabled:?}"
    );
    let state = h.state();
    assert_eq!(state["transitions"]["Slow"]["firable"], true);
    assert_eq!(
        state["transitions"]["Slow"]["waiting_for_thread"], false,
        "a reservation takes no thread"
    );
    let slow = h.result("fire", json!({"transition": "Slow"}));
    assert_eq!(
        slow["reserved"],
        json!([{"firing": 2, "transition": "Slow"}])
    );
    let refused = h.error("launch", json!({"transition": "Slow"}));
    assert_eq!(refused["code"], "waiting_for_thread", "{refused}");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .starts_with("launching \"Slow\" is refused: "),
        "{refused}"
    );
    let state = h.state();
    assert_eq!(
        state["transitions"]["Slow"]["reserved"][0]["firing"], 2,
        "the reservation stands"
    );
    h.let_one();
    let launched = h.result("launch", json!({"firing": 2}));
    assert_eq!(
        launched["firings"],
        json!([{"firing": 2, "transition": "Slow"}])
    );
    let state = h.state();
    assert_eq!(state["transitions"]["Slow"]["reserved"], json!([]));
    assert_eq!(
        state["transitions"]["Slow"]["in_flight"][0]["firing"], 2,
        "launched, its function held at the gate"
    );
    h.let_one();
}

/// A reservation that takes from a port of a subnet changes the subnet
/// too, and its `reserved` says so as a `launched` would, the port beside
/// its subnet place; the launch, which takes nothing, changes neither.
#[test]
fn a_reservation_at_a_port_carries_the_subnet_s_stamp() {
    let mut h = H::with("dock", dock, 4);
    let lines = h.send("fire", json!({"transition": "Unload"}));
    let reserved = told(&lines, "reserved");
    assert_eq!(reserved.len(), 1, "{lines:?}");
    assert_eq!(reserved[0]["tokens"][0]["place"], "Hold");
    assert_eq!(reserved[0]["tokens"][0]["port"], "Bay");
    assert_eq!(reserved[0]["subnet_marking_stamps"], json!({"Hold": 1}));
    let lines = h.send("launch", json!({"transition": "Unload"}));
    let launched = told(&lines, "launched");
    assert!(
        launched[0].get("subnet_marking_stamps").is_none(),
        "{launched:?}"
    );
}

// ----- H5, H4: the launch -----------------------------------------------------

/// `launch` names the transition, for its oldest reservation, and is
/// answered at launch as a named `fire` is; its `launched` tells no tokens,
/// since its `reserved` told them, and carries no `launch_value` when none
/// was handed. An inline transition function lands within the launch, so
/// its answer carries its end. The log names what the reservation took.
#[test]
fn a_launch_is_answered_as_a_named_fire_and_its_launched_tells_no_tokens() {
    let mut h = H::crossing();
    let car = first_token(&h.state(), "Queue");
    h.send("fire", json!({"transition": "Go"}));
    let stamp = h.state()["marking_stamp"].as_u64().unwrap();
    let lines = h.raw("launch", json!({"transition": "Go"}));
    let launched = raw_of(&lines, "launched");
    let at = launched.find("\"launched_at\":").expect("a time");
    assert_eq!(
        &launched[..at],
        r#"{"method":"launched","params":{"firing":1,"transition":"Go","#
    );
    assert!(
        launched.ends_with(&format!(
            r#"Z","marking_stamp":{},"running":false,"running_stamp":0}}}}"#,
            stamp + 1
        )),
        "no tokens, no launch_value, the stamp raised by one: {launched}"
    );
    let values: Vec<Value> = lines
        .iter()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(told(&values, "landed").len(), 1, "inline: it lands within");
    assert_eq!(
        values.last().unwrap()["result"],
        json!({"firings": [{"firing": 1, "transition": "Go", "status": "landed",
                            "produced": [{"arc": "done", "place": "Done", "id": car, "label": "7"}]}],
               "marking_stamp": stamp + 2, "running": false, "running_stamp": 0})
    );
    let log = h.result("get_log", json!({}));
    let entry = &log["entries"][0];
    assert_eq!(
        json!([
            entry["firing"],
            entry["transition"],
            entry["consumed"],
            entry["produced"]
        ]),
        json!([1, "Go", [{"arc": "car", "place": "Queue", "id": car}],
               [{"arc": "done", "place": "Done", "id": car}]]),
        "its log entry names what its reservation took"
    );
    let launched: Value = serde_json::from_str(launched).unwrap();
    assert_eq!(entry["started_at"], launched["params"]["launched_at"]);
    let state = h.state();
    assert_eq!(
        state["transitions"]["Go"]["counts"],
        json!({"reserved": 1, "launched": 1, "landed": 1, "failed": 0})
    );
}

/// A launch hands over a boolean, a number or a text, which its `launched`
/// carries as `launch_value`, a whole number without a fraction, and
/// `false`, `0` and `""` as themselves; a launch names a firing by its id
/// as well as a transition.
#[test]
fn a_launch_value_is_carried_by_the_launched() {
    for (value, written) in [
        (json!(true), "true"),
        (json!(false), "false"),
        (json!(2.5), "2.5"),
        (json!(3), "3"),
        (json!(3.0), "3"),
        (json!(0), "0"),
        (json!(-4), "-4"),
        (json!("left"), r#""left""#),
        (json!(""), r#""""#),
    ] {
        let mut h = H::crossing();
        let fired = h.result("fire", json!({"transition": "Go"}));
        let firing = fired["reserved"][0]["firing"].clone();
        let lines = h.raw("launch", json!({"firing": firing, "value": value}));
        let launched = raw_of(&lines, "launched");
        assert!(
            launched.contains(&format!(r#"Z","launch_value":{written},"marking_stamp""#)),
            "{launched}"
        );
    }
    let mut h = H::crossing();
    h.send("fire", json!({"transition": "Go"}));
    let lines = h.raw("launch", json!({"transition": "Go", "value": null}));
    assert!(
        !raw_of(&lines, "launched").contains("launch_value"),
        "a null is none"
    );
}

/// A launch names exactly one of a transition and a firing, and hands a
/// value of no other kind than a boolean, a number or a text, or none;
/// else `invalid_params`, and nothing changes. So is an address of the
/// wrong shape, as for `inject`: a path and a nested id both, or a nested
/// id that is not a string.
#[test]
fn a_launch_of_the_wrong_shape_is_invalid_params_and_changes_nothing() {
    let mut h = H::crossing();
    h.send("fire", json!({"transition": "Go"}));
    let stamp = h.state()["marking_stamp"].clone();
    for params in [
        json!({}),
        json!({"transition": "Go", "firing": 1}),
        json!({"transition": 7}),
        json!({"firing": -1}),
        json!({"firing": "1"}),
        json!({"transition": "Go", "value": [1]}),
        json!({"transition": "Go", "value": {"a": 1}}),
        json!({"transition": "Go", "wait": "yes"}),
        json!({"transition": "Go", "nested_id": 3}),
        json!({"transition": "Go", "path": [], "nested_id": "3"}),
    ] {
        let refused = h.error("launch", params.clone());
        assert_eq!(refused["code"], "invalid_params", "{params}: {refused}");
    }
    let state = h.state();
    assert_eq!(state["marking_stamp"], stamp, "nothing changed");
    assert_eq!(state["transitions"]["Go"]["reserved"][0]["firing"], 1);
}

/// A launch or a cancel that names a firing numbered below 1, or by no
/// whole number, is `invalid_params` and says what a firing's id is, and
/// the reservation stands (PROTOCOL.md §6.3).
#[test]
fn a_firing_numbered_below_1_is_invalid_params() {
    let mut h = H::crossing();
    h.send("fire", json!({"transition": "Go"}));
    for method in ["launch", "cancel"] {
        for (firing, says) in [
            (json!(0), "a whole number of 1 or more, not 0"),
            (json!(-1), "a whole number of 1 or more, not -1"),
            (json!("1"), "a whole number, not \"1\""),
            (json!(1.5), "a whole number, not 1.5"),
            (json!(true), "a whole number, not true"),
        ] {
            let refused = h.error(method, json!({"firing": firing}));
            assert_eq!(
                (&refused["code"], &refused["message"]),
                (
                    &json!("invalid_params"),
                    &json!(format!("\"firing\" is a firing's id, {says}"))
                ),
                "{method}"
            );
        }
    }
    assert_eq!(h.state()["transitions"]["Go"]["reserved"][0]["firing"], 1);
}

/// A launch of nothing reserved is `not_reserved`, naming the net and the
/// transition or the firing: a transition that does not wait for its
/// launch, one that waits with nothing reserved, and a firing that is not
/// reserved, one in flight or ended among them. An unknown transition is
/// `unknown_transition`, as a `fire` refuses it.
#[test]
fn a_launch_of_nothing_reserved_is_not_reserved() {
    let mut h = H::crossing();
    let refused = |h: &mut H, params: Value| -> (String, String) {
        let error = h.error("launch", params);
        (
            error["code"].as_str().unwrap().to_owned(),
            error["message"].as_str().unwrap().to_owned(),
        )
    };
    assert_eq!(
        refused(&mut h, json!({"transition": "Plain"})),
        (
            "not_reserved".to_owned(),
            "launching \"Plain\" is refused: transition \"Plain\" of net \"crossing\" does not \
             wait for its launch; its firings launch as they are chosen"
                .to_owned()
        )
    );
    assert_eq!(
        refused(&mut h, json!({"transition": "Go"})),
        (
            "not_reserved".to_owned(),
            "launching \"Go\" is refused: transition \"Go\" of net \"crossing\" has no firing \
             reserved; a launch launches a firing that waits for it"
                .to_owned()
        )
    );
    assert_eq!(
        refused(&mut h, json!({"firing": 9})),
        (
            "not_reserved".to_owned(),
            "launching firing 9 is refused: firing 9 of net \"crossing\" is not reserved; a \
             launch launches a firing that waits for it"
                .to_owned()
        )
    );
    assert_eq!(
        refused(&mut h, json!({"transition": "Stop"})),
        (
            "unknown_transition".to_owned(),
            "launching \"Stop\" is refused: the net has no transition \"Stop\"".to_owned()
        )
    );
    h.send("fire", json!({"transition": "Go"}));
    h.send("launch", json!({"firing": 1}));
    let (code, _) = refused(&mut h, json!({"firing": 1}));
    assert_eq!(code, "not_reserved", "a firing that has landed");
}

// ----- H6: a fire's or a step's answer ----------------------------------------

/// A `fire` or `step` answer lists what it reserved under `reserved`,
/// shaped as `firings`' entries, and leaves the key out when it reserved
/// nothing; a `wait` waits on what was launched alone, so a call that only
/// reserved is answered at once.
#[test]
fn a_fire_or_step_answer_lists_its_reservations_apart_and_never_waits_for_them() {
    let mut h = H::crossing();
    let waited = h.result("fire", json!({"transition": "Go", "wait": true}));
    assert_eq!(
        waited,
        json!({"firings": [], "reserved": [{"firing": 1, "transition": "Go"}],
               "marking_stamp": 1, "running": false, "running_stamp": 0}),
        "answered at once"
    );

    let mut h = H::crossing();
    let unnamed = h.result("fire", json!({}));
    assert_eq!(
        unnamed,
        json!({"firings": [], "reserved": [{"firing": 1, "transition": "Go"}],
               "marking_stamp": 1, "running": false, "running_stamp": 0}),
        "the net's choice, the first declared, reserved"
    );

    let mut h = H::crossing();
    let plain = h.result("fire", json!({"transition": "Plain"}));
    assert_eq!(
        plain,
        json!({"firings": [{"firing": 1, "transition": "Plain"}], "marking_stamp": 1,
               "running": false, "running_stamp": 0}),
        "no reservation, no key"
    );
    h.let_go(1);

    let mut h = H::crossing();
    let step = h.result("step", json!({}));
    assert_eq!(
        step,
        json!({"firings": [{"firing": 2, "transition": "Plain"}],
               "reserved": [{"firing": 1, "transition": "Go"}, {"firing": 3, "transition": "Slow"}],
               "marking_stamp": 3, "running": false, "running_stamp": 0})
    );
    h.let_go(1);
}

/// A `step` that waits answers once what it launched has ended, and a
/// firing it reserved and that was launched and ended meanwhile is listed
/// under `reserved` with its end, as an entry of `firings` is.
#[test]
fn a_waiting_step_lists_a_reservation_that_ended_meanwhile_with_its_end() {
    let mut h = H::crossing();
    let car = first_token(&h.state(), "Queue");
    let lines = h.send("step", json!({"wait": true}));
    assert!(
        lines.iter().all(|line| line.get("result").is_none()),
        "it waits for Plain: {lines:?}"
    );
    h.send("launch", json!({"transition": "Go"}));
    let lines = h.let_go(1);
    assert_eq!(
        lines.last().unwrap()["result"]["reserved"],
        json!([{"firing": 1, "transition": "Go", "status": "landed",
                "produced": [{"arc": "done", "place": "Done", "id": car, "label": "7"}]},
               {"firing": 3, "transition": "Slow"}])
    );
}

/// A reservation an unnamed `fire` makes in a net inside is told inside a
/// `nested` line and listed under `reserved` with its net's `path` and
/// `nested_id`, as an ended firing inside is.
#[test]
fn a_reservation_inside_is_listed_with_its_net_s_address() {
    let mut h = H::with("depot", depot, 4);
    let state = h.state();
    let cabin = state["marking"]["places"]["Depot"]["tokens"][0].clone();
    let nested_id = cabin["nets"][0]["nested_id"].clone();
    let path = cabin["nets"][0]["path"].clone();
    let lines = h.send("fire", json!({}));
    let nested = told(&lines, "nested");
    let inside: Vec<Value> = nested
        .iter()
        .filter(|n| n["event"]["method"] == "reserved")
        .map(|n| timeless(n["event"]["params"].clone()))
        .collect();
    assert_eq!(inside.len(), 1, "{lines:?}");
    assert_eq!(inside[0]["transition"], "Sit");
    assert_eq!(inside[0]["reserved_at"], "<time>");
    assert_eq!(
        lines.last().unwrap()["result"],
        json!({"firings": [], "reserved": [{"firing": 1, "transition": "Sit", "path": path,
                                            "nested_id": nested_id}],
               "marking_stamp": 0, "running": false, "running_stamp": 0})
    );
    let inner = h.result("get_state", json!({"nested_id": nested_id}));
    assert_eq!(inner["transitions"]["Sit"]["reserved"][0]["firing"], 1);
    assert_eq!(h.status().reserved, 1, "the heartbeat counts the tree");
}

// ----- C2 on the wire: a net a reservation holds ------------------------------

/// A net carried by a token a reservation took is held from the
/// reservation: its state is read by its nested id, at the stamp it had,
/// and says who holds it, and a change into it is refused naming the
/// reserved firing as a firing.
#[test]
fn a_net_a_reservation_took_is_read_and_held_as_a_firing_holds_it() {
    let mut h = H::with("yard", yard, 4);
    let state = h.state();
    let bay = state["marking"]["places"]["Yard"]["tokens"][0]["nets"][0]["nested_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let put = h.result(
        "inject",
        json!({"place": "In", "token": 3, "nested_id": bay}),
    );
    assert_eq!(put["marking_stamp"], 1);
    let tow = h.result("fire", json!({"transition": "Tow"}));
    assert_eq!(tow["reserved"][0]["firing"], 1);
    let held = h.result("get_state", json!({"nested_id": bay}));
    assert_eq!(
        held["held_by"],
        json!([{"firing": 1, "transition": "Tow", "reserved": true}])
    );
    assert_eq!(
        held["marking_stamp"], 2,
        "the runner keeps its record of the net while the reservation holds \
         it, one more for its `held`"
    );
    let refused = h.error(
        "inject",
        json!({"place": "In", "token": 4, "nested_id": bay}),
    );
    assert_eq!(
        refused,
        json!({"code": "held_by_firing", "message": format!(
            "an inject into the net with nested_id {bay} is refused: firing 1 of \"Tow\" holds \
             it; the change can be made once that firing has landed"
        )})
    );
    let launched = h.result("launch", json!({"transition": "Tow"}));
    assert_eq!(launched["firings"][0]["status"], "landed");
    let after = h.result("get_state", json!({"nested_id": bay}));
    assert!(after.get("held_by").is_none(), "{after}");
    assert_eq!(
        after["marking_stamp"], 4,
        "one more as the launch drops `reserved`, one more as it lands"
    );
}

// ----- a launch in a net inside ------------------------------------------------

/// A launch addressed by a nested id, as an `inject` is, launches the
/// reservation a deep step made in the net a token carries: its `launched`
/// and its `landed` are told inside `nested` lines, as an inner firing's
/// are, and the answer is about that net, as an `inject`'s is: its stamp,
/// `path` and `nested_id`, the firing listed with its end, since it is inline.
#[test]
fn a_launch_in_a_net_a_token_carries_is_told_and_answered_as_a_firing_inside() {
    let mut h = H::with("depot", depot, 4);
    let state = h.state();
    let cabin = state["marking"]["places"]["Depot"]["tokens"][0].clone();
    let nested_id = cabin["nets"][0]["nested_id"].clone();
    let path = cabin["nets"][0]["path"].clone();
    h.send("fire", json!({}));
    let lines = h.send(
        "launch",
        json!({"transition": "Sit", "nested_id": nested_id, "value": 2}),
    );
    let inside: Vec<(Value, Value)> = told(&lines, "nested")
        .iter()
        .map(|n| (n["event"]["method"].clone(), n["event"]["params"].clone()))
        .collect();
    let methods: Vec<&Value> = inside.iter().map(|(method, _)| method).collect();
    assert_eq!(
        methods[..2],
        [&json!("launched"), &json!("landed")],
        "{lines:?}"
    );
    let launched = timeless(inside[0].1.clone());
    assert_eq!(
        (
            &launched["transition"],
            &launched["launch_value"],
            launched.get("tokens")
        ),
        (&json!("Sit"), &json!(2), None),
        "{launched}"
    );
    let stamp = h.result("get_state", json!({"nested_id": nested_id}))["marking_stamp"].clone();
    let answer = lines.last().unwrap()["result"].clone();
    assert_eq!(
        answer,
        json!({"firings": [{"firing": 1, "transition": "Sit", "path": path,
                            "nested_id": nested_id, "status": "landed",
                            "produced": answer["firings"][0]["produced"]}],
               "marking_stamp": stamp, "running": false, "running_stamp": 0,
               "path": path, "nested_id": nested_id})
    );
    assert_eq!(answer["firings"][0]["produced"][0]["place"], "Seats");
    let inner = h.result("get_state", json!({"nested_id": nested_id}));
    assert_eq!(
        inner["transitions"]["Sit"]["counts"],
        json!({"reserved": 1, "launched": 1, "landed": 1, "failed": 0})
    );
}

/// A launch addressed by a path launches in a subnet too, the firing named
/// by its id. With `wait`, the request is answered once the firing has landed,
/// at the stamp the subnet has then.
#[test]
fn a_launch_in_a_subnet_by_its_path_that_waits_is_answered_once_it_has_landed() {
    let mut h = H::with("lounge", lounge, 4);
    let state = h.state();
    let subnet = state["marking"]["places"]["Lounge"]["subnet"].clone();
    let (nested_id, path) = (subnet["nested_id"].clone(), subnet["path"].clone());
    let fired = h.result("fire", json!({}));
    assert_eq!(fired["reserved"][0]["transition"], "Rest");
    let mut lines = h.send("launch", json!({"firing": 1, "path": path, "wait": true}));
    assert!(lines.iter().all(|line| line.get("result").is_none()));
    lines.extend(h.land(1));
    let methods: Vec<Value> = told(&lines, "nested")
        .iter()
        .map(|n| n["event"]["method"].clone())
        .collect();
    let at = |method: &str| methods.iter().position(|m| m == method);
    assert!(at("launched") < at("landed"), "{methods:?}");
    let answer = lines.last().unwrap()["result"].clone();
    assert_eq!(answer["firings"][0]["status"], "landed", "{answer}");
    assert_eq!(answer["firings"][0]["transition"], "Rest");
    assert_eq!((&answer["path"], &answer["nested_id"]), (&path, &nested_id));
    let inner = h.result("get_state", json!({"nested_id": nested_id}));
    assert_eq!(answer["marking_stamp"], inner["marking_stamp"]);
    assert_eq!(inner["marking"]["places"]["Rested"]["count"], 1);
    assert_eq!(h.status().in_flight, 0, "nothing is left in flight");
}

/// A launch in a net inside is held to the threads of the loaded tree, the
/// calls anywhere in it counted: with the one thread taken by a transition
/// function of the loaded net, it is refused `waiting_for_thread` in the
/// words a named `fire` refused so is given, and the reservation stands; a
/// launch of nothing reserved is still `not_reserved`. Once that function
/// has landed, the launch goes ahead.
#[test]
fn a_launch_inside_waits_for_a_thread_of_the_loaded_tree() {
    let mut h = H::with("parlour", parlour, 1);
    let subnet = h.state()["marking"]["places"]["Lounge"]["subnet"].clone();
    let (nested_id, path) = (subnet["nested_id"].clone(), subnet["path"].clone());
    let fired = h.result("fire", json!({}));
    assert_eq!(fired["reserved"][0]["transition"], "Rest", "{fired}");
    for token in [3, 4] {
        h.result("inject", json!({"place": "Waiting", "token": token}));
    }
    h.result("fire", json!({"transition": "Plain"}));
    let named = h.error("fire", json!({"transition": "Plain"}));
    assert_eq!(named["code"], "waiting_for_thread", "{named}");

    let refused = h.error("launch", json!({"firing": 1, "path": path}));
    assert_eq!(
        refused,
        json!({"code": "waiting_for_thread",
               "message": "launching firing 1 is refused: transition \"Rest\" waits for a thread, \
                           since 1 of the thread limit of 1 is in use, by functions running on \
                           threads: 1 on a thread of its own; it may launch once a call's share \
                           is given back"})
    );
    let after = |error: &Value, transition: &str| -> String {
        let message = error["message"].as_str().expect("words");
        let (_, words) = message
            .split_once(&format!("transition {transition:?} waits for a thread"))
            .expect("the transition named");
        words.to_owned()
    };
    assert_eq!(
        after(&refused, "Rest"),
        after(&named, "Plain"),
        "the words of a named fire refused for want of a thread"
    );
    let inner = h.result("get_state", json!({"nested_id": nested_id}));
    assert_eq!(
        inner["transitions"]["Rest"]["reserved"][0]["firing"], 1,
        "the reservation stands"
    );
    assert_eq!(
        h.error("launch", json!({"firing": 9, "path": path}))["code"],
        "not_reserved",
        "a refusal the library gives before it looks for a thread comes first"
    );

    h.let_one();
    let launched = h.result("launch", json!({"firing": 1, "path": path}));
    assert_eq!(launched["firings"][0]["transition"], "Rest", "{launched}");
    h.land(1);
    let inner = h.result("get_state", json!({"nested_id": nested_id}));
    assert_eq!(inner["marking"]["places"]["Rested"]["count"], 1);
}

/// A launch in a net inside is refused as an `inject` there is: an address
/// that names no live net is `unknown_net`, and a net a firing holds
/// `held_by_firing`, naming the launch. In the net it names, a transition
/// it does not have is `unknown_transition` and nothing reserved
/// `not_reserved`, that net named as the wire names it.
#[test]
fn a_launch_inside_is_refused_as_an_inject_there_is() {
    let mut h = H::with("depot", depot, 4);
    let cabin = h.state()["marking"]["places"]["Depot"]["tokens"][0]["nets"][0].clone();
    let nested_id = cabin["nested_id"].as_str().unwrap().to_owned();
    for params in [
        json!({"transition": "Sit", "nested_id": "18446744073709551615"}),
        json!({"transition": "Sit", "path": [{"place": "Nowhere", "token": "1", "net": ""}]}),
    ] {
        assert_eq!(
            h.error("launch", params.clone())["code"],
            "unknown_net",
            "{params}"
        );
    }
    assert_eq!(
        h.error(
            "launch",
            json!({"transition": "Stand", "nested_id": nested_id})
        ),
        json!({"code": "unknown_transition",
               "message": "launching \"Stand\" is refused: the net has no transition \"Stand\""})
    );
    assert_eq!(
        h.error(
            "launch",
            json!({"transition": "Sit", "nested_id": nested_id})
        ),
        json!({"code": "not_reserved", "message": format!(
            "launching \"Sit\" is refused: transition \"Sit\" of the net with nested_id \
             {nested_id} has no firing reserved; a launch launches a firing that waits for it"
        )})
    );

    let mut h = H::with("yard", yard, 4);
    let bay = h.state()["marking"]["places"]["Yard"]["tokens"][0]["nets"][0]["nested_id"]
        .as_str()
        .unwrap()
        .to_owned();
    h.send("fire", json!({"transition": "Tow"}));
    assert_eq!(
        h.error("launch", json!({"firing": 1, "nested_id": bay})),
        json!({"code": "held_by_firing", "message": format!(
            "a launch into the net with nested_id {bay} is refused: firing 1 of \"Tow\" holds \
             it; the change can be made once that firing has landed"
        )})
    );
    for method in ["fire", "step", "press"] {
        let refused = h.error(method, json!({"nested_id": bay}));
        assert_eq!(
            refused["code"], "invalid_params",
            "{method} stays the loaded net's"
        );
    }
}

// ----- H7, G: presses ---------------------------------------------------------

/// A press of a launch control launches its transition's oldest
/// reservation, handing over the value its kind carries, and is answered as
/// a fire control's press is; with nothing reserved it is refused as a
/// `launch` is, naming the press. A fire control of a transition that
/// waits for its launch reserves, and its answer lists the firing under
/// `reserved`.
#[test]
fn a_launch_control_s_press_is_answered_as_a_fire_control_s() {
    let mut h = H::crossing();
    let car = first_token(&h.state(), "Queue");
    let refused = h.error("press", json!({"control": "go"}));
    assert_eq!(
        refused,
        json!({"code": "not_reserved", "message":
            "a press of \"go\" is refused: transition \"Go\" of net \"crossing\" has no firing \
             reserved; a launch launches a firing that waits for it"})
    );
    let fired = h.result("press", json!({"control": "fire_go"}));
    assert_eq!(
        fired,
        json!({"status": "pressed", "firings": [],
               "reserved": [{"firing": 1, "transition": "Go"}], "marking_stamp": 1,
               "running": false, "running_stamp": 0})
    );
    let lines = h.send("press", json!({"control": "go"}));
    assert!(
        told(&lines, "launched")[0].get("launch_value").is_none(),
        "a button hands over none"
    );
    assert_eq!(
        lines.last().unwrap()["result"],
        json!({"status": "pressed",
               "firings": [{"firing": 1, "transition": "Go", "status": "landed",
                            "produced": [{"arc": "done", "place": "Done", "id": car, "label": "7"}]}],
               "marking_stamp": 3, "running": false, "running_stamp": 0})
    );
    h.send("fire", json!({"transition": "Go"}));
    let lines = h.send("press", json!({"control": "go_with", "value": "left"}));
    assert_eq!(told(&lines, "launched")[0]["launch_value"], "left");
    assert_eq!(lines.last().unwrap()["result"]["firings"][0]["firing"], 2);
}

// ----- H8: the heartbeat ------------------------------------------------------

/// The heartbeat's reading counts the reservations apart from the firings
/// in flight, and its longest firing is among the launched.
#[test]
fn the_heartbeat_counts_reservations_apart() {
    let mut h = H::crossing();
    h.send("fire", json!({"transition": "Go"}));
    h.send("fire", json!({"transition": "Slow"}));
    let status = h.status();
    assert_eq!(
        (status.reserved, status.in_flight, status.longest.is_none()),
        (2, 0, true),
        "a reservation is never the longest"
    );
    h.send("fire", json!({"transition": "Plain"}));
    let status = h.status();
    assert_eq!((status.reserved, status.in_flight), (2, 1));
    assert_eq!(status.longest.expect("Plain flies").transition, "Plain");
    h.let_go(1);
}

// ----- H9: a run with only reservations left ----------------------------------

/// A started net whose turn reserves goes on to its next turn at once, and,
/// with only reservations left and nothing in flight, stops `waiting` for
/// its launch, naming the firing and its transition.
#[test]
fn a_run_with_only_reservations_left_stops_waiting_for_a_launch() {
    let mut h = H::with("lone", lone, 4);
    let lines = h.raw("start", json!({}));
    let stopped = raw_of(&lines, "execution_stopped");
    assert_eq!(
        stopped,
        r#"{"method":"execution_stopped","params":{"reason":"waiting","waiting":{"kind":"launch","words":"firing 1 of transition \"Go\" waits for a launch","firing":1,"transition":"Go"},"ended_because":"waiting","reasons":["waiting"],"waits_for":[{"kind":"launch","words":"firing 1 of transition \"Go\" waits for a launch","transition":"Go","firing":1}],"marking_stamp":1,"running":false,"running_stamp":2}}"#
    );
    let values: Vec<Value> = lines
        .iter()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(told(&values, "reserved").len(), 1);
}

/// A `"24/7"` net whose turn reserves goes on to its next turn at once,
/// and with only reservations left idles, running still.
#[test]
fn a_continuous_run_with_only_reservations_left_idles() {
    let mut h = H::hosting("lone", lone, 4, Hosting::Continuous);
    let lines = h.send("start", json!({}));
    assert_eq!(told(&lines, "reserved").len(), 1);
    assert_eq!(told(&lines, "idle").len(), 1, "{lines:?}");
    assert!(told(&lines, "execution_stopped").is_empty());
    let lines = h.send("launch", json!({"transition": "Go"}));
    assert_eq!(told(&lines, "landed").len(), 1);
    assert_eq!(lines.last().unwrap()["result"]["running"], true);
}

/// `Hold`, inline, waits for its launch, on `Desk`'s one token; `Ring`,
/// inline, is timed ten seconds after it is enabled, on `Bell`'s; on
/// `clock`.
fn bell_desk(clock: Clock) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.clock(clock);
    let desk = b.place::<u32>("Desk");
    let bell = b.place::<u32>("Bell");
    b.seed(desk, [1]);
    b.seed(bell, [1]);
    b.transition(
        "Hold",
        (TakeArc::new(desk).named("desk"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline()
    .waits_for_launch();
    b.transition(
        "Ring",
        (TakeArc::new(bell).named("bell"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline()
    .timing(Timing::after(Duration::from_secs(10)));
    Ok(b.build()?)
}

/// How a [`beside_a_reservation`] goes: `Hold` reserved by a `fire` first
/// where `held`, the run given `until` where it is given, on a clock that
/// moves where `moves`, and the net `"24/7"` where `continuous`.
#[derive(Debug, Clone, Copy)]
struct Beside {
    held: bool,
    until: Option<&'static str>,
    moves: bool,
    continuous: bool,
}

/// What a started net of [`bell_desk`] tells, in short, going as `beside`
/// says, its clock's source moved by hand to the instant the runner's timer
/// is set for, which the words say, while it runs: reservations, launches,
/// landings, idles and the stop.
fn beside_a_reservation(beside: Beside) -> Vec<String> {
    let case = format!("{beside:?}");
    let Beside {
        held,
        until,
        moves,
        continuous,
    } = beside;
    let hosting = if continuous {
        Hosting::Continuous
    } else {
        Hosting::Manual
    };
    // 2027-01-15T08:00:00Z.
    let hand = ManualTime::new(SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000));
    let source = hand.clone();
    let mut owner = Owner::new(
        vec![
            NetEntry::new("desk", move |_| {
                bell_desk(Clock::real().source(source.clone()))
            })
            .hosting(hosting),
        ],
        StatusCell::default(),
        Duration::from_secs(30),
    );
    let wakes = Wakes::of(&mut owner);
    let send = |owner: &mut Owner, method: &str, params: Value| -> Vec<Value> {
        let input = Input::Request(Request {
            id: method.into(),
            method: method.into(),
            params,
        });
        settle(owner, &wakes, input, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    };
    // Loaded with no clock, the net goes by the real clock on the source its
    // own read, moved by hand.
    let mut load = json!({"net": "desk", "threads": 4});
    if !moves {
        load["clock"] = json!({"kind": "simulated", "start": "2027-01-15T08:00:00.000Z"});
    }
    let loaded = send(&mut owner, "load", load);
    assert_eq!(
        loaded.last().unwrap()["result"]["status"],
        "loaded",
        "{case}"
    );
    if held {
        let fired = send(&mut owner, "fire", json!({"transition": "Hold"}));
        assert_eq!(
            fired.last().unwrap()["result"]["reserved"][0]["transition"],
            "Hold",
            "{case}: {fired:#?}"
        );
    }
    let start = match until {
        Some(until) => json!({"until": until}),
        None => json!({}),
    };
    let mut told = send(&mut owner, "start", start);
    let stopped = |told: &[Value]| {
        told.iter()
            .any(|line| line["method"] == "execution_stopped")
    };
    let mut timer = Vec::new();
    if !stopped(&told) {
        let woken = owner.wake_in();
        timer.push(format!("timer {woken:?}"));
        if let Some(after) = woken {
            hand.move_on(after);
            told.extend(
                settle(&mut owner, &wakes, Input::Tick, false)
                    .into_iter()
                    .filter_map(|outgoing| match outgoing {
                        Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                        Outgoing::Exit => None,
                    }),
            );
        }
    }
    let lines = told.iter().filter_map(|line| {
        let params = &line["params"];
        let transition = params["transition"].as_str().unwrap_or_default();
        match line["method"].as_str()? {
            method @ ("reserved" | "launched" | "landed") => Some(format!("{method} {transition}")),
            "idle" => Some("idle".to_owned()),
            "execution_stopped" => Some(
                format!(
                    "stopped {} {}",
                    params["reason"].as_str().unwrap(),
                    params["waiting"]["kind"].as_str().unwrap_or("")
                )
                .trim_end()
                .to_owned(),
            ),
            _ => None,
        }
    });
    let mut words: Vec<String> = lines.collect();
    if !timer.is_empty() {
        let at = words
            .iter()
            .position(|word| !word.starts_with("reserved"))
            .unwrap_or(words.len());
        words.splice(at..at, timer);
    }
    words
}

/// A started net with a firing reserved, which no run launches, and `Ring`
/// due later runs on as the library's run does. On a clock that moves it
/// neither stops nor idles: its timer is set for `Ring`'s instant, where it
/// fires `Ring`, and only then, nothing more due, does it stop `waiting`
/// for the launch. On a clock that stands still the library's run
/// ends at once saying it waits for a launch, and the started net stops
/// so; given `until`, it moves the clock to `Ring`'s instant, fires it, and
/// stops at `until`. A `"24/7"` net does not idle until `Ring` has fired.
/// Whether the program reserved `Hold` or the run did.
#[test]
fn a_started_net_beside_a_reservation_runs_on_for_what_is_due_later() {
    let told = |held, until, moves, continuous| {
        beside_a_reservation(Beside {
            held,
            until,
            moves,
            continuous,
        })
    };
    for held in [true, false] {
        let reserved: &[&str] = if held { &[] } else { &["reserved Hold"] };
        let expect = |rest: &[&str]| -> Vec<String> {
            reserved
                .iter()
                .chain(rest)
                .map(|word| (*word).to_owned())
                .collect()
        };
        assert_eq!(
            told(held, None, true, false),
            expect(&[
                "timer Some(10s)",
                "launched Ring",
                "landed Ring",
                "stopped waiting launch"
            ]),
            "held {held}, on a clock that moves"
        );
        assert_eq!(
            told(held, None, false, false),
            expect(&["stopped waiting launch"]),
            "held {held}, on a clock that stands still"
        );
        assert_eq!(
            told(held, Some("2027-01-15T08:00:20.000Z"), false, false),
            expect(&["launched Ring", "landed Ring", "stopped until_reached"]),
            "held {held}, on a clock that stands still, until"
        );
        assert_eq!(
            told(held, None, true, true),
            expect(&["timer Some(10s)", "launched Ring", "landed Ring", "idle"]),
            "held {held}, 24/7, on a clock that moves"
        );
        assert_eq!(
            told(held, None, false, true),
            expect(&["timer None", "idle"]),
            "held {held}, 24/7, on a clock that stands still"
        );
    }
}

// ----- E: a reset ends a reservation ------------------------------------------

/// A reset cancels a reservation as it cancels a firing in flight: told
/// `failed`, kind `cancelled`, the token it took put back, no function
/// abandoned, before `reloaded`. A load cancels it so too, before it
/// answers.
#[test]
fn a_reset_or_a_load_ends_a_reservation_as_a_cancelled_firing() {
    let mut h = H::crossing();
    let car = first_token(&h.state(), "Queue");
    h.send("fire", json!({"transition": "Go"}));
    let lines = h.send("reset", json!({}));
    let failed = told(&lines, "failed");
    assert_eq!(failed.len(), 1, "{lines:?}");
    assert_eq!(
        json!([
            failed[0]["firing"],
            failed[0]["transition"],
            failed[0]["kind"],
            failed[0]["put_back"]
        ]),
        json!([1, "Go", "cancelled", [{"arc": "car", "place": "Queue", "id": car}]])
    );
    assert!(failed[0].get("abandoned").is_none());
    let at = |method: &str| lines.iter().position(|line| line["method"] == method);
    assert!(at("failed") < at("reloaded"));

    h.send("fire", json!({"transition": "Go"}));
    let lines = h.send("load", json!({"net": "crossing", "threads": 4}));
    let failed = told(&lines, "failed");
    assert_eq!(failed.len(), 1, "{lines:?}");
    assert_eq!(
        (&failed[0]["transition"], &failed[0]["kind"]),
        (&json!("Go"), &json!("cancelled"))
    );
    assert_eq!(lines.last().unwrap()["result"]["status"], "loaded");
}

// ----- a net the host program owns --------------------------------------------

/// A reservation and a launch the host program makes are told as the
/// owner's are, and a host nobody listens to keeps the same stamps and
/// the same log, whose entry names what the reservation took.
#[test]
fn a_host_s_reservation_and_launch_are_told_and_kept_listened_to_or_not() {
    let mut watched = Host::new("lone", lone_net());
    let mut quiet = Host::new("lone", lone_net());
    quiet.set_listening(false);
    let mut told_lines = Vec::new();
    for host in [&mut watched, &mut quiet] {
        let (_, reserved) = host.change(|net| {
            let go = net.transition_named("Go").expect("Go");
            assert!(net.fire(go).unwrap().expect("named").is_reserved());
        });
        let (_, launched) = host.change(|net| {
            let go = net.transition_named("Go").expect("Go");
            net.launch(go, petritype::control::Value::Text("now".into()))
                .unwrap();
        });
        told_lines.push((reserved, launched));
    }
    let methods = |lines: &[String]| -> Vec<String> {
        lines
            .iter()
            .map(|line| {
                serde_json::from_str::<Value>(line).unwrap()["method"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    };
    assert_eq!(methods(&told_lines[0].0), ["reserved", "enabled"]);
    assert_eq!(
        methods(&told_lines[0].1),
        ["launched", "landed"],
        "the queue was empty from the reservation: nothing else changed"
    );
    assert!(
        told_lines[0].1[0].contains(r#""launch_value":"now""#),
        "{}",
        told_lines[0].1[0]
    );
    assert!(
        told_lines[1].0.is_empty() && told_lines[1].1.is_empty(),
        "the quiet host tells nothing"
    );
    let read = |host: &mut Host, method: &str| -> Value {
        let request = json!({"id": "q", "method": method, "params": {}}).to_string();
        let lines = host.request(&request);
        serde_json::from_str::<Value>(&lines[0]).unwrap()["result"].clone()
    };
    let (watched_state, quiet_state) = (
        read(&mut watched, "get_state"),
        read(&mut quiet, "get_state"),
    );
    assert_eq!(
        watched_state["marking_stamp"], 3,
        "reserved, launched, landed"
    );
    assert_eq!(quiet_state["marking_stamp"], watched_state["marking_stamp"]);
    assert_eq!(
        watched_state["transitions"]["Go"]["counts"],
        json!({"reserved": 1, "launched": 1, "landed": 1, "failed": 0})
    );
    let (watched_log, quiet_log) = (read(&mut watched, "get_log"), read(&mut quiet, "get_log"));
    let entry = &watched_log["entries"][0];
    assert_eq!(
        json!([entry["transition"], entry["consumed"]]),
        json!(["Go", [{"arc": "car", "place": "Queue", "id": "0"}]])
    );
    assert_eq!(quiet_log["entries"][0]["consumed"], entry["consumed"]);
}

// ----- a switched-off transition launches nothing; one reservation cancelled --

/// `Board` waits for its launch, two firings at once, and runs inline: it
/// takes a passenger from `Quay`, which holds 1, 2 and 3, and passes it on
/// to `Deck`, which holds three at most. The controls on `Board`:
/// `board_switch`, its switch; `board`, its launch; and `hold`, its cancel.
fn ferry(_: &Params, _: &Gate) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let quay = b.place::<u32>("Quay");
    let deck = b.place::<u32>("Deck");
    b.serializable(quay);
    b.serializable(deck);
    b.capacity(deck, 3);
    b.seed(quay, [1, 2, 3]);
    let board = b
        .transition(
            "Board",
            (TakeArc::new(quay).named("passenger"),),
            (deck.named("deck").passing_on("passenger"),),
            |passenger: Lent<u32>| (passenger.pass_on(),),
        )
        .auto_concurrency(2)
        .waits_for_launch()
        .inline()
        .id();
    b.control(Control::switch("board_switch", "Board On", board));
    b.control(Control::launch("board", "Board", board));
    b.control(Control::cancel("hold", "Hold", board));
    Ok(b.build()?)
}

/// `Cellar` holds a bare net whose `Rest`, on a thread of its own, waits for
/// its launch. `Plain` takes from the port `Waiting`, empty until a token is
/// injected, its transition function held at the gate.
fn cellar(_: &Params, gate: &Gate) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let sofa = b.place::<u32>("Sofa");
    let rested = b.place::<u32>("Rested");
    b.seed(sofa, [1]);
    b.transition(
        "Rest",
        (TakeArc::new(sofa).named("guest"),),
        (rested.named("rested").passing_on("guest"),),
        |guest: Lent<u32>| (guest.pass_on(),),
    )
    .waits_for_launch();
    let lounge = b.build()?;
    let mut b = NetBuilder::new();
    let cellar = b.place_nested::<Net>("Cellar");
    b.seed(cellar, [lounge]);
    let waiting = b.place::<u32>("Waiting");
    b.serializable(waiting);
    b.port(waiting);
    let held = gate.clone();
    b.transition(
        "Plain",
        (TakeArc::new(waiting).named("w"),),
        (),
        move |_: Lent<u32>| held.pass(),
    );
    Ok(b.build()?)
}

/// A cancel control is told with its action `cancel` and its transition.
#[test]
fn the_topology_tells_a_cancel_control() {
    let mut h = H::with("ferry", ferry, 4);
    let controls: Vec<Value> = h.state()["topology"]["controls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| json!([c["name"], c["kind"], c["action"], c["node"]]))
        .collect();
    assert_eq!(
        controls,
        [
            json!(["board_switch", "toggle", "switch", "Board"]),
            json!(["board", "button", "launch", "Board"]),
            json!(["hold", "button", "cancel", "Board"]),
        ]
    );
}

/// A reservation of a switched-off transition is not launched, by a
/// `launch` by transition or by firing id, or by a press of a launch
/// control: each is refused `not_enabled`, as a named `fire` of the
/// transition is, its words saying the firing stays reserved, and nothing
/// is told. The reservation stands, its passenger held and its room in
/// `Deck` kept. Switched on, it launches.
#[test]
fn a_switched_off_reservation_is_refused_not_enabled_and_stands() {
    let mut h = H::with("ferry", ferry, 4);
    let fired = h.result("step", json!({}));
    assert_eq!(
        fired["reserved"].as_array().map(Vec::len),
        Some(2),
        "{fired}"
    );
    h.result("press", json!({"control": "board_switch", "value": false}));
    let before = h.state();
    assert_eq!(
        h.error("fire", json!({"transition": "Board"}))["code"],
        "not_enabled"
    );
    for (method, params, act, firing) in [
        (
            "launch",
            json!({"transition": "Board"}),
            "launching \"Board\"",
            1,
        ),
        ("launch", json!({"firing": 2}), "launching firing 2", 2),
        (
            "launch",
            json!({"firing": 1, "wait": true}),
            "launching firing 1",
            1,
        ),
        (
            "press",
            json!({"control": "board"}),
            "a press of \"board\"",
            1,
        ),
    ] {
        let lines = h.send(method, params.clone());
        assert_eq!(lines.len(), 1, "nothing told: {lines:?}");
        assert_eq!(
            lines[0]["error"],
            json!({"code": "not_enabled", "message": format!(
                "{act} is refused: transition \"Board\" is not enabled: switched off; its \
                 firing {firing} stays reserved"
            )}),
            "{params}"
        );
    }
    let after = h.state();
    let timeless = |state: &Value| {
        let mut state = state.clone();
        state["clock"]["now"] = json!("<now>");
        state
    };
    assert_eq!(timeless(&after), timeless(&before), "nothing changed");
    let board = &after["transitions"]["Board"];
    assert_eq!(board["reserved"].as_array().map(Vec::len), Some(2));
    assert_eq!(
        board["counts"],
        json!({"reserved": 2, "launched": 0, "landed": 0, "failed": 0})
    );
    assert_eq!(after["marking"]["places"]["Quay"]["count"], 1);

    h.result("switch_on", json!({"transition": "Board"}));
    let launched = h.result("launch", json!({"firing": 2}));
    assert_eq!(launched["firings"][0]["status"], "landed", "{launched}");
}

/// A cancel in a net inside needs no thread: with the loaded tree's one
/// thread busy, a launch of the reservation there waits for it, and a
/// cancel ends it. (A switched-off reservation there, which the program
/// alone can make, is refused `not_enabled` before the tree is asked for a
/// thread: `waits_in_tree`'s own test.)
#[test]
fn a_reservation_inside_is_cancelled_with_no_thread_free() {
    let mut h = H::with("cellar", cellar, 1);
    let lounge = h.state()["marking"]["places"]["Cellar"]["tokens"][0]["nets"][0]["nested_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let fired = h.result("fire", json!({}));
    assert_eq!(fired["reserved"][0]["transition"], "Rest", "{fired}");
    h.result("inject", json!({"place": "Waiting", "token": 3}));
    h.result("fire", json!({"transition": "Plain"}));
    assert_eq!(
        h.error("launch", json!({"transition": "Rest", "nested_id": lounge}))["code"],
        "waiting_for_thread"
    );
    let cancelled = h.result("cancel", json!({"firing": 1, "nested_id": lounge}));
    assert_eq!(cancelled["firings"][0]["kind"], "cancelled", "{cancelled}");
    h.let_go(1);
}

/// A `cancel` by firing id, the transition switched off, or by transition,
/// fails the reservation as a reset does: the same `failed`, its passenger
/// back with its id. It is answered as a `launch` is, the firing listed
/// with its end, and moves the stamp as the `failed` does.
#[test]
fn a_cancel_fails_a_reservation_as_a_reset_does_and_is_answered_as_a_launch() {
    let mut h = H::with("ferry", ferry, 4);
    let passenger = first_token(&h.state(), "Quay");
    h.send("fire", json!({"transition": "Board"}));
    h.send("switch_off", json!({"transition": "Board"}));
    let stamp = h.state()["marking_stamp"].clone();
    let lines = h.send("cancel", json!({"firing": 1}));
    let failed = told(&lines, "failed");
    assert_eq!(failed.len(), 1, "{lines:?}");
    assert_eq!(
        json!([
            failed[0]["firing"],
            failed[0]["transition"],
            failed[0]["kind"],
            failed[0]["put_back"]
        ]),
        json!([1, "Board", "cancelled", [{"arc": "passenger", "place": "Quay", "id": passenger}]])
    );
    let answer = &lines.last().unwrap()["result"];
    assert_eq!(
        answer,
        &json!({"firings": [{"firing": 1, "transition": "Board", "status": "failed",
                             "kind": "cancelled", "error": failed[0]["error"]}],
                "marking_stamp": failed[0]["marking_stamp"], "running": false, "running_stamp": 0})
    );
    assert_ne!(answer["marking_stamp"], stamp);
    assert_eq!(
        first_token(&h.state(), "Quay"),
        passenger,
        "back where it stood"
    );

    let mut reset = H::with("ferry", ferry, 4);
    reset.send("fire", json!({"transition": "Board"}));
    reset.send("switch_off", json!({"transition": "Board"}));
    let by_reset = told(&reset.send("reset", json!({})), "failed");
    assert_eq!(by_reset, failed, "the same `failed` as a reset tells");

    h.send("switch_on", json!({"transition": "Board"}));
    h.send("fire", json!({"transition": "Board"}));
    let answer = h.result("cancel", json!({"transition": "Board"}));
    assert_eq!(answer["firings"][0]["firing"], 2);
    let board = &h.state()["transitions"]["Board"];
    assert_eq!(
        board["counts"],
        json!({"reserved": 2, "launched": 0, "landed": 0, "failed": 2})
    );
    assert_eq!(h.state()["marking"]["places"]["Quay"]["count"], 3);
}

/// A press of a cancel control cancels its transition's oldest
/// reservation, switched on or off, and is answered as a launch control's
/// press is, the firing listed with its end; with nothing reserved it is
/// refused as a `cancel` is, naming the press.
#[test]
fn a_cancel_control_s_press_is_answered_as_a_launch_control_s() {
    let mut h = H::with("ferry", ferry, 4);
    h.send("step", json!({}));
    h.send("switch_off", json!({"transition": "Board"}));
    let lines = h.send("press", json!({"control": "hold"}));
    let failed = told(&lines, "failed");
    assert_eq!(
        lines.last().unwrap()["result"],
        json!({"status": "pressed",
               "firings": [{"firing": 1, "transition": "Board", "status": "failed",
                            "kind": "cancelled", "error": failed[0]["error"]}],
               "marking_stamp": failed[0]["marking_stamp"], "running": false, "running_stamp": 0})
    );
    h.send("switch_on", json!({"transition": "Board"}));
    let pressed = h.result("press", json!({"control": "hold"}));
    assert_eq!(pressed["firings"][0]["firing"], 2);
    assert_eq!(
        h.error("press", json!({"control": "hold"})),
        json!({"code": "not_reserved", "message":
            "a press of \"hold\" is refused: transition \"Board\" of net \"ferry\" has no firing \
             reserved; a cancel cancels a firing that waits for its launch"})
    );
}

/// A `cancel` is refused as a `launch` is for naming what it cancels:
/// `invalid_params` without exactly one of `transition` and `firing`,
/// `unknown_transition`, and `not_reserved` for nothing reserved and for a
/// firing in flight, which lands. Nothing is told.
#[test]
fn a_cancel_is_refused_as_a_launch_is_for_naming_what_it_cancels() {
    let mut h = H::crossing();
    for params in [json!({}), json!({"transition": "Slow", "firing": 1})] {
        assert_eq!(
            h.error("cancel", params),
            json!({"code": "invalid_params",
                   "message": "cancel names a \"transition\" or a \"firing\", exactly one"})
        );
    }
    assert_eq!(
        h.error("cancel", json!({"transition": "Nope"})),
        json!({"code": "unknown_transition",
               "message": "cancelling \"Nope\" is refused: the net has no transition \"Nope\""})
    );
    assert_eq!(
        h.error("cancel", json!({"transition": "Slow"})),
        json!({"code": "not_reserved", "message":
            "cancelling \"Slow\" is refused: transition \"Slow\" of net \"crossing\" has no \
             firing reserved; a cancel cancels a firing that waits for its launch"})
    );
    assert_eq!(
        h.error("cancel", json!({"transition": "Plain"}))["code"],
        "not_reserved",
        "a transition that does not wait"
    );
    h.send("fire", json!({"transition": "Slow"}));
    h.send("launch", json!({"transition": "Slow"}));
    let lines = h.send("cancel", json!({"firing": 1}));
    assert_eq!(lines.len(), 1, "nothing told: {lines:?}");
    assert_eq!(
        lines[0]["error"],
        json!({"code": "not_reserved", "message":
            "cancelling firing 1 is refused: firing 1 of net \"crossing\" is not reserved; a \
             cancel cancels a firing that waits for its launch"})
    );
    let landed = told(&h.let_go(1), "landed");
    assert_eq!(landed[0]["firing"], 1, "it lands");
}

/// A `cancel` addressed into a net inside cancels there, answered about
/// that net as a `launch` there is; it is refused as a `launch` there is:
/// `unknown_net`, and `held_by_firing` while a firing holds the net.
#[test]
fn a_cancel_inside_is_answered_and_refused_as_a_launch_there_is() {
    let mut h = H::with("depot", depot, 4);
    let cabin = h.state()["marking"]["places"]["Depot"]["tokens"][0]["nets"][0].clone();
    let nested_id = cabin["nested_id"].as_str().unwrap().to_owned();
    let fired = h.result("fire", json!({}));
    assert_eq!(fired["reserved"][0]["transition"], "Sit", "{fired}");
    assert_eq!(
        h.error(
            "cancel",
            json!({"transition": "Sit", "nested_id": "18446744073709551615"})
        )["code"],
        "unknown_net"
    );
    let lines = h.send(
        "cancel",
        json!({"transition": "Sit", "nested_id": nested_id}),
    );
    let answer = &lines.last().unwrap()["result"];
    let inner = h.result("get_state", json!({"nested_id": nested_id}));
    assert_eq!(answer["nested_id"], json!(nested_id), "{answer}");
    assert_eq!(answer["path"], cabin["path"]);
    assert_eq!(answer["marking_stamp"], inner["marking_stamp"]);
    let firing = &answer["firings"][0];
    assert_eq!(
        json!([
            firing["firing"],
            firing["transition"],
            firing["status"],
            firing["kind"]
        ]),
        json!([1, "Sit", "failed", "cancelled"])
    );
    assert_eq!(inner["marking"]["places"]["Door"]["count"], 1);

    let mut h = H::with("yard", yard, 4);
    let bay = h.state()["marking"]["places"]["Yard"]["tokens"][0]["nets"][0]["nested_id"]
        .as_str()
        .unwrap()
        .to_owned();
    h.send("fire", json!({"transition": "Tow"}));
    assert_eq!(
        h.error("cancel", json!({"firing": 1, "nested_id": bay})),
        json!({"code": "held_by_firing", "message": format!(
            "a cancel into the net with nested_id {bay} is refused: firing 1 of \"Tow\" holds \
             it; the change can be made once that firing has landed"
        )})
    );
}

// ----- A reservation inside a carried net -------------------------------------

/// A worker `depth` levels inside the one token of `Dock`, the load
/// parameter `depth`: each level a net whose port `Seats` holds the next,
/// and the worker's `Work`, which waits for its launch, moves its one
/// number from `In` to `Out`, its transition function inline. `Go`, a port
/// empty at the start, is read by `Eat`, which takes the carrier and
/// consumes it, and by `Hold`, which takes the carrier and passes it on to
/// `Yard`, or with `reads` reads it; with `reserved` `Hold` waits for its
/// launch, and either way its function waits at the gate. The nets around
/// the worker are exposed, so that a request may write into it.
fn reserving(params: &Params, gate: &Gate) -> Result<Net, LoadError> {
    let flag = |name: &str| params.get(name).and_then(Value::as_bool).unwrap_or(false);
    let depth = params.get("depth").and_then(Value::as_u64).unwrap_or(0);
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    let out = b.place::<u32>("Out");
    b.serializable(inbox);
    b.port(inbox);
    b.port(out);
    b.seed(inbox, [1]);
    b.transition(
        "Work",
        (TakeArc::new(inbox).named("x"),),
        (out.named("y").passing_on("x"),),
        |x: Lent<u32>| (x.pass_on(),),
    )
    .waits_for_launch()
    .inline();
    let mut carried = b.build()?;
    for _ in 0..depth {
        let mut b = NetBuilder::new();
        let seats = b.place_nested::<Net>("Seats");
        b.port(seats);
        b.exposed();
        b.seed(seats, [carried]);
        carried = b.build()?;
    }
    let mut b = NetBuilder::new();
    let dock = b.place_nested::<Net>("Dock");
    let yard = b.place_nested::<Net>("Yard");
    let go = b.place::<u32>("Go");
    let gone = b.place::<u32>("Gone");
    b.serializable(go);
    b.port(go);
    b.exposed();
    b.seed(dock, [carried]);
    b.transition(
        "Eat",
        (ReadArc::new(go).named("go"), TakeArc::new(dock).named("m")),
        (gone.named("n"),),
        |_: &u32, _: Lent<Net>| (1u32,),
    );
    let held = gate.clone();
    let reserved = flag("reserved");
    if flag("reads") {
        let mut hold = b.transition(
            "Hold",
            (ReadArc::new(go).named("go"), ReadArc::new(dock).named("m")),
            (gone.named("n"),),
            move |_: &u32, _: &Net| {
                held.pass();
                (1u32,)
            },
        );
        if reserved {
            hold.waits_for_launch();
        }
    } else {
        let mut hold = b.transition(
            "Hold",
            (ReadArc::new(go).named("go"), TakeArc::new(dock).named("m")),
            (yard.named("m").passing_on("m"),),
            move |_: &u32, m: Lent<Net>| {
                held.pass();
                (m.pass_on(),)
            },
        );
        if reserved {
            hold.waits_for_launch();
        }
    }
    Ok(b.build()?)
}

/// The nested ids of the nets of `Dock`'s token, outer first, `depth + 1`
/// of them, the worker last.
fn worker_ids(h: &mut H, depth: usize) -> Vec<String> {
    let state = h.state();
    let mut ids = vec![
        state["marking"]["places"]["Dock"]["tokens"][0]["nets"][0]["nested_id"]
            .as_str()
            .unwrap()
            .to_owned(),
    ];
    for _ in 0..depth {
        let inner = h.result("get_state", json!({"nested_id": ids.last().unwrap()}));
        ids.push(
            inner["marking"]["places"]["Seats"]["tokens"][0]["nets"][0]["nested_id"]
                .as_str()
                .unwrap()
                .to_owned(),
        );
    }
    ids
}

/// A `fire` of a transition that would consume a carrier whose net has a
/// firing reserved, at depth 0 and one level deeper, is `carrier_busy`,
/// naming the reservation and its net, and the net the token carries where
/// that is another, by nested id; once it is cancelled, the fire launches.
#[test]
fn a_fire_that_would_consume_a_carrier_with_a_reservation_is_carrier_busy() {
    for depth in [0, 1] {
        let mut h = H::with_params("reserving", reserving, json!({"depth": depth}));
        let ids = worker_ids(&mut h, depth);
        let reserved = h.result("fire", json!({}));
        assert_eq!(reserved["reserved"][0]["transition"], "Work", "{reserved}");
        h.result("inject", json!({"place": "Go", "token": 1}));
        let refused = h.error("fire", json!({"transition": "Eat"}));
        assert_eq!(refused["code"], "carrier_busy", "depth {depth}: {refused}");
        let message = refused["message"].as_str().unwrap();
        let worker = format!("the net with nested_id {}", ids.last().unwrap());
        let net = match depth {
            0 => worker,
            _ => format!("{worker}, a net inside the net with nested_id {}", ids[0]),
        };
        assert!(
            message.contains(&format!(
                "a firing of transition \"Work\" is reserved in {net}, which a token it would \
                 take at place \"Dock\" carries"
            )),
            "depth {depth}: {message}"
        );
        h.result(
            "cancel",
            json!({"transition": "Work", "nested_id": ids.last().unwrap()}),
        );
        let eaten = h.result("fire", json!({"transition": "Eat"}));
        assert_eq!(eaten["firings"][0]["transition"], "Eat", "{eaten}");
    }
}

/// A `launch` and a `cancel` of a reservation in a net a firing holds,
/// reserved or in flight, that took or reads the token that carries the
/// net or a net it is inside, at depths 0, 1 and 2, are `held_by_firing`,
/// as an `inject` there is, and the reservation stands. A setting, a press,
/// a fire and the clock's acts address the loaded net alone, which no
/// firing holds.
#[test]
fn a_launch_and_a_cancel_in_a_net_a_firing_holds_are_held_by_firing_at_every_depth() {
    for depth in [0, 1, 2] {
        for reads in [false, true] {
            for reserved in [false, true] {
                let case = format!("depth {depth}, reads {reads}, holder reserved {reserved}");
                let mut h = H::with_params(
                    "reserving",
                    reserving,
                    json!({"depth": depth, "reads": reads, "reserved": reserved}),
                );
                let ids = worker_ids(&mut h, depth);
                let worker = ids.last().unwrap().clone();
                let made = h.result("fire", json!({}));
                assert_eq!(made["reserved"][0]["transition"], "Work", "{case}: {made}");
                h.result("inject", json!({"place": "Go", "token": 1}));
                let held = h.result("fire", json!({"transition": "Hold"}));
                assert_eq!(
                    held["firings"].as_array().map(Vec::len),
                    Some(usize::from(!reserved)),
                    "{case}: {held}"
                );
                if !reserved {
                    h.gate.arrivals(1);
                }
                for method in ["launch", "cancel"] {
                    let refused =
                        h.error(method, json!({"transition": "Work", "nested_id": worker}));
                    assert_eq!(
                        refused["code"], "held_by_firing",
                        "{case}, {method}: {refused}"
                    );
                }
                let refused = h.error(
                    "inject",
                    json!({"place": "In", "token": 2, "nested_id": worker}),
                );
                assert_eq!(refused["code"], "held_by_firing", "{case}: {refused}");
                // A setting, a press, a fire and the clock's acts address the
                // loaded net alone.
                for method in [
                    "set_param",
                    "switch_on",
                    "switch_off",
                    "press",
                    "fire",
                    "step",
                    "advance",
                    "set_clock_rate",
                ] {
                    let refused = h.error(method, json!({"nested_id": worker}));
                    assert_eq!(
                        refused["code"], "invalid_params",
                        "{case}, {method}: {refused}"
                    );
                }
                assert_eq!(
                    h.status().reserved,
                    1 + usize::from(reserved),
                    "{case}: the reservation stands"
                );
                h.gate.open();
            }
        }
    }
}

/// A worker `depth` levels inside the one token of `Dock`, as in
/// [`reserving`]; with `Go`, a port, `Scrap` takes the carrier and consumes
/// it, and `Haul` passes it on to `Yard`, each cancelling what is reserved
/// in it.
fn cancelling(params: &Params, _: &Gate) -> Result<Net, LoadError> {
    let depth = params.get("depth").and_then(Value::as_u64).unwrap_or(0);
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    let out = b.place::<u32>("Out");
    b.port(inbox);
    b.port(out);
    b.seed(inbox, [1]);
    b.transition(
        "Work",
        (TakeArc::new(inbox).named("x"),),
        (out.named("y").passing_on("x"),),
        |x: Lent<u32>| (x.pass_on(),),
    )
    .waits_for_launch()
    .inline();
    let mut carried = b.build()?;
    for _ in 0..depth {
        let mut b = NetBuilder::new();
        let seats = b.place_nested::<Net>("Seats");
        b.port(seats);
        b.seed(seats, [carried]);
        carried = b.build()?;
    }
    let mut b = NetBuilder::new();
    let dock = b.place_nested::<Net>("Dock");
    let yard = b.place_nested::<Net>("Yard");
    let go = b.place::<u32>("Go");
    b.serializable(go);
    b.port(go);
    b.seed(dock, [carried]);
    b.transition(
        "Scrap",
        (
            ReadArc::new(go).named("go"),
            TakeArc::new(dock).cancels_reserved().named("m"),
        ),
        (),
        |_: &u32, _: Lent<Net>| {},
    )
    .inline();
    b.transition(
        "Haul",
        (
            ReadArc::new(go).named("go"),
            TakeArc::new(dock).cancels_reserved().named("m"),
        ),
        (yard.named("m").passing_on("m"),),
        |_: &u32, m: Lent<Net>| (m.pass_on(),),
    )
    .inline();
    Ok(b.build()?)
}

/// What each line says of the worker's net: the method of a `nested` line
/// for the net `worker`, with its path, or the method of a line of the
/// loaded net.
fn told_of(lines: &[Value], worker: &str) -> Vec<(String, Value)> {
    lines
        .iter()
        .filter_map(|line| {
            let method = line["method"].as_str()?;
            if method != "nested" {
                return Some((method.to_owned(), Value::Null));
            }
            let mut params = &line["params"];
            while params["event"]["method"] == "nested" {
                params = &params["event"]["params"];
            }
            (params["nested_id"] == worker || line["params"]["nested_id"] == worker).then(|| {
                (
                    format!(
                        "nested {}",
                        params["event"]["method"].as_str().unwrap_or("?")
                    ),
                    line["params"]["path"].clone(),
                )
            })
        })
        .collect()
}

/// Over the wire, an arc that cancels what is reserved, consuming the
/// carrier or passing it on: the topology says so on the arc; the
/// reservation's `failed`, of kind `cancelled`, is told in the worker's
/// stream at the path the carrier was taken from, before the firing's
/// `landed`; and nothing more is told of a net gone with its token.
#[test]
fn a_cancel_of_what_is_reserved_is_told_inside_before_the_landing() {
    for depth in [0usize, 1] {
        for transition in ["Scrap", "Haul"] {
            let case = format!("depth {depth}, {transition}");
            let mut h = H::with_params("cancelling", cancelling, json!({"depth": depth}));
            let state = h.state();
            let arcs = state["topology"]["arcs"].as_array().unwrap().clone();
            let declared: Vec<(Value, Value)> = arcs
                .iter()
                .map(|arc| (arc["name"].clone(), arc["cancels_reserved"].clone()))
                .collect();
            assert!(
                declared.contains(&(json!("m"), json!(true)))
                    && declared.contains(&(json!("go"), Value::Null)),
                "{declared:?}"
            );
            let ids = worker_ids(&mut h, depth);
            let worker = ids.last().unwrap().clone();
            let made = h.result("fire", json!({}));
            assert_eq!(made["reserved"][0]["transition"], "Work", "{case}: {made}");
            h.result("inject", json!({"place": "Go", "token": 1}));
            let lines = h.send("fire", json!({"transition": transition}));
            let told = told_of(&lines, &worker);
            let failed = told
                .iter()
                .position(|(method, _)| method == "nested failed")
                .unwrap_or_else(|| panic!("{case}: {lines:?}"));
            let landed = told
                .iter()
                .position(|(method, _)| method == "landed")
                .unwrap_or_else(|| panic!("{case}: {lines:?}"));
            assert!(failed < landed, "{case}: {told:?}");
            let line = lines
                .iter()
                .find(|line| {
                    let mut params = &line["params"];
                    while params["event"]["method"] == "nested" {
                        params = &params["event"]["params"];
                    }
                    line["method"] == "nested" && params["event"]["method"] == "failed"
                })
                .unwrap();
            assert_eq!(line["params"]["path"][0]["place"], "Dock", "{case}: {line}");
            let mut params = &line["params"];
            while params["event"]["method"] == "nested" {
                params = &params["event"]["params"];
            }
            assert_eq!(
                params["event"]["params"]["kind"], "cancelled",
                "{case}: {line}"
            );
            assert_eq!(h.status().reserved, 0, "{case}: the runner forgot it");
            if transition == "Scrap" {
                assert!(
                    told[landed + 1..]
                        .iter()
                        .all(|(method, _)| !method.starts_with("nested")),
                    "{case}: nothing more of a net gone with its token: {told:?}"
                );
            } else {
                // Passed on, the net reserves again where it arrived.
                let lines = h.send("fire", json!({}));
                let again = told_of(&lines, &worker);
                assert!(
                    again
                        .iter()
                        .any(|(method, path)| method == "nested reserved"
                            && path[0]["place"] == "Yard"),
                    "{case}: {lines:?}"
                );
            }
        }
    }
}

/// A `reset` and a `load` cancel a reservation inside a carrier that a
/// reserved firing holds, taking or reading it: the holder's `failed`, then
/// the worker's `nested` `failed`, of kind `cancelled`, at the carrier's
/// path, both before `reloaded`.
#[test]
fn a_reset_and_a_load_tell_the_reservation_inside_a_held_carrier_cancelled() {
    for method in ["reset", "load"] {
        for reads in [false, true] {
            let case = format!("{method}, reads {reads}");
            let mut h = H::with_params(
                "reserving",
                reserving,
                json!({"depth": 0, "reads": reads, "reserved": true}),
            );
            let worker = worker_ids(&mut h, 0)[0].clone();
            h.result("fire", json!({}));
            h.result("inject", json!({"place": "Go", "token": 1}));
            h.result("fire", json!({"transition": "Hold"}));
            let params = if method == "load" {
                json!({"net": "reserving", "params": {"depth": 0, "reads": reads, "reserved": true}})
            } else {
                json!({})
            };
            let lines = h.send(method, params);
            let told: Vec<(String, Value)> = told_of(&lines, &worker)
                .into_iter()
                .filter(|(method, _)| method != "enabled" && !method.starts_with("nested enabled"))
                .collect();
            let methods: Vec<&str> = told.iter().map(|(method, _)| method.as_str()).collect();
            let holder = methods.iter().position(|m| *m == "failed");
            let inside = methods.iter().position(|m| *m == "nested failed");
            let reloaded = methods.iter().position(|m| *m == "reloaded");
            assert!(
                matches!((holder, inside, reloaded), (Some(a), Some(b), Some(c)) if a < b && b < c),
                "{case}: {methods:?}"
            );
            let path = &told[inside.unwrap()].1;
            assert_eq!(path[0]["place"], "Dock", "{case}: {path}");
        }
    }
}

/// A `reset` and a `load` while a firing holds a carrier whose net has a
/// firing reserved, the holder in flight and its function still running,
/// taking or reading the carrier: the holder is told `failed`, kind
/// `cancelled`, and its function is abandoned; then the reservation is told
/// so too, before `reloaded`, though no net changes under a running
/// function, since it goes with the old net. Neither loads into the old net, so neither meets the library's
/// refusal of a load while a firing is reserved inside: each builds the new
/// net, which has nothing reserved and waits for the function, and the
/// function's return is told with the old generation.
#[test]
fn a_reset_and_a_load_end_a_reservation_in_a_net_a_running_function_keeps() {
    for method in ["reset", "load"] {
        for reads in [false, true] {
            let case = format!("{method}, reads {reads}");
            let params = json!({"depth": 0, "reads": reads, "reserved": false});
            let mut h = H::with_params("reserving", reserving, params.clone());
            let worker = worker_ids(&mut h, 0)[0].clone();
            let made = h.result("fire", json!({}));
            assert_eq!(made["reserved"][0]["transition"], "Work", "{case}: {made}");
            h.result("inject", json!({"place": "Go", "token": 1}));
            let held = h.result("fire", json!({"transition": "Hold"}));
            assert_eq!(held["firings"][0]["transition"], "Hold", "{case}: {held}");
            h.gate.arrivals(1);

            let request = if method == "load" {
                json!({"net": "reserving", "params": params})
            } else {
                json!({})
            };
            let lines = h.send(method, request);
            let of_worker: Vec<(String, Value)> = told_of(&lines, &worker)
                .into_iter()
                .filter(|(method, _)| method != "enabled" && !method.starts_with("nested enabled"))
                .collect();
            let methods: Vec<&str> = of_worker
                .iter()
                .map(|(method, _)| method.as_str())
                .collect();
            let ends: Vec<&str> = methods
                .into_iter()
                .filter(|m| m.ends_with("failed") || *m == "reloaded")
                .collect();
            assert_eq!(ends, ["failed", "nested failed", "reloaded"], "{case}");
            let failed = told(&lines, "failed");
            assert_eq!(
                (&failed[0]["transition"], &failed[0]["kind"]),
                (&json!("Hold"), &json!("cancelled")),
                "{case}"
            );
            let status = if method == "load" { "loaded" } else { "reset" };
            assert_eq!(
                lines.last().unwrap()["result"]["status"],
                status,
                "{case}: {lines:?}"
            );
            let state = h.state();
            assert_eq!(state["abandoned"][0]["transition"], "Hold", "{case}");
            assert_eq!(h.status().reserved, 0, "{case}: the new net has none");

            let returned = h.let_go(1);
            assert_eq!(
                returned[0]["method"], "function_returned",
                "{case}: {returned:#?}"
            );
            assert_eq!(returned[0]["params"]["generation"], 1, "{case}");
        }
    }
}
