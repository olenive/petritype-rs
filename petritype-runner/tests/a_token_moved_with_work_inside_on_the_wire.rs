//! On the wire a token is moved while a function runs in the net it carries
//! (`rules/nets-inside-nets.md` 20, PROTOCOL.md §12.3): the launch inside is
//! told at the old place and its landing at the new, under one nested id, by
//! a request and by a started net alike; a limit passed meanwhile is told as
//! the net is let go, and no timer runs for it before; and a reset ends both
//! firings. No test sleeps: functions wait at gates, and real time is moved
//! by hand.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use petritype::{Clock, Lent, ManualTime, Net, NetBuilder, TakeArc, Timing};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

use crate::gate;

use gate::{Gate, Wakes, settle};

const SECOND: Duration = Duration::from_secs(1);

/// A player whose `Load` fails its first try, and passes `gate` in its second,
/// a second later, its real-time limit five seconds.
fn player(gate: &Gate) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let ask = b.place::<u32>("Ask");
    let data = b.place::<u32>("Data");
    b.port(ask);
    b.serializable(ask);
    b.serializable(data);
    b.seed(ask, [1]);
    let (held, calls) = (gate.clone(), AtomicU32::new(0));
    b.transition(
        "Load",
        (TakeArc::new(ask).named("x"),),
        (data.named("y"),),
        move |x: Lent<u32>| {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(std::io::Error::other("the line is busy"));
            }
            held.pass();
            Ok((*x,))
        },
    )
    .tries(2)
    .wait_between_tries(Timing::after(SECOND))
    .real_time_limit(5 * SECOND);
    b.exposed();
    Ok(b.build()?)
}

struct H {
    owner: Owner,
    wakes: Wakes,
    hand: ManualTime,
    loads: Gate,
    assigns: Gate,
}

impl H {
    /// The hall loaded: `Assign`, which passes a gate, moves the player from
    /// `Waiting` to `Lobby`.
    fn new() -> H {
        let hand = ManualTime::new(UNIX_EPOCH + Duration::from_secs(1_893_456_000));
        let (load, assign, source) = (Gate::new(), Gate::new(), hand.clone());
        let (loads, assigns) = (load.clone(), assign.clone());
        let hall = move |_: &Params| -> Result<Net, LoadError> {
            let mut b = NetBuilder::new();
            b.clock(Clock::real().source(source.clone()));
            let waiting = b.place_nested::<Net>("Waiting");
            let lobby = b.place_nested::<Net>("Lobby");
            b.seed(waiting, [player(&loads)?]);
            let held = assigns.clone();
            b.transition(
                "Assign",
                (TakeArc::new(waiting).named("p"),),
                (lobby.named("q").passing_on("p"),),
                move |p: Lent<Net>| {
                    held.pass();
                    (p.pass_on(),)
                },
            );
            b.exposed();
            Ok(b.build()?)
        };
        let nets = vec![NetEntry::new("hall", hall)];
        let mut owner = Owner::new(nets, Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            hand,
            loads: load,
            assigns: assign,
        };
        let lines = h.send("load", json!({"net": "hall"}));
        assert_eq!(lines.last().unwrap()["result"]["status"], "loaded");
        h
    }

    fn feed(&mut self, input: Input) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.feed(Input::Request(Request {
            id: "1".into(),
            method: method.into(),
            params,
        }))
    }

    /// `Load` in flight in the player's net, in its second try, which the
    /// runner launches once it is due and waits for no more than for its own
    /// firings, as a request waits for one a fire launches inside.
    fn load(&mut self) -> Vec<Value> {
        self.send("fire", json!({}));
        self.wakes.take(1);
        self.hand.move_on(SECOND);
        self.feed(Input::Tick)
    }

    fn state(&mut self, params: Value) -> Value {
        let lines = self.send("get_state", params);
        lines.last().unwrap()["result"].clone()
    }

    fn of_the_player(&mut self) -> Value {
        let state = self.state(json!({}));
        state["marking"]["places"]["Waiting"]["tokens"][0]["nets"][0]["nested_id"].clone()
    }

    /// The next function returns, and the runner is told.
    fn returned(&mut self) -> Vec<Value> {
        self.wakes.take(1);
        self.feed(Input::Returned)
    }
}

/// The moments of each firing told in `lines`, one of the player's with the
/// place the player is in.
fn story(lines: &[Value], player: &Value) -> Vec<String> {
    let told = |event: &Value| {
        let method = event["method"].as_str()?;
        ["launched", "try_launched", "landed", "failed"]
            .contains(&method)
            .then(|| {
                format!(
                    "{method} {}",
                    event["params"]["transition"].as_str().unwrap()
                )
            })
    };
    lines
        .iter()
        .filter_map(|line| {
            if line["method"] != "nested" {
                return told(line);
            }
            assert_eq!(line["params"]["nested_id"], *player);
            let place = line["params"]["path"][0]["place"].as_str().unwrap();
            Some(format!("{} at {place}", told(&line["params"]["event"])?))
        })
        .collect()
}

const MOVED: [&str; 4] = [
    "try_launched Load at Waiting",
    "launched Assign",
    "landed Assign",
    "landed Load at Lobby",
];

/// `Load` returns while `Assign` has the player: the runner waits for the
/// move, and tells the work's landing after it, though both came in one
/// call.
#[test]
fn the_work_is_launched_at_the_old_place_and_lands_at_the_new() {
    let mut h = H::new();
    let player = h.of_the_player();
    let mut lines = h.load();
    lines.extend(h.send("fire", json!({"transition": "Assign"})));
    h.loads.open();
    lines.extend(h.returned());
    assert_eq!(story(&lines, &player), MOVED[..2]);
    h.assigns.open();
    lines.extend(h.returned());
    assert_eq!(story(&lines, &player), MOVED);
    let state = h.state(json!({"nested_id": player}));
    assert_eq!(state["marking"]["places"]["Data"]["count"], 1);
}

#[test]
fn a_started_net_moves_the_token_and_lands_the_work() {
    let mut h = H::new();
    let player = h.of_the_player();
    let mut lines = h.load();
    lines.extend(h.send("start", json!({})));
    assert_eq!(story(&lines, &player), MOVED[..2]);
    h.loads.open();
    lines.extend(h.returned());
    h.assigns.open();
    lines.extend(h.returned());
    assert_eq!(story(&lines, &player), MOVED);
}

/// The limit of `Load` passes while `Assign` has the player: the runner sets
/// no timer for it from then, which would come due at once and for good, and
/// the landing of `Assign` fails it, naming `Assign`.
#[test]
fn a_limit_passed_during_the_move_wakes_nothing_and_is_told_as_the_net_is_let_go() {
    let mut h = H::new();
    let player = h.of_the_player();
    let mut lines = h.load();
    h.loads.arrivals(1);
    lines.extend(h.send("fire", json!({"transition": "Assign"})));
    assert_eq!(h.owner.wake_in(), Some(5 * SECOND));
    h.hand.move_on(6 * SECOND);
    lines.extend(h.feed(Input::Tick));
    assert_eq!(story(&lines, &player), MOVED[..2]);
    let wakes = h.owner.wake_in().expect("Assign has a limit of its own");
    assert!(wakes > 60 * SECOND, "{wakes:?}");
    h.assigns.open();
    let ended = h.returned();
    assert_eq!(
        story(&ended, &player),
        ["landed Assign", "failed Load at Lobby"]
    );
    let failed = ended
        .iter()
        .find(|line| line["params"]["event"]["method"] == "failed")
        .unwrap();
    let error = failed["params"]["event"]["params"]["error"]
        .as_str()
        .unwrap();
    assert!(
        error.ends_with(
            "; its limit passed 5 s after its launch, and it failed late, since firing 1 of \
             transition \"Assign\" of net \"hall\" held its net"
        ),
        "{error}"
    );
    h.loads.open();
}

#[test]
fn a_reset_during_a_move_ends_both_firings_and_the_net_fires_again_once_their_functions_return() {
    let mut h = H::new();
    let player = h.of_the_player();
    h.load();
    h.loads.arrivals(1);
    h.send("fire", json!({"transition": "Assign"}));
    h.assigns.arrivals(1);
    let lines = h.send("reset", json!({}));
    assert!(lines.last().unwrap().get("result").is_some(), "{lines:?}");
    assert_eq!(
        story(&lines, &player),
        ["failed Assign", "failed Load at Waiting"]
    );
    let refused = h.send("fire", json!({"transition": "Assign"}));
    assert_eq!(
        refused.last().unwrap()["error"]["code"],
        "function_still_running"
    );
    h.assigns.open();
    h.returned();
    let refused = h.send("fire", json!({"transition": "Assign"}));
    assert_eq!(
        refused.last().unwrap()["error"]["code"],
        "function_still_running",
        "Load's function runs on"
    );
    h.loads.open();
    h.returned();
    let player = h.of_the_player();
    h.send("fire", json!({"transition": "Assign"}));
    let landed = h.returned();
    assert_eq!(story(&landed, &player), ["landed Assign"]);
}
