//! Outputs routed by type.
//!
//! The question these tests answer is "where does this value go?" without the
//! author writing an order down. A transition function returns one value;
//! each payload inside it goes along the one output arc its type fits; the
//! wiring is resolved when the transition is declared and reported by
//! `build`.

use petritype::{
    BuildError, Does, Either, Event, FailureKind, FiringId, Guard, InputToken, Lent, Net,
    NetBuilder, NetError, PlaceId, PlacedToken, Routed, TakeArc,
};

use crate::support;
use support::{UNTIMED, Waiting, timeless};

/// The DESIGN §4.5 web-scrape shape: one page in, one of two answers out.
#[derive(Debug, Clone, PartialEq)]
struct ScrapedData(&'static str);

#[derive(Debug, Clone, PartialEq)]
struct SuccessfulScrape(&'static str);

#[derive(Debug, Clone, PartialEq)]
struct UncertainScrapeResult(&'static str);

#[derive(Routed)]
enum Outcome {
    Ok(SuccessfulScrape),
    Unsure(UncertainScrapeResult),
    /// Nothing came of this page at all.
    Nothing,
}

/// A leaf: the whole struct is the payload, so it is routed by its own
/// type. This is how a bare value is routed, since a std type such as
/// `u32` has no place of its own to claim.
#[derive(Debug, Clone, PartialEq, Routed)]
struct Receipt(u32);

#[derive(Debug, Clone, PartialEq, Routed)]
struct Complaint(u32);

/// One job, and a batch of them: a payload is a leaf, so `Batch(Vec<Job>)` is
/// one token for a `Vec<Job>` place rather than many tokens for a `Job` one.
#[derive(Debug, Clone, PartialEq)]
struct Job(u32);

#[derive(Routed)]
enum Work {
    One(Job),
    Batch(Vec<Job>),
}

/// A payload type that arrives as a type parameter: the derive bounds it the
/// way the trait does, so the impl holds for every payload a place can hold.
#[derive(Routed)]
enum Tagged<T> {
    Value(T),
    Nothing,
}

/// A transition function's failure, erased into [`petritype::FiringFailed`]
/// by the engine.
#[derive(Debug)]
struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("refused")
    }
}

impl std::error::Error for Refused {}

/// Reads a place back as plain values, oldest first.
fn values<T: Clone + Send + Sync + 'static>(net: &Net, place: PlaceId) -> Vec<T> {
    net.tokens(place)
        .map(|(_, value)| {
            value
                .downcast_ref::<T>()
                .expect("the place holds this type")
                .clone()
        })
        .collect()
}

/// Every token of a place, as the input arc `arc` would take them.
fn taken(net: &Net, arc: usize, place: PlaceId) -> Vec<InputToken> {
    net.tokens(place)
        .map(|(id, _)| InputToken {
            arc,
            place,
            id,
            does: Does::Take,
        })
        .collect()
}

/// Every token of a place, as placed there by the arc `arc`.
fn placed(net: &Net, arc: usize, place: PlaceId) -> Vec<PlacedToken> {
    net.tokens(place)
        .map(|(id, _)| PlacedToken { arc, place, id })
        .collect()
}

/// The `Landed` event of the firing just made.
fn landed(net: &mut Net) -> Event {
    net.drain_events()
        .find(|event| matches!(event, Event::Landed { .. }))
        .expect("one firing, one Landed event")
}

#[test]
fn each_variant_lands_in_the_place_of_its_payload_type() {
    let mut b = NetBuilder::new();
    let pages = b.place::<ScrapedData>("Pages");
    let successes = b.place::<SuccessfulScrape>("Successes");
    let uncertain = b.place::<UncertainScrapeResult>("Uncertain");
    b.seed(pages, [ScrapedData("price: 3"), ScrapedData("price: ?")]);
    let interpret = b
        .transition(
            "Interpret",
            (TakeArc::new(pages).named("pages"),),
            (
                successes.named("successes").at_most(1),
                uncertain.named("uncertain").at_most(1),
            ),
            |data: Lent<ScrapedData>| {
                if data.0.contains('?') {
                    Outcome::Unsure(UncertainScrapeResult(data.0))
                } else {
                    Outcome::Ok(SuccessfulScrape(data.0))
                }
            },
        )
        .id();
    let mut net = b.build().expect("one output place per payload type");

    assert_eq!(
        net.step_one().expect("this function cannot fail"),
        Some(interpret)
    );
    assert_eq!(
        values::<SuccessfulScrape>(&net, successes.id()),
        [SuccessfulScrape("price: 3")]
    );
    assert_eq!(net.count(uncertain.id()), 0);

    assert_eq!(
        net.step_one().expect("this function cannot fail"),
        Some(interpret)
    );
    assert_eq!(
        values::<UncertainScrapeResult>(&net, uncertain.id()),
        [UncertainScrapeResult("price: ?")],
        "the second page went the other way, by its type alone"
    );
    assert_eq!(net.count(successes.id()), 1);
}

#[test]
fn the_order_of_the_output_places_does_not_matter() {
    /// The same net twice, with the outputs declared in both orders.
    fn scrape(swapped: bool) -> (Net, PlaceId, PlaceId) {
        let mut b = NetBuilder::new();
        let pages = b.place::<ScrapedData>("Pages");
        let successes = b.place::<SuccessfulScrape>("Successes");
        let uncertain = b.place::<UncertainScrapeResult>("Uncertain");
        b.seed(pages, [ScrapedData("price: 3")]);
        let function = |data: Lent<ScrapedData>| Outcome::Ok(SuccessfulScrape(data.0));
        if swapped {
            b.transition(
                "Interpret",
                (TakeArc::new(pages).named("pages"),),
                (
                    uncertain.named("uncertain").at_most(1),
                    successes.named("successes").at_most(1),
                ),
                function,
            );
        } else {
            b.transition(
                "Interpret",
                (TakeArc::new(pages).named("pages"),),
                (
                    successes.named("successes").at_most(1),
                    uncertain.named("uncertain").at_most(1),
                ),
                function,
            );
        }
        let mut net = b.build().expect("either order resolves");
        net.step_one().expect("this function cannot fail");
        (net, successes.id(), uncertain.id())
    }

    let (declared, successes, uncertain) = scrape(false);
    let (swapped, swapped_successes, swapped_uncertain) = scrape(true);
    assert_eq!(
        values::<SuccessfulScrape>(&declared, successes),
        values::<SuccessfulScrape>(&swapped, swapped_successes),
    );
    assert_eq!(declared.count(uncertain), 0);
    assert_eq!(swapped.count(swapped_uncertain), 0);
}

#[test]
fn a_unit_variant_produces_nothing() {
    let mut b = NetBuilder::new();
    let pages = b.place::<ScrapedData>("Pages");
    let successes = b.place::<SuccessfulScrape>("Successes");
    let uncertain = b.place::<UncertainScrapeResult>("Uncertain");
    b.seed(pages, [ScrapedData("")]);
    let interpret = b
        .transition(
            "Interpret",
            (TakeArc::new(pages).named("pages"),),
            (
                successes.named("successes").at_most(1),
                uncertain.named("uncertain").at_most(1),
            ),
            |_: Lent<ScrapedData>| Outcome::Nothing,
        )
        .id();
    let mut net = b
        .build()
        .expect("a unit variant reaches no place, and needs none");
    net.record_events(true);

    assert_eq!(
        net.step_one().expect("this function cannot fail"),
        Some(interpret)
    );
    assert_eq!(net.count(successes.id()), 0);
    assert_eq!(net.count(uncertain.id()), 0);
    assert_eq!(
        net.counts().landed,
        1,
        "a firing that produced nothing still fired"
    );
    assert!(matches!(
        landed(&mut net),
        Event::Landed { ref produced, .. } if produced.is_empty()
    ));
}

#[test]
fn a_derived_struct_is_routed_whole() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let receipts = b.place::<Receipt>("Receipts");
    b.seed(inbox, [7]);
    b.transition(
        "Receipt",
        (TakeArc::new(inbox).named("inbox"),),
        (receipts.named("receipts"),),
        |n: Lent<u32>| Receipt(*n),
    );
    let mut net = b.build().expect("the struct's own type is its destination");

    net.step_one().expect("this function cannot fail");
    assert_eq!(values::<Receipt>(&net, receipts.id()), [Receipt(7)]);
}

#[test]
fn either_routes_one_of_two_without_an_enum_of_its_own() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let receipts = b.place::<Receipt>("Receipts");
    let complaints = b.place::<Complaint>("Complaints");
    b.seed(inbox, [2, 3]);
    b.transition(
        "Check",
        (TakeArc::new(inbox).named("inbox"),),
        (
            receipts.named("receipts").at_most(1),
            complaints.named("complaints").at_most(1),
        ),
        |n: Lent<u32>| {
            if n.is_multiple_of(2) {
                Either::Left(Receipt(*n))
            } else {
                Either::Right(Complaint(*n))
            }
        },
    );
    let mut net = b.build().expect("both sides have a place");

    net.step_one().expect("this function cannot fail");
    net.step_one().expect("this function cannot fail");
    assert_eq!(values::<Receipt>(&net, receipts.id()), [Receipt(2)]);
    assert_eq!(values::<Complaint>(&net, complaints.id()), [Complaint(3)]);
}

#[test]
fn an_option_routes_zero_or_one_token() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let receipts = b.place::<Receipt>("Receipts");
    b.seed(inbox, [0, 5]);
    b.transition(
        "Maybe",
        (TakeArc::new(inbox).named("inbox"),),
        (receipts.named("receipts").at_most(1),),
        |n: Lent<u32>| (*n > 0).then_some(Receipt(*n)),
    );
    let mut net = b
        .build()
        .expect("an empty Option still declares its payload");

    net.step_one().expect("this function cannot fail");
    assert_eq!(net.count(receipts.id()), 0, "None emitted nothing");
    net.step_one().expect("this function cannot fail");
    assert_eq!(values::<Receipt>(&net, receipts.id()), [Receipt(5)]);
}

#[test]
fn a_vec_of_routed_values_is_a_batch() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let receipts = b.place::<Receipt>("Receipts");
    let complaints = b.place::<Complaint>("Complaints");
    b.seed(inbox, [3]);
    b.transition(
        "Spread",
        (TakeArc::new(inbox).named("inbox"),),
        (
            receipts.named("receipts").at_most_any(),
            complaints.named("complaints").at_most(1),
        ),
        |n: Lent<u32>| {
            (0..*n)
                .map(|i| {
                    if i == 0 {
                        Either::Right(Complaint(i))
                    } else {
                        Either::Left(Receipt(i))
                    }
                })
                .collect::<Vec<_>>()
        },
    );
    let mut net = b.build().expect("every element routes by its own type");

    net.step_one().expect("this function cannot fail");
    assert_eq!(
        values::<Receipt>(&net, receipts.id()),
        [Receipt(1), Receipt(2)],
        "in the order the vector held them"
    );
    assert_eq!(values::<Complaint>(&net, complaints.id()), [Complaint(0)]);
}

#[test]
fn a_payload_is_a_leaf_even_when_it_is_a_vec() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let one = b.place::<Job>("One");
    let batches = b.place::<Vec<Job>>("Batches");
    b.seed(inbox, [2, 1]);
    b.transition(
        "Split",
        (TakeArc::new(inbox).named("inbox"),),
        (
            one.named("one").at_most(1),
            batches.named("batches").at_most(1),
        ),
        |n: Lent<u32>| {
            if *n == 1 {
                Work::One(Job(*n))
            } else {
                Work::Batch((0..*n).map(Job).collect())
            }
        },
    );
    let mut net = b.build().expect("a Vec payload wants a Vec place");

    net.step_one().expect("this function cannot fail");
    assert_eq!(net.count(one.id()), 0);
    assert_eq!(
        values::<Vec<Job>>(&net, batches.id()),
        [vec![Job(0), Job(1)]],
        "one token holding the whole batch, not two tokens"
    );

    // The other variant of the same enum carries a bare `Job`, which is a
    // different type and so goes along a different arc.
    net.step_one().expect("this function cannot fail");
    assert_eq!(values::<Job>(&net, one.id()), [Job(1)]);
    assert_eq!(net.count(batches.id()), 1);
}

#[test]
fn a_generic_routed_enum_routes_its_payload() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let receipts = b.place::<Receipt>("Receipts");
    b.seed(inbox, [1, 2]);
    b.transition(
        "Tag",
        (TakeArc::new(inbox).named("inbox"),),
        (receipts.named("receipts").at_most(1),),
        |n: Lent<u32>| {
            if *n == 1 {
                Tagged::Value(Receipt(*n))
            } else {
                Tagged::Nothing
            }
        },
    );
    let mut net = b.build().expect("the payload type is the parameter");

    net.step_one().expect("this function cannot fail");
    net.step_one().expect("this function cannot fail");
    assert_eq!(values::<Receipt>(&net, receipts.id()), [Receipt(1)]);
}

#[test]
fn a_routed_transition_function_may_return_a_result() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let receipts = b.place::<Receipt>("Receipts");
    b.seed(inbox, [1]);
    b.transition(
        "Try",
        (TakeArc::new(inbox).named("inbox"),),
        (receipts.named("receipts"),),
        |n: Lent<u32>| -> Result<Receipt, Refused> { Ok(Receipt(*n)) },
    );
    let mut net = b
        .build()
        .expect("failure wraps the routed form, it does not replace it");

    net.step_one().expect("this function returned Ok");
    assert_eq!(values::<Receipt>(&net, receipts.id()), [Receipt(1)]);
}

#[test]
fn an_err_from_a_routed_transition_function_is_a_failure_and_loses_its_inputs() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let receipts = b.place::<Receipt>("Receipts");
    b.seed(inbox, [1]);
    let fussy = b
        .transition(
            "Fussy",
            (TakeArc::new(inbox).named("inbox"),),
            (receipts.named("receipts"),),
            |_: Lent<u32>| -> Result<Receipt, Refused> { Err(Refused) },
        )
        .id();
    let mut net = b.build().expect("an Err says nothing about routing");
    net.record_events(true);

    let tokens = taken(&net, 0, inbox.id());
    let put_back = placed(&net, 0, inbox.id());
    match net.fire_and_wait(fussy) {
        Err(NetError::FiringFailed(failure)) => {
            assert_eq!(failure.transition, fussy);
            assert_eq!(failure.error.to_string(), "refused");
        }
        other => panic!("expected a firing failure, got {other:?}"),
    }
    assert_eq!(net.count(receipts.id()), 0, "nothing was landed");
    assert_eq!(net.counts().landed, 0);
    let firing = FiringId::new(1);
    assert_eq!(
        timeless(net.drain_events()),
        [
            Event::Launched {
                firing,
                transition: fussy,
                launched_at: UNTIMED,
                tokens: Some(tokens),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
                amounts: vec![],
            },
            Event::Failed {
                firing,
                transition: fussy,
                kind: FailureKind::TransitionFunction,
                error: String::from("refused"),
                put_back,
                abandoned: false,
                amounts: vec![],
            },
        ]
    );
}

/// `Spread` has the output arcs `complaints` and `receipts`, declared in
/// that order, and returns a receipt, a complaint and a second receipt, in
/// that order. They land arc by arc as declared, the complaint first, then
/// the receipts in the order given; their ids are minted in that order, and
/// the `Landed` lists them so, each with the arc its type chose and the
/// arc's place.
#[test]
fn landed_names_the_place_each_routed_token_landed_in() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let receipts = b.place::<Receipt>("Receipts");
    let complaints = b.place::<Complaint>("Complaints");
    b.seed(inbox, [1]);
    let spread = b
        .transition(
            "Spread",
            (TakeArc::new(inbox).named("inbox"),),
            (
                complaints.named("complaints"),
                receipts.named("receipts").count(2),
            ),
            |n: Lent<u32>| {
                vec![
                    Either::Left(Receipt(*n)),
                    Either::Right(Complaint(*n)),
                    Either::Left(Receipt(*n + 1)),
                ]
            },
        )
        .id();
    let mut net = b.build().expect("both payload types have a place");
    net.record_events(true);

    let tokens = taken(&net, 0, inbox.id());
    assert_eq!(
        net.step_one().expect("this function cannot fail"),
        Some(spread)
    );

    assert_eq!(
        values::<Receipt>(&net, receipts.id()),
        [Receipt(1), Receipt(2)]
    );
    assert_eq!(values::<Complaint>(&net, complaints.id()), [Complaint(1)]);
    let receipt_tokens = placed(&net, 1, receipts.id());
    let complaint_tokens = placed(&net, 0, complaints.id());
    let minted = [
        complaint_tokens[0].id,
        receipt_tokens[0].id,
        receipt_tokens[1].id,
    ];
    assert!(minted.is_sorted(), "minted arc by arc: {minted:?}");
    let firing = FiringId::new(1);
    assert_eq!(
        timeless(net.drain_events()),
        [
            Event::Launched {
                firing,
                transition: spread,
                launched_at: UNTIMED,
                tokens: Some(tokens),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
                amounts: vec![],
            },
            Event::Landed {
                firing,
                transition: spread,
                produced: vec![complaint_tokens[0], receipt_tokens[0], receipt_tokens[1]],
                note: None,
                amounts: vec![],
            },
        ]
    );
}

#[test]
fn a_payload_type_with_no_output_place_is_named_by_build() {
    let mut b = NetBuilder::new();
    let pages = b.place::<ScrapedData>("Pages");
    let successes = b.place::<SuccessfulScrape>("Successes");
    // No place for the uncertain half: declaring the transition still
    // succeeds, because `transition` never fails.
    b.transition(
        "Interpret",
        (TakeArc::new(pages).named("pages"),),
        (successes.named("successes"),),
        |data: Lent<ScrapedData>| Outcome::Ok(SuccessfulScrape(data.0)),
    );

    let error = b.build().unwrap_err();
    assert!(matches!(
        error,
        BuildError::UnroutableOutput { ref transition, type_name, .. }
            if transition == "Interpret" && type_name.ends_with("UncertainScrapeResult")
    ));
}

#[test]
fn two_output_places_of_one_type_are_named_by_build() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let here = b.place::<Receipt>("Here");
    let there = b.place::<Receipt>("There");
    b.transition(
        "Receipt",
        (TakeArc::new(inbox).named("inbox"),),
        (here.named("here"), there.named("there")),
        |n: Lent<u32>| Receipt(*n),
    );

    let error = b.build().unwrap_err();
    assert!(matches!(
        error,
        BuildError::AmbiguousOutput { ref transition, type_name, ref arcs, .. }
            if transition == "Receipt" && type_name.ends_with("Receipt") && arcs == &["here", "there"]
    ));
}

#[test]
fn an_output_arc_nothing_can_reach_is_named_by_build() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let receipts = b.place::<Receipt>("Receipts");
    let complaints = b.place::<Complaint>("Complaints");
    // The transition function can only ever produce a `Receipt`, so the arc
    // drawn to "Complaints" is a lie about this net.
    b.transition(
        "Receipt",
        (TakeArc::new(inbox).named("inbox"),),
        (receipts.named("receipts"), complaints.named("filed")),
        |n: Lent<u32>| Receipt(*n),
    );

    let error = b.build().unwrap_err();
    assert_eq!(
        error.to_string(),
        "transition \"Receipt\" can route nothing along its output arc \"filed\" into place \
         \"Complaints\""
    );
    assert!(matches!(
        error,
        BuildError::UnreachableOutput { ref transition, ref arc, ref place, .. }
            if transition == "Receipt" && arc == "filed" && place == "Complaints"
    ));
}

#[test]
fn a_positional_transition_function_may_still_have_two_outputs_of_one_type() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let heavy = b.place::<u32>("Heavy");
    let light = b.place::<u32>("Light");
    b.seed(inbox, [11]);
    // Order is the only thing that tells these two apart, and that is what
    // the positional form is for: no routing question is asked of it.
    b.transition(
        "Sort",
        (TakeArc::new(inbox).named("inbox"),),
        (
            heavy.named("heavy").passing_on("inbox").at_least(0),
            light.named("light").passing_on("inbox").at_least(0),
        ),
        |n: Lent<u32>| {
            if *n > 10 {
                (Some(n.pass_on()), None)
            } else {
                (None, Some(n.pass_on()))
            }
        },
    );
    let mut net = b
        .build()
        .expect("a positional function routes nothing by type");

    net.step_one().expect("this function cannot fail");
    assert_eq!(values::<u32>(&net, heavy.id()), [11]);
    assert_eq!(net.count(light.id()), 0);
}

#[test]
fn a_routing_problem_is_reported_by_build_not_by_transition() {
    let mut b = NetBuilder::new();
    let pages = b.place::<ScrapedData>("Pages");
    let successes = b.place::<SuccessfulScrape>("Successes");
    // The handle still works: the problem is stashed, not raised.
    b.transition(
        "Interpret",
        (TakeArc::new(pages).named("pages"),),
        (successes.named("successes"),),
        |data: Lent<ScrapedData>| Outcome::Ok(SuccessfulScrape(data.0)),
    )
    .guard(Guard::function("always", ("pages",), |_: &ScrapedData| {
        true
    }))
    .priority(1.0);
    // A second, well-wired transition is unaffected by the first one's
    // problem, and the error names the transition that has it.
    b.transition(
        "Copy",
        (TakeArc::new(successes).named("successes"),),
        (),
        |_: Lent<SuccessfulScrape>| {},
    );

    assert!(matches!(
        b.build().unwrap_err(),
        BuildError::UnroutableOutput { ref transition, .. } if transition == "Interpret"
    ));
}

#[test]
fn a_transition_with_no_outputs_and_a_routed_function_that_emits_nothing_builds() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.seed(inbox, [1]);
    // Every variant is a unit variant, so there is nothing to route and
    // nothing to declare.
    #[derive(Routed)]
    enum Silence {
        Quiet,
    }

    b.transition(
        "Nothing",
        (TakeArc::new(inbox).named("inbox"),),
        (),
        |_: Lent<u32>| Silence::Quiet,
    );
    let mut net = b.build().expect("no payload types, no output places");

    net.step_one().expect("this function cannot fail");
    assert_eq!(net.counts().landed, 1);
}
