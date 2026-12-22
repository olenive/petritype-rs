//! A started net given `until` on a clock that moves stops there saying
//! what was due by then and not launched, in the fields a stop on a clock
//! that stands still has (PROTOCOL.md §6.3), as the library's run ends
//! (`rules/time.md` 20, 21): what is due in a net no run fires in, and a
//! try or a timed transition a function abandoned in the tree holds up.
//! With a firing in flight, or nothing left due, it stops `until_reached`.
//! No test sleeps or polls: the clock reads a source moved by hand, and
//! transition functions wait at gates.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petritype::{
    BindingFunction, Candidates, Clock, ExternalState, Filter, Guard, Lent, ManualTime, Net,
    NetBuilder, Priority, ResetArc, Stepping, TakeArc, Timing,
};
use petritype_runner::protocol::Request;
use petritype_runner::{Hosting, Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, Wakes, settle};

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// 2026-12-12T09:00:00Z.
fn nine() -> SystemTime {
    UNIX_EPOCH + secs(1_797_066_000)
}

/// `seconds` past nine, below a minute, as the wire writes it.
fn at(seconds: u64) -> String {
    format!("2026-12-12T09:00:{seconds:02}.000Z")
}

struct H {
    owner: Owner,
    wakes: Wakes,
    hand: ManualTime,
    next: u64,
}

impl H {
    /// The net `make` builds, hosted as `hosting` says, loaded on a
    /// simulated clock at nine that stands still, or, where `moving`, runs
    /// at the speed of a source moved by hand.
    fn load(
        make: impl Fn(&mut NetBuilder) + Send + Sync + 'static,
        hosting: Option<Hosting>,
        moving: bool,
        threads: u32,
    ) -> H {
        let hand = ManualTime::new(nine());
        let source = hand.clone();
        let mut entry = NetEntry::new("net", move |_: &Params| -> Result<Net, LoadError> {
            let mut b = NetBuilder::new();
            b.exposed();
            b.clock(Clock::real().source(source.clone()));
            make(&mut b);
            Ok(b.build()?)
        });
        if let Some(hosting) = hosting {
            entry = entry.hosting(hosting);
        }
        let mut owner = Owner::new(vec![entry], Default::default(), secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            hand,
            next: 0,
        };
        let mut clock = json!({"kind": "simulated", "start": at(0)});
        if moving {
            clock["rate"] = json!(1);
        }
        let lines = h.send(
            "load",
            json!({"net": "net", "threads": threads, "clock": clock}),
        );
        assert_eq!(
            lines.last().unwrap()["result"]["status"],
            "loaded",
            "{lines:#?}"
        );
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

    /// `start` until `until` seconds past nine, `now` the reading, the
    /// source moved there where the net's clock moves: what its
    /// `execution_stopped` said.
    fn start_until(&mut self, now: u64, until: u64, moving: bool) -> Value {
        let mut lines = self.send("start", json!({"until": at(until)}));
        if moving {
            assert!(
                !lines
                    .iter()
                    .any(|line| line["method"] == "execution_stopped"),
                "{lines:#?}"
            );
            assert!(
                self.owner
                    .wake_in()
                    .is_some_and(|left| left <= secs(until - now)),
                "woken at the instant at the latest"
            );
            self.hand.move_on(secs(until - now));
            lines = self.input(Input::Tick);
        }
        stopped(&lines)
    }
}

/// The params of the one `execution_stopped` of `lines`.
fn stopped(lines: &[Value]) -> Value {
    let found: Vec<&Value> = lines
        .iter()
        .filter(|line| line["method"] == "execution_stopped")
        .map(|line| &line["params"])
        .collect();
    assert_eq!(found.len(), 1, "{lines:#?}");
    found[0].clone()
}

/// `Ping`, every 4 seconds, in the net of the passive place `Lot`, which no
/// run fires in.
fn lot(b: &mut NetBuilder) {
    let mut inner = NetBuilder::new();
    inner.exposed();
    let pings = inner.place::<u32>("Pings");
    inner.seed(pings, [1]);
    inner
        .transition(
            "Ping",
            (TakeArc::new(pings).named("ping"),),
            (pings.named("again").passing_on("ping"),),
            |ping: Lent<u32>| (ping.pass_on(),),
        )
        .inline()
        .timing(Timing::every(secs(4)));
    let lot = b.place_nested::<Net>("Lot");
    b.seed(lot, [inner.build().unwrap()]);
    b.stepping(lot, Stepping::Passive);
}

/// `name`, which takes the one token of `from` into `into`, handed back to
/// say more of.
fn moving_on<'b>(
    b: &'b mut NetBuilder,
    name: &str,
    (from, into): (&str, &str),
) -> petritype::TransitionBuilder<'b> {
    let from = b.place::<u32>(from);
    let into = b.place::<u32>(into);
    b.seed(from, [1]);
    b.transition(
        name,
        (TakeArc::new(from).named("token"),),
        (into.named("out").passing_on("token"),),
        |token: Lent<u32>| (token.pass_on(),),
    )
}

/// `Ping`, due 4 seconds past nine in a passive place's net, `until` ten
/// seconds past: on a clock that moves the net stopped `until_reached`,
/// naming nothing; it stops `waiting`, as on one that stands still, with
/// the same fields, a `"24/7"` net on a clock that moves too.
#[test]
fn a_started_net_stops_at_until_saying_what_it_left_due_on_either_clock() {
    for reserved in [false, true] {
        for (hosting, moving) in [
            (None, false),
            (None, true),
            (Some(Hosting::Continuous), true),
        ] {
            let case = format!("reserved {reserved}, {hosting:?}, moving {moving}");
            let make = move |b: &mut NetBuilder| {
                lot(b);
                if reserved {
                    moving_on(b, "Hold", ("Calls", "Held"))
                        .inline()
                        .waits_for_launch();
                }
            };
            let mut h = H::load(make, hosting, moving, 4);
            if reserved {
                h.result("fire", json!({"transition": "Hold"}));
            }
            let found = h.start_until(0, 10, moving);
            let state = h.result("get_state", json!({}));
            let inner = &state["marking"]["places"]["Lot"]["tokens"][0]["nets"][0];
            let ping = json!({
                "kind": "clock",
                "at": at(4),
                "what": "fire",
                "transition": "Ping",
                "switched_off": false,
                "path": inner["path"],
                "nested_id": inner["nested_id"],
                "words": format!(
                    "waits for the clock: transition \"Ping\" has been due to fire since {} \
                     (in the net of token {} of place \"Lot\")",
                    at(4),
                    inner["path"][0]["token"].as_str().unwrap(),
                ),
            });
            let expected = if reserved {
                json!({
                    "reason": "waiting",
                    "waiting": {
                        "kind": "launch",
                        "words": "firing 1 of transition \"Hold\" waits for a launch",
                        "firing": 1,
                        "transition": "Hold",
                        "clock": ping,
                    },
                    "marking_version": 1,
                    "running": false,
                })
            } else {
                json!({
                    "reason": "waiting",
                    "next_due": at(4),
                    "waiting": ping,
                    "marking_version": 0,
                    "running": false,
                })
            };
            assert_eq!(found, expected, "{case}");
            assert_eq!(h.owner.wake_in(), None, "{case}: stopped, no timer");
        }
    }
}

/// `Tick`, due at the instant, is the last turn's firing; `Ping` stays due,
/// and is named once `Tick` has landed.
#[test]
fn a_started_net_whose_last_turn_fires_names_what_it_left_due_once_that_has_landed() {
    for inline in [true, false] {
        let make = move |b: &mut NetBuilder| {
            lot(b);
            let mut tick = moving_on(b, "Tick", ("In", "Out"));
            tick.timing(Timing::after(secs(10)));
            if inline {
                tick.inline();
            }
        };
        let mut h = H::load(make, None, true, 4);
        h.send("start", json!({"until": at(10)}));
        h.hand.move_on(secs(10));
        let mut lines = h.input(Input::Tick);
        if !inline {
            h.wakes.take(1);
            lines.extend(h.input(Input::Returned));
        }
        let landed = lines.iter().position(|line| line["method"] == "landed");
        let stop = lines
            .iter()
            .position(|line| line["method"] == "execution_stopped");
        assert!(landed.is_some() && landed < stop, "{inline}: {lines:#?}");
        let found = stopped(&lines);
        assert_eq!(
            (
                &found["reason"],
                &found["waiting"]["transition"],
                &found["next_due"]
            ),
            (&json!("waiting"), &json!("Ping"), &json!(at(4))),
            "{inline}: {found}"
        );
    }
}

/// `Work`, launched by a request, is in flight as the clock reads the
/// instant: the net stops at once, and names nothing, since what lands may
/// let what is due launch.
#[test]
fn a_started_net_with_a_firing_in_flight_at_until_stops_at_once_until_reached() {
    let gate = Gate::new();
    let held = gate.clone();
    let make = move |b: &mut NetBuilder| {
        lot(b);
        working(b, &held, 600);
    };
    let mut h = H::load(make, None, true, 4);
    h.send("fire", json!({"transition": "Work"}));
    gate.arrivals(1);
    let found = h.start_until(0, 10, true);
    assert_eq!(
        found,
        json!({"reason": "until_reached", "marking_version": 1, "running": false})
    );
    gate.open();
    h.wakes.take(1);
    h.input(Input::Returned);
}

/// `Work`, on a thread, whose function waits at `gate`, its real-time limit
/// `limit` seconds, switched off when its firing fails.
fn working(b: &mut NetBuilder, gate: &Gate, limit: u64) {
    let jobs = b.place::<u32>("Jobs");
    let done = b.place::<u32>("Done");
    b.seed(jobs, [1]);
    let held = gate.clone();
    b.transition(
        "Work",
        (TakeArc::new(jobs).named("job"),),
        (done.named("done").passing_on("job"),),
        move |job: Lent<u32>| {
            held.pass();
            (job.pass_on(),)
        },
    )
    .real_time_limit(secs(limit))
    .switched_off_when_failed(true);
}

/// What is due 10 seconds past nine while `Work`'s abandoned function runs.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Due {
    /// `Charge`'s second try.
    Try,
    /// `Ring`, timed.
    Timed,
    Nothing,
}

/// As the library's run: the net stops at its instant though `Work`'s
/// abandoned function runs on, and names what it left due; with nothing
/// due, `until_reached`.
#[test]
fn a_started_net_held_up_by_an_abandoned_function_stops_at_until_naming_what_is_due() {
    for due in [Due::Try, Due::Timed, Due::Nothing] {
        let gate = Gate::new();
        let held = gate.clone();
        let make = move |b: &mut NetBuilder| {
            working(b, &held, 5);
            match due {
                Due::Try => {
                    let orders = b.place::<u32>("Orders");
                    let paid = b.place::<u32>("Paid");
                    b.seed(orders, [7]);
                    b.transition(
                        "Charge",
                        (TakeArc::new(orders).named("order"),),
                        (paid.named("paid"),),
                        |_: Lent<u32>| Err::<(u32,), _>(std::io::Error::other("declined")),
                    )
                    .inline()
                    .tries(2)
                    .wait_between_tries(Timing::after(secs(10)));
                }
                Due::Timed => {
                    moving_on(b, "Ring", ("Bells", "Rung"))
                        .inline()
                        .timing(Timing::after(secs(10)));
                }
                Due::Nothing => {}
            }
        };
        let mut h = H::load(make, None, true, 1);
        if due == Due::Try {
            h.result("fire", json!({"transition": "Charge"}));
        }
        h.result("fire", json!({"transition": "Work"}));
        gate.arrivals(1);
        h.hand.move_on(secs(6));
        let lines = h.input(Input::Tick);
        assert!(
            lines.iter().any(|line| line["method"] == "failed"),
            "{due:?}: {lines:#?}"
        );
        let found = h.start_until(6, 10, true);
        gate.open();
        h.wakes.take(1);
        h.input(Input::Returned);
        let clock = |what: &str, transition: &str, said: &str| {
            json!({
                "kind": "clock",
                "at": at(10),
                "what": what,
                "transition": transition,
                "switched_off": false,
                "words": format!("waits for the clock: {said} since {}", at(10)),
            })
        };
        let expected = match due {
            Due::Nothing => {
                assert_eq!(found["reason"], "until_reached", "{found}");
                assert_eq!(found.get("waiting"), None, "{found}");
                continue;
            }
            Due::Timed => clock("fire", "Ring", "transition \"Ring\" has been due to fire"),
            Due::Try => {
                let mut said = clock(
                    "try",
                    "Charge",
                    "the next try of firing 1 of transition \"Charge\" has been due",
                );
                said["firing"] = json!(1);
                said
            }
        };
        assert_eq!(
            (&found["reason"], &found["next_due"], &found["waiting"]),
            (&json!("waiting"), &json!(at(10)), &expected),
            "{due:?}"
        );
    }
}

/// How `Judge`'s function fails.
#[derive(Debug, Clone, Copy)]
enum Judged {
    Guard,
    Filter,
    Priority,
    Timing,
    Binding,
}

/// How often `Judge`'s function was asked, of the one test that has it.
static ASKED: AtomicUsize = AtomicUsize::new(0);

/// `Judge`'s function, asked, fails.
fn fails() -> ! {
    ASKED.fetch_add(1, Ordering::SeqCst);
    panic!("cannot read it")
}

/// `Move`, due at the instant, is the last turn's firing, and enables
/// `Judge`, whose function fails: the net stops with that, as the library's
/// run ends with it. On a clock that moves it stopped `until_reached`. The
/// stop there does not ask the function again: it failed as `Move`'s
/// landing was told.
#[test]
fn an_error_a_started_net_meets_at_until_stops_it_on_either_clock() {
    for judged in [
        Judged::Guard,
        Judged::Filter,
        Judged::Priority,
        Judged::Timing,
        Judged::Binding,
    ] {
        let make = move |b: &mut NetBuilder| {
            let from = b.place::<u32>("In");
            let moved = b.place::<u32>("Moved");
            let into = b.place::<u32>("Judged");
            b.seed(from, [1]);
            b.transition(
                "Move",
                (TakeArc::new(from).named("token"),),
                (moved.named("moved").passing_on("token"),),
                |token: Lent<u32>| (token.pass_on(),),
            )
            .inline()
            .timing(Timing::after(secs(10)));
            if let Judged::Binding = judged {
                b.transition(
                    "Judge",
                    (ResetArc::new(moved).at_least(1).named("moved"),),
                    (into.named("judged"),),
                    |moved: Vec<Lent<u32>>| (*moved[0],),
                )
                .inline()
                .binding_function(BindingFunction::function(
                    "bind",
                    ("moved",),
                    ("moved",),
                    unreadable,
                ));
                return;
            }
            let mut arc = TakeArc::new(moved);
            if let Judged::Filter = judged {
                arc = arc.filter(Filter::function("wanted", |_: &u32| -> bool { fails() }));
            }
            let mut judge = b.transition(
                "Judge",
                (arc.named("moved"),),
                (into.named("judged").passing_on("moved"),),
                |moved: Lent<u32>| (moved.pass_on(),),
            );
            judge.inline();
            match judged {
                Judged::Guard => {
                    judge.guard(Guard::function("judged", ("moved",), |_: &u32| -> bool {
                        fails()
                    }));
                }
                Judged::Priority => {
                    judge.priority(Priority::function("ranked", ("moved",), |_: &u32| -> f64 {
                        fails()
                    }));
                }
                Judged::Timing => {
                    judge.timing(Timing::function(
                        "timed",
                        (),
                        |_: SystemTime| -> Option<SystemTime> { fails() },
                    ));
                }
                Judged::Filter | Judged::Binding => {}
            }
        };
        let mut said = Vec::new();
        for moving in [false, true] {
            let mut h = H::load(make, None, moving, 4);
            ASKED.store(0, Ordering::SeqCst);
            let mut found = h.start_until(0, 10, moving);
            if moving {
                assert_eq!(ASKED.load(Ordering::SeqCst), 1, "{judged:?}: asked once");
            }
            assert_eq!(
                found["reason"], "transition_failed",
                "{judged:?}, moving {moving}: {found}"
            );
            let words = match judged {
                Judged::Timing => "the timing of transition \"Judge\" failed",
                _ => "cannot read it",
            };
            assert!(
                found["message"]
                    .as_str()
                    .is_some_and(|message| message.contains(words)),
                "{judged:?}, moving {moving}: {found}"
            );
            found.as_object_mut().unwrap().remove("marking_version");
            said.push(found);
        }
        assert_eq!(said[0], said[1], "{judged:?}: alike on either clock");
    }
}

/// A binding function that fails.
fn unreadable<'a>(_: Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)> {
    fails()
}

/// `Look`'s guard, here and in a net a step enters, reads the sky, which
/// the net does not hold. The last turn asks each once, whether or not it
/// fires `Tick`; and where `Tick` runs on a thread, the telling of its
/// landing, a call of its own, asks again. What the stop says is read on
/// those answers: no question more, whether or not something is left due.
#[test]
fn a_stop_at_until_asks_nothing_its_last_turn_asked_again() {
    for (ticks, expected) in [(None, [1, 1]), (Some(true), [1, 1]), (Some(false), [3, 2])] {
        for left in [false, true] {
            let asked = Arc::new([AtomicUsize::new(0), AtomicUsize::new(0)]);
            let count = Arc::clone(&asked);
            let make = move |b: &mut NetBuilder| {
                if left {
                    lot(b);
                }
                let mut room = NetBuilder::new();
                room.exposed();
                for (at, net) in [&mut *b, &mut room].into_iter().enumerate() {
                    let count = Arc::clone(&count);
                    moving_on(net, "Look", ("Sky", "Seen"))
                        .inline()
                        .reads_external_state(ExternalState::new().what("the sky"))
                        .guard(Guard::function("clear", ("token",), move |_: &u32| {
                            count[at].fetch_add(1, Ordering::SeqCst);
                            false
                        }));
                }
                b.subnet_place("Room", room.build().unwrap());
                if let Some(inline) = ticks {
                    let mut tick = moving_on(b, "Tick", ("In", "Out"));
                    tick.timing(Timing::after(secs(10)));
                    if inline {
                        tick.inline();
                    }
                }
            };
            let mut h = H::load(make, None, true, 4);
            h.send("start", json!({"until": at(10)}));
            for each in asked.iter() {
                each.store(0, Ordering::SeqCst);
            }
            h.hand.move_on(secs(10));
            // The turn, then, where it fired, the input that lands the
            // firing or finds it landed, whose stop asks nothing.
            let mut lines = h.input(Input::Tick);
            if ticks == Some(false) {
                h.wakes.take(1);
                lines.extend(h.input(Input::Returned));
            }
            let counts = [0, 1].map(|at| asked[at].load(Ordering::SeqCst));
            assert_eq!(counts, expected, "{ticks:?}, {left}");
            let reason = if left { "waiting" } else { "until_reached" };
            assert_eq!(stopped(&lines)["reason"], reason, "{ticks:?}, {left}");
        }
    }
}
