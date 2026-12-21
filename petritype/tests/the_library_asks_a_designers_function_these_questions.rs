//! Records every call the library makes of a designer's function, with the
//! arguments handed, in a few small nets: what a program's questions, a
//! fire, a step and a run each ask, about which tokens, in which order. A
//! call marked `=` asks a question again, and its note says why; `|` marks
//! where the program's next call begins.

mod support;

#[path = "support/call_counts.rs"]
mod call_counts;

use std::sync::Arc;
use std::time::Duration;

use petritype::drivers::{self, Limits, Mode};
use petritype::{Firing, Net, TransitionId};

use call_counts::{
    AUTO_CONCURRENCY_TWO, CAN_LAUNCH, Call, Calls, DECLARED, GUARD_SAYS_NO, Hold,
    INHIBITOR_AND_SURVEY, NET_INSIDE, OUTPUT_PLACE_FULL, SECOND_TOKEN_ACCEPTED, SITUATIONS, TIMED,
    TOKEN_IN_USE, TWO_ARCS, check, net_of, nine, repeats,
};
use support::gate::Gate;

/// The net of a situation in its state.
struct Setup {
    net: Net,
    calls: Calls,
    /// Where `Look`'s function waits.
    gate: Gate,
    /// The firing of `Look` in flight, where there is one.
    looking: Option<Firing>,
}

impl Setup {
    /// The net of `situation` built and brought to its state: for the token
    /// in use, a firing of `Look` in flight, its function held.
    fn new(situation: &'static str, external: bool) -> Setup {
        let calls = Calls::new();
        let gate = Gate::new();
        let hold: Hold = {
            let gate = gate.clone();
            Arc::new(move |_| gate.pass())
        };
        let mut net = net_of(situation, external, &calls, &hold);
        let looking = (situation == TOKEN_IN_USE).then(|| {
            let look = net.transition_named("Look").expect("a reader");
            let firing = net.fire(look).expect("Look launches").expect("named");
            gate.arrivals(1);
            firing
        });
        Setup {
            net,
            calls,
            gate,
            looking,
        }
    }

    /// The net `Work` is in, and `Work`: the net itself, or the one its
    /// token carries.
    fn bench(&self) -> (&Net, TransitionId) {
        let bench = match self.net.place_named("Yard") {
            Some(yard) => {
                let (token, _) = self.net.tokens(yard).next().expect("a net in the yard");
                self.net.nested(yard, token).expect("the token's nets")[0].1
            }
            None => &self.net,
        };
        (
            bench,
            bench.transition_named("Work").expect("a bench works"),
        )
    }

    /// Lets `Look`'s function go and waits for its firing: no thread of the
    /// test outlives it.
    fn finish(mut self) {
        self.gate.open();
        if let Some(firing) = self.looking.take() {
            let _ = self.net.wait(&[firing]);
        }
    }
}

/// What a program asks to describe the transitions: the listing of their
/// statuses, then the status of `Work` alone, then what the net waits for,
/// each a call of its own.
const LISTING: &str = "listing";
/// An unnamed fire: the net's choice, here or in a net inside.
const FIRE: &str = "fire";
/// A step of the net's own transitions.
const STEP: &str = "step";
/// A sequential run until the net is at rest; for the timed transition,
/// until a minute has passed on the clock.
const RUN: &str = "run";
/// Building the net and bringing it to its state.
const BUILD: &str = "build";

/// The calls `act` makes of the net of `situation`, set up afresh;
/// `external` says whether `Work` declares that it reads external state.
fn asked(situation: &'static str, external: bool, act: &str) -> Vec<Call> {
    let mut setup = Setup::new(situation, external);
    if act != BUILD {
        setup.calls.take();
    }
    match act {
        BUILD => {}
        LISTING => {
            let (bench, work) = setup.bench();
            let _ = bench.transition_statuses();
            setup.calls.next_call();
            let _ = bench.transition_status(work);
            setup.calls.next_call();
            let _ = setup.net.waiting();
        }
        FIRE => {
            setup
                .net
                .fire(None)
                .expect("an unnamed fire is not refused");
        }
        STEP => {
            setup.net.step().expect("a step is not refused");
        }
        RUN => {
            let until = (situation == TIMED).then(|| nine() + Duration::from_secs(60));
            let limits = Limits {
                until,
                ..Limits::default()
            };
            drivers::run(&mut setup.net, Mode::Sequential, limits).expect("the run ends");
        }
        other => panic!("no act is named {other:?}"),
    }
    let made = setup.calls.take();
    setup.finish();
    made
}

/// Does each of `acts` to the net of `situation`, set up afresh for each,
/// and compares the calls each makes with those `expected`, the same for
/// them all.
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

/// The general check: no act in any situation asks a function twice with
/// the same arguments in one piece of work ([`repeats`]), declaring
/// external state or not. A run is not made while a token is in use, since
/// it would wait for `Look`.
#[test]
fn no_act_repeats_a_call_with_the_same_arguments() {
    for situation in SITUATIONS {
        for external in [false, true] {
            if external && !DECLARED.contains(&situation) {
                continue;
            }
            let mut acts = vec![LISTING, FIRE, STEP];
            if situation != TOKEN_IN_USE {
                acts.push(RUN);
            }
            if situation == TIMED {
                acts.push(BUILD);
            }
            for act in acts {
                let repeated = repeats(&asked(situation, external, act), external);
                assert!(
                    repeated.is_empty(),
                    "{situation}, external {external}, {act}: {repeated:?}"
                );
            }
        }
    }
}

#[test]
fn every_situation_is_what_its_name_says() {
    // Whether `Work` is enabled, its enabling degree, and whether an
    // unnamed fire launches it.
    let says = [
        (CAN_LAUNCH, true, 1, true),
        (SECOND_TOKEN_ACCEPTED, true, 1, true),
        (GUARD_SAYS_NO, false, 0, false),
        (TOKEN_IN_USE, true, 0, false),
        (OUTPUT_PLACE_FULL, false, 0, false),
        (TWO_ARCS, true, 1, true),
        (AUTO_CONCURRENCY_TWO, true, 2, true),
        (TIMED, true, 1, false),
        (INHIBITOR_AND_SURVEY, true, 1, true),
        (NET_INSIDE, true, 1, true),
    ];
    assert_eq!(says.map(|(situation, ..)| situation), SITUATIONS);
    for (situation, enabled, degree, launches) in says {
        let mut setup = Setup::new(situation, false);
        let (bench, work) = setup.bench();
        let status = bench.transition_status(work).expect("Work");
        assert_eq!(status.enabled, enabled, "{situation}");
        assert_eq!(status.enabling_degree, degree, "{situation}");
        let fired = setup.net.fire(None).expect("not refused");
        assert_eq!(fired.is_some(), launches, "{situation}");
        setup.finish();
    }
}

// How to read an act. Each line is a part of it: its calls in the order
// made, written `function(arguments)`, then who asks; `|` marks where the
// program's next call begins. `=` marks a call that repeats an earlier call
// of the act, the same function handed the same arguments: a known
// shortfall, its reason after `again:`. A function asked
// about other arguments than before has no mark, and its line says after
// `other:` why that is justified. One list given for several acts is what
// each of them asks. A job is written by its number, a key by its place
// and token, an instant by the seconds since the clock's start.

/// Jobs 1 and 2, and the guard passes the first: `Work` takes job 1.
/// Declared as reading external state or not, it asks the same.
#[test]
#[rustfmt::skip]
fn can_launch() {
    act(CAN_LAUNCH, false, &[LISTING], "
        filter(1) guard(1) priority(1) -- the listing: the first job passes
        | |                            -- the status of Work, then what the net waits for: kept
    ");
    act(CAN_LAUNCH, true, &[LISTING], "
        filter(1) guard(1) priority(1)      -- the listing: the first job passes
        | =filter(1) =guard(1) =priority(1) -- the status of Work; again: by design, external state in a new piece of work
        | =filter(1) =guard(1) =priority(1) -- what the net waits for; again: by design, as above
    ");
    for external in [false, true] {
        act(CAN_LAUNCH, external, &[FIRE, STEP], "
            filter(1) guard(1) priority(1) -- choice
            function(1) placement(10)      -- function
            key(Done:10)                   -- landing: the token made
        ");
        act(CAN_LAUNCH, external, &[RUN], "
            filter(1) guard(1) priority(1)         -- choice
            function(1) placement(10) key(Done:10) -- function, landing
            filter(2) guard(2) priority(2)         -- choice; other: the job that stayed
            function(2) placement(20) key(Done:20) -- function, landing; other: the next firing
        ");
    }
}

/// Jobs 1 and 2: the guard refuses the first and passes the second.
#[test]
#[rustfmt::skip]
fn second_token_accepted() {
    act(SECOND_TOKEN_ACCEPTED, false, &[LISTING], "
        filter(1) guard(1) filter(2) guard(2) priority(2) -- the listing; other: each job until one passes
        | |                                               -- the status of Work, then what the net waits for: kept
    ");
    act(SECOND_TOKEN_ACCEPTED, false, &[FIRE, STEP], "
        filter(1) guard(1) filter(2) guard(2) priority(2) -- choice; other: each job until one passes
        key(Done:20)                                      -- landing: the token made
    ");
    act(SECOND_TOKEN_ACCEPTED, false, &[RUN], "
        filter(1) guard(1) filter(2) guard(2) priority(2) -- choice; other: each job until one passes
        key(Done:20)                                      -- landing: the token made
        =filter(1) =guard(1)                              -- choice; again: the firing changed Jobs
    ");
}

/// Job 1, which the guard refuses: `Work` is not enabled. Declared as
/// reading external state or not, each act asks once.
#[test]
#[rustfmt::skip]
fn guard_says_no() {
    act(GUARD_SAYS_NO, false, &[LISTING], "
        filter(1) guard(1) -- the listing: the guard says no, and its answer stands
        | |                -- the status of Work, then what the net waits for: kept
    ");
    act(GUARD_SAYS_NO, true, &[LISTING], "
        filter(1) guard(1)    -- the listing: the guard says no
        | =filter(1) =guard(1) -- the status of Work; again: by design, external state in a new piece of work
        | =filter(1) =guard(1) -- what the net waits for; again: by design, as above
    ");
    for external in [false, true] {
        act(GUARD_SAYS_NO, external, &[FIRE, STEP, RUN], "
            filter(1) guard(1) -- the guard says no, and its answer stands
        ");
    }
}

/// Job 1, which a firing of `Look` in flight reads: `Work` is enabled and
/// waits for a free token. A run would wait for `Look`, so none is made.
#[test]
#[rustfmt::skip]
fn token_in_use() {
    act(TOKEN_IN_USE, false, &[LISTING], "
        filter(1) guard(1) priority(1) -- the listing: the job is in use, counted, the guard is asked
        | |                            -- the status of Work, then what the net waits for: kept
    ");
    act(TOKEN_IN_USE, true, &[LISTING], "
        filter(1) guard(1) priority(1)      -- the listing: the job is in use, counted, the guard is asked
        | =filter(1) =guard(1) =priority(1) -- the status of Work; again: by design, external state in a new piece of work
        | =filter(1) =guard(1) =priority(1) -- what the net waits for; again: by design, as above
    ");
    for external in [false, true] {
        act(TOKEN_IN_USE, external, &[FIRE, STEP], "
            filter(1) guard(1) priority(1) -- the job is in use: counted, the guard is asked
        ");
    }
}

/// Job 1, and `Done`, of capacity 1, is full: `Work` is not enabled. What
/// holds it back, which the listing tells, reads the answers the search
/// for a launch gave.
#[test]
#[rustfmt::skip]
fn output_place_full() {
    act(OUTPUT_PLACE_FULL, false, &[LISTING], "
        filter(1) guard(1) -- the listing: Done has no room
        | |                -- the status of Work, then what the net waits for: kept
    ");
    act(OUTPUT_PLACE_FULL, false, &[FIRE, STEP, RUN], "
        filter(1) guard(1) -- Done has no room
    ");
}

/// Job 1 and tools 20 and 10: the guard is asked of pairs, and passes the
/// second.
#[test]
#[rustfmt::skip]
fn two_arcs() {
    act(TWO_ARCS, false, &[LISTING], "
        filter(1) guard(1,20) guard(1,10) priority(1) -- the listing; other: each pair until one passes
        | |                                           -- the status of Work, then what the net waits for: kept
    ");
    act(TWO_ARCS, false, &[FIRE, STEP, RUN], "
        filter(1) guard(1,20) guard(1,10) priority(1) -- choice; other: each pair until one passes
        key(Done:10)                                  -- landing: the token made
    ");
}

/// Jobs 1 and 2, and `Work` has an auto-concurrency of 2: a step launches
/// both. The net has a selector.
#[test]
#[rustfmt::skip]
fn auto_concurrency_two() {
    act(AUTO_CONCURRENCY_TWO, false, &[LISTING], "
        filter(1) guard(1) priority(1) -- the listing: the first binding
        filter(2) guard(2)             -- enabling degree; other: a second firing would take it
        | |                            -- the status of Work, then what the net waits for: kept
    ");
    act(AUTO_CONCURRENCY_TWO, false, &[FIRE], "
        filter(1) guard(1) priority(1) selector(Work) -- choice
        key(Done:10)                                  -- landing: the token made
    ");
    act(AUTO_CONCURRENCY_TWO, false, &[STEP], "
        filter(1) guard(1) priority(1) selector(Work) -- choice
        filter(2) guard(2) priority(2)                -- choice after the launch; other: the job that stayed
        =selector(Work)                               -- again: by design, a choice for each launch
        key(Done:10) key(Done:20)                     -- landing; other: the tokens made
    ");
    act(AUTO_CONCURRENCY_TWO, false, &[RUN], "
        filter(1) guard(1) priority(1) selector(Work) -- choice
        key(Done:10)                                  -- landing: the token made
        filter(2) guard(2) priority(2)                -- choice; other: the job that stayed
        =selector(Work)                               -- again: by design, a choice for each launch
        key(Done:20)                                  -- landing; other: the token made
    ");
}

/// Job 1, and `Work` is timed, due in thirty seconds, with a deadline and two
/// tries, its function failing the first. Only a run that goes by the
/// clock fires it.
#[test]
#[rustfmt::skip]
fn timed() {
    act(TIMED, false, &[BUILD], "
        key(Jobs:1)                    -- a token enters
        filter(1) guard(1) timing(+0s) -- noting the timed transition
    ");
    act(TIMED, false, &[LISTING], "
        priority(1) -- the listing: the answer noting it worked out is kept
        | |         -- the status of Work, then what the net waits for: kept
    ");
    act(TIMED, false, &[FIRE, STEP], "
        priority(1) -- the answer noting it worked out is kept
    ");
    act(TIMED, false, &[RUN], "
        priority(1) deadline(+30s) function(1) -- choice, launch, function
        wait(+30s,try1)                        -- the try failed
        =function(1)                           -- again: by design, the second try of the same firing
        key(Done:10)                           -- landing: the token made
    ");
}

/// Job 1; an inhibitor arc whose filter refuses the one alarm; a survey arc
/// with a filter over all its two notes.
#[test]
#[rustfmt::skip]
fn inhibitor_and_survey() {
    act(INHIBITOR_AND_SURVEY, false, &[LISTING], "
        inhibitor_filter(7) filter(1) guard(1) filter_over_all(4,5) priority(1) -- the listing: the inhibitor arc first
        | |                                                                     -- the status of Work, then what the net waits for: kept
    ");
    act(INHIBITOR_AND_SURVEY, false, &[FIRE, STEP], "
        inhibitor_filter(7) filter(1) guard(1) filter_over_all(4,5) priority(1) -- choice
        key(Done:10)                                                            -- landing: the token made
    ");
    act(INHIBITOR_AND_SURVEY, false, &[RUN], "
        inhibitor_filter(7) filter(1) guard(1) filter_over_all(4,5) priority(1) -- choice
        key(Done:10)                                                            -- landing: the token made
        =inhibitor_filter(7)                                                    -- choice; again: the firing changed Jobs
    ");
}

/// A yard holding a net, the bench with job 1: the listing and the status
/// are asked of the net inside, the other acts made on the yard.
#[test]
#[rustfmt::skip]
fn net_inside() {
    act(NET_INSIDE, false, &[LISTING], "
        filter(1) guard(1) priority(1) -- the listing of the net inside
        | |                            -- the status of Work, then what the yard waits for: kept
    ");
    act(NET_INSIDE, false, &[FIRE, RUN], "
        filter(1) guard(1) priority(1) -- whether the net inside can go
        key(Done:10)                   -- landing: the token made
    ");
    act(NET_INSIDE, false, &[STEP], "");
}
