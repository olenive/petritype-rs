//! What this library does where the Python library does otherwise, each a
//! row of `dev-docs/LIBRARY_DIFFERENCES.md` that no other test holds. A
//! test here says what is so, not what is right: change it with its row.

#![cfg(feature = "serde")]

use petritype::{
    BuildError, Counts, FailureKind, KeyRefused, Launch, Lent, Marking, Net, NetBuilder, NetError,
    Params, PlaceRef, ReadArc, Stepping, TakeArc, Templates, Timing,
};
use serde_json::json;
use std::time::Duration;

/// `rules/from-outside.md` 15 has a duplicate number its firings from 1.
/// It counts on from the firings its template's factory made, and so does
/// a restored net, of which the rules say nothing.
#[test]
fn a_duplicate_counts_on_from_the_firings_its_template_made() {
    let mut templates = Templates::new();
    templates.register("Fired", |_: &Params| -> Result<Net, BuildError> {
        let mut b = NetBuilder::new();
        let bells = b.place::<u32>("Bells");
        b.serializable(bells);
        b.seed(bells, [1]);
        let ring = b
            .transition(
                "Ring",
                (TakeArc::new(bells).named("bell"),),
                (bells.named("out").passing_on("bell"),),
                |bell: Lent<u32>| (bell.pass_on(),),
            )
            .inline()
            .id();
        let mut net = b.build()?;
        for _ in 0..2 {
            net.fire_with(ring, Launch::WAIT).expect("Ring fires");
        }
        Ok(net)
    });
    let net = templates.build("Fired", &Params::new()).expect("it builds");
    let saved = net.to_json().expect("it saves");
    let copies = [
        net.duplicate().expect("it duplicates"),
        templates.restore(saved).expect("it restores"),
    ];
    for copy in copies {
        assert_eq!(copy.next_firing_id(), net.next_firing_id());
        assert_ne!(copy.next_firing_id().get(), 1);
    }
}

/// A parameter declared with `param` alone is left out of a save, which
/// says nothing of it: a restored net has the factory's value.
#[test]
fn a_save_leaves_out_a_parameter_not_declared_to_cross_the_wire() {
    let mut templates = Templates::new();
    templates.register("Rated", |_: &Params| -> Result<Net, BuildError> {
        let mut b = NetBuilder::new();
        b.param("rate", 1_u32);
        b.serializable_param("load", 1_u32);
        b.build()
    });
    let mut net = templates.build("Rated", &Params::new()).expect("it builds");
    net.set_param("rate", 7_u32).expect("a parameter");
    net.set_param("load", 7_u32).expect("a parameter");
    let saved = net.to_json().expect("it saves");
    assert_eq!(saved["params"], json!({"load": 7}));
    let restored = templates.restore(saved).expect("it restores");
    assert_eq!(restored.param::<u32>("rate"), Some(&1));
    let copy = net.duplicate().expect("it duplicates");
    assert_eq!(copy.param::<u32>("rate"), Some(&7));
}

/// A subnet's entry in a marking throws only the switches it lists and
/// leaves the round robin where it was.
#[test]
fn a_subnet_s_entry_throws_only_the_switches_it_lists() {
    let mut templates = Templates::new();
    templates.register("Level", |_: &Params| -> Result<Net, BuildError> {
        let mut b = NetBuilder::new();
        let bells = b.place::<u32>("Bells");
        b.serializable(bells);
        b.seed(bells, [1]);
        b.tie_break(petritype::TieBreak::RoundRobin);
        for name in ["A", "B"] {
            b.transition(
                name,
                (TakeArc::new(bells).named("bell"),),
                (bells.named("out").passing_on("bell"),),
                |bell: Lent<u32>| (bell.pass_on(),),
            )
            .inline();
        }
        b.build()
    });
    let level = templates.build("Level", &Params::new()).expect("it builds");
    let mut b = NetBuilder::new();
    let place = b.subnet_place("Level", level);
    let mut net = b.build().expect("it builds");
    let fires = |net: &mut Net| {
        let firing = net.fire(None).expect("it may fire").expect("it fires");
        let subnet = net.subnet(place.id()).expect("a subnet");
        let (_, info) = subnet
            .transitions()
            .nth(firing.transition().index() as usize)
            .expect("one");
        info.name.to_owned()
    };
    assert_eq!(fires(&mut net), "A");
    net.subnet_scope(place.id(), |level| {
        for name in ["A", "B"] {
            let transition = level.transition_named(name).expect("declared");
            level.switch_off(transition).expect("declared");
        }
    })
    .expect("no firing holds it");
    let mut marking = Marking::new();
    marking.insert(
        "Level",
        vec![json!({
            "template": "Level", "marking": {"Bells": [2]}, "params": {},
            "switched_on": {"A": true}, "counts": {"A": {"landed": 5, "failed": 1}},
        })],
    );
    net.import_marking(&marking).expect("it loads");
    net.subnet_scope(place.id(), |level| {
        let of = |name| level.transition_named(name).expect("declared");
        let (a, b) = (of("A"), of("B"));
        assert!(level.is_switched_on(a) && !level.is_switched_on(b));
        let Counts { landed, failed, .. } = level.counts();
        assert_eq!((landed, failed), (5, 1));
        level.switch_on(b).expect("declared");
    })
    .expect("no firing holds it");
    assert_eq!(fires(&mut net), "B", "the round robin goes on after A");
}

/// A token whose key fails, put into a carried net by a transition
/// function: the put is taken, and the firing fails as it lands, whatever
/// tries remain.
#[test]
fn a_transition_function_s_put_whose_key_fails_is_refused_as_its_firing_lands() {
    let mut b = NetBuilder::new();
    let scales = b.place::<f64>("Scales");
    b.port(scales);
    b.key(scales, "weight", |weight: &f64| *weight);
    let shed = b.build().expect("it builds");
    let mut b = NetBuilder::new();
    let sheds = b.place_nested::<Net>("Sheds");
    b.stepping(sheds, Stepping::Passive);
    b.seed(sheds, [shed]);
    let weigh = b
        .transition(
            "Weigh",
            (TakeArc::new(sheds).reaching(["Scales"]).named("shed"),),
            (sheds.named("out").passing_on("shed"),),
            |shed: Lent<Net>| {
                let scales: PlaceRef<f64> = shed.net().place_ref("Scales").expect("a port");
                assert!(shed.net().put(scales, f64::NAN).is_ok());
                (shed.pass_on(),)
            },
        )
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(Duration::ZERO))
        .id();
    let mut net = b.build().expect("it builds");
    let fired = net.fire(weigh).expect("Weigh fires").expect("named");
    let failed = fired.outcome().and_then(|outcome| outcome.failure());
    let failed = failed.expect("it failed, with a try left");
    assert_eq!(failed.kind, FailureKind::Unplaced);
    assert!(failed.error.downcast_ref::<KeyRefused>().is_some());
}

/// Taking tokens out and removing one ask the place's minimum first;
/// setting its tokens asks it after the tokens in use.
#[test]
fn a_write_refused_twice_over_names_the_minimum_or_the_token_in_use() {
    let mut b = NetBuilder::new();
    b.exposed();
    let books = b.place::<u32>("Books");
    b.minimum(books, 1);
    b.seed(books, [1]);
    b.transition(
        "Read",
        (ReadArc::new(books).named("book"),),
        (),
        |_: &u32| (),
    )
    .waits_for_launch();
    let mut net = b.build().expect("it builds");
    net.fire(None)
        .expect("it may fire")
        .expect("Read is reserved");
    let (book, _) = net.tokens(books.id()).next().expect("a book");
    let below = |refused| matches!(refused, NetError::BelowMinimum { .. });
    assert!(below(net.try_take(books, 1).unwrap_err()));
    assert!(below(net.remove(books.id(), book).unwrap_err()));
    let set = net.try_set_tokens(books, []).unwrap_err();
    assert!(matches!(set, NetError::BeingRead { .. }), "{set}");
}
