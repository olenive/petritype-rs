//! The `held` lines of a net say who holds it, and the room that a firing has in it, as the
//! state of the net does (PROTOCOL.md §7.1, §12.3), through every try of a firing that holds
//! it (`rules/firing.md` 18, 26).
//!
//! `Sail` holds a ship, a net that a token carries, or reads the whole subnet of `Ships`,
//! and has two tries. Its function goes on past its limit, so that it is abandoned, until
//! the test lets it return. `Watch` reads the same ship beside it.

use std::time::{Duration, UNIX_EPOCH};

use petritype::{
    Clock, Lent, ManualTime, Net, NetBuilder, PlaceRef, Reach, ReadArc, TakeArc, Timing,
};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, NetEntry, Outgoing, Owner, Params, StatusCell};
use serde_json::{Value, json};

use crate::gate;

use gate::{Gate, Wakes, settle};

const MINUTE: Duration = Duration::from_secs(60);

/// What `Sail` does with the ship.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Holds {
    Reads,
    Takes,
    AtAPort,
    TheWholeSubnet,
}

const HOLDS: [Holds; 4] = [
    Holds::Reads,
    Holds::Takes,
    Holds::AtAPort,
    Holds::TheWholeSubnet,
];

/// What else `Sail` declares.
#[derive(Debug, Clone, Copy, Default)]
struct Declares {
    /// A deadline half a minute after its launch.
    deadline: bool,
    waits_for_launch: bool,
}

/// The gates of `Sail` and `Watch`, and the source of real time.
#[derive(Clone)]
struct Hands {
    sail: Gate,
    watch: Gate,
    source: ManualTime,
}

/// A net whose places `Ships` holds a ship, with room for one crate in its `Hatch`.
fn with_ship(b: &mut NetBuilder) -> PlaceRef<Net> {
    let ships = b.place_nested::<Net>("Ships");
    b.autonomous(ships, false);
    b.seed(ships, [ship()]);
    ships
}

fn ship() -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let hatch = b.place::<String>("Hatch");
    b.capacity(hatch, 1);
    b.port(hatch);
    b.serializable(hatch);
    b.build().unwrap()
}

fn harbour(holds: Holds, declares: Declares, hands: &Hands) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::real().source(hands.source.clone()));
    let (sails, watches) = (hands.sail.clone(), hands.watch.clone());
    let reads = move |_: &Net| sails.pass();
    let (mut sail, watched) = match holds {
        Holds::TheWholeSubnet => {
            let place = b.subnet_place("Ships", ship());
            let arc = || (ReadArc::new(place).named("ship"),);
            let watch = b.transition("Watch", arc(), (), move |_: &Net| watches.pass());
            let mut watch = watch;
            watch.real_time_limit(10 * MINUTE);
            (b.transition("Sail", arc(), (), reads), None)
        }
        Holds::Takes => {
            let ships = with_ship(&mut b);
            let berth = b.place_nested::<Net>("Berth");
            b.autonomous(berth, false);
            let sails = hands.sail.clone();
            let arc = TakeArc::new(ships).reaching([Reach::new("Hatch").at_least(0).at_most(1)]);
            let sail = b.transition(
                "Sail",
                (arc.named("ship"),),
                (berth.named("berth").passing_on("ship"),),
                move |ship: Lent<Net>| {
                    sails.pass();
                    (ship.pass_on(),)
                },
            );
            (sail, None)
        }
        Holds::Reads => {
            let ships = with_ship(&mut b);
            let arc = (ReadArc::new(ships).named("ship"),);
            (b.transition("Sail", arc, (), reads), Some((ships, watches)))
        }
        Holds::AtAPort => {
            let mut dock = NetBuilder::new();
            dock.exposed();
            let ships = with_ship(&mut dock);
            dock.port(ships);
            let dock = b.subnet_place("Dock", dock.build().unwrap());
            let ships = b.port_of::<Net>(dock, "Ships");
            let arc = (ReadArc::new(ships).named("ship"),);
            (b.transition("Sail", arc, (), reads), Some((ships, watches)))
        }
    };
    sail.real_time_limit(MINUTE)
        .tries(2)
        .wait_between_tries(Timing::after(MINUTE));
    if declares.deadline {
        sail.net_time_deadline(Timing::after(MINUTE / 2));
    }
    if declares.waits_for_launch {
        sail.waits_for_launch();
    }
    if let Some((ships, watches)) = watched {
        b.transition(
            "Watch",
            (ReadArc::new(ships).named("ship"),),
            (),
            move |_: &Net| watches.pass(),
        )
        .real_time_limit(10 * MINUTE);
    }
    b.build().unwrap()
}

/// What a state says of a ship, or what a reader knows of it by its lines.
#[derive(Debug, Clone, PartialEq)]
struct Known {
    held_by: Value,
    coming: Value,
    path: Value,
    stamp: u64,
}

/// A harbour on the wire, and a reader who took the state of the ship once and then goes by
/// the lines of the ship alone.
struct Voyage {
    owner: Owner,
    wakes: Wakes,
    hands: Hands,
    ship: Value,
    known: Known,
    /// The calls of `Sail` that have begun.
    calls: usize,
    /// Each `held` line, by the event before it: who holds the ship, and what is coming.
    told: Vec<(String, Value, Value)>,
}

impl Voyage {
    fn new(holds: Holds, declares: Declares) -> Voyage {
        let hands = Hands {
            sail: Gate::new(),
            watch: Gate::new(),
            source: ManualTime::new(UNIX_EPOCH),
        };
        let has = hands.clone();
        let entry = NetEntry::new("harbour", move |_: &Params| {
            Ok(harbour(holds, declares, &has))
        });
        let mut owner = Owner::new(vec![entry], StatusCell::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut voyage = Voyage {
            owner,
            wakes,
            hands,
            ship: Value::Null,
            known: Known {
                held_by: json!([]),
                coming: Value::Null,
                path: Value::Null,
                stamp: 0,
            },
            calls: 0,
            told: Vec::new(),
        };
        let clock = json!({"kind": "simulated", "start": "2026-12-31T09:00:00.000Z", "rate": 0});
        voyage.lines("load", json!({"net": "harbour", "clock": clock}));
        // Each launches where the story says so alone.
        if holds != Holds::Takes {
            voyage.lines("switch_off", json!({"transition": "Watch"}));
        }
        let places = voyage.state(json!({}))["marking"]["places"].clone();
        let of_token =
            |places: &Value| places["Ships"]["tokens"][0]["nets"][0]["nested_id"].clone();
        voyage.ship = match holds {
            Holds::Reads | Holds::Takes => of_token(&places),
            Holds::TheWholeSubnet => places["Ships"]["subnet"]["nested_id"].clone(),
            Holds::AtAPort => {
                let dock = places["Dock"]["subnet"]["nested_id"].clone();
                of_token(&voyage.state(json!({"nested_id": dock}))["marking"]["places"])
            }
        };
        assert!(voyage.ship.is_string(), "{places}");
        voyage.known = voyage.says();
        voyage
    }

    fn input(&mut self, input: Input) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn lines(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.input(Input::Request(Request {
            id: "1".into(),
            method: method.into(),
            params,
        }))
    }

    fn state(&mut self, params: Value) -> Value {
        let lines = self.lines("get_state", params);
        lines.last().expect("an answer")["result"].clone()
    }

    /// What the state of the ship says now.
    fn says(&mut self) -> Known {
        let state = self.state(json!({"nested_id": self.ship}));
        Known {
            held_by: state.get("held_by").cloned().unwrap_or(json!([])),
            coming: state["marking"]["places"]["Hatch"]["coming"].clone(),
            path: state["path"].clone(),
            stamp: state["marking_stamp"].as_u64().unwrap(),
        }
    }

    /// The reader reads `lines`, and then knows what the state says.
    fn reads(&mut self, lines: &[Value], step: &str) {
        let mut after = String::new();
        for line in lines {
            let Some(method) = line["method"].as_str() else {
                // A step while an abandoned function goes on lands what is due, and is
                // refused.
                let error = &line["error"]["code"];
                assert!(
                    error.is_null() || error == "function_still_running",
                    "{line}"
                );
                continue;
            };
            if method != "nested" {
                if !["enabled", "clock"].contains(&method) {
                    method.clone_into(&mut after);
                }
                continue;
            }
            let (event, of) = (&line["params"]["event"], &line["params"]["nested_id"]);
            if *of != self.ship {
                continue;
            }
            self.known.path = line["params"]["path"].clone();
            if event["method"] == "enabled" {
                continue;
            }
            let params = &event["params"];
            self.known.stamp += 1;
            assert_eq!(params["marking_stamp"], self.known.stamp, "{line}");
            if event["method"] == "held" {
                self.known.held_by = params["held_by"].clone();
                let coming = params["places"][0]["coming"].clone();
                if !coming.is_null() {
                    self.known.coming = coming.clone();
                }
                self.told
                    .push((after.clone(), params["held_by"].clone(), coming));
            }
        }
        let says = self.says();
        assert_eq!(self.known, says, "after {step:?}: {}", json!(lines));
    }

    fn asks(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.lines(method, params)
    }

    fn sails(&mut self) {
        self.calls += 1;
        self.hands.sail.arrivals(self.calls);
    }

    fn returned(&mut self, functions: usize) -> Vec<Value> {
        self.wakes.take(functions);
        self.input(Input::Returned)
    }

    fn does(&mut self, step: &str) {
        let sail = json!({"transition": "Sail"});
        let watch = json!({"transition": "Watch"});
        let lines = match step {
            "it sails" => {
                let lines = self.asks("fire", sail);
                self.sails();
                lines
            }
            "it is reserved" => self.asks("fire", sail),
            "it is launched" => {
                let lines = self.asks("launch", sail);
                self.sails();
                lines
            }
            "another watches" => {
                let mut lines = self.asks("switch_on", watch.clone());
                lines.extend(self.asks("fire", watch.clone()));
                lines.extend(self.asks("switch_off", watch));
                self.hands.watch.arrivals(1);
                lines
            }
            "the other lands" | "the other function returns" => {
                self.hands.watch.open();
                self.returned(1)
            }
            "the limit passes" => {
                self.hands.source.move_on(MINUTE);
                self.input(Input::Tick)
            }
            "every limit passes" => {
                self.hands.source.move_on(10 * MINUTE);
                self.input(Input::Tick)
            }
            "the function returns" | "it lands" => {
                self.hands.sail.let_one();
                self.returned(1)
            }
            "both functions return" => {
                self.hands.sail.let_one();
                self.hands.watch.open();
                self.returned(2)
            }
            "the next try is due" => {
                let mut lines = self.asks("advance", json!({"by": 60}));
                lines.extend(self.asks("step", json!({})));
                lines
            }
            "the next try begins" => {
                let mut lines = self.asks("advance", json!({"by": 60}));
                lines.extend(self.asks("step", json!({})));
                self.sails();
                lines
            }
            "the deadline passes" => {
                let mut lines = self.asks("switch_off", sail);
                lines.extend(self.asks("advance", json!({"by": 30})));
                lines.extend(self.asks("step", json!({})));
                lines
            }
            "it is cancelled" => self.asks("cancel", json!({"firing": 1})),
            other => panic!("no such step: {other}"),
        };
        self.reads(&lines, step);
    }
}

/// `story` told on the wire, where the lines and the state agree from the first line to the
/// last, and nothing holds the ship at the end: each `held` line.
fn told_alike(story: &str, holds: Holds, declares: Declares) -> Vec<(String, Value, Value)> {
    let mut voyage = Voyage::new(holds, declares);
    for step in story.split(", ") {
        voyage.does(step);
    }
    assert_eq!(voyage.known.held_by, json!([]), "{story} {holds:?}");
    voyage.hands.sail.open();
    voyage.hands.watch.open();
    voyage.told
}

const LANDS: &str =
    "it sails, the limit passes, the function returns, the next try begins, it lands";
const RUNS_OUT_TOO: &str = "it sails, the limit passes, the function returns, the next try begins, \
                            the limit passes, the function returns";
const CANCELLED_AS_IT_GOES_ON: &str =
    "it sails, the limit passes, it is cancelled, the function returns";

/// No host program reaches the net of an [`Owner`], so Python's stories in which the program
/// cancels everything have no twin.
#[test]
fn the_held_lines_and_the_state_say_the_same_through_every_try() {
    for holds in HOLDS {
        for story in [
            LANDS,
            RUNS_OUT_TOO,
            "it sails, the limit passes, the next try is due, the function returns, it lands",
            CANCELLED_AS_IT_GOES_ON,
            "it sails, the limit passes, the function returns, it is cancelled",
        ] {
            told_alike(story, holds, Declares::default());
        }
    }
}

/// The return of the first try's function changes neither for a ship that a token carries:
/// the firing between tries holds it still.
#[test]
fn a_held_line_is_told_where_who_holds_the_net_or_the_room_there_changes() {
    let sails = json!([{"firing": 1, "transition": "Sail"}]);
    let waits = json!([{"firing": 1, "transition": "Sail", "between_tries": true}]);
    let (none, null) = (json!([]), Value::Null);
    for (story, holds, told) in [
        (
            LANDS,
            Holds::Takes,
            vec![
                ("launched", &sails, json!(1)),
                ("try_failed", &waits, null.clone()),
                ("try_launched", &sails, null.clone()),
                ("landed", &none, json!(0)),
            ],
        ),
        (
            LANDS,
            Holds::TheWholeSubnet,
            vec![
                ("try_failed", &waits, null.clone()),
                ("function_returned", &none, null.clone()),
            ],
        ),
        (
            CANCELLED_AS_IT_GOES_ON,
            Holds::Takes,
            vec![
                ("launched", &sails, json!(1)),
                ("try_failed", &waits, null.clone()),
                ("failed", &sails, json!(0)),
                ("function_returned", &none, null.clone()),
            ],
        ),
        (
            CANCELLED_AS_IT_GOES_ON,
            Holds::Reads,
            vec![
                ("launched", &sails, null.clone()),
                ("try_failed", &waits, null.clone()),
                ("failed", &sails, null.clone()),
                ("function_returned", &none, null.clone()),
            ],
        ),
        (
            RUNS_OUT_TOO,
            Holds::Reads,
            vec![
                ("launched", &sails, null.clone()),
                ("try_failed", &waits, null.clone()),
                ("try_launched", &sails, null.clone()),
                ("function_returned", &none, null.clone()),
            ],
        ),
    ] {
        let expected: Vec<_> = told
            .into_iter()
            .map(|(event, held_by, coming)| (event.to_owned(), held_by.clone(), coming))
            .collect();
        assert_eq!(
            told_alike(story, holds, Declares::default()),
            expected,
            "{story} {holds:?}"
        );
    }
}

#[test]
fn the_held_lines_and_the_state_say_the_same_as_a_deadline_passes() {
    let declares = Declares {
        deadline: true,
        ..Declares::default()
    };
    for holds in HOLDS {
        for story in [
            "it sails, the limit passes, the deadline passes, the function returns",
            "it sails, the limit passes, the function returns, the deadline passes",
            "it sails, the deadline passes, the function returns",
        ] {
            told_alike(story, holds, declares);
        }
    }
}

#[test]
fn the_held_lines_and_the_state_say_the_same_of_a_reservation() {
    let declares = Declares {
        waits_for_launch: true,
        ..Declares::default()
    };
    for holds in HOLDS {
        for story in [
            "it is reserved, it is cancelled",
            "it is reserved, it is launched, the limit passes, the function returns, \
             the next try begins, it lands",
        ] {
            told_alike(story, holds, declares);
        }
    }
}

#[test]
fn the_held_lines_and_the_state_say_the_same_beside_a_second_reader() {
    for holds in [Holds::Reads, Holds::AtAPort, Holds::TheWholeSubnet] {
        for story in [
            "it sails, another watches, the limit passes, the other lands, the function returns, \
             the next try begins, it lands",
            "it sails, another watches, the limit passes, the function returns, \
             the next try begins, the other lands, it lands",
            "it sails, another watches, the limit passes, it is cancelled, the other lands, \
             the function returns",
            "it sails, another watches, every limit passes, the function returns, \
             the other function returns, it is cancelled",
            "it sails, another watches, every limit passes, both functions return, \
             the next try begins, it lands",
            "it sails, another watches, every limit passes, it is cancelled, \
             both functions return",
        ] {
            told_alike(story, holds, Declares::default());
        }
    }
}
