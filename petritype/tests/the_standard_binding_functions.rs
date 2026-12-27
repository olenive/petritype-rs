//! The three standard binding functions (`rules/enabling.md` 22, 23): each
//! chooses among the free tokens of the arcs of all it decides, oldest
//! first, and never waits for one in use; the engine works its answer out,
//! judges it as a designer's, and it always fits.
//!
//! - `BindingFunction::as_much_as_fits(arc)`,
//!   decides one arc of all: the most that fits there, within the arc's own
//!   limits, and nothing can move below its least.
//! - `BindingFunction::declaration_order(arcs)`: in declaration order each
//!   takes as much as fits, leaving the later ones their leasts.
//! - `BindingFunction::even_shares(arcs)`: each first gets its least, then
//!   one token at a time in declaration order to each arc that can take
//!   more.
//!
//! The last two decide the arcs of all named, every one of the
//! transition's where none is named. Worked example 1 of the rules is here:
//! `Merge` passes on all of `A` (a1 to a3) and all of `B` (b1 to b4), at
//! least 1 of each, into `C`, whose capacity is 5.

use petritype::control::Value;
use petritype::{
    BindingFunction, BindingFunctionRefusal, BuildError, Event, Filter, InhibitorArc, Lent, Net,
    NetBuilder, NetError, NotEnabledReason, Parameter, PlaceRef, ReadArc, ResetArc, SurveyArc,
    TakeArc, TransitionBuilder, TransitionId, TransitionStatus,
};

/// The values a place holds, oldest first.
fn values<T: Clone + 'static>(net: &Net, place: PlaceRef<T>) -> Vec<T> {
    net.tokens(place.id())
        .map(|(id, _)| net.token::<T>(place.id(), id).unwrap().clone())
        .collect()
}

fn status(net: &Net, transition: TransitionId) -> TransitionStatus {
    net.transition_status(transition)
        .expect("a transition of the net")
}

fn strings(tokens: &[&str]) -> Vec<String> {
    tokens.iter().map(|&token| token.to_owned()).collect()
}

/// What a place's limit holds a transition back by: the limit, the arc and
/// the place, by name.
fn held(told: &TransitionStatus) -> Option<(&'static str, String, String)> {
    match told.held_back.clone()? {
        NotEnabledReason::KeepsMinimum { arc, name, .. } => Some(("minimum", arc, name)),
        NotEnabledReason::NoRoom { arc, name, .. } => Some(("room", arc, name)),
        other => panic!("held back by {other:?}"),
    }
}

struct Merging {
    net: Net,
    merge: TransitionId,
    a: PlaceRef<String>,
    b: PlaceRef<String>,
    c: PlaceRef<String>,
}

/// `A` holds a1 a2 a3, `B` b1 to b4, `C` has capacity 5 and holds
/// `c_holds`; `Merge` takes all from each, at least 1, `b` first
/// where `b_first`, and passes them on into `C`, `a`'s along `from_a` and
/// `b`'s along `from_b`, deciding by `binding`. The net has the parameters
/// `params`.
fn merging(
    binding: impl Into<BindingFunction>,
    c_holds: &[&str],
    b_first: bool,
    params: &[(&str, u32)],
) -> Merging {
    merging_within(|a| a.at_least(1), binding, c_holds, b_first, params)
}

/// [`merging`], `a` taking within the limits `a_limits` declares.
fn merging_within(
    a_limits: impl Fn(ResetArc<String>) -> ResetArc<String>,
    binding: impl Into<BindingFunction>,
    c_holds: &[&str],
    b_first: bool,
    params: &[(&str, u32)],
) -> Merging {
    let mut b = NetBuilder::new();
    let a = b.place::<String>("A");
    let bb = b.place::<String>("B");
    let c = b.place::<String>("C");
    b.capacity(c, 5);
    for &(name, value) in params {
        b.param(name, value);
    }
    b.seed(a, ["a1", "a2", "a3"].map(String::from));
    b.seed(bb, ["b1", "b2", "b3", "b4"].map(String::from));
    b.seed(c, c_holds.iter().map(|&token| token.to_owned()));
    let pass =
        |tokens: Vec<Lent<String>>| tokens.into_iter().map(Lent::pass_on).collect::<Vec<_>>();
    let outputs = (
        c.named("from_a").passing_on("a"),
        c.named("from_b").passing_on("b"),
    );
    let mut merge = if b_first {
        b.transition(
            "Merge",
            (
                ResetArc::new(bb).at_least(1).named("b"),
                a_limits(ResetArc::new(a)).named("a"),
            ),
            outputs,
            move |b: Vec<Lent<String>>, a: Vec<Lent<String>>| (pass(a), pass(b)),
        )
    } else {
        b.transition(
            "Merge",
            (
                a_limits(ResetArc::new(a)).named("a"),
                ResetArc::new(bb).at_least(1).named("b"),
            ),
            outputs,
            move |a: Vec<Lent<String>>, b: Vec<Lent<String>>| (pass(a), pass(b)),
        )
    };
    merge.inline().binding_function(binding);
    let merge = merge.id();
    let mut net = b.build().expect("the net builds");
    net.record_events(true);
    Merging {
        net,
        merge,
        a,
        b: bb,
        c,
    }
}

// ----- Worked example 1 ------------------------------------------------------------

#[test]
fn declaration_order_a_takes_three_leaving_b_its_least_then_b_takes_two() {
    let mut m = merging(BindingFunction::declaration_order(&[]), &[], false, &[]);
    m.net.fire(None).expect("Merge fires");
    assert_eq!(values(&m.net, m.a), Vec::<String>::new());
    assert_eq!(values(&m.net, m.b), strings(&["b3", "b4"]));
    assert_eq!(
        values(&m.net, m.c),
        strings(&["a1", "a2", "a3", "b1", "b2"])
    );
    assert!(!status(&m.net, m.merge).enabled, "next, a finds none");
}

#[test]
fn even_shares_one_each_then_the_three_left_dealt_a_b_a() {
    let mut m = merging(BindingFunction::even_shares(&[]), &[], false, &[]);
    m.net.fire(None).expect("Merge fires");
    assert_eq!(values(&m.net, m.a), Vec::<String>::new());
    assert_eq!(values(&m.net, m.b), strings(&["b3", "b4"]));
    assert_eq!(
        values(&m.net, m.c),
        strings(&["a1", "a2", "a3", "b1", "b2"])
    );
}

#[test]
fn as_much_as_fits_decides_a_alone_and_b_takes_what_is_left_by_the_default() {
    let mut m = merging(BindingFunction::as_much_as_fits("a"), &[], false, &[]);
    m.net.fire(None).expect("Merge fires");
    assert_eq!(values(&m.net, m.b), strings(&["b3", "b4"]));
    assert_eq!(
        values(&m.net, m.c),
        strings(&["a1", "a2", "a3", "b1", "b2"])
    );
    let told: Vec<Vec<String>> = m
        .net
        .drain_events()
        .filter_map(|event| match event {
            Event::Launched { left_behind, .. } => {
                Some(left_behind.into_iter().map(|left| left.arc).collect())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        told,
        [strings(&["b"])],
        "the default tells what it left; a tells nothing"
    );
}

#[test]
fn with_c_holding_one_token_they_part() {
    let cases: [(BindingFunction, bool, usize, usize, &str); 4] = [
        (
            BindingFunction::declaration_order(&[]),
            false,
            3,
            1,
            "declaration order",
        ),
        (
            BindingFunction::even_shares(&[]),
            false,
            2,
            2,
            "even shares",
        ),
        (
            BindingFunction::as_much_as_fits("a"),
            false,
            3,
            1,
            "as much as fits",
        ),
        (
            BindingFunction::declaration_order(&[]),
            true,
            1,
            3,
            "b declared first",
        ),
    ];
    for (binding, b_first, a_took, b_took, case) in cases {
        let mut m = merging(binding, &["c0"], b_first, &[]);
        m.net.fire(None).expect("Merge fires");
        let mut c = strings(&["c0"]);
        c.extend(strings(&["a1", "a2", "a3"])[..a_took].iter().cloned());
        c.extend(strings(&["b1", "b2", "b3", "b4"])[..b_took].iter().cloned());
        assert_eq!(values(&m.net, m.c), c, "{case}");
    }
}

#[test]
fn the_arcs_named_are_decided_and_the_others_left_to_the_default() {
    let mut m = merging(BindingFunction::declaration_order(&["b"]), &[], false, &[]);
    m.net.fire(None).expect("Merge fires");
    assert_eq!(values(&m.net, m.a), strings(&["a2", "a3"]));
    assert_eq!(values(&m.net, m.b), Vec::<String>::new());
    assert_eq!(
        values(&m.net, m.c),
        strings(&["a1", "b1", "b2", "b3", "b4"]),
        "b takes as much as fits, leaving a, left to the default, its least"
    );
}

// ----- As much as fits ---------------------------------------------------------------

#[test]
fn as_much_as_fits_up_to_its_most() {
    let mut m = merging_within(
        |a| a.at_least(1).at_most(2),
        BindingFunction::as_much_as_fits("a"),
        &[],
        false,
        &[],
    );
    m.net.fire(None).expect("Merge fires");
    assert_eq!(
        values(&m.net, m.c),
        strings(&["a1", "a2", "b1", "b2", "b3"])
    );
}

#[test]
fn as_much_as_fits_up_to_a_parameter_and_asked_again_once_it_is_set() {
    let mut m = merging_within(
        |a| a.at_least(1).at_most(Parameter::named("most")),
        BindingFunction::as_much_as_fits("a"),
        &[],
        false,
        &[("most", 1)],
    );
    assert!(
        status(&m.net, m.merge).enabled,
        "read once with a most of 1"
    );
    m.net.set_param("most", 2_u32).expect("set");
    m.net.fire(None).expect("Merge fires");
    assert_eq!(
        values(&m.net, m.c),
        strings(&["a1", "a2", "b1", "b2", "b3"])
    );
}

#[test]
fn as_much_as_fits_moves_nothing_below_its_least() {
    let mut m = merging_within(
        |a| a.at_least(Parameter::named("least")),
        BindingFunction::as_much_as_fits("a"),
        &["c0", "c1"],
        false,
        &[("least", 3)],
    );
    let told = status(&m.net, m.merge);
    assert!(!told.enabled);
    assert_eq!(
        held(&told),
        Some(("room", "from_a".to_owned(), "C".to_owned())),
        "3 and b's least do not fit in the room of 3"
    );
    m.net.set_param("least", 2_u32).expect("set");
    m.net.fire(None).expect("Merge fires");
    assert_eq!(
        values(&m.net, m.c),
        strings(&["c0", "c1", "a1", "a2", "b1"])
    );
}

/// `Take` takes all of `Stock`, which holds `stock` and keeps `minimum`,
/// by `binding`, and puts their count in `Out`.
fn taking(
    binding: impl Into<BindingFunction>,
    stock: &[u32],
    minimum: u32,
) -> (Net, TransitionId, PlaceRef<u32>, PlaceRef<u32>) {
    let mut b = NetBuilder::new();
    let stock_place = b.place::<u32>("Stock");
    let out = b.place::<u32>("Out");
    b.minimum(stock_place, minimum);
    b.seed(stock_place, stock.iter().copied());
    let take = b
        .transition(
            "Take",
            (ResetArc::new(stock_place).named("xs"),),
            (out.named("count"),),
            |xs: Vec<Lent<u32>>| (u32::try_from(xs.len()).unwrap_or(0),),
        )
        .inline()
        .binding_function(binding)
        .id();
    (b.build().expect("the net builds"), take, stock_place, out)
}

#[test]
fn as_much_as_fits_keeps_a_place_s_minimum() {
    let (mut net, take, stock, out) =
        taking(BindingFunction::as_much_as_fits("xs"), &[1, 2, 3, 4, 5], 2);
    net.fire(take).expect("Take fires");
    assert_eq!(values(&net, stock), [4, 5]);
    assert_eq!(values(&net, out), [3]);
}

#[test]
fn as_much_as_fits_takes_free_tokens_and_never_waits_for_one_in_use() {
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let out = b.place::<u32>("Out");
    let seen = b.place::<u32>("Seen");
    b.seed(stock, [1, 2, 3]);
    let look = b
        .transition(
            "Look",
            (ReadArc::new(stock)
                .filter(Filter::function("second", |x: &u32| *x == 2))
                .named("x"),),
            (seen.named("seen"),),
            |x: &u32| (*x,),
        )
        .inline()
        .waits_for_launch()
        .id();
    let take = b
        .transition(
            "Take",
            (ResetArc::new(stock).named("xs"),),
            (out.named("count"),),
            |xs: Vec<Lent<u32>>| (u32::try_from(xs.len()).unwrap_or(0),),
        )
        .inline()
        .binding_function(BindingFunction::as_much_as_fits("xs"))
        .id();
    let mut net = b.build().expect("the net builds");
    let looking = net.fire(look).expect("Look is reserved").expect("named");
    let told = status(&net, take);
    assert_eq!((told.enabled, told.waiting_for_free_token), (true, false));
    net.fire(take).expect("Take fires");
    assert_eq!(values(&net, stock), [2]);
    assert_eq!(values(&net, out), [2]);
    net.launch(looking.id(), Value::None)
        .expect("Look launches");
}

// ----- Declaration order and even shares ---------------------------------------------

#[test]
fn two_reset_arcs_it_decides_on_one_place_each_leaving_the_later_its_least() {
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let low = b.place::<u32>("Low");
    let high = b.place::<u32>("High");
    b.seed(stock, [1, 2, 3, 4]);
    b.transition(
        "Split",
        (
            ResetArc::new(stock).named("low"),
            ResetArc::new(stock).at_least(1).named("high"),
        ),
        (low.named("low"), high.named("high")),
        |low: Vec<Lent<u32>>, high: Vec<Lent<u32>>| {
            (
                u32::try_from(low.len()).unwrap_or(0),
                u32::try_from(high.len()).unwrap_or(0),
            )
        },
    )
    .inline()
    .binding_function(BindingFunction::declaration_order(&[]));
    let mut net = b.build().expect("the net builds");
    net.fire(None).expect("Split fires");
    assert_eq!(values(&net, stock), Vec::<u32>::new());
    assert_eq!((values(&net, low), values(&net, high)), (vec![3], vec![1]));
}

#[test]
fn even_shares_deals_one_token_at_a_time_on_one_place() {
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let low = b.place::<u32>("Low");
    let high = b.place::<u32>("High");
    b.seed(stock, [1, 2, 3, 4, 5]);
    b.transition(
        "Split",
        (
            ResetArc::new(stock).named("low"),
            ResetArc::new(stock).named("high"),
        ),
        (
            low.named("low").at_most_as_many_as("low"),
            high.named("high").at_most_as_many_as("high"),
        ),
        |low: Vec<Lent<u32>>, high: Vec<Lent<u32>>| {
            (
                low.iter().map(|x| **x).collect::<Vec<u32>>(),
                high.iter().map(|x| **x).collect::<Vec<u32>>(),
            )
        },
    )
    .inline()
    .binding_function(BindingFunction::even_shares(&[]));
    let mut net = b.build().expect("the net builds");
    net.fire(None).expect("Split fires");
    assert_eq!(values(&net, stock), Vec::<u32>::new());
    assert_eq!(
        (values(&net, low), values(&net, high)),
        (vec![1, 3, 5], vec![2, 4])
    );
}

#[test]
fn where_even_the_leasts_do_not_fit_the_room_holds_it_back() {
    let mut m = merging(
        BindingFunction::even_shares(&[]),
        &["c0", "c1", "c2", "c3"],
        false,
        &[],
    );
    let told = status(&m.net, m.merge);
    assert!(!told.enabled);
    assert_eq!(
        held(&told),
        Some(("room", "from_a".to_owned(), "C".to_owned()))
    );
    match m.net.fire(m.merge) {
        Err(NetError::NotEnabled { reason, .. }) => assert_eq!(
            reason.to_string(),
            "no room in place \"C\": it has room for 1 and the firing needs 2"
        ),
        other => panic!("not refused as not enabled: {other:?}"),
    }
}

// ----- Making one --------------------------------------------------------------------

#[test]
fn each_goes_by_its_name_and_asks_for_nothing() {
    let made: [BindingFunction; 3] = [
        BindingFunction::as_much_as_fits("a"),
        BindingFunction::declaration_order(&["a", "b"]),
        BindingFunction::even_shares(&[]),
    ];
    assert_eq!(
        made.iter().map(BindingFunction::name).collect::<Vec<_>>(),
        ["as_much_as_fits", "declaration_order", "even_shares"]
    );
    for made in made {
        assert!(made.asks().is_empty() && made.gives().is_empty());
    }
}

#[test]
fn two_made_alike_are_equal_and_others_not() {
    let order = BindingFunction::declaration_order;
    assert_eq!(order(&["a", "b"]), order(&["a", "b"]));
    assert_ne!(order(&["a", "b"]), order(&["b", "a"]));
    assert_ne!(order(&[]), BindingFunction::even_shares(&[]));
    let fits = |arc: &str| BindingFunction::as_much_as_fits(arc);
    assert_eq!(fits("a"), fits("a"));
    assert_ne!(fits("a"), fits("b"));
}

// ----- Refused when the net is built -------------------------------------------------

/// `T` takes all from `A` (1, 2) along `a`, one from `B` (3) along `b`,
/// and, where `survey`, surveys `C` (4) along `c`; it puts one token into
/// `Out`, whose capacity is 5. `a` takes all, within `limits`, or one
/// token where `a_of_one`, with the filter over all `first` where
/// `over_all`.
#[derive(Default)]
struct Shape {
    survey: bool,
    a_of_one: bool,
    limits: Option<fn(ResetArc<u32>) -> ResetArc<u32>>,
    over_all: bool,
}

/// A net parameter by its name, and how the builder is given it.
type Param<'a> = (&'a str, &'a dyn Fn(&mut NetBuilder, &str));

fn built(
    binding: impl Into<BindingFunction>,
    shape: Shape,
    params: &[Param<'_>],
) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let bb = b.place::<u32>("B");
    let c = b.place::<u32>("C");
    let out = b.place::<u32>("Out");
    b.capacity(out, 5);
    for (name, param) in params {
        param(&mut b, name);
    }
    b.seed(a, [1, 2]);
    b.seed(bb, [3]);
    b.seed(c, [4]);
    let binding = binding.into();
    if shape.a_of_one {
        b.transition(
            "T",
            (
                TakeArc::new(a).list_of(1).named("a"),
                TakeArc::new(bb).named("b"),
            ),
            (out.named("out"),),
            |a: Vec<Lent<u32>>, _: Lent<u32>| (u32::try_from(a.len()).unwrap_or(0),),
        )
        .binding_function(binding);
        return b.build();
    }
    let mut arc_a = ResetArc::new(a);
    if let Some(limits) = shape.limits {
        arc_a = limits(arc_a);
    }
    if shape.over_all {
        arc_a = arc_a.filter_all("first", |tokens: &[&u32]| {
            tokens.iter().copied().take(1).collect()
        });
    }
    let arc_a = arc_a.named("a");
    if shape.survey {
        b.transition(
            "T",
            (
                arc_a,
                TakeArc::new(bb).named("b"),
                SurveyArc::new(c).named("c"),
            ),
            (out.named("out"),),
            |a: Vec<Lent<u32>>, _: Lent<u32>, _: Vec<&u32>| (u32::try_from(a.len()).unwrap_or(0),),
        )
        .binding_function(binding);
    } else {
        b.transition(
            "T",
            (arc_a, TakeArc::new(bb).named("b")),
            (out.named("out"),),
            |a: Vec<Lent<u32>>, _: Lent<u32>| (u32::try_from(a.len()).unwrap_or(0),),
        )
        .binding_function(binding);
    }
    b.build()
}

/// The refusal of a net refused for the binding function of `T`, and its
/// words.
fn refused(built: Result<Net, BuildError>) -> (BindingFunctionRefusal, String) {
    match built {
        Err(error @ BuildError::BindingFunctionRefused { .. }) => {
            let words = error.to_string();
            let BuildError::BindingFunctionRefused { refusal, .. } = error else {
                unreachable!()
            };
            (*refusal, words)
        }
        Err(other) => panic!("refused for something else: {other}"),
        Ok(_) => panic!("the net was built"),
    }
}

#[test]
fn a_name_that_is_no_arc_of_all_that_takes() {
    let shape = || Shape {
        survey: true,
        ..Shape::default()
    };
    let (_, words) = refused(built(BindingFunction::as_much_as_fits("z"), shape(), &[]));
    assert_eq!(
        words,
        "the binding function \"as_much_as_fits\" of transition \"T\" names \"z\", which is no \
         input arc of the transition"
    );
    let (refusal, words) = refused(built(
        BindingFunction::declaration_order(&["a", "b"]),
        shape(),
        &[],
    ));
    assert!(matches!(
        refusal,
        BindingFunctionRefusal::NotAnArcOfAll { ref arc, .. } if arc == "b"
    ));
    assert_eq!(
        words,
        "the binding function \"declaration_order\" of transition \"T\" names input arc \"b\", \
         which does not take all; a standard binding function decides only input arcs that \
         take all"
    );
    let (_, words) = refused(built(
        BindingFunction::even_shares(&["a", "c"]),
        shape(),
        &[],
    ));
    assert_eq!(
        words,
        "the binding function \"even_shares\" of transition \"T\" names survey arc \"c\", which \
         does not take all; a standard binding function decides only input arcs that take all"
    );
    let (_, words) = refused(built(BindingFunction::even_shares(&[""]), shape(), &[]));
    assert_eq!(
        words,
        "the binding function \"even_shares\" of transition \"T\" names \"\", which is no input \
         arc of the transition",
        "Rust only: the empty name, which the Python library refuses as the function is made"
    );
}

/// `as_much_as_fits` that names an arc which hands no tokens to choose from
/// is told what the arc is, on a place of tokens and on a quantitative one.
#[test]
fn an_arc_that_hands_no_tokens_is_named_for_what_it_is() {
    use petritype::QuantityRef;
    type Declare = fn(&mut TransitionBuilder<'_>, QuantityRef<i64>, PlaceRef<u32>);
    let arcs: [(Declare, &str); 4] = [
        (
            |t, vat, _| {
                t.amount_arc(vat.inhibit_from(5).named("full"));
            },
            "inhibitor arc \"full\"",
        ),
        (
            |t, _, b| {
                t.inhibitor(InhibitorArc::new(b).named("full"));
            },
            "inhibitor arc \"full\"",
        ),
        (
            |t, vat, _| {
                t.amount_arc(vat.read(5).named("full"));
            },
            "read arc \"full\"",
        ),
        (
            |t, vat, _| {
                t.amount_arc(vat.survey().named("full"));
            },
            "survey arc \"full\"",
        ),
    ];
    for (declare, arc) in arcs {
        let mut b = NetBuilder::new();
        let a = b.place::<u32>("A");
        let other = b.place::<u32>("B");
        let vat = b.quantitative_place::<i64>("Vat");
        let mut t = b.transition(
            "T",
            (ResetArc::new(a).named("a"),),
            (),
            |_: Vec<Lent<u32>>| (),
        );
        t.binding_function(BindingFunction::as_much_as_fits("full"));
        declare(&mut t, vat, other);
        let (_, words) = refused(b.build());
        assert_eq!(
            words,
            format!(
                "the binding function \"as_much_as_fits\" of transition \"T\" names {arc}, which \
                 does not take all; a standard binding function decides only input arcs that take \
                 all"
            )
        );
    }
}

#[test]
fn an_arc_named_twice() {
    let (refusal, words) = refused(built(
        BindingFunction::even_shares(&["a", "a"]),
        Shape::default(),
        &[],
    ));
    assert!(matches!(
        refusal,
        BindingFunctionRefusal::NamedTwice { ref arc, .. } if arc == "a"
    ));
    assert_eq!(
        words,
        "the binding function \"even_shares\" of transition \"T\" names the arc \"a\" twice; it \
         names each arc it decides once"
    );
}

#[test]
fn none_named_where_the_transition_has_no_arc_of_all() {
    let (_, words) = refused(built(
        BindingFunction::even_shares(&[]),
        Shape {
            a_of_one: true,
            ..Shape::default()
        },
        &[],
    ));
    assert_eq!(
        words,
        "the binding function \"even_shares\" of transition \"T\" names no arc, so it decides \
         every input arc of the transition that takes all, and it has none"
    );
}

fn param_u32(value: u32) -> impl Fn(&mut NetBuilder, &str) {
    move |b: &mut NetBuilder, name: &str| b.param(name, value)
}

fn param_string(value: &'static str) -> impl Fn(&mut NetBuilder, &str) {
    move |b: &mut NetBuilder, name: &str| b.param(name, value.to_owned())
}

/// What a limit of the arc it decides may be is the arc's to say, whether or
/// not a binding function decides it.
#[test]
fn a_limit_of_its_arc_that_cannot_be() {
    let said = "input arc \"a\" of transition \"T\"";
    let within = |limits: fn(ResetArc<u32>) -> ResetArc<u32>| Shape {
        limits: Some(limits),
        ..Shape::default()
    };
    let (zero, three, text) = (param_u32(0), param_u32(3), param_string("two"));
    let cases: Vec<(Shape, Vec<Param<'_>>, String)> = vec![
        (
            within(|a| a.at_most(Parameter::named("most"))),
            vec![],
            format!(
                "{said} reads its at_most from parameter \"most\", which is no parameter of the net"
            ),
        ),
        (
            within(|a| a.at_most(Parameter::named("most"))),
            vec![("most", &zero)],
            format!(
                "{said} reads its at_most from parameter \"most\", which holds 0; an at_most is a \
                 whole number, 1 or more"
            ),
        ),
        (
            within(|a| a.at_least(Parameter::named("least"))),
            vec![("least", &text)],
            format!(
                "{said} reads its at_least from parameter \"least\", of type \
                 `alloc::string::String`; an at_least is a whole number, 0 or more, of type `u32`"
            ),
        ),
        (
            within(|a| a.at_least(Parameter::named("least")).at_most(2)),
            vec![("least", &three)],
            format!(
                "{said} has an at_least of 3 above its at_most of 2, so nothing could ever move"
            ),
        ),
        (
            within(|a| a.at_least(3).at_most(2)),
            vec![],
            format!("{said} has at_least=3 above at_most=2, so nothing could ever move"),
        ),
        (
            within(|a| a.at_most(0)),
            vec![],
            format!("{said} has at_most=0; a most is a number of tokens, 1 or more"),
        ),
    ];
    for (shape, params, words) in cases {
        let refused = built(BindingFunction::as_much_as_fits("a"), shape, &params);
        assert_eq!(refused.map(|_| ()).unwrap_err().to_string(), words);
    }
}

#[test]
fn a_filter_over_all_on_an_arc_it_decides() {
    let (_, words) = refused(built(
        BindingFunction::as_much_as_fits("a"),
        Shape {
            over_all: true,
            ..Shape::default()
        },
        &[],
    ));
    assert_eq!(
        words,
        "input arc \"a\" of transition \"T\" has the filter over all \"first\", and the binding \
         function \"as_much_as_fits\" of transition \"T\" decides it; only one of them chooses \
         the arc's tokens: give the arc a filter of one token, or leave the choice to the \
         binding function"
    );
}

#[test]
fn two_transitions_may_declare_one_standard_function() {
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let bb = b.place::<u32>("B");
    let out = b.place::<u32>("Out");
    b.seed(a, [1]);
    b.seed(bb, [2]);
    let count = |xs: Vec<Lent<u32>>| (u32::try_from(xs.len()).unwrap_or(0),);
    b.transition(
        "One",
        (ResetArc::new(a).named("xs"),),
        (out.named("out"),),
        count,
    )
    .binding_function(BindingFunction::even_shares(&[]));
    b.transition(
        "Two",
        (ResetArc::new(bb).named("xs"),),
        (out.named("out"),),
        count,
    )
    .binding_function(BindingFunction::even_shares(&[]));
    b.build().expect("one standard function on two transitions");
}

// ----- Not worked out where no answer could be enough --------------------------------

/// Where an arc of all it decides has fewer candidates than its `at
/// least`, that choice has no binding and nothing holds the transition back.
#[test]
fn with_three_candidates_and_a_least_of_four_there_is_no_binding() {
    type Limits = fn(ResetArc<String>) -> ResetArc<String>;
    let four: [Limits; 2] = [|a| a.at_least(4), |a| a.at_least(Parameter::named("least"))];
    for limits in four {
        for binding in [
            BindingFunction::as_much_as_fits("a"),
            BindingFunction::declaration_order(&[]),
            BindingFunction::even_shares(&[]),
        ] {
            let context = format!("{binding:?}");
            let m = merging_within(limits, binding, &[], false, &[("least", 4)]);
            let told = status(&m.net, m.merge);
            assert_eq!(
                (told.enabled, told.binding_failed),
                (false, false),
                "{context}"
            );
            assert_eq!(told.held_back, None, "{context}");
        }
    }
}

/// A parameter is never set to what no limit can be, so a standard function
/// never fails for one.
#[test]
fn a_parameter_set_to_what_no_limit_can_be_is_refused_and_the_function_does_not_fail() {
    let mut m = merging_within(
        |a| a.at_most(Parameter::named("most")),
        BindingFunction::as_much_as_fits("a"),
        &[],
        false,
        &[("most", 1)],
    );
    let refused = m.net.set_param("most", 0_u32).unwrap_err().to_string();
    let why = "reads its at_most from parameter \"most\", which holds 0";
    assert!(refused.contains(why), "{refused}");
    let told = status(&m.net, m.merge);
    assert_eq!((told.binding_failed, told.enabled), (false, true));
    m.net.fire(None).expect("Merge fires");
    let took = strings(&["a1", "b1", "b2", "b3", "b4"]);
    assert_eq!(values(&m.net, m.c), took);
}
