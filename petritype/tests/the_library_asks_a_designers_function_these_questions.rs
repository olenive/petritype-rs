//! Records every call the library makes of a designer's function, with the
//! arguments handed, in a few small nets: what a program's questions, a
//! fire, a step and a run each ask, about which tokens, in which order. A
//! call marked `=` asks a question again, and its note says why.

mod support;

#[path = "support/call_counts.rs"]
mod call_counts;

use std::sync::Arc;
use std::time::Duration;

use petritype::drivers::{self, Limits, Mode};
use petritype::{Firing, Net, TransitionId};

use call_counts::{
    AUTO_CONCURRENCY_TWO, CAN_LAUNCH, Calls, GUARD_SAYS_NO, Hold, INHIBITOR_AND_SURVEY, NET_INSIDE,
    OUTPUT_PLACE_FULL, SECOND_TOKEN_ACCEPTED, SITUATIONS, TIMED, TOKEN_IN_USE, TWO_ARCS, check,
    net_of, nine,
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

/// What a program asks to describe a transition: where every transition
/// stands, then of the one whether it is enabled, its enabling degree, its
/// priority and what holds it back.
const QUESTIONS: &str = "standing and questions";
/// An unnamed fire: the net's choice, here or in a net inside.
const FIRE: &str = "fire";
/// A step of the net's own transitions.
const STEP: &str = "step";
/// A sequential run until the net is at rest; for the timed transition,
/// until a minute has passed on the clock.
const RUN: &str = "run";
/// Building the net and bringing it to its state.
const BUILD: &str = "build";

/// Does each of `acts` to the net of `situation`, set up afresh for each,
/// and compares the calls each makes with those `expected`, the same for
/// them all.
fn act(situation: &'static str, external: bool, acts: &[&str], expected: &str) {
    for &act in acts {
        let mut setup = Setup::new(situation, external);
        if act != BUILD {
            setup.calls.take();
        }
        match act {
            BUILD => {}
            QUESTIONS => {
                let (bench, work) = setup.bench();
                let _ = bench.standing();
                let _ = bench.is_enabled(work);
                let _ = bench.enabling_degree(work);
                let _ = bench.priority_of(work);
                let _ = bench.why_held_back(work);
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
        let declared = if external {
            ", external state declared"
        } else {
            ""
        };
        check(&format!("{situation}{declared}, {act}"), &made, expected);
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
        assert_eq!(bench.is_enabled(work), enabled, "{situation}");
        assert_eq!(bench.enabling_degree(work), degree, "{situation}");
        let fired = setup.net.fire(None).expect("not refused");
        assert_eq!(fired.is_some(), launches, "{situation}");
        setup.finish();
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
    act(CAN_LAUNCH, false, &[QUESTIONS], "
        key(Jobs:1) filter(1) key(Jobs:2) filter(2) guard(1)      -- standing: launch search; other: each job, then each choice until one passes
        priority(1)                                               -- standing: priority
        =key(Jobs:1) =filter(1) =key(Jobs:2) =filter(2) =guard(1) -- enabling_degree: degree search; again: it starts from the first token
    ");
    act(CAN_LAUNCH, false, &[FIRE, STEP], "
        key(Jobs:1) filter(1) key(Jobs:2) filter(2) guard(1) -- choice: launch search; other: each job, then each choice until one passes
        priority(1)                                          -- choice: priority
        =key(Jobs:1)                                         -- launch; again: no key is kept beside its token
        function(1) placement(10)                            -- function
        key(Done:10)                                         -- landing; other: the token made
    ");
    act(CAN_LAUNCH, false, &[RUN], "
        key(Jobs:1) filter(1) key(Jobs:2) filter(2) guard(1) -- choice: launch search; other: each job, then each choice until one passes
        priority(1)                                          -- choice: priority
        =key(Jobs:1)                                         -- launch; again: no key is kept beside its token
        function(1) placement(10)                            -- function
        key(Done:10)                                         -- landing; other: the token made
        =key(Jobs:2) =filter(2) guard(2)                     -- choice: launch search; again: after the firing the search starts over; other: the job that stayed
        priority(2)                                          -- choice: priority; other: the next firing
        =key(Jobs:2)                                         -- launch; again: no key is kept beside its token
        function(2) placement(20)                            -- function; other: the next firing
        key(Done:20)                                         -- landing; other: the token made
    ");
}

/// The same, `Work` declaring that it reads external state.
#[test]
#[rustfmt::skip]
fn can_launch_declaring_external_state() {
    act(CAN_LAUNCH, true, &[QUESTIONS], "
        key(Jobs:1) filter(1) key(Jobs:2) filter(2) guard(1)      -- standing: launch search; other: each job, then each choice until one passes
        priority(1)                                               -- standing: priority
        =key(Jobs:1) =filter(1) =key(Jobs:2) =filter(2) =guard(1) -- is_enabled: launch search; again: each question forgets the last
        =key(Jobs:1) =filter(1) =key(Jobs:2) =filter(2) =guard(1) -- enabling_degree: launch search; again: each question forgets the last
        =key(Jobs:1) =filter(1) =key(Jobs:2) =filter(2) =guard(1) -- enabling_degree: degree search; again: it starts from the first token
        =key(Jobs:1) =filter(1) =key(Jobs:2) =filter(2) =guard(1) -- priority_of: launch search; again: each question forgets the last
        =priority(1)                                              -- priority_of: priority; again: each question forgets the last
        =key(Jobs:1) =filter(1) =key(Jobs:2) =filter(2) =guard(1) -- why_held_back: launch search; again: each question forgets the last
    ");
    act(CAN_LAUNCH, true, &[FIRE], "
        key(Jobs:1) filter(1) key(Jobs:2) filter(2) guard(1) -- choice: launch search; other: each job, then each choice until one passes
        priority(1)                                          -- choice: priority
        =key(Jobs:1)                                         -- launch; again: no key is kept beside its token
        function(1) placement(10)                            -- function
        key(Done:10)                                         -- landing; other: the token made
    ");
    act(CAN_LAUNCH, true, &[STEP], "
        key(Jobs:1) filter(1) key(Jobs:2) filter(2) guard(1)      -- choice: launch search; other: each job, then each choice until one passes
        priority(1)                                               -- choice: priority
        =key(Jobs:1) =filter(1) =key(Jobs:2) =filter(2) =guard(1) -- launch: launch search; again: the launch forgets what the choice worked out
        =key(Jobs:1)                                              -- launch; again: no key is kept beside its token
        function(1) placement(10)                                 -- function
        key(Done:10)                                              -- landing; other: the token made
    ");
    act(CAN_LAUNCH, true, &[RUN], "
        key(Jobs:1) filter(1) key(Jobs:2) filter(2) guard(1) -- choice: launch search; other: each job, then each choice until one passes
        priority(1)                                          -- choice: priority
        =key(Jobs:1)                                         -- launch; again: no key is kept beside its token
        function(1) placement(10)                            -- function
        key(Done:10)                                         -- landing; other: the token made
        =key(Jobs:2) =filter(2) guard(2)                     -- choice: launch search; again: after the firing the search starts over; other: the job that stayed
        priority(2)                                          -- choice: priority; other: the next firing
        =key(Jobs:2)                                         -- launch; again: no key is kept beside its token
        function(2) placement(20)                            -- function; other: the next firing
        key(Done:20)                                         -- landing; other: the token made
    ");
}

/// Jobs 1 and 2: the guard refuses the first and passes the second.
#[test]
#[rustfmt::skip]
fn second_token_accepted() {
    act(SECOND_TOKEN_ACCEPTED, false, &[QUESTIONS], "
        key(Jobs:1) filter(1) key(Jobs:2) filter(2) guard(1) guard(2)    -- standing: launch search; other: each job, then each choice until one passes
        priority(2)                                                      -- standing: priority
        =key(Jobs:1) =filter(1) =key(Jobs:2) =filter(2) =guard(1) =guard(2) -- enabling_degree: degree search; again: it starts from the first token
    ");
    act(SECOND_TOKEN_ACCEPTED, false, &[FIRE, STEP], "
        key(Jobs:1) filter(1) key(Jobs:2) filter(2) guard(1) guard(2) -- choice: launch search; other: each job, then each choice until one passes
        priority(2)                                                   -- choice: priority
        =key(Jobs:2)                                                  -- launch; again: no key is kept beside its token
        key(Done:20)                                                  -- landing; other: the token made
    ");
    act(SECOND_TOKEN_ACCEPTED, false, &[RUN], "
        key(Jobs:1) filter(1) key(Jobs:2) filter(2) guard(1) guard(2) -- choice: launch search; other: each job, then each choice until one passes
        priority(2)                                                   -- choice: priority
        =key(Jobs:2)                                                  -- launch; again: no key is kept beside its token
        key(Done:20)                                                  -- landing; other: the token made
        =key(Jobs:1) =filter(1) =guard(1)                             -- choice: launch search; again: after the firing the search starts over
        =key(Jobs:1) =filter(1) =guard(1)                             -- choice: enabling search; again: it asks what the launch search asked
    ");
}

/// Job 1, which the guard refuses: `Work` is not enabled.
#[test]
#[rustfmt::skip]
fn guard_says_no() {
    act(GUARD_SAYS_NO, false, &[QUESTIONS], "
        key(Jobs:1) filter(1) guard(1)    -- standing: launch search
        =key(Jobs:1) =filter(1) =guard(1) -- standing: enabling search; again: it asks what the launch search asked
        =key(Jobs:1) =filter(1) =guard(1) -- enabling_degree: degree search; again: it starts from the first token
    ");
    act(GUARD_SAYS_NO, false, &[FIRE, STEP, RUN], "
        key(Jobs:1) filter(1) guard(1)    -- choice: launch search
        =key(Jobs:1) =filter(1) =guard(1) -- choice: enabling search; again: it asks what the launch search asked
    ");
}

/// The same, `Work` declaring that it reads external state.
#[test]
#[rustfmt::skip]
fn guard_says_no_declaring_external_state() {
    act(GUARD_SAYS_NO, true, &[QUESTIONS], "
        key(Jobs:1) filter(1) guard(1)    -- standing: launch search
        =key(Jobs:1) =filter(1) =guard(1) -- standing: enabling search; again: it asks what the launch search asked
        =key(Jobs:1) =filter(1) =guard(1) -- is_enabled: launch search; again: each question forgets the last
        =key(Jobs:1) =filter(1) =guard(1) -- is_enabled: enabling search; again: it asks what the launch search asked
        =key(Jobs:1) =filter(1) =guard(1) -- enabling_degree: launch search; again: each question forgets the last
        =key(Jobs:1) =filter(1) =guard(1) -- enabling_degree: enabling search; again: it asks what the launch search asked
        =key(Jobs:1) =filter(1) =guard(1) -- enabling_degree: degree search; again: it starts from the first token
        =key(Jobs:1) =filter(1) =guard(1) -- priority_of: launch search; again: each question forgets the last
        =key(Jobs:1) =filter(1) =guard(1) -- priority_of: enabling search; again: it asks what the launch search asked
        =key(Jobs:1) =filter(1) =guard(1) -- why_held_back: launch search; again: each question forgets the last
        =key(Jobs:1) =filter(1) =guard(1) -- why_held_back: enabling search; again: it asks what the launch search asked
    ");
    act(GUARD_SAYS_NO, true, &[FIRE, STEP], "
        key(Jobs:1) filter(1) guard(1)    -- choice: launch search
        =key(Jobs:1) =filter(1) =guard(1) -- choice: enabling search; again: it asks what the launch search asked
    ");
    act(GUARD_SAYS_NO, true, &[RUN], "
        key(Jobs:1) filter(1) guard(1)    -- choice: launch search
        =key(Jobs:1) =filter(1) =guard(1) -- choice: enabling search; again: it asks what the launch search asked
        =key(Jobs:1) =filter(1) =guard(1) -- check before the run ends: launch search; again: it forgets what the choice worked out
        =key(Jobs:1) =filter(1) =guard(1) -- check before the run ends: enabling search; again: it asks what the launch search asked
        =key(Jobs:1) =filter(1) =guard(1) -- what the run waits for: launch search; again: it forgets what the choice worked out
        =key(Jobs:1) =filter(1) =guard(1) -- what the run waits for: enabling search; again: it asks what the launch search asked
        =key(Jobs:1) =filter(1) =guard(1) -- what the run waits for, the clock: launch search; again: it forgets what the choice worked out
        =key(Jobs:1) =filter(1) =guard(1) -- what the run waits for, the clock: enabling search; again: it asks what the launch search asked
    ");
}

/// Job 1, which a firing of `Look` in flight reads: `Work` is enabled and
/// waits for a free token. A run would wait for `Look`, so none is made.
#[test]
#[rustfmt::skip]
fn token_in_use() {
    act(TOKEN_IN_USE, false, &[QUESTIONS], "
        key(Jobs:1) filter(1)            -- standing: launch search
        =key(Jobs:1) =filter(1) guard(1) -- standing: enabling search; again: it asks what the launch search asked
        priority(1)                      -- standing: priority
        =key(Jobs:1) =filter(1)          -- enabling_degree: degree search; again: it starts from the first token
    ");
    act(TOKEN_IN_USE, false, &[FIRE, STEP], "
        key(Jobs:1) filter(1)            -- choice: launch search
        =key(Jobs:1) =filter(1) guard(1) -- choice: enabling search; again: it asks what the launch search asked
        priority(1)                      -- choice: priority
    ");
}

/// The same, `Work` declaring that it reads external state.
#[test]
#[rustfmt::skip]
fn token_in_use_declaring_external_state() {
    act(TOKEN_IN_USE, true, &[QUESTIONS], "
        key(Jobs:1) filter(1)             -- standing: launch search
        =key(Jobs:1) =filter(1) guard(1)  -- standing: enabling search; again: it asks what the launch search asked
        priority(1)                       -- standing: priority
        =key(Jobs:1) =filter(1)           -- is_enabled: launch search; again: each question forgets the last
        =key(Jobs:1) =filter(1) =guard(1) -- is_enabled: enabling search; again: it asks what the launch search asked
        =key(Jobs:1) =filter(1)           -- enabling_degree: launch search; again: each question forgets the last
        =key(Jobs:1) =filter(1) =guard(1) -- enabling_degree: enabling search; again: it asks what the launch search asked
        =key(Jobs:1) =filter(1)           -- enabling_degree: degree search; again: it starts from the first token
        =key(Jobs:1) =filter(1)           -- priority_of: launch search; again: each question forgets the last
        =key(Jobs:1) =filter(1) =guard(1) -- priority_of: enabling search; again: it asks what the launch search asked
        =priority(1)                      -- priority_of: priority; again: each question forgets the last
        =key(Jobs:1) =filter(1)           -- why_held_back: launch search; again: each question forgets the last
        =key(Jobs:1) =filter(1) =guard(1) -- why_held_back: enabling search; again: it asks what the launch search asked
    ");
    act(TOKEN_IN_USE, true, &[FIRE, STEP], "
        key(Jobs:1) filter(1)            -- choice: launch search
        =key(Jobs:1) =filter(1) guard(1) -- choice: enabling search; again: it asks what the launch search asked
        priority(1)                      -- choice: priority
    ");
}

/// Job 1, and `Done`, of capacity 1, is full: `Work` is not enabled.
#[test]
#[rustfmt::skip]
fn output_place_full() {
    act(OUTPUT_PLACE_FULL, false, &[QUESTIONS], "
        key(Jobs:1) filter(1) guard(1)    -- standing: launch search
        =key(Jobs:1) =filter(1) =guard(1) -- standing: enabling search; again: it asks what the launch search asked
        =key(Jobs:1) =filter(1) =guard(1) -- enabling_degree: degree search; again: it starts from the first token
        =key(Jobs:1) =filter(1) =guard(1) -- why_held_back: search without limits; again: it starts from the first token
    ");
    act(OUTPUT_PLACE_FULL, false, &[FIRE, STEP, RUN], "
        key(Jobs:1) filter(1) guard(1)    -- choice: launch search
        =key(Jobs:1) =filter(1) =guard(1) -- choice: enabling search; again: it asks what the launch search asked
    ");
}

/// Job 1 and tools 20 and 10: the guard is asked of pairs, and passes the
/// second.
#[test]
#[rustfmt::skip]
fn two_arcs() {
    act(TWO_ARCS, false, &[QUESTIONS], "
        key(Jobs:1) filter(1) guard(1,20) guard(1,10)     -- standing: launch search; other: each job, then each choice until one passes
        priority(1)                                       -- standing: priority
        =key(Jobs:1) =filter(1) =guard(1,20) =guard(1,10) -- enabling_degree: degree search; again: it starts from the first token
    ");
    act(TWO_ARCS, false, &[FIRE, STEP, RUN], "
        key(Jobs:1) filter(1) guard(1,20) guard(1,10) -- choice: launch search; other: each job, then each choice until one passes
        priority(1)                                   -- choice: priority
        =key(Jobs:1)                                  -- launch; again: no key is kept beside its token
        key(Done:10)                                  -- landing; other: the token made
    ");
}

/// Jobs 1 and 2, and `Work` has an auto-concurrency of 2: a step launches
/// both. The net has a selector.
#[test]
#[rustfmt::skip]
fn auto_concurrency_two() {
    act(AUTO_CONCURRENCY_TWO, false, &[QUESTIONS], "
        key(Jobs:1) filter(1) key(Jobs:2) filter(2) guard(1)      -- standing: launch search; other: each job, then each choice until one passes
        priority(1)                                               -- standing: priority
        =key(Jobs:1) =filter(1) =key(Jobs:2) =filter(2) =guard(1) -- enabling_degree: degree search; again: it starts from the first token
        =key(Jobs:1) =filter(1) =key(Jobs:2) =filter(2) guard(2)  -- enabling_degree: degree search; again: every job again, the first binding set aside; other: a second firing would choose it
    ");
    act(AUTO_CONCURRENCY_TWO, false, &[FIRE], "
        key(Jobs:1) filter(1) key(Jobs:2) filter(2) guard(1) -- choice: launch search; other: each job, then each choice until one passes
        priority(1)                                          -- choice: priority
        selector(Work)                                       -- choice
        =key(Jobs:1)                                         -- launch; again: no key is kept beside its token
        key(Done:10)                                         -- landing; other: the token made
    ");
    act(AUTO_CONCURRENCY_TWO, false, &[STEP], "
        key(Jobs:1) filter(1) key(Jobs:2) filter(2) guard(1) -- choice: launch search; other: each job, then each choice until one passes
        priority(1)                                          -- choice: priority
        selector(Work)                                       -- choice
        =key(Jobs:1)                                         -- launch; again: no key is kept beside its token
        =key(Jobs:2) =filter(2) guard(2)                     -- choice after the launch: launch search; again: after the launch the search starts over; other: the job that stayed
        priority(2)                                          -- choice after the launch: priority; other: the next firing
        =selector(Work)                                      -- choice; again: by design, a choice for each launch
        =key(Jobs:2)                                         -- launch; again: no key is kept beside its token
        key(Done:10) key(Done:20)                            -- landing; other: the token made
    ");
    act(AUTO_CONCURRENCY_TWO, false, &[RUN], "
        key(Jobs:1) filter(1) key(Jobs:2) filter(2) guard(1) -- choice: launch search; other: each job, then each choice until one passes
        priority(1)                                          -- choice: priority
        selector(Work)                                       -- choice
        =key(Jobs:1)                                         -- launch; again: no key is kept beside its token
        key(Done:10)                                         -- landing; other: the token made
        =key(Jobs:2) =filter(2) guard(2)                     -- choice: launch search; again: after the firing the search starts over; other: the job that stayed
        priority(2)                                          -- choice: priority; other: the next firing
        =selector(Work)                                      -- choice; again: by design, a choice for each launch
        =key(Jobs:2)                                         -- launch; again: no key is kept beside its token
        key(Done:20)                                         -- landing; other: the token made
    ");
}

/// Job 1, and `Work` is timed, due in thirty seconds, with a deadline and two
/// tries, its function failing the first. Only a run that goes by the
/// clock fires it.
#[test]
#[rustfmt::skip]
fn timed() {
    act(TIMED, false, &[BUILD], "
        key(Jobs:1)                     -- a token enters
        =key(Jobs:1) filter(1) guard(1) -- noting the timed transition: launch search; again: no key is kept beside its token
        timing(+0s)                     -- noting the timed transition
    ");
    act(TIMED, false, &[QUESTIONS], "
        priority(1)                    -- standing: priority
        key(Jobs:1) filter(1) guard(1) -- enabling_degree: degree search
    ");
    act(TIMED, false, &[FIRE, STEP], "
        priority(1) -- choice: priority
    ");
    act(TIMED, false, &[RUN], "
        priority(1)                -- choice: priority
        deadline(+30s) key(Jobs:1) -- launch
        function(1)                -- function
        wait(+30s,try1)            -- the try failed
        =function(1)               -- the next try; again: by design, the second try of the same firing
        key(Done:10)               -- landing; other: the token made
    ");
}

/// Job 1; an inhibitor arc whose filter refuses the one alarm; a survey arc
/// with a filter over all its two notes.
#[test]
#[rustfmt::skip]
fn inhibitor_and_survey() {
    act(INHIBITOR_AND_SURVEY, false, &[QUESTIONS], "
        inhibitor_filter(7) key(Jobs:1) filter(1) guard(1) filter_over_all(4,5) -- standing: launch search
        priority(1)                                                      -- standing: priority
        =inhibitor_filter(7) =key(Jobs:1) =filter(1) =guard(1) =filter_over_all(4,5) -- enabling_degree: degree search; again: it starts from the first token
    ");
    act(INHIBITOR_AND_SURVEY, false, &[FIRE, STEP], "
        inhibitor_filter(7) key(Jobs:1) filter(1) guard(1) filter_over_all(4,5) -- choice: launch search
        priority(1)                                                      -- choice: priority
        =key(Jobs:1)                                                     -- launch; again: no key is kept beside its token
        key(Done:10)                                                     -- landing; other: the token made
    ");
    act(INHIBITOR_AND_SURVEY, false, &[RUN], "
        inhibitor_filter(7) key(Jobs:1) filter(1) guard(1) filter_over_all(4,5) -- choice: launch search
        priority(1)                                                      -- choice: priority
        =key(Jobs:1)                                                     -- launch; again: no key is kept beside its token
        key(Done:10)                                                     -- landing; other: the token made
        =inhibitor_filter(7)                                             -- choice: launch search; again: after the firing the search starts over
        =inhibitor_filter(7)                                             -- choice: enabling search; again: it asks what the launch search asked
    ");
}

/// A yard holding a net, the bench with job 1: the questions are asked of
/// the net inside, the acts made on the yard.
#[test]
#[rustfmt::skip]
fn net_inside() {
    act(NET_INSIDE, false, &[QUESTIONS], "
        key(Jobs:1) filter(1) guard(1)    -- standing: launch search
        priority(1)                       -- standing: priority
        =key(Jobs:1) =filter(1) =guard(1) -- enabling_degree: degree search; again: it starts from the first token
    ");
    act(NET_INSIDE, false, &[FIRE, RUN], "
        key(Jobs:1) filter(1) guard(1) -- whether the net inside can go: launch search
        priority(1)                    -- whether the net inside can go: priority
        =key(Jobs:1)                   -- launch; again: no key is kept beside its token
        key(Done:10)                   -- landing; other: the token made
    ");
    act(NET_INSIDE, false, &[STEP], "");
}
