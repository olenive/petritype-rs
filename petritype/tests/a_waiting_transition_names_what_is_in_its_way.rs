//! A transition that waits for what is in use names a token only where no
//! free token would do, in the refusal of a firing by name and in what its
//! net says it waits for.

use std::sync::{Arc, Mutex};

use crate::support::gate::Gate;

use petritype::{
    BindingFunction, Candidates, Filter, Guard, Lent, Net, NetBuilder, NetError, PlaceRef,
    Priority, QuantityRef, ReadArc, ResetArc, SurveyArc, TakeArc, TransitionBuilder, TransitionId,
    Waiting,
};

type Slip = &'static str;

/// A reader of `token` of `place`, whose firings wait for their launch: it
/// reads until then.
fn reads(b: &mut NetBuilder, name: &str, place: PlaceRef<Slip>, token: Slip) -> TransitionId {
    let one = ReadArc::new(place)
        .filter(Filter::function(
            format!("is_{token}"),
            move |each: &Slip| *each == token,
        ))
        .named("one");
    b.transition(name, (one,), (), |_: &Slip| ())
        .waits_for_launch()
        .id()
}

/// A gauge that reads 5 of `vat` until it is launched.
fn gauge(b: &mut NetBuilder, vat: QuantityRef<i64>) -> TransitionId {
    b.transition("Gauge", (), (), || ())
        .amount_arc(vat.read(5).named("gauge"))
        .waits_for_launch()
        .id()
}

fn vat_of_six(b: &mut NetBuilder) -> QuantityRef<i64> {
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 6);
    vat
}

fn place(b: &mut NetBuilder, name: &str, tokens: &[Slip]) -> PlaceRef<Slip> {
    let place = b.place::<Slip>(name);
    b.seed(place, tokens.iter().copied());
    place
}

/// The net built, each transition of `under_way` fired.
fn built(b: NetBuilder, under_way: &[TransitionId]) -> Net {
    let mut net = b.build().expect("it builds");
    for &transition in under_way {
        net.fire(transition)
            .expect("it can launch")
            .expect("reserved");
    }
    net
}

/// What a fire of `transition` by name is refused for: the transition whose
/// firing is in the way, and whether it reads an amount.
fn refused(net: &mut Net, transition: TransitionId) -> (String, bool) {
    match net.fire(transition) {
        Err(NetError::TokensBeingRead { reader, .. }) => {
            (reader.expect("its reader").1.to_string(), false)
        }
        Err(NetError::AmountBeingRead { read_by, .. }) => (
            read_by.reader.as_ref().expect("its reader").1.to_string(),
            true,
        ),
        other => panic!("another answer: {other:?}"),
    }
}

/// A net of `Vat`, which `Gauge` reads, and `Slips`, whose slip a `Copy`
/// reads; `Pour` takes from both, `declared` on it.
fn pouring(
    slips: &[Slip],
    filter: Option<Filter>,
    declared: impl FnOnce(&mut TransitionBuilder<'_>),
) -> (Net, TransitionId) {
    let mut b = NetBuilder::new();
    let vat = vat_of_six(&mut b);
    let slips = place(&mut b, "Slips", slips);
    let gauge = gauge(&mut b, vat);
    let copy = reads(&mut b, "Copy", slips, "a");
    let mut slip = TakeArc::new(slips);
    if let Some(filter) = filter {
        slip = slip.filter(filter);
    }
    let mut pour = b.transition("Pour", (slip.named("slip"),), (), |_: Lent<Slip>| ());
    pour.amount_arc(vat.take(3).named("syrup"));
    declared(&mut pour);
    let pour = pour.id();
    (built(b, &[gauge, copy]), pour)
}

#[test]
fn an_amount_being_read_is_named_where_a_free_token_would_do() {
    let (mut net, pour) = pouring(&["a", "b"], None, |_| {});
    assert_eq!(refused(&mut net, pour), ("Gauge".to_owned(), true));
    let said = net.fire(pour).unwrap_err().to_string();
    let read = "firing 1 of transition \"Gauge\" reads 5 of the 6 that place \"Vat\"";
    assert!(said.contains(read), "{said}");
}

/// Only the explanation looks further than the oldest binding.
#[test]
fn a_priority_is_still_asked_of_the_oldest_binding_counting_the_tokens_in_use() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let noted = Arc::clone(&asked);
    let (mut net, pour) = pouring(&["a", "b"], None, move |pour| {
        let noting = Priority::function("noting", ("slip",), move |slip: &Slip| {
            noted.lock().unwrap().push(*slip);
            0.0
        });
        pour.priority(noting);
    });
    asked.lock().unwrap().clear();
    assert_eq!(net.priority_of(pour).expect("a number"), Some(0.0));
    assert_eq!(refused(&mut net, pour), ("Gauge".to_owned(), true));
    let asked = asked.lock().unwrap();
    assert!(!asked.is_empty(), "it was asked");
    assert!(asked.iter().all(|slip| *slip == "a"), "{asked:?}");
}

#[test]
fn a_token_in_use_is_still_named_first_where_no_free_one_would_do() {
    let (mut net, pour) = pouring(&["a"], None, |_| {});
    assert_eq!(refused(&mut net, pour), ("Copy".to_owned(), false));
}

/// `Load` takes a slip and a van. `Copy` reads slip a, and `Wash` van v.
fn loading(
    slips: &[Slip],
    vans: &[Slip],
    declare: impl FnOnce(&mut NetBuilder, PlaceRef<Slip>, PlaceRef<Slip>) -> TransitionId,
) -> (Net, TransitionId) {
    let mut b = NetBuilder::new();
    let slips = place(&mut b, "Slips", slips);
    let first = vans[0];
    let vans = place(&mut b, "Vans", vans);
    let copy = reads(&mut b, "Copy", slips, "a");
    let wash = reads(&mut b, "Wash", vans, first);
    let load = declare(&mut b, slips, vans);
    (built(b, &[copy, wash]), load)
}

fn both(
    slips: PlaceRef<Slip>,
    vans: PlaceRef<Slip>,
) -> (
    petritype::NamedArc<TakeArc<Slip>>,
    petritype::NamedArc<TakeArc<Slip>>,
) {
    (
        TakeArc::new(slips).named("slip"),
        TakeArc::new(vans).named("van"),
    )
}

#[test]
fn an_arc_with_a_free_token_is_passed_over_for_the_arc_that_has_none() {
    let (mut net, load) = loading(&["a", "b"], &["v"], |b, slips, vans| {
        b.transition(
            "Load",
            both(slips, vans),
            (),
            |_: Lent<Slip>, _: Lent<Slip>| (),
        )
        .id()
    });
    assert_eq!(refused(&mut net, load), ("Wash".to_owned(), false));
}

#[test]
fn a_free_token_the_guard_refuses_would_not_do() {
    let (mut net, load) = loading(&["a", "b"], &["a"], |b, slips, vans| {
        b.transition(
            "Load",
            both(slips, vans),
            (),
            |_: Lent<Slip>, _: Lent<Slip>| (),
        )
        .guard(Guard::function(
            "same",
            ("slip", "van"),
            |slip: &Slip, van: &Slip| slip == van,
        ))
        .id()
    });
    let said = "slip b goes with no van";
    assert_eq!(
        refused(&mut net, load),
        ("Copy".to_owned(), false),
        "{said}"
    );
}

#[test]
fn naming_what_is_in_the_way_asks_a_filter_of_no_token_twice() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let noted = Arc::clone(&asked);
    let fine = Filter::function("fine", move |slip: &Slip| {
        noted.lock().unwrap().push(*slip);
        true
    });
    let (mut net, pour) = pouring(&["a", "b"], Some(fine), |_| {});
    // Else each reading asks once more, to check what is kept.
    net.check_kept_answers(false);
    asked.lock().unwrap().clear();
    assert_eq!(refused(&mut net, pour), ("Gauge".to_owned(), true));
    assert_eq!(*asked.lock().unwrap(), ["a", "b"]);
}

#[test]
fn a_guard_that_panics_of_a_free_token_leaves_the_token_in_use_named() {
    let (mut net, pour) = pouring(&["a", "b"], None, |pour| {
        pour.guard(Guard::function("picky", ("slip",), |slip: &Slip| {
            assert_ne!(*slip, "b", "the slip is torn");
            true
        }));
    });
    assert_eq!(refused(&mut net, pour), ("Copy".to_owned(), false));
}

#[test]
fn of_a_batch_transition_a_free_token_that_makes_no_batch_would_not_do() {
    for (slips, holder) in [(&["a", "b"][..], "Wash"), (&["a"], "Copy")] {
        let (mut net, load) = loading(slips, &["v"], |b, slips, vans| {
            b.transition(
                "Load",
                (
                    TakeArc::new(slips).list_of(1).named("slip"),
                    SurveyArc::new(slips).named("rest"),
                    TakeArc::new(vans).list_of(1).named("van"),
                ),
                (),
                |_: Vec<Lent<Slip>>, _: Vec<&Slip>, _: Vec<Lent<Slip>>| (),
            )
            .batch()
            .id()
        });
        assert_eq!(refused(&mut net, load), (holder.to_owned(), false));
    }
}

#[test]
fn of_a_batch_transition_of_two_times_one_free_token_would_not_do() {
    let (mut net, load) = loading(&["a", "b", "c"], &["v", "w"], |b, slips, vans| {
        b.transition(
            "Load",
            (
                TakeArc::new(slips).list_of(1).named("slip"),
                TakeArc::new(vans).list_of(1).named("van"),
            ),
            (),
            |_: Vec<Lent<Slip>>, _: Vec<Lent<Slip>>| (),
        )
        .batch_at_least(2)
        .id()
    });
    assert_eq!(refused(&mut net, load), ("Wash".to_owned(), false));
}

/// The oldest box.
fn oldest<'a>(boxes: Candidates<'a, Slip>) -> Option<(Vec<&'a Slip>,)> {
    (!boxes.is_empty()).then(|| (boxes.iter().copied().take(1).collect(),))
}

#[test]
fn with_a_binding_function_the_arc_the_engine_picks_that_has_no_free_token_is_named() {
    let (mut net, load) = loading(&["a", "b"], &["v"], |b, slips, vans| {
        let boxes = place(b, "Boxes", &["x"]);
        let (slip, van) = both(slips, vans);
        b.transition(
            "Load",
            (slip, van, ResetArc::new(boxes).named("boxes")),
            (),
            |_: Lent<Slip>, _: Lent<Slip>, _: Vec<Lent<Slip>>| (),
        )
        .binding_function(BindingFunction::function(
            "oldest",
            ("boxes",),
            ("boxes",),
            oldest,
        ))
        .id()
    });
    assert_eq!(refused(&mut net, load), ("Wash".to_owned(), false));
}

#[test]
fn with_a_binding_function_the_arcs_the_engine_picks_are_searched_alike() {
    let mut b = NetBuilder::new();
    let vat = vat_of_six(&mut b);
    let slips = place(&mut b, "Slips", &["a", "b"]);
    let boxes = place(&mut b, "Boxes", &["x"]);
    let gauge = gauge(&mut b, vat);
    let copy = reads(&mut b, "Copy", slips, "a");
    let pour = b
        .transition(
            "Pour",
            (
                TakeArc::new(slips).named("slip"),
                ResetArc::new(boxes).named("boxes"),
            ),
            (),
            |_: Lent<Slip>, _: Vec<Lent<Slip>>| (),
        )
        .amount_arc(vat.take(3).named("syrup"))
        .binding_function(BindingFunction::function(
            "oldest",
            ("boxes",),
            ("boxes",),
            oldest,
        ))
        .id();
    let mut net = built(b, &[gauge, copy]);
    assert_eq!(refused(&mut net, pour), ("Gauge".to_owned(), true));
}

/// A ship whose firing of `Sail` waits for its launch once it is fired.
fn ship() -> Net {
    let mut b = NetBuilder::new();
    let sea = place(&mut b, "Sea", &["s"]);
    b.transition(
        "Sail",
        (TakeArc::new(sea).named("sea"),),
        (),
        |_: Lent<Slip>| (),
    )
    .waits_for_launch();
    b.build().expect("a ship")
}

#[test]
fn an_amount_being_read_is_named_before_a_token_in_use_that_no_arc_would_take() {
    let mut b = NetBuilder::new();
    let vat = vat_of_six(&mut b);
    let harbour = b.place_nested::<Net>("Harbour");
    let (ada, bea) = (ship(), ship());
    let is_bea = bea.id();
    b.seed(harbour, [ada, bea]);
    let gauge = gauge(&mut b, vat);
    let bea = Filter::function("is_bea", move |ship: &Net| ship.id() == is_bea);
    let fuel = b
        .transition(
            "Fuel",
            (TakeArc::new(harbour).filter(bea).named("ship"),),
            (),
            |_: Lent<Net>| (),
        )
        .amount_arc(vat.take(3).named("syrup"))
        .id();
    let mut net = built(b, &[gauge]);
    let (ada, _) = net.tokens(harbour.id()).next().expect("a ship");
    let sailing = net.nested_scope(harbour.id(), ada, |nets| {
        let sail = nets[0].1.transition_named("Sail").expect("it sails");
        nets[0].1.fire(sail).expect("it can sail").is_some()
    });
    assert!(sailing.expect("a nested place"));
    assert_eq!(refused(&mut net, fuel), ("Gauge".to_owned(), true));
}

#[test]
fn what_a_net_says_it_waits_for_is_searched_alike() {
    for (slips, amount, holder) in [(&["a", "b"][..], true, "Gauge"), (&["a"], false, "Copy")] {
        let gate = Gate::new();
        let mut b = NetBuilder::new();
        let vat = vat_of_six(&mut b);
        let slips = place(&mut b, "Slips", slips);
        b.transition(
            "Pour",
            (TakeArc::new(slips).named("slip"),),
            (),
            |_: Lent<Slip>| (),
        )
        .amount_arc(vat.take(3).named("syrup"));
        let held = gate.clone();
        let gauge = b
            .transition("Gauge", (), (), move || held.pass())
            .amount_arc(vat.read(5).named("gauge"))
            .id();
        let held = gate.clone();
        let a = ReadArc::new(slips)
            .filter(Filter::function("is_a", |slip: &Slip| *slip == "a"))
            .named("one");
        let copy = b
            .transition("Copy", (a,), (), move |_: &Slip| held.pass())
            .id();
        let mut net = b.build().expect("it builds");
        let firings =
            [gauge, copy].map(|each| net.fire(each).expect("it can launch").expect("launched"));
        let Some(Waiting::FreeToken(free)) = net.waiting() else {
            panic!("it waits for something else: {:?}", net.waiting())
        };
        assert_eq!(free.amount.is_some(), amount, "{}", free.words);
        assert_eq!(free.token.is_some(), !amount, "{}", free.words);
        assert_eq!(free.holder.expect("a firing").name, holder);
        gate.open();
        net.wait(&firings).expect("both land");
    }
}
