//! Records every call a request to the runner has the library make of a
//! designer's function, with the arguments handed, on the nets the
//! library's own record is taken on: what a state request, a step and a
//! run each ask. A call marked `=` asks a question again; its note says why.

use std::sync::Arc;
use std::time::Duration;

use petritype_runner::protocol::Request;
use petritype_runner::{Input, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

#[path = "../../petritype/tests/support/call_counts.rs"]
mod call_counts;

use call_counts::{
    AUTO_CONCURRENCY_TWO, CAN_LAUNCH, Call, Calls, DECLARED, GUARD_SAYS_NO, Hold,
    INHIBITOR_AND_SURVEY, NET_INSIDE, OUTPUT_PLACE_FULL, SECOND_TOKEN_ACCEPTED, SITUATIONS, TIMED,
    TOKEN_IN_USE, TWO_ARCS, check, net_of, repeats,
};
use gate::{Gate, Wakes, settle};

/// An owner over the net of a situation.
struct Setup {
    owner: Owner,
    wakes: Wakes,
    calls: Calls,
    /// Where `Look`'s function waits.
    gate: Gate,
    /// Whether a firing of `Look` is in flight.
    looking: bool,
    next: u64,
}

impl Setup {
    /// An owner that carries the net of `situation` under the name `net`,
    /// nothing loaded yet.
    fn new(situation: &'static str, external: bool) -> Setup {
        let calls = Calls::new();
        let gate = Gate::new();
        let hold: Hold = {
            let gate = gate.clone();
            Arc::new(move |_| gate.pass())
        };
        let record = calls.clone();
        let nets = vec![NetEntry::new("net", move |_: &Params| {
            Ok(net_of(situation, external, &record, &hold))
        })];
        let mut owner = Owner::new(nets, Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        Setup {
            owner,
            wakes,
            calls,
            gate,
            looking: false,
            next: 0,
        }
    }

    /// Loads the net on a clock that stands still at the instant its
    /// factory built it at: `load` gives a net the clock the request
    /// names, the real one unless it names another.
    fn load(&mut self) {
        let clock = json!({"kind": "simulated", "start": "2027-01-15T08:00:00.000Z"});
        let lines = self.send("load", json!({"net": "net", "threads": 4, "clock": clock}));
        assert_eq!(
            lines.last().expect("an answer")["result"]["status"],
            "loaded",
            "{lines:?}"
        );
    }

    /// The lines a request and what follows it make the owner write: a
    /// tick each time a running net asks for one. No return is waited for:
    /// `Work` is inline, and `Look` is held.
    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        let request = Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        });
        settle(&mut self.owner, &self.wakes, request, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).expect("a line is JSON")),
                Outgoing::Exit => None,
            })
            .collect()
    }

    /// Lets `Look`'s function go, hears its return and has the owner land
    /// it: no thread of the test outlives it.
    fn finish(mut self) {
        self.gate.open();
        if self.looking {
            self.wakes.take(1);
            settle(&mut self.owner, &self.wakes, Input::Returned, false);
        }
    }
}

/// A state request.
const GET_STATE: &str = "get_state";
/// A step of the loaded net's own transitions.
const STEP: &str = "step";
/// A run until it stops; for the timed transition, until a minute has
/// passed on the clock.
const START: &str = "start";
/// The load.
const LOAD: &str = "load";

/// The calls `act` has the library make, sent to an owner with the net of
/// `situation` loaded afresh; `external` says whether `Work` declares that
/// it reads external state.
fn asked(situation: &'static str, external: bool, act: &str) -> Vec<Call> {
    let mut setup = Setup::new(situation, external);
    setup.load();
    if situation == TOKEN_IN_USE {
        setup.send("fire", json!({"transition": "Look"}));
        setup.gate.arrivals(1);
        setup.looking = true;
    }
    if act != LOAD {
        setup.calls.take();
    }
    match act {
        LOAD => {}
        GET_STATE | STEP => {
            let lines = setup.send(act, json!({}));
            let answer = lines.last().expect("an answer");
            assert!(answer.get("result").is_some(), "{answer}");
        }
        START => {
            let until = (situation == TIMED).then_some("2027-01-15T08:01:00.000Z");
            let lines = setup.send("start", json!({"until": until}));
            assert!(
                lines
                    .iter()
                    .any(|line| line["method"] == "execution_stopped"),
                "the run stops: {lines:?}"
            );
        }
        other => panic!("no act is named {other:?}"),
    }
    let made = setup.calls.take();
    setup.finish();
    made
}

/// Sends each of `acts` to an owner with the net of `situation` loaded
/// afresh for each, and compares the calls each makes with those
/// `expected`, the same for them all.
fn act(situation: &'static str, external: bool, acts: &[&str], expected: &str) {
    for &act in acts {
        let declared = if external {
            ", external state declared"
        } else {
            ""
        };
        let made = asked(situation, external, act);
        check(&format!("{situation}{declared}, {act}"), &made, expected);
    }
}

/// The acts whose repeats are justified though the calls recorded cannot
/// tell them apart, each with why: what reads external state is asked
/// again in the next turn of a run, a new piece of work, after the state
/// the firing left was told; and the clock `load` sets starts every wait
/// over, a change of the net.
const JUSTIFIED: [(&str, bool, &str); 2] = [(CAN_LAUNCH, true, START), (TIMED, false, LOAD)];

/// The general check: no request in any situation has the library ask a
/// function twice with the same arguments in one piece of work
/// ([`repeats`]), declaring external state or not, but the acts
/// [`JUSTIFIED`] names. A run is not made while a token is in use, since
/// it would wait for `Look`.
#[test]
fn no_act_repeats_a_call_with_the_same_arguments() {
    for situation in SITUATIONS {
        for external in [false, true] {
            if external && !DECLARED.contains(&situation) {
                continue;
            }
            let mut acts = vec![GET_STATE, STEP];
            if situation != TOKEN_IN_USE {
                acts.push(START);
            }
            if situation == TIMED {
                acts.push(LOAD);
            }
            for act in acts {
                let repeated = repeats(&asked(situation, external, act));
                let justified = JUSTIFIED.contains(&(situation, external, act));
                assert!(
                    repeated.is_empty() != justified,
                    "{situation}, external {external}, {act}: {repeated:?}"
                );
            }
        }
    }
}

// How to read an act. Each line is a part of it: its calls in the order
// made, written `function(arguments)`, then who asks. `=` marks a call that
// repeats an earlier call of the act, the same function handed the same
// arguments: a known shortfall, its reason after `again:`. A function asked
// about other arguments than before has no mark, and its line says after
// `other:` why that is justified. One list given for several acts is what
// each of them asks. A job is written by its number, a key by its place
// and token, an instant by the seconds since the clock's start.

/// Jobs 1 and 2, and the guard passes the first: `Work` takes job 1.
#[test]
#[rustfmt::skip]
fn can_launch() {
    act(CAN_LAUNCH, false, &[GET_STATE], "
        key(Jobs:1) key(Jobs:2) -- the tokens; other: each token is listed
    ");
    act(CAN_LAUNCH, false, &[STEP], "
        key(Jobs:1) function(1) placement(10) key(Done:10) -- launch, function, landing; other: the token made
        =key(Done:10)                                      -- telling the token made; again: no key is kept beside its token
        key(Jobs:2) filter(2) guard(2) priority(2)         -- telling enabled; other: the job that stayed
    ");
    act(CAN_LAUNCH, false, &[START], "
        key(Jobs:1) function(1) placement(10) key(Done:10) -- launch, function, landing; other: the token made
        =key(Done:10)                                      -- telling the token made; again: no key is kept beside its token
        key(Jobs:2) filter(2) guard(2) priority(2)         -- telling enabled; other: the job that stayed
        =key(Jobs:2)                                       -- launch; again: no key is kept beside its token
        function(2) placement(20) key(Done:20)             -- function, landing; other: the next firing
        =key(Done:20)                                      -- telling the token made; again: no key is kept beside its token
    ");
}

/// The same, `Work` declaring that it reads external state: a state, a
/// step and each turn of a run ask it afresh, once each.
#[test]
#[rustfmt::skip]
fn can_launch_declaring_external_state() {
    act(CAN_LAUNCH, true, &[GET_STATE], "
        key(Jobs:1) filter(1) guard(1) priority(1) -- the state, one piece of work
        =key(Jobs:1)                               -- the tokens; again: no key is kept beside its token
        key(Jobs:2)                                -- other: each token is listed
    ");
    act(CAN_LAUNCH, true, &[STEP], "
        key(Jobs:1) filter(1) guard(1) priority(1) -- choice
        =key(Jobs:1)                               -- launch; again: no key is kept beside its token
        function(1) placement(10) key(Done:10)     -- function, landing; other: the token made
        =key(Done:10)                              -- telling the token made; again: no key is kept beside its token
        key(Jobs:2) filter(2) guard(2) priority(2) -- telling enabled; other: the job that stayed
    ");
    act(CAN_LAUNCH, true, &[START], "
        key(Jobs:1) filter(1) guard(1) priority(1)     -- choice
        =key(Jobs:1)                                   -- launch; again: no key is kept beside its token
        function(1) placement(10) key(Done:10)         -- function, landing; other: the token made
        =key(Done:10)                                  -- telling the token made; again: no key is kept beside its token
        key(Jobs:2) filter(2) guard(2) priority(2)     -- telling enabled; other: the job that stayed
        =key(Jobs:2) =filter(2) =guard(2) =priority(2) -- the next turn's choice; again: a new piece of work
        =key(Jobs:2)                                   -- launch; again: no key is kept beside its token
        function(2) placement(20) key(Done:20)         -- function, landing; other: the next firing
        =key(Done:20)                                  -- telling the token made; again: no key is kept beside its token
    ");
}

/// Jobs 1 and 2: the guard refuses the first and passes the second.
#[test]
#[rustfmt::skip]
fn second_token_accepted() {
    act(SECOND_TOKEN_ACCEPTED, false, &[GET_STATE], "
        key(Jobs:1) key(Jobs:2) -- the tokens; other: each token is listed
    ");
    act(SECOND_TOKEN_ACCEPTED, false, &[STEP, START], "
        key(Jobs:2) key(Done:20)       -- launch, landing; other: the token made
        =key(Done:20)                  -- telling the token made; again: no key is kept beside its token
        key(Jobs:1) filter(1) guard(1) -- telling enabled; other: the job that stayed
    ");
}

/// Job 1, which the guard refuses: `Work` is not enabled. What `load`
/// worked out is kept; with external state declared, each request asks once.
#[test]
#[rustfmt::skip]
fn guard_says_no() {
    act(GUARD_SAYS_NO, false, &[GET_STATE], "
        key(Jobs:1) -- the tokens
    ");
    act(GUARD_SAYS_NO, false, &[STEP, START], "");
    act(GUARD_SAYS_NO, true, &[GET_STATE], "
        key(Jobs:1) filter(1) guard(1) -- the state, one piece of work
        =key(Jobs:1)                   -- the tokens; again: no key is kept beside its token
    ");
    act(GUARD_SAYS_NO, true, &[STEP, START], "
        key(Jobs:1) filter(1) guard(1) -- the choice, and what a run at rest waits for
    ");
}

/// Job 1, which a firing of `Look` in flight reads: `Work` is enabled and
/// waits for a free token. A run would wait for `Look`, so none is made.
#[test]
#[rustfmt::skip]
fn token_in_use() {
    act(TOKEN_IN_USE, false, &[GET_STATE], "
        key(Jobs:1)  -- the token of the firing in flight
        =key(Jobs:1) -- the tokens; again: no key is kept beside its token
    ");
    act(TOKEN_IN_USE, false, &[STEP], "");
    act(TOKEN_IN_USE, true, &[GET_STATE], "
        key(Jobs:1) filter(1) guard(1) priority(1) -- the state, one piece of work
        =key(Jobs:1) =key(Jobs:1)                  -- the token in flight, the tokens; again: no key is kept beside its token
    ");
    act(TOKEN_IN_USE, true, &[STEP], "
        key(Jobs:1) filter(1) guard(1) priority(1) -- choice
    ");
}

/// Job 1, and `Done`, of capacity 1, is full: `Work` is not enabled.
#[test]
#[rustfmt::skip]
fn output_place_full() {
    act(OUTPUT_PLACE_FULL, false, &[GET_STATE], "
        key(Jobs:1) key(Done:0) -- the tokens; other: each token is listed
    ");
    act(OUTPUT_PLACE_FULL, false, &[STEP, START], "");
}

/// Job 1 and tools 20 and 10: the guard is asked of pairs, and passes the
/// second.
#[test]
#[rustfmt::skip]
fn two_arcs() {
    act(TWO_ARCS, false, &[GET_STATE], "
        key(Jobs:1) -- the tokens
    ");
    act(TWO_ARCS, false, &[STEP, START], "
        key(Jobs:1) key(Done:10) -- launch, landing; other: the token made
        =key(Done:10)            -- telling the token made; again: no key is kept beside its token
    ");
}

/// Jobs 1 and 2, and `Work` has an auto-concurrency of 2: a step launches
/// both. The net has a selector.
#[test]
#[rustfmt::skip]
fn auto_concurrency_two() {
    act(AUTO_CONCURRENCY_TWO, false, &[GET_STATE], "
        key(Jobs:1) key(Jobs:2) -- the tokens; other: each token is listed
    ");
    act(AUTO_CONCURRENCY_TWO, false, &[STEP], "
        selector(Work) key(Jobs:1)                 -- choice, launch
        key(Jobs:2) filter(2) guard(2) priority(2) -- choice after the launch; other: the job that stayed
        =selector(Work)                            -- again: by design, a choice for each launch
        =key(Jobs:2)                               -- launch; again: no key is kept beside its token
        key(Done:10)                               -- landing; other: the token made
        =key(Done:10)                              -- telling the token made; again: no key is kept beside its token
        key(Done:20)                               -- landing; other: the token made
        =key(Done:20)                              -- telling the token made; again: no key is kept beside its token
    ");
    act(AUTO_CONCURRENCY_TWO, false, &[START], "
        selector(Work) key(Jobs:1)                 -- choice, launch
        key(Done:10)                               -- landing; other: the token made
        =key(Done:10)                              -- telling the token made; again: no key is kept beside its token
        key(Jobs:2) filter(2) guard(2) priority(2) -- telling enabled; other: the job that stayed
        =selector(Work)                            -- again: by design, a choice for each launch
        =key(Jobs:2)                               -- launch; again: no key is kept beside its token
        key(Done:20)                               -- landing; other: the token made
        =key(Done:20)                              -- telling the token made; again: no key is kept beside its token
    ");
}

/// Job 1, and `Work` is timed, due in thirty seconds, with a deadline and two
/// tries, its function failing the first. Only a run that goes by the
/// clock fires it.
#[test]
#[rustfmt::skip]
fn timed() {
    act(TIMED, false, &[LOAD], "
        key(Jobs:1)                     -- a token enters
        =key(Jobs:1) filter(1) guard(1) -- noting the timed transition; again: no key is kept beside its token
        timing(+0s)                     -- noting the timed transition
        =timing(+0s)                    -- the clock is set; again: the clock load gives starts every wait over
        priority(1)                     -- the first enabled set
    ");
    act(TIMED, false, &[GET_STATE], "
        key(Jobs:1) -- the tokens
    ");
    act(TIMED, false, &[STEP], "");
    act(TIMED, false, &[START], "
        deadline(+30s) key(Jobs:1) function(1) -- launch, function
        wait(+30s,try1)                        -- the try failed
        =function(1)                           -- again: by design, the second try of the same firing
        key(Done:10)                           -- landing; other: the token made
        =key(Done:10)                          -- telling the token made; again: no key is kept beside its token
    ");
}

/// Job 1; an inhibitor arc whose filter refuses the one alarm; a survey arc
/// with a filter over all its two notes.
#[test]
#[rustfmt::skip]
fn inhibitor_and_survey() {
    act(INHIBITOR_AND_SURVEY, false, &[GET_STATE], "
        key(Jobs:1) -- the tokens
    ");
    act(INHIBITOR_AND_SURVEY, false, &[STEP, START], "
        key(Jobs:1) key(Done:10) -- launch, landing; other: the token made
        =key(Done:10)            -- telling the token made; again: no key is kept beside its token
        inhibitor_filter(7)      -- telling enabled
    ");
}

/// A yard holding a net, the bench with job 1: the acts are made on the
/// yard.
#[test]
#[rustfmt::skip]
fn net_inside() {
    act(NET_INSIDE, false, &[GET_STATE, STEP], "");
    act(NET_INSIDE, false, &[START], "
        key(Jobs:1) key(Done:10) -- launch, landing; other: the token made
        =key(Done:10)            -- telling the token made; again: no key is kept beside its token
    ");
}
