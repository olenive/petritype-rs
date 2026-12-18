//! Integration tests for wiring by name (DESIGN §4.4, §4.5).
//!
//! A struct with one field per input derives `Inputs`, and the struct of
//! arcs it generates is one input position: the body takes the struct, and
//! the net sees the fields' arcs, in field order, as if they had been
//! written in the tuple one by one. A struct a body returns derives
//! `Outputs`, and the struct of outputs it generates is the whole of the
//! transition's outputs: each field's tokens go to the place wired to its
//! name. What is tested here is that promise (the order, the kinds, the
//! loans, a failure's tokens put back, a token passed on, the build
//! checks, the read API, the return forms)
//! and the by-name part of it: the fields are matched by name, whatever
//! order a literal writes them in. The acceptance test is a till, written
//! by name: fourteen inputs and thirteen outputs, past the tuples' cap.

use std::collections::BTreeMap;

use petritype::{
    ArcInfo, ArcKind, BuildError, Count, Does, Event, FailureKind, Filter, FiringId, InputToken,
    Inputs, Lent, Net, NetBuilder, NetError, OutputArc, OutputDistribution, Outputs, Param,
    PlaceId, PlaceRef, PlacedToken, ReadArc, ResetArc, Routed, SurveyArc, TakeArc, TokenId,
    TransitionBody, TransitionId,
};

mod support;
use support::{UNTIMED, Waiting, timeless};

/// A read arc of one token.
const READ: ArcKind = ArcKind {
    does: Does::Read,
    count: Count::One,
};
/// A reset arc that waits for a token.
const RESET_AT_LEAST_1: ArcKind = ArcKind {
    does: Does::Take,
    count: Count::All { at_least: 1 },
};
/// A survey arc.
const SURVEY: ArcKind = ArcKind {
    does: Does::Read,
    count: Count::All { at_least: 0 },
};
/// A take arc of one token.
const TAKE: ArcKind = ArcKind {
    does: Does::Take,
    count: Count::One,
};

/// A transfer between two accounts of one type: the two fields a tuple
/// could swap without the compiler noticing.
#[derive(Inputs)]
struct Transfer<'a> {
    from: Lent<'a, u32>,
    to: Lent<'a, u32>,
    note: Lent<'a, String>,
}

/// A transfer whose destination is only read.
#[derive(Inputs)]
#[expect(
    dead_code,
    reason = "its bodies here check how its arcs are declared, and read nothing"
)]
struct Quote<'a> {
    from: Lent<'a, u32>,
    to: &'a u32,
    note: Lent<'a, String>,
}

/// Every shape a field can have but a list of references: loans, one or a
/// list, from the arcs that take, a reference from a read, and a
/// parameter's value.
#[derive(Inputs)]
struct Shapes<'a> {
    one: Lent<'a, u32>,
    every: Vec<Lent<'a, u32>>,
    note: &'a String,
    chosen: Lent<'a, (String, u32)>,
    rate: Rate,
}

/// The shapes from the arcs that read, a reference or a list of them,
/// beside a parameter's value: nothing taken.
#[derive(Inputs)]
struct Looks<'a> {
    one: &'a u32,
    every: Vec<&'a u32>,
    note: &'a String,
    chosen: &'a (String, u32),
    rate: Rate,
}

/// What a seller takes: one value and the chosen pair, beside what it
/// reads.
#[derive(Inputs)]
struct Basket<'a> {
    one: Lent<'a, u32>,
    every: Vec<&'a u32>,
    note: &'a String,
    chosen: Lent<'a, (String, u32)>,
    rate: Rate,
}

#[derive(Debug, Clone, PartialEq)]
struct Rate(u32);

/// A vote passed on, and a total and a leader that go back changed.
#[derive(Inputs)]
struct Tally<'a> {
    vote: Lent<'a, String>,
    total: Lent<'a, u32>,
    leader: Lent<'a, (String, u32)>,
}

/// A wiring renamed by the attribute.
#[derive(Inputs)]
#[wiring(arcs = "Wiring")]
struct Renamed<'a> {
    value: Lent<'a, u32>,
}

/// The values in a place, in queue order.
fn values<T: Clone + 'static>(net: &Net, place: PlaceRef<T>) -> Vec<T> {
    net.tokens(place.id())
        .filter_map(|(token, _)| net.token::<T>(place.id(), token).cloned())
        .collect()
}

fn s(text: &str) -> String {
    text.to_owned()
}

fn take(arc: usize, place: PlaceId, id: TokenId) -> InputToken {
    InputToken {
        arc,
        place,
        id,
        does: Does::Take,
    }
}

fn read(arc: usize, place: PlaceId, id: TokenId) -> InputToken {
    InputToken {
        arc,
        place,
        id,
        does: Does::Read,
    }
}

fn placed(arc: usize, place: PlaceId, id: TokenId) -> PlacedToken {
    PlacedToken { arc, place, id }
}

/// The info of one transition.
fn inputs_of(net: &Net, transition: TransitionId) -> Vec<(petritype::PlaceId, ArcKind)> {
    net.transitions()
        .find(|(id, _)| *id == transition)
        .expect("the transition exists")
        .1
        .inputs
        .to_vec()
}

// ----- by name --------------------------------------------------------------

/// A literal may name the fields in any order: each arc goes to the field
/// it names, and the net lists the arcs in the order the fields are
/// declared, which is the order of the arcs whatever the literal says.
#[test]
fn fields_are_wired_by_name_and_listed_in_declaration_order() {
    let mut b = NetBuilder::new();
    let checking = b.place::<u32>("Checking");
    let savings = b.place::<u32>("Savings");
    let notes = b.place::<String>("Notes");
    let log = b.place::<String>("Log");
    b.seed(checking, [100]);
    b.seed(savings, [5]);
    b.seed(notes, [s("rent")]);
    let transfer = b
        .transition(
            "Transfer",
            (TransferArcs {
                note: TakeArc::new(notes),
                to: TakeArc::new(savings),
                from: TakeArc::new(checking),
            },),
            (log.named("log"),),
            |t: Transfer<'_>| (format!("{} from {} to {}", t.note, t.from, t.to),),
        )
        .id();
    let mut net = b.build().unwrap();

    assert_eq!(
        inputs_of(&net, transfer),
        [
            (checking.id(), TAKE),
            (savings.id(), TAKE),
            (notes.id(), TAKE),
        ],
        "declaration order, not the literal's"
    );
    net.step_one().unwrap();
    assert_eq!(values(&net, log), ["rent from 100 to 5"]);
}

/// Each field takes any kind that hands over its shape, a parameter
/// included, and the body is handed what each kind hands over: a loan from
/// an arc that takes, a reference from a read, a value from a parameter.
#[test]
fn every_kind_fills_a_field_of_its_shape() {
    let mut b = NetBuilder::new();
    let ones = b.place::<u32>("Ones");
    let many = b.place::<u32>("Many");
    let notes = b.place::<String>("Notes");
    let pairs = b.place::<(String, u32)>("Pairs");
    let out = b.place::<String>("Out");
    b.key(pairs, "name", |(name, _): &(String, u32)| name.clone());
    b.param("rate", Rate(3));
    b.seed(ones, [7]);
    b.seed(many, [1, 2]);
    b.seed(notes, [s("promo")]);
    b.seed(pairs, [(s("a"), 1), (s("b"), 2)]);
    let describe = |x: Shapes<'_>| {
        (format!(
            "{} {:?} {} {:?} {}",
            x.one, x.every, x.note, x.chosen, x.rate.0
        ),)
    };
    let first = b
        .transition(
            "Take",
            (ShapesArcs {
                one: TakeArc::new(ones),
                every: ResetArc::new(many).at_least(1),
                note: ReadArc::new(notes),
                chosen: TakeArc::new(pairs).filter(Filter::equal("name", "b")),
                rate: Param::named("rate"),
            },),
            (out.named("out"),),
            describe,
        )
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(
        inputs_of(&net, first),
        [
            (ones.id(), TAKE),
            (many.id(), RESET_AT_LEAST_1),
            (notes.id(), READ),
            (pairs.id(), TAKE),
        ]
    );
    net.step_one().unwrap();
    assert_eq!(values(&net, out), [r#"7 [1, 2] promo ("b", 2) 3"#]);
    assert_eq!(values(&net, pairs), [(s("a"), 1)], "the filter chose b");
    assert_eq!(values(&net, notes), ["promo"], "read, not taken");

    // The shapes the arcs that read hand over, references, beside a
    // parameter: a survey's `Vec` possibly empty.
    let mut b = NetBuilder::new();
    let ones = b.place::<u32>("Ones");
    let many = b.place::<u32>("Many");
    let notes = b.place::<String>("Notes");
    let pairs = b.place::<(String, u32)>("Pairs");
    let out = b.place::<String>("Out");
    b.param("rate", Rate(1));
    b.seed(ones, [7]);
    b.seed(notes, [s("promo")]);
    b.seed(pairs, [(s("a"), 1)]);
    b.transition(
        "Look",
        (LooksArcs {
            one: ReadArc::new(ones),
            every: SurveyArc::new(many),
            note: ReadArc::new(notes),
            chosen: ReadArc::new(pairs),
            rate: Param::named("rate"),
        },),
        (out.named("out"),),
        |x: Looks<'_>| {
            (format!(
                "{} {:?} {} {:?} {}",
                x.one, x.every, x.note, x.chosen, x.rate.0
            ),)
        },
    );
    let mut net = b.build().unwrap();
    net.step_one().unwrap();
    assert_eq!(values(&net, out), [r#"7 [] promo ("a", 1) 1"#]);
    assert_eq!(values(&net, ones), [7], "read, not taken");
}

/// Loans of a struct go back to their places changed, through output arcs,
/// as new tokens, the newest in their places; a keyed one is chosen by its
/// filter, and a loan beside them is passed on through the struct.
#[test]
fn loans_of_a_struct_go_back_changed_beside_one_passed_on() {
    let mut b = NetBuilder::new();
    let votes = b.place::<String>("Votes");
    let total = b.place::<u32>("Total");
    let candidates = b.place::<(String, u32)>("Candidates");
    let counted = b.place::<String>("Counted");
    b.key(candidates, "name", |(name, _): &(String, u32)| name.clone());
    b.seed(votes, [s("Ada"), s("Ada")]);
    b.seed(total, [0]);
    b.seed(candidates, [(s("Bo"), 0), (s("Ada"), 0)]);
    b.transition(
        "Count",
        (TallyArcs {
            vote: TakeArc::new(votes),
            total: TakeArc::new(total),
            leader: TakeArc::new(candidates).filter(Filter::equal("name", "Ada")),
        },),
        (
            counted.named("counted").passing_on("vote"),
            total.named("total"),
            candidates.named("candidates"),
        ),
        |t: Tally<'_>| {
            let leader = (t.leader.0.clone(), t.leader.1 + 1);
            (t.vote.pass_on(), *t.total + 1, leader)
        },
    );
    let mut net = b.build().unwrap();
    let total_id = net.tokens(total.id()).next().unwrap().0;
    let bo = net.tokens(candidates.id()).next().unwrap().0;
    net.step_one().unwrap();
    net.step_one().unwrap();
    assert_eq!(values(&net, total), [2]);
    assert_ne!(
        net.tokens(total.id()).next().unwrap().0,
        total_id,
        "a new total, under a new id"
    );
    assert_eq!(values(&net, candidates), [(s("Bo"), 0), (s("Ada"), 2)]);
    assert_eq!(
        net.tokens(candidates.id()).next().unwrap().0,
        bo,
        "Bo, never chosen, keeps his id and his place at the front"
    );
    assert_eq!(values(&net, counted), ["Ada", "Ada"]);
}

/// A struct of arcs stands in the tuple beside other positions, a plain
/// arc and a parameter, and its arcs stand where it does.
#[test]
fn a_struct_of_arcs_is_one_position_among_others() {
    let mut b = NetBuilder::new();
    let stamps = b.place::<u32>("Stamps");
    let checking = b.place::<u32>("Checking");
    let savings = b.place::<u32>("Savings");
    let notes = b.place::<String>("Notes");
    let log = b.place::<String>("Log");
    b.param("rate", Rate(2));
    b.seed(stamps, [9]);
    b.seed(checking, [10]);
    b.seed(savings, [20]);
    b.seed(notes, [s("gift")]);
    let both = b
        .transition(
            "Stamped Transfer",
            (
                TakeArc::new(stamps).named("stamps"),
                TransferArcs {
                    from: TakeArc::new(checking),
                    to: TakeArc::new(savings),
                    note: TakeArc::new(notes),
                },
                Param::<Rate>::named("rate"),
            ),
            (log.named("log"),),
            |stamp: Lent<u32>, t: Transfer<'_>, rate: Rate| {
                (format!(
                    "#{stamp} {} x{}: {}",
                    t.note,
                    rate.0,
                    *t.from + *t.to
                ),)
            },
        )
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(
        inputs_of(&net, both),
        [
            (stamps.id(), TAKE),
            (checking.id(), TAKE),
            (savings.id(), TAKE),
            (notes.id(), TAKE),
        ]
    );
    net.step_one().unwrap();
    assert_eq!(values(&net, log), ["#9 gift x2: 30"]);
}

/// The wiring is a value: `Clone` when its inputs are, so one wiring serves
/// two transitions, and printable. (`Copy` too where they are, which an arc,
/// carrying its name, is not.)
#[test]
fn a_wiring_is_a_value_that_can_be_reused() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let a = b.place::<u32>("A");
    let c = b.place::<u32>("C");
    let wiring = Wiring {
        value: TakeArc::new(inbox),
    };
    b.transition(
        "First",
        (wiring.clone(),),
        (a.named("a").passing_on("value"),),
        |r: Renamed<'_>| (r.value.pass_on(),),
    );
    b.transition(
        "Second",
        (wiring.clone(),),
        (c.named("c"),),
        |r: Renamed<'_>| (*r.value + 1,),
    );
    assert!(format!("{wiring:?}").starts_with("Wiring { value: TakeArc {"));
    let net = b.build().unwrap();
    assert_eq!(net.transitions().count(), 2);
}

// ----- what the engine does with the arcs ---------------------------------

/// A failing body has back what the struct's arcs took, a reset arc's whole
/// place included, each where it was with its id; what they only read was never
/// taken.
#[test]
fn a_failing_body_has_back_what_the_fields_took() {
    let mut b = NetBuilder::new();
    let ones = b.place::<u32>("Ones");
    let many = b.place::<u32>("Many");
    let notes = b.place::<String>("Notes");
    let pairs = b.place::<(String, u32)>("Pairs");
    let out = b.place::<String>("Out");
    b.param("rate", Rate(1));
    b.seed(ones, [7]);
    b.seed(many, [1, 2]);
    b.seed(notes, [s("promo")]);
    b.seed(pairs, [(s("a"), 1), (s("b"), 2), (s("c"), 3)]);
    b.key(pairs, "name", |(name, _): &(String, u32)| name.clone());
    let jam = b
        .transition(
            "Jam",
            (ShapesArcs {
                one: TakeArc::new(ones),
                every: ResetArc::new(many),
                note: ReadArc::new(notes),
                chosen: TakeArc::new(pairs).filter(Filter::equal("name", "b")),
                rate: Param::named("rate"),
            },),
            (out.named("out"),),
            |_: Shapes<'_>| -> Result<(String,), std::fmt::Error> { Err(std::fmt::Error) },
        )
        .id();
    let mut net = b.build().unwrap();
    let before: Vec<_> = [ones, many]
        .iter()
        .flat_map(|place| net.tokens(place.id()).map(|(id, _)| id).collect::<Vec<_>>())
        .collect();
    let pairs_before = ids(&net, pairs);

    let failure = net.fire_and_wait(jam).expect_err("the body fails");
    assert!(matches!(failure, NetError::FiringFailed(_)));
    let after: Vec<_> = [ones, many]
        .iter()
        .flat_map(|place| net.tokens(place.id()).map(|(id, _)| id).collect::<Vec<_>>())
        .collect();
    assert_eq!(
        after, before,
        "the take and the reset arc put back, ids kept"
    );
    assert_eq!(values(&net, many), [1, 2]);
    assert_eq!(
        ids(&net, pairs),
        pairs_before,
        "b back between a and c, where it was"
    );
    assert_eq!(net.count(notes.id()), 1);
}

/// Arcs inside a struct share a place as any others do, within it and with
/// the rest of the tuple: each has a token of its own.
#[test]
fn a_read_beside_another_arc_on_its_place_through_a_struct_has_a_token_of_its_own() {
    let mut b = NetBuilder::new();
    let accounts = b.place::<u32>("Accounts");
    let notes = b.place::<String>("Notes");
    let seen = b.place::<(u32, u32)>("Seen");
    b.seed(accounts, [1, 2]);
    b.seed(notes, [String::from("n")]);
    let quote = b
        .transition(
            "Self Transfer",
            (QuoteArcs {
                from: TakeArc::new(accounts),
                to: ReadArc::new(accounts),
                note: TakeArc::new(notes),
            },),
            (seen.named("seen"),),
            |q: Quote<'_>| ((*q.from, *q.to),),
        )
        .id();
    let mut net = b.build().unwrap();
    net.fire_and_wait(quote).unwrap();
    let (_, made) = net.tokens(seen.id()).next().unwrap();
    assert_eq!(made.downcast_ref::<(u32, u32)>(), Some(&(1, 2)));
    assert_eq!(net.count(accounts.id()), 1, "the read token stays");

    let mut b = NetBuilder::new();
    let checking = b.place::<u32>("Checking");
    let savings = b.place::<u32>("Savings");
    let notes = b.place::<String>("Notes");
    b.seed(checking, [1]);
    b.seed(savings, [2]);
    b.seed(notes, [String::from("taken"), String::from("read")]);
    let twice = b
        .transition(
            "Twice",
            (
                TransferArcs {
                    from: TakeArc::new(checking),
                    to: TakeArc::new(savings),
                    note: TakeArc::new(notes),
                },
                ReadArc::new(notes).named("notes"),
            ),
            (),
            |t: Transfer<'_>, read: &String| {
                assert_eq!((t.note.as_str(), read.as_str()), ("taken", "read"));
            },
        )
        .id();
    let mut net = b.build().unwrap();
    net.fire_and_wait(twice).unwrap();
    assert_eq!(net.count(notes.id()), 1);
}

/// `assert_no_source_transitions` counts the arcs inside a struct that
/// always take a token, and only those: a struct of reads, beside a reset arc,
/// makes its transition a source.
#[test]
fn the_source_rule_counts_only_the_always_consuming_arcs_inside_a_struct() {
    let declare = |take: bool| {
        let mut b = NetBuilder::new();
        let checking = b.place::<u32>("Checking");
        let savings = b.place::<u32>("Savings");
        let notes = b.place::<String>("Notes");
        let ones = b.place::<u32>("Ones");
        let many = b.place::<u32>("Many");
        let pairs = b.place::<(String, u32)>("Pairs");
        let spill = b.place::<u32>("Spill");
        b.param("rate", Rate(1));
        if take {
            b.transition(
                "Read",
                (QuoteArcs {
                    from: TakeArc::new(savings),
                    to: ReadArc::new(checking),
                    note: TakeArc::new(notes),
                },),
                (),
                |_: Quote<'_>| (),
            );
        } else {
            b.transition(
                "Read",
                (
                    LooksArcs {
                        one: ReadArc::new(ones),
                        every: SurveyArc::new(many),
                        note: ReadArc::new(notes),
                        chosen: ReadArc::new(pairs),
                        rate: Param::named("rate"),
                    },
                    ResetArc::new(spill).named("spill"),
                ),
                (),
                |_: Looks<'_>, _: Vec<Lent<u32>>| (),
            );
        }
        b.assert_no_source_transitions();
        b.build().map(drop)
    };
    assert!(declare(true).is_ok(), "the take inside the struct counts");
    assert!(matches!(
        declare(false),
        Err(BuildError::SourceTransition { ref transition }) if transition == "Read"
    ));
}

/// The read API, the arc list and the serialised topology carry the
/// struct's arcs as plain arcs, in field order, with nothing to say they
/// came from a struct.
#[test]
fn the_read_api_and_the_topology_see_plain_arcs() {
    let mut b = NetBuilder::new();
    let votes = b.place::<String>("Votes");
    let total = b.place::<u32>("Total");
    let candidates = b.place::<(String, u32)>("Candidates");
    let counted = b.place::<String>("Counted");
    b.key(candidates, "name", |(name, _): &(String, u32)| name.clone());
    let ada = Filter::equal("name", "Ada");
    b.transition(
        "Count",
        (TallyArcs {
            vote: TakeArc::new(votes),
            total: TakeArc::new(total),
            leader: TakeArc::new(candidates).filter(ada.clone()),
        },),
        (counted.named("counted").passing_on("vote"),),
        |t: Tally<'_>| (t.vote.pass_on(),),
    );
    let net = b.build().unwrap();
    let arcs: Vec<ArcInfo> = net.arcs().collect();
    assert_eq!(arcs.len(), 4, "three input arcs and one output");
    assert!(
        matches!(
            &arcs[..3],
            [
                ArcInfo::Input { place: p0, kind: TAKE, filter: None, .. },
                ArcInfo::Input { place: p1, kind: TAKE, filter: None, .. },
                ArcInfo::Input { place: p2, kind: TAKE, filter: Some(f), .. },
            ] if *p0 == votes.id() && *p1 == total.id() && *p2 == candidates.id() && *f == ada
        ),
        "{arcs:?}"
    );
    let topology = net.topology();
    assert_eq!(topology.transitions[0].inputs.len(), 3);
}

/// With `serde`, the topology names the arcs and what they do in field
/// order, as it would for a tuple of the same arcs.
#[cfg(feature = "serde")]
#[test]
fn the_serialised_topology_names_the_kinds_in_field_order() {
    let mut b = NetBuilder::new();
    let checking = b.place::<u32>("Checking");
    let savings = b.place::<u32>("Savings");
    let notes = b.place::<String>("Notes");
    b.transition(
        "Transfer",
        (QuoteArcs {
            note: TakeArc::new(notes),
            to: ReadArc::new(savings),
            from: TakeArc::new(checking),
        },),
        (),
        |_: Quote<'_>| (),
    );
    let net = b.build().unwrap();
    let topology = petritype::serde_json::to_value(net.topology()).unwrap();
    let kinds: Vec<(&str, &str)> = topology["arcs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|arc| Some((arc["name"].as_str()?, arc["does"].as_str()?)))
        .collect();
    assert_eq!(kinds, [("from", "take"), ("to", "read"), ("note", "take")]);
}

// ----- outputs by name -------------------------------------------------------

/// A sale: every shape an output field can have.
#[derive(Debug, Clone, PartialEq, Outputs)]
struct Sale {
    total: u32,
    discount: Option<String>,
    lines: Vec<String>,
}

/// A struct that derives both `Routed` and `Outputs`: routed whole where
/// the outputs are a tuple, wired by name where they are its own struct of
/// outputs.
#[derive(Debug, Clone, PartialEq, Routed, Outputs)]
struct Receipt {
    total: u32,
    customer: String,
}

/// The output arcs of one transition, as `(name, place)`, in the order
/// the net lists them.
fn output_arcs(net: &Net, transition: TransitionId) -> Vec<(String, petritype::PlaceId)> {
    net.arcs()
        .filter_map(|arc| match arc {
            ArcInfo::Output {
                name,
                transition: from,
                place,
                ..
            } if from == transition => Some((name, place)),
            _ => None,
        })
        .collect()
}

/// The fields of a returned struct go to the places wired to their names, a
/// field of `T` one token, of `Option<T>` zero or one, of `Vec<T>` each;
/// the output arcs are the fields', named for them, in field order
/// whatever the literal says (D4).
#[test]
fn each_field_goes_to_the_place_wired_to_its_name() {
    let mut b = NetBuilder::new();
    let baskets = b.place::<Vec<String>>("Baskets");
    let totals = b.place::<u32>("Totals");
    let discounts = b.place::<String>("Discounts");
    let lines = b.place::<String>("Lines");
    b.seed(baskets, [vec![s("tea"), s("cake")], vec![s("tea")]]);
    let sell = b
        .transition(
            "Sell",
            (TakeArc::new(baskets).named("baskets"),),
            SaleArcs {
                lines: OutputArc::new(lines).at_most_any(),
                total: totals,
                discount: OutputArc::new(discounts).at_most(1),
            },
            |basket: Lent<Vec<String>>| Sale {
                total: 100 * basket.len() as u32,
                discount: (basket.len() > 1).then(|| s("two for one")),
                lines: (*basket).clone(),
            },
        )
        .id();
    let mut net = b.build().unwrap();

    let (_, info) = net.transitions().next().unwrap();
    assert_eq!(info.outputs, [totals.id(), discounts.id(), lines.id()]);
    assert_eq!(
        output_arcs(&net, sell),
        [
            (s("total"), totals.id()),
            (s("discount"), discounts.id()),
            (s("lines"), lines.id())
        ]
    );

    net.step_one().unwrap();
    net.step_one().unwrap();
    assert_eq!(values(&net, totals), [200, 100]);
    assert_eq!(values(&net, discounts), ["two for one"], "zero or one");
    assert_eq!(values(&net, lines), ["tea", "cake", "tea"], "each");
}

/// `Result<Sale, E>` wraps the named form as it wraps the others: `Ok` is
/// distributed by name, `Err` fails the firing and writes nothing.
#[test]
fn a_result_of_a_named_return_is_failure_or_outputs() {
    let mut b = NetBuilder::new();
    let baskets = b.place::<Vec<String>>("Baskets");
    let totals = b.place::<u32>("Totals");
    let discounts = b.place::<String>("Discounts");
    let lines = b.place::<String>("Lines");
    b.seed(baskets, [vec![s("tea")], vec![]]);
    b.transition(
        "Sell",
        (TakeArc::new(baskets).named("baskets"),),
        SaleArcs {
            total: totals,
            discount: OutputArc::new(discounts).at_most(1),
            lines: OutputArc::new(lines).at_most_any(),
        },
        |basket: Lent<Vec<String>>| -> Result<Sale, std::fmt::Error> {
            if basket.is_empty() {
                return Err(std::fmt::Error);
            }
            Ok(Sale {
                total: 1,
                discount: None,
                lines: (*basket).clone(),
            })
        },
    );
    let mut net = b.build().unwrap();

    net.step_one().unwrap();
    assert_eq!(values(&net, lines), ["tea"]);
    assert!(matches!(net.step_one(), Err(NetError::FiringFailed(_))));
    assert_eq!(net.count(totals.id()), 1, "the failure wrote nothing");
    assert_eq!(
        values(&net, baskets),
        [Vec::<String>::new()],
        "and has its basket back"
    );
}

/// The inputs of [`sell_with`], their type written out: every arc, filtered
/// or not, is a type a caller can name.
type BasketWiring =
    BasketArcs<TakeArc<u32>, SurveyArc<u32>, ReadArc<String>, TakeArc<(String, u32)>, Param<Rate>>;

/// The outputs of [`sell_with`], their type written out the same way.
type SaleOutputs = SaleArcs<PlaceRef<u32>, OutputArc<String, ()>, OutputArc<String, ()>>;

/// The net [`sell_with`] builds.
struct Seller {
    net: Net,
    ones: PlaceRef<u32>,
    many: PlaceRef<u32>,
    pairs: PlaceRef<(String, u32)>,
    totals: PlaceRef<u32>,
    discounts: PlaceRef<String>,
    lines: PlaceRef<String>,
    sell: TransitionId,
}

/// One net around any body that takes a `Basket` and returns a `Sale`, or a
/// `Result` of one: a builder generic over the body through the public
/// `TransitionBody` bound, the marker inferred at each call.
fn sell_with<B, M>(body: B) -> Seller
where
    B: TransitionBody<(BasketWiring,), SaleOutputs, M>,
{
    let mut b = NetBuilder::new();
    let ones = b.place::<u32>("Ones");
    let many = b.place::<u32>("Many");
    let notes = b.place::<String>("Notes");
    let pairs = b.place::<(String, u32)>("Pairs");
    let totals = b.place::<u32>("Totals");
    let discounts = b.place::<String>("Discounts");
    let lines = b.place::<String>("Lines");
    b.key(pairs, "name", |(name, _): &(String, u32)| name.clone());
    b.param("rate", Rate(2));
    b.seed(ones, [7]);
    b.seed(many, [1, 2]);
    b.seed(notes, [s("promo")]);
    b.seed(pairs, [(s("a"), 1), (s("b"), 2)]);
    let inputs: BasketWiring = BasketArcs {
        one: TakeArc::new(ones),
        every: SurveyArc::new(many),
        note: ReadArc::new(notes),
        chosen: TakeArc::new(pairs).filter(Filter::equal("name", "b")),
        rate: Param::named("rate"),
    };
    let outputs: SaleOutputs = SaleArcs {
        total: totals,
        discount: OutputArc::new(discounts).at_most(1),
        lines: OutputArc::new(lines).at_most_any(),
    };
    let sell = b.transition("Sell", (inputs,), outputs, body).id();
    Seller {
        net: b.build().unwrap(),
        ones,
        many,
        pairs,
        totals,
        discounts,
        lines,
        sell,
    }
}

/// The ids in a place, in queue order.
fn ids<T>(net: &Net, place: PlaceRef<T>) -> Vec<TokenId> {
    net.tokens(place.id()).map(|(id, _)| id).collect()
}

/// A builder generic over the body takes a plain function and a failing
/// one through the same named wiring. The plain one fires and writes by
/// name. The failing one has back what the takes took, the token the
/// filter chose included, each where it was with its id; the survey and the
/// read took nothing, and nothing was written.
#[test]
fn a_builder_generic_over_the_body_takes_a_plain_body_and_a_failing_one() {
    fn sell(x: Basket<'_>) -> Sale {
        Sale {
            total: *x.one * x.rate.0 + x.every.into_iter().sum::<u32>(),
            discount: Some(x.note.clone()),
            lines: vec![x.chosen.0.clone()],
        }
    }
    let mut seller = sell_with(sell);
    assert_eq!(seller.net.step_one().unwrap(), Some(seller.sell));
    assert_eq!(values(&seller.net, seller.totals), [7 * 2 + 1 + 2]);
    assert_eq!(values(&seller.net, seller.discounts), ["promo"]);
    assert_eq!(values(&seller.net, seller.lines), ["b"]);
    assert_eq!(
        values(&seller.net, seller.pairs),
        [(s("a"), 1)],
        "the filter passed over a"
    );
    assert_eq!(
        values(&seller.net, seller.many),
        [1, 2],
        "surveyed, not used up"
    );

    let mut jammed =
        sell_with(|_: Basket<'_>| -> Result<Sale, std::fmt::Error> { Err(std::fmt::Error) });
    jammed.net.record_events(true);
    let one = ids(&jammed.net, jammed.ones);
    let many = ids(&jammed.net, jammed.many);
    let [a, b] = ids(&jammed.net, jammed.pairs)[..] else {
        panic!("two pairs")
    };
    let notes = jammed.net.place_named("Notes").unwrap();
    let note = jammed.net.tokens(notes).next().unwrap().0;
    jammed.net.drain_events().for_each(drop);

    let failure = jammed
        .net
        .fire_and_wait(jammed.sell)
        .expect_err("the body fails");
    assert!(matches!(failure, NetError::FiringFailed(_)));
    let events: Vec<Event> = timeless(jammed.net.drain_events());
    assert_eq!(
        events,
        [
            Event::Launched {
                firing: FiringId::new(1),
                transition: jammed.sell,
                launched_at: UNTIMED,
                tokens: Some(vec![
                    take(0, jammed.ones.id(), one[0]),
                    read(1, jammed.many.id(), many[0]),
                    read(1, jammed.many.id(), many[1]),
                    read(2, notes, note),
                    take(3, jammed.pairs.id(), b),
                ]),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
            },
            Event::Failed {
                firing: FiringId::new(1),
                transition: jammed.sell,
                kind: FailureKind::Body,
                error: std::fmt::Error.to_string(),
                put_back: vec![
                    placed(0, jammed.ones.id(), one[0]),
                    placed(3, jammed.pairs.id(), b),
                ],
                abandoned: false,
            },
        ],
        "the two takes alone are put back"
    );
    assert_eq!(ids(&jammed.net, jammed.ones), one);
    assert_eq!(
        ids(&jammed.net, jammed.pairs),
        [a, b],
        "the chosen token back where it was, its id kept"
    );
    assert_eq!(ids(&jammed.net, jammed.many), many);
    assert_eq!(jammed.net.count(jammed.totals.id()), 0, "nothing written");
}

/// An output distribution function may return a named struct: the body
/// keeps its own return type, and the function decides the form.
#[test]
fn an_output_distribution_function_may_return_by_name() {
    let mut b = NetBuilder::new();
    let baskets = b.place::<Vec<String>>("Baskets");
    let totals = b.place::<u32>("Totals");
    let discounts = b.place::<String>("Discounts");
    let lines = b.place::<String>("Lines");
    b.seed(baskets, [vec![s("tea"), s("cake")]]);
    let count = |basket: Lent<Vec<String>>| basket.len() as u32;
    b.transition(
        "Count",
        (TakeArc::new(baskets).named("baskets"),),
        SaleArcs {
            total: totals,
            discount: OutputArc::new(discounts).at_most(1),
            lines: OutputArc::new(lines).at_most_any(),
        },
        count.output_distribution(|n: u32| Sale {
            total: n,
            discount: None,
            lines: vec![],
        }),
    );
    let mut net = b.build().unwrap();
    net.step_one().unwrap();
    assert_eq!(values(&net, totals), [2]);
}

/// A struct that derives both `Routed` and `Outputs` is never ambiguous:
/// returned to a tuple of outputs it is routed whole, as a leaf, to the
/// place of its own type; returned to its own struct of outputs, its fields
/// are wired by name.
#[test]
fn a_struct_that_is_both_routed_and_named_is_read_by_its_outputs() {
    let mut b = NetBuilder::new();
    let tills = b.place::<String>("Tills");
    let counters = b.place::<String>("Counters");
    let receipts = b.place::<Receipt>("Receipts");
    let totals = b.place::<u32>("Totals");
    let customers = b.place::<String>("Customers");
    b.seed(tills, [s("Ada")]);
    b.seed(counters, [s("Bo")]);
    let receipt = |customer: Lent<String>| Receipt {
        total: 7,
        customer: (*customer).clone(),
    };
    let routed = b
        .transition(
            "Till",
            (TakeArc::new(tills).named("tills"),),
            (receipts.named("receipts"),),
            receipt,
        )
        .id();
    let named = b
        .transition(
            "Counter",
            (TakeArc::new(counters).named("counters"),),
            ReceiptArcs {
                total: totals,
                customer: customers,
            },
            receipt,
        )
        .id();
    let mut net = b.build().unwrap();

    assert_eq!(
        output_arcs(&net, routed),
        [(s("receipts"), receipts.id())],
        "routed by type"
    );
    assert_eq!(
        output_arcs(&net, named),
        [(s("total"), totals.id()), (s("customer"), customers.id())],
        "wired by name"
    );

    net.fire_and_wait(routed).unwrap();
    net.fire_and_wait(named).unwrap();
    assert_eq!(
        values(&net, receipts),
        [Receipt {
            total: 7,
            customer: s("Ada")
        }]
    );
    assert_eq!(values(&net, totals), [7]);
    assert_eq!(values(&net, customers), ["Bo"]);
}

// ----- the till, by name -------------------------------------------------

/// The till's price list: cents per item.
#[derive(Debug, Clone)]
struct Prices(BTreeMap<String, u32>);

/// `Serve`'s inputs, fourteen of them: the order, the till's marker, the
/// price list, and eleven shelves, each a list of item names, possibly
/// empty.
#[derive(Inputs)]
struct Till<'a> {
    order: Lent<'a, String>,
    open: &'a String,
    prices: Prices,
    shelf_1: Vec<&'a String>,
    shelf_2: Vec<&'a String>,
    shelf_3: Vec<&'a String>,
    shelf_4: Vec<&'a String>,
    shelf_5: Vec<&'a String>,
    shelf_6: Vec<&'a String>,
    shelf_7: Vec<&'a String>,
    shelf_8: Vec<&'a String>,
    shelf_9: Vec<&'a String>,
    shelf_10: Vec<&'a String>,
    shelf_11: Vec<&'a String>,
}

/// `Serve`'s outputs, thirteen of them: the receipt, a restock request per
/// shelf the order emptied, and the customer served.
#[derive(Outputs)]
struct Served {
    receipt: String,
    restock_1: Option<String>,
    restock_2: Option<String>,
    restock_3: Option<String>,
    restock_4: Option<String>,
    restock_5: Option<String>,
    restock_6: Option<String>,
    restock_7: Option<String>,
    restock_8: Option<String>,
    restock_9: Option<String>,
    restock_10: Option<String>,
    restock_11: Option<String>,
    served: String,
}

/// The products, one per shelf, in shelf order.
const PRODUCTS: [&str; 11] = [
    "milk", "bread", "eggs", "tea", "jam", "rice", "oats", "salt", "soap", "figs", "honey",
];

/// `Serve`: prices `"Ada: milk, bread"` from the shelves, and asks for a
/// restock of every shelf the order takes the last item of. The shelves are
/// surveyed, so the order is priced from what they hold, which the body
/// does not change.
fn serve(t: Till<'_>) -> Served {
    let shelves = [
        t.shelf_1, t.shelf_2, t.shelf_3, t.shelf_4, t.shelf_5, t.shelf_6, t.shelf_7, t.shelf_8,
        t.shelf_9, t.shelf_10, t.shelf_11,
    ];
    let (customer, items) = t.order.split_once(": ").expect("customer: items");
    let wanted: Vec<&str> = items.split(", ").collect();
    let mut restock: [Option<String>; 11] = Default::default();
    let mut total = 0;
    for (shelf, held) in shelves.iter().enumerate() {
        let taken = wanted
            .iter()
            .filter(|item| held.iter().any(|on| *on == *item))
            .count();
        total += taken as u32 * t.prices.0.get(PRODUCTS[shelf]).copied().unwrap_or(0);
        if taken > 0 && taken >= held.len() {
            restock[shelf] = Some(PRODUCTS[shelf].to_owned());
        }
    }
    let [r1, r2, r3, r4, r5, r6, r7, r8, r9, r10, r11] = restock;
    Served {
        receipt: format!("{customer} ({}): {total}", t.open),
        restock_1: r1,
        restock_2: r2,
        restock_3: r3,
        restock_4: r4,
        restock_5: r5,
        restock_6: r6,
        restock_7: r7,
        restock_8: r8,
        restock_9: r9,
        restock_10: r10,
        restock_11: r11,
        served: customer.to_owned(),
    }
}

/// The till's places, and `Serve`.
struct TillNet {
    net: Net,
    orders: PlaceRef<String>,
    open: PlaceRef<String>,
    shelves: [PlaceRef<String>; 11],
    receipts: PlaceRef<String>,
    restocks: [PlaceRef<String>; 11],
    served: PlaceRef<String>,
    serve: TransitionId,
}

/// The till, by name; with `jammed`, `Serve` fails, and has back what it
/// took.
fn till(jammed: bool) -> TillNet {
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders");
    let open = b.place::<String>("Till Open");
    let shelves: [PlaceRef<String>; 11] =
        std::array::from_fn(|i| b.place::<String>(&format!("Shelf {}", i + 1)));
    let receipts = b.place::<String>("Receipts");
    let restocks: [PlaceRef<String>; 11] =
        std::array::from_fn(|i| b.place::<String>(&format!("Restock {}", i + 1)));
    let served = b.place::<String>("Served");
    b.param(
        "prices",
        Prices(
            PRODUCTS
                .iter()
                .enumerate()
                .map(|(i, product)| ((*product).to_owned(), 100 + i as u32))
                .collect(),
        ),
    );
    b.seed(open, [s("open")]);
    // Orders come in and shelves are stocked from outside: ports.
    b.port(orders);
    for shelf in shelves {
        b.port(shelf);
    }

    let [s1, s2, s3, s4, s5, s6, s7, s8, s9, s10, s11] = shelves;
    let [r1, r2, r3, r4, r5, r6, r7, r8, r9, r10, r11] = restocks;
    let inputs = TillArcs {
        order: TakeArc::new(orders),
        open: ReadArc::new(open),
        prices: Param::named("prices"),
        shelf_1: SurveyArc::new(s1),
        shelf_2: SurveyArc::new(s2),
        shelf_3: SurveyArc::new(s3),
        shelf_4: SurveyArc::new(s4),
        shelf_5: SurveyArc::new(s5),
        shelf_6: SurveyArc::new(s6),
        shelf_7: SurveyArc::new(s7),
        shelf_8: SurveyArc::new(s8),
        shelf_9: SurveyArc::new(s9),
        shelf_10: SurveyArc::new(s10),
        shelf_11: SurveyArc::new(s11),
    };
    let outputs = ServedArcs {
        receipt: receipts,
        restock_1: OutputArc::new(r1).at_most(1),
        restock_2: OutputArc::new(r2).at_most(1),
        restock_3: OutputArc::new(r3).at_most(1),
        restock_4: OutputArc::new(r4).at_most(1),
        restock_5: OutputArc::new(r5).at_most(1),
        restock_6: OutputArc::new(r6).at_most(1),
        restock_7: OutputArc::new(r7).at_most(1),
        restock_8: OutputArc::new(r8).at_most(1),
        restock_9: OutputArc::new(r9).at_most(1),
        restock_10: OutputArc::new(r10).at_most(1),
        restock_11: OutputArc::new(r11).at_most(1),
        served,
    };
    let serve = if jammed {
        b.transition(
            "Serve",
            (inputs,),
            outputs,
            |_: Till<'_>| -> Result<Served, std::fmt::Error> { Err(std::fmt::Error) },
        )
        .id()
    } else {
        b.transition("Serve", (inputs,), outputs, serve).id()
    };
    b.assert_no_source_transitions();
    TillNet {
        net: b.build().expect("the till builds, its one take counted"),
        orders,
        open,
        shelves,
        receipts,
        restocks,
        served,
        serve,
    }
}

/// Every shelf seeded with two of its product.
fn stock(till: &mut TillNet) {
    for (shelf, product) in till.shelves.iter().zip(PRODUCTS) {
        till.net.extend(*shelf, [s(product), s(product)]);
    }
}

/// The till by name: fourteen inputs, thirteen outputs, one firing per
/// order, a restock only for an emptied shelf, nothing without an order.
#[test]
fn the_till_serves_by_name_with_fourteen_inputs_and_thirteen_outputs() {
    let mut till = till(false);

    // The shape: thirteen input arcs and the parameter, fourteen inputs in
    // all; thirteen output arcs; nothing to say there was a struct.
    let (_, info) = till.net.transitions().next().unwrap();
    assert_eq!(info.inputs.len(), 13);
    assert_eq!(
        info.params.len(),
        1,
        "the price list is the fourteenth input"
    );
    assert_eq!(info.inputs[0], (till.orders.id(), TAKE));
    assert_eq!(info.inputs[1], (till.open.id(), READ));
    assert!(
        info.inputs[2..]
            .iter()
            .zip(till.shelves)
            .all(|(arc, shelf)| *arc == (shelf.id(), SURVEY)),
        "the shelves in field order"
    );
    assert_eq!(info.outputs.len(), 13);
    assert_eq!(info.outputs[0], till.receipts.id());
    assert_eq!(info.outputs[12], till.served.id());
    assert_eq!(till.net.arcs().count(), 26);
    let topology = till.net.topology();
    assert_eq!(topology.transitions[0].inputs.len(), 13);
    assert_eq!(topology.transitions[0].outputs.len(), 13);

    // With `Orders` empty, `Serve` is not enabled however full the shelves.
    stock(&mut till);
    assert!(!till.net.is_enabled(till.serve));
    assert_eq!(till.net.step_one().unwrap(), None);

    // Ada takes milk and bread from shelves of two: one receipt, one
    // served, no restock.
    till.net.put(till.orders, s("Ada: milk, bread"));
    assert_eq!(till.net.step_one().unwrap(), Some(till.serve));
    assert_eq!(values(&till.net, till.receipts), ["Ada (open): 201"]);
    assert_eq!(values(&till.net, till.served), ["Ada"]);
    assert!(till.restocks.iter().all(|r| till.net.count(r.id()) == 0));
    assert!(
        till.shelves
            .iter()
            .all(|shelf| till.net.count(shelf.id()) == 2),
        "the shelves are surveyed, not taken"
    );

    // A shelf of one, and an order that takes it: that shelf's restock
    // place gets one token, the others none.
    till.net.set_tokens(till.shelves[2], [s("eggs")]);
    till.net.put(till.orders, s("Bo: eggs"));
    till.net.step_one().unwrap();
    assert_eq!(values(&till.net, till.restocks[2]), ["eggs"]);
    assert_eq!(
        till.restocks
            .iter()
            .map(|r| till.net.count(r.id()))
            .sum::<usize>(),
        1
    );
    assert_eq!(values(&till.net, till.served), ["Ada", "Bo"]);
    assert!(!till.net.is_enabled(till.serve), "no order left");
}

/// A failing `Serve` has back the order, which it took, and nothing else:
/// the surveys and the read took nothing.
#[test]
fn a_failing_till_has_back_the_order_and_nothing_else() {
    let mut till = till(true);
    till.net.record_events(true);
    stock(&mut till);
    let order = till.net.put(till.orders, s("Ada: milk"));
    // The order taken, the sign read, and every shelf's two tokens
    // surveyed, each shelf by an arc of its own.
    let mut tokens = vec![
        take(0, till.orders.id(), order),
        read(1, till.open.id(), ids(&till.net, till.open)[0]),
    ];
    for (i, shelf) in till.shelves.iter().enumerate() {
        for token in ids(&till.net, *shelf) {
            tokens.push(read(2 + i, shelf.id(), token));
        }
    }
    till.net.drain_events().for_each(drop);

    let failure = till
        .net
        .fire_and_wait(till.serve)
        .expect_err("the till jams");
    assert!(matches!(failure, NetError::FiringFailed(_)));
    let events: Vec<Event> = timeless(till.net.drain_events());
    assert_eq!(
        events,
        [
            Event::Launched {
                firing: FiringId::new(1),
                transition: till.serve,
                launched_at: UNTIMED,
                tokens: Some(tokens),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
            },
            Event::Failed {
                firing: FiringId::new(1),
                transition: till.serve,
                kind: FailureKind::Body,
                error: std::fmt::Error.to_string(),
                put_back: vec![placed(0, till.orders.id(), order)],
                abandoned: false,
            },
        ]
    );
    assert_eq!(
        till.net.tokens(till.orders.id()).next().unwrap().0,
        order,
        "the order back, its id kept"
    );
    assert!(
        till.shelves
            .iter()
            .all(|shelf| till.net.count(shelf.id()) == 2)
    );
}

/// A struct of one input behaves like the input: the same arc, the same
/// firing.
#[test]
fn a_struct_of_one_input_behaves_like_the_input() {
    #[derive(Inputs)]
    struct One<'a> {
        value: Lent<'a, u32>,
    }

    let declare = |by_name: bool| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [20, 1]);
        if by_name {
            b.transition(
                "Double",
                (OneArcs {
                    value: TakeArc::new(inbox),
                },),
                (out.named("out"),),
                |one: One<'_>| (*one.value * 2,),
            );
        } else {
            b.transition(
                "Double",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out"),),
                |value: Lent<u32>| (*value * 2,),
            );
        }
        let mut net = b.build().unwrap();
        while net.step_one().unwrap().is_some() {}
        let (_, info) = net.transitions().next().unwrap();
        (info.inputs.to_vec(), values(&net, out))
    };
    assert_eq!(declare(true), declare(false));
}
