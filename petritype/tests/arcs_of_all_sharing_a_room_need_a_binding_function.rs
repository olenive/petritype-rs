//! Where the default binding is ambiguous a net is refused when it is
//! built (`rules/places.md` 11): two arcs of all left to the default whose
//! numbers output arcs into one place with a capacity follow, passing
//! their tokens on or putting as many new ones. How that room is shared
//! between them would not be settled, so a binding function decides one of
//! them or both. An arc the function decides counts at its answer, and one
//! arc of all followed by several arcs into one place is not ambiguous.
//!
//! Worked example 1 of the rules, with no binding function, is here:
//! `Merge` passes on all of `A` and all of `B`, at least 1 of each, into
//! `C`, whose capacity is 5.

use petritype::{
    BindingFunction, BuildError, Candidates, Lent, Net, NetBuilder, PlaceRef, ResetArc,
};

/// The input arcs of `Merge`, its output arcs and where they go.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// `a` and `b` passed on into `C`.
    PassedOn,
    /// `a` passed on into `C`, and as many new tokens as `b` took.
    Receipts,
    /// `a` into `C`, `b` into `D`.
    TwoPlaces,
    /// `a` and `b` passed on into `C`, and all of `Z` along `z`, which the
    /// binding function decides.
    Third,
    /// `a` alone, passed on into `C` with as many copies.
    Copies,
    /// `a` and `b` passed on into the port `Bay` of the subnet `Dock`.
    Port,
}

/// `A` holds a1 a2 a3, `B` b1 to b4, `C` and `D` have capacity 5, `C`
/// none where `c_capacity` is `None`; `Merge` takes all from `A` and `B`,
/// at least 1 of each, as `shape` says, with the binding function
/// `binding`.
fn merging(
    binding: Option<BindingFunction>,
    shape: Shape,
    c_capacity: Option<u32>,
) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let a = b.place::<String>("A");
    let bb = b.place::<String>("B");
    let c = b.place::<String>("C");
    let d = b.place::<String>("D");
    let z = b.place::<String>("Z");
    if let Some(capacity) = c_capacity {
        b.capacity(c, capacity);
    }
    b.capacity(d, 5);
    b.seed(a, ["a1", "a2", "a3"].map(String::from));
    b.seed(bb, ["b1", "b2", "b3", "b4"].map(String::from));
    b.seed(z, ["z1".to_owned()]);
    let pass =
        |tokens: Vec<Lent<String>>| tokens.into_iter().map(Lent::pass_on).collect::<Vec<_>>();
    let arc_a = || ResetArc::new(a).at_least(1).named("a");
    let arc_b = || ResetArc::new(bb).at_least(1).named("b");
    let both = (arc_a(), arc_b());
    let mut merge = match shape {
        Shape::PassedOn => b.transition(
            "Merge",
            both,
            (
                c.named("from_a").passing_on("a"),
                c.named("from_b").passing_on("b"),
            ),
            move |a: Vec<Lent<String>>, b: Vec<Lent<String>>| (pass(a), pass(b)),
        ),
        Shape::Receipts => b.transition(
            "Merge",
            both,
            (
                c.named("from_a").passing_on("a"),
                c.named("receipts").as_many_as("b"),
            ),
            move |a: Vec<Lent<String>>, b: Vec<Lent<String>>| {
                let receipts: Vec<String> =
                    b.iter().map(|token| format!("for {}", **token)).collect();
                (pass(a), receipts)
            },
        ),
        Shape::TwoPlaces => b.transition(
            "Merge",
            both,
            (
                c.named("from_a").passing_on("a"),
                d.named("from_b").passing_on("b"),
            ),
            move |a: Vec<Lent<String>>, b: Vec<Lent<String>>| (pass(a), pass(b)),
        ),
        Shape::Third => b.transition(
            "Merge",
            (arc_a(), arc_b(), ResetArc::new(z).named("z")),
            (
                c.named("from_a").passing_on("a"),
                c.named("from_b").passing_on("b"),
            ),
            move |a: Vec<Lent<String>>, b: Vec<Lent<String>>, _: Vec<Lent<String>>| {
                (pass(a), pass(b))
            },
        ),
        Shape::Copies => b.transition(
            "Merge",
            (arc_a(),),
            (
                c.named("from_a").passing_on("a"),
                c.named("copies").as_many_as("a"),
            ),
            move |a: Vec<Lent<String>>| {
                let copies: Vec<String> = a
                    .iter()
                    .map(|token| format!("copy of {}", **token))
                    .collect();
                (pass(a), copies)
            },
        ),
        Shape::Port => {
            let dock = {
                let mut inner = NetBuilder::new();
                let bay = inner.place::<String>("Bay");
                inner.port(bay);
                inner.capacity(bay, 5);
                inner.build().expect("a dock")
            };
            let docks = b.subnet_place("Dock", dock);
            let bay: PlaceRef<String> = b.port_of(docks, "Bay");
            b.transition(
                "Merge",
                both,
                (
                    bay.named("from_a").passing_on("a"),
                    bay.named("from_b").passing_on("b"),
                ),
                move |a: Vec<Lent<String>>, b: Vec<Lent<String>>| (pass(a), pass(b)),
            )
        }
    };
    merge.inline();
    if let Some(binding) = binding {
        merge.binding_function(binding);
    }
    b.build()
}

const SETTLE: &str = "declare a binding function that decides them: \
                      BindingFunction::declaration_order(&[]) or \
                      BindingFunction::even_shares(&[]), or \
                      BindingFunction::as_much_as_fits(\"a\") to decide one and leave the other \
                      the rest";

/// The words of a net refused as two arcs of all share a room.
fn refused(built: Result<Net, BuildError>) -> String {
    match built {
        Err(error @ BuildError::ArcsOfAllShareRoom { .. }) => error.to_string(),
        Err(other) => panic!("refused for something else: {other}"),
        Ok(_) => panic!("the net was built"),
    }
}

// ----- Refused -------------------------------------------------------------------------

#[test]
fn two_arcs_of_all_passed_on_into_one_place_with_a_capacity() {
    let built = merging(None, Shape::PassedOn, Some(5));
    assert!(
        matches!(
            &built,
            Err(BuildError::ArcsOfAllShareRoom { transition, arcs, place, capacity: 5, binding_function: None, .. })
                if transition == "Merge" && arcs == &["a", "b"] && place == "C"
        ),
        "{built:?}"
    );
    assert_eq!(
        refused(built),
        format!(
            "transition \"Merge\" leaves reset arcs \"a\" and \"b\" to the default, and output \
             arcs into place \"C\", which has a capacity of 5, follow the numbers of both, so \
             how its room is shared between them is not settled: {SETTLE}"
        )
    );
}

#[test]
fn new_tokens_as_many_as_an_arc_of_all_share_the_room_the_same_way() {
    assert!(
        refused(merging(None, Shape::Receipts, Some(5))).starts_with(
            "transition \"Merge\" leaves reset arcs \"a\" and \"b\" to the default, and output \
             arcs into place \"C\""
        )
    );
}

#[test]
fn a_binding_function_that_decides_neither() {
    fn third(z: Candidates<'_, String>) -> Option<(Vec<&String>,)> {
        Some((z.to_vec(),))
    }
    let words = refused(merging(
        Some(BindingFunction::function("third", ("z",), ("z",), third)),
        Shape::Third,
        Some(5),
    ));
    assert_eq!(
        words,
        "transition \"Merge\" leaves reset arcs \"a\" and \"b\" to the default, and output arcs \
         into place \"C\", which has a capacity of 5, follow the numbers of both, so how its \
         room is shared between them is not settled: let its binding function \"third\" decide \
         one of them, or both"
    );
}

#[test]
fn through_a_port_of_a_subnet_whose_place_has_a_capacity() {
    let words = refused(merging(None, Shape::Port, None));
    assert!(
        words.starts_with(
            "transition \"Merge\" leaves reset arcs \"a\" and \"b\" to the default, and output \
             arcs into place \"Bay\", which has a capacity of 5"
        ),
        "{words}"
    );
}

// ----- Not refused ------------------------------------------------------------------

#[test]
fn a_binding_function_that_decides_one_of_them_or_both() {
    for binding in [
        BindingFunction::declaration_order(&[]),
        BindingFunction::even_shares(&[]),
        BindingFunction::as_much_as_fits("a").into(),
        BindingFunction::declaration_order(&["b"]),
    ] {
        let name = format!("{binding:?}");
        merging(Some(binding), Shape::PassedOn, Some(5))
            .unwrap_or_else(|error| panic!("{name}: {error}"));
    }
}

#[test]
fn a_designer_s_that_decides_one_of_them() {
    fn some(a: Candidates<'_, String>) -> Option<(Vec<&String>,)> {
        Some((a.iter().copied().take(1).collect(),))
    }
    merging(
        Some(BindingFunction::function("some", ("a",), ("a",), some)),
        Shape::PassedOn,
        Some(5),
    )
    .expect("the net builds");
}

#[test]
fn into_two_places() {
    merging(None, Shape::TwoPlaces, Some(5)).expect("the net builds");
}

#[test]
fn into_a_place_without_a_capacity() {
    merging(None, Shape::PassedOn, None).expect("the net builds");
}

#[test]
fn one_arc_of_all_followed_by_two_arcs_into_one_place() {
    merging(None, Shape::Copies, Some(5)).expect("the net builds");
}
