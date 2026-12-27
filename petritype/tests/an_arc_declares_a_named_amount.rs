//! An arc that takes from a quantitative place, or puts into one, may name
//! its amount, `vat.take_named("extent")`: a binding function gives it, several
//! arcs of one transition may name one amount and then move the same, and each
//! may declare the least and the most that one firing moves through it. What may
//! not be is refused as the net is built, or as a parameter is set, with every
//! reason (`rules/quantitative-places.md` 40 and 41). A limit on an arc of a
//! fixed amount, one of another type and one written after the arc's name do not
//! compile (`tests/ui`).

use petritype::{
    AmountArc, BindingFunction, BuildError, Candidates, Guard, Lent, Level, NetBuilder, NetError,
    Parameter, Priority, ResetArc,
};

const VAT: &str = "input arc \"vat\" of transition \"Flow\" on place \"Vat\": ";
const PIPE: &str = "output arc \"pipe\" of transition \"Flow\" on place \"Pipe\": ";
const TAKES: &str = "more than the capacity 10 less the minimum 1: no firing could take it";

fn few() -> Parameter {
    Parameter::named("few")
}

fn load() -> Parameter {
    Parameter::named("load")
}

/// A binding function that gives the amount `extent`, whatever parameter `n` is.
macro_rules! gives {
    ($number:ty) => {
        BindingFunction::function("gives", ("n",), ("extent",), |_: &bool| {
            Some((1 as $number,))
        })
    };
}

/// The net of `Flow`, which moves the amount `extent` from `Vat`, which holds
/// 9, into `Pipe`, with the limits given.
macro_rules! flowing {
    ($number:ty, [$($take:tt)*], [$($put:tt)*]) => {
        flowing!($number, [$($take)*], [$($put)*], {})
    };
    ($number:ty, [$($take:tt)*], [$($put:tt)*], {$($param:ident: $value:expr),*}) => {
        flowing!($number, [$($take)*], [$($put)*], {$($param: $value),*}, capacity: 10, minimum: 1)
    };
    (
        $number:ty, [$($take:tt)*], [$($put:tt)*], {$($param:ident: $value:expr),*}
        $(, $limit:ident: $of_place:expr)+
    ) => {{
        let mut b = NetBuilder::new();
        b.param("n", true);
        let vat = b.quantitative_place::<$number>("Vat");
        b.seed_amount(vat, 9 as $number);
        $(b.$limit(vat, $of_place as $number);)+
        let pipe = b.quantitative_place::<$number>("Pipe");
        $(b.param(stringify!($param), $value);)*
        b.transition_no_function("Flow")
            .amount_arc(vat.take_named("extent")$($take)*.named("vat"))
            .amount_arc(pipe.put_named("extent")$($put)*.named("pipe"))
            .binding_function(gives!($number));
        b.build()
    }};
}

/// What building it is refused with.
macro_rules! refusal {
    ($($net:tt)*) => {{
        let Err(refused) = flowing!($($net)*) else {
            panic!("the net was built")
        };
        assert!(matches!(refused, BuildError::AmountArcsRefused { .. }), "{refused:?}");
        refused.to_string()
    }};
}

fn vat(words: &str) -> String {
    format!("{VAT}{words}")
}

// ----- the limits -----------------------------------------------------------------

#[test]
fn an_arc_names_its_amount_and_declares_a_least_and_a_most_each_a_number_or_a_net_parameter() {
    flowing!(i64, [], []).unwrap();
    flowing!(i64, [.at_least(1).at_most(5)], []).unwrap();
    flowing!(f64, [], [.at_least(0.0).at_most(5.0)]).unwrap();
    flowing!(f64, [.at_least(0.5)], [.at_most(0.5)]).unwrap();
    flowing!(i64, [.at_most(9)], []).unwrap();
    flowing!(i64, [.at_least(few()).at_most(load())], [.at_least(1)], {few: 0_i64, load: 4_i64})
        .unwrap();
    flowing!(f64, [.at_most(load())], [.at_least(few())], {few: 1.5, load: 1.5}).unwrap();
}

#[test]
fn limits_no_firing_could_meet_are_refused_telling_every_reason() {
    let words = format!("the at_most is 10, {TAKES}");
    assert_eq!(refusal!(i64, [.at_most(10)], []), vat(&words));
    let words = format!("the at_least is 10, {TAKES}");
    assert_eq!(refusal!(i64, [.at_least(10)], []), vat(&words));
    assert_eq!(
        refusal!(i64, [.at_most(0)], []),
        vat("the at_most is 0: an arc's most is above 0")
    );
    assert_eq!(
        refusal!(i64, [.at_least(-1)], []),
        vat("the at_least is -1: an arc takes 0 or more")
    );
    assert_eq!(
        refusal!(i64, [], [.at_least(-1)]),
        format!("{PIPE}the at_least is -1: an arc puts 0 or more")
    );
    assert_eq!(
        refusal!(f64, [.at_least(f64::NAN).at_most(-0.5)], []),
        format!(
            "{VAT}the at_least is nan: a real number is finite; also, {VAT}the at_most is -0.5: an \
             arc's most is above 0"
        )
    );
    assert_eq!(
        refusal!(i64, [.at_least(12).at_most(5)], []),
        vat("the at_least is 12, above the at_most 5")
    );
    assert_eq!(
        refusal!(i64, [.at_least(3).at_most(2)], []),
        vat("the at_least is 3, above the at_most 2")
    );
    assert_eq!(
        refusal!(i64, [.at_least(few()).at_most(2)], [], {few: 3_i64}),
        vat("the at_least from parameter \"few\" is 3, above the at_most 2")
    );
    let words = format!("the at_most from parameter \"load\" is 10, {TAKES}");
    assert_eq!(
        refusal!(i64, [.at_most(load())], [], {load: 10_i64}),
        vat(&words)
    );
    assert_eq!(
        refusal!(i64, [.at_most(load())], [], {load: 2.5}),
        vat(
            "the at_most from parameter \"load\" is of type `f64`, and the place holds a whole \
             number: a limit there is an `i64`"
        )
    );
    assert_eq!(
        refusal!(i64, [.at_least(few()).at_most(load())], []),
        format!(
            "{VAT}the at_least is read from parameter \"few\", which is no parameter of the net; \
             also, {VAT}the at_most is read from parameter \"load\", which is no parameter of the \
             net"
        )
    );
}

#[test]
fn a_most_the_place_could_never_hold_is_refused_of_an_arc_that_puts() {
    let mut b = NetBuilder::new();
    b.param("n", true);
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 9);
    b.capacity(vat, 10);
    b.minimum(vat, 1);
    b.transition_no_function("Fill")
        .amount_arc(vat.put_named("extent").at_most(10).named("vat"))
        .binding_function(gives!(i64));
    assert_eq!(
        b.build().unwrap_err().to_string(),
        "output arc \"vat\" of transition \"Fill\" on place \"Vat\": the at_most is 10, more than \
         the capacity 10 less the minimum 1: it would fit only while the place stands below its \
         minimum"
    );
}

#[test]
fn the_most_is_more_than_the_tolerance() {
    assert_eq!(
        refusal!(f64, [.at_most(0.1)], [], {}, tolerance: 0.1),
        vat(
            "the at_most 0.1 is no more than the tolerance 0.1 of quantitative place \"Vat\", and \
             so is nothing there"
        )
    );
}

// ----- several arcs that name one amount ------------------------------------------

fn together(least: i64, most: i64) -> String {
    format!(
        "transition \"Flow\" moves the amount \"extent\" along input arc \"vat\", with an at_least \
         of {least}, and output arc \"pipe\", with an at_most of {most}, so nothing could ever move"
    )
}

#[test]
fn a_net_in_which_the_limits_of_the_arcs_that_share_an_amount_cannot_all_be_met_is_refused() {
    assert_eq!(refusal!(i64, [.at_least(3)], [.at_most(2)]), together(3, 2));
    assert_eq!(
        refusal!(i64, [.at_least(few())], [.at_most(load())], {few: 3_i64, load: 2_i64}),
        together(3, 2)
    );
    assert_eq!(
        refusal!(f64, [.at_most(1.5)], [.at_least(2.0)]),
        "transition \"Flow\" moves the amount \"extent\" along output arc \"pipe\", with an \
         at_least of 2.0, and input arc \"vat\", with an at_most of 1.5, so nothing could ever move"
    );
    flowing!(i64, [.at_least(2)], [.at_most(2)]).unwrap();
}

/// The net of `Flow`, which moves `extent` from `Vat` into `Pipe` and `Drain`,
/// with the limits given.
macro_rules! into_two {
    ([$($take:tt)*], [$($pipe:tt)*], [$($drain:tt)*]) => {{
        let mut b = NetBuilder::new();
        b.param("n", true);
        b.param("few", 2_i64);
        let vat = b.quantitative_place::<i64>("Vat");
        let pipe = b.quantitative_place::<i64>("Pipe");
        let drain = b.quantitative_place::<i64>("Drain");
        b.transition_no_function("Flow")
            .amount_arc(vat.take_named("extent")$($take)*.named("vat"))
            .amount_arc(pipe.put_named("extent")$($pipe)*.named("pipe"))
            .amount_arc(drain.put_named("extent")$($drain)*.named("drain"))
            .binding_function(gives!(i64));
        b.build()
    }};
}

#[test]
fn of_several_arcs_the_largest_least_and_the_smallest_most_are_told() {
    let built = into_two!([.at_least(3).at_most(9)], [.at_least(5).at_most(6)], [.at_most(4)]);
    assert_eq!(
        built.unwrap_err().to_string(),
        "transition \"Flow\" moves the amount \"extent\" along output arc \"pipe\", with an \
         at_least of 5, and output arc \"drain\", with an at_most of 4, so nothing could ever move"
    );
}

#[test]
fn one_amount_is_of_one_kind() {
    let mut b = NetBuilder::new();
    b.param("n", true);
    let vat = b.quantitative_place::<i64>("Vat");
    let pipe = b.quantitative_place::<f64>("Pipe");
    // Limits of two kinds are not compared.
    b.transition_no_function("Flow")
        .amount_arc(vat.take_named("extent").at_least(3).named("vat"))
        .amount_arc(pipe.put_named("extent").at_most(2.0).named("pipe"))
        .binding_function(gives!(i64));
    assert_eq!(
        b.build().unwrap_err().to_string(),
        "transition \"Flow\" moves the amount \"extent\" along input arc \"vat\", at a place of \
         whole numbers, and output arc \"pipe\", at a place of real numbers: one amount is of one \
         kind"
    );
}

/// An arc whose own limits are none is told of alone.
#[test]
fn an_arc_whose_own_limits_are_none_is_judged_beside_no_other() {
    assert_eq!(
        refusal!(i64, [.at_least(6).at_most(5)], [.at_most(4)]),
        vat("the at_least is 6, above the at_most 5")
    );
    let built = into_two!([.at_least(6).at_most(5)], [.at_least(3)], [.at_most(2)]);
    assert_eq!(
        built.unwrap_err().to_string(),
        vat("the at_least is 6, above the at_most 5")
    );
}

// ----- a set ----------------------------------------------------------------------

#[test]
fn a_set_that_would_cause_any_of_these_is_refused_at_once() {
    let built = flowing!(
        i64, [.at_least(few())], [.at_most(load())], {few: 2_i64, load: 4_i64}
    );
    let mut net = built.unwrap();
    for (name, value, why) in [
        ("few", 5_i64, together(5, 4)),
        ("load", 1, together(2, 1)),
        (
            "few",
            -1,
            vat("the at_least from parameter \"few\" is -1: an arc takes 0 or more"),
        ),
        (
            "load",
            0,
            format!("{PIPE}the at_most from parameter \"load\" is 0: an arc's most is above 0"),
        ),
    ] {
        let refused = net.set_param(name, value).unwrap_err();
        assert!(matches!(refused, NetError::ParamBreaksLimits { .. }));
        assert_eq!(
            refused.to_string(),
            format!("parameter {name:?} is refused: {why}")
        );
        let stand = (net.param::<i64>("few"), net.param::<i64>("load"));
        assert_eq!(stand, (Some(&2), Some(&4)));
    }
    net.set_param("load", 5_i64).unwrap();
    net.set_param("few", 5_i64).unwrap();
}

#[test]
fn a_set_of_a_most_above_what_the_place_holds_is_refused() {
    let mut net = flowing!(i64, [.at_most(load())], [], {load: 4_i64}).unwrap();
    assert_eq!(
        net.set_param("load", 10_i64).unwrap_err().to_string(),
        format!(
            "parameter \"load\" is refused: {VAT}the at_most from parameter \"load\" is 10, {TAKES}"
        )
    );
    net.set_param("load", 9_i64).unwrap();
}

#[test]
fn a_set_that_leaves_an_arc_no_limits_of_its_own_says_that_alone() {
    let built = flowing!(i64, [.at_least(few()).at_most(5)], [.at_most(4)], {few: 2_i64});
    assert_eq!(
        built
            .unwrap()
            .set_param("few", 6_i64)
            .unwrap_err()
            .to_string(),
        format!(
            "parameter \"few\" is refused: {VAT}the at_least from parameter \"few\" is 6, above \
             the at_most 5"
        )
    );
    let built = into_two!([.at_least(few()).at_most(5)], [.at_least(few())], [.at_most(4)]);
    let refused = built.unwrap().set_param("few", 6_i64).unwrap_err();
    assert_eq!(
        refused.to_string(),
        format!(
            "parameter \"few\" is refused: {VAT}the at_least from parameter \"few\" is 6, above \
             the at_most 5"
        )
    );
}

/// The point the owner has not decided: a least that is a parameter may be set
/// again to one that fits.
#[test]
fn a_least_that_is_a_net_parameter_is_not_compared_with_what_the_place_holds() {
    let mut net = flowing!(i64, [.at_least(few())], [], {few: 10_i64}).unwrap();
    net.set_param("few", 40_i64).unwrap();
}

// ----- who gives it ---------------------------------------------------------------

/// `Flow` beside an arc of all orders, with the binding function given.
fn given_by(binding: Option<BindingFunction>) -> String {
    let mut b = NetBuilder::new();
    b.param("n", true);
    let vat = b.quantitative_place::<i64>("Vat");
    let pipe = b.quantitative_place::<i64>("Pipe");
    let orders = b.place::<u32>("Orders");
    let mut flow = b.transition(
        "Flow",
        (ResetArc::new(orders).named("orders"),),
        (),
        |_: Vec<Lent<u32>>| (),
    );
    flow.amount_arc(vat.take_named("extent").named("vat"))
        .amount_arc(pipe.put_named("extent").named("pipe"));
    if let Some(binding) = binding {
        flow.binding_function(binding);
    }
    b.build().unwrap_err().to_string()
}

#[test]
fn a_named_amount_no_binding_function_gives_is_refused() {
    let said = "transition \"Flow\" names the amount \"extent\", along input arc \"vat\" and output \
                arc \"pipe\"";
    assert_eq!(
        given_by(None),
        format!(
            "{said}, and has no binding function to give it: declare one, \
             BindingFunction::function(name, asks, gives, f), whose answer gives it by name"
        )
    );
    for (made, name) in [
        (BindingFunction::declaration_order(&[]), "declaration_order"),
        (BindingFunction::even_shares(&["orders"]), "even_shares"),
        (
            BindingFunction::as_much_as_fits("orders"),
            "as_much_as_fits",
        ),
    ] {
        assert_eq!(
            given_by(Some(made)),
            format!(
                "{said}, and its binding function {name:?} gives no such amount: it decides arcs \
                 that take all tokens"
            )
        );
    }
    // A designer's says as it is made what it gives.
    let other = BindingFunction::function("other", ("n",), (), |_: &bool| Some(()));
    assert_eq!(
        given_by(Some(other)),
        format!(
            "{said}, and its binding function \"other\" gives no such amount: it answers each \
             amount its transition's arcs name, an `i64` or an `f64`, named among what it \
             gives"
        )
    );
}

// ----- its name -------------------------------------------------------------------

/// What a net is refused with whose `Flow` names the amount `amount`.
fn naming(amount: &str) -> String {
    let mut b = NetBuilder::new();
    b.param("n", true);
    let vat = b.quantitative_place::<i64>("Vat");
    b.param("few", 2_i64);
    b.transition_no_function("Flow")
        .amount_arc(vat.take_named(amount).named("vat"))
        .binding_function(BindingFunction::function(
            "gives",
            ("n",),
            (amount,),
            |_: &bool| Some((1_i64,)),
        ));
    b.build().unwrap_err().to_string()
}

#[test]
fn an_amount_s_name_is_no_other_argument_s() {
    let otherwise = "a function is handed one argument by that name. Name one of them otherwise";
    assert_eq!(
        naming("vat"),
        format!(
            "transition \"Flow\" names an amount \"vat\" as its input arc \"vat\" is named: \
             {otherwise}"
        )
    );
    assert_eq!(
        naming("few"),
        format!(
            "transition \"Flow\" names an amount \"few\" as the net parameter \"few\" is named: \
             {otherwise}"
        )
    );
    assert_eq!(
        naming("firing"),
        format!(
            "transition \"Flow\" names an amount \"firing\" as the argument by which a transition \
             function asks for its firing is named: {otherwise}"
        )
    );
    for none in ["any", "all", ""] {
        assert_eq!(
            naming(none),
            vat(&format!(
                "the amount is {none:?}, which names none: declare a number, or a name, such as \
                 \"extent\", which a binding function gives"
            ))
        );
    }
}

// ----- what a binding function gives ----------------------------------------------

/// What a net is refused with whose `Flow` moves `x` from `Vat`, of whole
/// numbers, by the binding function given.
fn answering(binding: BindingFunction) -> String {
    let mut b = NetBuilder::new();
    b.param("n", true);
    let vat = b.quantitative_place::<i64>("Vat");
    b.transition_no_function("Flow")
        .amount_arc(vat.take_named("x").named("vat"))
        .binding_function(binding);
    b.build().unwrap_err().to_string()
}

#[test]
fn it_gives_a_number_of_the_place_s_type() {
    let real = BindingFunction::function("real", ("n",), ("x",), |_: &bool| Some((1.0,)));
    assert_eq!(
        answering(real),
        "transition \"Flow\" moves the amount \"x\" along input arc \"vat\", at a place of whole \
         numbers, and its binding function \"real\" answers an `f64` for it: answer an `i64`"
    );
}

#[test]
fn it_gives_each_amount_once_and_no_name_that_is_none() {
    let twice = |_: &bool| Some((1_i64, 2_i64));
    let twice = BindingFunction::function("twice", ("n",), ("x", "x"), twice);
    assert_eq!(
        answering(twice),
        "the binding function \"twice\" of transition \"Flow\" gives \"x\" twice"
    );
    let more = |_: &bool| Some((1_i64, 2_i64));
    let more = BindingFunction::function("more", ("n",), ("x", "y"), more);
    assert_eq!(
        answering(more),
        "the binding function \"more\" of transition \"Flow\" gives \"y\", which is no arc it decides and no amount of its \
         transition; it gives the tokens of each arc it asks for as Candidates and the amounts its \
         transition's arcs name, and nothing else. The arcs it decides: none. The amounts it \
         gives: \"x\""
    );
}

// ----- what a binding function may ask for ----------------------------------------

/// What `Flow`, of reals, is refused with beside this binding function.
macro_rules! asking {
    ($asks:expr, $f:expr) => {
        asking!($asks, $f, |_, _| {})
    };
    ($asks:expr, $f:expr, $more:expr) => {{
        let mut b = NetBuilder::new();
        b.param("n", true);
        let vat = b.quantitative_place::<f64>("Vat");
        let pipe = b.quantitative_place::<f64>("Pipe");
        let more: fn(
            &mut petritype::TransitionBuilder<'_, petritype::NoFunction>,
            petritype::QuantityRef<f64>,
        ) = $more;
        let mut flow = b.transition_no_function("Flow");
        flow.amount_arc(vat.take_named("extent").named("vat"))
            .amount_arc(pipe.put_named("extent").named("pipe"))
            .binding_function(BindingFunction::function("asks", $asks, ("extent",), $f));
        more(&mut flow, vat);
        b.build().map(|_| ()).map_err(|refused| refused.to_string())
    }};
}

const ASKS: &str = "the binding function \"asks\" of its transition asks for";

#[test]
fn it_is_handed_an_arc_there_as_an_amount_arc_of_the_place_s_type() {
    let right = |_: &AmountArc<f64>, _: &AmountArc<f64>, _: &bool| Some((1.0,));
    assert_eq!(asking!(("vat", "pipe", "n"), right), Ok(()));
    let level = |_: &Level<f64>| Some((1.0,));
    assert_eq!(
        asking!(("vat",), level),
        Err(format!(
            "{VAT}{ASKS} it as `&Level<f64>`, and the place holds a real number: take it as \
             `&AmountArc<f64>`"
        ))
    );
    let whole = |_: &AmountArc<i64>| Some((1.0,));
    assert_eq!(
        asking!(("pipe",), whole),
        Err(format!(
            "{PIPE}{ASKS} it as `&AmountArc<i64>`, and the place holds a real number: take it as \
             `&AmountArc<f64>`"
        ))
    );
}

#[test]
fn it_is_handed_no_candidates_there() {
    fn picks(_: Candidates<'_, f64>) -> Option<(f64,)> {
        None
    }
    assert_eq!(
        asking!(("vat",), picks),
        Err(format!(
            "{VAT}{ASKS} it as Candidates, and an amount has no tokens to choose among: take it as \
             `&AmountArc<f64>`"
        ))
    );
}

#[test]
fn it_is_not_handed_the_amount_it_gives() {
    let itself = |_: &f64| Some((1.0,));
    assert_eq!(
        asking!(("extent",), itself),
        Err(
            "the binding function \"asks\" of transition \"Flow\" asks for \"extent\", an amount it \
             gives: it answers it by that name, and is handed the arcs that move it"
                .to_owned()
        )
    );
}

#[test]
fn it_is_handed_no_survey_that_its_own_answer_changes() {
    let look = |_: &AmountArc<f64>| Some((1.0,));
    assert_eq!(
        asking!(("rest",), look, |flow, vat: petritype::QuantityRef<f64>| {
            flow.amount_arc(vat.survey().named("rest"));
        }),
        Err(format!(
            "input arc \"rest\" of transition \"Flow\" on place \"Vat\": {ASKS} it, a survey arc, \
             where input arc \"vat\" takes the amount \"extent\": the survey hands what the firing's \
             take leaves, and so what the function's own answer leaves, which it cannot be handed \
             before it answers"
        ))
    );
}

#[test]
fn an_output_arc_and_a_net_parameter_of_one_name_could_be_handed_either() {
    let mut b = NetBuilder::new();
    b.param("pipe", 1.0);
    let pipe = b.quantitative_place::<f64>("Pipe");
    b.transition_no_function("Flow")
        .amount_arc(pipe.put_named("extent").named("pipe"))
        .binding_function(BindingFunction::function(
            "asks",
            ("pipe",),
            ("extent",),
            |_: &AmountArc<f64>| Some((1.0,)),
        ));
    assert_eq!(
        b.build().unwrap_err().to_string(),
        format!(
            "{PIPE}{ASKS} \"pipe\", which names a parameter of the net too, so it could be handed \
             either: name the arc or the parameter otherwise"
        )
    );
}

#[test]
fn a_guard_and_a_priority_ask_for_a_named_amount_as_its_number() {
    let build = |guard: Guard| {
        let mut b = NetBuilder::new();
        b.param("n", true);
        let vat = b.quantitative_place::<f64>("Vat");
        b.transition_no_function("Flow")
            .amount_arc(vat.take_named("extent").named("vat"))
            .binding_function(gives!(f64))
            .priority(Priority::function("most", ("extent",), |extent: &f64| {
                *extent
            }))
            .guard(guard);
        b.build().map(|_| ()).map_err(|refused| refused.to_string())
    };
    assert_eq!(
        build(Guard::function("some", ("extent",), |_: &f64| true)),
        Ok(())
    );
    let refused = build(Guard::function("some", ("extent",), |_: &i64| true)).unwrap_err();
    assert!(refused.contains("\"extent\""), "{refused}");
    assert!(refused.contains("f64"), "{refused}");
}
