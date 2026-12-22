//! A try due that the system refuses a thread, with nothing in flight, is
//! told (`rules/firing.md` 27): a request that would launch it is answered
//! `thread_unavailable`, and a started net stops `transition_failed`, each
//! saying that the firing stays between tries, its next try due, as the
//! state lists it still. The request was answered as though nothing were
//! due, and the net stopped `no_enabled_transitions`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use petritype::{Clock, Lent, ManualTime, Net, NetBuilder, TakeArc, Timing};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Wakes, settle};

/// The start of the simulated clock.
const START: &str = "2030-01-01T00:00:00.000Z";

/// How long `Work` waits between its tries.
const WAIT: Duration = Duration::from_secs(10);

/// Whether the system refuses the threads [`retried`] asks for. The one
/// test here loads that net.
static REFUSING: AtomicBool = AtomicBool::new(false);

/// Starts a thread for a transition function, unless [`REFUSING`] says the
/// system refuses one.
fn refusing_starter(work: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    if REFUSING.load(Ordering::SeqCst) {
        return Err(std::io::Error::other("no threads here"));
    }
    std::thread::spawn(work);
    Ok(())
}

/// `Jobs [1] -Work-> Worked`, `Work` on a thread that [`refusing_starter`]
/// starts, failing its tries and trying again `WAIT` later; and in the
/// subnet of `Room`, `Hold`, which waits for its launch. Real time read on
/// `hand`.
fn retried(hand: &ManualTime) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::real().source(hand.clone()));
    let jobs = b.place::<u32>("Jobs");
    let worked = b.place::<u32>("Worked");
    b.seed(jobs, [1]);
    b.transition(
        "Work",
        (TakeArc::new(jobs).named("job"),),
        (worked.named("worked"),),
        |_: Lent<u32>| Err::<(u32,), _>(std::io::Error::other("not yet")),
    )
    .tries(2)
    .wait_between_tries(Timing::after(WAIT));
    let mut room = NetBuilder::new();
    room.exposed();
    let calls = room.place::<u32>("Calls");
    room.seed(calls, [1]);
    room.transition(
        "Hold",
        (TakeArc::new(calls).named("call"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline()
    .waits_for_launch();
    b.subnet_place("Room", room.build()?);
    let mut net = b.build()?;
    net.set_thread_starter(refusing_starter);
    Ok(net)
}

struct H {
    owner: Owner,
    wakes: Wakes,
    hand: ManualTime,
    next: u64,
}

impl H {
    /// [`retried`] loaded on a simulated clock that stands still, or moves
    /// at rate 1 on real time moved by hand; `Hold` reserved, `Work` between
    /// tries, and the clock at its next try, no thread to be had from here.
    fn with_a_try_due(moving: bool) -> H {
        REFUSING.store(false, Ordering::SeqCst);
        let hand = ManualTime::new(UNIX_EPOCH + Duration::from_secs(1_893_456_000));
        let source = hand.clone();
        let entry = NetEntry::new("retried", move |_: &Params| retried(&source));
        let mut owner = Owner::new(vec![entry], Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            hand,
            next: 0,
        };
        let mut clock = json!({"kind": "simulated", "start": START});
        if moving {
            clock["rate"] = json!(1);
        }
        h.result(
            "load",
            json!({"net": "retried", "threads": 4, "clock": clock}),
        );
        h.result("fire", json!({"transition": "Work"}));
        h.wakes.take(1);
        h.input(Input::Returned);
        h.result("fire", json!({}));
        REFUSING.store(true, Ordering::SeqCst);
        if moving {
            h.hand.move_on(WAIT);
        } else {
            h.result("advance", json!({}));
        }
        h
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

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        self.input(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }))
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let last = lines.last().expect("an answer");
        assert!(last.get("result").is_some(), "{method}: {lines:#?}");
        last["result"].clone()
    }
}

/// The words of the refusal, after what was refused.
const REFUSED: &str = "transition \"Work\" did not launch: no thread could be had for its \
                       transition function (no threads here), so its firing 1 stays between \
                       tries, its next try due; a transition function runs on a thread of its \
                       own unless its transition is declared inline";

#[test]
fn a_try_due_that_gets_no_thread_is_told_to_whoever_would_launch_it() {
    let in_the_room = json!({"transition": "Hold", "path": [{"place": "Room"}]});
    for (method, params, moving) in [
        ("fire", json!({}), false),
        ("step", json!({}), false),
        ("cancel", in_the_room.clone(), false),
        ("launch", in_the_room, false),
        ("start", json!({}), false),
        ("start", json!({}), true),
        ("start", json!({"until": "2030-01-01T00:00:10.000Z"}), true),
    ] {
        let case = format!("{method} {params}, moving {moving}");
        let mut h = H::with_a_try_due(moving);
        let lines = h.send(method, params);
        let said = if method == "start" {
            let stop = &lines.last().expect("a stop")["params"];
            assert_eq!(
                (&stop["reason"], &stop["running"]),
                (&json!("transition_failed"), &json!(false)),
                "{case}: {lines:#?}"
            );
            stop["message"].clone()
        } else {
            let error = &lines.last().expect("an answer")["error"];
            assert_eq!(error["code"], "thread_unavailable", "{case}: {lines:#?}");
            error["message"].clone()
        };
        let said = said.as_str().expect("words");
        assert!(
            said.ends_with(&format!(" is refused: {REFUSED}")),
            "{case}: {said}"
        );
        assert!(
            !lines.iter().any(|line| line["method"] == "try_launched"),
            "{case}: {lines:#?}"
        );

        let state = h.result("get_state", json!({}));
        assert_eq!(
            (
                state["transitions"]["Work"]["between_tries"]
                    .as_array()
                    .map(Vec::len),
                &state["clock"]["next_due"]
            ),
            (Some(1), &state["clock"]["now"]),
            "{case}: its try is due still"
        );
        REFUSING.store(false, Ordering::SeqCst);
        let lines = h.send("step", json!({}));
        assert!(
            lines.iter().any(|line| line["method"] == "try_launched"),
            "{case}: {lines:#?}"
        );
        h.wakes.take(1);
        h.input(Input::Returned);
    }
}
