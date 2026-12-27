//! An arc that takes from a quantitative place, or puts into one, may name
//! its amount, `vat.take_named("extent")`: a binding function gives it, several
//! arcs of one transition may name one amount and then move the same, and each
//! may declare the least and the most that one firing moves through it. What may
//! not be is refused as the net is built, with every reason (`rules/quantitative-places.md` 40 and 41). A limit on an arc of a
//! fixed amount, one of another type and one written after the arc's name do not
//! compile (`tests/ui`).

use petritype::{BindingFunction, BuildError, Lent, NetBuilder, Parameter, ResetArc};

const VAT: &str = "input arc \"vat\" of transition \"Flow\" on place \"Vat\": ";
const PIPE: &str = "output arc \"pipe\" of transition \"Flow\" on place \"Pipe\": ";
const TAKES: &str = "more than the capacity 10 less the minimum 1: no firing could take it";

const NOT_YET: &str = "transition \"Flow\" names the amount \"extent\", and an amount that a \
                       binding function gives is not built yet";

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
    assert_eq!(refusal!(i64, [], []), NOT_YET);
    assert_eq!(refusal!(i64, [.at_least(1).at_most(5)], []), NOT_YET);
    assert_eq!(refusal!(f64, [], [.at_least(0.0).at_most(5.0)]), NOT_YET);
    assert_eq!(refusal!(f64, [.at_least(0.5)], [.at_most(0.5)]), NOT_YET);
    assert_eq!(refusal!(i64, [.at_most(9)], []), NOT_YET);
    assert_eq!(
        refusal!(i64, [.at_least(few()).at_most(load())], [.at_least(1)], {few: 0_i64, load: 4_i64}),
        NOT_YET
    );
    assert_eq!(
        refusal!(f64, [.at_most(load())], [.at_least(few())], {few: 1.5, load: 1.5}),
        NOT_YET
    );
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
    assert_eq!(refusal!(i64, [.at_least(2)], [.at_most(2)]), NOT_YET);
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
