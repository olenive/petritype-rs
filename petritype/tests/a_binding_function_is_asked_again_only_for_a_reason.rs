//! A net keeps a binding function's answer with its transition's, and asks
//! the function again only where what it reads changes
//! (`rules/nets-and-tokens.md` 13, 14): a token arriving in or leaving a
//! place whose level it is handed, an output arc's place without a
//! capacity among them; a parameter it names; and a firing that took from
//! a place without a capacity whose level it reads, landing, through a
//! port too, either way. A change it does not read asks it nothing. A
//! timed transition's delay runs while its answer gives a binding.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use petritype::control::Value;
use petritype::{
    BindingFunction, Candidates, Clock, Lent, Level, Net, NetBuilder, ResetArc, TakeArc, Timing,
    TransitionId,
};

/// What a function was handed, call by call.
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<i64>>>);

impl Asked {
    fn record(&self, handed: i64) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(handed);
    }

    fn calls(&self) -> Vec<i64> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

fn enabled(net: &Net, transition: TransitionId) -> bool {
    net.transition_status(transition)
        .expect("a transition of the net")
        .enabled
}

/// A closure as a binding function of one arc it decides alone.
fn deciding<F>(f: F) -> F
where
    F: for<'a> Fn(Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)>,
{
    f
}

/// Takes no token, and says so only while nothing is out of its place: it
/// records the `out` of the level it is handed.
fn while_none_out(asked: &Asked) -> BindingFunction {
    let record = asked.clone();
    BindingFunction::function(
        "while_none_out",
        ("xs",),
        ("xs",),
        deciding(move |xs: Candidates<'_, u32>| {
            record.record(xs.level().out);
            (xs.level().out == 0).then(|| (Vec::new(),))
        }),
    )
}

/// The count of a list of tokens, as a token.
fn count(xs: &[Lent<u32>]) -> (u32,) {
    (u32::try_from(xs.len()).unwrap_or(0),)
}

#[test]
fn a_token_arriving_in_an_output_place_without_a_capacity_asks_it_again() {
    fn shape<F>(f: F) -> F
    where
        F: for<'a> Fn(Candidates<'a, u32>, &'a Level<i64>) -> Option<(Vec<&'a u32>,)>,
    {
        f
    }
    let asked = Asked::default();
    let record = asked.clone();
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let out = b.place::<u32>("Out");
    let other = b.place::<u32>("Other");
    b.exposed();
    b.seed(stock, [1, 2, 3]);
    let take = b
        .transition(
            "Take",
            (ResetArc::new(stock).named("xs"),),
            (out.named("count"),),
            |xs: Vec<Lent<u32>>| count(&xs),
        )
        .inline()
        .binding_function(BindingFunction::function(
            "until_two",
            ("xs", "count"),
            ("xs",),
            shape(move |xs, counted| {
                record.record(counted.amount);
                (counted.amount < 2).then(|| (xs.iter().copied().take(1).collect(),))
            }),
        ))
        .id();
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    assert!(enabled(&net, take));
    assert_eq!(asked.calls(), [0]);
    net.put(other, 9);
    assert!(enabled(&net, take));
    assert_eq!(
        asked.calls(),
        [0],
        "a place it does not read asks it nothing"
    );
    net.extend(out, [7, 8]);
    assert!(!enabled(&net, take));
    assert_eq!(asked.calls(), [0, 2]);
    assert!(!enabled(&net, take));
    assert_eq!(asked.calls(), [0, 2], "kept until what it reads changes");
}

#[test]
fn a_parameter_it_names_set_asks_it_again() {
    fn shape<F>(f: F) -> F
    where
        F: for<'a> Fn(Candidates<'a, u32>, &'a usize) -> Option<(Vec<&'a u32>,)>,
    {
        f
    }
    let asked = Asked::default();
    let record = asked.clone();
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let out = b.place::<u32>("Out");
    b.param("most", 1_usize);
    b.param("other", 0_usize);
    b.seed(stock, [1, 2, 3]);
    let take = b
        .transition(
            "Take",
            (ResetArc::new(stock).named("xs"),),
            (out.named("count"),),
            |xs: Vec<Lent<u32>>| count(&xs),
        )
        .inline()
        .binding_function(BindingFunction::function(
            "up_to",
            ("xs", "most"),
            ("xs",),
            shape(move |xs, most| {
                record.record(i64::try_from(*most).unwrap_or(-1));
                Some((xs.iter().copied().take(*most).collect(),))
            }),
        ))
        .id();
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    enabled(&net, take);
    net.set_param("other", 5_usize).expect("set");
    enabled(&net, take);
    assert_eq!(
        asked.calls(),
        [1],
        "a parameter it does not name asks it nothing"
    );
    net.set_param("most", 2_usize).expect("set");
    enabled(&net, take);
    assert_eq!(asked.calls(), [1, 2]);
    net.fire(None).expect("fired");
    let (token, _) = net.tokens(out.id()).next().expect("a count");
    assert_eq!(net.token::<u32>(out.id(), token), Some(&2));
}

/// `Hold`, which waits for its launch, takes one token of `Stock` into
/// `Held`; `Take` takes all of `Stock` while nothing is out of it.
#[test]
fn a_firing_that_took_from_a_place_it_reads_landing_asks_it_again() {
    let asked = Asked::default();
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let out = b.place::<u32>("Out");
    let held = b.place::<u32>("Held");
    b.seed(stock, [1, 2, 3]);
    let hold = b
        .transition(
            "Hold",
            (TakeArc::new(stock).named("x"),),
            (held.named("x"),),
            |x: Lent<u32>| (*x,),
        )
        .inline()
        .waits_for_launch()
        .id();
    let take = b
        .transition(
            "Take",
            (ResetArc::new(stock).named("xs"),),
            (out.named("count"),),
            |xs: Vec<Lent<u32>>| count(&xs),
        )
        .inline()
        .binding_function(while_none_out(&asked))
        .id();
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    let reserved = net.fire(hold).expect("reserved").expect("named");
    assert!(!enabled(&net, take));
    assert_eq!(
        asked.calls(),
        [1],
        "a named fire asks no other transition here"
    );
    net.launch(reserved.id(), Value::None).expect("launched");
    assert_eq!(net.count(held.id()), 1, "landed");
    assert!(enabled(&net, take));
    assert_eq!(asked.calls(), [1, 0], "its token is out no longer");
}

#[test]
fn a_firing_of_the_net_around_that_took_from_a_port_landing_asks_it_again() {
    let asked = Asked::default();
    let inner = {
        let mut b = NetBuilder::new();
        let bay = b.place::<u32>("Bay");
        let out = b.place::<u32>("Out");
        b.port(bay);
        b.seed(bay, [1, 2]);
        b.transition(
            "Take",
            (ResetArc::new(bay).named("xs"),),
            (out.named("count"),),
            |xs: Vec<Lent<u32>>| count(&xs),
        )
        .inline()
        .binding_function(while_none_out(&asked));
        let mut inner = b.build().expect("the garage builds");
        // The check calls the function too.
        inner.check_kept_answers(false);
        inner
    };
    let mut b = NetBuilder::new();
    let garage = b.subnet_place("Garage", inner);
    let bay = b.port_of::<u32>(garage, "Bay");
    let held = b.place::<u32>("Held");
    let hold = b
        .transition(
            "Hold",
            (TakeArc::new(bay).named("x"),),
            (held.named("x"),),
            |x: Lent<u32>| (*x,),
        )
        .inline()
        .waits_for_launch()
        .id();
    let mut outer = b.build().expect("the net builds");
    outer.check_kept_answers(false);
    let take_enabled = |outer: &Net| {
        let inner = outer.subnet(garage.id()).expect("the garage");
        inner
            .transition_status(inner.transition_named("Take").expect("Take"))
            .expect("Take")
            .enabled
    };
    assert!(take_enabled(&outer));
    assert_eq!(asked.calls(), [0]);
    let reserved = outer.fire(hold).expect("reserved").expect("named");
    assert!(!take_enabled(&outer));
    assert_eq!(asked.calls(), [0, 1]);
    outer.launch(reserved.id(), Value::None).expect("launched");
    assert_eq!(outer.count(held.id()), 1, "landed");
    assert!(take_enabled(&outer));
    assert_eq!(asked.calls(), [0, 1, 0]);
}

#[test]
fn a_firing_inside_that_took_from_a_port_the_net_around_reads_landing_asks_it_again() {
    let asked = Asked::default();
    let inner = {
        let mut b = NetBuilder::new();
        let bay = b.place::<u32>("Bay");
        let held = b.place::<u32>("Held");
        b.port(bay);
        b.seed(bay, [1, 2]);
        b.transition(
            "Hold",
            (TakeArc::new(bay).named("x"),),
            (held.named("x"),),
            |x: Lent<u32>| (*x,),
        )
        .inline()
        .waits_for_launch();
        b.build().expect("the garage builds")
    };
    let mut b = NetBuilder::new();
    let garage = b.subnet_place("Garage", inner);
    let bay = b.port_of::<u32>(garage, "Bay");
    let out = b.place::<u32>("Out");
    let take = b
        .transition(
            "Take",
            (ResetArc::new(bay).named("xs"),),
            (out.named("count"),),
            |xs: Vec<Lent<u32>>| count(&xs),
        )
        .inline()
        .binding_function(while_none_out(&asked))
        .id();
    let mut outer = b.build().expect("the net builds");
    outer.check_kept_answers(false);
    assert!(enabled(&outer, take));
    assert_eq!(asked.calls(), [0]);
    let reserved = outer
        .subnet_scope(garage.id(), |inner| {
            let hold = inner.transition_named("Hold").expect("Hold");
            inner.fire(hold).expect("reserved").expect("named").id()
        })
        .expect("the garage is lent");
    assert!(!enabled(&outer, take));
    assert_eq!(asked.calls(), [0, 1]);
    outer
        .subnet_scope(garage.id(), |inner| {
            inner.launch(reserved, Value::None).expect("launched");
        })
        .expect("the garage is lent");
    assert!(enabled(&outer, take));
    assert_eq!(asked.calls(), [0, 1, 0]);
}

#[test]
fn a_landing_that_changes_no_level_it_reads_asks_it_nothing() {
    let asked = Asked::default();
    let record = asked.clone();
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let elsewhere = b.place::<u32>("Elsewhere");
    let out = b.place::<u32>("Out");
    let held = b.place::<u32>("Held");
    b.seed(stock, [1, 2]);
    b.seed(elsewhere, [5]);
    let hold = b
        .transition(
            "Hold",
            (TakeArc::new(elsewhere).named("x"),),
            (held.named("x"),),
            |x: Lent<u32>| (*x,),
        )
        .inline()
        .waits_for_launch()
        .id();
    let take = b
        .transition(
            "Take",
            (ResetArc::new(stock).named("xs"),),
            (out.named("count"),),
            |xs: Vec<Lent<u32>>| count(&xs),
        )
        .inline()
        .binding_function(BindingFunction::function(
            "every",
            ("xs",),
            ("xs",),
            deciding(move |xs: Candidates<'_, u32>| {
                record.record(xs.len() as i64);
                Some((Vec::new(),))
            }),
        ))
        .id();
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    let reserved = net.fire(hold).expect("reserved").expect("named");
    enabled(&net, take);
    net.launch(reserved.id(), Value::None).expect("launched");
    enabled(&net, take);
    assert_eq!(asked.calls(), [2]);
}

#[test]
fn a_timed_transition_s_delay_runs_while_its_answer_gives_a_binding() {
    fn shape<F>(f: F) -> F
    where
        F: for<'a> Fn(Candidates<'a, u32>, &'a bool) -> Option<(Vec<&'a u32>,)>,
    {
        f
    }
    let nine = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine));
    let stock = b.place::<u32>("Stock");
    let out = b.place::<u32>("Out");
    b.param("open", false);
    b.seed(stock, [1]);
    let take = b
        .transition(
            "Take",
            (ResetArc::new(stock).named("xs"),),
            (out.named("count"),),
            |xs: Vec<Lent<u32>>| count(&xs),
        )
        .inline()
        .timing(Timing::after(Duration::from_secs(10)))
        .binding_function(BindingFunction::function(
            "when_open",
            ("xs", "open"),
            ("xs",),
            shape(|xs, open| open.then(|| (xs.to_vec(),))),
        ))
        .id();
    let mut net = b.build().expect("the net builds");
    let told = net.transition_status(take).expect("Take");
    assert_eq!(
        (told.enabled, told.enabled_since, told.due),
        (false, None, None)
    );
    net.advance_by(Duration::from_secs(5)).expect("advanced");
    net.set_param("open", true).expect("set");
    let told = net.transition_status(take).expect("Take");
    let later = nine + Duration::from_secs(5);
    assert_eq!(
        (told.enabled, told.enabled_since, told.due),
        (true, Some(later), Some(later + Duration::from_secs(10)))
    );
}

/// With the net checking what it keeps against answers worked out afresh,
/// a landing that lets go of a token out of a place whose level a binding
/// function reads, here and through a port either way, leaves no answer
/// that no longer holds: the check would panic.
#[test]
fn the_check_of_what_a_net_keeps_finds_every_level_it_reads_marked() {
    let asked = Asked::default();
    // Here.
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let out = b.place::<u32>("Out");
    let held = b.place::<u32>("Held");
    b.seed(stock, [1, 2, 3]);
    let hold = b
        .transition(
            "Hold",
            (TakeArc::new(stock).named("x"),),
            (held.named("x"),),
            |x: Lent<u32>| (*x,),
        )
        .inline()
        .waits_for_launch()
        .id();
    let take = b
        .transition(
            "Take",
            (ResetArc::new(stock).named("xs"),),
            (out.named("count"),),
            |xs: Vec<Lent<u32>>| count(&xs),
        )
        .inline()
        .binding_function(while_none_out(&asked))
        .id();
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(true);
    assert!(enabled(&net, take));
    let reserved = net.fire(hold).expect("reserved").expect("named");
    assert!(!enabled(&net, take));
    net.launch(reserved.id(), Value::None).expect("launched");
    assert!(enabled(&net, take));
    // Through a port, from the net around.
    let inner = {
        let mut b = NetBuilder::new();
        let bay = b.place::<u32>("Bay");
        let out = b.place::<u32>("Out");
        b.port(bay);
        b.seed(bay, [1, 2]);
        b.transition(
            "Take",
            (ResetArc::new(bay).named("xs"),),
            (out.named("count"),),
            |xs: Vec<Lent<u32>>| count(&xs),
        )
        .inline()
        .binding_function(while_none_out(&asked));
        b.build().expect("the garage builds")
    };
    let mut b = NetBuilder::new();
    let garage = b.subnet_place("Garage", inner);
    let bay = b.port_of::<u32>(garage, "Bay");
    let held = b.place::<u32>("Held");
    let hold = b
        .transition(
            "Hold",
            (TakeArc::new(bay).named("x"),),
            (held.named("x"),),
            |x: Lent<u32>| (*x,),
        )
        .inline()
        .waits_for_launch()
        .id();
    let mut outer = b.build().expect("the net builds");
    outer.check_kept_answers(true);
    outer
        .subnet_scope(garage.id(), |inner| inner.check_kept_answers(true))
        .expect("lent");
    let inner_enabled = |outer: &Net| {
        let inner = outer.subnet(garage.id()).expect("the garage");
        enabled(inner, inner.transition_named("Take").expect("Take"))
    };
    assert!(inner_enabled(&outer));
    let reserved = outer.fire(hold).expect("reserved").expect("named");
    assert!(!inner_enabled(&outer));
    outer.launch(reserved.id(), Value::None).expect("launched");
    assert!(inner_enabled(&outer));
    let _ = outer.transition_statuses();
}
