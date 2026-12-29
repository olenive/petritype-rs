//! A value of a net parameter with which an arc would have no such limits as it
//! declares is refused with an error whose fields say what its words say: the
//! parameter, the transition, the arc that reads it, which of its limits does,
//! and the least and the most the arc would then have (PROTOCOL.md 5.1's words).

use petritype::{
    AnyAmount, ArcLimit, Filter, Lent, Net, NetBuilder, NetError, Parameter, PassOn, ResetArc,
    TakeArc,
};

type Told = (
    String,
    Option<ArcLimit>,
    Option<AnyAmount>,
    Option<AnyAmount>,
);

/// What each reason of `refused` says of the arc, of the transition `Work`.
fn told(net: &Net, refused: &NetError) -> Vec<Told> {
    let work = net.transition_named("Work").unwrap();
    let each = refused.reasons().map(|reason| match reason {
        NetError::ParamBreaksLimits {
            transition,
            arc,
            limit,
            at_least,
            at_most,
            ..
        } => {
            assert_eq!(*transition, work);
            (arc.to_string(), *limit, *at_least, *at_most)
        }
        other => panic!("{other}"),
    });
    each.collect()
}

fn whole(number: i64) -> Option<AnyAmount> {
    Some(AnyAmount::Whole(number))
}

fn real(number: f64) -> Option<AnyAmount> {
    Some(AnyAmount::Real(number))
}

/// `Work` takes from `few` to `load` tokens along `xs`, and up to `load` along
/// `ys`, passes 2 or more of those on along `out`, and takes along `z` one that
/// is not of the size `size`.
#[test]
fn of_tokens() {
    let mut b = NetBuilder::new();
    let [a, c, d, out] = ["A", "B", "C", "Out"].map(|name| b.place::<u32>(name));
    b.key(d, "size", |n: &u32| i64::from(*n));
    b.param("few", 2_u32);
    b.param("load", 5_u32);
    b.param("size", Some(1_i64));
    let named = Parameter::named;
    let inputs = (
        ResetArc::new(a)
            .at_least(named("few"))
            .at_most(named("load"))
            .named("xs"),
        ResetArc::new(c).at_most(named("load")).named("ys"),
        TakeArc::new(d)
            .filter(Filter::not_equal("size", named("size")))
            .named("z"),
    );
    let outputs = (out.named("out").passing_on("ys").at_least(2),);
    b.transition(
        "Work",
        inputs,
        outputs,
        |_: Vec<Lent<u32>>, ys: Vec<Lent<u32>>, _: Lent<u32>| {
            let ys: Vec<PassOn<u32>> = ys.into_iter().map(Lent::pass_on).collect();
            (ys,)
        },
    );
    let mut net = b.build().unwrap();

    let few = net.set_param("few", 9_u32).unwrap_err();
    let of_few = ("xs".into(), Some(ArcLimit::AtLeast), whole(9), whole(5));
    assert_eq!(told(&net, &few), [of_few]);

    // Two arcs read it: of `ys`, what its output arc asks for is above its most.
    let load = net.set_param("load", 1_u32).unwrap_err();
    let most = Some(ArcLimit::AtMost);
    assert_eq!(
        told(&net, &load),
        [
            ("xs".into(), most, whole(2), whole(1)),
            ("ys".into(), most, whole(0), whole(1)),
        ]
    );

    // A filter that reads it is no limit, and has no figures.
    let size = net.set_param("size", None::<i64>).unwrap_err();
    assert_eq!(told(&net, &size), [("z".into(), None, None, None)]);
    assert_eq!(ArcLimit::AtLeast.to_string(), "at_least");
    assert_eq!(ArcLimit::AtMost.to_string(), "at_most");
}

/// `Work` puts into `Water` what its function gives, from `few` to `load`.
#[test]
fn of_an_amount() {
    let mut b = NetBuilder::new();
    let water = b.quantitative_place::<f64>("Water");
    let sand = b.quantitative_place::<i64>("Sand");
    b.capacity(water, 9.0);
    b.param("few", 1.0_f64);
    b.param("load", 2.0_f64);
    b.param("grains", 3_i64);
    let named = Parameter::named;
    let outputs = (
        water
            .put_by_function()
            .at_least(named("few"))
            .at_most(named("load"))
            .named("water"),
        sand.put_by_function()
            .at_most(named("grains"))
            .named("sand"),
    );
    b.transition("Work", (), outputs, || (1.0, 1));
    let mut net = b.build().unwrap();

    let load = net.set_param("load", 0.5).unwrap_err();
    let of_load = ("water".into(), Some(ArcLimit::AtMost), real(1.0), real(0.5));
    assert_eq!(told(&net, &load), [of_load]);

    let few = net.set_param("few", 2.5).unwrap_err();
    let of_few = (
        "water".into(),
        Some(ArcLimit::AtLeast),
        real(2.5),
        real(2.0),
    );
    assert_eq!(told(&net, &few), [of_few]);

    let grains = net.set_param("grains", 0_i64).unwrap_err();
    let of_grains = ("sand".into(), Some(ArcLimit::AtMost), whole(0), whole(0));
    assert_eq!(told(&net, &grains), [of_grains]);
}

/// Two arcs move one amount: the one whose limit reads the parameter is named, and
/// where each arc's does, the one whose least is the largest.
#[test]
fn of_an_amount_that_two_arcs_move() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    let pipe = b.quantitative_place::<i64>("Pipe");
    b.capacity(vat, 10);
    b.param("few", 2_i64);
    b.param("load", 4_i64);
    b.transition_no_function("Work")
        .amount_arc(
            vat.take_named("extent")
                .at_least(Parameter::named("few"))
                .named("vat"),
        )
        .amount_arc(
            pipe.put_named("extent")
                .at_most(Parameter::named("load"))
                .named("pipe"),
        )
        .binding_function(petritype::BindingFunction::as_much_as_fits("extent"));
    let mut net = b.build().unwrap();

    let few = net.set_param("few", 5_i64).unwrap_err();
    let of_few = ("vat".into(), Some(ArcLimit::AtLeast), whole(5), None);
    assert_eq!(told(&net, &few), [of_few]);

    let load = net.set_param("load", 1_i64).unwrap_err();
    let of_load = ("pipe".into(), Some(ArcLimit::AtMost), whole(0), whole(1));
    assert_eq!(told(&net, &load), [of_load]);
}
