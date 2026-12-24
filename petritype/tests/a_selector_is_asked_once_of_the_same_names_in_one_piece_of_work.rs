//! A selector is asked once for the same names and parameters within one
//! piece of work, a fire, a step or a round of a run, and no state told asks
//! it (`rules/nets-and-tokens.md` 14, `rules/firing.md` 1): after each launch
//! of a step the net chooses again, and asks again where what it offers has
//! changed.
//!
//! The selector here records what it is handed. `A` and `B` each have two
//! tokens and may fire twice at once, and it answers the last of those
//! offered.

#[path = "support/call_counts.rs"]
mod call_counts;

use std::panic::{AssertUnwindSafe, catch_unwind};

use petritype::drivers::{self, Limits, Mode};
use petritype::priority::{Offered, Selector};
use petritype::{Lent, Net, NetBuilder, TakeArc, TransitionId};

use call_counts::Calls;

type Answer = fn(&[Offered<'_>]) -> Option<TransitionId>;

fn last(offered: &[Offered<'_>]) -> Option<TransitionId> {
    offered.last().map(|each| each.transition)
}

/// The net does not check what it keeps, since the check asks the functions
/// too.
fn bench(answer: Answer) -> (Net, Calls) {
    let calls = Calls::new();
    let mut b = NetBuilder::new();
    b.exposed();
    b.param("season", "spring".to_owned());
    for name in ["A", "B"] {
        let place = b.place::<u32>(format!("For {name}"));
        b.seed(place, [1, 2]);
        b.transition(
            name,
            (TakeArc::new(place).named("n"),),
            (),
            |_: Lent<u32>| (),
        )
        .inline()
        .auto_concurrency(2);
    }
    let record = calls.clone();
    let pick = move |offered: &[Offered<'_>], season: &String| {
        let names: Vec<&str> = offered.iter().map(|each| each.name).collect();
        record.record("asked", format!("{} in {season}", names.join(",")));
        answer(offered)
    };
    b.selector(Selector::function("pick", ("season",), pick));
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    calls.take();
    (net, calls)
}

fn asked(calls: &Calls) -> Vec<String> {
    calls.take().iter().map(ToString::to_string).collect()
}

const BOTH: &str = "asked(A,B in spring)";
const A_ALONE: &str = "asked(A in spring)";

#[test]
fn one_fire_asks_it_once_and_the_next_fire_again() {
    let (mut net, calls) = bench(last);
    for _fire in 0..2 {
        net.fire(None).expect("not refused").expect("it fires");
        assert_eq!(asked(&calls), [BOTH]);
    }
}

#[test]
fn a_state_of_every_transition_asks_it_nothing() {
    let (net, calls) = bench(last);
    assert_eq!(net.transition_statuses().len(), 2);
    let _ = net.waiting();
    assert_eq!(asked(&calls), [""; 0]);
}

/// Four launches, and two lists of names.
#[test]
fn one_step_asks_it_once_for_each_list_of_names() {
    let (mut net, calls) = bench(last);
    assert_eq!(net.step().expect("not refused").len(), 4);
    assert_eq!(asked(&calls), [BOTH, A_ALONE]);
}

#[test]
fn one_round_of_a_run_asks_it_once_for_each_list_of_names() {
    for (mode, expected) in [
        // A round for each firing.
        (Mode::Sequential, vec![BOTH, BOTH, A_ALONE, A_ALONE]),
        (Mode::Concurrent, vec![BOTH, A_ALONE]),
    ] {
        let (mut net, calls) = bench(last);
        drivers::run(&mut net, mode, Limits::default()).expect("nothing fails");
        assert_eq!(net.counts().landed, 4);
        assert_eq!(asked(&calls), expected, "{mode:?}");
    }
}

/// Within one piece of work, a parameter it is handed asks it again as it is
/// set, and a failure stands as an answer does.
#[test]
fn a_parameter_set_asks_it_again_and_a_failure_does_not() {
    let (mut net, calls) = bench(last);
    {
        let _work = net.piece_of_work();
        net.fire(None).expect("not refused").expect("it fires");
        net.set_param("season", "autumn".to_owned()).expect("set");
        net.fire(None).expect("not refused").expect("it fires");
    }
    assert_eq!(asked(&calls), [BOTH, "asked(A,B in autumn)"]);

    let (mut net, calls) = bench(|_| None);
    let _work = net.piece_of_work();
    let words = [0, 1].map(|_| net.fire(None).expect_err("it declined").to_string());
    assert_eq!(words[0], words[1]);
    assert_eq!(asked(&calls), [BOTH]);

    let (mut net, calls) = bench(|_| panic!("no choice today"));
    let _work = net.piece_of_work();
    for _look in 0..2 {
        catch_unwind(AssertUnwindSafe(|| net.fire(None))).expect_err("it goes on");
    }
    assert_eq!(asked(&calls), [BOTH]);
}
