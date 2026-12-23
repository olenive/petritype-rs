//! What a net waits for, told over the wire (PROTOCOL.md §5 `waiting`):
//! the library's answer as an object of its fields, carried by a stop, by
//! `idle` and by a state, where a reading moves no stamp. A stop says
//! `waiting` with the object, and `next_due` where that is the clock, or
//! `no_enabled_transitions` where nothing waits; a started net stops as its
//! library's run ends. Paths run from the loaded net down, with the nested
//! id of the net they lead to, instants are written as the wire writes them
//! and a token's id is a string. No test sleeps: clocks stand still, and
//! gates hold functions open.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petritype::drivers::{self, Limits, Mode};
use petritype::{Lent, Net, NetBuilder, ReadArc, Stepping, TakeArc, Timing, Waiting};
use petritype_runner::protocol::Request;
use petritype_runner::{
    Host, Hosting, Input, LoadError, NetEntry, Outgoing, Owner, Params, StatusCell,
};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, Wakes, settle};

/// The start of every simulated clock here.
const START: &str = "2030-01-01T00:00:00.000Z";

fn start() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_893_456_000)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// The instant `seconds` after the start, as the wire writes it.
fn at(seconds: u64) -> String {
    format!("2030-01-01T00:{:02}:{:02}.000Z", seconds / 60, seconds % 60)
}

/// A clock that stands still at the start.
fn still() -> Value {
    json!({"kind": "simulated", "start": START})
}

/// `name`, inline, which takes from a place of its own, `{name} in`, seeded
/// with one token.
fn with_token<'b>(b: &'b mut NetBuilder, name: &str) -> petritype::TransitionBuilder<'b> {
    let place = b.place::<u32>(format!("{name} in"));
    b.seed(place, [1]);
    let mut transition = b.transition(
        name,
        (TakeArc::new(place).named("in"),),
        (),
        |_: Lent<u32>| {},
    );
    transition.inline();
    transition
}

/// What declines its first call: `Charge`'s transition function.
#[derive(Debug)]
struct Declined;

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("declined")
    }
}

impl std::error::Error for Declined {}

/// `Hold`, which waits for its launch, and, where `ring`, `Ring`, timed ten
/// seconds on.
fn desk(ring: bool) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    with_token(&mut b, "Hold").waits_for_launch();
    if ring {
        with_token(&mut b, "Ring").timing(Timing::after(secs(10)));
    }
    Ok(b.build()?)
}

/// `Ring` alone, timed ten seconds on.
fn bell() -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    with_token(&mut b, "Ring").timing(Timing::after(secs(10)));
    Ok(b.build()?)
}

/// `Post`, which can fire once.
fn post() -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    with_token(&mut b, "Post");
    Ok(b.build()?)
}

/// `Charge`, inline, two tries twenty seconds apart, its first call
/// declined.
fn till() -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    b.seed(orders, [7]);
    let calls = Arc::new(Mutex::new(0));
    b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (),
        move |_: Lent<u32>| {
            let mut calls = calls.lock().unwrap();
            *calls += 1;
            if *calls == 1 { Err(Declined) } else { Ok(()) }
        },
    )
    .inline()
    .tries(2)
    .wait_between_tries(Timing::after(secs(20)));
    Ok(b.build()?)
}

/// `Carried`, timed twenty seconds on, in the net of a token of `Shelf`, a
/// passive place, which no run fires in; and `Hold`, which waits for its
/// launch. On a clock that stands still at the start.
fn shelf() -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.clock(petritype::Clock::simulated(start()));
    let mut carried = NetBuilder::new();
    with_token(&mut carried, "Carried").timing(Timing::after(secs(20)));
    let shelf = b.place_nested::<Net>("Shelf");
    b.stepping(shelf, Stepping::Passive);
    b.seed(shelf, [carried.build()?]);
    with_token(&mut b, "Hold").waits_for_launch();
    Ok(b.build()?)
}

/// `Ring`, timed ten seconds on, in the net of a token of `Tills`.
fn tills() -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let mut inner = NetBuilder::new();
    with_token(&mut inner, "Ring").timing(Timing::after(secs(10)));
    let tills = b.place_nested::<Net>("Tills");
    b.seed(tills, [inner.build()?]);
    Ok(b.build()?)
}

/// `Look`, which reads `Light`'s token and waits at `gate`, and `Change`,
/// which would take it.
fn light(gate: &Gate) -> Result<Net, LoadError> {
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let light = b.place::<u32>("Light");
    b.seed(light, [1]);
    b.transition(
        "Look",
        (ReadArc::new(light).named("light"),),
        (),
        move |_: &u32| held.pass(),
    );
    b.transition(
        "Change",
        (TakeArc::new(light).named("light"),),
        (),
        |_: Lent<u32>| {},
    );
    Ok(b.build()?)
}

/// `Shelf`, with a toy net that can always tick, and `Peek`, which reads
/// the toy and waits at `gate`; the toy takes its turn after the net's.
fn toys(gate: &Gate) -> Result<Net, LoadError> {
    let held = gate.clone();
    let mut toy = NetBuilder::new();
    toy.transition("Tick", (), (), || ()).inline();
    let mut b = NetBuilder::new();
    let shelf = b.place_nested::<Net>("Shelf");
    b.stepping(shelf, Stepping::OuterFirst);
    b.seed(shelf, [toy.build()?]);
    b.transition(
        "Peek",
        (ReadArc::new(shelf).named("toy"),),
        (),
        move |_: &Net| held.pass(),
    );
    Ok(b.build()?)
}

/// How `office`'s `Glance` holds the letter it reads.
#[derive(Debug, Clone, Copy)]
enum Glance {
    /// In flight, its transition function held at the gate.
    InFlight,
    /// Reserved, as it waits for its launch.
    Reserved,
    /// Between tries: inline, its first call declined, its next try twenty
    /// seconds on.
    BetweenTries,
}

/// `Desk`, a subnet place whose net's port `Inbox` holds a letter that its
/// `File` would take, and `Glance`, a transition of the net around, which
/// reads the letter through the port and holds it as `glance` says.
fn office(gate: &Gate, glance: Glance) -> Result<Net, LoadError> {
    let held = gate.clone();
    let mut desk = NetBuilder::new();
    let inbox = desk.place::<u32>("Inbox");
    desk.port(inbox);
    desk.seed(inbox, [1]);
    desk.transition(
        "File",
        (TakeArc::new(inbox).named("letter"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline();
    let mut b = NetBuilder::new();
    let desk = b.subnet_place("Desk", desk.build()?);
    let window = b.port_of::<u32>(desk, "Inbox");
    let calls = Mutex::new(0);
    let mut transition = b.transition(
        "Glance",
        (ReadArc::new(window).named("letter"),),
        (),
        move |_: &u32| {
            let mut calls = calls.lock().unwrap();
            *calls += 1;
            match glance {
                Glance::InFlight => held.pass(),
                Glance::BetweenTries if *calls == 1 => return Err(Declined),
                _ => {}
            }
            Ok(())
        },
    );
    match glance {
        Glance::InFlight => {}
        Glance::Reserved => {
            transition.waits_for_launch();
        }
        Glance::BetweenTries => {
            transition
                .inline()
                .tries(2)
                .wait_between_tries(Timing::after(secs(20)));
        }
    }
    Ok(b.build()?)
}

struct H {
    owner: Owner,
    wakes: Wakes,
    next: u64,
}

impl H {
    fn new(gate: &Gate) -> H {
        let (a, b, c) = (gate.clone(), gate.clone(), gate.clone());
        let nets = vec![
            NetEntry::new("desk", |_: &Params| desk(false)),
            NetEntry::new("desk-ring", |_: &Params| desk(true)),
            NetEntry::new("desk-24/7", |_: &Params| desk(false)).hosting(Hosting::Continuous),
            NetEntry::new("bell", |_: &Params| bell()),
            NetEntry::new("post", |_: &Params| post()),
            NetEntry::new("post-24/7", |_: &Params| post()).hosting(Hosting::Continuous),
            NetEntry::new("till", |_: &Params| till()),
            NetEntry::new("shelf", |_: &Params| shelf()),
            NetEntry::new("tills", |_: &Params| tills()),
            NetEntry::new("light", move |_: &Params| light(&a)),
            NetEntry::new("toys", move |_: &Params| toys(&b)),
            NetEntry::new("office", move |_: &Params| office(&c, Glance::InFlight)),
            NetEntry::new("office-reserved", |_: &Params| {
                office(&Gate::new(), Glance::Reserved)
            }),
            NetEntry::new("office-tries", |_: &Params| {
                office(&Gate::new(), Glance::BetweenTries)
            }),
        ];
        H::serving(nets)
    }

    /// One that serves the net `make` builds, as `name`.
    fn of(
        name: &'static str,
        make: impl Fn(&Params) -> Result<Net, LoadError> + Send + Sync + 'static,
    ) -> H {
        H::serving(vec![NetEntry::new(name, make)])
    }

    fn serving(nets: Vec<NetEntry>) -> H {
        let mut owner = Owner::new(nets, StatusCell::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        H {
            owner,
            wakes,
            next: 0,
        }
    }

    fn raw(&mut self, input: Input) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        self.raw(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }))
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let last = lines.last().unwrap();
        assert!(last.get("result").is_some(), "{method}: {lines:#?}");
        last["result"].clone()
    }

    fn load(&mut self, net: &str) {
        self.result("load", json!({"net": net, "threads": 4, "clock": still()}));
    }

    fn state(&mut self) -> Value {
        self.result("get_state", json!({}))
    }
}

/// The params of the first line of `method` among `lines`.
fn first<'a>(lines: &'a [Value], method: &str) -> &'a Value {
    &lines
        .iter()
        .find(|line| line["method"] == method)
        .unwrap_or_else(|| panic!("a {method}: {lines:#?}"))["params"]
}

/// What `Ring`, timed ten seconds on, makes a net wait for, said where.
fn ring(said_where: &str) -> Value {
    json!({
        "kind": "clock",
        "words": format!("waits for the clock: transition \"Ring\" is due to fire at {}{said_where}", at(10)),
        "transition": "Ring",
        "at": at(10),
        "what": "fire",
        "switched_off": false,
    })
}

/// What a reserved `Hold`, firing 1, makes a net wait for.
fn hold() -> Value {
    json!({
        "kind": "launch",
        "words": "firing 1 of transition \"Hold\" waits for a launch",
        "firing": 1,
        "transition": "Hold",
    })
}

// ----- stops ---------------------------------------------------------------------------

/// A started net at rest stops `waiting` with what it waits for: a launch,
/// with no `next_due`; a launch with the clock beside it, still with no
/// `next_due`; the clock, with `next_due`.
#[test]
fn a_stop_says_what_the_net_waits_for() {
    let mut h = H::new(&Gate::new());
    h.load("desk");
    let lines = h.send("start", json!({}));
    assert_eq!(
        first(&lines, "execution_stopped"),
        &json!({"reason": "waiting", "waiting": hold(), "marking_stamp": 1, "running": false, "running_stamp": 2})
    );

    let mut h = H::new(&Gate::new());
    h.load("desk-ring");
    let lines = h.send("start", json!({}));
    let mut with_clock = hold();
    with_clock["clock"] = ring("");
    assert_eq!(
        first(&lines, "execution_stopped"),
        &json!({"reason": "waiting", "waiting": with_clock, "marking_stamp": 1,
                "running": false, "running_stamp": 2})
    );

    let mut h = H::new(&Gate::new());
    h.load("bell");
    let lines = h.send("start", json!({}));
    assert_eq!(
        first(&lines, "execution_stopped"),
        &json!({"reason": "waiting", "next_due": at(10), "waiting": ring(""),
                "marking_stamp": 0, "running": false, "running_stamp": 2})
    );
}

/// A firing between tries whose transition is switched off, with no
/// deadline, stops a started net `waiting` for its switch, where it stopped
/// `no_enabled_transitions`, which now means nothing waits.
#[test]
fn a_firing_that_waits_for_its_switch_stops_a_net_waiting() {
    let mut h = H::new(&Gate::new());
    h.load("till");
    let lines = h.send("fire", json!({"transition": "Charge"}));
    assert!(
        lines.iter().any(|line| line["method"] == "try_failed"),
        "{lines:#?}"
    );
    h.result("switch_off", json!({"transition": "Charge"}));
    let lines = h.send("start", json!({}));
    let stopped = first(&lines, "execution_stopped");
    assert_eq!(stopped["reason"], "waiting", "{lines:#?}");
    assert_eq!(
        stopped["waiting"],
        json!({
            "kind": "switch",
            "words": "firing 1 of transition \"Charge\" waits between tries for its transition to be switched on",
            "firing": 1,
            "transition": "Charge",
        })
    );
    assert!(stopped.get("next_due").is_none(), "{stopped}");

    h.load("post");
    let lines = h.send("start", json!({}));
    let stopped = first(&lines, "execution_stopped");
    assert_eq!(stopped["reason"], "no_enabled_transitions", "{lines:#?}");
    assert!(stopped.get("waiting").is_none(), "nothing waits: {stopped}");
}

/// A run given `until` on a clock that stands still that cannot bring about
/// something due, `Carried` in a passive place's net, stops there,
/// `waiting` for the clock for it, at the reading, beside the reservation
/// where `Hold` is reserved: what the library's run given `until` says.
#[test]
fn a_run_given_until_stops_as_the_library_s_run_ends() {
    for reserved in [false, true] {
        let mut h = H::new(&Gate::new());
        h.load("shelf");
        if !reserved {
            h.result("switch_off", json!({"transition": "Hold"}));
        }
        let lines = h.send("start", json!({"until": at(60)}));
        let stopped = first(&lines, "execution_stopped");
        assert_eq!(stopped["reason"], "waiting", "{reserved}: {lines:#?}");
        let mut net = shelf().unwrap();
        if !reserved {
            let hold = net.transition_named("Hold").unwrap();
            net.switch_off(hold).unwrap();
        }
        let limits = Limits {
            until: Some(start() + secs(60)),
            ..Limits::default()
        };
        let summary = drivers::run(&mut net, Mode::Sequential, limits).unwrap();
        let stuck = match &summary.waiting {
            Some(Waiting::Launch(launch)) if reserved => {
                assert_eq!(stopped["waiting"]["kind"], "launch", "{stopped}");
                assert_eq!(stopped["waiting"]["words"], launch.words, "{stopped}");
                assert!(stopped.get("next_due").is_none(), "{stopped}");
                stopped["waiting"]["clock"].clone()
            }
            Some(Waiting::Clock(_)) if !reserved => {
                assert_eq!(stopped["next_due"], at(20), "{stopped}");
                stopped["waiting"].clone()
            }
            other => panic!("{reserved}: {other:?}"),
        };
        let state = h.state();
        let carried = &state["marking"]["places"]["Shelf"]["tokens"][0];
        let (token, nested_id) = (
            carried["id"].as_str().unwrap().to_owned(),
            carried["nets"][0]["nested_id"].clone(),
        );
        assert_eq!(
            stuck,
            json!({
                "kind": "clock",
                "words": format!(
                    "waits for the clock: transition \"Carried\" has been due to fire since {} (in \
                     the net of token {token} of place \"Shelf\")",
                    at(20)
                ),
                "transition": "Carried",
                "path": [{"place": "Shelf", "token": token, "net": ""}],
                "nested_id": nested_id,
                "at": at(20),
                "what": "fire",
                "switched_off": false,
            }),
            "{reserved}: the run's stop"
        );
        let library = match &summary.waiting {
            Some(Waiting::Launch(launch)) => launch.clock.clone().unwrap(),
            Some(Waiting::Clock(clock)) => clock.clone(),
            _ => unreachable!(),
        };
        assert_eq!(
            stuck["words"], library.words,
            "{reserved}: as the library's run"
        );
    }
}

// ----- idle ----------------------------------------------------------------------------

/// A `"24/7"` net at rest idles, carrying what it waits for where it
/// waits, and nothing where nothing does.
#[test]
fn idle_says_what_the_net_waits_for() {
    let mut h = H::new(&Gate::new());
    h.load("desk-24/7");
    let lines = h.send("start", json!({}));
    assert_eq!(
        first(&lines, "idle"),
        &json!({"idle_since": START, "waiting": hold(), "marking_stamp": 1, "running": true, "running_stamp": 1})
    );
    h.load("post-24/7");
    let lines = h.send("start", json!({}));
    let idle = first(&lines, "idle");
    assert!(idle.get("waiting").is_none(), "{idle}");
}

// ----- states --------------------------------------------------------------------------

/// A state tells what the net waits for as a reading, which moves no
/// stamp; a net that waits for nothing has no `waiting`.
#[test]
fn a_state_tells_what_the_net_waits_for() {
    let mut h = H::new(&Gate::new());
    h.load("post");
    assert!(h.state().get("waiting").is_none(), "Post can launch");
    h.result("fire", json!({"transition": "Post", "wait": true}));
    assert!(h.state().get("waiting").is_none(), "quiescent");

    h.load("desk");
    h.result("fire", json!({"transition": "Hold"}));
    let state = h.state();
    assert_eq!(state["waiting"], hold());
    assert_eq!(
        h.state()["marking_stamp"],
        state["marking_stamp"],
        "a reading moves no stamp"
    );

    h.load("till");
    h.send("fire", json!({"transition": "Charge"}));
    assert_eq!(
        h.state()["waiting"],
        json!({
            "kind": "clock",
            "words": format!(
                "waits for the clock: the next try of firing 1 of transition \"Charge\" is due at {}",
                at(20)
            ),
            "firing": 1,
            "transition": "Charge",
            "at": at(20),
            "what": "try",
            "switched_off": false,
        }),
        "a try due later"
    );
}

/// `Charge`'s next try is due in the net of a passive place, which a run
/// launches though it fires nothing new there: the state carries no
/// `waiting`, `Hold` reserved beside it (`rules/time.md` 20). No request
/// leaves a firing between tries in a passive place's net, so the net is a
/// host program's, which fires there itself; once the try has landed, the
/// state waits for `Hold`'s launch.
#[test]
fn a_state_carries_no_waiting_where_a_try_is_due_in_a_passive_net() {
    let mut b = NetBuilder::new();
    b.clock(petritype::Clock::simulated(start()));
    let lot = b.place_nested::<Net>("Lot");
    b.stepping(lot, Stepping::Passive);
    b.seed(lot, [till().unwrap()]);
    let hold_id = with_token(&mut b, "Hold").waits_for_launch().id();
    let mut host = Host::new("lot", b.build().unwrap());
    let state = |host: &mut Host| -> Value {
        let request = json!({"id": "q", "method": "get_state", "params": {}}).to_string();
        let answer: Value = serde_json::from_str(&host.request(&request)[0]).unwrap();
        answer["result"].clone()
    };
    host.change(|net| {
        assert!(net.fire(hold_id).unwrap().expect("named").is_reserved());
        let token = net.tokens(lot.id()).next().unwrap().0;
        let firing = net
            .nested_scope(lot.id(), token, |nets| {
                let charge = nets[0].1.transition_named("Charge").unwrap();
                nets[0].1.fire(charge)
            })
            .unwrap()
            .unwrap()
            .expect("named");
        assert!(firing.is_between_tries());
        net.advance().unwrap();
    });
    let now = state(&mut host);
    assert_eq!(now["clock"]["now"], at(20));
    assert!(now.get("waiting").is_none(), "the try is due: {now}");

    host.change(|net| drivers::run(net, Mode::Sequential, Limits::default()).unwrap());
    assert_eq!(state(&mut host)["waiting"], hold());
}

/// What a net inside waits for is told with its path from the loaded net
/// and its nested id, in the loaded net's state and in its own.
#[test]
fn what_a_net_inside_waits_for_is_told_from_the_loaded_net() {
    let mut h = H::new(&Gate::new());
    h.load("tills");
    let state = h.state();
    let till = &state["marking"]["places"]["Tills"]["tokens"][0];
    let (token, nested_id) = (
        till["id"].as_str().unwrap().to_owned(),
        till["nets"][0]["nested_id"].clone(),
    );
    let path = json!([{"place": "Tills", "token": token, "net": ""}]);
    let mut expected = ring(&format!(
        " (in the net of token {token} of place \"Tills\")"
    ));
    expected["path"] = path.clone();
    expected["nested_id"] = nested_id.clone();
    assert_eq!(state["waiting"], expected);
    let inner = h.result("get_state", json!({"path": path}));
    assert_eq!(inner["nested_id"], nested_id);
    let mut own = ring("");
    own["path"] = path;
    own["nested_id"] = nested_id;
    assert_eq!(
        inner["waiting"], own,
        "its own words, its path from the loaded net"
    );
}

/// A token in use is told with the token, its id a string, its use and its
/// holder, one that reads it. A holder inside, which the runner's own
/// firings inside never leave in flight between requests, is told by its
/// path and nested id (the runner's unit tests).
#[test]
fn a_token_in_use_is_told_with_its_holder() {
    let gate = Gate::new();
    let mut h = H::new(&gate);
    h.load("light");
    h.send("fire", json!({"transition": "Look"}));
    let waiting = h.state()["waiting"].clone();
    assert_eq!(
        waiting,
        json!({
            "kind": "free_token",
            "words": "transition \"Change\" waits for a free token: firing 1 of transition \"Look\" \
                      reads a token it would take, until it lands, and a firing that takes a token \
                      needs it alone, and one being read is held, shared, until its firing lands. \
                      Fire it again once that firing has landed",
            "transition": "Change",
            "token": {"place": "Light", "id": "0"},
            "use": "take",
            "holder": {"firing": 1, "transition": "Look", "state": "reads"},
        })
    );
    gate.open();
    h.wakes.take(1);
    h.raw(Input::Returned);
}

/// A token at a subnet's port that a firing of the net around reads is
/// told, asked of the subnet, with that firing as its holder, as the
/// Python runner tells it, and its words name that firing and its net: the
/// library, asked of a subnet, cannot see the net around it, so the runner
/// names the holder through the place the net around has for the port. It
/// reads the token in flight, reserved and between tries alike. The net
/// around is the loaded net here, named by the name `load` gave it, so the
/// holder has no path; one deeper, and a function abandoned that keeps the
/// token, are in the runner's unit tests.
#[test]
fn a_token_at_a_port_read_by_the_net_around_is_told_with_its_holder() {
    for net in ["office", "office-reserved", "office-tries"] {
        let gate = Gate::new();
        let mut h = H::new(&gate);
        h.load(net);
        h.send("fire", json!({"transition": "Glance"}));
        let desk = json!([{"place": "Desk"}]);
        let state = h.result("get_state", json!({"path": desk}));
        let letter = state["marking"]["places"]["Inbox"]["tokens"][0]["id"].clone();
        let waiting = &state["waiting"];
        assert_eq!(
            (
                &waiting["kind"],
                &waiting["transition"],
                &waiting["path"],
                &waiting["nested_id"],
                &waiting["token"],
                &waiting["use"],
            ),
            (
                &json!("free_token"),
                &json!("File"),
                &desk,
                &state["nested_id"],
                &json!({"place": "Inbox", "id": letter}),
                &json!("take"),
            ),
            "{net}: {waiting:#}"
        );
        assert_eq!(
            waiting["holder"],
            json!({"firing": 1, "transition": "Glance", "state": "reads"}),
            "{net}: {waiting:#}"
        );
        // Named by its firing, its transition and its net, the loaded net.
        assert_eq!(
            waiting["words"],
            format!(
                "transition \"File\" waits for a free token: firing 1 of transition \"Glance\" of \
                 net {net:?} reads a token it would take, until it lands, and a firing that takes \
                 a token needs it alone, and one being read is held, shared, until its firing \
                 lands. Fire it again once that firing has landed"
            ),
            "{net}"
        );
        if net == "office" {
            gate.open();
            h.wakes.take(1);
            h.raw(Input::Returned);
        }
    }
}

/// A net held still with something enabled is told with the token that
/// carries it and the firing that reads it.
#[test]
fn a_net_held_still_is_told_with_its_holder() {
    let gate = Gate::new();
    let mut h = H::new(&gate);
    h.load("toys");
    h.send("fire", json!({"transition": "Peek"}));
    let state = h.state();
    let toy = state["marking"]["places"]["Shelf"]["tokens"][0]["id"].clone();
    assert_eq!(
        state["waiting"],
        json!({
            "kind": "held",
            "words": format!(
                "a net of token {} of place \"Shelf\" has something enabled and is held still: \
                 firing 1 of transition \"Peek\" reads the token that carries it, until it lands",
                toy.as_str().unwrap()
            ),
            "token": {"place": "Shelf", "id": toy},
            "holder": {"firing": 1, "transition": "Peek", "state": "reads"},
        })
    );
    gate.open();
    h.wakes.take(1);
    h.raw(Input::Returned);
}

/// `Ring`, in the subnet `Oven`, waits for the one thread, which `Mix` has:
/// a firing of the loaded net, or of `Bench`, a subnet beside `Oven`. The
/// state of `Oven` says so, its holder by `path` and `nested_id` from the
/// loaded net, both left out for the loaded net; the loaded net's own state
/// has no `waiting`. With both in flight, the loaded net's is named, the
/// first as the tree is walked, though launched last.
#[test]
fn the_state_of_a_net_inside_says_which_firing_has_the_thread() {
    for (beside, own) in [(false, true), (true, false), (true, true)] {
        let gate = Gate::new();
        let held = gate.clone();
        let make = move |_: &Params| -> Result<Net, LoadError> {
            let mixing = |b: &mut NetBuilder, inside: bool| {
                let held = held.clone();
                let jobs = b.place::<u32>("Jobs");
                b.seed(jobs, [1]);
                let declines = AtomicBool::new(inside);
                let mut mix = b.transition(
                    "Mix",
                    (TakeArc::new(jobs).named("job"),),
                    (),
                    move |_: Lent<u32>| {
                        if declines.swap(false, Ordering::SeqCst) {
                            return Err(Declined);
                        }
                        held.pass();
                        Ok(())
                    },
                );
                // A request runs a firing inside within its call; a later
                // try of one, the runner launches, and it is in flight.
                if inside {
                    mix.tries(2).wait_between_tries(Timing::after(secs(10)));
                }
            };
            let mut oven = NetBuilder::new();
            let bells = oven.place::<u32>("Bells");
            oven.seed(bells, [7]);
            oven.transition(
                "Ring",
                (TakeArc::new(bells).named("bell"),),
                (),
                |_: Lent<u32>| {},
            );
            let mut b = NetBuilder::new();
            let mut bench = NetBuilder::new();
            mixing(&mut bench, true);
            b.subnet_place("Bench", bench.build()?);
            b.subnet_place("Oven", oven.build()?);
            mixing(&mut b, false);
            Ok(b.build()?)
        };
        let threads = u32::from(beside) + u32::from(own);
        let mut h = H::of("house", make);
        h.result(
            "load",
            json!({"net": "house", "threads": threads, "clock": still()}),
        );
        let (oven, bench) = (json!([{"place": "Oven"}]), json!([{"place": "Bench"}]));
        if beside {
            h.result("fire", json!({}));
            h.result("advance", json!({}));
            h.raw(Input::Tick);
        }
        if own {
            h.result("fire", json!({"transition": "Mix"}));
        }
        gate.arrivals(threads as usize);
        let id = |h: &mut H, path: &Value| {
            h.result("get_state", json!({"path": path}))["nested_id"].clone()
        };
        let (oven_id, bench_id) = (id(&mut h, &oven), id(&mut h, &bench));
        let (whose, holder) = if own {
            (
                "net \"house\"".to_owned(),
                json!({"firing": 1, "transition": "Mix", "state": "in_flight"}),
            )
        } else {
            (
                format!("the net with nested_id {}", bench_id.as_str().unwrap()),
                json!({
                    "firing": 1,
                    "transition": "Mix",
                    "path": bench,
                    "nested_id": bench_id,
                    "state": "in_flight",
                }),
            )
        };
        let state = h.result("get_state", json!({"path": oven}));
        assert_eq!(
            state["waiting"],
            json!({
                "kind": "thread",
                "words": format!(
                    "transition \"Ring\" waits for a thread: firing 1 of transition \"Mix\" of \
                     {whose} has one, until it lands"
                ),
                "transition": "Ring",
                "path": oven,
                "nested_id": oven_id,
                "holder": holder,
            })
        );
        assert_eq!(h.result("get_state", json!({})).get("waiting"), None);
        gate.open();
    }
}

/// `Slow`'s async function, of the loaded net, abandoned within a step of its
/// task, keeps every launch in the tree back, whatever thread is free: the
/// state of `Oven` says that it waits for no thread, though `Mix` has the one
/// there is.
#[test]
fn the_state_of_a_net_inside_names_no_thread_while_an_abandoned_function_runs() {
    static REFUSING: AtomicBool = AtomicBool::new(false);
    let (gate, hand) = (Gate::new(), petritype::ManualTime::new(start()));
    let (held, source) = (gate.clone(), hand.clone());
    let make = move |_: &Params| -> Result<Net, LoadError> {
        let mut oven = NetBuilder::new();
        let bells = oven.place::<u32>("Bells");
        oven.seed(bells, [7]);
        oven.transition(
            "Ring",
            (TakeArc::new(bells).named("bell"),),
            (),
            |_: Lent<u32>| {},
        );
        let mut b = NetBuilder::new();
        b.clock(petritype::Clock::real().source(source.clone()));
        b.subnet_place("Oven", oven.build()?);
        let (jobs, pages) = (b.place::<u32>("Jobs"), b.place::<u32>("Pages"));
        b.seed(jobs, [1]);
        b.seed(pages, [1]);
        let waits = held.clone();
        b.transition(
            "Mix",
            (TakeArc::new(jobs).named("job"),),
            (),
            move |_: Lent<u32>| waits.pass(),
        );
        let waits = held.clone();
        b.transition_async(
            "Slow",
            (TakeArc::new(pages).named("page"),),
            (),
            move |_: petritype::Loan<u32>| {
                let waits = waits.clone();
                async move { waits.pass() }
            },
        )
        .real_time_limit(secs(5));
        Ok(b.build()?)
    };
    let mut h = H::of("house", make);
    h.owner.set_spawner(gate::refusing_executor(&REFUSING));
    h.result("load", json!({"net": "house", "threads": 1}));
    h.result("fire", json!({"transition": "Mix"}));
    h.result("fire", json!({"transition": "Slow"}));
    gate.arrivals(2);
    let oven = json!({"path": [{"place": "Oven"}]});
    assert_eq!(
        h.result("get_state", oven.clone())["waiting"]["kind"],
        "thread"
    );
    hand.move_on(secs(6));
    h.raw(Input::Tick);
    assert_eq!(h.state()["abandoned"].as_array().unwrap().len(), 1);
    assert_eq!(h.result("get_state", oven).get("waiting"), None);
    gate.open();
}
