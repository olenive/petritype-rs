//! A `fire`, a `step`, a `launch` or a press that meets the panic of a
//! designer's function or of an observer is answered `net_function_failed`,
//! its words saying what is true of that request: `before any launch`, or
//! `after 1 launch`, `after 2 launches`, a later try's launch counted, and
//! one in a net inside; and a run that meets one in its turn says the same
//! of the turn. What was launched is told before (PROTOCOL.md §3, §6.3).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use petritype::control::Control;
use petritype::{
    Clock, Event, Guard, Inside, Lent, ManualTime, Net, NetBuilder, Observing, TakeArc, Timing,
};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

/// `Ship`, inline, three at once, takes the parcels 1, 2 and 3; its guard
/// panics for the parcel `at`, and its function for parcel 2.
fn shipping(at: u32) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let parcels = b.place::<u32>("Parcels");
    let shipped = b.place::<u32>("Shipped");
    b.seed(parcels, [1, 2, 3]);
    b.transition(
        "Ship",
        (TakeArc::new(parcels).named("parcel"),),
        (shipped.named("shipped"),),
        |parcel: Lent<u32>| {
            assert!(*parcel != 2, "parcel 2 broke");
            (*parcel,)
        },
    )
    .guard(Guard::function("fits", ("parcel",), move |parcel: &u32| {
        assert!(*parcel != at, "the guard fails");
        true
    }))
    .auto_concurrency(3)
    .inline();
    without_checks(b)
}

/// `Move`, inline, takes the token of `In`, reserved first where
/// `reserves`; the control `move` fires it.
fn moving(reserves: bool) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.exposed();
    let from = b.place::<u32>("In");
    let to = b.place::<u32>("Out");
    b.seed(from, [1]);
    let mut moved = b.transition(
        "Move",
        (TakeArc::new(from).named("x"),),
        (to.named("y"),),
        |x: Lent<u32>| (*x,),
    );
    moved.inline();
    if reserves {
        moved.waits_for_launch();
    }
    let moved = moved.id();
    b.control(Control::fire("move", "Move", moved));
    without_checks(b)
}

/// `inner` in the subnet place `Hall`.
fn hall(inner: Net) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.exposed();
    b.subnet_place("Hall", inner);
    without_checks(b)
}

/// `net` with an observer, told of the nets inside too, that panics as a
/// landing is told, the call then going no further.
fn watched(mut net: Net) -> Net {
    net.observe_with(
        |event, _, _| {
            let event = match event {
                Event::Subnet { event, .. } => event,
                event => event,
            };
            assert!(!matches!(event, Event::Landed { .. }), "seen Landed");
        },
        Observing {
            inside: Inside::Yes,
            stop_on_failure: true,
        },
    );
    net
}

/// `Charge`, inline, fails its first try, the next due a second after;
/// `Ship`'s guard panics.
fn trying(hand: &ManualTime) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let orders = b.place::<u32>("Orders");
    let parcels = b.place::<u32>("Parcels");
    b.seed(orders, [7]);
    b.seed(parcels, [1]);
    let failed = AtomicBool::new(false);
    b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (),
        move |_: Lent<u32>| assert!(failed.swap(true, Ordering::SeqCst), "declined"),
    )
    .tries(2)
    .wait_between_tries(Timing::after(Duration::from_secs(1)))
    .priority(1.0)
    .inline();
    b.transition(
        "Ship",
        (TakeArc::new(parcels).named("parcel"),),
        (),
        |_: Lent<u32>| {},
    )
    .guard(Guard::function("fits", ("parcel",), |_: &u32| -> bool {
        panic!("the guard fails")
    }))
    .inline();
    without_checks(b)
}

/// The net `b` builds, not checking what it keeps: the check asks the
/// functions too.
fn without_checks(b: NetBuilder) -> Result<Net, LoadError> {
    let mut net = b.build()?;
    net.check_kept_answers(false);
    Ok(net)
}

struct H {
    owner: Owner,
    next: u64,
}

impl H {
    fn loaded(factory: impl Fn(&Params) -> Result<Net, LoadError> + Send + Sync + 'static) -> H {
        let entry = NetEntry::new("net", factory);
        let mut h = H {
            owner: Owner::new(vec![entry], Default::default(), Duration::from_secs(30)),
            next: 0,
        };
        h.send("load", json!({"net": "net"}));
        h
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        self.owner
            .handle(Input::Request(Request {
                id: self.next.to_string(),
                method: method.into(),
                params,
            }))
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }
}

/// The methods of the notifications of firings among `lines`, those of a
/// net inside by their own.
fn told(lines: &[Value]) -> Vec<&str> {
    lines
        .iter()
        .filter_map(|line| match line["method"].as_str()? {
            "nested" => line["params"]["event"]["method"].as_str(),
            method => Some(method),
        })
        .filter(|method| !["enabled", "execution_stopped"].contains(method))
        .collect()
}

/// Checks that the last of `lines` answers `net_function_failed`, `act`
/// having met `said` when `when` says.
fn assert_met(lines: &[Value], act: &str, when: &str, said: &str) {
    assert_eq!(
        lines.last().expect("an answer")["error"],
        json!({
            "message":
                format!("{act} met an error {when}: the net's own code panicked: {said}"),
            "code": "net_function_failed",
        }),
        "{lines:#?}"
    );
}

#[test]
fn a_step_says_how_many_firings_it_had_launched() {
    for (at, when, events) in [
        (1, "before any launch", &[][..]),
        (2, "after 1 launch", &["launched", "landed"]),
        (
            3,
            "after 2 launches",
            &["launched", "launched", "landed", "failed"],
        ),
    ] {
        let mut h = H::loaded(move |_: &Params| shipping(at));
        let lines = h.send("step", json!({}));
        assert_met(&lines, "a step", when, "the guard fails");
        assert_eq!(told(&lines), events);
    }
}

#[test]
fn a_request_whose_firing_an_observer_met_says_it_launched() {
    type Factory = fn(&Params) -> Result<Net, LoadError>;
    let alone: Factory = |_| Ok(watched(moving(false)?));
    let inside: Factory = |_| Ok(watched(hall(moving(false)?)?));
    for (factory, method, params, act) in [
        (alone, "fire", json!({}), "a firing"),
        (
            alone,
            "fire",
            json!({"transition": "Move"}),
            "firing \"Move\" by name",
        ),
        (
            alone,
            "press",
            json!({"control": "move"}),
            "a press of \"move\"",
        ),
        (inside, "fire", json!({}), "a firing"),
    ] {
        let mut h = H::loaded(factory);
        let lines = h.send(method, params);
        assert_met(&lines, act, "after 1 launch", "seen Landed");
        assert_eq!(told(&lines), ["launched", "landed"], "{act}");
    }
}

/// A `launch` of what is reserved, here or in a net inside.
#[test]
fn a_launch_whose_firing_an_observer_met_says_it_launched() {
    let mut h = H::loaded(|_: &Params| Ok(watched(moving(true)?)));
    h.send("fire", json!({}));
    let lines = h.send("launch", json!({"transition": "Move"}));
    assert_met(
        &lines,
        "launching \"Move\"",
        "after 1 launch",
        "seen Landed",
    );

    let mut h = H::loaded(|_: &Params| Ok(watched(hall(moving(true)?)?)));
    let reserved = h.send("fire", json!({}));
    let hall = &reserved.last().unwrap()["result"]["reserved"][0]["nested_id"];
    let lines = h.send("launch", json!({"transition": "Move", "nested_id": hall}));
    assert_met(
        &lines,
        "launching \"Move\"",
        "after 1 launch",
        "seen Landed",
    );
    assert_eq!(told(&lines), ["launched", "landed"]);
}

/// The step launches the try that came due, and then meets the guard's
/// panic; so does a run's turn, which launches it first.
#[test]
fn a_later_try_the_request_or_the_turn_launched_is_a_launch() {
    for method in ["step", "start"] {
        let hand = ManualTime::new(UNIX_EPOCH + Duration::from_secs(1_893_456_000));
        let source = hand.clone();
        let mut h = H::loaded(move |_: &Params| trying(&source));
        let first = h.send("fire", json!({"transition": "Charge"}));
        assert_eq!(told(&first), ["launched", "try_failed"], "{first:#?}");
        hand.move_on(Duration::from_secs(1));
        let lines = h.send(method, json!({}));
        assert_eq!(told(&lines), ["try_launched", "landed"], "{lines:#?}");
        if method == "step" {
            assert_met(&lines, "a step", "after 1 launch", "the guard fails");
        } else {
            assert_stopped(&lines, "after 1 launch", "the guard fails");
        }
    }
}

/// Checks that the last of `lines` stops a run whose turn met `said`.
fn assert_stopped(lines: &[Value], when: &str, said: &str) {
    let stopped = lines.last().expect("a stop");
    assert_eq!(stopped["params"]["reason"], "transition_failed");
    assert_eq!(
        stopped["params"]["message"],
        format!("the run's next firing met an error {when}: the net's own code panicked: {said}"),
        "{lines:#?}"
    );
}

#[test]
fn a_run_s_turn_says_whether_it_had_launched() {
    let mut h = H::loaded(|_: &Params| shipping(1));
    let lines = h.send("start", json!({}));
    assert_stopped(&lines, "before any launch", "the guard fails");
    let mut h = H::loaded(|_: &Params| Ok(watched(moving(false)?)));
    let lines = h.send("start", json!({}));
    assert_stopped(&lines, "after 1 launch", "seen Landed");
    assert_eq!(told(&lines), ["launched", "landed"]);
}
