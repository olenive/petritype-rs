//! A designer's filter is asked once of one token in one piece of work, a
//! choice of what to fire, a step or a state told, whichever arcs of the
//! net carry it, and its one answer stands there, a failure included
//! (`rules/nets-and-tokens.md` 14, 15). It is asked again in the next piece
//! of work where it reads external state or failed, and once a change
//! reaches the token. Each filter records what it was handed, and every
//! transition function is inline.

use crate::call_counts;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use petritype::{
    Clock, ExternalState, Filter, InhibitorArc, Launch, Lent, Net, NetBuilder, PlaceRef, ReadArc,
    ResetArc, SurveyArc, TakeArc, Timing, TransitionId,
};

use call_counts::{Calls, nine};

/// The calls recorded since the last look, as `filter(1) filter(2)`.
fn asked(calls: &Calls) -> String {
    let calls: Vec<String> = calls.take().iter().map(ToString::to_string).collect();
    calls.join(" ")
}

/// A filter that records what it is handed and accepts what `accepts` does.
fn recorded(calls: &Calls, accepts: fn(u32) -> bool) -> Filter {
    let calls = calls.clone();
    Filter::function("wanted", move |token: &u32| {
        calls.record("filter", token);
        accepts(*token)
    })
}

/// The net `b` builds, not checking what it keeps, since the check asks the
/// functions too; exposed, so that the test writes in it; and the record of
/// its calls emptied.
fn built(mut b: NetBuilder, calls: &Calls) -> Net {
    b.exposed();
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    calls.take();
    net
}

/// A place `P` holding `tokens`.
fn place(b: &mut NetBuilder, tokens: &[u32]) -> PlaceRef<u32> {
    let p = b.place::<u32>("P");
    b.seed(p, tokens.iter().copied());
    p
}

/// `name`, which takes one token of `p` that `filter` accepts.
fn takes(b: &mut NetBuilder, name: &str, p: PlaceRef<u32>, filter: &Filter) -> TransitionId {
    let arc = TakeArc::new(p).filter(filter.clone()).named("x");
    let mut t = b.transition(name, (arc,), (), |_: Lent<u32>| ());
    t.inline().id()
}

/// Two arcs of one transition that carry it ask it once of each token: two
/// that take, one that inhibits, one that reads what is left, and one that
/// joins it with a standard filter.
#[test]
fn two_arcs_of_one_transition_share_its_answers() {
    let calls = Calls::new();
    let wanted = recorded(&calls, |x| x < 9);
    let mut b = NetBuilder::new();
    let p = place(&mut b, &[1, 2, 3, 9]);
    b.key(p, "itself", |x: &u32| *x);
    b.transition(
        "T",
        (
            TakeArc::new(p).filter(wanted.clone()).named("a"),
            TakeArc::new(p)
                .filter(Filter::all_of([
                    Filter::at_least("itself", 2),
                    wanted.clone(),
                ]))
                .named("b"),
            SurveyArc::new(p).filter(wanted.clone()).named("rest"),
        ),
        (),
        |_: Lent<u32>, _: Lent<u32>, _: Vec<&u32>| (),
    )
    .inline()
    .inhibitor(InhibitorArc::new(p).filter(wanted).count(5).named("few"));
    let mut net = built(b, &calls);
    let statuses = net.transition_statuses();
    assert!(statuses[0].enabled);
    assert_eq!(asked(&calls), "filter(1) filter(2) filter(3) filter(9)");
    net.fire(None).expect("not refused").expect("T is firable");
    assert_eq!(
        asked(&calls),
        "",
        "the fire takes the binding the listing found"
    );
}

/// So does one filter that joins it with itself.
#[test]
fn a_filter_that_stands_twice_on_one_arc_is_asked_once() {
    let calls = Calls::new();
    let wanted = recorded(&calls, |_| true);
    let mut b = NetBuilder::new();
    let p = place(&mut b, &[1]);
    takes(&mut b, "T", p, &Filter::all_of([wanted.clone(), wanted]));
    let net = built(b, &calls);
    assert!(net.transition_statuses()[0].enabled);
    assert_eq!(asked(&calls), "filter(1)");
}

/// Two arcs share them outside any piece of work too, as a timed transition
/// is noted enabled when its net is built.
#[test]
fn two_arcs_share_its_answers_as_a_timed_transition_is_noted() {
    let calls = Calls::new();
    let wanted = recorded(&calls, |_| true);
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let p = place(&mut b, &[1, 2]);
    b.transition(
        "T",
        (
            TakeArc::new(p).filter(wanted.clone()).named("a"),
            TakeArc::new(p).filter(wanted).named("b"),
        ),
        (),
        |_: Lent<u32>, _: Lent<u32>| (),
    )
    .timing(Timing::after(Duration::from_secs(30)));
    let _net = b.build().expect("the net builds");
    assert_eq!(asked(&calls), "filter(1) filter(2)");
}

/// Two transitions that carry it ask it once of each token in a listing, a
/// fire and a step alike.
#[test]
fn two_transitions_share_its_answers() {
    let net = |calls: &Calls| {
        let wanted = recorded(calls, |x| x != 1);
        let mut b = NetBuilder::new();
        let p = place(&mut b, &[1, 2]);
        takes(&mut b, "T", p, &wanted);
        takes(&mut b, "U", p, &wanted);
        built(b, calls)
    };
    let calls = Calls::new();
    let mut listed = net(&calls);
    assert!(
        listed
            .transition_statuses()
            .iter()
            .all(|status| status.enabled)
    );
    assert_eq!(asked(&calls), "filter(1) filter(2)", "the listing");
    listed.transition_statuses();
    assert_eq!(asked(&calls), "", "kept");
    listed
        .fire(None)
        .expect("not refused")
        .expect("one is firable");
    assert_eq!(asked(&calls), "", "kept for the fire");

    net(&calls)
        .fire(None)
        .expect("not refused")
        .expect("firable");
    assert_eq!(asked(&calls), "filter(1) filter(2)", "a fire");
    assert_eq!(net(&calls).step().expect("not refused").len(), 1);
    assert_eq!(asked(&calls), "filter(1) filter(2)", "a step");
}

/// A step is one piece of work, however many firings it launches: a token
/// refused before the first is not asked of again as the place loses the
/// tokens the firings take.
#[test]
fn a_step_of_several_firings_asks_it_once_of_a_token_refused() {
    let calls = Calls::new();
    let wanted = recorded(&calls, |x| x != 1);
    let mut b = NetBuilder::new();
    let p = place(&mut b, &[1, 2, 3, 4]);
    let arc = TakeArc::new(p).filter(wanted).named("x");
    b.transition("T", (arc,), (), |_: Lent<u32>| ())
        .inline()
        .auto_concurrency(3);
    let mut net = built(b, &calls);
    assert_eq!(net.step().expect("not refused").len(), 3);
    assert_eq!(asked(&calls), "filter(1) filter(2) filter(3) filter(4)");
}

/// Where the transitions read external state it is asked again in each new
/// piece of work, once in it.
#[test]
fn one_that_reads_external_state_is_asked_once_in_each_piece_of_work() {
    let calls = Calls::new();
    let wanted = recorded(&calls, |_| true);
    let mut b = NetBuilder::new();
    let p = place(&mut b, &[1]);
    for name in ["T", "U"] {
        let arc = TakeArc::new(p).filter(wanted.clone()).named("x");
        b.transition(name, (arc,), (), |_: Lent<u32>| ())
            .inline()
            .reads_external_state(ExternalState::new());
    }
    let mut net = built(b, &calls);
    for _ in 0..2 {
        net.transition_statuses();
        assert_eq!(asked(&calls), "filter(1)", "a listing");
    }
    net.fire(None)
        .expect("not refused")
        .expect("one is firable");
    assert_eq!(asked(&calls), "filter(1)", "the fire");
}

/// One that fails is asked once in a piece of work, and fails again for the
/// other transition that carries it, with the same words; the next piece of
/// work asks it again, and, once it answers, both are enabled.
#[test]
fn one_that_fails_fails_again_without_being_asked() {
    let calls = Calls::new();
    let failing = Arc::new(AtomicBool::new(true));
    let mut b = NetBuilder::new();
    let p = place(&mut b, &[1]);
    let (record, still) = (calls.clone(), Arc::clone(&failing));
    let wanted = Filter::function("wanted", move |token: &u32| {
        record.record("filter", token);
        assert!(!still.load(Ordering::SeqCst), "the filter fails");
        true
    });
    let t = takes(&mut b, "T", p, &wanted);
    let u = takes(&mut b, "U", p, &wanted);
    let mut net = built(b, &calls);
    for _ in 0..2 {
        let statuses = net.transition_statuses();
        assert!(statuses.iter().all(|status| status.enabling_failed));
        assert_eq!(asked(&calls), "filter(1)", "a listing");
    }
    // Within one piece of work, each call that needs its answer fails.
    let work = net.piece_of_work();
    for transition in [t, u] {
        let failed = catch_unwind(AssertUnwindSafe(|| net.fire(transition)));
        let words = failed.expect_err("the filter's failure goes on");
        let words = words
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| words.downcast_ref::<&str>().copied());
        assert_eq!(words, Some("the filter fails"));
    }
    assert_eq!(asked(&calls), "filter(1)", "two fires in one piece of work");
    drop(work);
    failing.store(false, Ordering::SeqCst);
    assert!(
        net.transition_statuses()
            .iter()
            .all(|status| status.enabled)
    );
    assert_eq!(asked(&calls), "filter(1)", "asked again, and it answers");
}

/// A change that reaches the token has it asked again, between two pieces
/// of work and within one: a token replaced, which keeps its id.
#[test]
fn a_token_replaced_is_asked_of_again() {
    let calls = Calls::new();
    let wanted = recorded(&calls, |x| x == 1);
    let mut b = NetBuilder::new();
    let p = place(&mut b, &[1]);
    takes(&mut b, "T", p, &wanted);
    takes(&mut b, "U", p, &wanted);
    let mut net = built(b, &calls);
    let (token, _) = net.tokens(p.id()).next().expect("a token");
    let enabled = |net: &Net| {
        let statuses = net.transition_statuses();
        statuses.iter().filter(|status| status.enabled).count()
    };
    assert_eq!(enabled(&net), 2);
    assert_eq!(asked(&calls), "filter(1)");
    net.replace(p, token, 2).expect("replaced");
    assert_eq!(enabled(&net), 0);
    assert_eq!(asked(&calls), "filter(2)", "in the next piece of work");
    let work = net.piece_of_work();
    net.replace(p, token, 1).expect("replaced");
    assert_eq!(enabled(&net), 2);
    net.replace(p, token, 3).expect("replaced");
    assert_eq!(enabled(&net), 0);
    drop(work);
    assert_eq!(asked(&calls), "filter(1) filter(3)", "within one");
}

/// So does a change of a net the token carries, which keeps its id too; a
/// token beside it, which nothing reached, is not asked of again in the
/// same piece of work.
#[test]
fn a_token_whose_net_changed_is_asked_of_again() {
    let calls = Calls::new();
    let carrier = || {
        let mut b = NetBuilder::new();
        let cargo = b.place::<u32>("Cargo");
        b.port(cargo);
        b.build().expect("a carrier")
    };
    let record = calls.clone();
    let loaded = Filter::function("loaded", move |net: &Net| {
        let cargo = net.place_named("Cargo").expect("Cargo");
        record.record("filter", net.count(cargo));
        net.count(cargo) > 1
    });
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    b.seed(yard, [carrier(), carrier()]);
    for name in ["T", "U"] {
        let arc = TakeArc::new(yard).filter(loaded.clone()).named("x");
        b.transition(name, (arc,), (), |_: Lent<Net>| ()).inline();
    }
    let mut net = built(b, &calls);
    let (token, _) = net.tokens(yard.id()).next().expect("a carrier");
    let load = |net: &mut Net| {
        net.nested_scope(yard.id(), token, |nets| {
            let cargo = nets[0].1.place_ref::<u32>("Cargo").expect("Cargo");
            nets[0].1.put(cargo, 7);
        })
        .expect("the carrier is at rest");
    };
    let _work = net.piece_of_work();
    net.transition_statuses();
    assert_eq!(asked(&calls), "filter(0) filter(0)", "each carrier, once");
    load(&mut net);
    assert!(
        net.transition_statuses()
            .iter()
            .all(|status| !status.enabled)
    );
    assert_eq!(asked(&calls), "filter(1)", "the carrier that changed");
    load(&mut net);
    assert!(
        net.transition_statuses()
            .iter()
            .all(|status| status.enabled)
    );
    assert_eq!(asked(&calls), "filter(2)", "the carrier that changed again");
}

/// What a limit left behind is told as the firing launches: the filter is
/// asked then of the tokens the search did not come to, and of no other
/// again.
#[test]
fn telling_what_a_limit_left_behind_asks_no_token_twice() {
    let calls = Calls::new();
    let wanted = recorded(&calls, |x| x != 2);
    let mut b = NetBuilder::new();
    let p = place(&mut b, &[1, 2, 3, 4, 5]);
    let into = b.place::<u32>("Into");
    b.capacity(into, 2);
    let xs = ResetArc::new(p).filter(wanted).named("xs");
    b.transition(
        "T",
        (xs,),
        (into.named("into").passing_on("xs"),),
        |xs: Vec<Lent<u32>>| (xs.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
    )
    .waits_for_launch();
    let mut net = built(b, &calls);
    net.transition_statuses();
    assert_eq!(asked(&calls), "filter(1) filter(2) filter(3)", "the search");
    net.fire(None).expect("not refused");
    let left = &net.firings_reserved()[0].left_behind;
    assert_eq!(left[0].left, 2, "4 and 5");
    assert_eq!(asked(&calls), "filter(4) filter(5)", "the launch");
}

/// Two transitions that carry one filter over all ask it once of the same
/// tokens, and again of others.
#[test]
fn a_filter_over_all_is_asked_once_of_the_same_tokens() {
    let calls = Calls::new();
    let mut b = NetBuilder::new();
    let p = place(&mut b, &[1, 2]);
    for name in ["T", "U"] {
        // Each arc makes a filter of its own: a function that captures
        // nothing is one function all the same.
        b.transition(
            name,
            (SurveyArc::new(p).filter_all("all", every).named("xs"),),
            (),
            |_: Vec<&u32>| (),
        )
        .inline();
    }
    let mut net = built(b, &calls);
    let work = net.piece_of_work();
    net.transition_statuses();
    assert_eq!(HANDED.with(std::cell::RefCell::take), [[1, 2]]);
    net.put(p, 3);
    net.transition_statuses();
    drop(work);
    assert_eq!(HANDED.with(std::cell::RefCell::take), [[1, 2, 3]]);
}

thread_local! {
    /// What [`every`] was handed, on this test's thread.
    static HANDED: std::cell::RefCell<Vec<Vec<u32>>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn every<'a>(tokens: &[&'a u32]) -> Vec<&'a u32> {
    let values = tokens.iter().map(|token| **token).collect();
    HANDED.with(|handed| handed.borrow_mut().push(values));
    tokens.to_vec()
}

/// Two filters written in one place in the program, under one name, whose
/// captures differ are two functions, which the build cannot tell apart:
/// each arc keeps the answers of its own.
#[test]
fn two_functions_of_one_type_keep_their_own_answers() {
    let above = |least: u32| Filter::function("above", move |x: &u32| *x > least);
    let mut b = NetBuilder::new();
    let p = place(&mut b, &[5]);
    takes(&mut b, "T", p, &above(1));
    takes(&mut b, "U", p, &above(9));
    let net = b.build().expect("the net builds");
    let statuses = net.transition_statuses();
    assert_eq!([statuses[0].enabled, statuses[1].enabled], [true, false]);
}

/// Two transitions on a subnet's port, the subnet's own and one of the net
/// around it, share its answers about the tokens there, and a token the
/// net around replaces is asked of again.
#[test]
fn a_token_of_a_port_is_asked_of_once_from_either_side() {
    let calls = Calls::new();
    let wanted = recorded(&calls, |x| x == 1);
    let mut inner = NetBuilder::new();
    let port = inner.place::<u32>("Port");
    inner.port(port);
    inner.seed(port, [1]);
    takes(&mut inner, "Inside", port, &wanted);
    let inner = built(inner, &calls);
    let mut b = NetBuilder::new();
    let sub = b.subnet_place("Sub", inner);
    let window = b.port_of::<u32>(sub, "Port");
    takes(&mut b, "T", window, &wanted);
    takes(&mut b, "U", window, &wanted);
    let mut net = built(b, &calls);
    let _work = net.piece_of_work();
    let enabled = |net: &Net| {
        let statuses = net.transition_statuses();
        statuses.iter().filter(|status| status.enabled).count()
    };
    assert_eq!(enabled(&net), 2);
    assert_eq!(asked(&calls), "filter(1)");
    let (token, _) = net.tokens(window.id()).next().expect("a token");
    net.replace(window, token, 2).expect("replaced");
    assert_eq!(enabled(&net), 0);
    assert_eq!(asked(&calls), "filter(2)");
    let launch = net.fire_with(None, Launch::WAIT).expect("not refused");
    assert!(launch.is_none(), "nothing accepts 2");
    assert_eq!(asked(&calls), "", "the subnet's own reads the answer too");
}

/// So does a change of a subnet that an arc reads whole: a crate put at a port of it, one
/// put inside it, and a firing reserved that is to put one there, which a completion
/// criterion counts.
#[test]
fn a_subnet_that_changed_is_asked_of_again() {
    let calls = Calls::new();
    let record = calls.clone();
    let mut b = NetBuilder::new();
    b.exposed();
    let hatch = b.place::<u32>("Hatch");
    b.port(hatch);
    b.completion_criterion(hatch).at_most(2);
    let hold = b.build().expect("a hold");
    let light = Filter::function("light", move |hold: &Net| {
        let crates = hold.count(hold.place_named("Hatch").expect("Hatch"));
        let there = u32::from(hold.completed() == Some(true)) * 10 + crates as u32;
        record.record("filter", there);
        true
    });
    let mut b = NetBuilder::new();
    let hold = b.subnet_place("Hold", hold);
    let port = b.port_of::<u32>(hold, "Hatch");
    let lorry = place(&mut b, &[1]);
    for name in ["Sail", "Inspect"] {
        let arc = ReadArc::new(hold).filter(light.clone()).named("hold");
        b.transition(name, (arc,), (), |_: &Net| ()).inline();
    }
    let load = b
        .transition(
            "Load",
            (TakeArc::new(lorry).named("crate"),),
            (port.named("hatch"),),
            |crate_: Lent<u32>| (*crate_,),
        )
        .inline()
        .waits_for_launch()
        .id();
    let mut net = built(b, &calls);
    let _work = net.piece_of_work();
    net.transition_statuses();
    assert_eq!(asked(&calls), "filter(10)", "the hold, once for both");
    net.put(port, 7);
    net.transition_statuses();
    assert_eq!(asked(&calls), "filter(11)", "a crate put at its port");
    net.subnet_scope(hold.id(), |hold| {
        hold.put(hatch, 7);
    })
    .expect("nothing holds it");
    net.transition_statuses();
    assert_eq!(asked(&calls), "filter(12)", "a crate put inside it");
    let reserved = net.fire(load).expect("enabled").expect("reserved");
    net.transition_statuses();
    assert_eq!(asked(&calls), "filter(2)", "a crate that is coming");
    net.cancel(reserved.id()).expect("it was reserved");
    net.transition_statuses();
    assert_eq!(asked(&calls), "filter(12)", "and is not");
}
