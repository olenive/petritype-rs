//! A started net given `until` on a clock that moves stops there saying
//! what was due by then and not launched, in the fields a stop on a clock
//! that stands still has (PROTOCOL.md §6.3), as the library's run ends
//! (`rules/time.md` 20, 21): what is due in a net no run fires in, and a
//! try or a timed transition a function abandoned in the tree holds up.
//! With a firing in flight that the run did not launch it stops at once,
//! `until_reached`, naming in the same fields what was due; with nothing
//! left due, `until_reached` alone.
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

use crate::gate;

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

/// The params of the one `execution_stopped` of `lines`, but for those that say
/// why, checked against them.
fn stopped(lines: &[Value]) -> Value {
    let found: Vec<&Value> = lines
        .iter()
        .filter(|line| line["method"] == "execution_stopped")
        .map(|line| &line["params"])
        .collect();
    assert_eq!(found.len(), 1, "{lines:#?}");
    crate::why::without_why(found[0])
}

/// `Ping`, every 4 seconds, in the net of the passive place `Lot`, which no
/// run fires in.
fn lot(b: &mut NetBuilder) {
    let lot = b.place_nested::<Net>("Lot");
    b.seed(lot, [pinging()]);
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
/// the same fields, a `"24/7"` net on either clock too.
#[test]
fn a_started_net_stops_at_until_saying_what_it_left_due_on_either_clock() {
    for reserved in [false, true] {
        for (hosting, moving) in [
            (None, false),
            (None, true),
            (Some(Hosting::Continuous), false),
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
            // On a clock that moves the run comes to its `until`; one that stands
            // still stays at what the run cannot do.
            let reason = if moving { "until_reached" } else { "waiting" };
            let expected = if reserved {
                json!({
                    "reason": reason,
                    "waiting": {
                        "kind": "launch",
                        "words": "firing 1 of transition \"Hold\" waits for a launch",
                        "firing": 1,
                        "transition": "Hold",
                        "clock": ping,
                    },
                    "marking_stamp": 1,
                    "running": false, "running_stamp": 2,
                })
            } else {
                json!({
                    "reason": reason,
                    "next_due": at(4),
                    "waiting": ping,
                    "marking_stamp": 0,
                    "running": false, "running_stamp": 2,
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
            (&json!("until_reached"), &json!("Ping"), &json!(at(4))),
            "{inline}: {found}"
        );
    }
}

/// What the `execution_stopped` said of the net `make` builds beside `Work`,
/// whose function waits at a gate, started until `until` seconds past nine
/// with `Work`, launched by a request, in flight from nine on, `Hold`
/// reserved first where `reserve`. It waited for no landing, and `Work`
/// lands after the stop, which launches nothing more.
fn stopped_in_flight(
    make: impl Fn(&mut NetBuilder) + Send + Sync + 'static,
    (threads, reserve, until): (u32, bool, u64),
) -> Value {
    let gate = Gate::new();
    let held = gate.clone();
    let make = move |b: &mut NetBuilder| {
        working(b, &held, 600);
        make(b);
    };
    let mut h = H::load(make, None, true, threads);
    if reserve {
        h.result("fire", json!({"transition": "Hold"}));
    }
    h.result("fire", json!({"transition": "Work"}));
    gate.arrivals(1);
    let found = h.start_until(0, until, true);
    gate.open();
    h.wakes.take(1);
    let told = h.input(Input::Returned);
    assert_eq!(told[0]["method"], "landed", "{told:#?}");
    assert!(
        !told.iter().any(|line| line["method"] == "launched"),
        "{told:#?}"
    );
    found
}

/// `Bake`, on a thread, due 5 seconds past nine.
fn baking(b: &mut NetBuilder) {
    moving_on(b, "Bake", ("Dough", "Bread")).timing(Timing::after(secs(5)));
}

/// `Hold`, inline, which waits for its launch.
fn holding(b: &mut NetBuilder) {
    moving_on(b, "Hold", ("Calls", "Held"))
        .inline()
        .waits_for_launch();
}

/// `Bake` waits for the one thread, which `Work` has: the net stops at
/// once, `until_reached`, since a turn more once `Work` lands could launch
/// `Bake`, and names it in the fields a stop `waiting` has. It named
/// nothing.
#[test]
fn a_started_net_with_a_firing_in_flight_at_until_stops_at_once_naming_what_was_due() {
    let bake = json!({
        "kind": "clock",
        "at": at(5),
        "what": "fire",
        "transition": "Bake",
        "switched_off": false,
        "words": format!(
            "waits for the clock: transition \"Bake\" has been due to fire since {}",
            at(5)
        ),
    });
    assert_eq!(
        stopped_in_flight(baking, (1, false, 10)),
        json!({
            "reason": "until_reached",
            "next_due": at(5),
            "waiting": bake,
            "marking_stamp": 1,
            "running": false, "running_stamp": 2,
        })
    );
    let make = |b: &mut NetBuilder| {
        baking(b);
        holding(b);
    };
    assert_eq!(
        stopped_in_flight(make, (1, true, 10)),
        json!({
            "reason": "until_reached",
            "waiting": {
                "kind": "launch",
                "words": "firing 1 of transition \"Hold\" waits for a launch",
                "firing": 1,
                "transition": "Hold",
                "clock": bake,
            },
            "marking_stamp": 2,
            "running": false, "running_stamp": 2,
        })
    );
}

/// `until_reached` and no more, as before: nothing due, a reservation
/// alone, or `Bake` due later than the instant.
#[test]
fn a_started_net_with_a_firing_in_flight_and_nothing_left_due_names_nothing_at_until() {
    let cases = [
        (stopped_in_flight(|_| {}, (1, false, 10)), 1),
        (stopped_in_flight(holding, (1, true, 10)), 2),
        (stopped_in_flight(baking, (1, false, 3)), 1),
    ];
    for (found, stamp) in cases {
        assert_eq!(
            found,
            json!({"reason": "until_reached", "marking_stamp": stamp, "running": false, "running_stamp": 2})
        );
    }
}

/// `Ping`, in a passive place's net, which `Work`'s landing would not
/// launch: the reason is `until_reached` still, since a firing is in
/// flight.
#[test]
fn a_started_net_with_a_firing_in_flight_names_what_a_net_no_run_fires_in_left_due() {
    let found = stopped_in_flight(lot, (4, false, 10));
    assert_eq!(
        (
            &found["reason"],
            &found["next_due"],
            &found["waiting"]["transition"],
            &found["waiting"]["path"][0]["place"],
        ),
        (
            &json!("until_reached"),
            &json!(at(4)),
            &json!("Ping"),
            &json!("Lot")
        ),
        "{found}"
    );
}

/// `Charge`, whose first try is declined and whose second is due in
/// `wait` seconds.
fn charging(b: &mut NetBuilder, inline: bool, wait: u64) {
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    b.seed(orders, [7]);
    let mut charge = b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (paid.named("paid"),),
        |_: Lent<u32>| Err::<(u32,), _>(std::io::Error::other("declined")),
    );
    charge
        .tries(2)
        .wait_between_tries(Timing::after(secs(wait)));
    if inline {
        charge.inline();
    }
}

/// `Charge`'s second try, due at 5, waits for the one thread, which `Work`
/// has.
#[test]
fn a_started_net_with_a_firing_in_flight_names_a_try_due_that_waits_for_its_thread() {
    let gate = Gate::new();
    let held = gate.clone();
    let make = move |b: &mut NetBuilder| {
        charging(b, false, 5);
        working(b, &held, 600);
    };
    let mut h = H::load(make, None, true, 1);
    h.result("fire", json!({"transition": "Charge", "wait": false}));
    h.wakes.take(1);
    h.input(Input::Returned);
    h.result("fire", json!({"transition": "Work"}));
    gate.arrivals(1);
    let found = h.start_until(0, 10, true);
    gate.open();
    h.wakes.take(1);
    h.input(Input::Returned);
    assert_eq!(
        (&found["reason"], &found["next_due"], &found["waiting"]),
        (
            &json!("until_reached"),
            &json!(at(5)),
            &json!({
                "kind": "clock",
                "at": at(5),
                "what": "try",
                "transition": "Charge",
                "firing": 1,
                "switched_off": false,
                "words": format!(
                    "waits for the clock: the next try of firing 1 of transition \"Charge\" \
                     has been due since {}",
                    at(5)
                ),
            })
        ),
        "{found}"
    );
}

/// The net of the token of `Jobs`: `Ping`, every 4 seconds.
fn pinging() -> Net {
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
    inner.build().unwrap()
}

/// `Mix`, in flight at the instant, took the token whose net has `Ping`
/// due: the stop says where that token was taken from, a place of the net's
/// own or a port of its subnet `Hall`, the net's nested id and who holds it,
/// whether or not the net it was taken from has something timed of its own.
#[test]
fn a_started_net_names_what_is_due_in_a_net_its_firing_in_flight_took() {
    for (port, beside) in [(false, false), (false, true), (true, false), (true, true)] {
        let case = format!("port {port}, beside {beside}");
        let gate = Gate::new();
        let held = gate.clone();
        let make = move |b: &mut NetBuilder| {
            let ring = |b: &mut NetBuilder| {
                if beside {
                    moving_on(b, "Ring", ("Bells", "Rung"))
                        .inline()
                        .timing(Timing::after(secs(60)));
                }
            };
            let jobs = if port {
                let mut hall = NetBuilder::new();
                hall.exposed();
                let jobs = hall.place_nested::<Net>("Jobs");
                hall.port(jobs);
                hall.stepping(jobs, Stepping::Passive);
                hall.seed(jobs, [pinging()]);
                ring(&mut hall);
                let hall = b.subnet_place("Hall", hall.build().unwrap());
                b.port_of::<Net>(hall, "Jobs")
            } else {
                let jobs = b.place_nested::<Net>("Jobs");
                b.stepping(jobs, Stepping::Passive);
                b.seed(jobs, [pinging()]);
                ring(b);
                jobs
            };
            let done = b.place_nested::<Net>("Done");
            b.stepping(done, Stepping::Passive);
            let held = held.clone();
            b.transition(
                "Mix",
                (TakeArc::new(jobs).named("job"),),
                (done.named("done").passing_on("job"),),
                move |job: Lent<Net>| {
                    held.pass();
                    (job.pass_on(),)
                },
            )
            .real_time_limit(secs(600));
        };
        let mut h = H::load(make, None, true, 1);
        let state = h.result("get_state", json!({}));
        let mut path = json!([{"place": "Jobs", "token": "0", "net": ""}]);
        let mut around = &state["marking"]["places"];
        let mut within = String::new();
        if port {
            path.as_array_mut()
                .unwrap()
                .insert(0, json!({"place": "Hall"}));
            around = &around["Hall"]["ports"];
            within = " (in the net of the subnet place \"Hall\")".to_owned();
        }
        let taken = &around["Jobs"]["tokens"][0]["nets"][0]["nested_id"];
        assert!(taken.is_string(), "{case}: {state:#}");
        h.result("fire", json!({"transition": "Mix"}));
        gate.arrivals(1);
        let found = h.start_until(0, 10, true);
        gate.open();
        h.wakes.take(1);
        h.input(Input::Returned);
        assert_eq!(
            (&found["reason"], &found["next_due"], &found["waiting"]),
            (
                &json!("until_reached"),
                &json!(at(4)),
                &json!({
                    "kind": "clock",
                    "at": at(4),
                    "what": "fire",
                    "transition": "Ping",
                    "switched_off": false,
                    "path": path,
                    "nested_id": taken,
                    "holder": {"firing": 1, "transition": "Mix", "state": "in_flight"},
                    "words": format!(
                        "waits for the clock: transition \"Ping\" has been due to fire since \
                         {}, its net held by firing 1 of transition \"Mix\" of net \"net\", until \
                         it lands (in the net of token 0 of place \"Jobs\"){within}",
                        at(4)
                    ),
                })
            ),
            "{case}"
        );
    }
}

/// `Mix`'s own deadline passes as the last turn looks, `Look`'s guard
/// taking a second to answer: `Mix` was launched, and the stop names
/// nothing.
#[test]
fn a_deadline_that_passes_as_the_last_turn_looks_is_nothing_left_due() {
    let gate = Gate::new();
    let held = gate.clone();
    let slow = Arc::new(std::sync::Mutex::new(None::<ManualTime>));
    let reads = Arc::clone(&slow);
    let make = move |b: &mut NetBuilder| {
        let jobs = b.place::<u32>("Jobs");
        b.seed(jobs, [1]);
        let held = held.clone();
        b.transition(
            "Mix",
            (TakeArc::new(jobs).named("job"),),
            (),
            move |_: Lent<u32>| held.pass(),
        )
        .real_time_limit(secs(600))
        .net_time_deadline(Timing::after(secs(11)));
        let reads = Arc::clone(&reads);
        moving_on(b, "Look", ("Sky", "Seen"))
            .inline()
            .reads_external_state(ExternalState::new().what("the sky"))
            .guard(Guard::function("clear", ("token",), move |_: &u32| {
                if let Some(hand) = reads.lock().unwrap().take() {
                    hand.move_on(secs(1));
                }
                false
            }));
    };
    let mut h = H::load(make, None, true, 1);
    h.result("fire", json!({"transition": "Mix"}));
    gate.arrivals(1);
    h.result("start", json!({"until": at(10)}));
    h.hand.move_on(secs(10));
    *slow.lock().unwrap() = Some(h.hand.clone());
    let lines = h.input(Input::Tick);
    assert!(slow.lock().unwrap().is_none(), "the guard was asked");
    assert_eq!(
        stopped(&lines),
        json!({"reason": "until_reached", "marking_stamp": 1, "running": false, "running_stamp": 2})
    );
    gate.open();
}

/// `Look`'s guard reads the sky, which the net does not hold: the last turn
/// asks it once, and the stop, with `Bake` left due or not, nothing more.
#[test]
fn a_stop_with_a_firing_in_flight_asks_nothing_its_last_turn_asked_again() {
    for left in [false, true] {
        let gate = Gate::new();
        let held = gate.clone();
        let asked = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&asked);
        let make = move |b: &mut NetBuilder| {
            working(b, &held, 600);
            if left {
                baking(b);
            }
            let count = Arc::clone(&count);
            moving_on(b, "Look", ("Sky", "Seen"))
                .inline()
                .reads_external_state(ExternalState::new().what("the sky"))
                .guard(Guard::function("clear", ("token",), move |_: &u32| {
                    count.fetch_add(1, Ordering::SeqCst);
                    false
                }));
        };
        let mut h = H::load(make, None, true, 1);
        h.result("fire", json!({"transition": "Work"}));
        gate.arrivals(1);
        h.result("start", json!({"until": at(10)}));
        h.hand.move_on(secs(10));
        asked.store(0, Ordering::SeqCst);
        let found = stopped(&h.input(Input::Tick));
        assert_eq!(
            (
                &found["reason"],
                found.get("waiting").is_some(),
                asked.load(Ordering::SeqCst)
            ),
            (&json!("until_reached"), left, 1),
            "{found}"
        );
        gate.open();
        h.wakes.take(1);
        h.input(Input::Returned);
    }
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
                Due::Try => charging(b, true, 10),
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
            (&json!("until_reached"), &json!(at(10)), &expected),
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

/// `Move`, inline, due at the instant, whose token enables `Judge`, one of
/// whose functions, `judged`, fails.
fn judging(b: &mut NetBuilder, judged: Judged) {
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
}

/// `Move`, due at the instant, is the last turn's firing, and enables
/// `Judge`, whose function fails: the net stops with that, in the panic's
/// words, as the library's run ends with it. On a clock that moves it stopped `until_reached`. The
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
        let make = move |b: &mut NetBuilder| judging(b, judged);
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
            assert!(
                found["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("cannot read it")),
                "{judged:?}, moving {moving}: {found}"
            );
            found.as_object_mut().unwrap().remove("marking_stamp");
            said.push(found);
        }
        assert_eq!(said[0], said[1], "{judged:?}: alike on either clock");
        // With `Work` in flight at the instant too: it stopped
        // `until_reached`.
        let found = stopped_in_flight(move |b| judging(b, judged), (4, false, 10));
        assert_eq!(found["reason"], "transition_failed", "{judged:?}: {found}");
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
            let stop = stopped(&lines);
            assert_eq!(stop["reason"], "until_reached", "{ticks:?}, {left}");
            assert_eq!(stop["waiting"].is_object(), left, "{ticks:?}, {left}");
        }
    }
}
