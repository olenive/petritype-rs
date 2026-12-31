//! What the wire tells of a net a firing holds, taken with its token from a
//! place or a subnet's port (PROTOCOL.md §6.3, §7.2, §12.3): the heartbeat
//! counts its firings, a clock that stands still is not advanced past what
//! is due in it, and it is read by its `nested_id`, a net that a firing of
//! its own holds in turn too. No test sleeps: the clock stands still, and
//! a function on a thread waits at a gate.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use petritype::{Lent, ManualTime, Net, NetBuilder, TakeArc, Timing};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, NetEntry, Outgoing, Owner, Params, StatusCell};
use serde_json::{Value, json};

use crate::gate;

use gate::{Gate, Wakes, settle};

/// How `Move` holds the till.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Held {
    Reserved,
    InFlight,
    BetweenTries,
}

/// A place holding `net`, which a step enters first, a port where `port`.
fn bay(b: &mut NetBuilder, name: &str, net: Net, port: bool) -> petritype::PlaceRef<Net> {
    let bay = b.place_nested::<Net>(name);
    b.seed(bay, [net]);
    if port {
        b.port(bay);
    }
    bay
}

/// `Approve`, whose firing waits for its launch.
fn papers() -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let papers = b.place::<u32>("Papers");
    b.seed(papers, [1]);
    b.transition(
        "Approve",
        (TakeArc::new(papers).named("paper"),),
        (),
        |_: Lent<u32>| {},
    )
    .waits_for_launch();
    b.build().unwrap()
}

/// The till: `Charge`, inline, whose first try is declined and whose next
/// is due a minute later; and `Grab`, whose firing waits for its launch and
/// takes [`papers`] from `Box`.
fn till() -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let orders = b.place::<u32>("Orders");
    b.serializable(orders);
    b.seed(orders, [1]);
    b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (),
        |_: Lent<u32>| Err::<(), _>(std::io::Error::other("declined")),
    )
    .inline()
    .tries(2)
    .wait_between_tries(Timing::after(Duration::from_secs(60)));
    let from = bay(&mut b, "Box", papers(), false);
    let out = b.place_nested::<Net>("Out");
    b.transition(
        "Grab",
        (TakeArc::new(from).named("papers"),),
        (out.named("out").passing_on("papers"),),
        |papers: Lent<Net>| (papers.pass_on(),),
    )
    .waits_for_launch();
    b.build().unwrap()
}

/// `Move` takes the till from `Bay`, a place or a port of the subnet
/// `Desk`, and waits at `gate`, or fails a first try.
fn yard(port: bool, how: Held, gate: &Gate) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let from = if port {
        let mut desk = NetBuilder::new();
        desk.exposed();
        bay(&mut desk, "Bay", till(), true);
        let desk = b.subnet_place("Desk", desk.build().unwrap());
        b.port_of::<Net>(desk, "Bay")
    } else {
        bay(&mut b, "Bay", till(), false)
    };
    let moved = b.place_nested::<Net>("Moved");
    let held = gate.clone();
    let mut mover = b.transition(
        "Move",
        (TakeArc::new(from).named("till"),),
        (moved.named("moved").passing_on("till"),),
        move |till: Lent<Net>| {
            if how == Held::BetweenTries {
                return Err(std::io::Error::other("stuck"));
            }
            held.pass();
            Ok((till.pass_on(),))
        },
    );
    match how {
        Held::Reserved => {
            mover.waits_for_launch();
        }
        Held::InFlight => {}
        Held::BetweenTries => {
            mover
                .inline()
                .tries(2)
                .wait_between_tries(Timing::after(Duration::from_secs(300)));
        }
    }
    b.build().unwrap()
}

struct H {
    owner: Owner,
    status: StatusCell,
    wakes: Wakes,
    next: u64,
}

impl H {
    fn input(&mut self, input: Input) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str::<Value>(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn lines(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        self.input(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }))
    }

    fn send(&mut self, method: &str, params: Value) -> Value {
        self.lines(method, params).pop().expect("an answer")
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let answer = self.send(method, params);
        assert!(answer.get("result").is_some(), "{method}: {answer:#}");
        answer["result"].clone()
    }
}

/// `Move` holds the till, in which `Charge` waits between tries and `Grab`,
/// reserved, holds the papers, in which `Approve` is reserved.
#[test]
fn a_net_a_firing_holds_is_counted_due_and_read_as_one_at_rest() {
    for port in [false, true] {
        for how in [Held::Reserved, Held::InFlight, Held::BetweenTries] {
            let case = format!("port {port}, {how:?}");
            let gate = Gate::new();
            let held = gate.clone();
            let entry = NetEntry::new("yard", move |_: &Params| Ok(yard(port, how, &held)));
            let status = StatusCell::default();
            let mut owner = Owner::new(vec![entry], status.clone(), Duration::from_secs(30));
            let wakes = Wakes::of(&mut owner);
            let mut h = H {
                owner,
                status,
                wakes,
                next: 0,
            };
            let clock = json!({"kind": "simulated", "start": "2026-12-12T09:00:00.000Z"});
            h.result("load", json!({"net": "yard", "clock": clock}));

            let mut way = Vec::new();
            if port {
                way.push(json!({"place": "Desk"}));
            }
            way.push(json!({"place": "Bay", "token": "0", "net": ""}));
            let state = h.result("get_state", json!({"path": way}));
            let the_till = state["nested_id"].clone();
            let inner = &state["marking"]["places"]["Box"]["tokens"][0]["nets"][0];
            let the_papers = inner["nested_id"].clone();
            // The papers' `Approve` and the till's own two, `Move` off so that
            // each turn is theirs.
            h.result("switch_off", json!({"transition": "Move"}));
            for _ in 0..3 {
                h.result("fire", json!({}));
            }
            h.result("switch_on", json!({"transition": "Move"}));
            h.result("fire", json!({"transition": "Move"}));
            if how == Held::InFlight {
                gate.arrivals(1);
            }

            let beat = h.status.lock().unwrap().clone();
            let own = |held| usize::from(how == held);
            assert_eq!(
                (beat.reserved, beat.in_flight, beat.between_tries),
                (
                    2 + own(Held::Reserved),
                    own(Held::InFlight),
                    1 + own(Held::BetweenTries)
                ),
                "{case}"
            );
            for (id, name, list) in [
                (&the_till, "Charge", "between_tries"),
                (&the_till, "Grab", "reserved"),
                (&the_papers, "Approve", "reserved"),
            ] {
                let state = h.result("get_state", json!({"nested_id": id}));
                let listed = state["transitions"][name][list].as_array().map(Vec::len);
                assert_eq!(listed, Some(1), "{case}: {name} of net {id}");
            }

            let refused = h.send(
                "inject",
                json!({"place": "Orders", "token": 2, "nested_id": the_till}),
            );
            assert_eq!(refused["error"]["code"], "held_by_firing", "{case}");
            let said = refused["error"]["message"].as_str().unwrap();
            assert!(
                said.contains("firing 1 of \"Move\"") && !said.contains("abandoned"),
                "{case}: {said}"
            );

            let clock = h.result("get_state", json!({}))["clock"].clone();
            assert_eq!(clock["next_due"], "2026-12-12T09:01:00.000Z", "{case}");
            let refused = h.send("advance", json!({"by": 120}));
            assert_eq!(refused["error"]["code"], "due_first", "{case}: {refused}");
            let said = refused["error"]["message"].as_str().unwrap();
            let named = format!("in the net with nested_id {}", the_till.as_str().unwrap());
            assert!(said.contains(&named), "{case}: {said}");
            assert_eq!(said.contains("a net inside"), port, "{case}: {said}");
            let reached = h.result("advance", json!({}));
            assert_eq!(reached["now"], clock["next_due"], "{case}");
            gate.open();
        }
    }
}

/// `Yards -(Move)-> Moved`, `Move` inline or on a thread, whose first try
/// jams and whose next, 5 seconds later, passes the yard on, a net with a
/// `Box` of [`papers`]; and `Tick`, inline, which moves a chip, a landing
/// beside it.
fn quay(on_a_thread: bool, gate: &Gate) -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    let mut yard = NetBuilder::new();
    yard.exposed();
    bay(&mut yard, "Box", papers(), false);
    let yards = bay(&mut b, "Yards", yard.build().unwrap(), false);
    b.autonomous(yards, false);
    let moved = b.place_nested::<Net>("Moved");
    b.autonomous(moved, false);
    let (held, tried) = (gate.clone(), AtomicBool::new(false));
    let mut mover = b.transition(
        "Move",
        (TakeArc::new(yards).named("yard"),),
        (moved.named("moved").passing_on("yard"),),
        move |yard: Lent<Net>| {
            if !tried.swap(true, Ordering::SeqCst) {
                return Err(std::io::Error::other("the crane jammed"));
            }
            if on_a_thread {
                held.pass();
            }
            Ok((yard.pass_on(),))
        },
    );
    mover
        .tries(2)
        .wait_between_tries(Timing::after(Duration::from_secs(5)))
        .real_time_limit(Duration::from_secs(600));
    if !on_a_thread {
        mover.inline();
    }
    b
}

/// The stamp of a net a firing holds goes on from its launch across its
/// wait between tries to its landing, one at each `held` line, whether the
/// firing is the loaded net's or a net inside's, and whether its later try
/// lands within the call or is in flight as another firing lands: its
/// record is kept meanwhile.
#[test]
fn the_stamp_of_a_net_held_between_tries_goes_on() {
    for inside in [false, true] {
        for on_a_thread in [false, true] {
            let case = format!("inside {inside}, on a thread {on_a_thread}");
            let (gate, hand) = (Gate::new(), ManualTime::new(UNIX_EPOCH));
            let (held, source) = (gate.clone(), hand.clone());
            let entry = NetEntry::new("quay", move |_: &Params| {
                let own = quay(on_a_thread, &held);
                let mut b = if inside {
                    let mut b = NetBuilder::new();
                    b.exposed();
                    b.subnet_place("Port", own.build().unwrap());
                    b
                } else {
                    own
                };
                b.clock(petritype::Clock::real().source(source.clone()));
                let (chips, tray) = (
                    b.place_nested::<Net>("Chips"),
                    b.place_nested::<Net>("Tray"),
                );
                b.autonomous(chips, false);
                b.autonomous(tray, false);
                b.seed(chips, [papers(), papers()]);
                b.transition(
                    "Tick",
                    (TakeArc::new(chips).named("chip"),),
                    (tray.named("chip").passing_on("chip"),),
                    |chip: Lent<Net>| (chip.pass_on(),),
                )
                .inline();
                let mut net = b.build().unwrap();
                net.had_its_turn();
                Ok(net)
            });
            let status = StatusCell::default();
            let mut owner = Owner::new(vec![entry], status.clone(), Duration::from_secs(30));
            let wakes = Wakes::of(&mut owner);
            let mut h = H {
                owner,
                status,
                wakes,
                next: 0,
            };
            let clock =
                json!({"kind": "simulated", "start": "2026-12-12T09:00:00.000Z", "rate": 1});
            h.result("load", json!({"net": "quay", "clock": clock}));
            let mut way = if inside {
                vec![json!({"place": "Port"})]
            } else {
                vec![]
            };
            way.push(json!({"place": "Yards", "token": "0", "net": ""}));
            let yard = h.result("get_state", json!({"path": way}));
            let the_yard = yard["nested_id"].as_str().unwrap().to_owned();
            let stamp = |h: &mut H, id: &str| {
                h.result("get_state", json!({"nested_id": id}))["marking_stamp"]
                    .as_u64()
                    .unwrap()
            };
            let before = stamp(&mut h, &the_yard);
            let mut told = Vec::new();
            let mut hears = |lines: Vec<Value>| {
                for line in lines {
                    let event = &line["params"]["event"];
                    if line["params"]["nested_id"] == json!(the_yard) && event["method"] == "held" {
                        told.push(event["params"]["marking_stamp"].as_u64().unwrap());
                    }
                }
            };
            let named = if inside {
                json!({})
            } else {
                json!({"transition": "Move"})
            };
            hears(h.lines("fire", named));
            if on_a_thread {
                h.wakes.take(1);
                hears(h.input(Input::Returned));
            }
            // A landing beside it, which takes a token that carries a net.
            hears(h.lines("fire", json!({"transition": "Tick"})));
            let between = stamp(&mut h, &the_yard);
            hand.move_on(Duration::from_secs(5));
            hears(h.input(Input::Tick));
            if on_a_thread {
                gate.arrivals(1);
                hears(h.lines("fire", json!({"transition": "Tick"})));
                gate.open();
                h.wakes.take(1);
                hears(h.input(Input::Returned));
            }
            assert!(told.len() >= 4, "{case}: {told:?}");
            let expected: Vec<u64> = (before + 1..).take(told.len()).collect();
            assert_eq!(told, expected, "{case}: before {before}, between {between}");
            assert_eq!(between, before + 2, "{case}");
            assert_eq!(stamp(&mut h, &the_yard), *told.last().unwrap(), "{case}");
        }
    }
}
