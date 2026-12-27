//! An output arc, or a reach, whose number follows an input arc of all with
//! an `at_most` may not ask for more than that arc ever takes: every firing
//! would fail (`rules/arcs.md` 22).

use petritype::{
    BuildError, Lent, Net, NetBuilder, OutputArc, Parameter, PassOn, PlaceRef, Reach, ResetArc,
    TakeArc,
};

type Follow = fn(OutputArc<u32>) -> OutputArc<u32>;
type Limit = fn(ResetArc<u32>) -> ResetArc<u32>;

const FOLLOWS: Follow = |arc| arc.at_least(5).at_most_as_many_as("cases");
const SAID: &str = r#"output arc "vans" of transition "Load" declares 5..as many as cases"#;
const REACH: &str =
    r#"arc "van" of transition "Load" reaches "Hold" and declares 5..as many as cases"#;
const WHY: &str =
    r#"and input arc "cases" takes at most 3: a least above its most, so no firing can keep to it"#;

/// `Load` takes the cases of `Shelf` along an arc of all with the most
/// `most` gives, and puts new tokens along an output arc that declares
/// `follows`.
fn loading(params: &[(&str, u32)], most: Limit, follows: Follow) -> Result<Net, BuildError> {
    built(params, |b, shelf, vans| {
        b.transition(
            "Load",
            (most(ResetArc::new(shelf)).named("cases"),),
            (follows(vans.named("vans")),),
            |cases: Vec<Lent<u32>>| (cases.iter().map(|case| **case).collect::<Vec<u32>>(),),
        );
    })
}

/// The same, passing on what it took.
fn passing(params: &[(&str, u32)], most: Limit, follows: Follow) -> Result<Net, BuildError> {
    built(params, |b, shelf, vans| {
        b.transition(
            "Load",
            (most(ResetArc::new(shelf)).named("cases"),),
            (follows(vans.named("vans").passing_on("cases")),),
            |cases: Vec<Lent<u32>>| {
                let cases: Vec<PassOn<u32>> = cases.into_iter().map(Lent::pass_on).collect();
                (cases,)
            },
        );
    })
}

fn built(
    params: &[(&str, u32)],
    declare: impl FnOnce(&mut NetBuilder, PlaceRef<u32>, PlaceRef<u32>),
) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let (shelf, vans) = (b.place::<u32>("Shelf"), b.place::<u32>("Vans"));
    b.seed(shelf, [1, 2, 3]);
    for &(name, value) in params {
        b.param(name, value);
    }
    declare(&mut b, shelf, vans);
    b.build()
}

/// `Load` takes at most what `most` gives from `Shelf`, and puts 5 or more of
/// them into the hold of a van.
fn filling(params: &[(&str, u32)], most: Limit) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let (shelf, yard) = (b.place::<u32>("Shelf"), b.place_nested::<Net>("Yard"));
    b.seed(yard, [van()]);
    for &(name, value) in params {
        b.param(name, value);
    }
    b.transition(
        "Load",
        (
            most(ResetArc::new(shelf)).named("cases"),
            TakeArc::new(yard)
                .reaching([Reach::new("Hold").at_least(5).at_most_as_many_as("cases")])
                .named("van"),
        ),
        (yard.named("back").passing_on("van"),),
        |_: Vec<Lent<u32>>, van: Lent<Net>| (van.pass_on(),),
    );
    b.build()
}

fn van() -> Net {
    let mut b = NetBuilder::new();
    let hold = b.place::<u32>("Hold");
    b.port(hold);
    b.build().expect("a van")
}

fn why(refused: Result<Net, BuildError>) -> String {
    match refused {
        Err(refused) => refused.to_string(),
        Ok(_) => panic!("the net was built"),
    }
}

#[test]
fn a_least_above_the_most_of_the_arc_of_all_it_follows_is_refused() {
    let refused = why(loading(&[], |arc| arc.at_most(3), FOLLOWS));
    assert_eq!(refused, format!("{SAID}, {WHY}"));
    loading(&[], |arc| arc.at_most(5), FOLLOWS).expect("5 of 5 can be met");
    loading(&[], |arc| arc, FOLLOWS).expect("5 of any number can be met");
}

#[test]
fn a_least_or_a_count_above_the_most_of_the_arc_of_all_it_passes_on_is_refused() {
    let exact = r#"output arc "vans" of transition "Load" declares 5"#;
    let cases: [(Follow, &str); 2] = [(|arc| arc.at_least(5), SAID), (|arc| arc.count(5), exact)];
    for (follows, said) in cases {
        let refused = why(passing(&[], |arc| arc.at_most(3), follows));
        assert_eq!(refused, format!("{said}, {WHY}"));
        passing(&[], |arc| arc.at_most(5), follows).expect("5 of 5 can be met");
    }
}

#[test]
fn a_reach_whose_least_is_above_the_most_of_the_arc_of_all_it_follows_is_refused() {
    let refused = why(filling(&[], |arc| arc.at_most(3)));
    assert_eq!(refused, format!("{REACH}, {WHY}"));
    filling(&[], |arc| arc.at_most(5)).expect("5 of 5 can be met");
}

#[test]
fn where_the_most_is_a_net_parameter_the_net_is_refused_when_it_is_built() {
    let most: Limit = |arc| arc.at_most(Parameter::named("load"));
    let refused = why(loading(&[("load", 3)], most, FOLLOWS));
    assert!(refused.contains(&format!("{SAID}, {WHY}")), "{refused}");
    let refused = loading(&[("load", 3)], most, FOLLOWS).err();
    assert!(
        matches!(refused, Some(BuildError::ArcLimitsRefused { .. })),
        "told with every other reason of a limit: {refused:?}"
    );
    let refused = passing(&[("load", 3)], most, |arc| arc.count(5));
    assert!(matches!(refused, Err(BuildError::ArcLimitsRefused { .. })));
    let refused = why(refused);
    let exact = r#"output arc "vans" of transition "Load" declares 5"#;
    assert_eq!(refused, format!("{exact}, {WHY}"));
}

#[test]
fn a_reach_is_judged_by_the_parameter_too() {
    let most: Limit = |arc| arc.at_most(Parameter::named("load"));
    let refused = filling(&[("load", 3)], most).unwrap_err();
    assert!(
        matches!(refused, BuildError::ArcLimitsRefused { .. }),
        "{refused:?}"
    );
    let refused = refused.to_string();
    assert!(refused.contains(&format!("{REACH}, {WHY}")), "{refused}");
}

#[test]
fn a_set_that_would_cause_it_is_refused_and_changes_nothing() {
    let most: Limit = |arc| arc.at_most(Parameter::named("load"));
    let mut net = loading(&[("load", 6)], most, FOLLOWS).expect("5 of 6 can be met");
    let refused = net.set_param("load", 3_u32).unwrap_err().to_string();
    assert_eq!(
        refused,
        format!(r#"parameter "load" is refused: {SAID}, {WHY}"#)
    );
    assert_eq!(net.param::<u32>("load").copied(), Some(6));
    net.set_param("load", 5_u32).expect("5 of 5 can be met");

    let mut net = passing(&[("load", 6)], most, |arc| arc.count(5)).expect("5 of 6 can be met");
    net.set_param("load", 3_u32).unwrap_err();

    let mut net = filling(&[("load", 6)], most).expect("5 of 6 can be met");
    let refused = net.set_param("load", 3_u32).unwrap_err().to_string();
    assert_eq!(
        refused,
        format!(r#"parameter "load" is refused: {REACH}, {WHY}"#)
    );
}

#[test]
fn a_parameter_that_holds_no_such_most_is_told_as_that_alone() {
    let most: Limit = |arc| arc.at_most(Parameter::named("load"));
    let refused = why(loading(&[("load", 0)], most, FOLLOWS));
    assert!(
        refused.contains("an at_most is a whole number, 1 or more"),
        "{refused}"
    );
    assert!(!refused.contains("keep to it"), "{refused}");
}
