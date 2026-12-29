//! Integration tests for an input arc that names the places it reaches in
//! the nets its tokens carry (DESIGN §8.5): `.reaching([..])`
//! on every arc that takes. An arc that does not take has no reach, which
//! the compiler checks (`tests/ui`).
//!
//! It is carried on the read API, the topology and the snapshot, refused on
//! a place whose tokens carry no nets and for an empty name, and a
//! transition function is held to it (DESIGN §6.9): it writes a net it is
//! lent at the places its arc names alone, by every arc kind that takes a
//! net, on a thread or not, and an arc that names none lets it write
//! nowhere. The names are an upper bound; a net declared exposed is held to
//! them too, at any of its places, and a place that is no port of an
//! encapsulated net stays closed whatever they say. The rules for the nets
//! inside are in `tests/encapsulated_nets.rs`.

use petritype::drivers::{self, DriverError, Limits, Mode};
use petritype::{
    ArcInfo, BuildError, CarriedNet, Command, EncapsulatedRefusal, Event, Filter, FiringFailed,
    InhibitorArc, Lent, Net, NetBuilder, NetError, PassOn, PlaceRef, Reach, ResetArc, TakeArc,
    TokenId,
};

use crate::support;
use support::Waiting;

/// A unit: `Orders In` and `Shots Out`, both ports, and `Notes`, which is
/// not. Encapsulated.
fn unit() -> Net {
    unit_of(true, false, &[])
}

/// The places each input arc reaches, by name, in arc order.
fn reaches(net: &Net) -> Vec<Vec<String>> {
    net.arcs()
        .filter_map(|arc| match arc {
            ArcInfo::Input { reaches, .. } => {
                Some(reaches.into_iter().map(|reach| reach.place).collect())
            }
            _ => None,
        })
        .collect()
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn every_arc_kind_that_takes_may_name_the_ports_it_reaches() {
    let mut b = NetBuilder::new();
    let places: Vec<PlaceRef<Net>> = (0..11)
        .map(|i| b.place_nested::<Net>(format!("Field {i}")))
        .collect();
    for &place in &places[4..7] {
        b.key(place, "size", |net: &Net| net.places().count() as i64);
    }
    b.key(places[9], "size", |net: &Net| net.places().count() as i64);
    // Every token of the keyed places has a size, so this filter keeps them all.
    let any = Filter::present("size");
    b.transition(
        "Everything",
        (
            TakeArc::new(places[0])
                .reaching(["Orders In"])
                .named("places_0"),
            ResetArc::new(places[1])
                .at_least(1)
                .reaching(["Orders In"])
                .named("places_1"),
            TakeArc::new(places[2])
                .list_of(2)
                .reaching(["Orders In", "Shots Out"])
                .named("places_2"),
            ResetArc::new(places[3])
                .reaching(["Shots Out"])
                .named("places_3"),
            TakeArc::new(places[4])
                .filter(any.clone())
                .reaching(["Orders In"])
                .named("places_4"),
            TakeArc::new(places[5])
                .filter(any.clone())
                .list_of(2)
                .reaching(["Orders In"])
                .named("places_5"),
            ResetArc::new(places[6])
                .filter(any.clone())
                .reaching(["Shots Out"])
                .named("places_6"),
            TakeArc::new(places[7])
                .reaching(["Shots Out"])
                .named("places_7"),
            TakeArc::new(places[8]).named("places_8"),
            ResetArc::new(places[9])
                .filter(any)
                .at_least(1)
                .reaching(["Orders In"])
                .named("places_9"),
        ),
        (),
        |_: Lent<Net>,
         _: Vec<Lent<Net>>,
         _: Vec<Lent<Net>>,
         _: Vec<Lent<Net>>,
         _: Lent<Net>,
         _: Vec<Lent<Net>>,
         _: Vec<Lent<Net>>,
         _: Lent<Net>,
         _: Lent<Net>,
         _: Vec<Lent<Net>>| {},
    );
    let net = b.build().unwrap();
    assert_eq!(
        reaches(&net),
        [
            names(&["Orders In"]),
            names(&["Orders In"]),
            names(&["Orders In", "Shots Out"]),
            names(&["Shots Out"]),
            names(&["Orders In"]),
            names(&["Orders In"]),
            names(&["Shots Out"]),
            names(&["Shots Out"]),
            Vec::new(),
            names(&["Orders In"]),
        ],
        "in declaration order, and none for the arc that names none"
    );
    let (_, info) = net.transitions().next().unwrap();
    assert_eq!(info.reaches.len(), info.inputs.len());
    // A snapshot copies a place of nets by duplicating its tokens, which takes
    // the `serde` feature.
    #[cfg(feature = "serde")]
    assert_eq!(
        net.snapshot().unwrap().arcs().collect::<Vec<_>>(),
        net.arcs().collect::<Vec<_>>(),
        "a snapshot carries them too"
    );
    // A reach may come before the weight, as before it.
    let _ = (
        TakeArc::new(places[10])
            .reaching(["x"])
            .list_of(2)
            .named("places_10"),
        places[10],
    );
}

// ----- the reach enforced ----------------------------------------------------

/// A unit: `Orders In` and `Shots Out`, its ports unless `ports` is false,
/// and `Notes`, which is not; `Shots Out` starts with `shots`, which are
/// inside. Declared exposed when `exposed` is.
fn unit_of(ports: bool, exposed: bool, shots: &[&str]) -> Net {
    let mut b = NetBuilder::new();
    let orders_in = b.place::<String>("Orders In");
    let shots_out = b.place::<String>("Shots Out");
    b.place::<String>("Notes");
    if ports {
        b.port(orders_in);
        b.port(shots_out);
    }
    if exposed {
        b.exposed();
    }
    b.seed(shots_out, shots.iter().map(|shot| (*shot).to_owned()));
    b.build().expect("a unit")
}

fn strings(net: &Net, name: &str) -> Vec<String> {
    let id = net.place_named(name).expect("a place");
    net.tokens(id)
        .filter_map(|(token, _)| net.token::<String>(id, token).cloned())
        .collect()
}

/// Puts the order `"Hold"` at `place` of `net`.
fn put_at(net: &mut Net, place: &str) -> Result<TokenId, NetError> {
    let place = net.place_ref::<String>(place).expect("a place of strings");
    net.try_put(place, "Hold".to_owned())
}

/// Puts the order `"Hold"` at `place` of a net a transition function took,
/// as its firing lands.
fn put_into(net: &CarriedNet<'_>, place: &str) -> Result<(), NetError> {
    let place = net.place_ref::<String>(place).expect("a place of strings");
    net.put(place, "Hold".to_owned())
}

/// What a transition function does with the unit it is lent. The refusal it
/// may meet is dropped: the firing fails with it all the same.
type Act = Box<dyn Fn(&CarriedNet<'_>) + Send + Sync>;

/// Puts `"Hold"` at `place`, dropping a refusal.
fn putting(place: &'static str) -> Act {
    Box::new(move |net: &CarriedNet<'_>| {
        let _ = put_into(net, place);
    })
}

/// The front unit of `Field`, to read.
fn front(net: &Net) -> &Net {
    let field = net.place_named("Field").expect("a field");
    let (token, _) = net.tokens(field).next().expect("a unit in the field");
    net.token::<Net>(field, token).expect("a net")
}

/// The refusal a firing failed with: which, and at which place.
fn refused(failed: &FiringFailed) -> (EncapsulatedRefusal, Option<String>) {
    match failed.error.downcast_ref::<NetError>() {
        Some(NetError::EncapsulatedNet { why, place, .. }) => (why.clone(), place.clone()),
        _ => panic!("a EncapsulatedNet refusal, not {:?}", failed.error),
    }
}

/// A field around `unit`: `Orders` holding `"Hold"`, `Field` holding the
/// unit, `Done`, and `Use`, which takes the order and the unit through a
/// take arc reaching `reach`; the transition function does `act` to the
/// unit, puts the order in `Done` and passes the unit back on. Declared
/// exposed when `exposed` is.
fn field(unit: Net, reach: &[&str], act: Act, exposed: bool) -> Net {
    let reach = reach.iter().map(|&name| Reach::new(name)).collect();
    field_reaching(unit, reach, act, exposed)
}

/// [`field`], its arc's reach given as entries.
fn field_reaching(unit: Net, reach: Vec<Reach>, act: Act, exposed: bool) -> Net {
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders");
    let field = b.place_nested::<Net>("Field");
    let done = b.place::<String>("Done");
    b.seed(orders, ["Hold".to_owned()]);
    b.seed(field, [unit]);
    if exposed {
        b.exposed();
    }
    b.transition(
        "Use",
        (
            TakeArc::new(orders).named("orders"),
            TakeArc::new(field).reaching(reach).named("field"),
        ),
        (
            done.named("done").passing_on("orders"),
            field.named("field").passing_on("field"),
        ),
        move |order: Lent<String>, unit: Lent<Net>| {
            act(&unit.net());
            (order.pass_on(), unit.pass_on())
        },
    );
    b.build().expect("a field")
}

/// The firing failure a fire ended with.
fn failure(error: NetError) -> FiringFailed {
    match error {
        NetError::FiringFailed(failed) => failed,
        other => panic!("a failed firing, not {other:?}"),
    }
}

/// The one firing of a field: its `Use`.
fn fails(mut net: Net) -> (Net, FiringFailed) {
    let failed = failure(net.step_one().expect_err("the function is refused"));
    (net, failed)
}

#[test]
fn a_put_lands_at_a_port_the_arc_names_and_is_refused_at_another() {
    let mut net = field(unit(), &["Orders In"], putting("Orders In"), false);
    net.step_one().expect("a port the arc names").expect("Use");
    assert_eq!(strings(front(&net), "Orders In"), ["Hold"]);
    assert_eq!(strings(&net, "Done"), ["Hold"]);

    let (net, failed) = fails(field(unit(), &["Orders In"], putting("Shots Out"), false));
    assert_eq!(
        refused(&failed),
        (
            EncapsulatedRefusal::Undeclared,
            Some("Shots Out".to_owned())
        )
    );
    assert_eq!(strings(front(&net), "Shots Out"), Vec::<String>::new());
}

#[test]
fn the_refusal_names_the_port_and_how_to_name_it_and_fails_the_firing_as_any_refusal() {
    let unit = unit();
    let name = format!("{:?}", unit.id());
    let (net, failed) = fails(field(unit, &["Orders In"], putting("Shots Out"), false));
    let error = failed.error.downcast_ref::<NetError>().expect("a NetError");
    assert!(
        matches!(error, NetError::EncapsulatedNet { net, place: Some(place), act: "put a token into", why: EncapsulatedRefusal::Undeclared, .. }
            if *net == name && place == "Shots Out"),
        "{error:?}"
    );
    let message = error.to_string();
    assert!(
        message.contains("\"Shots Out\"") && message.contains(".reaching([\"Shots Out\"])"),
        "says what to name: {message}"
    );
    assert_eq!(strings(&net, "Orders"), ["Hold"], "the order is back");
    assert_eq!(strings(&net, "Done"), Vec::<String>::new());
    assert_eq!(net.count(net.place_named("Field").unwrap()), 1);
}

#[test]
fn a_refusal_the_transition_function_drops_fails_the_firing_all_the_same() {
    let (net, failed) = fails(field(unit(), &["Orders In"], putting("Shots Out"), false));
    assert_eq!(refused(&failed).0, EncapsulatedRefusal::Undeclared);
    assert_eq!(strings(front(&net), "Shots Out"), Vec::<String>::new());
}

#[test]
fn an_arc_that_names_no_port_lets_its_transition_function_write_none() {
    for port in ["Orders In", "Shots Out"] {
        let (net, failed) = fails(field(unit(), &[], putting(port), false));
        assert_eq!(
            refused(&failed),
            (EncapsulatedRefusal::Undeclared, Some(port.to_owned()))
        );
        assert_eq!(strings(front(&net), port), Vec::<String>::new());
    }
}

#[test]
fn a_removal_is_refused_at_a_port_the_arc_does_not_name_and_lands_at_one_it_does() {
    let take_a_shot: fn() -> Act = || {
        Box::new(|net: &CarriedNet<'_>| {
            let shots = net.place_ref::<String>("Shots Out").unwrap();
            let (shot, _) = net.tokens(shots.id()).next().expect("a shot");
            let _ = net.remove(shots, shot);
        })
    };
    let (net, failed) = fails(field(
        unit_of(true, false, &["Shot: Ready"]),
        &["Orders In"],
        take_a_shot(),
        false,
    ));
    let error = failed.error.downcast_ref::<NetError>().unwrap();
    assert!(
        matches!(
            error,
            NetError::EncapsulatedNet {
                act: "remove a token from",
                why: EncapsulatedRefusal::Undeclared,
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(strings(front(&net), "Shots Out"), ["Shot: Ready"]);

    let mut net = field_reaching(
        unit_of(true, false, &["Shot: Ready"]),
        vec![Reach::new("Shots Out").removes_at_most_any()],
        take_a_shot(),
        false,
    );
    net.step_one().expect("named").expect("Use");
    assert_eq!(strings(front(&net), "Shots Out"), Vec::<String>::new());
}

/// The arc kinds that lend a transition function a token's net to write:
/// the takes and the reset arcs. A read or a survey arc lends `&Net`, to
/// look at, and has no reach.
#[derive(Debug, Clone, Copy)]
enum Kind {
    Take,
    TakeFiltered,
    ResetAtLeastOne,
    Reset,
}

/// A field around a unit whose `Use` hands the transition function the unit
/// by `kind`, naming `Orders In`, and puts `"Hold"` at `port` of it (of the
/// first, for a reset arc); a unit taken goes back to the field.
fn by_kind(kind: Kind, port: &'static str) -> Net {
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders");
    let field = b.place_nested::<Net>("Field");
    let done = b.place::<String>("Done");
    b.key(field, "name", |_: &Net| "unit");
    b.seed(orders, ["Hold".to_owned()]);
    b.seed(field, [unit()]);
    let the_unit = || Filter::equal("name", "unit");
    let reach = ["Orders In"];
    let one = move |order: Lent<String>, unit: Lent<Net>| {
        let _ = put_into(&unit.net(), port);
        (order.pass_on(), unit.pass_on())
    };
    let all = move |order: Lent<String>, units: Vec<Lent<Net>>| {
        let _ = put_into(&units[0].net(), port);
        let units: Vec<PassOn<Net>> = units.into_iter().map(Lent::pass_on).collect();
        (order.pass_on(), units)
    };
    let order = TakeArc::new(orders).named("orders");
    match kind {
        Kind::Take => {
            b.transition(
                "Use",
                (order, TakeArc::new(field).reaching(reach).named("field")),
                (
                    done.named("done").passing_on("orders"),
                    field.named("field").passing_on("field"),
                ),
                one,
            );
        }
        Kind::TakeFiltered => {
            let arc = TakeArc::new(field)
                .filter(the_unit())
                .reaching(reach)
                .named("field");
            b.transition(
                "Use",
                (order, arc),
                (
                    done.named("done").passing_on("orders"),
                    field.named("field").passing_on("field"),
                ),
                one,
            );
        }
        Kind::ResetAtLeastOne => {
            let arc = ResetArc::new(field)
                .at_least(1)
                .reaching(reach)
                .named("field");
            b.transition(
                "Use",
                (order, arc),
                (
                    done.named("done").passing_on("orders"),
                    field.named("field").passing_on("field"),
                ),
                all,
            );
        }
        Kind::Reset => {
            let arc = ResetArc::new(field).reaching(reach).named("field");
            b.transition(
                "Use",
                (order, arc),
                (
                    done.named("done").passing_on("orders"),
                    field.named("field").passing_on("field"),
                ),
                all,
            );
        }
    }
    b.build().expect("a field")
}

#[test]
fn every_arc_that_lends_the_net_is_held_to_its_reach() {
    for kind in [
        Kind::Take,
        Kind::TakeFiltered,
        Kind::ResetAtLeastOne,
        Kind::Reset,
    ] {
        let mut net = by_kind(kind, "Orders In");
        net.step_one().expect("named").expect("Use");
        assert_eq!(strings(front(&net), "Orders In"), ["Hold"], "{kind:?}");
        let (_, failed) = fails(by_kind(kind, "Shots Out"));
        assert_eq!(
            refused(&failed),
            (
                EncapsulatedRefusal::Undeclared,
                Some("Shots Out".to_owned())
            ),
            "{kind:?}"
        );
    }
}

#[test]
fn each_arc_of_a_firing_opens_only_its_own_tokens_nets_ports() {
    /// `Front` and `Back`, a unit each, and `Use`, whose arc on the front
    /// names `Orders In` and on the back `Shots Out`; the transition
    /// function puts the order at `front` of the front unit and at `back`
    /// of the back one.
    fn two_fields(front: Option<&'static str>, back: Option<&'static str>) -> Net {
        let mut b = NetBuilder::new();
        let orders = b.place::<String>("Orders");
        let front_field = b.place_nested::<Net>("Front");
        let back_field = b.place_nested::<Net>("Back");
        b.seed(orders, ["Hold".to_owned()]);
        b.seed(front_field, [unit()]);
        b.seed(back_field, [unit()]);
        b.transition(
            "Use",
            (
                TakeArc::new(orders).named("orders"),
                TakeArc::new(front_field)
                    .reaching(["Orders In"])
                    .named("front_field"),
                TakeArc::new(back_field)
                    .reaching(["Shots Out"])
                    .named("back_field"),
            ),
            (
                front_field.named("front_field").passing_on("front_field"),
                back_field.named("back_field").passing_on("back_field"),
            ),
            move |_: Lent<String>, front_unit: Lent<Net>, back_unit: Lent<Net>| {
                for (unit, port) in [(&front_unit, front), (&back_unit, back)] {
                    if let Some(port) = port {
                        let _ = put_into(&unit.net(), port);
                    }
                }
                (front_unit.pass_on(), back_unit.pass_on())
            },
        );
        b.build().expect("two fields")
    }
    fn unit_in<'a>(net: &'a Net, place: &str) -> &'a Net {
        let place = net.place_named(place).unwrap();
        let (token, _) = net.tokens(place).next().unwrap();
        net.token::<Net>(place, token).unwrap()
    }

    let mut net = two_fields(Some("Orders In"), Some("Shots Out"));
    net.step_one().expect("each its own").expect("Use");
    assert_eq!(strings(unit_in(&net, "Front"), "Orders In"), ["Hold"]);
    assert_eq!(strings(unit_in(&net, "Back"), "Shots Out"), ["Hold"]);
    for (front, back, port) in [
        (Some("Shots Out"), None, "Shots Out"),
        (None, Some("Orders In"), "Orders In"),
    ] {
        let (net, failed) = fails(two_fields(front, back));
        assert_eq!(
            refused(&failed),
            (EncapsulatedRefusal::Undeclared, Some(port.to_owned()))
        );
        for place in ["Front", "Back"] {
            assert_eq!(strings(unit_in(&net, place), port), Vec::<String>::new());
        }
    }
}

#[test]
fn a_transition_function_on_another_thread_is_held_to_it() {
    for (port, caught) in [
        ("Orders In", false),
        ("Shots Out", false),
        ("Shots Out", true),
    ] {
        let mut b = NetBuilder::new();
        let field = b.place_nested::<Net>("Field");
        b.seed(field, [unit()]);
        let threads = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = std::sync::Arc::clone(&threads);
        b.transition(
            "Use",
            (TakeArc::new(field).reaching(["Orders In"]).named("field"),),
            (field.named("field").passing_on("field"),),
            move |unit: Lent<Net>| {
                seen.lock().unwrap().push(std::thread::current().id());
                if caught {
                    let tray = unit.place_ref::<String>(port).unwrap();
                    if unit.net().put(tray, "Hold".to_owned()).is_err() {
                        // The refusal is caught and the transition function
                        // goes on.
                    }
                } else {
                    let _ = put_into(&unit.net(), port);
                }
                (unit.pass_on(),)
            },
        )
        .inhibitor(InhibitorArc::new(field).count(2).named("alone"));
        let mut net = b.build().expect("a field");
        let firing = net
            .fire(net.transition_named("Use").unwrap())
            .unwrap()
            .expect("named");
        let [outcome] = &net.wait(&[firing]).unwrap()[..] else {
            panic!("one firing waited for")
        };
        assert_ne!(threads.lock().unwrap()[0], std::thread::current().id());
        if port == "Orders In" {
            assert!(outcome.landed(), "named: {outcome:?}");
            assert_eq!(strings(front(&net), "Orders In"), ["Hold"]);
        } else {
            let Some(failed) = outcome.failure() else {
                panic!("refused: {outcome:?}");
            };
            assert_eq!(
                refused(failed).0,
                EncapsulatedRefusal::Undeclared,
                "caught: {caught}"
            );
        }
    }
}

#[test]
fn the_concurrent_driver_holds_a_transition_function_to_it() {
    let mut b = NetBuilder::new();
    let field = b.place_nested::<Net>("Field");
    let done = b.place_nested::<Net>("Done");
    b.seed(field, [unit()]);
    b.transition(
        "Use",
        (TakeArc::new(field).reaching(["Orders In"]).named("field"),),
        (done.named("done").passing_on("field"),),
        |unit: Lent<Net>| {
            let _ = put_into(&unit.net(), "Shots Out");
            (unit.pass_on(),)
        },
    );
    let mut net = b.build().expect("a field");
    let error = drivers::run(&mut net, Mode::Concurrent, Limits::default()).expect_err("refused");
    let DriverError::FiringFailed { error: failed, .. } = error else {
        panic!("a failed firing: {error:?}");
    };
    assert_eq!(refused(&failed).0, EncapsulatedRefusal::Undeclared);
    assert!(net.in_flight().is_empty());
}

#[test]
fn a_transition_function_writes_any_port_of_a_net_it_builds_and_none_of_the_net_it_holds() {
    fn built_beside(write_the_held_one: bool) -> Net {
        let mut b = NetBuilder::new();
        let orders = b.place::<String>("Orders");
        let field = b.place_nested::<Net>("Field");
        let built = b.place_nested::<Net>("Built");
        b.seed(orders, ["Hold".to_owned()]);
        b.seed(field, [unit()]);
        b.transition(
            "Build",
            (
                TakeArc::new(orders).named("orders"),
                TakeArc::new(field).named("field"),
            ),
            (
                built.named("built"),
                field.named("field").passing_on("field"),
            ),
            move |order: Lent<String>, held: Lent<Net>| {
                let mut fresh = unit();
                if write_the_held_one {
                    let _ = put_into(&held.net(), "Orders In");
                } else {
                    let tray = fresh.place_ref::<String>("Orders In").unwrap();
                    let _ = fresh.try_put(tray, (*order).clone());
                }
                (fresh, held.pass_on())
            },
        );
        b.build().expect("a builder")
    }

    let mut net = built_beside(false);
    net.step_one()
        .expect("a net no arc handed it")
        .expect("Build");
    let built = net.place_named("Built").unwrap();
    let (token, _) = net.tokens(built).next().expect("the new unit");
    let fresh = net.token::<Net>(built, token).unwrap();
    assert!(fresh.is_encapsulated());
    assert_eq!(strings(fresh, "Orders In"), ["Hold"]);

    let (net, failed) = fails(built_beside(true));
    assert_eq!(refused(&failed).0, EncapsulatedRefusal::Undeclared);
    assert_eq!(strings(front(&net), "Orders In"), Vec::<String>::new());
}

#[test]
fn the_program_writes_the_port_the_function_was_refused_once_the_field_is_declared_exposed() {
    // The field is encapsulated: it shields the unit from the program too, which
    // is refused there as the net around, not as an undeclared port.
    let (mut net, failed) = fails(field(
        unit_of(true, false, &["Shot: Ready"]),
        &[],
        putting("Orders In"),
        false,
    ));
    assert_eq!(refused(&failed).0, EncapsulatedRefusal::Undeclared);
    let around = format!("{:?}", net.id());
    let field_place = net.place_named("Field").unwrap();
    let (token, _) = net.tokens(field_place).next().unwrap();
    let refusal = net
        .nested_scope(field_place, token, |nets| put_at(nets[0].1, "Orders In"))
        .expect("a nested place")
        .expect_err("shielded");
    assert!(
        matches!(&refusal, NetError::EncapsulatedNet { why: EncapsulatedRefusal::Around { net }, .. } if *net == around),
        "{refusal:?}"
    );
    assert_eq!(strings(front(&net), "Orders In"), Vec::<String>::new());

    // Declared exposed: the transition function is refused as before, its
    // unit being encapsulated, and the program writes both ports.
    let (mut net, failed) = fails(field(
        unit_of(true, false, &["Shot: Ready"]),
        &[],
        putting("Orders In"),
        true,
    ));
    assert_eq!(refused(&failed).0, EncapsulatedRefusal::Undeclared);
    let field_place = net.place_named("Field").unwrap();
    let (token, _) = net.tokens(field_place).next().unwrap();
    net.nested_scope(field_place, token, |nets| {
        let unit = &mut *nets[0].1;
        put_at(unit, "Orders In").expect("a port, inside an exposed field");
        let shots = unit.place_named("Shots Out").unwrap();
        let (shot, _) = unit.tokens(shots).next().unwrap();
        unit.remove(shots, shot).expect("a port");
        let shots = unit.place_ref::<String>("Shots Out").unwrap();
        unit.apply(Command::put(shots, "Shot: Again".to_owned()))
            .expect("a port");
    })
    .expect("a nested place");
    assert_eq!(strings(front(&net), "Orders In"), ["Hold"]);
    assert_eq!(strings(front(&net), "Shots Out"), ["Shot: Again"]);
}

/// A net declared exposed is held to the reach as an encapsulated one is,
/// with or without ports: a write at a place the arc does not name is
/// refused and nothing lands, and the arc may name any of its places, a port
/// or not, where an encapsulated net opens only its ports.
#[test]
fn a_net_declared_exposed_takes_writes_at_every_place_the_arc_names_and_no_other() {
    let everywhere = || -> Act {
        Box::new(|net: &CarriedNet<'_>| {
            for place in ["Orders In", "Shots Out", "Notes"] {
                let _ = put_into(net, place);
            }
        })
    };
    let every_place = ["Orders In", "Shots Out", "Notes"];
    for ports in [true, false] {
        // Named nowhere, or all but one place: refused at the first place
        // not named, and none of the writes lands.
        for (reach, first) in [
            (&[][..], "Orders In"),
            (&["Orders In", "Shots Out"], "Notes"),
            (&["Orders In", "Notes"], "Shots Out"),
        ] {
            let (net, failed) = fails(field(unit_of(ports, true, &[]), reach, everywhere(), false));
            assert_eq!(
                refused(&failed),
                (EncapsulatedRefusal::Undeclared, Some(first.to_owned())),
                "ports: {ports}, {reach:?}"
            );
            for place in every_place {
                assert_eq!(
                    strings(front(&net), place),
                    Vec::<String>::new(),
                    "ports: {ports}, {reach:?}, {place}"
                );
            }
        }
        // Every place named: each takes the write, a port or not.
        let mut net = field(unit_of(ports, true, &[]), &every_place, everywhere(), false);
        net.step_one().expect("named").expect("Use");
        for place in every_place {
            assert_eq!(
                strings(front(&net), place),
                ["Hold"],
                "ports: {ports}, {place}"
            );
        }
    }
    // An encapsulated net named at every place still refuses the one that
    // is no port.
    let (net, failed) = fails(field(unit(), &every_place, everywhere(), false));
    assert_eq!(
        refused(&failed),
        (EncapsulatedRefusal::NotAPort, Some("Notes".to_owned()))
    );
    for place in every_place {
        assert_eq!(strings(front(&net), place), Vec::<String>::new(), "{place}");
    }
    let (net, failed) = fails(field(unit(), &[], everywhere(), false));
    assert_eq!(
        refused(&failed),
        (
            EncapsulatedRefusal::Undeclared,
            Some("Orders In".to_owned())
        )
    );
    assert_eq!(strings(front(&net), "Orders In"), Vec::<String>::new());
    // A net that marks no port has nothing an arc could name.
    let (net, failed) = fails(field(
        unit_of(false, false, &[]),
        &["Orders In"],
        everywhere(),
        false,
    ));
    assert_eq!(
        refused(&failed),
        (EncapsulatedRefusal::NotAPort, Some("Orders In".to_owned()))
    );
    assert_eq!(strings(front(&net), "Orders In"), Vec::<String>::new());
}

#[test]
fn a_place_that_is_no_port_stays_encapsulated_whatever_the_arc_names() {
    let (net, failed) = fails(field(unit(), &["Notes"], putting("Notes"), false));
    assert_eq!(
        refused(&failed),
        (EncapsulatedRefusal::NotAPort, Some("Notes".to_owned()))
    );
    assert_eq!(strings(front(&net), "Notes"), Vec::<String>::new());
    let (_, failed) = fails(field(unit(), &["Notes"], putting("Orders In"), false));
    assert_eq!(refused(&failed).0, EncapsulatedRefusal::Undeclared);
}

/// The reach is an upper bound on what a transition function writes: naming
/// more fires exactly as naming what it writes, with the same events, and
/// leaving out what it writes is refused.
#[test]
fn naming_a_port_the_function_never_writes_or_one_the_net_lacks_changes_nothing() {
    /// The events, each as its `Debug` with the inner net's id left out:
    /// every unit built is a new net with an id of its own.
    fn run(reach: &[&str]) -> Result<(Vec<String>, usize), NetError> {
        let mut b = NetBuilder::new();
        let orders = b.place::<String>("Orders");
        let field = b.place_nested::<Net>("Field");
        b.seed(field, [unit()]);
        b.seed(orders, ["Hold".to_owned()]);
        let reach: Vec<String> = reach.iter().map(|name| (*name).to_owned()).collect();
        b.transition(
            "Hand Over",
            (
                TakeArc::new(orders).named("orders"),
                TakeArc::new(field).reaching(reach).named("field"),
            ),
            (field.named("field").passing_on("field"),),
            |order: Lent<String>, unit: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                let carried = unit.net();
                let tray = carried.place_ref::<String>("Orders In").unwrap();
                carried.put(tray, (*order).clone())?;
                Ok((unit.pass_on(),))
            },
        );
        let mut net = b.build().unwrap();
        net.drain_events().for_each(drop);
        net.step_one()?;
        let count = strings(front(&net), "Orders In").len();
        let events = net
            .drain_events()
            .map(|event: Event| {
                let text = format!("{event:?}");
                match text.find("nested_id: NetId(") {
                    Some(at) => {
                        let close = text[at..].find(')').map_or(text.len(), |end| at + end + 1);
                        format!("{}{}", &text[..at], &text[close..])
                    }
                    None => text,
                }
            })
            .collect();
        Ok((events, count))
    }

    let exact = run(&["Orders In"]).expect("named");
    assert_eq!(exact.1, 1);
    for reach in [
        &["Orders In", "Shots Out"][..],
        &["Orders In", "Mess Hall"],
        &["Mess Hall", "Orders In"],
    ] {
        assert_eq!(run(reach).expect("named"), exact, "{reach:?}");
    }
    let failed = failure(run(&["Shots Out", "Mess Hall"]).expect_err("Orders In is not named"));
    assert_eq!(
        refused(&failed),
        (
            EncapsulatedRefusal::Undeclared,
            Some("Orders In".to_owned())
        )
    );
}

#[test]
fn a_reach_is_refused_on_a_place_of_no_nets_and_for_an_empty_name() {
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders");
    b.transition(
        "Hand Over",
        (TakeArc::new(orders).reaching(["Orders In"]).named("orders"),),
        (),
        |_: Lent<String>| {},
    );
    let error = b.build().expect_err("orders carry no nets");
    assert!(
        matches!(&error, BuildError::ReachIntoNoNets { transition, place, .. }
            if transition == "Hand Over" && place == "Orders"),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        "transition \"Hand Over\" names ports it reaches through place \"Orders\", whose tokens \
         carry no nets"
    );

    let mut b = NetBuilder::new();
    let field = b.place_nested::<Net>("Field");
    b.transition(
        "Look",
        (TakeArc::new(field)
            .reaching(["Orders In", ""])
            .named("field"),),
        (),
        |_: Lent<Net>| {},
    );
    assert!(matches!(
        b.build(),
        Err(BuildError::EmptyReachName { place, .. }) if place == "Field"
    ));
}

/// A field of a struct of inputs may name the ports it reaches.
#[test]
fn a_field_of_a_struct_of_inputs_may_reach() {
    #[derive(petritype::Inputs)]
    struct Handing<'a> {
        order: Lent<'a, String>,
        unit: Lent<'a, Net>,
    }

    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders");
    let field = b.place_nested::<Net>("Field");
    b.transition(
        "Hand Over",
        (HandingArcs {
            order: TakeArc::new(orders),
            unit: TakeArc::new(field).reaching(["Orders In"]),
        },),
        (field.named("field").passing_on("unit"),),
        |h: Handing<'_>| -> Result<(PassOn<Net>,), NetError> {
            let carried = h.unit.net();
            let tray = carried.place_ref::<String>("Orders In").unwrap();
            carried.put(tray, (*h.order).clone())?;
            Ok((h.unit.pass_on(),))
        },
    );
    let net = b.build().unwrap();
    assert_eq!(reaches(&net), [Vec::new(), names(&["Orders In"])]);
}

#[cfg(feature = "serde")]
mod json {
    use super::*;
    use petritype::serde_json::{self, json};

    /// With `serde` an arc writes `reaches` only when it names some, and the
    /// topology's transitions likewise.
    #[test]
    fn reaches_are_written_only_when_there_are_some() {
        let mut b = NetBuilder::new();
        let orders = b.place::<String>("Orders");
        let field = b.place_nested::<Net>("Field");
        b.transition(
            "Hand Over",
            (
                TakeArc::new(orders).named("orders"),
                TakeArc::new(field).reaching(["Orders In"]).named("field"),
            ),
            (),
            |_: Lent<String>, _: Lent<Net>| {},
        );
        let net = b.build().unwrap();
        let topology = serde_json::to_value(net.topology()).unwrap();
        assert_eq!(
            topology["arcs"][0],
            json!({"arc": "input", "name": "orders", "place": 0, "transition": 0,
                   "does": "take"})
        );
        assert_eq!(topology["arcs"][1]["reaches"], json!(["Orders In"]));
        assert_eq!(
            topology["transitions"][0]["reaches"],
            json!([[], ["Orders In"]])
        );
    }
}
