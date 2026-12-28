//! What an output arc that leaves its amount to the transition function may
//! declare, judged as the net is built with every reason at once: a least, 0
//! unless given, and a most, within the limits of its place. A limit of
//! another type, an arc with no most and a function that gives no number do
//! not compile (`tests/ui`).

use petritype::{
    BindingFunction, BuildError, Lent, Level, Net, NetBuilder, Placement, PlacementFunction,
    TakeArc,
};

/// What building the net is refused with.
fn refusal(built: Result<Net, BuildError>) -> String {
    built.expect_err("it is refused").to_string()
}

/// What an arc of these limits is refused with at a `Vat` of `$number`, which
/// declares each `$limit`; `None` where it is built.
macro_rules! at_vat {
    ($number:ty, ($($limit:ident: $value:expr),*), $($call:ident($($bound:expr)?)).+) => {{
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<$number>("Vat");
        $(b.$limit(vat, $value);)*
        b.transition("Pour", (), (vat.put_by_function().$($call($($bound)?)).+.named("mix"),), || (None::<$number>,));
        b.build().err().map(|refused| {
            let before = "output arc \"mix\" of transition \"Pour\" on place \"Vat\": ";
            let said = refused.to_string();
            said.strip_prefix(before).expect("it names the arc").to_owned()
        })
    }};
}

#[test]
fn a_least_and_a_most_within_the_limits_are_declared() {
    let built = [
        at_vat!(i64, (minimum: 1, capacity: 6), at_most(5)),
        at_vat!(i64, (minimum: 1, capacity: 6), at_least(5).at_most(5)),
        at_vat!(i64, (minimum: 1, capacity: 6), at_most(1).at_least(0)),
        at_vat!(f64, (minimum: 1.0, capacity: 6.0), at_most(0.25)),
        at_vat!(f64, (minimum: 1.0, capacity: 6.0), at_least(1.0).at_most(1.5)),
        at_vat!(i64, (), at_most_any()),
        at_vat!(f64, (), at_least(0.5).at_most_any()),
        at_vat!(f64, (), at_most(1e300)),
        at_vat!(f64, (absolute_tolerance: 0.1), at_least(0.05).at_most(0.11)),
        at_vat!(i64, (minimum: -5, capacity: 2), at_most(7)),
    ];
    assert_eq!(built, [const { None }; 10]);
}

#[test]
fn what_no_firing_could_put_is_refused() {
    let never = "it would fit only while the place stands below its minimum";
    let refused = [
        (
            at_vat!(i64, (minimum: 1, capacity: 6), at_most(6)),
            format!("the at_most is 6, more than the capacity 6 less the minimum 1: {never}"),
        ),
        (
            at_vat!(i64, (capacity: 6), at_most_any()),
            "the at_most is \"any\", and the place has a capacity of 6: a firing keeps room for the \
             most its transition function may give, so declare a number"
                .to_owned(),
        ),
        (
            at_vat!(f64, (), at_most(0.0)),
            "the at_most is 0.0: an arc's most is above 0".to_owned(),
        ),
        (
            at_vat!(f64, (), at_most(-0.5)),
            "the at_most is -0.5: an arc's most is above 0".to_owned(),
        ),
        (
            at_vat!(f64, (), at_most(f64::INFINITY)),
            "the at_most is inf: a real number is finite".to_owned(),
        ),
        (
            at_vat!(f64, (), at_least(-0.5).at_most(1.0)),
            "the at_least is -0.5: an arc puts 0 or more".to_owned(),
        ),
        (
            at_vat!(f64, (), at_least(f64::NAN).at_most_any()),
            "the at_least is nan: a real number is finite".to_owned(),
        ),
        (
            at_vat!(f64, (), at_least(1.5).at_most(1.0)),
            "the at_least is 1.5, above the at_most 1.0".to_owned(),
        ),
        // The two are compared only where each alone is sound.
        (
            at_vat!(f64, (minimum: 1.0, capacity: 6.0), at_least(8.5).at_most(7.5)),
            format!("the at_most is 7.5, more than the capacity 6.0 less the minimum 1.0: {never}"),
        ),
        // Each reason is told, the least's first.
        (
            at_vat!(i64, (minimum: 1, capacity: 6), at_least(-1).at_most(7)),
            format!(
                "the at_least is -1: an arc puts 0 or more; also, output arc \"mix\" of transition \
                 \"Pour\" on place \"Vat\": the at_most is 7, more than the capacity 6 less the \
                 minimum 1: {never}"
            ),
        ),
        (
            at_vat!(f64, (absolute_tolerance: 0.1), at_most(0.1)),
            "the at_most 0.1 is no more than the absolute tolerance 0.1 of quantitative place \"Vat\", and \
             so is nothing there"
                .to_owned(),
        ),
    ];
    let unlike = refused
        .into_iter()
        .filter(|(said, words)| said.as_ref() != Some(words));
    let unlike: Vec<_> = unlike.collect();
    assert!(unlike.is_empty(), "{unlike:#?}");
}

#[test]
fn one_such_arc_and_one_of_a_fixed_amount_do_not_share_a_place() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    let mix = vat.put_by_function().at_most(1).named("mix");
    b.transition("Pour", (), (mix,), || (1,))
        .amount_arc(vat.put(1).named("more"));
    assert_eq!(
        refusal(b.build()),
        "transition \"Pour\" has 2 arcs that put into place \"Vat\", \"mix\", \"more\": one \
         transition has one such arc there, of the whole amount"
    );
}

#[test]
fn a_placement_function_beside_it_is_refused() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    let slips = b.place::<String>("Slips");
    b.transition(
        "Pour",
        (),
        (
            vat.put_by_function().at_most(1).named("mix"),
            slips.named("slip"),
        ),
        (|| 1_i64).placement_function("order", |_: i64| Placement::new()),
    );
    assert_eq!(
        refusal(b.build()),
        "output arc \"mix\" of transition \"Pour\" on place \"Vat\": its transition has the \
         placement function \"order\", which answers tokens and no amount: declare a number, or no \
         placement function"
    );
}

/// An arc of tokens is still judged by the type of its own position.
#[test]
fn an_arc_of_tokens_after_it_is_judged_by_what_the_function_gives_for_it() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    let slips = b.place::<u32>("Slips");
    let mix = vat.put_by_function().at_most(1).named("mix");
    b.transition("Pour", (), (mix, slips.named("slip")), || {
        (1, Vec::<u32>::new())
    });
    let said = refusal(b.build());
    let slip = "output arc \"slip\" of transition \"Pour\" carries exactly 1 token, and the \
                transition function's type gives any number of tokens";
    assert!(said.starts_with(slip), "{said}");
}

#[test]
fn two_output_arcs_of_one_name_are_refused_also_where_one_leaves_its_amount() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    let slips = b.place::<u32>("Slips");
    let mix = vat.put_by_function().at_most(1).named("mix");
    b.transition("Pour", (), (mix, slips.named("mix")), || (1, 2));
    assert!(matches!(
        b.build(),
        Err(BuildError::DuplicateArcName { direction: "output", name, .. }) if name == "mix"
    ));
}

#[test]
fn a_binding_function_of_another_shape_and_a_batch_are_refused() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    let mix = || vat.put_by_function().at_most(1).named("mix");
    b.transition("Pour", (), (mix(),), || (1,))
        .binding_function(BindingFunction::function(
            "share",
            ("mix",),
            (),
            |_: &Level<i64>| Some(()),
        ));
    assert!(refusal(b.build()).ends_with(
        "the binding function \"share\" of its transition asks for it as `&Level<i64>`, and the \
         place holds a whole number: take it as `&AmountArc<i64>`"
    ));
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    let orders = b.place::<u32>("Orders");
    b.transition(
        "Pour",
        (TakeArc::new(orders).list_of(1).named("orders"),),
        (vat.put_by_function().at_most(1).named("mix"),),
        |_: Vec<Lent<u32>>| (1,),
    )
    .batch();
    assert_eq!(
        refusal(b.build()),
        "output arc \"mix\" of transition \"Pour\" on place \"Vat\": it leaves its amount to the \
         transition function, and a batch transition moves fixed amounts, each multiplied by its \
         times: declare a number, put(2)"
    );
}
