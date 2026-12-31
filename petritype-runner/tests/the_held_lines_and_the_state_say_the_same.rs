//! The `held` lines of a net say who holds it, and the room that a firing has in it, as the
//! state of the net does (PROTOCOL.md §7.1, §12.3), through every try of a firing that holds
//! it (`rules/firing.md` 18, 26).
//!
//! `Sail` holds a ship, a net that a token carries, or reads the whole subnet of `Ships`,
//! and has two tries. Its function goes on past its limit, so that it is abandoned, until
//! the test lets it return. `Watch` reads the same ship beside it. In some stories the
//! harbour is a net that a token carries, and `Tow` moves that token from `Field` to `Yard`.
//! Where the ship is at a port of the subnet `Dock`, the stamp of `Dock` moves at each line
//! that changes who holds the ship, and at no other (§12.7).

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

/// What else `Sail` declares, and where the harbour is.
#[derive(Debug, Clone, Copy, Default)]
struct Declares {
    /// A deadline half a minute after its launch.
    deadline: bool,
    waits_for_launch: bool,
    /// The harbour is a net that a token carries, with no `Watch`, and `Tow` moves it.
    towed: bool,
    /// The ship has a transition `Ring`, which comes due a minute after the start.
    bell: bool,
}

/// The gates of `Sail`, `Watch` and `Tow`, and the source of real time.
#[derive(Clone)]
struct Hands {
    sail: Gate,
    watch: Gate,
    tow: Gate,
    source: ManualTime,
}

/// A net whose places `Ships` holds a ship, with room for one crate in its `Hatch`.
fn with_ship(b: &mut NetBuilder, declares: Declares) -> PlaceRef<Net> {
    let ships = b.place_nested::<Net>("Ships");
    b.autonomous(ships, false);
    b.seed(ships, [ship(declares.bell)]);
    ships
}

fn ship(bell: bool) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let hatch = b.place::<String>("Hatch");
    b.capacity(hatch, 1);
    b.port(hatch);
    b.serializable(hatch);
    if bell {
        // Only the program would ring it, since the place of the ship is not autonomous.
        b.transition("Ring", (), (), || {})
            .timing(Timing::after(MINUTE));
    }
    b.build().unwrap()
}

/// The harbour, or, where it is `towed`, the net that holds it.
fn loaded(holds: Holds, declares: Declares, hands: &Hands) -> Net {
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hands.source.clone()));
    if !declares.towed {
        return harbour(b, holds, declares, hands);
    }
    b.exposed();
    let field = b.place_nested::<Net>("Field");
    let yard = b.place_nested::<Net>("Yard");
    b.seed(field, [harbour(NetBuilder::new(), holds, declares, hands)]);
    let tows = hands.tow.clone();
    b.transition(
        "Tow",
        (TakeArc::new(field).named("harbour"),),
        (yard.named("harbour").passing_on("harbour"),),
        move |harbour: Lent<Net>| {
            tows.pass();
            (harbour.pass_on(),)
        },
    );
    b.build().unwrap()
}

/// The harbour, built with `b`.
fn harbour(mut b: NetBuilder, holds: Holds, declares: Declares, hands: &Hands) -> Net {
    b.exposed();
    let (sails, watches) = (hands.sail.clone(), hands.watch.clone());
    let reads = move |_: &Net| sails.pass();
    let (mut sail, watched) = match holds {
        Holds::TheWholeSubnet => {
            let place = b.subnet_place("Ships", ship(declares.bell));
            let arc = || (ReadArc::new(place).named("ship"),);
            if !declares.towed {
                b.transition("Watch", arc(), (), move |_: &Net| watches.pass())
                    .real_time_limit(10 * MINUTE);
            }
            (b.transition("Sail", arc(), (), reads), None)
        }
        Holds::Takes => {
            let ships = with_ship(&mut b, declares);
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
            let ships = with_ship(&mut b, declares);
            let arc = (ReadArc::new(ships).named("ship"),);
            (b.transition("Sail", arc, (), reads), Some((ships, watches)))
        }
        Holds::AtAPort => {
            let mut dock = NetBuilder::new();
            dock.exposed();
            let ships = with_ship(&mut dock, declares);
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
    if let Some((ships, watches)) = watched.filter(|_| !declares.towed) {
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
    /// Of `Dock`, where the ship is at its port: its stamp, and who holds the ship there.
    dock: Option<(u64, Value)>,
}

/// A harbour on the wire, and a reader who took the state of the ship once and then goes by
/// the lines of the ship alone, and for `Dock` by those of the harbour, which alone change its
/// port.
struct Voyage {
    owner: Owner,
    wakes: Wakes,
    hands: Hands,
    holds: Holds,
    declares: Declares,
    /// The harbour where a token carries it, else `null`.
    harbour: Value,
    /// The subnet at whose port the ship is, else `null`.
    dock: Value,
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
            tow: Gate::new(),
            source: ManualTime::new(UNIX_EPOCH),
        };
        let has = hands.clone();
        let entry = NetEntry::new("harbour", move |_: &Params| {
            Ok(loaded(holds, declares, &has))
        });
        let mut owner = Owner::new(vec![entry], StatusCell::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut voyage = Voyage {
            owner,
            wakes,
            hands,
            holds,
            declares,
            harbour: Value::Null,
            dock: Value::Null,
            ship: Value::Null,
            known: Known {
                held_by: json!([]),
                coming: Value::Null,
                path: Value::Null,
                stamp: 0,
                dock: None,
            },
            calls: 0,
            told: Vec::new(),
        };
        let clock = json!({"kind": "simulated", "start": "2026-12-31T09:00:00.000Z", "rate": 0});
        let load = json!({"net": "harbour", "threads": 4, "clock": clock});
        voyage.lines("load", load);
        // Each launches where the story says so alone.
        if declares.towed {
            voyage.lines("switch_off", json!({"transition": "Tow"}));
        } else if holds != Holds::Takes {
            voyage.lines("switch_off", json!({"transition": "Watch"}));
        }
        voyage.follows_the_ship();
        voyage
    }

    /// The reader takes the state of the ship, and goes by its lines from here on.
    fn follows_the_ship(&mut self) {
        let of_token = |places: &Value, place: &str| {
            places[place]["tokens"][0]["nets"][0]["nested_id"].clone()
        };
        let mut places = self.state(json!({}))["marking"]["places"].clone();
        if self.declares.towed {
            self.harbour = of_token(&places, "Field");
            let harbour = json!({"nested_id": self.harbour});
            places = self.state(harbour)["marking"]["places"].clone();
        }
        if self.holds == Holds::AtAPort {
            self.dock = places["Dock"]["subnet"]["nested_id"].clone();
            places = self.state(json!({"nested_id": self.dock}))["marking"]["places"].clone();
        }
        self.ship = match self.holds {
            Holds::TheWholeSubnet => places["Ships"]["subnet"]["nested_id"].clone(),
            Holds::Reads | Holds::Takes | Holds::AtAPort => of_token(&places, "Ships"),
        };
        assert!(self.ship.is_string(), "{places}");
        self.known = self.says();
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

    /// What the state of the ship says now, and that of `Dock`.
    fn says(&mut self) -> Known {
        let state = self.state(json!({"nested_id": self.ship}));
        let dock = (self.holds == Holds::AtAPort).then(|| {
            let dock = self.state(json!({"nested_id": self.dock}));
            let ship = &dock["marking"]["places"]["Ships"]["tokens"][0];
            let held_by = ship.get("held_by").cloned().unwrap_or(json!([]));
            (dock["marking_stamp"].as_u64().unwrap(), held_by)
        });
        Known {
            held_by: state.get("held_by").cloned().unwrap_or(json!([])),
            coming: state["marking"]["places"]["Hatch"]["coming"].clone(),
            path: state["path"].clone(),
            stamp: state["marking_stamp"].as_u64().unwrap(),
            dock,
        }
    }

    /// The reader reads `lines`, and then knows what the state says. A harbour that has
    /// moved tells no new path of the ship in it, so the path is compared where a line of the
    /// ship has told it.
    fn reads(&mut self, lines: &[Value], step: &str) {
        let mut after = String::new();
        let mut path_told = !self.declares.towed;
        for (at, line) in lines.iter().enumerate() {
            self.reads_of_the_dock(line, &lines[at + 1..]);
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
            path_told = true;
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
        if !path_told {
            self.known.path = says.path.clone();
        }
        assert_eq!(self.known, says, "after {step:?}: {}", json!(lines));
    }

    /// The reader reads of `Dock` in `line`, where it tells an event of the harbour. The stamp
    /// of `Dock` moves, by one, exactly where the lines of the ship that come `next`, before
    /// another event of the harbour, change who holds the ship.
    fn reads_of_the_dock(&mut self, line: &Value, next: &[Value]) {
        let Some((stamp, _)) = self.known.dock else {
            return;
        };
        let harbour = self.harbour.clone();
        let of_the_harbour = |line: &Value| {
            let nested = line["method"] == "nested";
            let event = if nested {
                &line["params"]["event"]
            } else {
                line
            };
            let there = if harbour.is_null() {
                !nested
            } else {
                line["params"]["nested_id"] == harbour
            };
            let changes = event["params"].get("firing").is_some();
            (there && changes).then(|| event["params"].clone())
        };
        let Some(params) = of_the_harbour(line) else {
            return;
        };
        let told = next
            .iter()
            .take_while(|line| of_the_harbour(line).is_none())
            .filter(|line| line["params"]["nested_id"] == self.ship)
            .map(|line| &line["params"]["event"])
            .filter(|event| event["method"] == "held")
            .last()
            .map(|event| event["params"]["held_by"].clone());
        let changed = told.filter(|held_by| *held_by != self.known.held_by);
        let stamps = params.get("subnet_marking_stamps");
        let expected = changed.is_some().then(|| json!({"Dock": stamp + 1}));
        assert_eq!(stamps, expected.as_ref(), "the stamp of `Dock`: {line}");
        if let Some(held_by) = changed {
            self.known.dock = Some((stamp + 1, held_by));
        }
    }

    fn asks(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.lines(method, params)
    }

    /// Asks this of the harbour, wherever it is.
    fn asks_the_harbour(&mut self, method: &str, mut params: Value) -> Vec<Value> {
        if self.declares.towed {
            params["nested_id"] = self.harbour.clone();
        }
        self.lines(method, params)
    }

    /// A `fire` names no transition of a net inside, so it leaves the choice to the net there.
    fn fires_sail(&mut self) -> Vec<Value> {
        let named = json!({"transition": "Sail"});
        self.asks(
            "fire",
            if self.declares.towed {
                json!({})
            } else {
                named
            },
        )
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
        let tow = json!({"transition": "Tow"});
        let lines = match step {
            "it sails" => {
                let lines = self.fires_sail();
                self.sails();
                lines
            }
            "it is reserved" => self.fires_sail(),
            "it is launched" => {
                let lines = self.asks_the_harbour("launch", sail);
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
            // Nothing lands or fails in the harbour while `Tow` holds it.
            "the limit passes on the way" => {
                self.hands.source.move_on(MINUTE);
                Vec::new()
            }
            "the harbour is towed" => {
                let mut lines = self.asks("switch_on", tow.clone());
                lines.extend(self.asks("fire", tow.clone()));
                lines.extend(self.asks("switch_off", tow));
                self.hands.tow.arrivals(1);
                lines
            }
            "the harbour arrives" => {
                self.hands.tow.open();
                self.returned(1)
            }
            "the harbour is reset" => {
                self.asks("reset", json!({}));
                self.follows_the_ship();
                Vec::new()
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
            "a minute passes" => self.asks("advance", json!({"by": 60})),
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
            "it is cancelled" => self.asks_the_harbour("cancel", json!({"firing": 1})),
            other => panic!("no such step: {other}"),
        };
        self.reads(&lines, step);
        if step == "the harbour arrives" {
            assert_eq!(self.known.path[0]["place"], "Yard", "{:?}", self.known);
        }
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

/// An abandoned function takes its place among the holders by when it was launched, where the
/// firing had it by when it was reserved.
#[test]
fn a_held_line_lists_an_abandoned_function_where_the_state_does() {
    let declares = Declares {
        waits_for_launch: true,
        ..Declares::default()
    };
    for holds in [Holds::Reads, Holds::AtAPort] {
        let story = "it is reserved, a minute passes, another watches, a minute passes, \
                     it is launched, the limit passes, it is cancelled, the other lands, \
                     the function returns";
        let told = told_alike(story, holds, declares);
        let (_, failed, _) = told.iter().find(|(event, ..)| event == "failed").unwrap();
        let listed: Vec<&Value> = failed
            .as_array()
            .unwrap()
            .iter()
            .map(|by| &by["transition"])
            .collect();
        assert_eq!(listed, ["Watch", "Sail"], "{holds:?}");
    }
}

#[test]
fn a_function_of_the_net_before_a_reset_holds_no_ship_of_the_net_after_it() {
    let story = "it sails, the limit passes, the harbour is reset, the function returns";
    for holds in HOLDS {
        let told = told_alike(story, holds, Declares::default());
        let returned = |(after, ..): &(String, Value, Value)| after == "function_returned";
        assert!(!told.iter().any(returned), "{holds:?}: {told:?}");
    }
}

#[test]
fn the_held_lines_and_the_state_say_the_same_as_the_net_around_the_ship_is_moved() {
    let declares = Declares {
        towed: true,
        ..Declares::default()
    };
    for holds in HOLDS {
        for story in [
            "it sails, the limit passes, the function returns, the harbour is towed, \
             the harbour arrives, the next try begins, it lands",
            "it sails, the harbour is towed, the limit passes on the way, the harbour arrives, \
             the function returns, the next try begins, it lands",
            "it sails, the limit passes, the function returns, the harbour is towed, \
             the next try is due, the harbour arrives, it lands",
        ] {
            told_alike(story, holds, declares);
        }
    }
}

/// Every `held` line gives the way to the ship from where the harbour is now, whatever
/// brought it there while the firing held the ship.
#[test]
fn a_held_line_gives_the_way_through_a_harbour_that_has_moved() {
    for holds in HOLDS {
        for (waits_for_launch, story) in [
            (
                false,
                "it sails, the limit passes, the function returns, the harbour is towed, \
                 the harbour arrives, it is cancelled",
            ),
            (
                false,
                "it sails, the harbour is towed, the harbour arrives, the limit passes, \
                 it is cancelled, the function returns",
            ),
            (
                false,
                "it sails, the harbour is towed, the harbour arrives, it lands",
            ),
            (
                true,
                "it is reserved, the harbour is towed, the harbour arrives, it is launched, \
                 it lands",
            ),
            (
                true,
                "it is reserved, the harbour is towed, the harbour arrives, it is cancelled",
            ),
        ] {
            let declares = Declares {
                waits_for_launch,
                towed: true,
                ..Declares::default()
            };
            told_alike(story, holds, declares);
        }
    }
}

/// What can launch in a ship that a firing took is told by the ship's `enabled` line, as the
/// clock is moved on, at the way through the place where the harbour is now.
#[test]
fn an_enabled_line_of_a_ship_taken_gives_the_way_through_a_harbour_that_has_moved() {
    let declares = Declares {
        towed: true,
        bell: true,
        ..Declares::default()
    };
    let mut voyage = Voyage::new(Holds::Takes, declares);
    for step in ["it sails", "the harbour is towed", "the harbour arrives"] {
        voyage.does(step);
    }
    let lines = voyage.asks("advance", json!({"by": 60}));
    let told = lines.iter().find(|line| {
        let params = &line["params"];
        params["nested_id"] == voyage.ship && params["event"]["method"] == "enabled"
    });
    let told = told.unwrap_or_else(|| panic!("no enabled of the ship: {}", json!(lines)));
    assert_eq!(told["params"]["path"][0]["place"], "Yard", "{told}");
    voyage.does("it lands");
}
